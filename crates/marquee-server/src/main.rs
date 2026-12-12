use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};

use marquee_core::{AppRuntime, JobEngine, OutboxDispatcher, SecretKey};
use marquee_db::DbPools;
use marquee_integrations::HttpClientFactory;
use marquee_server::{ProxyConfig, build_router};

#[derive(Debug, Parser)]
#[command(
    name = "marquee",
    version,
    about = "Marquee v2.0 — Self-contained media management platform"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Start the Marquee HTTP server (default)
    Serve,
    /// Print the `/api/v1` OpenAPI 3.1 document (used for `ui/src/api/schema.d.ts` codegen)
    Openapi {
        /// Write to this file instead of stdout
        #[arg(long, short)]
        output: Option<PathBuf>,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.command.unwrap_or(Commands::Serve) {
        Commands::Serve => run_server().await,
        Commands::Openapi { output } => export_openapi(output),
    }
}

fn export_openapi(output: Option<PathBuf>) -> Result<()> {
    let doc = marquee_server::openapi_document();
    let json = serde_json::to_string_pretty(&doc).context("Failed to serialize OpenAPI document")?;
    match output {
        Some(path) => std::fs::write(&path, json)
            .with_context(|| format!("Failed to write {}", path.display()))?,
        None => println!("{json}"),
    }
    Ok(())
}

async fn run_server() -> Result<()> {
    let config_dir = std::env::var("CONFIG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("./config"));
    let log_dir = config_dir.join("logs");
    let _log_guard = marquee_server::logging::init_file_logging(&log_dir, "info")?;

    let database_url = std::env::var("DATABASE_URL").unwrap_or_else(|_| {
        let db_path = config_dir.join("marquee.sqlite");
        format!("sqlite://{}?mode=rwc", db_path.display())
    });
    let bind_addr: SocketAddr = std::env::var("MARQUEE_BIND")
        .unwrap_or_else(|_| "0.0.0.0:9898".to_string())
        .parse()
        .context("Invalid MARQUEE_BIND socket address")?;
    let secret_env = std::env::var("MARQUEE_SECRET_KEY").ok();

    let secret_key = Arc::new(SecretKey::load_or_create(secret_env.as_deref(), &config_dir)?);
    let db = DbPools::connect_and_migrate(&database_url).await?;
    let runtime = Arc::new(AppRuntime::with_options(
        db,
        secret_key.clone(),
        secret_key.source,
        HttpClientFactory::from_config_dir(&config_dir),
        config_dir.clone(),
    ));

    // Load persisted General Settings once at startup to apply log_level and reverse-proxy config.
    let persisted_general = runtime.settings.get_general_saved().await.ok().flatten();
    if !marquee_server::logging::is_rust_log_overridden()
        && let Some(ref general) = persisted_general
    {
        marquee_server::logging::apply_log_level(&general.log_level);
    }

    let listener = tokio::net::TcpListener::bind(bind_addr)
        .await
        .with_context(|| format!("Failed to bind to {bind_addr}"))?;

    let _ = runtime.jobs.recover_stale_leases().await?;
    let _ = runtime.outbox.recover_stale_processing().await?;
    JobEngine::spawn_workers(runtime.clone());
    OutboxDispatcher::spawn_loop(runtime.clone(), runtime.default_outbox_handler());

    let proxy = ProxyConfig::from_env_and_general(persisted_general.as_ref());
    let app = build_router(runtime.clone(), proxy);

    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        addr = %bind_addr,
        log_dir = %log_dir.display(),
        "marquee v2 listening"
    );

    let shutdown_token = runtime.shutdown.clone();
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async move {
        shutdown_signal().await;
        // Cancel runtime immediately so long-lived SSE connections terminate and unblock serve drain.
        shutdown_token.cancel();
    })
    .await
    .context("HTTP server exited with error")?;

    let drained = runtime.shutdown_gracefully(Duration::from_secs(15)).await;
    if !drained {
        tracing::warn!("graceful shutdown drain timeout elapsed with active background tasks");
    }
    runtime.db.close_gracefully().await;
    tracing::info!("marquee v2 shut down cleanly");
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sig.recv().await;
        } else {
            std::future::pending::<()>().await;
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {}
        _ = terminate => {}
    }
}
