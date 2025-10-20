use crate::{routes::DeployRequest, config::ForgeConfig};
use bollard::Docker;
use bollard::models::HostConfig;
use futures::stream::StreamExt;
use sqlx::SqlitePool;
use std::sync::Arc;
use std::path::PathBuf;
use std::collections::HashMap;
use tokio::sync::broadcast;

/// Main deployment function that orchestrates the build and run process
/// 
/// This function:
/// 1. Clones the Git repository to the build directory
/// 2. Builds a Docker image from the repository
/// 3. Runs a container from the built image with environment variables
/// 4. Updates deployment status in the database
/// 
/// Runs asynchronously in the background after /deploy endpoint returns
pub async fn build_and_run_container(
    app_id: String,
    deployment_id: String,
    payload: DeployRequest,
    pool: SqlitePool,
    config: Arc<ForgeConfig>,
    log_tx: broadcast::Sender<String>,
    log_broadcaster: Arc<tokio::sync::RwLock<HashMap<String, broadcast::Sender<String>>>>,
) {
    let _ = log_tx.send(format!("🚀 Starting deployment for {}\n", payload.repo));
    tracing::info!(
        "Starting deployment {} for app {} from repo {}",
        deployment_id,
        app_id,
        payload.repo
    );

    // Step 1: Clone repository
    let _ = log_tx.send("📦 Cloning repository...\n".to_string());
    let clone_path = match clone_repository(&app_id, &payload.repo, &payload.branch, &config).await {
        Ok(path) => {
            let msg = format!("✅ Repository cloned to {:?}\n", path);
            let _ = log_tx.send(msg.clone());
            tracing::info!("Repository cloned successfully to {:?}", path);
            path
        }
        Err(e) => {
            let msg = format!("❌ Failed to clone repository: {}\n", e);
            let _ = log_tx.send(msg.clone());
            tracing::error!("Failed to clone repository: {}", e);
            update_deployment_status(&pool, &deployment_id, "failed").await;
            // Cleanup broadcaster
            cleanup_broadcaster(&log_broadcaster, &app_id).await;
            return;
        }
    };

    // Step 2: Load environment variables from database
    let env_vars = match load_env_vars(&pool, &app_id).await {
        Ok(vars) => vars,
        Err(e) => {
            tracing::error!("Failed to load environment variables: {}", e);
            HashMap::new()
        }
    };

    // Step 3: Check if Dockerfile exists - use Docker if available, otherwise run commands directly
    let dockerfile_path = clone_path.join("Dockerfile");
    let process_id = if dockerfile_path.exists() {
        // Docker-based deployment
        tracing::info!("Dockerfile found, using Docker deployment");
        let _ = log_tx.send("🐳 Building Docker image...\n".to_string());
        let image_tag = format!("forgify-{}", app_id);
        let image_id = match build_docker_image(&clone_path, &image_tag, &config, &log_tx).await {
            Ok(id) => {
                let msg = format!("✅ Docker image built: {}\n", id);
                let _ = log_tx.send(msg);
                tracing::info!("Docker image built successfully: {}", id);
                id
            }
            Err(e) => {
                let msg = format!("❌ Failed to build Docker image: {}\n", e);
                let _ = log_tx.send(msg);
                tracing::error!("Failed to build Docker image: {}", e);
                update_deployment_status(&pool, &deployment_id, "failed").await;
                cleanup_broadcaster(&log_broadcaster, &app_id).await;
                return;
            }
        };

        // Update deployment with image_id
        if let Err(e) = sqlx::query("UPDATE deployments SET image_id = ? WHERE id = ?")
            .bind(&image_id)
            .bind(&deployment_id)
            .execute(&pool)
            .await
        {
            tracing::error!("Failed to update deployment with image_id: {}", e);
        }

        // Run container
        let _ = log_tx.send("🚀 Starting Docker container...\n".to_string());
        match run_docker_container(&image_tag, &app_id, env_vars, &config, &log_tx, &pool, &deployment_id).await {
            Ok(id) => {
                let msg = format!("✅ Container started: {}\n", id);
                let _ = log_tx.send(msg);
                tracing::info!("Container started successfully: {}", id);
                id
            }
            Err(e) => {
                let msg = format!("❌ Failed to start container: {}\n", e);
                let _ = log_tx.send(msg);
                tracing::error!("Failed to start container: {}", e);
                update_deployment_status(&pool, &deployment_id, "failed").await;
                cleanup_broadcaster(&log_broadcaster, &app_id).await;
                return;
            }
        }
    } else {
        // Native process deployment (no Docker)
        let _ = log_tx.send("📝 No Dockerfile found, using native deployment\n".to_string());
        tracing::info!("No Dockerfile found, using native process deployment");

        // Run build command if provided
        if let Some(build_cmd) = &payload.build_command {
            let msg = format!("🔨 Running build command: {}\n", build_cmd);
            let _ = log_tx.send(msg);
            tracing::info!("Running build command: {}", build_cmd);
            if let Err(e) = run_command(&clone_path, build_cmd, &env_vars, &log_tx).await {
                let msg = format!("❌ Build failed: {}\n", e);
                let _ = log_tx.send(msg);
                tracing::error!("Build command failed: {}", e);
                update_deployment_status(&pool, &deployment_id, "failed").await;
                return;
            }
            let _ = log_tx.send("✅ Build completed successfully\n".to_string());
            tracing::info!("Build command completed successfully");
        }

        // Determine run command
        let run_cmd = if let Some(cmd) = &payload.run_command {
            cmd.clone()
        } else {
            // Auto-detect run command based on project type
            match detect_run_command(&clone_path).await {
                Ok(cmd) => {
                    let msg = format!("🔍 Auto-detected run command: {}\n", cmd);
                    let _ = log_tx.send(msg);
                    tracing::info!("Auto-detected run command: {}", cmd);
                    cmd
                }
                Err(e) => {
                    let msg = format!("❌ Failed to detect run command: {}\n", e);
                    let _ = log_tx.send(msg);
                    tracing::error!("Failed to detect run command: {}", e);
                    update_deployment_status(&pool, &deployment_id, "failed").await;
                    cleanup_broadcaster(&log_broadcaster, &app_id).await;
                    return;
                }
            }
        };

        // Start the application process and keep log channel alive until it exits
        let msg = format!("🚀 Starting application: {}\n", run_cmd);
        let _ = log_tx.send(msg);
        tracing::info!("Starting application with command: {}", run_cmd);

        let log_tx_clone = log_tx.clone();
        let app_id_clone = app_id.clone();
        let pool_clone = pool.clone();
        let deployment_id_clone = deployment_id.clone();
        let env_vars_clone = env_vars.clone();
        let clone_path_clone = clone_path.clone();
        let log_broadcaster_clone = log_broadcaster.clone();

        // We need access to the global broadcaster map, so pass it in as an argument
        // Instead, let's require AppState or a broadcaster Arc to be passed in, but for now, use a static callback
        // We'll use a closure to remove the broadcaster from the map after process exit
        // This requires a small change in routes.rs to pass the Arc<RwLock<HashMap<...>>> to this function

        // For now, let's assume we can access the broadcaster map from routes.rs after process exit
        // So, just keep the sender alive in the map until the process exits
        tokio::spawn(async move {
            let pid_string = match start_native_process(&clone_path_clone, &run_cmd, &env_vars_clone, &app_id_clone, &log_tx_clone).await {
                Ok(pid) => {
                    let msg = format!("✅ Application started with PID: {}\n", pid);
                    let _ = log_tx_clone.send(msg);
                    tracing::info!("Application started with PID: {}", pid);
                    format!("pid-{}", pid)
                }
                Err(e) => {
                    let msg = format!("❌ Failed to start application: {}\n", e);
                    let _ = log_tx_clone.send(msg);
                    tracing::error!("Failed to start application: {}", e);
                    update_deployment_status(&pool_clone, &deployment_id_clone, "failed").await;
                    cleanup_broadcaster(&log_broadcaster_clone, &app_id_clone).await;
                    return;
                }
            };
            
            // Update deployment with PID
            if let Err(e) = sqlx::query("UPDATE deployments SET container_id = ?, status = 'running' WHERE id = ?")
                .bind(&pid_string)
                .bind(&deployment_id_clone)
                .execute(&pool_clone)
                .await
            {
                tracing::error!("Failed to update deployment with PID: {}", e);
            }
            
            // Wait for the process to exit (handled inside start_native_process)
            // When done, close the log channel by dropping all senders
            let _ = log_tx_clone.send("🛑 Application process exited. Closing log stream.\n".to_string());
            let _ = update_deployment_status(&pool_clone, &deployment_id_clone, "stopped").await;
            cleanup_broadcaster(&log_broadcaster_clone, &app_id_clone).await;
        });

        // Return a temporary process ID that will be updated by the spawned task
        "pending".to_string()
    };

    // Step 4: Update deployment status to "running" only for Docker containers
    // Native processes update their own status in the spawned task
    if process_id != "pending" {
        if let Err(e) = sqlx::query("UPDATE deployments SET container_id = ?, status = 'running' WHERE id = ?")
            .bind(&process_id)
            .bind(&deployment_id)
            .execute(&pool)
            .await
        {
            tracing::error!("Failed to update deployment status: {}", e);
        } else {
            let msg = format!("🎉 Deployment completed successfully! App is now running.\n");
            let _ = log_tx.send(msg);
            tracing::info!(
                "Deployment {} completed successfully for app {}",
                deployment_id,
                app_id
            );
        }
    }
    
    // Note: For Docker deployments, we keep the broadcaster alive to stream container logs
    // For native deployments, cleanup happens in the spawned task
}

/// Clone a Git repository to the local build directory
async fn clone_repository(
    app_id: &str,
    repo_url: &str,
    branch: &Option<String>,
    config: &ForgeConfig,
) -> anyhow::Result<PathBuf> {
    let build_dir = PathBuf::from(&config.build_dir);
    let clone_path = build_dir.join(app_id);

    // Create build directory if it doesn't exist
    tokio::fs::create_dir_all(&build_dir).await?;

    // Remove existing directory if it exists
    if clone_path.exists() {
        tokio::fs::remove_dir_all(&clone_path).await?;
    }

    // Clone repository (blocking operation, run in spawn_blocking)
    let repo_url = repo_url.to_string();
    let branch = branch.clone();
    let clone_path_clone = clone_path.clone();
    
    tokio::task::spawn_blocking(move || {
        let mut builder = git2::build::RepoBuilder::new();
        
        // Checkout specific branch if specified
        if let Some(branch_name) = branch {
            builder.branch(&branch_name);
        }
        
        builder.clone(&repo_url, &clone_path_clone)
    })
    .await??;

    Ok(clone_path)
}

/// Build a Docker image from a Dockerfile in the cloned repository
async fn build_docker_image(
    context_path: &PathBuf,
    image_tag: &str,
    config: &ForgeConfig,
    log_tx: &broadcast::Sender<String>,
) -> anyhow::Result<String> {
    // Try to connect to Docker with fallback for different platforms
    let docker = connect_to_docker(&config.docker_socket)?;

    // Check if Dockerfile exists
    let dockerfile_path = context_path.join("Dockerfile");
    if !dockerfile_path.exists() {
        let msg = "No Dockerfile found in repository";
        let _ = log_tx.send(format!("❌ {}\n", msg));
        anyhow::bail!(msg);
    }

    // Create tar archive of the build context
    let tar_data = create_tar_archive(context_path).await?;

    // Build image using the new API
    #[allow(deprecated)]
    use bollard::image::BuildImageOptions;
    #[allow(deprecated)]
    let build_options = BuildImageOptions {
        dockerfile: "Dockerfile".to_string(),
        t: image_tag.to_string(),
        rm: true,
        ..Default::default()
    };

    // Create proper body type for bollard using Either::Left
    use bytes::Bytes;
    use http_body_util::{Full, Either};
    let body = Either::Left(Full::new(Bytes::from(tar_data)));
    let mut stream = docker.build_image(build_options, None, Some(body));
    
    let mut image_id = String::new();
    
    // Stream build output
    while let Some(build_info) = stream.next().await {
        match build_info {
            Ok(info) => {
                if let Some(stream_text) = info.stream {
                    let trimmed = stream_text.trim();
                    tracing::debug!("Build: {}", trimmed);
                    let _ = log_tx.send(format!("{}\n", trimmed));
                }
                // Try to extract image ID from aux field
                if let Some(aux) = info.aux {
                    // The aux field might contain the image ID
                    if let Ok(aux_json) = serde_json::to_string(&aux) {
                        if aux_json.contains("ID") {
                            tracing::debug!("Aux: {}", aux_json);
                        }
                    }
                }
            }
            Err(e) => {
                let msg = format!("Docker build failed: {}", e);
                tracing::error!("{}", msg);
                let _ = log_tx.send(format!("❌ {}\n", msg));
                anyhow::bail!(msg);
            }
        }
    }

    // Use Docker inspect to get the actual image ID
    match docker.inspect_image(image_tag).await {
        Ok(image_info) => {
            if let Some(id) = image_info.id {
                tracing::info!("Image built with ID: {}", id);
                return Ok(id);
            }
        }
        Err(e) => {
            tracing::warn!("Could not inspect image: {}, using tag as fallback", e);
        }
    }

    // Use the tag as the image ID if we couldn't extract it
    if image_id.is_empty() {
        image_id = image_tag.to_string();
    }

    Ok(image_id)
}

/// Run a Docker container from the built image
async fn run_docker_container(
    image_tag: &str,
    app_id: &str,
    env_vars: HashMap<String, String>,
    config: &ForgeConfig,
    log_tx: &broadcast::Sender<String>,
    pool: &SqlitePool,
    deployment_id: &str,
) -> anyhow::Result<String> {
    let docker = connect_to_docker(&config.docker_socket)?;

    // Convert env vars to Docker format
    let env: Vec<String> = env_vars
        .iter()
        .map(|(k, v)| format!("{}={}", k, v))
        .collect();

    // Configure container with auto port mapping
    let host_config = HostConfig {
        publish_all_ports: Some(true),
        ..Default::default()
    };

    // Build container configuration
    #[allow(deprecated)]
    use bollard::container::Config;
    #[allow(deprecated)]
    let container_config = Config {
        image: Some(image_tag.to_string()),
        env: Some(env),
        host_config: Some(host_config),
        ..Default::default()
    };

    // Create container
    let container_name = format!("forgify-{}", app_id);
    #[allow(deprecated)]
    use bollard::container::CreateContainerOptions;
    #[allow(deprecated)]
    let create_options = CreateContainerOptions {
        name: container_name.clone(),
        ..Default::default()
    };

    let container = docker.create_container(Some(create_options), container_config).await?;
    let container_id = container.id;

    // Start container
    #[allow(deprecated)]
    use bollard::container::StartContainerOptions;
    #[allow(deprecated)]
    docker.start_container(&container_id, None::<StartContainerOptions<String>>).await?;

    tracing::info!("Container {} started with ID {}", container_name, container_id);
    
    // Spawn task to stream container logs
    let docker_clone = docker.clone();
    let container_id_clone = container_id.clone();
    let log_tx_clone = log_tx.clone();
    let pool_clone = pool.clone();
    let deployment_id_clone = deployment_id.to_string();
    
    tokio::spawn(async move {
        if let Err(e) = stream_container_logs(
            docker_clone,
            &container_id_clone,
            log_tx_clone,
            pool_clone,
            &deployment_id_clone,
        ).await {
            tracing::error!("Error streaming container logs: {}", e);
        }
    });

    Ok(container_id)
}

/// Load environment variables for an app from the database
async fn load_env_vars(pool: &SqlitePool, app_id: &str) -> anyhow::Result<HashMap<String, String>> {
    let rows = sqlx::query_as::<_, (String, String)>("SELECT key, value FROM env_vars WHERE app_id = ?")
        .bind(app_id)
        .fetch_all(pool)
        .await?;

    let mut env_vars = HashMap::new();
    for (key, value) in rows {
        env_vars.insert(key, value);
    }

    Ok(env_vars)
}

/// Update deployment status in the database
async fn update_deployment_status(pool: &SqlitePool, deployment_id: &str, status: &str) {
    if let Err(e) = sqlx::query("UPDATE deployments SET status = ? WHERE id = ?")
        .bind(status)
        .bind(deployment_id)
        .execute(pool)
        .await
    {
        tracing::error!("Failed to update deployment status: {}", e);
    }
}

/// Create a tar archive of the build context for Docker
async fn create_tar_archive(path: &PathBuf) -> anyhow::Result<Vec<u8>> {
    let path = path.clone();
    tokio::task::spawn_blocking(move || {
        let mut ar = tar::Builder::new(Vec::new());
        
        // Load .dockerignore patterns if present
        let dockerignore_path = path.join(".dockerignore");
        let ignore_patterns = if dockerignore_path.exists() {
            std::fs::read_to_string(&dockerignore_path)
                .unwrap_or_default()
                .lines()
                .filter(|line| !line.trim().is_empty() && !line.starts_with('#'))
                .map(|s| s.to_string())
                .collect::<Vec<_>>()
        } else {
            // Default ignore patterns if no .dockerignore
            vec![
                ".git".to_string(),
                ".gitignore".to_string(),
                "node_modules".to_string(),
                "target".to_string(),
                "*.log".to_string(),
                ".env".to_string(),
                ".DS_Store".to_string(),
                "*.swp".to_string(),
                "*.swo".to_string(),
                "__pycache__".to_string(),
                "*.pyc".to_string(),
                ".pytest_cache".to_string(),
                "venv".to_string(),
                ".venv".to_string(),
            ]
        };
        
        tracing::info!("Using ignore patterns: {:?}", ignore_patterns);
        
        // Recursively add files while respecting ignore patterns
        add_directory_to_tar(&mut ar, &path, &path, &ignore_patterns)?;
        
        let data = ar.into_inner()?;
        Ok::<Vec<u8>, anyhow::Error>(data)
    })
    .await?
}

/// Recursively add directory contents to tar archive while respecting ignore patterns
fn add_directory_to_tar(
    ar: &mut tar::Builder<Vec<u8>>,
    base_path: &PathBuf,
    current_path: &PathBuf,
    ignore_patterns: &[String],
) -> anyhow::Result<()> {
    use std::fs;
    
    for entry in fs::read_dir(current_path)? {
        let entry = entry?;
        let path = entry.path();
        let relative_path = path.strip_prefix(base_path)?;
        let relative_str = relative_path.to_string_lossy();
        
        // Check if this path should be ignored
        let should_ignore = ignore_patterns.iter().any(|pattern| {
            if pattern.contains('*') {
                // Simple wildcard matching
                let pattern_parts: Vec<&str> = pattern.split('*').collect();
                if pattern_parts.len() == 2 {
                    relative_str.starts_with(pattern_parts[0]) && relative_str.ends_with(pattern_parts[1])
                } else {
                    false
                }
            } else {
                relative_str.starts_with(pattern.as_str()) || relative_str == pattern.as_str()
            }
        });
        
        if should_ignore {
            tracing::debug!("Ignoring: {}", relative_str);
            continue;
        }
        
        if path.is_dir() {
            add_directory_to_tar(ar, base_path, &path, ignore_patterns)?;
        } else {
            ar.append_path_with_name(&path, relative_path)?;
        }
    }
    
    Ok(())
}

/// Run a shell command in the specified directory
async fn run_command(
    work_dir: &PathBuf,
    command: &str,
    env_vars: &HashMap<String, String>,
    log_tx: &broadcast::Sender<String>,
) -> anyhow::Result<()> {
    use tokio::process::Command;
    
    let mut cmd = Command::new("sh");
    cmd.arg("-c")
       .arg(command)
       .current_dir(work_dir)
       .stdout(std::process::Stdio::piped())
       .stderr(std::process::Stdio::piped());
    
    // Add environment variables
    for (key, value) in env_vars {
        cmd.env(key, value);
    }
    
    let mut child = cmd.spawn()?;
    
    // Capture and stream stdout
    if let Some(stdout) = child.stdout.take() {
        let log_tx_clone = log_tx.clone();
        tokio::spawn(async move {
            use tokio::io::{AsyncBufReadExt, BufReader};
            let reader = BufReader::new(stdout);
            let mut lines = reader.lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let _ = log_tx_clone.send(format!("{}\n", line));
            }
        });
    }
    
    // Capture and stream stderr
    if let Some(stderr) = child.stderr.take() {
        let log_tx_clone = log_tx.clone();
        tokio::spawn(async move {
            use tokio::io::{AsyncBufReadExt, BufReader};
            let reader = BufReader::new(stderr);
            let mut lines = reader.lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let _ = log_tx_clone.send(format!("stderr: {}\n", line));
            }
        });
    }
    
    let status = child.wait().await?;
    
    if !status.success() {
        anyhow::bail!("Command exited with status: {}", status);
    }
    
    Ok(())
}

/// Detect the appropriate run command based on project files
async fn detect_run_command(path: &PathBuf) -> anyhow::Result<String> {
    // Node.js projects
    if path.join("package.json").exists() {
        let package_json = tokio::fs::read_to_string(path.join("package.json")).await?;
        if package_json.contains("\"start\"") {
            return Ok("npm start".to_string());
        }
        if package_json.contains("next") {
            return Ok("npm run start".to_string());
        }
        return Ok("node index.js".to_string());
    }
    
    // Python projects
    if path.join("requirements.txt").exists() || path.join("app.py").exists() {
        if path.join("manage.py").exists() {
            return Ok("python manage.py runserver 0.0.0.0:8000".to_string());
        }
        if path.join("app.py").exists() {
            return Ok("python app.py".to_string());
        }
        return Ok("python main.py".to_string());
    }
    
    // Ruby projects
    if path.join("Gemfile").exists() {
        if path.join("config.ru").exists() {
            return Ok("bundle exec rackup -o 0.0.0.0 -p 8080".to_string());
        }
        return Ok("bundle exec ruby app.rb".to_string());
    }
    
    // Go projects
    if path.join("go.mod").exists() {
        return Ok("go run .".to_string());
    }
    
    // Rust projects
    if path.join("Cargo.toml").exists() {
        return Ok("cargo run --release".to_string());
    }
    
    // PHP projects
    if path.join("index.php").exists() || path.join("composer.json").exists() {
        return Ok("php -S 0.0.0.0:8080".to_string());
    }
    
    anyhow::bail!("Could not detect project type. Please provide a run_command in your deployment request.")
}

/// Start a native process (non-Docker)
async fn start_native_process(
    work_dir: &PathBuf,
    command: &str,
    env_vars: &HashMap<String, String>,
    _app_id: &str,
    log_tx: &broadcast::Sender<String>,
) -> anyhow::Result<u32> {
    use tokio::process::Command;
    
    let mut cmd = Command::new("sh");
    cmd.arg("-c")
       .arg(command)
       .current_dir(work_dir)
       .stdout(std::process::Stdio::piped())
       .stderr(std::process::Stdio::piped());
    
    // Add environment variables
    for (key, value) in env_vars {
        cmd.env(key, value);
    }
    
    let mut child = cmd.spawn()?;
    let pid = child.id().ok_or_else(|| anyhow::anyhow!("Failed to get process ID"))?;
    
    // Stream stdout to WebSocket
    if let Some(stdout) = child.stdout.take() {
        let log_tx_clone = log_tx.clone();
        tokio::spawn(async move {
            use tokio::io::{AsyncBufReadExt, BufReader};
            let reader = BufReader::new(stdout);
            let mut lines = reader.lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let _ = log_tx_clone.send(format!("{}\n", line));
            }
        });
    }
    
    // Stream stderr to WebSocket
    if let Some(stderr) = child.stderr.take() {
        let log_tx_clone = log_tx.clone();
        tokio::spawn(async move {
            use tokio::io::{AsyncBufReadExt, BufReader};
            let reader = BufReader::new(stderr);
            let mut lines = reader.lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let _ = log_tx_clone.send(format!("stderr: {}\n", line));
            }
        });
    }
    
    tracing::info!("Process started with PID {}", pid);
    
    // Wait for the process to exit before returning
    let _ = child.wait().await;
    Ok(pid)
}

/// Stream Docker container logs to WebSocket
async fn stream_container_logs(
    docker: Docker,
    container_id: &str,
    log_tx: broadcast::Sender<String>,
    pool: SqlitePool,
    deployment_id: &str,
) -> anyhow::Result<()> {
    #[allow(deprecated)]
    use bollard::container::LogsOptions;
    
    #[allow(deprecated)]
    let options = LogsOptions::<String> {
        follow: true,
        stdout: true,
        stderr: true,
        timestamps: false,
        ..Default::default()
    };
    
    let _ = log_tx.send("📜 Streaming container logs...\n".to_string());
    
    let mut log_stream = docker.logs(container_id, Some(options));
    
    while let Some(log) = log_stream.next().await {
        match log {
            Ok(output) => {
                let log_line = output.to_string();
                if !log_line.trim().is_empty() {
                    let _ = log_tx.send(format!("{}\n", log_line.trim()));
                }
            }
            Err(e) => {
                tracing::error!("Error reading container logs: {}", e);
                break;
            }
        }
    }
    
    // Container stopped, update status
    let _ = log_tx.send("🛑 Container stopped. Closing log stream.\n".to_string());
    let _ = update_deployment_status(&pool, deployment_id, "stopped").await;
    
    Ok(())
}

/// Cleanup broadcaster from the global map
async fn cleanup_broadcaster(
    log_broadcaster: &Arc<tokio::sync::RwLock<HashMap<String, broadcast::Sender<String>>>>,
    app_id: &str,
) {
    let mut broadcasters = log_broadcaster.write().await;
    if broadcasters.remove(app_id).is_some() {
        tracing::info!("Cleaned up broadcaster for app {}", app_id);
    }
}

/// Connect to Docker with fallback for different socket paths
fn connect_to_docker(socket_path: &str) -> anyhow::Result<Docker> {
    // Try the configured socket first
    if let Ok(docker) = Docker::connect_with_socket(socket_path, 120, bollard::API_DEFAULT_VERSION) {
        return Ok(docker);
    }
    
    // Fallback paths for different platforms
    let fallback_paths = vec![
        "/var/run/docker.sock",              // Linux default
        "/Users/*/Library/Containers/com.docker.docker/Data/docker.sock", // macOS Docker Desktop (legacy)
        "unix:///var/run/docker.sock",       // Linux with unix:// prefix
        "npipe:////./pipe/docker_engine",    // Windows
    ];
    
    tracing::warn!("Could not connect to Docker at {}, trying fallback paths", socket_path);
    
    for path in fallback_paths {
        if path != socket_path {
            if let Ok(docker) = Docker::connect_with_socket(path, 120, bollard::API_DEFAULT_VERSION) {
                tracing::info!("Successfully connected to Docker at fallback path: {}", path);
                return Ok(docker);
            }
        }
    }
    
    // Try connecting via local socket (works with Docker Desktop on macOS)
    if let Ok(docker) = Docker::connect_with_local_defaults() {
        tracing::info!("Successfully connected to Docker using local defaults");
        return Ok(docker);
    }
    
    anyhow::bail!(
        "Could not connect to Docker. Please ensure Docker is running and socket path is correct in config.toml. Tried: {}", 
        socket_path
    )
}
