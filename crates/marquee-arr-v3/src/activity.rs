use std::sync::Arc;

use axum::{
    Json,
    extract::{Query, State},
    http::StatusCode,
};
use chrono::{Duration, NaiveDate, Utc};
use serde::Deserialize;
use serde_json::{Value, json};

use marquee_core::{
    ActivityHistoryFilter, AppRuntime, EnqueueJobRequest, JOB_COMPLETED_DOWNLOAD_HANDLING,
    JOB_CONFIG_BACKUP, JOB_LIBRARY_RESCAN, JOB_LIBRARY_SCAN, JOB_MISSING_UPGRADE_SWEEP,
    JOB_RSS_SYNC, JobView, PageRequest, WantedFilter,
};
use marquee_domain::{JobId, JobState, MediaType, QueueClass};

use crate::{ArrError, ArrId, ArrPrincipal, ArrScope, ArrScopeExt};

// ---------------------------------------------------------------------------
// Persistent Commands (`/command`, `/command/{id}`) backed by `JobEngine`
// ---------------------------------------------------------------------------

fn job_state_to_arr_status(state: JobState) -> &'static str {
    match state {
        JobState::Queued => "queued",
        JobState::Running => "started",
        JobState::Succeeded => "completed",
        JobState::Failed => "failed",
        JobState::Cancelled => "aborted",
    }
}

fn job_to_arr_command(job: &JobView) -> Value {
    let arr_name = job
        .payload
        .get("arr_command")
        .and_then(Value::as_str)
        .unwrap_or(&job.kind);
    json!({
        "id": job.id.as_i64(),
        "name": arr_name,
        "commandName": arr_name,
        "message": job.progress_message.clone().or_else(|| job.error_message.clone()),
        "body": job.payload,
        "priority": "normal",
        "status": job_state_to_arr_status(job.state),
        "result": if job.state == JobState::Succeeded { "successful" } else if job.state == JobState::Failed { "unsuccessful" } else { "unknown" },
        "queued": job.created_at,
        "started": job.started_at,
        "ended": job.finished_at,
        "trigger": "manual",
    })
}

pub async fn run_command(
    State(runtime): State<Arc<AppRuntime>>,
    ArrScopeExt(scope): ArrScopeExt,
    ArrPrincipal(principal): ArrPrincipal,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Value>), ArrError> {
    principal.require_permission("library.manage")?;
    let name = body
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ArrError::bad_request("Command 'name' is required"))?;

    let (job_kind, queue_class) = match name {
        "RefreshMovie" | "RescanMovie" | "RefreshSeries" | "RescanSeries" | "RescanFolders" => {
            (JOB_LIBRARY_RESCAN, QueueClass::DiskIo)
        }
        "DownloadedMoviesScan" | "DownloadedEpisodesScan" | "RefreshMonitoredDownloads" => {
            (JOB_COMPLETED_DOWNLOAD_HANDLING, QueueClass::DiskIo)
        }
        "RssSync" => (JOB_RSS_SYNC, QueueClass::ExternalApi),
        "MoviesSearch" | "SeriesSearch" | "SeasonSearch" | "EpisodeSearch"
        | "MissingMoviesSearch" | "MissingEpisodeSearch" | "CutoffUnmetMoviesSearch"
        | "CutoffUnmetEpisodeSearch" => (JOB_MISSING_UPGRADE_SWEEP, QueueClass::ExternalApi),
        "Backup" => (JOB_CONFIG_BACKUP, QueueClass::DiskIo),
        _ => (JOB_LIBRARY_SCAN, QueueClass::DiskIo),
    };

    let mut payload = body.clone();
    if let Some(obj) = payload.as_object_mut() {
        obj.insert("arr_command".to_string(), json!(name));
        if let Some(lib_id) = scope.library_id() {
            obj.insert("library_id".to_string(), json!(lib_id));
        }
    }

    let enqueued = runtime
        .jobs
        .enqueue(EnqueueJobRequest {
            kind: job_kind.to_string(),
            queue_class,
            dedup_key: None,
            priority: 5,
            payload,
            max_attempts: 1,
            created_by_user_id: Some(principal.user_id),
        })
        .await?;

    let job = runtime.jobs.get(enqueued.job_id).await?;
    Ok((StatusCode::CREATED, Json(job_to_arr_command(&job))))
}

pub async fn list_commands(
    State(runtime): State<Arc<AppRuntime>>,
    ArrPrincipal(principal): ArrPrincipal,
) -> Result<Json<Value>, ArrError> {
    principal.require_permission("library.view")?;
    let page = runtime
        .jobs
        .list(
            PageRequest {
                page: Some(1),
                page_size: Some(50),
            },
            None,
            None,
        )
        .await?;
    let out: Vec<Value> = page.items.iter().map(job_to_arr_command).collect();
    Ok(Json(Value::Array(out)))
}

pub async fn get_command(
    State(runtime): State<Arc<AppRuntime>>,
    ArrPrincipal(principal): ArrPrincipal,
    ArrId(id): ArrId,
) -> Result<Json<Value>, ArrError> {
    principal.require_permission("library.view")?;
    let job = runtime.jobs.get(JobId::new(id)).await?;
    Ok(Json(job_to_arr_command(&job)))
}

// ---------------------------------------------------------------------------
// Queue (`/queue`, `/queue/details`, `/queue/status`)
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArrPageQuery {
    pub page: Option<u64>,
    pub page_size: Option<u64>,
    pub sort_key: Option<String>,
    pub sort_direction: Option<String>,
}

fn queue_entry_to_arr(entry: &marquee_core::QueueEntryView) -> Value {
    let td = entry.tracked_download.as_ref();
    let total = entry.item.size_bytes;
    let remaining = entry.item.remaining_bytes;
    json!({
        "id": td.map(|t| t.id.as_i64()).unwrap_or(0),
        "movieId": td.and_then(|t| t.version_target_id).map(|v| v.as_i64()),
        "seriesId": td.and_then(|t| t.version_target_id).map(|v| v.as_i64()),
        "title": entry.item.title,
        "size": total,
        "sizeleft": remaining,
        "status": entry.item.status,
        "trackedDownloadStatus": td.map(|t| t.state.as_str()).unwrap_or("ok"),
        "trackedDownloadState": td.map(|t| t.state.as_str()).unwrap_or("downloading"),
        "statusMessages": td.and_then(|t| t.status_message.clone()).map(|m| vec![json!({ "title": m, "messages": [m] })]).unwrap_or_default(),
        "downloadId": entry.item.external_id,
        "protocol": entry.item.protocol.as_str(),
        "downloadClient": entry.item.client_name,
        "indexer": td.and_then(|t| t.indexer_name.clone()).unwrap_or_default(),
        "outputPath": entry.item.mapped_output_path.clone().or_else(|| entry.item.remote_output_path.clone()),
    })
}

pub async fn list_queue(
    State(runtime): State<Arc<AppRuntime>>,
    ArrPrincipal(principal): ArrPrincipal,
    Query(q): Query<ArrPageQuery>,
) -> Result<Json<Value>, ArrError> {
    principal.require_permission("queue.view")?;
    let all = runtime.acquisition.list_queue().await?;
    let total = all.len() as u64;
    let page = q.page.unwrap_or(1).max(1);
    let page_size = q.page_size.unwrap_or(20).clamp(1, 200);
    let offset = ((page - 1) * page_size) as usize;
    let records: Vec<Value> = all
        .iter()
        .skip(offset)
        .take(page_size as usize)
        .map(queue_entry_to_arr)
        .collect();
    Ok(Json(json!({
        "page": page,
        "pageSize": page_size,
        "sortKey": q.sort_key.unwrap_or_else(|| "timeleft".to_string()),
        "sortDirection": q.sort_direction.unwrap_or_else(|| "ascending".to_string()),
        "totalRecords": total,
        "records": records,
    })))
}

pub async fn queue_details(
    State(runtime): State<Arc<AppRuntime>>,
    ArrPrincipal(principal): ArrPrincipal,
) -> Result<Json<Value>, ArrError> {
    principal.require_permission("queue.view")?;
    let all = runtime.acquisition.list_queue().await?;
    Ok(Json(Value::Array(
        all.iter().map(queue_entry_to_arr).collect(),
    )))
}

pub async fn queue_status(
    State(runtime): State<Arc<AppRuntime>>,
    ArrPrincipal(principal): ArrPrincipal,
) -> Result<Json<Value>, ArrError> {
    principal.require_permission("queue.view")?;
    let all = runtime.acquisition.list_queue().await?;
    let total = all.len();
    let errors = all
        .iter()
        .filter(|e| {
            e.tracked_download
                .as_ref()
                .is_some_and(|t| t.state.as_str().contains("fail"))
        })
        .count();
    Ok(Json(json!({
        "totalCount": total,
        "count": total,
        "unknownCount": 0,
        "errors": errors > 0,
        "warnings": false,
        "unknownErrors": false,
        "unknownWarnings": false,
    })))
}

// ---------------------------------------------------------------------------
// Calendar (`/calendar`)
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArrCalendarQuery {
    pub start: Option<String>,
    pub end: Option<String>,
    #[serde(default)]
    pub unmonitored: bool,
}

fn parse_arr_date(raw: Option<&str>, default: NaiveDate) -> NaiveDate {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return default;
    };
    let date_part = s.get(..10).unwrap_or(s);
    NaiveDate::parse_from_str(date_part, "%Y-%m-%d").unwrap_or(default)
}

pub async fn list_calendar(
    State(runtime): State<Arc<AppRuntime>>,
    ArrScopeExt(scope): ArrScopeExt,
    ArrPrincipal(principal): ArrPrincipal,
    Query(q): Query<ArrCalendarQuery>,
) -> Result<Json<Value>, ArrError> {
    principal.require_permission("calendar.view")?;
    let today = Utc::now().date_naive();
    let start = parse_arr_date(q.start.as_deref(), today);
    let end = parse_arr_date(q.end.as_deref(), start + Duration::days(30));

    let entries = runtime
        .read_models
        .calendar(start, end, q.unmonitored)
        .await?;
    let out: Vec<Value> = entries
        .into_iter()
        .filter(|e| scope.allows_library(e.library_id, e.media_type))
        .map(|e| {
            if e.media_type == MediaType::Movie {
                json!({
                    "id": e.version_target_id.as_i64(),
                    "title": e.title,
                    "hasFile": e.has_file,
                    "monitored": e.monitored,
                    "digitalRelease": e.date,
                })
            } else {
                json!({
                    "id": e.episode_id.map(|id| id.as_i64()).unwrap_or(0),
                    "seriesId": e.version_target_id.as_i64(),
                    "seasonNumber": e.season_number.unwrap_or(0),
                    "episodeNumber": e.episode_number.unwrap_or(0),
                    "title": e.episode_title.unwrap_or_else(|| e.title.clone()),
                    "airDate": e.date,
                    "hasFile": e.has_file,
                    "monitored": e.monitored,
                })
            }
        })
        .collect();
    Ok(Json(Value::Array(out)))
}

// ---------------------------------------------------------------------------
// History (`/history`)
// ---------------------------------------------------------------------------

pub async fn list_history(
    State(runtime): State<Arc<AppRuntime>>,
    ArrPrincipal(principal): ArrPrincipal,
    Query(q): Query<ArrPageQuery>,
) -> Result<Json<Value>, ArrError> {
    principal.require_permission("queue.view")?;
    let page = runtime
        .acquisition
        .list_activity_history(
            ActivityHistoryFilter::default(),
            PageRequest {
                page: q.page,
                page_size: q.page_size,
            },
        )
        .await?;
    let records: Vec<Value> = page
        .items
        .into_iter()
        .map(|h| {
            json!({
                "id": h.id.as_i64(),
                "movieId": h.version_target_id.map(|v| v.as_i64()),
                "seriesId": h.version_target_id.map(|v| v.as_i64()),
                "episodeId": h.episode_id.map(|e| e.as_i64()),
                "sourceTitle": h.source_title,
                "quality": { "quality": { "name": h.quality.unwrap_or_else(|| "Unknown".to_string()) } },
                "date": h.created_at,
                "eventType": h.event_type.as_str(),
                "downloadId": h.tracked_download_id.map(|t| t.to_string()),
                "data": h.details,
            })
        })
        .collect();
    Ok(Json(json!({
        "page": page.page,
        "pageSize": page.page_size,
        "sortKey": q.sort_key.unwrap_or_else(|| "date".to_string()),
        "sortDirection": q.sort_direction.unwrap_or_else(|| "descending".to_string()),
        "totalRecords": page.total,
        "records": records,
    })))
}

// ---------------------------------------------------------------------------
// Wanted (`/wanted/missing`, `/wanted/cutoff`)
// ---------------------------------------------------------------------------

fn wanted_media_type_for_scope(scope: ArrScope) -> Option<MediaType> {
    match scope {
        ArrScope::Radarr => Some(MediaType::Movie),
        ArrScope::Sonarr => Some(MediaType::Series),
        ArrScope::Unified | ArrScope::Library(_) => None,
    }
}

fn wanted_item_to_arr(w: marquee_core::WantedItemView) -> Value {
    if w.media_type == MediaType::Movie {
        json!({
            "id": w.version_target_id.as_i64(),
            "title": w.title,
            "year": w.year.unwrap_or(0),
            "monitored": true,
            "hasFile": w.best_resolution.is_some(),
        })
    } else {
        json!({
            "id": w.episode_id.map(|e| e.as_i64()).unwrap_or(0),
            "seriesId": w.version_target_id.as_i64(),
            "seasonNumber": w.season_number.unwrap_or(0),
            "episodeNumber": w.episode_number.unwrap_or(0),
            "title": w.episode_title.unwrap_or_else(|| w.title.clone()),
            "airDate": w.air_date,
            "monitored": true,
            "hasFile": !w.cutoff_met && w.best_resolution.is_some(),
        })
    }
}

pub async fn list_wanted_missing(
    State(runtime): State<Arc<AppRuntime>>,
    ArrScopeExt(scope): ArrScopeExt,
    ArrPrincipal(principal): ArrPrincipal,
    Query(q): Query<ArrPageQuery>,
) -> Result<Json<Value>, ArrError> {
    principal.require_permission("library.view")?;
    let res = runtime
        .read_models
        .wanted_missing(WantedFilter {
            library_id: scope.library_id(),
            media_type: wanted_media_type_for_scope(scope),
            include_unreleased: false,
            page: q.page,
            page_size: q.page_size,
        })
        .await?;
    let records: Vec<Value> = res.items.into_iter().map(wanted_item_to_arr).collect();
    Ok(Json(json!({
        "page": res.page,
        "pageSize": res.page_size,
        "sortKey": q.sort_key.unwrap_or_else(|| "airDateUtc".to_string()),
        "sortDirection": q.sort_direction.unwrap_or_else(|| "descending".to_string()),
        "totalRecords": res.total,
        "records": records,
    })))
}

pub async fn list_wanted_cutoff(
    State(runtime): State<Arc<AppRuntime>>,
    ArrScopeExt(scope): ArrScopeExt,
    ArrPrincipal(principal): ArrPrincipal,
    Query(q): Query<ArrPageQuery>,
) -> Result<Json<Value>, ArrError> {
    principal.require_permission("library.view")?;
    let res = runtime
        .read_models
        .wanted_cutoff(WantedFilter {
            library_id: scope.library_id(),
            media_type: wanted_media_type_for_scope(scope),
            include_unreleased: false,
            page: q.page,
            page_size: q.page_size,
        })
        .await?;
    let records: Vec<Value> = res.items.into_iter().map(wanted_item_to_arr).collect();
    Ok(Json(json!({
        "page": res.page,
        "pageSize": res.page_size,
        "sortKey": q.sort_key.unwrap_or_else(|| "airDateUtc".to_string()),
        "sortDirection": q.sort_direction.unwrap_or_else(|| "descending".to_string()),
        "totalRecords": res.total,
        "records": records,
    })))
}
