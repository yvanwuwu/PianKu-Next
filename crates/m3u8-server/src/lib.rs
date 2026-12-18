//! PianKu remote m3u8 node.
//!
//! Wire-compatible with the old TunnelDL `tunnel-server` m3u8 endpoints
//! (`/health`, `/logs`, `/jobs…`, `/remnants`), plus:
//! - jobs persisted to `jobs.json` and resumed after a restart,
//! - a download concurrency limit and an optional per-job rate limit,
//! - Server-Sent Events: `/jobs/{id}/events` and `/events`,
//! - constant-time token check, disk-space guard.

pub mod config;
pub mod handlers;
pub mod range;
pub mod state;
pub mod worker;

use axum::{
    Router, middleware,
    routing::{get, post},
};
use state::AppState;
use std::sync::Arc;

pub fn build_router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/health", get(handlers::health))
        .route("/logs", get(handlers::get_server_logs))
        .route("/events", get(handlers::all_events))
        .route("/jobs", post(handlers::create_job))
        .route(
            "/jobs/{job_id}",
            get(handlers::get_job).delete(handlers::delete_job),
        )
        .route("/jobs/{job_id}/logs", get(handlers::get_job_logs))
        .route("/jobs/{job_id}/events", get(handlers::job_events))
        .route(
            "/jobs/{job_id}/download",
            get(handlers::download_job_tar).head(handlers::download_job_tar),
        )
        .route("/remnants", get(handlers::check_remnants))
        .layer(middleware::from_fn_with_state(
            Arc::clone(&state),
            handlers::auth_middleware,
        ))
        .with_state(state)
}

/// Creates the state dirs, restores persisted jobs and starts the GC loop.
pub async fn init_state(cfg: config::ServerConfig) -> anyhow::Result<Arc<AppState>> {
    config::ensure_dir(&cfg.data_dir)?;
    config::ensure_dir(&cfg.tmp_dir())?;
    let state = Arc::new(AppState::new(cfg));
    worker::restore_jobs(&state).await;
    let gc = Arc::clone(&state);
    tokio::spawn(worker::run_gc_loop(gc));
    Ok(state)
}
