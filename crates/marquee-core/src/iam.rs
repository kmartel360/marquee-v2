use std::collections::{BTreeSet, HashMap};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, EntityTrait, PaginatorTrait, QueryFilter, QueryOrder,
    QuerySelect, Set,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use marquee_db::{
    DbPools,
    entities::{
        audit_logs, role_permissions, roles, sessions, user_identities, user_permission_overrides,
        user_roles, users,
    },
};
use marquee_domain::{
    AuditLogId, PermissionEffect, RoleId, SessionId, UserId, UserIdentityId,
    permissions::{
        ALL_PERMISSIONS, PermissionOverride, ROLE_ADMIN, RolePolicy, compute_effective_permissions,
    },
};

use crate::auth::{
    AuditContext, AuthService, ensure_not_last_admin, load_principal_conn, record_audit_tx,
};
use crate::error::{CoreError, is_unique_violation};
use crate::jobs::{JobContext, JobHandler};

pub const JOB_SESSION_CLEANUP: &str = "session_cleanup";
pub const JOB_AUDIT_LOG_PRUNING: &str = "audit_log_pruning";
const MAX_EMAIL_LEN: usize = 254;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserIdentityView {
    pub id: UserIdentityId,
    pub provider: String,
    pub provider_subject: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PermissionOverrideInput {
    pub permission: String,
    pub effect: PermissionEffect,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserView {
    pub id: UserId,
    pub username: String,
    pub email: Option<String>,
    pub disabled: bool,
    pub has_local_password: bool,
    pub roles: Vec<String>,
    pub permissions: BTreeSet<String>,
    pub overrides: Vec<PermissionOverrideInput>,
    pub identities: Vec<UserIdentityView>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CreateUserInput {
    pub username: String,
    pub email: Option<String>,
    pub password: Option<String>,
    #[serde(default)]
    pub role_ids: Vec<RoleId>,
    #[serde(default)]
    pub disabled: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UpdateUserInput {
    pub username: Option<String>,
    pub email: Option<Option<String>>,
    pub password: Option<String>,
    pub role_ids: Option<Vec<RoleId>>,
    pub disabled: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoleView {
    pub id: RoleId,
    pub name: String,
    pub description: Option<String>,
    pub is_system: bool,
    pub permissions: Vec<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SaveRoleInput {
    pub name: String,
    pub description: Option<String>,
    #[serde(default)]
    pub permissions: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionView {
    pub id: SessionId,
    pub user_id: UserId,
    pub ip_address: Option<String>,
    pub user_agent: Option<String>,
    pub expires_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct AuditLogFilter {
    pub user_id: Option<UserId>,
    pub event_type: Option<String>,
    pub page: Option<u64>,
    pub page_size: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditLogView {
    pub id: AuditLogId,
    pub user_id: Option<String>,
    pub event_type: String,
    pub provider: Option<String>,
    pub ip_address: Option<String>,
    pub user_agent: Option<String>,
    pub details: Option<Value>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditLogPageResponse {
    pub items: Vec<AuditLogView>,
    pub total: u64,
    pub page: u64,
    pub page_size: u64,
    pub has_more: bool,
}

#[derive(Clone)]
pub struct IamService {
    db: DbPools,
    auth: AuthService,
}

impl IamService {
    pub fn new(db: DbPools, auth: AuthService) -> Self {
        Self { db, auth }
    }

    fn validate_permissions(perms: &[String]) -> Result<Vec<String>, CoreError> {
        let mut out = BTreeSet::new();
        for p in perms {
            let trimmed = p.trim();
            if !ALL_PERMISSIONS.contains(&trimmed) {
                return Err(CoreError::validation(
                    format!("Unknown permission '{trimmed}'"),
                    Some("permissions"),
                ));
            }
            out.insert(trimmed.to_string());
        }
        Ok(out.into_iter().collect())
    }

    async fn build_user_view(&self, user: &users::Model) -> Result<UserView, CoreError> {
        let conn = self.db.read().conn();
        let principal = load_principal_conn(conn, user).await?;
        let ov_rows = user_permission_overrides::Entity::find()
            .filter(user_permission_overrides::Column::UserId.eq(&user.id))
            .all(conn)
            .await?;
        let overrides = ov_rows
            .into_iter()
            .filter_map(|o| {
                o.effect
                    .parse::<PermissionEffect>()
                    .ok()
                    .map(|effect| PermissionOverrideInput {
                        permission: o.permission,
                        effect,
                    })
            })
            .collect();

        let id_rows = user_identities::Entity::find()
            .filter(user_identities::Column::UserId.eq(&user.id))
            .order_by_asc(user_identities::Column::Id)
            .all(conn)
            .await?;
        let identities = id_rows
            .into_iter()
            .map(|r| UserIdentityView {
                id: UserIdentityId::new(r.id),
                provider: r.provider,
                provider_subject: r.provider_subject,
                created_at: r.created_at.with_timezone(&Utc),
            })
            .collect();

        Ok(UserView {
            id: principal.user_id,
            username: user.username.clone(),
            email: user.email.clone(),
            disabled: user.disabled,
            has_local_password: user
                .password_hash
                .as_deref()
                .is_some_and(|s| !s.is_empty()),
            roles: principal.roles,
            permissions: principal.permissions,
            overrides,
            identities,
            created_at: user.created_at.with_timezone(&Utc),
            updated_at: user.updated_at.with_timezone(&Utc),
        })
    }

    pub async fn list_users(&self) -> Result<Vec<UserView>, CoreError> {
        let conn = self.db.read().conn();
        let rows = users::Entity::find()
            .order_by_asc(users::Column::Username)
            .all(conn)
            .await?;
        if rows.is_empty() {
            return Ok(Vec::new());
        }

        // Batch-load all roles, permissions, overrides, and external identities in 5 constant queries.
        let all_roles = roles::Entity::find().all(conn).await?;
        let role_info_by_id: HashMap<i64, (String, bool)> = all_roles
            .into_iter()
            .map(|r| (r.id, (r.name, r.is_system)))
            .collect();

        let all_role_perms = role_permissions::Entity::find().all(conn).await?;
        let mut perms_by_role: HashMap<i64, Vec<String>> = HashMap::new();
        for rp in all_role_perms {
            perms_by_role
                .entry(rp.role_id)
                .or_default()
                .push(rp.permission);
        }

        let all_user_roles = user_roles::Entity::find().all(conn).await?;
        let mut roles_by_user: HashMap<String, Vec<i64>> = HashMap::new();
        for ur in all_user_roles {
            roles_by_user.entry(ur.user_id).or_default().push(ur.role_id);
        }

        let all_overrides = user_permission_overrides::Entity::find().all(conn).await?;
        let mut overrides_by_user: HashMap<String, Vec<PermissionOverrideInput>> = HashMap::new();
        for o in all_overrides {
            if let Ok(effect) = o.effect.parse::<PermissionEffect>() {
                overrides_by_user
                    .entry(o.user_id)
                    .or_default()
                    .push(PermissionOverrideInput {
                        permission: o.permission,
                        effect,
                    });
            }
        }

        let all_identities = user_identities::Entity::find()
            .order_by_asc(user_identities::Column::Id)
            .all(conn)
            .await?;
        let mut identities_by_user: HashMap<String, Vec<UserIdentityView>> = HashMap::new();
        for r in all_identities {
            identities_by_user
                .entry(r.user_id)
                .or_default()
                .push(UserIdentityView {
                    id: UserIdentityId::new(r.id),
                    provider: r.provider,
                    provider_subject: r.provider_subject,
                    created_at: r.created_at.with_timezone(&Utc),
                });
        }

        let mut out = Vec::with_capacity(rows.len());
        for user in rows {
            let uid: UserId = user
                .id
                .parse()
                .map_err(|e| CoreError::Internal(anyhow::anyhow!("Invalid user UUID: {e}")))?;
            let rids = roles_by_user.remove(&user.id).unwrap_or_default();
            let mut role_names = BTreeSet::new();
            let mut role_policies = Vec::with_capacity(rids.len());
            for rid in rids {
                if let Some((name, is_system)) = role_info_by_id.get(&rid) {
                    role_names.insert(name.clone());
                    role_policies.push(RolePolicy {
                        name: name.clone(),
                        is_system: *is_system,
                        permissions: perms_by_role.get(&rid).cloned().unwrap_or_default(),
                    });
                }
            }
            let overrides = overrides_by_user.remove(&user.id).unwrap_or_default();
            let domain_overrides: Vec<PermissionOverride> = overrides
                .iter()
                .map(|ov| PermissionOverride {
                    permission: ov.permission.clone(),
                    effect: ov.effect,
                })
                .collect();
            let effective_perms = compute_effective_permissions(&role_policies, &domain_overrides);
            let identities = identities_by_user.remove(&user.id).unwrap_or_default();
            out.push(UserView {
                id: uid,
                username: user.username,
                email: user.email,
                disabled: user.disabled,
                has_local_password: user
                    .password_hash
                    .as_deref()
                    .is_some_and(|s| !s.is_empty()),
                roles: role_names.into_iter().collect(),
                permissions: effective_perms.into_iter().collect(),
                overrides,
                identities,
                created_at: user.created_at.with_timezone(&Utc),
                updated_at: user.updated_at.with_timezone(&Utc),
            });
        }
        Ok(out)
    }

    pub async fn get_user(&self, id: UserId) -> Result<UserView, CoreError> {
        let user = users::Entity::find_by_id(id.to_string())
            .one(self.db.read().conn())
            .await?
            .ok_or_else(|| CoreError::NotFound(format!("User {id} not found")))?;
        self.build_user_view(&user).await
    }

    pub async fn create_user(
        &self,
        input: CreateUserInput,
        actor_id: Option<UserId>,
        audit: AuditContext,
    ) -> Result<UserView, CoreError> {
        let username = input.username.trim().to_string();
        if username.is_empty() || username.len() > 64 {
            return Err(CoreError::validation(
                "Username must be between 1 and 64 characters",
                Some("username"),
            ));
        }
        let email = input
            .email
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        if let Some(ref em) = email
            && em.len() > MAX_EMAIL_LEN
        {
            return Err(CoreError::validation(
                format!("Email must be at most {MAX_EMAIL_LEN} characters"),
                Some("email"),
            ));
        }
        let password_hash = match input.password.as_deref().filter(|s| !s.is_empty()) {
            Some(pw) => Some(self.auth.hash_password_for_user(pw).await?),
            None => None,
        };
        let new_id = UserId::new_v7();
        let now = Utc::now().fixed_offset();
        let mut seen_roles = BTreeSet::new();
        let role_ids: Vec<i64> = input
            .role_ids
            .into_iter()
            .map(|r| r.as_i64())
            .filter(|rid| seen_roles.insert(*rid))
            .collect();
        let actor_str = actor_id.map(|u| u.to_string());

        let saved = self
            .db
            .write_tx(|tx| {
                let username = username.clone();
                let email = email.clone();
                let password_hash = password_hash.clone();
                let role_ids = role_ids.clone();
                let actor_str = actor_str.clone();
                let audit = audit.clone();
                Box::pin(async move {
                    let row = users::ActiveModel {
                        id: Set(new_id.to_string()),
                        username: Set(username.clone()),
                        email: Set(email),
                        password_hash: Set(password_hash),
                        disabled: Set(input.disabled),
                        preferences_json: Set("{}".to_string()),
                        created_at: Set(now),
                        updated_at: Set(now),
                    }
                    .insert(tx)
                    .await
                    .map_err(|e| {
                        if is_unique_violation(&e) {
                            CoreError::Conflict("Username or email already exists".into())
                        } else {
                            CoreError::from(e)
                        }
                    })?;

                    for rid in role_ids {
                        let role_exists = roles::Entity::find_by_id(rid).one(tx).await?.is_some();
                        if !role_exists {
                            return Err(CoreError::validation(
                                format!("Role {rid} does not exist"),
                                Some("role_ids"),
                            ));
                        }
                        user_roles::ActiveModel {
                            user_id: Set(row.id.clone()),
                            role_id: Set(rid),
                            source: Set("manual".to_string()),
                        }
                        .insert(tx)
                        .await?;
                    }

                    record_audit_tx(
                        tx,
                        actor_str.as_deref(),
                        "iam.user_created",
                        None,
                        audit.ip_address.as_deref(),
                        audit.user_agent.as_deref(),
                        Some(json!({ "target_user_id": row.id, "username": username })),
                    )
                    .await?;

                    Ok::<_, CoreError>(row)
                })
            })
            .await?;

        self.build_user_view(&saved).await
    }

    pub async fn update_user(
        &self,
        id: UserId,
        input: UpdateUserInput,
        actor_id: Option<UserId>,
        audit: AuditContext,
    ) -> Result<UserView, CoreError> {
        let new_pw_hash = match input.password.as_deref().filter(|s| !s.is_empty()) {
            Some(pw) => Some(self.auth.hash_password_for_user(pw).await?),
            None => None,
        };
        let now = Utc::now().fixed_offset();
        let actor_str = actor_id.map(|u| u.to_string());
        let uid_str = id.to_string();

        let saved = self
            .db
            .write_tx(|tx| {
                let input_username = input.username.clone();
                let input_email = input.email.clone();
                let input_role_ids = input.role_ids.clone();
                let audit = audit.clone();
                let input_disabled = input.disabled;
                let new_pw_hash = new_pw_hash.clone();
                let actor_str = actor_str.clone();
                let uid_str = uid_str.clone();
                Box::pin(async move {
                    let existing = users::Entity::find_by_id(&uid_str)
                        .one(tx)
                        .await?
                        .ok_or_else(|| CoreError::NotFound(format!("User {id} not found")))?;

                    if input_disabled == Some(true) {
                        ensure_not_last_admin(tx, id).await?;
                    }

                    if let Some(ref new_roles) = input_role_ids {
                        let admin_role_id = roles::Entity::find()
                            .filter(roles::Column::Name.eq(ROLE_ADMIN))
                            .one(tx)
                            .await?
                            .map(|r| r.id);
                        if let Some(arid) = admin_role_id
                            && !new_roles.iter().any(|r| r.as_i64() == arid)
                        {
                            ensure_not_last_admin(tx, id).await?;
                        }
                    }

                    let mut am: users::ActiveModel = existing.into();
                    if let Some(u) = input_username {
                        let trimmed = u.trim().to_string();
                        if trimmed.is_empty() || trimmed.len() > 64 {
                            return Err(CoreError::validation(
                                "Username must be between 1 and 64 characters",
                                Some("username"),
                            ));
                        }
                        am.username = Set(trimmed);
                    }
                    if let Some(email_opt) = input_email {
                        let cleaned = email_opt
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string);
                        if let Some(ref em) = cleaned
                            && em.len() > MAX_EMAIL_LEN
                        {
                            return Err(CoreError::validation(
                                format!("Email must be at most {MAX_EMAIL_LEN} characters"),
                                Some("email"),
                            ));
                        }
                        am.email = Set(cleaned);
                    }
                    let should_revoke_sessions =
                        new_pw_hash.is_some() || input_disabled == Some(true);
                    if let Some(hash) = new_pw_hash {
                        am.password_hash = Set(Some(hash));
                    }
                    if let Some(dis) = input_disabled {
                        am.disabled = Set(dis);
                    }
                    am.updated_at = Set(now);

                    let updated = am.update(tx).await.map_err(|e| {
                        if is_unique_violation(&e) {
                            CoreError::Conflict("Username or email already exists".into())
                        } else {
                            CoreError::from(e)
                        }
                    })?;

                    if should_revoke_sessions {
                        sessions::Entity::delete_many()
                            .filter(sessions::Column::UserId.eq(&uid_str))
                            .exec(tx)
                            .await?;
                    }

                    if let Some(new_roles) = input_role_ids {
                        user_roles::Entity::delete_many()
                            .filter(user_roles::Column::UserId.eq(&uid_str))
                            .exec(tx)
                            .await?;
                        let mut seen = BTreeSet::new();
                        for r in new_roles {
                            let rid = r.as_i64();
                            if !seen.insert(rid) {
                                continue;
                            }
                            let exists = roles::Entity::find_by_id(rid)
                                .one(tx)
                                .await?
                                .is_some();
                            if !exists {
                                return Err(CoreError::validation(
                                    format!("Role {r} does not exist"),
                                    Some("role_ids"),
                                ));
                            }
                            user_roles::ActiveModel {
                                user_id: Set(uid_str.clone()),
                                role_id: Set(rid),
                                source: Set("manual".to_string()),
                            }
                            .insert(tx)
                            .await?;
                        }
                    }

                    record_audit_tx(
                        tx,
                        actor_str.as_deref(),
                        "iam.user_updated",
                        None,
                        audit.ip_address.as_deref(),
                        audit.user_agent.as_deref(),
                        Some(json!({ "target_user_id": uid_str })),
                    )
                    .await?;

                    Ok::<_, CoreError>(updated)
                })
            })
            .await?;

        self.auth.sessions().invalidate_user(id).await;
        self.build_user_view(&saved).await
    }

    pub async fn delete_user(
        &self,
        id: UserId,
        actor_id: Option<UserId>,
        audit: AuditContext,
    ) -> Result<(), CoreError> {
        let uid_str = id.to_string();
        let actor_str = actor_id.map(|u| u.to_string());
        self.db
            .write_tx(|tx| {
                let uid_str = uid_str.clone();
                let actor_str = actor_str.clone();
                let audit = audit.clone();
                Box::pin(async move {
                    ensure_not_last_admin(tx, id).await?;
                    let res = users::Entity::delete_by_id(&uid_str).exec(tx).await?;
                    if res.rows_affected == 0 {
                        return Err(CoreError::NotFound(format!("User {id} not found")));
                    }
                    record_audit_tx(
                        tx,
                        actor_str.as_deref(),
                        "iam.user_deleted",
                        None,
                        audit.ip_address.as_deref(),
                        audit.user_agent.as_deref(),
                        Some(json!({ "target_user_id": uid_str })),
                    )
                    .await?;
                    Ok::<(), CoreError>(())
                })
            })
            .await?;
        self.auth.sessions().invalidate_user(id).await;
        Ok(())
    }

    pub async fn set_user_permission_overrides(
        &self,
        id: UserId,
        overrides: Vec<PermissionOverrideInput>,
        actor_id: Option<UserId>,
        audit: AuditContext,
    ) -> Result<UserView, CoreError> {
        let mut deduped = std::collections::BTreeMap::new();
        for ov in overrides {
            if !ALL_PERMISSIONS.contains(&ov.permission.as_str()) {
                return Err(CoreError::validation(
                    format!("Unknown permission '{}'", ov.permission),
                    Some("overrides"),
                ));
            }
            deduped.insert(ov.permission, ov.effect);
        }
        let denies_critical_admin = deduped.iter().any(|(perm, eff)| {
            *eff == PermissionEffect::Deny
                && matches!(perm.as_str(), "system.users" | "system.settings")
        });
        let overrides: Vec<PermissionOverrideInput> = deduped
            .into_iter()
            .map(|(permission, effect)| PermissionOverrideInput { permission, effect })
            .collect();
        let uid_str = id.to_string();
        let actor_str = actor_id.map(|u| u.to_string());
        self.db
            .write_tx(|tx| {
                let uid_str = uid_str.clone();
                let actor_str = actor_str.clone();
                let overrides = overrides.clone();
                let audit = audit.clone();
                Box::pin(async move {
                    let exists = users::Entity::find_by_id(&uid_str)
                        .one(tx)
                        .await?
                        .is_some();
                    if !exists {
                        return Err(CoreError::NotFound(format!("User {id} not found")));
                    }
                    if denies_critical_admin {
                        ensure_not_last_admin(tx, id).await?;
                    }
                    user_permission_overrides::Entity::delete_many()
                        .filter(user_permission_overrides::Column::UserId.eq(&uid_str))
                        .exec(tx)
                        .await?;
                    for ov in overrides {
                        user_permission_overrides::ActiveModel {
                            user_id: Set(uid_str.clone()),
                            permission: Set(ov.permission),
                            effect: Set(ov.effect.as_str().to_string()),
                        }
                        .insert(tx)
                        .await?;
                    }
                    record_audit_tx(
                        tx,
                        actor_str.as_deref(),
                        "iam.user_overrides_updated",
                        None,
                        audit.ip_address.as_deref(),
                        audit.user_agent.as_deref(),
                        Some(json!({ "target_user_id": uid_str })),
                    )
                    .await?;
                    Ok::<(), CoreError>(())
                })
            })
            .await?;
        self.auth.sessions().invalidate_user(id).await;
        self.get_user(id).await
    }

    pub async fn get_user_preferences(&self, id: UserId) -> Result<Value, CoreError> {
        let user = users::Entity::find_by_id(id.to_string())
            .one(self.db.read().conn())
            .await?
            .ok_or_else(|| CoreError::NotFound(format!("User {id} not found")))?;
        Ok(serde_json::from_str(&user.preferences_json).unwrap_or_else(|_| json!({})))
    }

    pub async fn update_user_preferences(
        &self,
        id: UserId,
        prefs: Value,
    ) -> Result<Value, CoreError> {
        if !prefs.is_object() {
            return Err(CoreError::validation(
                "User preferences must be a JSON object",
                Some("preferences"),
            ));
        }
        let raw = serde_json::to_string(&prefs)
            .map_err(|e| CoreError::Internal(anyhow::anyhow!("Failed serializing prefs: {e}")))?;
        let now = Utc::now().fixed_offset();
        let uid_str = id.to_string();
        self.db
            .write_tx(|tx| {
                let uid_str = uid_str.clone();
                let raw = raw.clone();
                Box::pin(async move {
                    let user = users::Entity::find_by_id(&uid_str)
                        .one(tx)
                        .await?
                        .ok_or_else(|| CoreError::NotFound(format!("User {id} not found")))?;
                    let mut am: users::ActiveModel = user.into();
                    am.preferences_json = Set(raw);
                    am.updated_at = Set(now);
                    am.update(tx).await?;
                    Ok::<(), CoreError>(())
                })
            })
            .await?;
        Ok(prefs)
    }

    // -----------------------------------------------------------------------
    // Roles CRUD
    // -----------------------------------------------------------------------

    pub async fn list_roles(&self) -> Result<Vec<RoleView>, CoreError> {
        let conn = self.db.read().conn();
        let role_rows = roles::Entity::find()
            .order_by_asc(roles::Column::Id)
            .all(conn)
            .await?;
        let perm_rows = role_permissions::Entity::find().all(conn).await?;
        let mut perm_map: HashMap<i64, Vec<String>> = HashMap::new();
        for p in perm_rows {
            perm_map.entry(p.role_id).or_default().push(p.permission);
        }
        Ok(role_rows
            .into_iter()
            .map(|r| {
                let mut perms = perm_map.remove(&r.id).unwrap_or_default();
                perms.sort();
                RoleView {
                    id: RoleId::new(r.id),
                    name: r.name,
                    description: if r.description.is_empty() {
                        None
                    } else {
                        Some(r.description)
                    },
                    is_system: r.is_system,
                    permissions: perms,
                    created_at: r.created_at.with_timezone(&Utc),
                    updated_at: r.updated_at.with_timezone(&Utc),
                }
            })
            .collect())
    }

    pub async fn create_role(
        &self,
        input: SaveRoleInput,
        actor_id: Option<UserId>,
        audit: AuditContext,
    ) -> Result<RoleView, CoreError> {
        let name = input.name.trim().to_string();
        if name.is_empty() || name.len() > 64 {
            return Err(CoreError::validation(
                "Role name must be between 1 and 64 characters",
                Some("name"),
            ));
        }
        let perms = Self::validate_permissions(&input.permissions)?;
        let now = Utc::now().fixed_offset();
        let actor_str = actor_id.map(|u| u.to_string());

        let saved = self
            .db
            .write_tx(|tx| {
                let name = name.clone();
                let desc = input.description.clone();
                let perms = perms.clone();
                let actor_str = actor_str.clone();
                let audit = audit.clone();
                Box::pin(async move {
                    let row = roles::ActiveModel {
                        name: Set(name.clone()),
                        description: Set(desc.unwrap_or_default()),
                        is_system: Set(false),
                        created_at: Set(now),
                        updated_at: Set(now),
                        ..Default::default()
                    }
                    .insert(tx)
                    .await
                    .map_err(|e| {
                        if is_unique_violation(&e) {
                            CoreError::Conflict("A role with this name already exists".into())
                        } else {
                            CoreError::from(e)
                        }
                    })?;
                    for p in &perms {
                        role_permissions::ActiveModel {
                            role_id: Set(row.id),
                            permission: Set(p.clone()),
                        }
                        .insert(tx)
                        .await?;
                    }
                    record_audit_tx(
                        tx,
                        actor_str.as_deref(),
                        "iam.role_created",
                        None,
                        audit.ip_address.as_deref(),
                        audit.user_agent.as_deref(),
                        Some(json!({ "role_id": row.id, "role_name": name, "permissions": perms })),
                    )
                    .await?;
                    Ok::<_, CoreError>(row)
                })
            })
            .await?;

        Ok(RoleView {
            id: RoleId::new(saved.id),
            name: saved.name,
            description: if saved.description.is_empty() {
                None
            } else {
                Some(saved.description)
            },
            is_system: saved.is_system,
            permissions: perms,
            created_at: saved.created_at.with_timezone(&Utc),
            updated_at: saved.updated_at.with_timezone(&Utc),
        })
    }

    pub async fn update_role(
        &self,
        id: RoleId,
        input: SaveRoleInput,
        actor_id: Option<UserId>,
        audit: AuditContext,
    ) -> Result<RoleView, CoreError> {
        let name = input.name.trim().to_string();
        if name.is_empty() || name.len() > 64 {
            return Err(CoreError::validation(
                "Role name must be between 1 and 64 characters",
                Some("name"),
            ));
        }
        let perms = Self::validate_permissions(&input.permissions)?;
        let now = Utc::now().fixed_offset();
        let actor_str = actor_id.map(|u| u.to_string());

        let saved = self
            .db
            .write_tx(|tx| {
                let name = name.clone();
                let desc = input.description.clone();
                let perms = perms.clone();
                let actor_str = actor_str.clone();
                let audit = audit.clone();
                Box::pin(async move {
                    let existing = roles::Entity::find_by_id(id.as_i64())
                        .one(tx)
                        .await?
                        .ok_or_else(|| CoreError::NotFound(format!("Role {id} not found")))?;
                    if existing.is_system {
                        return Err(CoreError::Conflict(
                            "System roles cannot be modified".to_string(),
                        ));
                    }
                    if marquee_domain::permissions::is_builtin_role(&existing.name)
                        && existing.name != name
                    {
                        return Err(CoreError::Conflict(
                            "Built-in roles cannot be renamed".to_string(),
                        ));
                    }
                    let mut am: roles::ActiveModel = existing.into();
                    am.name = Set(name.clone());
                    am.description = Set(desc.unwrap_or_default());
                    am.updated_at = Set(now);
                    let row = am.update(tx).await.map_err(|e| {
                        if is_unique_violation(&e) {
                            CoreError::Conflict("A role with this name already exists".into())
                        } else {
                            CoreError::from(e)
                        }
                    })?;

                    role_permissions::Entity::delete_many()
                        .filter(role_permissions::Column::RoleId.eq(row.id))
                        .exec(tx)
                        .await?;
                    for p in &perms {
                        role_permissions::ActiveModel {
                            role_id: Set(row.id),
                            permission: Set(p.clone()),
                        }
                        .insert(tx)
                        .await?;
                    }
                    record_audit_tx(
                        tx,
                        actor_str.as_deref(),
                        "iam.role_updated",
                        None,
                        audit.ip_address.as_deref(),
                        audit.user_agent.as_deref(),
                        Some(json!({ "role_id": row.id, "role_name": name, "permissions": perms })),
                    )
                    .await?;
                    Ok::<_, CoreError>(row)
                })
            })
            .await?;

        self.auth.sessions().invalidate_all().await;

        Ok(RoleView {
            id: RoleId::new(saved.id),
            name: saved.name,
            description: if saved.description.is_empty() {
                None
            } else {
                Some(saved.description)
            },
            is_system: saved.is_system,
            permissions: perms,
            created_at: saved.created_at.with_timezone(&Utc),
            updated_at: saved.updated_at.with_timezone(&Utc),
        })
    }

    pub async fn delete_role(
        &self,
        id: RoleId,
        actor_id: Option<UserId>,
        audit: AuditContext,
    ) -> Result<(), CoreError> {
        let actor_str = actor_id.map(|u| u.to_string());
        self.db
            .write_tx(|tx| {
                let actor_str = actor_str.clone();
                let audit = audit.clone();
                Box::pin(async move {
                    let existing = roles::Entity::find_by_id(id.as_i64())
                        .one(tx)
                        .await?
                        .ok_or_else(|| CoreError::NotFound(format!("Role {id} not found")))?;
                    if existing.is_system
                        || marquee_domain::permissions::is_builtin_role(&existing.name)
                    {
                        return Err(CoreError::Conflict(
                            "Built-in and system roles cannot be deleted".to_string(),
                        ));
                    }
                    let role_name = existing.name.clone();
                    roles::Entity::delete_by_id(id.as_i64()).exec(tx).await?;
                    record_audit_tx(
                        tx,
                        actor_str.as_deref(),
                        "iam.role_deleted",
                        None,
                        audit.ip_address.as_deref(),
                        audit.user_agent.as_deref(),
                        Some(json!({ "role_id": id.as_i64(), "role_name": role_name })),
                    )
                    .await?;
                    Ok::<(), CoreError>(())
                })
            })
            .await?;
        self.auth.sessions().invalidate_all().await;
        Ok(())
    }

    // -----------------------------------------------------------------------
    // Sessions & Audit Logs
    // -----------------------------------------------------------------------

    pub async fn session_id_for_token(
        &self,
        raw_token: &str,
    ) -> Result<Option<SessionId>, CoreError> {
        let token_hash = crate::crypto::sha256_hex(raw_token);
        let row = sessions::Entity::find()
            .filter(sessions::Column::TokenHash.eq(token_hash))
            .one(self.db.read().conn())
            .await?;
        let Some(s) = row else {
            return Ok(None);
        };
        let sid: SessionId = s.id.parse().map_err(|e| {
            CoreError::Internal(anyhow::anyhow!("Invalid session UUID '{}': {e}", s.id))
        })?;
        Ok(Some(sid))
    }

    pub async fn list_user_sessions(&self, user_id: UserId) -> Result<Vec<SessionView>, CoreError> {
        let now = Utc::now().fixed_offset();
        let rows = sessions::Entity::find()
            .filter(sessions::Column::UserId.eq(user_id.to_string()))
            .filter(sessions::Column::ExpiresAt.gt(now))
            .order_by_desc(sessions::Column::CreatedAt)
            .all(self.db.read().conn())
            .await?;
        let mut out = Vec::with_capacity(rows.len());
        for s in rows {
            let sid: SessionId = s.id.parse().map_err(|e| {
                CoreError::Internal(anyhow::anyhow!("Invalid session UUID '{}': {e}", s.id))
            })?;
            let uid: UserId = s.user_id.parse().map_err(|e| {
                CoreError::Internal(anyhow::anyhow!("Invalid user UUID '{}': {e}", s.user_id))
            })?;
            out.push(SessionView {
                id: sid,
                user_id: uid,
                ip_address: s.ip_address,
                user_agent: s.user_agent,
                expires_at: s.expires_at.with_timezone(&Utc),
                created_at: s.created_at.with_timezone(&Utc),
            });
        }
        Ok(out)
    }

    pub async fn revoke_session(
        &self,
        session_id: SessionId,
        expected_user_id: Option<UserId>,
        actor_id: Option<UserId>,
        ip: Option<String>,
        user_agent: Option<String>,
    ) -> Result<(), CoreError> {
        let sid_str = session_id.to_string();
        let actor_str = actor_id.map(|u| u.to_string());
        let token_hash = self
            .db
            .write_tx(|tx| {
                let sid_str = sid_str.clone();
                let actor_str = actor_str.clone();
                let ip = ip.clone();
                let ua = user_agent.clone();
                Box::pin(async move {
                    let row = sessions::Entity::find_by_id(&sid_str)
                        .one(tx)
                        .await?
                        .ok_or_else(|| CoreError::NotFound(format!("Session {session_id} not found")))?;
                    if let Some(uid) = expected_user_id
                        && row.user_id != uid.to_string()
                    {
                        return Err(CoreError::Forbidden(
                            "Cannot revoke another user's session".into(),
                        ));
                    }
                    let target_uid = row.user_id.clone();
                    let hash = row.token_hash.clone();
                    sessions::Entity::delete_by_id(&sid_str).exec(tx).await?;
                    record_audit_tx(
                        tx,
                        actor_str.as_deref(),
                        "auth.session_revoked",
                        None,
                        ip.as_deref(),
                        ua.as_deref(),
                        Some(json!({ "session_id": sid_str, "target_user_id": target_uid })),
                    )
                    .await?;
                    Ok::<String, CoreError>(hash)
                })
            })
            .await?;
        self.auth.sessions().invalidate(&token_hash).await;
        Ok(())
    }

    pub async fn revoke_other_sessions(
        &self,
        user_id: UserId,
        keep_session_id: Option<SessionId>,
        ip: Option<String>,
        user_agent: Option<String>,
    ) -> Result<u64, CoreError> {
        let uid_str = user_id.to_string();
        let keep_str = keep_session_id.map(|s| s.to_string());
        let hashes = self
            .db
            .write_tx(|tx| {
                let uid_str = uid_str.clone();
                let keep_str = keep_str.clone();
                let ip = ip.clone();
                let ua = user_agent.clone();
                Box::pin(async move {
                    let mut q =
                        sessions::Entity::find().filter(sessions::Column::UserId.eq(&uid_str));
                    if let Some(ref k) = keep_str {
                        q = q.filter(sessions::Column::Id.ne(k));
                    }
                    let rows = q.all(tx).await?;
                    let hashes: Vec<String> = rows.iter().map(|r| r.token_hash.clone()).collect();
                    let ids: Vec<String> = rows.into_iter().map(|r| r.id).collect();
                    let revoked_count = ids.len() as u64;
                    if !ids.is_empty() {
                        sessions::Entity::delete_many()
                            .filter(sessions::Column::Id.is_in(ids))
                            .exec(tx)
                            .await?;
                    }
                    record_audit_tx(
                        tx,
                        Some(&uid_str),
                        "auth.sessions_revoked_others",
                        None,
                        ip.as_deref(),
                        ua.as_deref(),
                        Some(json!({ "revoked_count": revoked_count })),
                    )
                    .await?;
                    Ok::<Vec<String>, CoreError>(hashes)
                })
            })
            .await?;
        let count = hashes.len() as u64;
        for h in &hashes {
            self.auth.sessions().invalidate(h).await;
        }
        Ok(count)
    }

    pub async fn list_audit_logs(
        &self,
        filter: AuditLogFilter,
    ) -> Result<AuditLogPageResponse, CoreError> {
        let conn = self.db.read().conn();
        let mut q = audit_logs::Entity::find();
        if let Some(uid) = filter.user_id {
            q = q.filter(audit_logs::Column::UserId.eq(uid.to_string()));
        }
        if let Some(ref et) = filter.event_type
            && !et.trim().is_empty()
        {
            let trimmed = et.trim();
            if trimmed.ends_with('.') {
                q = q.filter(audit_logs::Column::EventType.starts_with(trimmed));
            } else {
                q = q.filter(audit_logs::Column::EventType.eq(trimmed));
            }
        }
        let total = q.clone().count(conn).await?;
        let page = filter.page.unwrap_or(1).max(1);
        let page_size = filter.page_size.unwrap_or(50).clamp(1, 200);
        let offset = (page - 1) * page_size;
        let rows = q
            .order_by_desc(audit_logs::Column::CreatedAt)
            .offset(offset)
            .limit(page_size)
            .all(conn)
            .await?;

        let items: Vec<AuditLogView> = rows
            .into_iter()
            .map(|r| AuditLogView {
                id: AuditLogId::new(r.id),
                user_id: r.user_id,
                event_type: r.event_type,
                provider: r.provider,
                ip_address: r.ip_address,
                user_agent: r.user_agent,
                details: r
                    .details_json
                    .as_deref()
                    .and_then(|s| serde_json::from_str(s).ok()),
                created_at: r.created_at.with_timezone(&Utc),
            })
            .collect();
        let has_more = (offset + items.len() as u64) < total;

        Ok(AuditLogPageResponse {
            items,
            total,
            page,
            page_size,
            has_more,
        })
    }
}

pub struct SessionCleanupJobHandler;

#[async_trait]
impl JobHandler for SessionCleanupJobHandler {
    async fn handle(&self, ctx: JobContext) -> Result<Option<Value>, anyhow::Error> {
        let deleted = ctx.runtime.auth.cleanup_expired_sessions().await?;
        Ok(Some(json!({ "deleted_sessions": deleted })))
    }
}

pub struct AuditLogPruningJobHandler;

#[async_trait]
impl JobHandler for AuditLogPruningJobHandler {
    async fn handle(&self, ctx: JobContext) -> Result<Option<Value>, anyhow::Error> {
        let days = ctx
            .payload
            .get("older_than_days")
            .and_then(Value::as_i64)
            .unwrap_or(90)
            .clamp(7, 3650);
        let deleted = ctx.runtime.auth.prune_audit_logs(days).await?;
        Ok(Some(json!({
            "older_than_days": days,
            "deleted_audit_logs": deleted,
        })))
    }
}
