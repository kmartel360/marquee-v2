use anyhow::Result;
use chrono::{Duration, Utc};
use sea_orm::{
    ColumnTrait, DatabaseTransaction, EntityTrait, PaginatorTrait, QueryFilter, Set,
    sea_query::OnConflict,
};

use crate::entities::{delay_profiles, job_schedules, quality_definitions, role_permissions, roles};
use crate::pools::DbPools;

const ALL_PERMISSIONS: &[&str] = &[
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

struct BuiltInRoleSpec {
    name: &'static str,
    description: &'static str,
    is_system: bool,
    permissions: &'static [&'static str],
}

const ROLE_SPECS: &[BuiltInRoleSpec] = &[
    BuiltInRoleSpec {
        name: "Admin",
        description: "Full administrative access to all settings, users, and media.",
        is_system: true,
        permissions: ALL_PERMISSIONS,
    },
    BuiltInRoleSpec {
        name: "Moderator",
        description: "Manage library, delete media, control download queue, and view audit logs without changing system settings or users.",
        is_system: false,
        permissions: &[
            "library.view",
            "library.manage",
            "library.delete",
            "queue.view",
            "queue.manage",
            "calendar.view",
            "system.audit",
        ],
    },
    BuiltInRoleSpec {
        name: "User",
        description: "Standard user able to browse, add, and manage library items and view queue and calendar.",
        is_system: false,
        permissions: &["library.view", "library.manage", "queue.view", "calendar.view"],
    },
    BuiltInRoleSpec {
        name: "Viewer",
        description: "Read-only access to browse the library and calendar.",
        is_system: false,
        permissions: &["library.view", "calendar.view"],
    },
];

struct QualityDefSpec {
    quality_name: &'static str,
    title: &'static str,
    min_mb_per_min: f64,
    max_mb_per_min: Option<f64>,
    preferred_mb_per_min: Option<f64>,
}

const fn qdef(
    quality_name: &'static str,
    min_mb_per_min: f64,
    max_mb_per_min: Option<f64>,
) -> QualityDefSpec {
    QualityDefSpec {
        quality_name,
        title: quality_name,
        min_mb_per_min,
        max_mb_per_min,
        preferred_mb_per_min: None,
    }
}

/// Default TRaSH Guides MB/min quality definitions across the 16 canonical tiers.
const CANONICAL_QUALITY_DEFS: &[QualityDefSpec] = &[
    qdef("Remux-2160p", 187.4, None),
    qdef("Bluray-2160p", 102.0, None),
    qdef("WEBDL-2160p", 34.5, None),
    qdef("WEBRip-2160p", 34.5, None),
    qdef("Remux-1080p", 102.0, None),
    qdef("Bluray-1080p", 50.8, Some(255.0)),
    qdef("WEBDL-1080p", 12.5, Some(137.3)),
    qdef("WEBRip-1080p", 12.5, Some(137.3)),
    qdef("Bluray-720p", 25.7, Some(137.3)),
    qdef("WEBDL-720p", 12.5, Some(137.3)),
    qdef("WEBRip-720p", 12.5, Some(137.3)),
    qdef("HDTV-1080p", 15.0, Some(137.3)),
    qdef("HDTV-720p", 10.0, Some(68.0)),
    qdef("SD", 2.0, Some(40.0)),
    qdef("Telesync", 0.5, Some(30.0)),
    qdef("CAM", 0.5, Some(25.0)),
];

const DEFAULT_SCHEDULES: &[(&str, i32)] = &[
    ("session_cleanup", 3600),
    ("audit_log_pruning", 86_400),
    ("config_backup", 86_400),
    ("recycle_bin_cleanup", 86_400),
    ("completed_download_handling", 60),
    ("process_delayed_grabs", 60),
    ("rss_sync", 900),
    ("missing_upgrade_sweep", 3600),
    ("profile_sync", 86_400),
    ("prowlarr_sync", 86_400),
    ("anime_mapping_sync", 86_400),
    ("metadata_refresh", 43_200),
    ("library_rescan", 86_400),
    ("collection_sync", 86_400),
];

pub async fn seed_defaults(pools: &DbPools) -> Result<()> {
    pools
        .write_tx(|tx| {
            Box::pin(async move {
                seed_roles_tx(tx).await?;
                seed_delay_profile_tx(tx).await?;
                seed_quality_definitions_tx(tx).await?;
                seed_job_schedules_tx(tx).await?;
                Ok::<(), anyhow::Error>(())
            })
        })
        .await
}

async fn seed_roles_tx(tx: &DatabaseTransaction) -> Result<()> {
    let now = Utc::now().fixed_offset();
    for spec in ROLE_SPECS {
        let inserted = roles::Entity::insert(roles::ActiveModel {
            name: Set(spec.name.to_string()),
            description: Set(spec.description.to_string()),
            is_system: Set(spec.is_system),
            created_at: Set(now),
            updated_at: Set(now),
            ..Default::default()
        })
        .on_conflict(
            OnConflict::column(roles::Column::Name)
                .do_nothing()
                .to_owned(),
        )
        .exec_with_returning_keys(tx)
        .await?;

        let newly_created = !inserted.is_empty();
        // Only seed permissions for newly created roles OR the immutable `is_system` role (`Admin`),
        // so admin permission revocations on non-system roles persist across restarts.
        if !newly_created && !spec.is_system {
            continue;
        }

        let role_id = if let Some(id) = inserted.into_iter().next() {
            id
        } else {
            let Some(existing) = roles::Entity::find()
                .filter(roles::Column::Name.eq(spec.name))
                .one(tx)
                .await?
            else {
                continue;
            };
            existing.id
        };

        for perm in spec.permissions {
            let model = role_permissions::ActiveModel {
                role_id: Set(role_id),
                permission: Set((*perm).to_string()),
            };
            role_permissions::Entity::insert(model)
                .on_conflict_do_nothing()
                .exec(tx)
                .await?;
        }
    }
    Ok(())
}

async fn seed_delay_profile_tx(tx: &DatabaseTransaction) -> Result<()> {
    if delay_profiles::Entity::find().count(tx).await? > 0 {
        return Ok(());
    }
    let now = Utc::now().fixed_offset();
    let model = delay_profiles::ActiveModel {
        name: Set("Default".to_string()),
        priority: Set(100),
        enabled: Set(true),
        is_default: Set(true),
        preferred_protocol: Set("usenet".to_string()),
        usenet_delay_mins: Set(0),
        torrent_delay_mins: Set(0),
        fallback_protocol_delay_mins: Set(60),
        min_usenet_age_mins: Set(15),
        bypass_if_highest_quality: Set(true),
        bypass_if_above_cf_score: Set(None),
        created_at: Set(now),
        updated_at: Set(now),
        ..Default::default()
    };
    delay_profiles::Entity::insert(model)
        .on_conflict_do_nothing()
        .exec(tx)
        .await?;
    Ok(())
}

async fn seed_quality_definitions_tx(tx: &DatabaseTransaction) -> Result<()> {
    for spec in CANONICAL_QUALITY_DEFS {
        let model = quality_definitions::ActiveModel {
            quality_name: Set(spec.quality_name.to_string()),
            title: Set(spec.title.to_string()),
            min_mb_per_min: Set(spec.min_mb_per_min),
            max_mb_per_min: Set(spec.max_mb_per_min),
            preferred_mb_per_min: Set(spec.preferred_mb_per_min),
            ..Default::default()
        };
        quality_definitions::Entity::insert(model)
            .on_conflict(
                OnConflict::column(quality_definitions::Column::QualityName)
                    .do_nothing()
                    .to_owned(),
            )
            .exec_without_returning(tx)
            .await?;
    }
    Ok(())
}

async fn seed_job_schedules_tx(tx: &DatabaseTransaction) -> Result<()> {
    let now = Utc::now();
    for &(task_key, interval_secs) in DEFAULT_SCHEDULES {
        let next_run_at = (now + Duration::seconds(i64::from(interval_secs))).fixed_offset();
        let model = job_schedules::ActiveModel {
            task_key: Set(task_key.to_string()),
            enabled: Set(true),
            interval_secs: Set(interval_secs),
            last_run_at: Set(None),
            next_run_at: Set(next_run_at),
            last_status: Set(None),
            last_message: Set(None),
            last_duration_ms: Set(None),
        };
        job_schedules::Entity::insert(model)
            .on_conflict_do_nothing()
            .exec(tx)
            .await?;
    }
    Ok(())
}
