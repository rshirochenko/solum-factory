#!/usr/bin/env bash
set -euo pipefail

BASE="${SOLUM_API_BASE:-http://127.0.0.1:8080}"
OUT_DIR="${SOLUM_VERIFY_OUT:-/tmp}"

mkdir -p "$OUT_DIR"

curl -sf "$BASE/healthz" | tee "$OUT_DIR/solum-verify-health.json" >/dev/null
curl -sf "$BASE/api/ping" | tee "$OUT_DIR/solum-verify-get-ping.json" >/dev/null
curl -sf -X POST "$BASE/api/ping" \
  -H 'content-type: application/json' \
  -d '{"message":"smoke","clientId":"smoke.sh"}' \
  | tee "$OUT_DIR/solum-verify-post-ping.json" >/dev/null

python3 - <<'PY'
import json, os, sys
out = os.environ.get("SOLUM_VERIFY_OUT", "/tmp")
health = json.load(open(f"{out}/solum-verify-health.json"))
get_ping = json.load(open(f"{out}/solum-verify-get-ping.json"))
post_ping = json.load(open(f"{out}/solum-verify-post-ping.json"))
assert health.get("status") == "ok", health
assert get_ping.get("reply") == "pong", get_ping
assert post_ping.get("reply") == "pong", post_ping
assert post_ping.get("echo") == "smoke", post_ping
assert post_ping.get("clientId") == "smoke.sh", post_ping
print("smoke ok")
PY
