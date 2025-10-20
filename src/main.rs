mod config;
mod db;
mod models;
mod routes;
mod deploy;
mod utils;

use tracing_subscriber::FmtSubscriber;
use std::sync::Arc;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // Initialize logging with INFO level by default
    let subscriber = FmtSubscriber::builder()
        .with_max_level(tracing::Level::INFO)
        .finish();
    tracing::subscriber::set_global_default(subscriber)?;

    tracing::info!("Starting Forgify PaaS v0.1");

    // Load configuration from config.toml
    let cfg = config::load_config()?;
    tracing::info!("Configuration loaded successfully");

    // Connect to database and run migrations
    let pool = db::init_db(&cfg.database_url).await?;
    tracing::info!("Database initialized at {}", cfg.database_url);

    // Wrap config in Arc for sharing across handlers
    let cfg = Arc::new(cfg);

    // Build Axum routes with shared state
    let app = routes::create_routes(pool.clone(), cfg.clone());

    // Start HTTP server
    tracing::info!("Forgify running on {}", cfg.listen_addr);
    let listener = tokio::net::TcpListener::bind(&cfg.listen_addr).await?;
    axum::serve(listener, app).await?;

    Ok(())
}
