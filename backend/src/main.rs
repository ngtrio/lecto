use std::net::SocketAddr;
use std::sync::Arc;

use lecto_backend::build_router;
use lecto_backend::config::AppConfig;
use lecto_backend::db::init_db;
use lecto_backend::state::AppState;
use lecto_backend::storage::LocalFsStore;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("lecto_backend=info,tower_http=info")),
        )
        .init();

    let config = AppConfig::from_env()?;
    let db = init_db(&config.database_url).await?;
    let storage = Arc::new(LocalFsStore::new(&config.data_dir));

    let addr = SocketAddr::from(([0, 0, 0, 0], config.port));
    let state = AppState::new(db, storage, config);
    state.translation.ensure_worker_started();

    let app = build_router(state);
    let listener = tokio::net::TcpListener::bind(addr).await?;
    tracing::info!("Lecto server listening on http://{addr}");
    axum::serve(listener, app).await?;
    Ok(())
}
