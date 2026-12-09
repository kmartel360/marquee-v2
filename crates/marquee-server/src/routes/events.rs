use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use axum::{
    extract::State,
    http::{HeaderName, HeaderValue, header},
    response::{
        IntoResponse,
        sse::{Event, KeepAlive, Sse},
    },
};
use futures::{StreamExt as _, stream::Stream};
use serde_json::json;
use tokio_stream::wrappers::{BroadcastStream, errors::BroadcastStreamRecvError};

use crate::error::{ApiError, ErrorEnvelope};
use crate::middleware::{AuthUser, ServerState};

#[utoipa::path(
    get,
    path = "/events",
    tag = "Events",
    security(("CookieAuth" = []), ("BearerAuth" = []), ("ApiKeyAuth" = [])),
    responses(
        (status = 200, description = "Server-Sent Events stream for real-time domain updates"),
        (status = 401, description = "Unauthorized", body = ErrorEnvelope),
        (status = 403, description = "Missing library.view permission", body = ErrorEnvelope),
        (status = 429, description = "Too many concurrent SSE streams", body = ErrorEnvelope)
    )
)]
pub async fn sse_events(
    State(state): State<Arc<ServerState>>,
    AuthUser(principal): AuthUser,
) -> Result<impl IntoResponse, ApiError> {
    principal.require_permission("library.view")?;

    let permit = state.sse_semaphore.clone().try_acquire_owned().map_err(|_| {
        ApiError::TooManyRequests("Too many active real-time event connections".to_string())
    })?;

    let rx = state.runtime.events.subscribe();
    let shutdown = state.runtime.shutdown.clone().cancelled_owned();

    let stream: std::pin::Pin<Box<dyn Stream<Item = Result<Event, Infallible>> + Send>> =
        Box::pin(
            BroadcastStream::new(rx)
                .take_until(shutdown)
                .map(move |msg| {
                    let _keep_permit = &permit;
                    match msg {
                        Ok(event) => {
                            let name = event.event_name();
                            let payload =
                                serde_json::to_string(&event).unwrap_or_else(|_| "{}".to_string());
                            Ok(Event::default().event(name).data(payload))
                        }
                        Err(BroadcastStreamRecvError::Lagged(missed)) => {
                            let payload = json!({ "missed": missed }).to_string();
                            Ok(Event::default().event("system.resync").data(payload))
                        }
                    }
                }),
        );

    let sse = Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(15)));
    let headers = [
        (
            HeaderName::from_static("x-accel-buffering"),
            HeaderValue::from_static("no"),
        ),
        (
            header::CACHE_CONTROL,
            HeaderValue::from_static("no-cache, no-store"),
        ),
    ];
    Ok((headers, sse))
}
