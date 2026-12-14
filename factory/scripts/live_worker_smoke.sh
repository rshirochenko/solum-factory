#!/usr/bin/env bash
# Live Cloudflare Worker smoke against the public workers.dev hostname.
# Scheduled / post-deploy. No Node. No provider keys required.
set -euo pipefail

BASE_URL="${LIVE_WORKER_BASE_URL:-https://solum-router.rshirochenko.workers.dev}"
STRICT="${LIVE_WORKER_SMOKE_STRICT:-0}"
TIMEOUT_SECS="${LIVE_WORKER_SMOKE_TIMEOUT_SECS:-20}"

echo "==> live Worker smoke: ${BASE_URL}"

tmp="$(mktemp)"
trap 'rm -f "$tmp"' EXIT

if ! curl -fsS --max-time "${TIMEOUT_SECS}" "${BASE_URL}/healthz" -o "$tmp"; then
  if [[ "$STRICT" == "1" ]]; then
    echo "error: healthz unreachable (STRICT=1)" >&2
    exit 1
  fi
  echo "warn: healthz unreachable — soft-skip (set LIVE_WORKER_SMOKE_STRICT=1 to fail)"
  exit 0
fi

if ! grep -q '"status"[[:space:]]*:[[:space:]]*"ok"' "$tmp"; then
  echo "error: healthz body missing status=ok: $(cat "$tmp")" >&2
  exit 1
fi
echo "healthz ok"

# /validate: Workers Free may run "open validate" (200) when ROUTER_API_KEY is unset,
# or require a key (401). Both prove the route is live. /v1/route and provider
# proxies fail closed when ROUTER_API_KEY is unset (not probed here).
code="$(curl -sS --max-time "${TIMEOUT_SECS}" -o "$tmp" -w '%{http_code}' \
  "${BASE_URL}/validate" || true)"
case "$code" in
  401)
    echo "validate 401 ok (auth required)"
    ;;
  200)
    if ! grep -q '"valid"[[:space:]]*:[[:space:]]*true' "$tmp"; then
      echo "error: validate 200 missing valid=true: $(cat "$tmp")" >&2
      exit 1
    fi
    echo "validate 200 ok (open Worker validate)"
    ;;
  *)
    echo "error: unexpected /validate status ${code}: $(cat "$tmp")" >&2
    exit 1
    ;;
esac

echo "==> live_worker_smoke ok"
