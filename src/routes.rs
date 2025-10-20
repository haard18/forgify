use axum::{
    Router, 
    routing::{post, get},
    extract::{Json, State, Path, ws::{WebSocket, WebSocketUpgrade, Message}},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use futures_util::SinkExt;
use sqlx::SqlitePool;
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use std::sync::Arc;
use std::collections::HashMap;
use tokio::sync::broadcast;

use crate::{deploy, config::ForgeConfig, utils};

/// Shared application state accessible to all route handlers
#[derive(Clone)]
pub struct AppState {
    pub pool: SqlitePool,
    pub config: Arc<ForgeConfig>,
    pub log_broadcaster: Arc<tokio::sync::RwLock<HashMap<String, broadcast::Sender<String>>>>,
}

/// Request payload for /deploy endpoint
#[derive(Debug, Deserialize)]
pub struct DeployRequest {
    /// Git repository URL (https or ssh)
    pub repo: String,
    
    /// Git branch to deploy (optional, defaults to "main")
    pub branch: Option<String>,
    
    /// Domain name for reverse proxy (optional)
    pub domain: Option<String>,
    
    /// Environment variables as key-value pairs (optional)
    pub env: Option<HashMap<String, String>>,
    
    /// Build command to run before starting (optional)
    /// Example: "npm install && npm run build"
    pub build_command: Option<String>,
    
    /// Run command to start the application (optional)
    /// Example: "npm start" or "python app.py"
    /// If not provided, will be auto-detected based on project type
    pub run_command: Option<String>,
}

/// Response from /deploy endpoint
#[derive(Debug, Serialize)]
pub struct DeployResponse {
    pub status: String,
    pub app_id: String,
    pub deployment_id: String,
    pub message: String,
    pub logs_ws: String,
}

/// Health check response
#[derive(Debug, Serialize)]
pub struct HealthResponse {
    pub status: String,
    pub version: String,
}

/// Create Axum router with all API routes
pub fn create_routes(pool: SqlitePool, config: Arc<ForgeConfig>) -> Router {
    let log_broadcaster = Arc::new(tokio::sync::RwLock::new(HashMap::new()));
    let state = AppState { pool, config, log_broadcaster };
    
    Router::new()
        .route("/health", get(health_handler))
        .route("/deploy", post(deploy_handler))
        .route("/apps/{app_id}/logs", get(logs_websocket_handler))
        .with_state(state)
}

/// GET /health - Simple health check endpoint
async fn health_handler() -> Json<HealthResponse> {
    Json(HealthResponse {
        status: "ok".to_string(),
        version: "0.1.0".to_string(),
    })
}

/// POST /deploy - Main deployment endpoint
/// 
/// Accepts a JSON payload with repository URL, branch, domain, and environment variables.
/// Creates a new app and deployment record, then spawns an async task to build and run the container.
async fn deploy_handler(
    State(state): State<AppState>,
    Json(payload): Json<DeployRequest>,
) -> Result<Json<DeployResponse>, AppError> {
    tracing::info!("Received deploy request for repo: {}", payload.repo);

    // Generate unique IDs
    let app_id = Uuid::new_v4().to_string();
    let deployment_id = Uuid::new_v4().to_string();
    
    // Extract app name from repo URL
    let app_name = utils::extract_repo_name(&payload.repo);
    let branch = payload.branch.clone().unwrap_or_else(|| "main".to_string());

    // Insert app into database
    sqlx::query(
        "INSERT INTO apps (id, name, repo_url, branch, domain) VALUES (?, ?, ?, ?, ?)"
    )
    .bind(&app_id)
    .bind(&app_name)
    .bind(&payload.repo)
    .bind(&branch)
    .bind(&payload.domain)
    .execute(&state.pool)
    .await
    .map_err(|e| {
        tracing::error!("Failed to insert app: {}", e);
        AppError::DatabaseError(e.to_string())
    })?;

    // Insert environment variables if provided
    if let Some(env_vars) = &payload.env {
        for (key, value) in env_vars {
            sqlx::query("INSERT INTO env_vars (app_id, key, value) VALUES (?, ?, ?)")
                .bind(&app_id)
                .bind(key)
                .bind(value)
                .execute(&state.pool)
                .await
                .map_err(|e| {
                    tracing::error!("Failed to insert env var: {}", e);
                    AppError::DatabaseError(e.to_string())
                })?;
        }
    }

    // Create initial deployment record with "building" status
    sqlx::query("INSERT INTO deployments (id, app_id, status) VALUES (?, ?, 'building')")
        .bind(&deployment_id)
        .bind(&app_id)
        .execute(&state.pool)
        .await
        .map_err(|e| {
            tracing::error!("Failed to insert deployment: {}", e);
            AppError::DatabaseError(e.to_string())
        })?;

    tracing::info!(
        "Created app {} and deployment {} - spawning build task",
        app_id,
        deployment_id
    );

    // Create broadcast channel for logs
    let (log_tx, _) = broadcast::channel(100);
    {
        let mut broadcasters = state.log_broadcaster.write().await;
        broadcasters.insert(app_id.clone(), log_tx.clone());
    }

    // Spawn async task to build and run container
    // This runs in the background and doesn't block the response
    tokio::spawn(deploy::build_and_run_container(
        app_id.clone(),
        deployment_id.clone(),
        payload,
        state.pool.clone(),
        state.config.clone(),
        log_tx,
        state.log_broadcaster.clone(),
    ));

    // Generate WebSocket URL
    let logs_ws = format!("ws://{}/apps/{}/logs", 
        state.config.listen_addr.replace("0.0.0.0", "localhost"),
        app_id
    );

    // Return immediate response
    Ok(Json(DeployResponse {
        status: "building".to_string(),
        app_id,
        deployment_id,
        message: "Deployment started. Container will be built and started in the background.".to_string(),
        logs_ws,
    }))
}

/// WebSocket handler for streaming logs
async fn logs_websocket_handler(
    State(state): State<AppState>,
    Path(app_id): Path<String>,
    ws: WebSocketUpgrade,
) -> Response {
    ws.on_upgrade(move |socket| handle_logs_socket(socket, app_id, state))
}

/// Handle WebSocket connection for log streaming
async fn handle_logs_socket(mut socket: WebSocket, app_id: String, state: AppState) {
    tracing::info!("WebSocket connection established for app {}", app_id);

    // Get the broadcast receiver for this app
    let mut rx = {
        let broadcasters = state.log_broadcaster.read().await;
        match broadcasters.get(&app_id) {
            Some(tx) => tx.subscribe(),
            None => {
                let _ = socket.send(Message::Text(
                    format!("Error: No deployment found for app {}", app_id).into()
                )).await;
                let _ = socket.close().await;
                return;
            }
        }
    };

    // Send initial message
    let _ = socket.send(Message::Text(
        format!("Connected to logs for app: {}\n", app_id).into()
    )).await;

    // Stream logs to WebSocket
    loop {
        tokio::select! {
            result = rx.recv() => {
                match result {
                    Ok(log_line) => {
                        if socket.send(Message::Text(log_line.into())).await.is_err() {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(n)) => {
                        let _ = socket.send(Message::Text(
                            format!("[Warning: {} messages were dropped due to slow consumer]\n", n).into()
                        )).await;
                    }
                    Err(broadcast::error::RecvError::Closed) => {
                        // Deployment complete, close the WebSocket connection
                        let _ = socket.send(Message::Text(
                            "[Info] Deployment complete. Closing connection.\n".to_string().into()
                        )).await;
                        break;
                    }
                }
            }
            result = socket.recv() => {
                // Client sent a message or disconnected
                if result.is_none() {
                    break;
                }
            }
        }
    }

    tracing::info!("WebSocket connection closed for app {}", app_id);
}

/// Custom error type for API responses
#[derive(Debug)]
pub enum AppError {
    DatabaseError(String),
    #[allow(dead_code)]
    ValidationError(String),
    #[allow(dead_code)]
    InternalError(String),
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let (status, error_message) = match self {
            AppError::DatabaseError(msg) => (StatusCode::INTERNAL_SERVER_ERROR, msg),
            AppError::ValidationError(msg) => (StatusCode::BAD_REQUEST, msg),
            AppError::InternalError(msg) => (StatusCode::INTERNAL_SERVER_ERROR, msg),
        };

        let body = Json(serde_json::json!({
            "error": error_message
        }));

        (status, body).into_response()
    }
}
