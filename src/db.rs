use sqlx::{SqlitePool, sqlite::SqlitePoolOptions};
use anyhow::Context;
use std::path::Path;

/// Initialize SQLite database connection pool and create tables if they don't exist
pub async fn init_db(database_url: &str) -> anyhow::Result<SqlitePool> {
    // Extract file path from database URL and ensure parent directory exists
    if let Some(db_path) = database_url.strip_prefix("sqlite://") {
        let path = Path::new(db_path);
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                tokio::fs::create_dir_all(parent)
                    .await
                    .context("Failed to create database directory")?;
            }
        }
    }

    // Create connection pool with reasonable defaults
    let pool = SqlitePoolOptions::new()
        .max_connections(5)
        .connect(database_url)
        .await
        .context("Failed to connect to database")?;

    // Run migrations - create tables if they don't exist
    // apps table: stores application metadata
    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS apps (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            domain TEXT,
            repo_url TEXT NOT NULL,
            branch TEXT DEFAULT 'main',
            created_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP
        )
        "#
    )
    .execute(&pool)
    .await
    .context("Failed to create apps table")?;

    // deployments table: stores build and deployment status
    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS deployments (
            id TEXT PRIMARY KEY,
            app_id TEXT NOT NULL,
            status TEXT NOT NULL,
            image_id TEXT,
            container_id TEXT,
            created_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
            FOREIGN KEY (app_id) REFERENCES apps(id)
        )
        "#
    )
    .execute(&pool)
    .await
    .context("Failed to create deployments table")?;

    // env_vars table: stores environment variables for each app
    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS env_vars (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            app_id TEXT NOT NULL,
            key TEXT NOT NULL,
            value TEXT NOT NULL,
            FOREIGN KEY (app_id) REFERENCES apps(id)
        )
        "#
    )
    .execute(&pool)
    .await
    .context("Failed to create env_vars table")?;

    tracing::info!("Database tables initialized successfully");
    
    Ok(pool)
}
