# Forgify

A Rust-based, self-hosted Platform-as-a-Service (PaaS) for deploying containerized applications from Git repositories.

## Features (v0.1)

- 🚀 **Git-to-Container Deployment**: Clone repositories and build Docker images automatically
- 🔧 **Environment Variables**: Configure app-specific environment variables
- 📦 **SQLite Database**: Embedded database for tracking apps and deployments
- 🐳 **Docker Integration**: Uses bollard for async Docker operations
- 🔄 **Async Operations**: Non-blocking builds and deployments
- 📊 **Deployment Tracking**: Monitor deployment status and container IDs

## Prerequisites

- Rust 1.70+ (2021 edition)
- Docker running locally
- Git installed

## Installation

1. Clone the repository:
```bash
git clone <your-repo-url>
cd forgify
```

2. Configure `config.toml`:
```toml
listen_addr = "0.0.0.0:8080"
database_url = "sqlite://forge.db"
docker_socket = "/var/run/docker.sock"
build_dir = "/tmp/forge_builds"
proxy_endpoint = "http://localhost:2019"  # Optional
```

3. Build and run:
```bash
cargo build --release
cargo run
```

## Usage

### Health Check

```bash
curl http://localhost:8080/health
```

Response:
```json
{
  "status": "ok",
  "version": "0.1.0"
}
```

### Deploy an Application

Send a POST request to `/deploy` with the following JSON payload:

```bash
curl -X POST http://localhost:8080/deploy \
  -H "Content-Type: application/json" \
  -d '{
    "repo": "https://github.com/user/myapp.git",
    "branch": "main",
    "domain": "myapp.example.com",
    "env": {
      "PORT": "3000",
      "NODE_ENV": "production"
    }
  }'
```

Response:
```json
{
  "status": "building",
  "app_id": "123e4567-e89b-12d3-a456-426614174000",
  "deployment_id": "234e5678-e89b-12d3-a456-426614174001",
  "message": "Deployment started. Container will be built and started in the background."
}
```

### Request Parameters

- `repo` (required): Git repository URL (HTTPS or SSH)
- `branch` (optional): Git branch to deploy (defaults to "main")
- `domain` (optional): Domain name for reverse proxy configuration
- `env` (optional): Key-value map of environment variables

## Architecture

### Project Structure

```
forgify/
├── src/
│   ├── main.rs       # Application entry point, server initialization
│   ├── config.rs     # Configuration loading from config.toml
│   ├── db.rs         # Database initialization and migrations
│   ├── models.rs     # Data models (App, Deployment, EnvVar)
│   ├── routes.rs     # HTTP API endpoints
│   ├── deploy.rs     # Build and deployment logic
│   └── utils.rs      # Helper functions
├── Cargo.toml        # Rust dependencies
└── config.toml       # Runtime configuration
```

### Database Schema

**apps table:**
- `id` (TEXT, PK): Unique app identifier (UUID)
- `name` (TEXT): App name extracted from repo URL
- `domain` (TEXT): Optional domain for reverse proxy
- `repo_url` (TEXT): Git repository URL
- `branch` (TEXT): Git branch (default: "main")
- `created_at` (TIMESTAMP): Creation timestamp

**deployments table:**
- `id` (TEXT, PK): Unique deployment identifier (UUID)
- `app_id` (TEXT, FK): Reference to apps table
- `status` (TEXT): Deployment status ("building", "running", "failed")
- `image_id` (TEXT): Docker image ID
- `container_id` (TEXT): Docker container ID
- `created_at` (TIMESTAMP): Creation timestamp

**env_vars table:**
- `id` (INTEGER, PK): Auto-incrementing ID
- `app_id` (TEXT, FK): Reference to apps table
- `key` (TEXT): Environment variable name
- `value` (TEXT): Environment variable value

## Deployment Flow

1. **Request Received**: `/deploy` endpoint receives deployment request
2. **Database Records**: App and initial deployment records created
3. **Background Task**: Async task spawned for build process
4. **Git Clone**: Repository cloned to build directory
5. **Docker Build**: Image built from Dockerfile in repository
6. **Container Start**: Container created and started with env vars
7. **Status Update**: Deployment status updated to "running" or "failed"

## Requirements for Deployed Apps

Your application repository must include a `Dockerfile` at the root. Example:

```dockerfile
FROM node:18-alpine
WORKDIR /app
COPY package*.json ./
RUN npm install
COPY . .
EXPOSE 3000
CMD ["npm", "start"]
```

## Technology Stack

- **Runtime**: Tokio (async Rust)
- **HTTP Framework**: Axum
- **Docker SDK**: bollard
- **Git Operations**: git2
- **Database**: SQLite via sqlx
- **Logging**: tracing + tracing-subscriber
- **Configuration**: config crate (TOML)
- **Serialization**: serde + serde_json

## Future Roadmap

- [ ] Multi-server orchestration
- [ ] Multiple agent support
- [ ] WebSocket log streaming
- [ ] Reverse proxy integration
- [ ] Auto-scaling
- [ ] Health checks and restarts
- [ ] SSL/TLS certificate management
- [ ] Multi-container apps (docker-compose)
- [ ] Database backups
- [ ] Metrics and monitoring

## Development

### Running Tests

```bash
cargo test
```

### Checking Code

```bash
cargo check
cargo clippy
```

### Building for Production

```bash
cargo build --release
./target/release/forgify
```

## License

MIT License - see LICENSE file for details

## Contributing

Contributions are welcome! Please open an issue or pull request.
