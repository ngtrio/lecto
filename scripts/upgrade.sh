#!/usr/bin/env bash
# Safe pull-based upgrade script for a local/self-hosted Lecto Docker Compose deployment.
#
# Usage:
#   ./scripts/upgrade.sh [deploy_dir]
#
# Environment overrides:
#   SERVICE_NAME   Compose service name (default: lecto)
#   DATA_DIR       Host data directory relative to deploy_dir or absolute (default: ./data)
#   BACKUP_DIR     Host backup directory relative to deploy_dir or absolute (default: ./backups)
#   KEEP_BACKUPS   Number of recent DB backups to retain (default: 10)
#   HEALTH_TIMEOUT Seconds to wait for container healthcheck (default: 75)
#   FORCE_RESTART  Set to 1 to recreate container even if image ID is unchanged (default: 0)

set -euo pipefail

DEPLOY_DIR="${1:-.}"
SERVICE_NAME="${SERVICE_NAME:-lecto}"
DATA_DIR="${DATA_DIR:-./data}"
BACKUP_DIR="${BACKUP_DIR:-./backups}"
KEEP_BACKUPS="${KEEP_BACKUPS:-10}"
HEALTH_TIMEOUT="${HEALTH_TIMEOUT:-75}"
FORCE_RESTART="${FORCE_RESTART:-0}"

log() {
  printf '[lecto-upgrade] %s\n' "$*"
}

die() {
  printf '[lecto-upgrade] ERROR: %s\n' "$*" >&2
  exit 1
}

if ! command -v docker >/dev/null 2>&1; then
  die "docker command not found."
fi

if ! docker compose version >/dev/null 2>&1; then
  die "docker compose plugin is not available."
fi

[ -d "$DEPLOY_DIR" ] || die "Deploy directory does not exist: $DEPLOY_DIR"
cd "$DEPLOY_DIR"

if [ ! -f docker-compose.yml ] && [ ! -f compose.yml ] && [ ! -f compose.yaml ] && [ ! -f docker-compose.yaml ]; then
  die "No compose file found in $(pwd)."
fi

IMAGE_REF=$(docker compose config --images "$SERVICE_NAME" | head -n 1)
[ -n "$IMAGE_REF" ] || die "Could not resolve image for service '$SERVICE_NAME'."

CONTAINER_ID=$(docker compose ps -q "$SERVICE_NAME" 2>/dev/null || true)
PREV_IMAGE_ID=""
if [ -n "$CONTAINER_ID" ]; then
  PREV_IMAGE_ID=$(docker inspect --format '{{.Image}}' "$CONTAINER_ID" 2>/dev/null || true)
fi

log "Pulling latest image: $IMAGE_REF"
docker compose pull "$SERVICE_NAME"

NEW_IMAGE_ID=$(docker image inspect --format '{{.Id}}' "$IMAGE_REF")

if [ -n "$PREV_IMAGE_ID" ] && [ "$PREV_IMAGE_ID" = "$NEW_IMAGE_ID" ] && [ "$FORCE_RESTART" != "1" ]; then
  log "Already running the latest image ($IMAGE_REF @ ${NEW_IMAGE_ID:0:19})."
  log "Set FORCE_RESTART=1 to recreate anyway."
  exit 0
fi

# Backup SQLite WAL database safely before recreating the container.
BACKUP_PATH=""
DB_FILE="${DATA_DIR}/lecto.db"
if [ -f "$DB_FILE" ]; then
  mkdir -p "$BACKUP_DIR"
  TS=$(date -u +%Y%m%dT%H%M%SZ)

  if command -v sqlite3 >/dev/null 2>&1; then
    HOT_BACKUP="${BACKUP_DIR}/lecto-${TS}.db"
    log "Creating online SQLite backup: $HOT_BACKUP"
    if sqlite3 "$DB_FILE" ".timeout 5000" ".backup '${HOT_BACKUP}'"; then
      BACKUP_PATH="$HOT_BACKUP"
    else
      log "Online sqlite3 backup failed; falling back to stopped-container archive."
      rm -f "$HOT_BACKUP"
    fi
  fi

  if [ -z "$BACKUP_PATH" ]; then
    ARCHIVE_BACKUP="${BACKUP_DIR}/lecto-${TS}.tar.gz"
    if [ -n "$CONTAINER_ID" ]; then
      log "Stopping $SERVICE_NAME briefly for consistent SQLite WAL snapshot..."
      docker compose stop "$SERVICE_NAME"
    fi
    log "Archiving SQLite files to: $ARCHIVE_BACKUP"
    # Capture lecto.db plus any remaining -wal/-shm files atomically.
    DB_FILES=()
    for candidate in lecto.db lecto.db-wal lecto.db-shm; do
      [ -f "${DATA_DIR}/${candidate}" ] && DB_FILES+=("$candidate")
    done
    tar -czf "$ARCHIVE_BACKUP" -C "$DATA_DIR" "${DB_FILES[@]}"
    BACKUP_PATH="$ARCHIVE_BACKUP"
  fi

  # Prune old backups while retaining KEEP_BACKUPS newest files.
  if [[ "$KEEP_BACKUPS" =~ ^[0-9]+$ ]] && [ "$KEEP_BACKUPS" -gt 0 ]; then
    OLD_COUNT=0
    while IFS= read -r old_file; do
      [ -z "$old_file" ] && continue
      OLD_COUNT=$((OLD_COUNT + 1))
      if [ "$OLD_COUNT" -gt "$KEEP_BACKUPS" ]; then
        rm -f "$old_file"
      fi
    done < <(ls -1t "${BACKUP_DIR}"/lecto-* 2>/dev/null || true)
  fi
else
  log "No existing database at $DB_FILE (fresh install); skipping backup."
fi

log "Starting updated service: $SERVICE_NAME"
docker compose up -d "$SERVICE_NAME"

NEW_CONTAINER_ID=$(docker compose ps -q "$SERVICE_NAME")
[ -n "$NEW_CONTAINER_ID" ] || die "Container failed to start."

log "Waiting up to ${HEALTH_TIMEOUT}s for container healthcheck..."
HEALTHY=0
for i in $(seq 1 "$HEALTH_TIMEOUT"); do
  RUNNING=$(docker inspect --format '{{.State.Running}}' "$NEW_CONTAINER_ID" 2>/dev/null || echo "false")
  STATUS=$(docker inspect --format '{{if .State.Health}}{{.State.Health.Status}}{{else}}none{{end}}' "$NEW_CONTAINER_ID" 2>/dev/null || echo "unknown")

  if [ "$RUNNING" != "true" ] || [ "$STATUS" = "unhealthy" ]; then
    log "Container became unhealthy or stopped (running=$RUNNING, health=$STATUS)."
    break
  fi
  if [ "$STATUS" = "healthy" ]; then
    log "Container is healthy after ${i}s."
    HEALTHY=1
    break
  fi
  sleep 1
done

if [ "$HEALTHY" != "1" ]; then
  log "Upgrade healthcheck failed! Recent logs:"
  docker compose logs --tail=40 "$SERVICE_NAME" >&2 || true
  if [ -n "$PREV_IMAGE_ID" ]; then
    log "Rollback hint:"
    log "  docker tag $PREV_IMAGE_ID $IMAGE_REF && docker compose up -d --no-pull $SERVICE_NAME"
  fi
  if [ -n "$BACKUP_PATH" ]; then
    log "Pre-upgrade DB backup is preserved at: $BACKUP_PATH"
  fi
  exit 1
fi

log "Upgrade complete! Running $IMAGE_REF (${NEW_IMAGE_ID:0:19})."
if [ -n "$BACKUP_PATH" ]; then
  log "Backup saved at: $BACKUP_PATH"
fi
