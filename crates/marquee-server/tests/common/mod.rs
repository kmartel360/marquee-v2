use std::sync::Arc;

use tempfile::TempDir;

use marquee_core::{AppRuntime, SecretKey};
use marquee_db::DbPools;
use marquee_integrations::HttpClientFactory;
use marquee_server::{ProxyConfig, build_router};

/// Boots an isolated SQLite-backed `AppRuntime` and Axum router in a temporary directory.
pub async fn boot_test_env(db_filename: &str) -> (TempDir, Arc<AppRuntime>, axum::Router) {
    let dir = TempDir::new().expect("temp dir");
    let db_path = dir.path().join(db_filename);
    let url = format!("sqlite://{}?mode=rwc", db_path.display());
    let db = DbPools::connect_and_migrate(&url)
        .await
        .expect("connect and migrate");
    let key = Arc::new(SecretKey::ephemeral_for_tests());
    let runtime = Arc::new(AppRuntime::with_options(
        db,
        key.clone(),
        key.source,
        HttpClientFactory::new_default(),
        dir.path().to_path_buf(),
    ));
    let app = build_router(runtime.clone(), ProxyConfig::default());
    (dir, runtime, app)
}
