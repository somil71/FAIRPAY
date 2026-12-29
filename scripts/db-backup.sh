#!/usr/bin/env bash
set -euo pipefail

# Automated PostgreSQL backup and optional restore verification script.
# Usage:
#   DATABASE_URL="postgresql://..." ./scripts/db-backup.sh [--verify-restore]

BACKUP_DIR="${BACKUP_DIR:-./backups}"
RETENTION_DAYS="${RETENTION_DAYS:-14}"
VERIFY_RESTORE="${1:-}"

if [[ -z "${DATABASE_URL:-}" ]]; then
  echo "ERROR: DATABASE_URL is required." >&2
  exit 1
fi

mkdir -p "$BACKUP_DIR"
STAMP="$(date -u +%Y%m%dT%H%M%SZ)"
BACKUP_FILE="$BACKUP_DIR/fairpay_${STAMP}.dump"

echo "[backup] Dumping database to $BACKUP_FILE..."
pg_dump "$DATABASE_URL" --format=custom --no-owner --no-privileges --file="$BACKUP_FILE"

if [[ ! -s "$BACKUP_FILE" ]]; then
  echo "ERROR: Backup file is empty." >&2
  exit 1
fi

echo "[backup] Created $(wc -c < "$BACKUP_FILE") bytes."

if [[ "$VERIFY_RESTORE" == "--verify-restore" ]]; then
  VERIFY_DB="fairpay_restore_verify_${STAMP}"
  BASE_URL="${DATABASE_URL%/*}"
  ADMIN_URL="${BASE_URL}/postgres"
  VERIFY_URL="${BASE_URL}/${VERIFY_DB}"

  echo "[verify] Creating temporary database $VERIFY_DB..."
  psql "$ADMIN_URL" -v ON_ERROR_STOP=1 -c "CREATE DATABASE \"$VERIFY_DB\";" >/dev/null
  trap 'psql "$ADMIN_URL" -c "DROP DATABASE IF EXISTS \"$VERIFY_DB\" WITH (FORCE);" >/dev/null 2>&1 || true' EXIT

  echo "[verify] Restoring $BACKUP_FILE into $VERIFY_DB..."
  pg_restore --no-owner --no-privileges --dbname="$VERIFY_URL" "$BACKUP_FILE"

  TABLE_COUNT="$(psql "$VERIFY_URL" -tAc "SELECT count(*) FROM information_schema.tables WHERE table_schema = 'public';")"
  echo "[verify] Restored $TABLE_COUNT public tables successfully."
  if [[ "$TABLE_COUNT" -lt 1 ]]; then
    echo "ERROR: Restore verification failed — 0 tables found." >&2
    exit 1
  fi
fi

# Prune backups older than RETENTION_DAYS
find "$BACKUP_DIR" -name "fairpay_*.dump" -type f -mtime +"$RETENTION_DAYS" -delete
echo "[backup] Done."
