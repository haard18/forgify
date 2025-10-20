#!/bin/bash
# Quick start script for Forgify

set -e

echo "🚀 Starting Forgify..."

# Check if Docker is running
if ! docker info > /dev/null 2>&1; then
    echo "❌ Error: Docker is not running. Please start Docker and try again."
    exit 1
fi

# Create build directory if it doesn't exist
mkdir -p /tmp/forge_builds

# Check if config.toml exists
if [ ! -f "config.toml" ]; then
    echo "❌ Error: config.toml not found. Please create it first."
    exit 1
fi

# Build and run
echo "📦 Building Forgify..."
cargo build --release

echo "✅ Starting Forgify server..."
./target/release/forgify
