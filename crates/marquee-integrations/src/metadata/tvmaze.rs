use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use chrono::{DateTime, Utc};
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use url::Url;

use marquee_domain::parser::make_sort_title;

use crate::http::{
    DEFAULT_MAX_RESPONSE_BYTES, HttpClientFactory, SMALL_MAX_RESPONSE_BYTES, read_limited_json,
    reject_cloud_metadata_url,
};
use crate::metadata::send_with_429_retry;
use crate::resilience::HttpResilience;

pub const DEFAULT_TVMAZE_BASE_URL: &str = "https://api.tvmaze.com";

const TVMAZE_TIMEOUT: Duration = Duration::from_secs(12);
const MAX_REDIRECT_HOPS: usize = 3;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TvMazeShowMeta {
    pub tvmaze_id: i64,
    pub broadcast_type: Option<String>,
    pub network_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TvMazeEpisodeAir {
    pub season: i32,
    pub episode: i32,
    pub air_timestamp: Option<DateTime<Utc>>,
    pub runtime_mins: Option<i32>,
}

#[derive(Debug, Deserialize)]
struct TvMazeChannel {
    name: Option<String>,
}

#[derive(Debug, Deserialize)]
struct TvMazeShowResponse {
    id: i64,
    #[serde(default)]
    name: Option<String>,
    network: Option<TvMazeChannel>,
    #[serde(rename = "webChannel")]
    web_channel: Option<TvMazeChannel>,
}

#[derive(Debug, Deserialize)]
struct TvMazeEpisodeResponse {
    season: Option<i32>,
    number: Option<i32>,
    airstamp: Option<String>,
    runtime: Option<i32>,
}

/// Hardened TVMaze client with safe SSRF-checked manual redirect following and `make_sort_title` guard.
#[derive(Clone)]
pub struct TvMazeClient {
    http: HttpClientFactory,
    resilience: HttpResilience,
    base_url: String,
}

impl std::fmt::Debug for TvMazeClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TvMazeClient")
            .field("base_url", &self.base_url)
            .finish()
    }
}

impl TvMazeClient {
    pub fn new(http: HttpClientFactory, base_url: impl AsRef<str>) -> Result<Self> {
        let raw_base = base_url.as_ref().trim().trim_end_matches('/');
        let clean_base = if raw_base.is_empty() {
            DEFAULT_TVMAZE_BASE_URL.to_string()
        } else {
            raw_base.to_string()
        };
        reject_cloud_metadata_url(&clean_base)?;

        Ok(Self {
            http,
            resilience: HttpResilience::new(),
            base_url: clean_base,
        })
    }

    pub fn with_resilience(mut self, resilience: HttpResilience) -> Self {
        self.resilience = resilience;
        self
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    /// TVMaze `/lookup/shows` commonly issues HTTP 301 redirects to `/shows/{id}`.
    /// Follow up to `MAX_REDIRECT_HOPS` hops manually using a no-redirect client, validating every hop target.
    async fn get_following_safe_redirects(
        &self,
        initial_url: &str,
        initial_query: &[(&str, &str)],
    ) -> Result<reqwest::Response> {
        let client = self.http.get_or_build_no_redirects(false, None).await?;
        let mut current_url = Url::parse(initial_url).context("Invalid TVMaze URL")?;
        let mut attach_query = true;

        for hop in 0..=MAX_REDIRECT_HOPS {
            reject_cloud_metadata_url(current_url.as_str())?;
            let url_str = current_url.to_string();
            let send_query = attach_query;
            let res = send_with_429_retry("tvmaze", || {
                let mut req = client.get(&url_str).timeout(TVMAZE_TIMEOUT);
                if send_query && !initial_query.is_empty() {
                    req = req.query(initial_query);
                }
                req
            })
            .await?;

            if res.status().is_redirection() {
                if hop == MAX_REDIRECT_HOPS {
                    bail!("TVMaze exceeded maximum safe redirect hops ({MAX_REDIRECT_HOPS})");
                }
                let location = res
                    .headers()
                    .get(reqwest::header::LOCATION)
                    .and_then(|v| v.to_str().ok())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .context("TVMaze redirect missing Location header")?;
                current_url = current_url
                    .join(location)
                    .context("Invalid TVMaze redirect Location URL")?;
                attach_query = false;
                continue;
            }

            return Ok(res);
        }

        unreachable!("loop returns or errors before exhausting MAX_REDIRECT_HOPS")
    }

    async fn get_show_optional(
        &self,
        url: &str,
        query: &[(&str, &str)],
    ) -> Result<Option<TvMazeShowResponse>> {
        let res = self.get_following_safe_redirects(url, query).await?;
        if res.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !res.status().is_success() {
            bail!("TVMaze returned HTTP {}", res.status());
        }
        let parsed: TvMazeShowResponse = read_limited_json(res, SMALL_MAX_RESPONSE_BYTES)
            .await
            .context("Invalid TVMaze show JSON")?;
        Ok(Some(parsed))
    }

    /// Connectivity test against TVMaze API (`/shows/1`), returning round-trip latency in ms.
    pub async fn test_connection(&self) -> Result<u64> {
        let url = format!("{}/shows/1", self.base_url);
        let started = Instant::now();
        let res = self
            .get_following_safe_redirects(&url, &[])
            .await
            .context("Failed to connect to TVMaze")?;
        if !res.status().is_success() {
            bail!("TVMaze returned HTTP {}", res.status());
        }
        Ok(started.elapsed().as_millis() as u64)
    }

    /// Fetch TVMaze show classification (`broadcast` vs `streaming`) and per-episode exact `airstamp`.
    pub async fn fetch_show_and_episodes(
        &self,
        imdb_id: Option<&str>,
        tvdb_id: Option<i32>,
        title: &str,
    ) -> Result<Option<(TvMazeShowMeta, Vec<TvMazeEpisodeAir>)>> {
        let mut show: Option<TvMazeShowResponse> = None;

        // 1. Lookup by IMDb ID
        if let Some(imdb) = imdb_id.map(str::trim).filter(|s| !s.is_empty()) {
            let url = format!("{}/lookup/shows", self.base_url);
            show = self.get_show_optional(&url, &[("imdb", imdb)]).await?;
        }

        // 2. Lookup by TVDB ID
        if show.is_none()
            && let Some(tvdb) = tvdb_id
        {
            let url = format!("{}/lookup/shows", self.base_url);
            let tvdb_str = tvdb.to_string();
            show = self
                .get_show_optional(&url, &[("thetvdb", tvdb_str.as_str())])
                .await?;
        }

        // 3. Fallback: singlesearch by title (strict title similarity guard; require non-empty normalized title)
        if show.is_none() && !title.trim().is_empty() {
            let url = format!("{}/singlesearch/shows", self.base_url);
            let q = title.trim();
            if let Some(parsed) = self.get_show_optional(&url, &[("q", q)]).await? {
                let expected = make_sort_title(q);
                let actual = parsed
                    .name
                    .as_deref()
                    .map(make_sort_title)
                    .unwrap_or_default();
                if !actual.is_empty()
                    && !expected.is_empty()
                    && (actual == expected
                        || actual.starts_with(&expected)
                        || expected.starts_with(&actual))
                {
                    show = Some(parsed);
                } else {
                    tracing::debug!(
                        expected_title = %q,
                        returned_title = ?parsed.name,
                        "ignoring dissimilar TVMaze singlesearch fallback"
                    );
                }
            }
        }

        let Some(show) = show else {
            return Ok(None);
        };

        let (broadcast_type, network_name) = if let Some(net) = show.network {
            (
                Some("broadcast".to_string()),
                net.name.filter(|s| !s.trim().is_empty()),
            )
        } else if let Some(web) = show.web_channel {
            (
                Some("streaming".to_string()),
                web.name.filter(|s| !s.trim().is_empty()),
            )
        } else {
            (None, None)
        };

        let meta = TvMazeShowMeta {
            tvmaze_id: show.id,
            broadcast_type,
            network_name,
        };

        let ep_url = format!("{}/shows/{}/episodes", self.base_url, show.id);
        let res = self.get_following_safe_redirects(&ep_url, &[]).await?;
        let eps_out = if res.status() == StatusCode::NOT_FOUND {
            Vec::new()
        } else if !res.status().is_success() {
            bail!(
                "TVMaze /shows/{}/episodes returned HTTP {}",
                show.id,
                res.status()
            );
        } else {
            let raw_eps: Vec<TvMazeEpisodeResponse> =
                read_limited_json(res, DEFAULT_MAX_RESPONSE_BYTES)
                    .await
                    .context("Invalid TVMaze episodes JSON")?;
            let mut out = Vec::with_capacity(raw_eps.len());
            for ep in raw_eps {
                let (Some(season), Some(episode)) = (ep.season, ep.number) else {
                    continue;
                };
                let air_timestamp = ep
                    .airstamp
                    .as_deref()
                    .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                    .map(|dt| dt.with_timezone(&Utc));
                out.push(TvMazeEpisodeAir {
                    season,
                    episode,
                    air_timestamp,
                    runtime_mins: ep.runtime.filter(|&r| r > 0),
                });
            }
            out
        };

        Ok(Some((meta, eps_out)))
    }
}
