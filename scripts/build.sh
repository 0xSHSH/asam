#!/usr/bin/env bash
# Build both applications from their lockfiles. No running database or RPC needed.
set -euo pipefail
cd "$(dirname "$0")/.."

cargo build --locked --release --workspace
(
  cd frontend
  npm ci
  BACKEND_URL="${BACKEND_URL:-http://127.0.0.1:9090}" npm run build
)
