#!/usr/bin/env bash
# Health gate for Cloudflare Workers gradual deployments (curl only; zero Node).
# Exit 0 when /healthz returns {"status":"ok"}; non-zero otherwise.
set -euo pipefail

BASE_URL="${LIVE_WORKER_BASE_URL:-https://solum-router.rshirochenko.workers.dev}"
BASE_URL="${BASE_URL%/}"
ATTEMPTS="${HEALTH_GATE_ATTEMPTS:-8}"
SLEEP_SECS="${HEALTH_GATE_SLEEP_SECS:-3}"

echo "cf_health_gate: probing ${BASE_URL}/healthz (${ATTEMPTS} attempts)"

for i in $(seq 1 "$ATTEMPTS"); do
  body="$(curl -fsS --max-time 10 "${BASE_URL}/healthz" 2>/dev/null || true)"
  if printf '%s' "$body" | grep -q '"status"[[:space:]]*:[[:space:]]*"ok"'; then
    echo "cf_health_gate: ok (attempt ${i})"
    exit 0
  fi
  echo "cf_health_gate: attempt ${i}/${ATTEMPTS} failed (body=${body:-<empty>})"
  if [[ "$i" -lt "$ATTEMPTS" ]]; then
    sleep "$SLEEP_SECS"
  fi
done

echo "cf_health_gate: FAILED after ${ATTEMPTS} attempts" >&2
exit 1
