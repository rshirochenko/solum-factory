#!/usr/bin/env bash
# Grok Build cloud staging helper for Solum Weave Router (`router-bin`).
#
# Usage:
#   ./backend/scripts/staging.sh start|stop|status|smoke
#
# Always boots cleanly: uses Postgres when available (docker compose -f backend/docker-compose.yml / local
# service), otherwise starts without DATABASE_URL (embedded/mock upstream mode).

set -euo pipefail

BACKEND_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ROOT="$(cd "$BACKEND_ROOT/.." && pwd)"
cd "$ROOT"

PID_FILE="${ROUTER_STAGING_PID_FILE:-/tmp/solum-staging-router.pid}"
LOG_FILE="${ROUTER_STAGING_LOG_FILE:-/tmp/solum-staging-router.log}"
PORT="${PORT:-8080}"
BIND_HOST="${ROUTER_BIND_HOST:-0.0.0.0}"
BASE_URL="${ROUTER_STAGING_BASE_URL:-http://127.0.0.1:${PORT}}"

export ROUTER_ENV="${ROUTER_ENV:-staging}"
export ROUTER_STAGING_MODE="${ROUTER_STAGING_MODE:-true}"
export ROUTER_BIND_ADDR="${ROUTER_BIND_ADDR:-${BIND_HOST}:${PORT}}"
export PORT
export ROUTER_DEPLOYMENT_MODE="${ROUTER_DEPLOYMENT_MODE:-selfhosted}"
export ROUTER_DEFAULT_STRATEGY="${ROUTER_DEFAULT_STRATEGY:-stub}"
export ROUTER_SESSION_PIN_ENABLED="${ROUTER_SESSION_PIN_ENABLED:-true}"
export ROUTER_SSE_IDLE_TIMEOUT_SECONDS="${ROUTER_SSE_IDLE_TIMEOUT_SECONDS:-45}"
export ROUTER_COOKIE_INSECURE="${ROUTER_COOKIE_INSECURE:-true}"
# Ephemeral local defaults — never publish fixed passwords/keys in-repo.
# Override via env / cloud secrets for any shared staging VM.
if [[ -z "${ROUTER_ADMIN_PASSWORD:-}" ]]; then
  ROUTER_ADMIN_PASSWORD="staging-$(openssl rand -hex 8)"
fi
export ROUTER_ADMIN_PASSWORD
if [[ -z "${ROUTER_ENCRYPTION_KEY:-}" ]]; then
  # 32-byte key as 64 hex chars (AES-256-GCM).
  ROUTER_ENCRYPTION_KEY="$(openssl rand -hex 32)"
fi
export ROUTER_ENCRYPTION_KEY
if [[ -z "${ROUTER_API_KEY:-}" ]]; then
  ROUTER_API_KEY="rk_staging_$(openssl rand -hex 12)"
fi
export ROUTER_API_KEY

log() { printf '[staging] %s\n' "$*"; }
die() { printf '[staging] ERROR: %s\n' "$*" >&2; exit 1; }

ensure_binary() {
  if [[ -x "$ROOT/target/release/router" ]]; then
    ROUTER_BIN="$ROOT/target/release/router"
    return
  fi
  if [[ -x "$ROOT/target/debug/router" ]]; then
    ROUTER_BIN="$ROOT/target/debug/router"
    return
  fi
  log "building router-bin (release)…"
  cargo build -p router-bin --release
  ROUTER_BIN="$ROOT/target/release/router"
}

try_postgres() {
  if [[ -n "${DATABASE_URL:-}" ]]; then
    log "using existing DATABASE_URL"
    return 0
  fi

  # Prefer docker compose -f backend/docker-compose.yml Postgres from this repo.
  if command -v docker >/dev/null 2>&1; then
    if docker compose -f backend/docker-compose.yml version >/dev/null 2>&1; then
      if docker compose -f backend/docker-compose.yml ps --status running 2>/dev/null | grep -q postgres; then
        export DATABASE_URL="${DATABASE_URL:-postgresql://router:router@127.0.0.1:5433/router?sslmode=disable}"
        log "docker compose -f backend/docker-compose.yml postgres already running"
        return 0
      fi
      log "starting docker compose -f backend/docker-compose.yml postgres…"
      if docker compose -f backend/docker-compose.yml up -d postgres >/dev/null 2>&1; then
        for _ in $(seq 1 30); do
          if docker compose -f backend/docker-compose.yml exec -T postgres pg_isready -U router -d router >/dev/null 2>&1; then
            export DATABASE_URL="postgresql://router:router@127.0.0.1:5433/router?sslmode=disable"
            log "postgres ready on :5433"
            return 0
          fi
          sleep 1
        done
        log "postgres did not become ready; continuing without DATABASE_URL"
      else
        log "docker compose -f backend/docker-compose.yml postgres unavailable; continuing without DATABASE_URL"
      fi
    fi
  fi

  # Local postgres service (optional).
  if command -v pg_isready >/dev/null 2>&1; then
    if pg_isready -h 127.0.0.1 -p 5432 >/dev/null 2>&1; then
      export DATABASE_URL="${DATABASE_URL:-postgresql://router:router@127.0.0.1:5432/router?sslmode=disable}"
      log "local postgres detected on :5432"
      return 0
    fi
  fi

  log "no postgres — staging will boot with database: not_configured (mock/upstream-keys optional)"
  unset DATABASE_URL || true
  return 0
}

is_running() {
  if [[ -f "$PID_FILE" ]]; then
    local pid
    pid="$(cat "$PID_FILE" 2>/dev/null || true)"
    if [[ -n "$pid" ]] && kill -0 "$pid" 2>/dev/null; then
      return 0
    fi
  fi
  return 1
}

cmd_start() {
  if is_running; then
    log "already running (pid $(cat "$PID_FILE"))"
    cmd_status
    return 0
  fi

  ensure_binary
  try_postgres

  log "starting router on ${ROUTER_BIND_ADDR} (ROUTER_ENV=${ROUTER_ENV})"
  # Bind via PORT; ROUTER_BIND_ADDR is informational for operators / environment.json.
  nohup "$ROUTER_BIN" >"$LOG_FILE" 2>&1 &
  echo $! >"$PID_FILE"
  sleep 0.5

  if ! is_running; then
    die "router failed to start — see $LOG_FILE"
  fi

  # Readiness loop
  local ok=0
  for _ in $(seq 1 40); do
    if curl -fsS "${BASE_URL}/healthz" >/dev/null 2>&1; then
      ok=1
      break
    fi
    sleep 0.25
  done
  if [[ "$ok" -ne 1 ]]; then
    die "readiness failed for ${BASE_URL}/healthz — see $LOG_FILE"
  fi

  log "ready"
  cmd_status
  print_curl_hints
}

cmd_stop() {
  if ! is_running; then
    log "not running"
    rm -f "$PID_FILE"
    return 0
  fi
  local pid
  pid="$(cat "$PID_FILE")"
  log "stopping pid $pid"
  kill "$pid" 2>/dev/null || true
  for _ in $(seq 1 20); do
    if ! kill -0 "$pid" 2>/dev/null; then
      break
    fi
    sleep 0.2
  done
  if kill -0 "$pid" 2>/dev/null; then
    kill -9 "$pid" 2>/dev/null || true
  fi
  rm -f "$PID_FILE"
  log "stopped"
}

cmd_status() {
  if is_running; then
    log "status: running (pid $(cat "$PID_FILE"))"
  else
    log "status: stopped"
  fi
  log "base url: ${BASE_URL}"
  log "bind:     ${ROUTER_BIND_ADDR}"
  log "log file: ${LOG_FILE}"
  if curl -fsS "${BASE_URL}/healthz" >/dev/null 2>&1; then
    log "healthz:  ok"
  else
    log "healthz:  unreachable"
  fi
}

print_curl_hints() {
  cat <<EOF

Staging URLs
  healthz:  ${BASE_URL}/healthz
  ui:       ${BASE_URL}/ui
  route:    ${BASE_URL}/v1/route
  validate: ${BASE_URL}/validate

Smoke curls
  curl -fsS ${BASE_URL}/healthz
  curl -fsS ${BASE_URL}/ui | head
  curl -fsS -X POST ${BASE_URL}/v1/route \\
    -H 'content-type: application/json' \\
    -H 'authorization: Bearer ${ROUTER_API_KEY}' \\
    -d '{"prompt":"hello from staging","strategy":"stub"}'

EOF
}

cmd_smoke() {
  local fail=0
  log "smoke against ${BASE_URL}"

  if ! curl -fsS "${BASE_URL}/healthz" | grep -q '"status"'; then
    log "FAIL /healthz"
    fail=1
  else
    log "PASS /healthz"
  fi

  local ui_code
  ui_code="$(curl -sS -o /tmp/solum-staging-ui.out -w '%{http_code}' "${BASE_URL}/ui" || true)"
  if [[ "$ui_code" == "200" ]] || [[ "$ui_code" == "302" ]] || [[ "$ui_code" == "307" ]]; then
    log "PASS /ui (HTTP ${ui_code})"
  else
    log "FAIL /ui HTTP ${ui_code}"
    fail=1
  fi

  local route_code
  route_code="$(curl -sS -o /tmp/solum-staging-route.out -w '%{http_code}' \
    -X POST "${BASE_URL}/v1/route" \
    -H 'content-type: application/json' \
    -H "authorization: Bearer ${ROUTER_API_KEY}" \
    -d '{"prompt":"staging smoke","strategy":"stub"}' || true)"
  if [[ "$route_code" == "200" ]] && grep -q '"model"' /tmp/solum-staging-route.out 2>/dev/null; then
    log "PASS /v1/route"
  else
    log "FAIL /v1/route HTTP ${route_code} — body: $(head -c 200 /tmp/solum-staging-route.out 2>/dev/null || true)"
    fail=1
  fi

  if [[ "$fail" -ne 0 ]]; then
    die "smoke failed"
  fi
  log "smoke complete"
  print_curl_hints
}

usage() {
  cat <<EOF
Usage: $0 {start|stop|status|smoke}

Environment overrides:
  PORT, ROUTER_BIND_ADDR, ROUTER_ENV, ROUTER_STAGING_MODE
  ROUTER_ADMIN_PASSWORD, ROUTER_ENCRYPTION_KEY, ROUTER_API_KEY
  DATABASE_URL (optional — auto-detected via docker compose -f backend/docker-compose.yml / local postgres)
EOF
}

main() {
  local cmd="${1:-}"
  case "$cmd" in
    start) cmd_start ;;
    stop) cmd_stop ;;
    status) cmd_status ;;
    smoke) cmd_smoke ;;
    -h|--help|help) usage ;;
    *) usage; exit 2 ;;
  esac
}

main "$@"
