use serde::{Serialize, Deserialize};

/// Represents an application/project in the system
#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct App {
    /// Unique identifier (UUID)
    pub id: String,
    
    /// Human-readable name for the app
    pub name: String,
    
    /// Optional domain name for reverse proxy configuration
    pub domain: Option<String>,
    
    /// Git repository URL
    pub repo_url: String,
    
    /// Git branch to deploy (default: "main")
    pub branch: String,
}

/// Represents a deployment instance of an app
#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Deployment {
    /// Unique identifier (UUID)
    pub id: String,
    
    /// Foreign key to apps table
    pub app_id: String,
    
    /// Deployment status: "building", "running", "failed"
    pub status: String,
    
    /// Docker image ID (set after successful build)
    pub image_id: Option<String>,
    
    /// Docker container ID (set after container starts)
    pub container_id: Option<String>,
}

/// Environment variable for an app
#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct EnvVar {
    pub id: i64,
    pub app_id: String,
    pub key: String,
    pub value: String,
}
