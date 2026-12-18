use m3u8_server::{build_router, config::ServerConfig, init_state};
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    if std::env::args().any(|a| a == "--print-default-config") {
        println!(
            "{}",
            serde_json::to_string_pretty(&ServerConfig::default())?
        );
        return Ok(());
    }

    let (cfg, source) = ServerConfig::load()?;
    cfg.validate()?;
    let listen = cfg.listen_addr.clone();
    tracing::info!(
        "config: {}",
        source.map_or("built-in defaults + env".into(), |p| p
            .display()
            .to_string())
    );
    tracing::info!(
        "data_dir={} tmp_dir={} bin_dir={}",
        cfg.data_dir.display(),
        cfg.tmp_dir().display(),
        cfg.bin_dir().display()
    );
    tracing::info!(
        "max_concurrent_jobs={} rate_limit_kib={} gc_ttl_hours={}",
        cfg.max_concurrent_jobs,
        cfg.rate_limit_kib,
        cfg.gc_ttl_hours
    );

    let state = init_state(cfg).await?;
    state.push_log(
        "INFO",
        format!(
            "pianku-m3u8-server v{} listening on http://{listen}",
            env!("CARGO_PKG_VERSION")
        ),
    );
    let listener = tokio::net::TcpListener::bind(&listen).await?;
    axum::serve(listener, build_router(state))
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}
