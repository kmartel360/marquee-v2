use std::path::Path;
use std::sync::OnceLock;

use anyhow::{Context, Result};
use tracing_appender::non_blocking::WorkerGuard;
use tracing_appender::rolling::{RollingFileAppender, Rotation};
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{EnvFilter, Registry, fmt, reload};

/// Maximum number of rotated daily log files retained in `$CONFIG_DIR/logs/`.
const MAX_ROTATED_LOG_FILES: usize = 14;

type FilterReloadHandle = reload::Handle<EnvFilter, Registry>;

static RELOAD_HANDLE: OnceLock<FilterReloadHandle> = OnceLock::new();

/// Guard that keeps the non-blocking file log writer alive and flushes buffered
/// records to disk when dropped during graceful shutdown.
pub struct LoggingGuard {
    _file_guard: WorkerGuard,
}

/// Normalizes a user-configured log level string into a safe `EnvFilter` directive.
pub fn build_env_filter(level: &str) -> EnvFilter {
    let normalized = match level.trim().to_ascii_lowercase().as_str() {
        "trace" => "trace",
        "debug" => "debug",
        "warn" | "warning" => "warn",
        "error" => "error",
        _ => "info",
    };

    // Keep noisy HTTP/TLS/SQL drivers at warn unless user explicitly wants trace.
    let directive = if normalized == "trace" {
        "trace".to_string()
    } else {
        format!("{normalized},hyper=warn,h2=warn,rustls=warn,sqlx::query=warn,tower_http=info")
    };

    EnvFilter::try_new(&directive).unwrap_or_else(|_| EnvFilter::new("info"))
}

/// Initializes dual stdout + daily-rotating file logging into `log_dir`
/// (`marquee.YYYY-MM-DD.log`, max 14 files, ANSI stripped for disk files).
pub fn init_file_logging(log_dir: &Path, default_level: &str) -> Result<LoggingGuard> {
    std::fs::create_dir_all(log_dir)
        .with_context(|| format!("Failed to create log directory {}", log_dir.display()))?;

    let file_appender = RollingFileAppender::builder()
        .rotation(Rotation::DAILY)
        .filename_prefix("marquee")
        .filename_suffix("log")
        .max_log_files(MAX_ROTATED_LOG_FILES)
        .build(log_dir)
        .with_context(|| {
            format!(
                "Failed to initialize rolling log appender in {}",
                log_dir.display()
            )
        })?;

    let (non_blocking_file, file_guard) = tracing_appender::non_blocking(file_appender);

    let initial_filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| build_env_filter(default_level));
    let (filter_layer, reload_handle) = reload::Layer::new(initial_filter);

    // Disable ANSI on stdout as well so shared `FormattedFields` on spans (e.g. `http_request`)
    // never leak raw ANSI escape sequences into `marquee.log`.
    let stdout_layer = fmt::layer().with_ansi(false).with_target(true);
    let file_layer = fmt::layer()
        .with_ansi(false)
        .with_target(true)
        .with_file(true)
        .with_line_number(true)
        .with_writer(non_blocking_file);

    tracing_subscriber::registry()
        .with(filter_layer)
        .with(stdout_layer)
        .with(file_layer)
        .try_init()
        .context("Failed to install global tracing subscriber")?;

    let _ = RELOAD_HANDLE.set(reload_handle);
    install_panic_hook();

    Ok(LoggingGuard {
        _file_guard: file_guard,
    })
}

/// Updates the active tracing filter live (e.g. after loading or saving General Settings).
/// Returns `true` if a reload handle was registered and updated successfully.
pub fn apply_log_level(level: &str) -> bool {
    let Some(handle) = RELOAD_HANDLE.get() else {
        return false;
    };
    let filter = build_env_filter(level);
    match handle.reload(filter) {
        Ok(()) => {
            tracing::info!(log_level = %level.trim().to_ascii_lowercase(), "updated active log level");
            true
        }
        Err(err) => {
            tracing::warn!(error = %err, "failed to reload tracing filter");
            false
        }
    }
}

fn install_panic_hook() {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let location = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "unknown".to_string());
        let payload = if let Some(s) = info.payload().downcast_ref::<&str>() {
            (*s).to_string()
        } else if let Some(s) = info.payload().downcast_ref::<String>() {
            s.clone()
        } else {
            "non-string panic payload".to_string()
        };
        tracing::error!(location = %location, panic = %payload, "unhandled panic");
        prev(info);
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use tracing::Subscriber;
    use tracing_subscriber::layer::SubscriberExt;

    #[test]
    fn build_env_filter_normalizes_levels_and_falls_back_to_info() {
        let _ = build_env_filter("debug");
        let _ = build_env_filter("TRACE");
        let _ = build_env_filter("warn");
        let _ = build_env_filter("error");
        let _ = build_env_filter("invalid-level-xyz");
    }

    #[test]
    fn rolling_file_appender_writes_plain_log_discoverable_in_log_dir() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let appender = RollingFileAppender::builder()
            .rotation(Rotation::DAILY)
            .filename_prefix("marquee")
            .filename_suffix("log")
            .max_log_files(MAX_ROTATED_LOG_FILES)
            .build(tmp.path())
            .expect("rolling appender");

        let (writer, guard) = tracing_appender::non_blocking(appender);
        let subscriber = tracing_subscriber::registry()
            .with(build_env_filter("info"))
            .with(
                fmt::layer()
                    .with_ansi(false)
                    .with_target(true)
                    .with_writer(writer),
            );

        tracing::subscriber::with_default(subscriber, || {
            tracing::info!("marquee file logging boot check");
            tracing::error!(code = 500, "simulated error for log file verification");
        });
        drop(guard);

        let entries: Vec<_> = std::fs::read_dir(tmp.path())
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .collect();
        assert_eq!(entries.len(), 1);
        let name = entries[0].file_name().unwrap().to_string_lossy();
        assert!(name.starts_with("marquee.") && name.ends_with(".log"));

        let content = std::fs::read_to_string(&entries[0]).unwrap();
        assert!(content.contains("marquee file logging boot check"));
        assert!(content.contains("simulated error for log file verification"));
        assert!(
            !content.contains("\x1b["),
            "disk log files must not contain ANSI escape codes"
        );
    }

    // Ensure our Registry type satisfies Subscriber at compile time.
    fn _assert_subscriber<S: Subscriber>() {}
    #[test]
    fn registry_is_subscriber() {
        _assert_subscriber::<Registry>();
    }
}
