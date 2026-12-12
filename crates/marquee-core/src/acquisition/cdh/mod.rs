mod cycle;
mod discovery;
mod jobs;
mod manual_import;
mod queue;

use std::collections::HashMap;

use marquee_db::entities::{tracked_download_episodes, tracked_downloads};
use marquee_domain::EpisodeId;
use marquee_integrations::downloads::{QueueItem, RemotePathMappingRule, apply_remote_path_mappings};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
use serde::Serialize;

use crate::error::CoreError;

use super::grab::TrackedDownloadView;

pub use self::jobs::{
    CdhJobHandler, MissingUpgradeSweepJobHandler, ProcessDelayedGrabsJobHandler,
    ProwlarrSyncJobHandler, RssSyncJobHandler, TargetSearchJobHandler,
};

pub const JOB_RSS_SYNC: &str = "rss_sync";
pub const JOB_MISSING_UPGRADE_SWEEP: &str = "missing_upgrade_sweep";
pub const JOB_TARGET_SEARCH: &str = "target_search";
pub const JOB_COMPLETED_DOWNLOAD_HANDLING: &str = "completed_download_handling";
pub const JOB_PROCESS_DELAYED_GRABS: &str = "process_delayed_grabs";
pub const JOB_PROWLARR_SYNC: &str = "prowlarr_sync";

#[derive(Debug, Clone, Serialize)]
pub struct QueueEntryView {
    pub item: QueueItem,
    pub tracked_download: Option<TrackedDownloadView>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct CdhCycleSummary {
    pub clients_polled: usize,
    pub tracked_checked: usize,
    pub imported: usize,
    pub seeding_completed: usize,
    pub failed: usize,
    pub needs_manual: usize,
    pub removed: usize,
    pub errors: Vec<String>,
}

pub(super) fn apply_mapped_path(
    base_url: &str,
    client_id: &str,
    item: &mut QueueItem,
    mappings: &[RemotePathMappingRule],
) {
    if item.mapped_output_path.is_none()
        && let Some(ref remote) = item.remote_output_path
    {
        item.mapped_output_path = Some(apply_remote_path_mappings(
            base_url, client_id, remote, mappings,
        ));
    }
}

pub(super) async fn load_tracked_episodes_map(
    conn: &sea_orm::DatabaseConnection,
    rows: &[tracked_downloads::Model],
) -> Result<HashMap<i64, Vec<EpisodeId>>, CoreError> {
    if rows.is_empty() {
        return Ok(HashMap::new());
    }
    let ids: Vec<i64> = rows.iter().map(|r| r.id).collect();
    let joins = tracked_download_episodes::Entity::find()
        .filter(tracked_download_episodes::Column::TrackedDownloadId.is_in(ids))
        .all(conn)
        .await?;
    let mut map: HashMap<i64, Vec<EpisodeId>> = HashMap::new();
    for j in joins {
        map.entry(j.tracked_download_id)
            .or_default()
            .push(EpisodeId::new(j.episode_id));
    }
    for v in map.values_mut() {
        v.sort_by_key(|e| e.as_i64());
    }
    Ok(map)
}

pub(super) fn normalize_match_title(input: &str) -> String {
    input
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

pub(super) fn category_matches(expected: Option<&str>, actual: Option<&str>) -> bool {
    match (
        expected.map(str::trim).filter(|s| !s.is_empty()),
        actual.map(str::trim).filter(|s| !s.is_empty()),
    ) {
        (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
        _ => true,
    }
}
