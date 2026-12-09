use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::Duration;

use anyhow::bail;
use backon::{ExponentialBuilder, Retryable};
use governor::{DefaultDirectRateLimiter, Quota, RateLimiter};
use moka::future::Cache;
use reqwest::{StatusCode, header::HeaderMap};

const MAX_RESPONSE_CACHE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_RETRY_AFTER_SECS: u64 = 60;

#[derive(Debug)]
pub enum TransientError<E> {
    Transient(E),
    Permanent(E),
}

impl<E> TransientError<E> {
    pub fn is_transient(&self) -> bool {
        matches!(self, Self::Transient(_))
    }

    pub fn into_inner(self) -> E {
        match self {
            Self::Transient(e) | Self::Permanent(e) => e,
        }
    }
}

pub fn is_transient_status(status: StatusCode) -> bool {
    matches!(
        status,
        StatusCode::TOO_MANY_REQUESTS
            | StatusCode::REQUEST_TIMEOUT
            | StatusCode::INTERNAL_SERVER_ERROR
            | StatusCode::BAD_GATEWAY
            | StatusCode::SERVICE_UNAVAILABLE
            | StatusCode::GATEWAY_TIMEOUT
    )
}

/// Extract a bounded `Retry-After` duration (numeric seconds) from HTTP response headers.
pub fn parse_retry_after(headers: &HeaderMap) -> Option<Duration> {
    let raw = headers.get(reqwest::header::RETRY_AFTER)?.to_str().ok()?.trim();
    if let Ok(secs) = raw.parse::<u64>() {
        return Some(Duration::from_secs(secs.min(MAX_RETRY_AFTER_SECS)));
    }
    None
}

/// Instance-owned outbound rate limiting, exponential backoff, and short-lived response caching.
///
/// Replaces v1's process-global `OnceLock<Mutex<...>>` rate limiters.
#[derive(Clone)]
pub struct HttpResilience {
    rate_limiters: Cache<String, Arc<DefaultDirectRateLimiter>>,
    response_cache: Cache<String, String>,
    retry_min_delay: Duration,
    retry_max_delay: Duration,
    retry_max_times: usize,
}

impl Default for HttpResilience {
    fn default() -> Self {
        Self::new()
    }
}

impl HttpResilience {
    pub fn new() -> Self {
        Self::with_config(
            Duration::from_secs(300),
            Duration::from_millis(250),
            Duration::from_secs(4),
            3,
        )
    }

    pub fn with_retry_delays(
        retry_min_delay: Duration,
        retry_max_delay: Duration,
        retry_max_times: usize,
    ) -> Self {
        Self::with_config(
            Duration::from_secs(300),
            retry_min_delay,
            retry_max_delay,
            retry_max_times,
        )
    }

    pub fn with_config(
        cache_ttl: Duration,
        retry_min_delay: Duration,
        retry_max_delay: Duration,
        retry_max_times: usize,
    ) -> Self {
        let rate_limiters = Cache::builder()
            .max_capacity(2048)
            .time_to_idle(Duration::from_secs(1800))
            .build();
        let response_cache = Cache::builder()
            .max_capacity(MAX_RESPONSE_CACHE_BYTES)
            .weigher(|k: &String, v: &String| -> u32 {
                k.len().saturating_add(v.len()).clamp(1, u32::MAX as usize) as u32
            })
            .time_to_live(cache_ttl)
            .build();
        Self {
            rate_limiters,
            response_cache,
            retry_min_delay,
            retry_max_delay,
            retry_max_times,
        }
    }

    /// Non-blocking per-minute quota check (e.g., indexer API limits).
    pub async fn check_rate_limit(&self, key: &str, max_per_min: u32) -> anyhow::Result<()> {
        if max_per_min == 0 {
            return Ok(());
        }
        let Some(quota_n) = NonZeroU32::new(max_per_min) else {
            return Ok(());
        };
        let cache_key = format!("rpm:{max_per_min}:{key}");
        let limiter = self
            .rate_limiters
            .get_with(cache_key, async move {
                Arc::new(RateLimiter::direct(Quota::per_minute(quota_n)))
            })
            .await;

        if limiter.check().is_err() {
            bail!("Rate limit reached ({max_per_min} queries/min)");
        }
        Ok(())
    }

    /// Async token-bucket pacing (waits until one permit is available).
    pub async fn acquire_rate_limit(&self, key: &str, max_per_sec: u32) {
        let Some(quota_n) = NonZeroU32::new(max_per_sec.max(1)) else {
            return;
        };
        let cache_key = format!("rps:{max_per_sec}:{key}");
        let limiter = self
            .rate_limiters
            .get_with(cache_key, async move {
                Arc::new(RateLimiter::direct(Quota::per_second(quota_n)))
            })
            .await;
        limiter.until_ready().await;
    }

    pub async fn get_cached(&self, key: &str) -> Option<String> {
        self.response_cache.get(key).await
    }

    pub async fn put_cached(&self, key: String, value: String) {
        self.response_cache.insert(key, value).await;
    }

    /// Retry an idempotent async operation with exponential backoff when it fails with
    /// [`TransientError::Transient`]. Do not wrap non-idempotent POST mutations unless safe.
    pub async fn retry_transient<F, Fut, T, E>(&self, op: F) -> Result<T, E>
    where
        F: FnMut() -> Fut,
        Fut: std::future::Future<Output = Result<T, TransientError<E>>>,
    {
        let backoff = ExponentialBuilder::default()
            .with_min_delay(self.retry_min_delay)
            .with_max_delay(self.retry_max_delay)
            .with_max_times(self.retry_max_times)
            .with_jitter();

        op.retry(backoff)
            .when(TransientError::is_transient)
            .await
            .map_err(TransientError::into_inner)
    }
}
