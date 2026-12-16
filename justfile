set shell := ["bash", "-euo", "pipefail", "-c"]

# Show available recipes
default:
    @just --list

# Run frontend typecheck, production build, and unit tests
check-web:
    pnpm --dir web install --frozen-lockfile
    pnpm --dir web run build
    pnpm --dir web test

# Run backend clippy and full workspace tests (requires web/dist from check-web)
check-backend:
    cargo clippy --workspace --all-targets -- -D warnings
    cargo test --workspace --locked

# Run both frontend and backend CI checks locally
check: check-web check-backend

# Build Docker image locally from source
docker-build:
    docker compose -f docker-compose.yml -f docker-compose.build.yml build

# Build Docker image and run the same container smoke test as CI
docker-smoke:
    #!/usr/bin/env bash
    set -euo pipefail
    docker build -t lecto:smoke .
    cleanup() {
      docker rm -f lecto-smoke >/dev/null 2>&1 || true
      docker volume rm -f lecto-smoke-data >/dev/null 2>&1 || true
    }
    trap cleanup EXIT
    docker run -d \
      --name lecto-smoke \
      --health-interval=2s \
      --health-start-period=1s \
      -p 127.0.0.1:18765:8765 \
      -v lecto-smoke-data:/data \
      lecto:smoke
    for i in $(seq 1 45); do
      status=$(docker inspect --format '{{.State.Health.Status}}' lecto-smoke 2>/dev/null || echo starting)
      [ "$status" = "healthy" ] && break
      sleep 1
    done
    [ "$(docker inspect --format '{{.State.Health.Status}}' lecto-smoke)" = "healthy" ]
    curl -fsS http://127.0.0.1:18765/api/v1/auth/status | grep -q '"needs_setup":true'
    curl -fsS http://127.0.0.1:18765/ | grep -q '<div id="root"></div>'
    echo "Docker smoke test passed."

# Prepare a release PR (bumps Cargo.toml, Cargo.lock via cargo, web/package.json, CHANGELOG.md)
release version:
    ./scripts/release.sh "{{version}}"

# Tag main and push v<version> after the release PR is merged (triggers GHCR + GitHub Release)
tag version:
    ./scripts/release.sh --tag "{{version}}"

# Safely upgrade a local deployment directory (pull -> SQLite backup -> up -d -> healthcheck)
upgrade-local dir=".":
    ./scripts/upgrade.sh "{{dir}}"
