use std::collections::{BTreeSet, HashMap};
use std::time::Duration;

use chrono::{DateTime, Utc};
use moka::future::Cache;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectionTrait, DatabaseTransaction, EntityTrait,
    PaginatorTrait, QueryFilter, QueryOrder, Set,
};
use serde::{Deserialize, Serialize};

use marquee_db::{
    DbPools,
    entities::{
        api_keys, audit_logs, role_permissions, roles, sessions, user_permission_overrides,
        user_roles, users,
    },
};
use marquee_domain::{ApiKeyId, PermissionEffect, SessionId, UserId};

use crate::crypto::{generate_opaque_token, hash_password, sha256_hex, verify_password};
use crate::error::{CoreError, is_unique_violation};

pub const ROLE_ADMIN: &str = "Admin";
pub const ROLE_MODERATOR: &str = "Moderator";
pub const ROLE_USER: &str = "User";
pub const ROLE_VIEWER: &str = "Viewer";

pub const ALL_PERMISSIONS: &[&str] = &[
    "library.view",
    "library.manage",
    "library.delete",
    "calendar.view",
    "queue.view",
    "queue.manage",
    "system.settings",
    "system.users",
    "system.audit",
];

// Precomputed valid Argon2id PHC string used strictly to equalize latency on missing/disabled users.
const DUMMY_PASSWORD_HASH: &str =
    "$argon2id$v=19$m=19456,t=2,p=1$c29tZXNhbHRmb3J0aW1pbmc$AAAAAAAAAAAAAAAAAAAAAA";

const SESSION_LIFETIME_DAYS: i64 = 30;
const API_KEY_PREFIX: &str = "mqk_";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthPrincipal {
    pub user_id: UserId,
    pub username: String,
    pub email: Option<String>,
    pub roles: Vec<String>,
    pub permissions: BTreeSet<String>,
}

impl AuthPrincipal {
    pub fn has_permission(&self, perm: &str) -> bool {
        self.permissions.contains(perm)
    }

    pub fn require_permission(&self, perm: &str) -> Result<(), CoreError> {
        if self.has_permission(perm) {
            Ok(())
        } else {
            Err(CoreError::Forbidden(format!(
                "Missing required permission '{perm}'"
            )))
        }
    }
}

#[derive(Debug, Clone)]
pub struct SetupRequest {
    pub username: String,
    pub email: Option<String>,
    pub password: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ApiKeySummary {
    pub id: ApiKeyId,
    pub name: String,
    pub key_prefix: String,
    pub scopes: Option<Vec<String>>,
    pub last_used_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

#[derive(Clone)]
struct CachedSession {
    principal: AuthPrincipal,
    expires_at: DateTime<Utc>,
}

#[derive(Clone)]
pub struct SessionStore {
    cache: Cache<String, CachedSession>,
}

impl SessionStore {
    pub fn new() -> Self {
        Self {
            cache: Cache::builder()
                .max_capacity(2048)
                .time_to_live(Duration::from_secs(300))
                .build(),
        }
    }

    pub async fn invalidate(&self, token_hash: &str) {
        self.cache.invalidate(token_hash).await;
    }

    pub async fn invalidate_all(&self) {
        self.cache.invalidate_all();
    }
}

impl Default for SessionStore {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone)]
pub struct AuthService {
    db: DbPools,
    sessions: SessionStore,
    api_key_touch_cache: Cache<i64, ()>,
}

impl AuthService {
    pub fn new(db: DbPools) -> Self {
        Self {
            db,
            sessions: SessionStore::new(),
            api_key_touch_cache: Cache::builder()
                .max_capacity(4096)
                .time_to_live(Duration::from_secs(300))
                .build(),
        }
    }

    pub fn sessions(&self) -> &SessionStore {
        &self.sessions
    }

    pub async fn is_initialized(&self) -> Result<bool, CoreError> {
        let count = users::Entity::find().count(self.db.read().conn()).await?;
        Ok(count > 0)
    }

    pub async fn initial_setup(
        &self,
        req: SetupRequest,
        ip: Option<String>,
        ua: Option<String>,
    ) -> Result<(AuthPrincipal, String), CoreError> {
        let username = req.username.trim().to_string();
        if username.is_empty() || username.len() > 64 {
            return Err(CoreError::validation(
                "Username must be between 1 and 64 characters",
                Some("username"),
            ));
        }
        if req.password.len() < 8 {
            return Err(CoreError::validation(
                "Password must be at least 8 characters",
                Some("password"),
            ));
        }
        let email = req
            .email
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        let pw_hash = hash_password(&req.password)
            .map_err(|e| CoreError::validation(e.to_string(), Some("password")))?;
        let raw_token = generate_opaque_token();
        let token_hash = sha256_hex(&raw_token);
        let session_id = SessionId::new_v4();
        let user_id = UserId::new_v7();
        let now = Utc::now();
        let now_fixed = now.fixed_offset();
        let expires_at = (now + chrono::Duration::days(SESSION_LIFETIME_DAYS)).fixed_offset();

        let principal = self
            .db
            .write_tx(|tx| {
                let username = username.clone();
                let email = email.clone();
                let pw_hash = pw_hash.clone();
                let token_hash = token_hash.clone();
                let ip = ip.clone();
                let ua = ua.clone();
                Box::pin(async move {
                    if users::Entity::find().count(tx).await? > 0 {
                        return Err(CoreError::Conflict(
                            "Initial setup has already been completed".to_string(),
                        ));
                    }

                    let admin_role = roles::Entity::find()
                        .filter(roles::Column::Name.eq(ROLE_ADMIN))
                        .one(tx)
                        .await?
                        .ok_or_else(|| {
                            CoreError::Internal(anyhow::anyhow!("Built-in Admin role not seeded"))
                        })?;

                    let user = users::ActiveModel {
                        id: Set(user_id.to_string()),
                        username: Set(username),
                        email: Set(email),
                        password_hash: Set(Some(pw_hash)),
                        disabled: Set(false),
                        preferences_json: Set("{}".to_string()),
                        created_at: Set(now_fixed),
                        updated_at: Set(now_fixed),
                    }
                    .insert(tx)
                    .await
                    .map_err(|e| {
                        if is_unique_violation(&e) {
                            CoreError::Conflict("Username or email already exists".to_string())
                        } else {
                            CoreError::from(e)
                        }
                    })?;

                    user_roles::ActiveModel {
                        user_id: Set(user.id.clone()),
                        role_id: Set(admin_role.id),
                        source: Set("local".to_string()),
                    }
                    .insert(tx)
                    .await?;

                    sessions::ActiveModel {
                        id: Set(session_id.to_string()),
                        user_id: Set(user.id.clone()),
                        token_hash: Set(token_hash),
                        user_agent: Set(ua.clone()),
                        ip_address: Set(ip.clone()),
                        expires_at: Set(expires_at),
                        created_at: Set(now_fixed),
                    }
                    .insert(tx)
                    .await?;

                    record_audit_tx(
                        tx,
                        Some(&user.id),
                        "auth.setup",
                        Some("local"),
                        ip.as_deref(),
                        ua.as_deref(),
                        None,
                    )
                    .await?;

                    load_principal_conn(tx, &user).await
                })
            })
            .await?;

        self.sessions
            .cache
            .insert(
                token_hash,
                CachedSession {
                    principal: principal.clone(),
                    expires_at: expires_at.with_timezone(&Utc),
                },
            )
            .await;

        Ok((principal, raw_token))
    }

    pub async fn login_local(
        &self,
        username: &str,
        password: &str,
        ip: Option<String>,
        ua: Option<String>,
    ) -> Result<(AuthPrincipal, String), CoreError> {
        let trimmed = username.trim();
        let found = users::Entity::find()
            .filter(users::Column::Username.eq(trimmed))
            .one(self.db.read().conn())
            .await?;

        let Some(user) = found else {
            let _ = verify_password(password, DUMMY_PASSWORD_HASH);
            return Err(CoreError::Unauthorized(
                "Invalid username or password".to_string(),
            ));
        };

        let Some(ref pw_hash) = user.password_hash else {
            let _ = verify_password(password, DUMMY_PASSWORD_HASH);
            return Err(CoreError::Unauthorized(
                "Invalid username or password".to_string(),
            ));
        };

        if !verify_password(password, pw_hash) {
            let uid = user.id.clone();
            let _ = self
                .db
                .write_tx(|tx| {
                    let uid = uid.clone();
                    let ip = ip.clone();
                    let ua = ua.clone();
                    Box::pin(async move {
                        record_audit_tx(
                            tx,
                            Some(&uid),
                            "auth.login_failed",
                            Some("local"),
                            ip.as_deref(),
                            ua.as_deref(),
                            None,
                        )
                        .await
                    })
                })
                .await;
            return Err(CoreError::Unauthorized(
                "Invalid username or password".to_string(),
            ));
        }

        if user.disabled {
            return Err(CoreError::Forbidden("Account is disabled".to_string()));
        }

        let raw_token = generate_opaque_token();
        let token_hash = sha256_hex(&raw_token);
        let session_id = SessionId::new_v4();
        let now = Utc::now();
        let now_fixed = now.fixed_offset();
        let expires_at = (now + chrono::Duration::days(SESSION_LIFETIME_DAYS)).fixed_offset();

        let principal = self
            .db
            .write_tx(|tx| {
                let user = user.clone();
                let token_hash = token_hash.clone();
                let ip = ip.clone();
                let ua = ua.clone();
                Box::pin(async move {
                    sessions::ActiveModel {
                        id: Set(session_id.to_string()),
                        user_id: Set(user.id.clone()),
                        token_hash: Set(token_hash),
                        user_agent: Set(ua.clone()),
                        ip_address: Set(ip.clone()),
                        expires_at: Set(expires_at),
                        created_at: Set(now_fixed),
                    }
                    .insert(tx)
                    .await?;

                    record_audit_tx(
                        tx,
                        Some(&user.id),
                        "auth.login",
                        Some("local"),
                        ip.as_deref(),
                        ua.as_deref(),
                        None,
                    )
                    .await?;

                    load_principal_conn(tx, &user).await
                })
            })
            .await?;

        self.sessions
            .cache
            .insert(
                token_hash,
                CachedSession {
                    principal: principal.clone(),
                    expires_at: expires_at.with_timezone(&Utc),
                },
            )
            .await;

        Ok((principal, raw_token))
    }

    pub async fn logout(&self, raw_token: &str) -> Result<(), CoreError> {
        let token_hash = sha256_hex(raw_token);
        let hash_clone = token_hash.clone();
        self.db
            .write_tx(|tx| {
                let h = hash_clone.clone();
                Box::pin(async move {
                    sessions::Entity::delete_many()
                        .filter(sessions::Column::TokenHash.eq(h))
                        .exec(tx)
                        .await?;
                    Ok::<(), CoreError>(())
                })
            })
            .await?;
        self.sessions.invalidate(&token_hash).await;
        Ok(())
    }

    pub async fn authenticate_session(&self, raw_token: &str) -> Result<AuthPrincipal, CoreError> {
        let token_hash = sha256_hex(raw_token);
        let now = Utc::now();

        if let Some(cached) = self.sessions.cache.get(&token_hash).await {
            if cached.expires_at > now {
                return Ok(cached.principal);
            }
            self.sessions.invalidate(&token_hash).await;
        }

        let Some(sess) = sessions::Entity::find()
            .filter(sessions::Column::TokenHash.eq(&token_hash))
            .one(self.db.read().conn())
            .await?
        else {
            return Err(CoreError::Unauthorized("Invalid or expired session".to_string()));
        };

        let expires_at = sess.expires_at.with_timezone(&Utc);
        if expires_at <= now {
            return Err(CoreError::Unauthorized("Session expired".to_string()));
        }

        let Some(user) = users::Entity::find_by_id(&sess.user_id)
            .one(self.db.read().conn())
            .await?
        else {
            return Err(CoreError::Unauthorized("Session user not found".to_string()));
        };

        if user.disabled {
            return Err(CoreError::Forbidden("Account is disabled".to_string()));
        }

        let principal = load_principal_conn(self.db.read().conn(), &user).await?;
        self.sessions
            .cache
            .insert(
                token_hash,
                CachedSession {
                    principal: principal.clone(),
                    expires_at,
                },
            )
            .await;

        Ok(principal)
    }

    pub async fn create_api_key(
        &self,
        user_id: UserId,
        name: &str,
        scopes: Option<Vec<String>>,
    ) -> Result<(ApiKeySummary, String), CoreError> {
        let clean_name = name.trim();
        if clean_name.is_empty() || clean_name.len() > 128 {
            return Err(CoreError::validation(
                "API key name must be between 1 and 128 characters",
                Some("name"),
            ));
        }

        let clean_scopes = scopes.map(|list| {
            list.into_iter()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
        });
        if let Some(ref s) = clean_scopes {
            for perm in s {
                if !ALL_PERMISSIONS.contains(&perm.as_str()) {
                    return Err(CoreError::validation(
                        format!("Unknown permission scope '{perm}'"),
                        Some("scopes"),
                    ));
                }
            }
        }

        let raw_key = format!("{API_KEY_PREFIX}{}", generate_opaque_token());
        let key_prefix: String = raw_key.chars().take(12).collect();
        let key_hash = sha256_hex(&raw_key);
        let scopes_json = clean_scopes
            .as_ref()
            .filter(|s| !s.is_empty())
            .map(serde_json::to_string)
            .transpose()
            .map_err(|e| CoreError::Internal(e.into()))?;
        let now = Utc::now().fixed_offset();

        let inserted = self
            .db
            .write_tx(|tx| {
                let uid = user_id.to_string();
                let name = clean_name.to_string();
                let prefix = key_prefix.clone();
                let hash = key_hash.clone();
                let scopes_json = scopes_json.clone();
                Box::pin(async move {
                    let row = api_keys::ActiveModel {
                        user_id: Set(uid.clone()),
                        name: Set(name),
                        key_prefix: Set(prefix),
                        key_hash: Set(hash),
                        scopes_json: Set(scopes_json),
                        last_used_at: Set(None),
                        created_at: Set(now),
                        ..Default::default()
                    }
                    .insert(tx)
                    .await?;
                    record_audit_tx(
                        tx,
                        Some(&uid),
                        "api_key.created",
                        None,
                        None,
                        None,
                        Some(serde_json::json!({ "api_key_id": row.id, "name": row.name })),
                    )
                    .await?;
                    Ok::<_, CoreError>(row)
                })
            })
            .await?;

        Ok((
            ApiKeySummary {
                id: ApiKeyId::new(inserted.id),
                name: inserted.name,
                key_prefix: inserted.key_prefix,
                scopes: clean_scopes.filter(|s| !s.is_empty()),
                last_used_at: None,
                created_at: inserted.created_at.with_timezone(&Utc),
            },
            raw_key,
        ))
    }

    pub async fn list_api_keys(&self, user_id: UserId) -> Result<Vec<ApiKeySummary>, CoreError> {
        let rows = api_keys::Entity::find()
            .filter(api_keys::Column::UserId.eq(user_id.to_string()))
            .order_by_desc(api_keys::Column::CreatedAt)
            .all(self.db.read().conn())
            .await?;

        Ok(rows
            .into_iter()
            .map(|r| ApiKeySummary {
                id: ApiKeyId::new(r.id),
                name: r.name,
                key_prefix: r.key_prefix,
                scopes: r
                    .scopes_json
                    .as_deref()
                    .and_then(|s| serde_json::from_str::<Vec<String>>(s).ok()),
                last_used_at: r.last_used_at.map(|dt| dt.with_timezone(&Utc)),
                created_at: r.created_at.with_timezone(&Utc),
            })
            .collect())
    }

    pub async fn delete_api_key(&self, user_id: UserId, id: ApiKeyId) -> Result<(), CoreError> {
        self.db
            .write_tx(|tx| {
                let uid = user_id.to_string();
                Box::pin(async move {
                    let res = api_keys::Entity::delete_many()
                        .filter(api_keys::Column::Id.eq(id.as_i64()))
                        .filter(api_keys::Column::UserId.eq(&uid))
                        .exec(tx)
                        .await?;
                    if res.rows_affected == 0 {
                        return Err(CoreError::NotFound("API key not found".to_string()));
                    }
                    record_audit_tx(
                        tx,
                        Some(&uid),
                        "api_key.deleted",
                        None,
                        None,
                        None,
                        Some(serde_json::json!({ "api_key_id": id.as_i64() })),
                    )
                    .await?;
                    Ok(())
                })
            })
            .await
    }

    pub async fn authenticate_api_key(&self, raw_key: &str) -> Result<AuthPrincipal, CoreError> {
        let hash = sha256_hex(raw_key.trim());
        let Some(key_row) = api_keys::Entity::find()
            .filter(api_keys::Column::KeyHash.eq(&hash))
            .one(self.db.read().conn())
            .await?
        else {
            return Err(CoreError::Unauthorized("Invalid API key".to_string()));
        };

        let Some(user) = users::Entity::find_by_id(&key_row.user_id)
            .one(self.db.read().conn())
            .await?
        else {
            return Err(CoreError::Unauthorized("API key owner not found".to_string()));
        };
        if user.disabled {
            return Err(CoreError::Forbidden("Account is disabled".to_string()));
        }

        let mut principal = load_principal_conn(self.db.read().conn(), &user).await?;
        if let Some(scopes_raw) = key_row.scopes_json.as_deref()
            && let Ok(scopes) = serde_json::from_str::<Vec<String>>(scopes_raw)
            && !scopes.is_empty()
        {
            let allowed: BTreeSet<String> = scopes.into_iter().collect();
            principal.permissions.retain(|p| allowed.contains(p));
        }

        if self.api_key_touch_cache.get(&key_row.id).await.is_none() {
            self.api_key_touch_cache.insert(key_row.id, ()).await;
            let key_id = key_row.id;
            let now = Utc::now().fixed_offset();
            let _ = self
                .db
                .write_tx(|tx| {
                    Box::pin(async move {
                        if let Some(row) = api_keys::Entity::find_by_id(key_id).one(tx).await? {
                            let mut active: api_keys::ActiveModel = row.into();
                            active.last_used_at = Set(Some(now));
                            active.update(tx).await?;
                        }
                        Ok::<(), sea_orm::DbErr>(())
                    })
                })
                .await;
        }

        Ok(principal)
    }

    pub async fn cleanup_expired_sessions(&self) -> Result<u64, CoreError> {
        let now = Utc::now().fixed_offset();
        let affected = self
            .db
            .write_tx(|tx| {
                Box::pin(async move {
                    let res = sessions::Entity::delete_many()
                        .filter(sessions::Column::ExpiresAt.lte(now))
                        .exec(tx)
                        .await?;
                    Ok::<u64, CoreError>(res.rows_affected)
                })
            })
            .await?;
        Ok(affected)
    }

    pub async fn prune_audit_logs(&self, older_than_days: i64) -> Result<u64, CoreError> {
        let cutoff = (Utc::now() - chrono::Duration::days(older_than_days)).fixed_offset();
        let affected = self
            .db
            .write_tx(|tx| {
                Box::pin(async move {
                    let res = audit_logs::Entity::delete_many()
                        .filter(audit_logs::Column::CreatedAt.lt(cutoff))
                        .exec(tx)
                        .await?;
                    Ok::<u64, CoreError>(res.rows_affected)
                })
            })
            .await?;
        Ok(affected)
    }
}

pub async fn ensure_not_last_admin(
    tx: &DatabaseTransaction,
    target_user_id: UserId,
) -> Result<(), CoreError> {
    let Some(target_user) = users::Entity::find_by_id(target_user_id.to_string())
        .one(tx)
        .await?
    else {
        return Ok(());
    };
    if target_user.disabled {
        return Ok(());
    }

    let Some(admin_role) = roles::Entity::find()
        .filter(roles::Column::Name.eq(ROLE_ADMIN))
        .one(tx)
        .await?
    else {
        return Ok(());
    };

    let target_has_admin = user_roles::Entity::find()
        .filter(user_roles::Column::UserId.eq(&target_user.id))
        .filter(user_roles::Column::RoleId.eq(admin_role.id))
        .one(tx)
        .await?
        .is_some();
    if !target_has_admin {
        return Ok(());
    }

    let admin_links = user_roles::Entity::find()
        .filter(user_roles::Column::RoleId.eq(admin_role.id))
        .all(tx)
        .await?;
    let mut admin_ids: Vec<String> = admin_links.into_iter().map(|l| l.user_id).collect();
    admin_ids.sort();
    admin_ids.dedup();

    if admin_ids.is_empty() {
        return Ok(());
    }

    let active_admins = users::Entity::find()
        .filter(users::Column::Id.is_in(admin_ids))
        .filter(users::Column::Disabled.eq(false))
        .count(tx)
        .await?;

    if active_admins <= 1 {
        return Err(CoreError::Conflict(
            "Cannot delete, disable, or demote the last active Admin user".to_string(),
        ));
    }
    Ok(())
}

async fn load_principal_conn<C: ConnectionTrait>(
    conn: &C,
    user: &users::Model,
) -> Result<AuthPrincipal, CoreError> {
    let user_id: UserId = user
        .id
        .parse()
        .map_err(|e| CoreError::Internal(anyhow::anyhow!("invalid user UUID '{}': {e}", user.id)))?;

    let links = user_roles::Entity::find()
        .filter(user_roles::Column::UserId.eq(&user.id))
        .all(conn)
        .await?;

    let role_ids: Vec<i64> = links.into_iter().map(|l| l.role_id).collect();
    let assigned_roles = if role_ids.is_empty() {
        Vec::new()
    } else {
        roles::Entity::find()
            .filter(roles::Column::Id.is_in(role_ids.clone()))
            .all(conn)
            .await?
    };

    let role_perms = if role_ids.is_empty() {
        Vec::new()
    } else {
        role_permissions::Entity::find()
            .filter(role_permissions::Column::RoleId.is_in(role_ids))
            .all(conn)
            .await?
    };

    let mut perms_by_role: HashMap<i64, Vec<String>> = HashMap::new();
    for rp in role_perms {
        perms_by_role
            .entry(rp.role_id)
            .or_default()
            .push(rp.permission);
    }

    let mut is_system_admin = false;
    let mut permissions = BTreeSet::new();
    let mut role_names = Vec::with_capacity(assigned_roles.len());

    for role in &assigned_roles {
        role_names.push(role.name.clone());
        if role.is_system && role.name == ROLE_ADMIN {
            is_system_admin = true;
            for p in ALL_PERMISSIONS {
                permissions.insert((*p).to_string());
            }
        } else if let Some(list) = perms_by_role.get(&role.id) {
            for p in list {
                permissions.insert(p.clone());
            }
        }
    }

    let overrides = user_permission_overrides::Entity::find()
        .filter(user_permission_overrides::Column::UserId.eq(&user.id))
        .all(conn)
        .await?;
    for ov in overrides {
        match ov.effect.parse::<PermissionEffect>() {
            Ok(PermissionEffect::Grant) => {
                permissions.insert(ov.permission);
            }
            Ok(PermissionEffect::Deny) if !is_system_admin => {
                permissions.remove(&ov.permission);
            }
            _ => {}
        }
    }

    Ok(AuthPrincipal {
        user_id,
        username: user.username.clone(),
        email: user.email.clone(),
        roles: role_names,
        permissions,
    })
}

async fn record_audit_tx(
    tx: &DatabaseTransaction,
    user_id: Option<&str>,
    event_type: &str,
    provider: Option<&str>,
    ip_address: Option<&str>,
    user_agent: Option<&str>,
    details: Option<serde_json::Value>,
) -> Result<(), CoreError> {
    let details_json = details
        .map(|v| serde_json::to_string(&v))
        .transpose()
        .map_err(|e| CoreError::Internal(e.into()))?;
    audit_logs::ActiveModel {
        user_id: Set(user_id.map(str::to_string)),
        event_type: Set(event_type.to_string()),
        provider: Set(provider.map(str::to_string)),
        ip_address: Set(ip_address.map(str::to_string)),
        user_agent: Set(user_agent.map(str::to_string)),
        details_json: Set(details_json),
        created_at: Set(Utc::now().fixed_offset()),
        ..Default::default()
    }
    .insert(tx)
    .await?;
    Ok(())
}
