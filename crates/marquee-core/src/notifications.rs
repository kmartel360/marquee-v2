use std::str::FromStr;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sea_orm::{ActiveModelTrait, ColumnTrait, EntityTrait, QueryFilter, QueryOrder, Set};
use secrecy::ExposeSecret;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use zeroize::Zeroizing;

use marquee_db::{DbPools, entities::notification_channels};
use marquee_domain::{NotificationChannelId, NotificationChannelType};
use marquee_integrations::http::{HttpClientFactory, redact_urls_in_text};
use marquee_integrations::notifications::{
    ChannelPublicConfig, ChannelSecretConfig, HttpNotificationChannel, NotificationChannel,
    NotificationEvent, NotificationPayload,
};

use crate::error::{CoreError, is_unique_violation};
use crate::media_fs::OUTBOX_TOPIC_NOTIFICATION_DISPATCH;
use crate::outbox::OutboxHandler;

const NOTIFICATION_SECRET_AAD: &[u8] = b"marquee:notification_channel:secret_config";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NotificationChannelView {
    pub id: NotificationChannelId,
    pub name: String,
    pub channel_type: NotificationChannelType,
    pub enabled: bool,
    pub allow_insecure_tls: bool,
    pub on_grab: bool,
    pub on_import: bool,
    pub on_upgrade: bool,
    pub on_rename: bool,
    pub on_delete: bool,
    pub on_download_failed: bool,
    pub on_health_issue: bool,
    pub config: ChannelPublicConfig,
    pub has_webhook_url: bool,
    pub has_token: bool,
    pub has_user_key: bool,
    pub has_signing_secret: bool,
    pub last_status: Option<String>,
    pub last_error: Option<String>,
    pub last_sent_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SaveNotificationChannelInput {
    pub name: String,
    pub channel_type: NotificationChannelType,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub allow_insecure_tls: bool,
    #[serde(default)]
    pub on_grab: bool,
    #[serde(default = "default_true")]
    pub on_import: bool,
    #[serde(default = "default_true")]
    pub on_upgrade: bool,
    #[serde(default)]
    pub on_rename: bool,
    #[serde(default)]
    pub on_delete: bool,
    #[serde(default = "default_true")]
    pub on_download_failed: bool,
    #[serde(default = "default_true")]
    pub on_health_issue: bool,
    #[serde(default)]
    pub config: ChannelPublicConfig,
    /// Sensitive fields; `None` preserves existing values on update, `Some("")` on a subfield clears it.
    pub secrets: Option<ChannelSecretConfig>,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NotificationDispatchOutcome {
    pub channel_id: NotificationChannelId,
    pub channel_name: String,
    pub ok: bool,
    pub error: Option<String>,
}

#[derive(Clone)]
pub struct NotificationService {
    db: DbPools,
    secret_key: Arc<crate::crypto::SecretKey>,
    http: HttpClientFactory,
}

impl NotificationService {
    pub fn new(
        db: DbPools,
        secret_key: Arc<crate::crypto::SecretKey>,
        http: HttpClientFactory,
    ) -> Self {
        Self {
            db,
            secret_key,
            http,
        }
    }

    fn row_aad(id: i64) -> Vec<u8> {
        format!("notification_channels:{id}:secret_config").into_bytes()
    }

    fn encrypt_secrets_for_id(
        &self,
        id: i64,
        secrets: &ChannelSecretConfig,
    ) -> Result<Option<String>, CoreError> {
        if secrets.is_empty() {
            return Ok(None);
        }
        let raw = Zeroizing::new(serde_json::to_string(secrets).map_err(|e| {
            CoreError::Internal(anyhow::anyhow!("Failed serializing notification secrets: {e}"))
        })?);
        let aad = Self::row_aad(id);
        let enc = self.secret_key.encrypt_with_aad(&raw, &aad)?;
        Ok(Some(enc))
    }

    fn decrypt_secrets_for_id(
        &self,
        id: i64,
        enc: Option<&str>,
    ) -> Result<ChannelSecretConfig, CoreError> {
        let Some(cipher) = enc.filter(|s| !s.is_empty()) else {
            return Ok(ChannelSecretConfig::default());
        };
        let aad = Self::row_aad(id);
        let dec = match self.secret_key.decrypt_with_aad(cipher, &aad) {
            Ok(d) => d,
            Err(_) => self
                .secret_key
                .decrypt_with_aad(cipher, NOTIFICATION_SECRET_AAD)?,
        };
        let parsed: ChannelSecretConfig =
            serde_json::from_str(dec.expose_secret()).map_err(|e| {
                CoreError::Internal(anyhow::anyhow!(
                    "Invalid decrypted notification secret config: {e}"
                ))
            })?;
        Ok(parsed)
    }

    fn model_to_view(&self, row: notification_channels::Model) -> Result<NotificationChannelView, CoreError> {
        let channel_type = NotificationChannelType::from_str(&row.channel_type)
            .unwrap_or(NotificationChannelType::Webhook);
        let config: ChannelPublicConfig =
            serde_json::from_str(&row.config_json).unwrap_or_default();
        let secrets = self
            .decrypt_secrets_for_id(row.id, row.secret_config_enc.as_deref())
            .unwrap_or_default();
        Ok(NotificationChannelView {
            id: NotificationChannelId::new(row.id),
            name: row.name,
            channel_type,
            enabled: row.enabled,
            allow_insecure_tls: row.allow_insecure_tls,
            on_grab: row.on_grab,
            on_import: row.on_import,
            on_upgrade: row.on_upgrade,
            on_rename: row.on_rename,
            on_delete: row.on_delete,
            on_download_failed: row.on_download_failed,
            on_health_issue: row.on_health_issue,
            config,
            has_webhook_url: secrets
                .webhook_url
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty()),
            has_token: secrets
                .token
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty()),
            has_user_key: secrets
                .user_key
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty()),
            has_signing_secret: secrets
                .signing_secret
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty()),
            last_status: row.last_status,
            last_error: row.last_error,
            last_sent_at: row.last_sent_at.map(|ts| ts.with_timezone(&Utc)),
            created_at: row.created_at.with_timezone(&Utc),
            updated_at: row.updated_at.with_timezone(&Utc),
        })
    }

    fn validate_input(input: &SaveNotificationChannelInput) -> Result<String, CoreError> {
        let name = input.name.trim().to_string();
        if name.is_empty() || name.len() > 128 {
            return Err(CoreError::validation(
                "Notification channel name must be between 1 and 128 characters",
                Some("name"),
            ));
        }
        if let Some(url) = input
            .config
            .url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            validate_webhook_url(url, "config.url")?;
        }
        if let Some(wh) = input
            .secrets
            .as_ref()
            .and_then(|s| s.webhook_url.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            validate_webhook_url(wh, "secrets.webhook_url")?;
        }
        Ok(name)
    }

    fn build_channel(
        &self,
        row: &notification_channels::Model,
    ) -> Result<HttpNotificationChannel, CoreError> {
        let channel_type = NotificationChannelType::from_str(&row.channel_type)
            .map_err(|e| CoreError::Internal(anyhow::anyhow!(e.to_string())))?;
        let public_config: ChannelPublicConfig =
            serde_json::from_str(&row.config_json).unwrap_or_default();
        let secret_config = self.decrypt_secrets_for_id(row.id, row.secret_config_enc.as_deref())?;
        Ok(HttpNotificationChannel {
            http: self.http.clone(),
            channel_type,
            public_config,
            secret_config,
            allow_insecure_tls: row.allow_insecure_tls,
        })
    }

    pub async fn list(&self) -> Result<Vec<NotificationChannelView>, CoreError> {
        let rows = notification_channels::Entity::find()
            .order_by_asc(notification_channels::Column::Name)
            .all(self.db.read().conn())
            .await?;
        rows.into_iter().map(|r| self.model_to_view(r)).collect()
    }

    pub async fn get(&self, id: NotificationChannelId) -> Result<NotificationChannelView, CoreError> {
        let row = notification_channels::Entity::find_by_id(id.as_i64())
            .one(self.db.read().conn())
            .await?
            .ok_or_else(|| CoreError::NotFound(format!("Notification channel {id} not found")))?;
        self.model_to_view(row)
    }

    pub async fn create(
        &self,
        input: SaveNotificationChannelInput,
    ) -> Result<NotificationChannelView, CoreError> {
        let name = Self::validate_input(&input)?;
        let config_json = serde_json::to_string(&input.config).map_err(|e| {
            CoreError::Internal(anyhow::anyhow!("Failed serializing notification config: {e}"))
        })?;
        let incoming_secrets = input.secrets.clone();
        let now = Utc::now().fixed_offset();
        let svc = self.clone();

        let saved = self
            .db
            .write_tx(|tx| {
                let name = name.clone();
                let config_json = config_json.clone();
                let incoming_secrets = incoming_secrets.clone();
                let svc = svc.clone();
                Box::pin(async move {
                    let row = notification_channels::ActiveModel {
                        name: Set(name),
                        channel_type: Set(input.channel_type.as_str().to_string()),
                        enabled: Set(input.enabled),
                        allow_insecure_tls: Set(input.allow_insecure_tls),
                        on_grab: Set(input.on_grab),
                        on_import: Set(input.on_import),
                        on_upgrade: Set(input.on_upgrade),
                        on_rename: Set(input.on_rename),
                        on_delete: Set(input.on_delete),
                        on_download_failed: Set(input.on_download_failed),
                        on_health_issue: Set(input.on_health_issue),
                        config_json: Set(config_json),
                        secret_config_enc: Set(None),
                        created_at: Set(now),
                        updated_at: Set(now),
                        ..Default::default()
                    }
                    .insert(tx)
                    .await
                    .map_err(|e| {
                        if is_unique_violation(&e) {
                            CoreError::Conflict(
                                "A notification channel with this name already exists".into(),
                            )
                        } else {
                            CoreError::from(e)
                        }
                    })?;
                    let row = if let Some(ref s) = incoming_secrets {
                        let enc = svc.encrypt_secrets_for_id(row.id, s)?;
                        let mut am: notification_channels::ActiveModel = row.into();
                        am.secret_config_enc = Set(enc);
                        am.update(tx).await?
                    } else {
                        row
                    };
                    Ok::<_, CoreError>(row)
                })
            })
            .await?;

        self.model_to_view(saved)
    }

    pub async fn update(
        &self,
        id: NotificationChannelId,
        input: SaveNotificationChannelInput,
    ) -> Result<NotificationChannelView, CoreError> {
        let name = Self::validate_input(&input)?;
        let config_json = serde_json::to_string(&input.config).map_err(|e| {
            CoreError::Internal(anyhow::anyhow!("Failed serializing notification config: {e}"))
        })?;
        let now = Utc::now().fixed_offset();
        let incoming_secrets = input.secrets.clone();
        let svc = self.clone();

        let saved = self
            .db
            .write_tx(|tx| {
                let name = name.clone();
                let config_json = config_json.clone();
                let incoming_secrets = incoming_secrets.clone();
                let svc = svc.clone();
                Box::pin(async move {
                    let existing = notification_channels::Entity::find_by_id(id.as_i64())
                        .one(tx)
                        .await?
                        .ok_or_else(|| {
                            CoreError::NotFound(format!("Notification channel {id} not found"))
                        })?;

                    let merged_secret_enc = if let Some(ref incoming) = incoming_secrets {
                        let mut current = svc
                            .decrypt_secrets_for_id(existing.id, existing.secret_config_enc.as_deref())
                            .unwrap_or_default();
                        current.merge_from(incoming);
                        svc.encrypt_secrets_for_id(existing.id, &current)?
                    } else {
                        existing.secret_config_enc.clone()
                    };

                    let mut am: notification_channels::ActiveModel = existing.into();
                    am.name = Set(name);
                    am.channel_type = Set(input.channel_type.as_str().to_string());
                    am.enabled = Set(input.enabled);
                    am.allow_insecure_tls = Set(input.allow_insecure_tls);
                    am.on_grab = Set(input.on_grab);
                    am.on_import = Set(input.on_import);
                    am.on_upgrade = Set(input.on_upgrade);
                    am.on_rename = Set(input.on_rename);
                    am.on_delete = Set(input.on_delete);
                    am.on_download_failed = Set(input.on_download_failed);
                    am.on_health_issue = Set(input.on_health_issue);
                    am.config_json = Set(config_json);
                    am.secret_config_enc = Set(merged_secret_enc);
                    am.updated_at = Set(now);

                    let row = am.update(tx).await.map_err(|e| {
                        if is_unique_violation(&e) {
                            CoreError::Conflict(
                                "A notification channel with this name already exists".into(),
                            )
                        } else {
                            CoreError::from(e)
                        }
                    })?;
                    Ok::<_, CoreError>(row)
                })
            })
            .await?;

        self.model_to_view(saved)
    }

    pub async fn delete(&self, id: NotificationChannelId) -> Result<(), CoreError> {
        let deleted = self
            .db
            .write_tx(|tx| {
                Box::pin(async move {
                    let res = notification_channels::Entity::delete_by_id(id.as_i64())
                        .exec(tx)
                        .await?;
                    Ok::<u64, CoreError>(res.rows_affected)
                })
            })
            .await?;
        if deleted == 0 {
            return Err(CoreError::NotFound(format!(
                "Notification channel {id} not found"
            )));
        }
        Ok(())
    }

    pub async fn test_channel(&self, id: NotificationChannelId) -> Result<(), CoreError> {
        let row = notification_channels::Entity::find_by_id(id.as_i64())
            .one(self.db.read().conn())
            .await?
            .ok_or_else(|| CoreError::NotFound(format!("Notification channel {id} not found")))?;
        let payload = NotificationPayload::new(
            NotificationEvent::Test,
            "Marquee Test Notification",
            "This is a test notification from Marquee.",
            None,
        );
        let outcome = self.send_row(&row, &payload).await?;
        if outcome.ok {
            Ok(())
        } else {
            Err(CoreError::External(
                outcome
                    .error
                    .unwrap_or_else(|| "Notification delivery failed".to_string()),
            ))
        }
    }

    pub async fn test_unsaved(
        &self,
        input: SaveNotificationChannelInput,
    ) -> Result<(), CoreError> {
        let _name = Self::validate_input(&input)?;
        let channel = HttpNotificationChannel {
            http: self.http.clone(),
            channel_type: input.channel_type,
            public_config: input.config,
            secret_config: input.secrets.unwrap_or_default(),
            allow_insecure_tls: input.allow_insecure_tls,
        };
        let payload = NotificationPayload::new(
            NotificationEvent::Test,
            "Marquee Test Notification",
            "This is a test notification from Marquee.",
            None,
        );
        channel
            .send(&payload)
            .await
            .map_err(|e| CoreError::External(redact_urls_in_text(&e.to_string())))
    }

    pub async fn dispatch_event(
        &self,
        payload: &NotificationPayload,
    ) -> Result<Vec<NotificationDispatchOutcome>, CoreError> {
        let rows = notification_channels::Entity::find()
            .filter(notification_channels::Column::Enabled.eq(true))
            .order_by_asc(notification_channels::Column::Id)
            .all(self.db.read().conn())
            .await?;

        let mut outcomes = Vec::new();
        for row in rows {
            if !Self::is_subscribed(&row, payload.event) {
                continue;
            }
            outcomes.push(self.send_row(&row, payload).await?);
        }
        Ok(outcomes)
    }

    fn is_subscribed(row: &notification_channels::Model, event: NotificationEvent) -> bool {
        match event {
            NotificationEvent::Grab => row.on_grab,
            NotificationEvent::Import => row.on_import,
            NotificationEvent::Upgrade => row.on_upgrade,
            NotificationEvent::Rename => row.on_rename,
            NotificationEvent::Delete => row.on_delete,
            NotificationEvent::DownloadFailed => row.on_download_failed,
            NotificationEvent::HealthIssue => row.on_health_issue,
            NotificationEvent::Test => true,
        }
    }

    async fn send_row(
        &self,
        row: &notification_channels::Model,
        payload: &NotificationPayload,
    ) -> Result<NotificationDispatchOutcome, CoreError> {
        let channel_id = NotificationChannelId::new(row.id);
        let channel = match self.build_channel(row) {
            Ok(c) => c,
            Err(err) => {
                let safe_err = redact_urls_in_text(&err.to_string());
                return Ok(NotificationDispatchOutcome {
                    channel_id,
                    channel_name: row.name.clone(),
                    ok: false,
                    error: Some(safe_err),
                });
            }
        };
        let now = Utc::now().fixed_offset();

        match channel.send(payload).await {
            Ok(()) => {
                let _ = self
                    .db
                    .write_tx(|tx| {
                        Box::pin(async move {
                            if let Some(m) =
                                notification_channels::Entity::find_by_id(channel_id.as_i64())
                                    .one(tx)
                                    .await?
                            {
                                let mut am: notification_channels::ActiveModel = m.into();
                                am.last_status = Set(Some("ok".to_string()));
                                am.last_error = Set(None);
                                am.last_sent_at = Set(Some(now));
                                am.updated_at = Set(now);
                                am.update(tx).await?;
                            }
                            Ok::<(), CoreError>(())
                        })
                    })
                    .await;
                Ok(NotificationDispatchOutcome {
                    channel_id,
                    channel_name: row.name.clone(),
                    ok: true,
                    error: None,
                })
            }
            Err(err) => {
                let safe_err = redact_urls_in_text(&err.to_string());
                let _ = self
                    .db
                    .write_tx(|tx| {
                        let safe_err = safe_err.clone();
                        Box::pin(async move {
                            if let Some(m) =
                                notification_channels::Entity::find_by_id(channel_id.as_i64())
                                    .one(tx)
                                    .await?
                            {
                                let mut am: notification_channels::ActiveModel = m.into();
                                am.last_status = Set(Some("error".to_string()));
                                am.last_error = Set(Some(safe_err));
                                am.updated_at = Set(now);
                                am.update(tx).await?;
                            }
                            Ok::<(), CoreError>(())
                        })
                    })
                    .await;
                Ok(NotificationDispatchOutcome {
                    channel_id,
                    channel_name: row.name.clone(),
                    ok: false,
                    error: Some(safe_err),
                })
            }
        }
    }
}

/// Outbox consumer for `OUTBOX_TOPIC_NOTIFICATION_DISPATCH`.
pub struct NotificationOutboxHandler {
    service: NotificationService,
}

impl NotificationOutboxHandler {
    pub fn new(service: NotificationService) -> Self {
        Self { service }
    }

    fn parse_event(raw: &str) -> NotificationEvent {
        match raw.trim().to_ascii_lowercase().as_str() {
            "grab" | "on_grab" => NotificationEvent::Grab,
            "import" | "on_import" => NotificationEvent::Import,
            "upgrade" | "on_upgrade" => NotificationEvent::Upgrade,
            "rename" | "on_rename" => NotificationEvent::Rename,
            "delete" | "on_delete" => NotificationEvent::Delete,
            "download_failed" | "on_download_failed" | "failed" => {
                NotificationEvent::DownloadFailed
            }
            "health_issue" | "on_health_issue" => NotificationEvent::HealthIssue,
            "test" => NotificationEvent::Test,
            _ => NotificationEvent::Import,
        }
    }
}

#[async_trait]
impl OutboxHandler for NotificationOutboxHandler {
    async fn dispatch(&self, topic: &str, payload: &Value) -> Result<(), anyhow::Error> {
        if topic != OUTBOX_TOPIC_NOTIFICATION_DISPATCH {
            return Ok(());
        }
        let event_str = payload
            .get("event")
            .and_then(Value::as_str)
            .unwrap_or("import");
        let event = Self::parse_event(event_str);
        let title = payload
            .get("title")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| format!("Marquee: {}", event.as_str()));
        let message = payload
            .get("message")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| {
                let release = payload
                    .get("release_title")
                    .or_else(|| payload.get("source_title"))
                    .and_then(Value::as_str);
                let quality = payload.get("quality").and_then(Value::as_str);
                match (release, quality) {
                    (Some(r), Some(q)) => format!("{title} ({q}) — {r}"),
                    (Some(r), None) => format!("{title} — {r}"),
                    (None, Some(q)) => format!("{title} ({q})"),
                    (None, None) => format!("Event '{}' for {title}", event.as_str()),
                }
            });

        let notif = NotificationPayload::new(event, title, message, Some(payload.clone()));

        if let Some(cid) = payload.get("channel_id").and_then(Value::as_i64) {
            let row = notification_channels::Entity::find_by_id(cid)
                .one(self.service.db.read().conn())
                .await?;
            if let Some(row) = row {
                let outcome = self.service.send_row(&row, &notif).await?;
                if !outcome.ok {
                    anyhow::bail!(
                        "Notification delivery failed: {}: {}",
                        outcome.channel_name,
                        outcome.error.as_deref().unwrap_or("unknown error")
                    );
                }
            }
            return Ok(());
        }

        let outcomes = self.service.dispatch_event(&notif).await?;
        let succeeded = outcomes.iter().filter(|o| o.ok).count();
        let failed: Vec<&NotificationDispatchOutcome> =
            outcomes.iter().filter(|o| !o.ok).collect();
        if failed.is_empty() {
            return Ok(());
        }

        if succeeded > 0 {
            let failed_ids: Vec<i64> = failed.iter().map(|o| o.channel_id.as_i64()).collect();
            let base_payload = payload.clone();
            self.service
                .db
                .write_tx(|tx| {
                    let failed_ids = failed_ids.clone();
                    let base_payload = base_payload.clone();
                    Box::pin(async move {
                        for cid in failed_ids {
                            let mut targeted = base_payload.clone();
                            if let Some(obj) = targeted.as_object_mut() {
                                obj.insert("channel_id".to_string(), Value::from(cid));
                            }
                            crate::outbox::OutboxDispatcher::enqueue_in_tx(
                                tx,
                                crate::outbox::OutboxEventInput {
                                    topic: OUTBOX_TOPIC_NOTIFICATION_DISPATCH.to_string(),
                                    dedup_key: None,
                                    payload: targeted,
                                },
                            )
                            .await?;
                        }
                        Ok::<(), CoreError>(())
                    })
                })
                .await?;
            return Ok(());
        }

        let failures: Vec<String> = failed
            .iter()
            .map(|o| {
                format!(
                    "{}: {}",
                    o.channel_name,
                    o.error.as_deref().unwrap_or("unknown error")
                )
            })
            .collect();
        anyhow::bail!("Notification delivery failed: {}", failures.join("; "));
    }
}

fn validate_webhook_url(raw: &str, field: &str) -> Result<(), CoreError> {
    let parsed = url::Url::parse(raw)
        .map_err(|e| CoreError::validation(format!("Invalid URL: {e}"), Some(field)))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(CoreError::validation(
            "Webhook URL must use http or https",
            Some(field),
        ));
    }
    if parsed.host_str().is_none() {
        return Err(CoreError::validation(
            "Webhook URL must include a host",
            Some(field),
        ));
    }
    marquee_integrations::http::reject_cloud_metadata_url(raw)
        .map_err(|e| CoreError::validation(e.to_string(), Some(field)))?;
    Ok(())
}
