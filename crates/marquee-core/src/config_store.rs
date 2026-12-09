use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use moka::future::Cache;
use sea_orm::{EntityTrait, Set, sea_query::OnConflict};
use secrecy::{ExposeSecret, SecretString};
use serde::{Serialize, de::DeserializeOwned};

use marquee_db::{DbPools, entities::settings};

use crate::crypto::SecretKey;
use crate::error::CoreError;

#[derive(Clone, Debug)]
struct CachedSetting {
    schema_version: i32,
    value_text: String,
    encrypted: bool,
}

/// Instance-owned cached configuration store over the `settings` table.
#[derive(Clone)]
pub struct ConfigStore {
    db: DbPools,
    secret_key: Arc<SecretKey>,
    cache: Cache<String, Option<CachedSetting>>,
}

impl ConfigStore {
    pub fn new(db: DbPools, secret_key: Arc<SecretKey>) -> Self {
        let cache = Cache::builder()
            .max_capacity(512)
            .time_to_live(Duration::from_secs(300))
            .build();
        Self {
            db,
            secret_key,
            cache,
        }
    }

    async fn load_entry(&self, key: &str) -> Result<Option<CachedSetting>, CoreError> {
        if let Some(cached) = self.cache.get(key).await {
            return Ok(cached);
        }

        let row = settings::Entity::find_by_id(key)
            .one(self.db.read().conn())
            .await?;

        let entry = row.map(|r| CachedSetting {
            schema_version: r.schema_version,
            value_text: r.value_text,
            encrypted: r.encrypted,
        });
        self.cache.insert(key.to_string(), entry.clone()).await;
        Ok(entry)
    }

    pub async fn get_raw(&self, key: &str) -> Result<Option<String>, CoreError> {
        let Some(entry) = self.load_entry(key).await? else {
            return Ok(None);
        };
        if entry.encrypted {
            return Err(CoreError::Internal(anyhow::anyhow!(
                "setting '{key}' is encrypted; call get_secret"
            )));
        }
        Ok(Some(entry.value_text))
    }

    pub async fn get_secret(&self, key: &str) -> Result<Option<SecretString>, CoreError> {
        let Some(entry) = self.load_entry(key).await? else {
            return Ok(None);
        };
        if entry.encrypted {
            let dec = self.secret_key.decrypt(&entry.value_text)?;
            Ok(Some(dec))
        } else {
            Ok(Some(SecretString::from(entry.value_text)))
        }
    }

    pub async fn set_raw(
        &self,
        key: &str,
        value: &str,
        schema_version: i32,
    ) -> Result<(), CoreError> {
        self.upsert(key, value.to_string(), false, schema_version)
            .await
    }

    pub async fn set_secret(
        &self,
        key: &str,
        secret: &SecretString,
        schema_version: i32,
    ) -> Result<(), CoreError> {
        let encrypted = self.secret_key.encrypt(secret.expose_secret())?;
        self.upsert(key, encrypted, true, schema_version).await
    }

    pub async fn get_json<T: DeserializeOwned>(
        &self,
        key: &str,
    ) -> Result<Option<(i32, T)>, CoreError> {
        let Some(entry) = self.load_entry(key).await? else {
            return Ok(None);
        };
        let raw = if entry.encrypted {
            self.secret_key
                .decrypt(&entry.value_text)?
                .expose_secret()
                .to_string()
        } else {
            entry.value_text
        };
        let parsed: T = serde_json::from_str(&raw)
            .map_err(|e| CoreError::Internal(anyhow::anyhow!("invalid JSON setting '{key}': {e}")))?;
        Ok(Some((entry.schema_version, parsed)))
    }

    pub async fn set_json<T: Serialize>(
        &self,
        key: &str,
        value: &T,
        schema_version: i32,
    ) -> Result<(), CoreError> {
        let raw = serde_json::to_string(value)
            .map_err(|e| CoreError::Internal(anyhow::anyhow!("failed serializing setting '{key}': {e}")))?;
        self.upsert(key, raw, false, schema_version).await
    }

    pub async fn delete(&self, key: &str) -> Result<(), CoreError> {
        let key_owned = key.to_string();
        self.db
            .write_tx(|tx| {
                let k = key_owned.clone();
                Box::pin(async move {
                    settings::Entity::delete_by_id(&k).exec(tx).await?;
                    Ok::<(), CoreError>(())
                })
            })
            .await?;
        self.cache.invalidate(key).await;
        Ok(())
    }

    async fn upsert(
        &self,
        key: &str,
        value_text: String,
        encrypted: bool,
        schema_version: i32,
    ) -> Result<(), CoreError> {
        let key_owned = key.to_string();
        let now = Utc::now().fixed_offset();
        let entry = CachedSetting {
            schema_version,
            value_text: value_text.clone(),
            encrypted,
        };

        self.db
            .write_tx(|tx| {
                let k = key_owned.clone();
                let v = value_text.clone();
                Box::pin(async move {
                    let model = settings::ActiveModel {
                        key: Set(k),
                        schema_version: Set(schema_version),
                        value_text: Set(v),
                        encrypted: Set(encrypted),
                        updated_at: Set(now),
                    };
                    settings::Entity::insert(model)
                        .on_conflict(
                            OnConflict::column(settings::Column::Key)
                                .update_columns([
                                    settings::Column::SchemaVersion,
                                    settings::Column::ValueText,
                                    settings::Column::Encrypted,
                                    settings::Column::UpdatedAt,
                                ])
                                .to_owned(),
                        )
                        .exec_without_returning(tx)
                        .await?;
                    Ok::<(), CoreError>(())
                })
            })
            .await?;

        self.cache.insert(key.to_string(), Some(entry)).await;
        Ok(())
    }
}
