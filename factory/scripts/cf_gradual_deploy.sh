#!/usr/bin/env bash
# Cloudflare Workers Free gradual deploy with health gate + auto-rollback.
#
# Uses Wrangler v4 `versions upload` / `versions deploy` (Workers Free supports
# percentage rollouts). Zero Node in *this* script: callers must provide a
# `wrangler` binary on PATH (CI uses cloudflare/wrangler-action which installs
# one). Health checks are curl-only via cf_health_gate.sh.
#
# Env:
#   CLOUDFLARE_API_TOKEN / CLOUDFLARE_ACCOUNT_ID — required for live deploy
#   GRADUAL_PERCENT — new version traffic percent (default 10)
#   WRANGLER_CONFIG — default backend/wrangler.jsonc
#   LIVE_WORKER_BASE_URL — health gate target
#   CF_GRADUAL_DRY_RUN=1 — print plan only
#   CF_GRADUAL_SKIP_PROMOTE=1 — leave split traffic after healthy soak
set -euo pipefail

FACTORY_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ROOT="$(cd "$FACTORY_ROOT/.." && pwd)"
cd "$ROOT"

CONFIG="${WRANGLER_CONFIG:-backend/wrangler.jsonc}"
PERCENT="${GRADUAL_PERCENT:-10}"
DRY_RUN="${CF_GRADUAL_DRY_RUN:-0}"
SKIP_PROMOTE_RAW="${CF_GRADUAL_SKIP_PROMOTE:-0}"
case "${SKIP_PROMOTE_RAW,,}" in
  1|true|yes|on) SKIP_PROMOTE=1 ;;
  *) SKIP_PROMOTE=0 ;;
esac
HEALTH_GATE="${FACTORY_ROOT}/scripts/cf_health_gate.sh"

if ! [[ "$PERCENT" =~ ^[0-9]+$ ]] || [[ "$PERCENT" -lt 1 ]] || [[ "$PERCENT" -gt 100 ]]; then
  echo "cf_gradual_deploy: GRADUAL_PERCENT must be 1..100 (got ${PERCENT})" >&2
  exit 2
fi
REMAIN=$((100 - PERCENT))

echo "cf_gradual_deploy: config=${CONFIG} percent=${PERCENT}% remain=${REMAIN}%"

if [[ "$DRY_RUN" == "1" ]]; then
  echo "cf_gradual_deploy: DRY RUN"
  echo "  1. wrangler versions upload -c ${CONFIG}"
  echo "  2. wrangler versions deploy NEW@${PERCENT}% OLD@${REMAIN}% --yes -c ${CONFIG}"
  echo "  3. ${HEALTH_GATE}"
  echo "  4. promote NEW@100% or rollback OLD@100%"
  exit 0
fi

if [[ -z "${CLOUDFLARE_API_TOKEN:-}" || -z "${CLOUDFLARE_ACCOUNT_ID:-}" ]]; then
  echo "cf_gradual_deploy: CLOUDFLARE_API_TOKEN / CLOUDFLARE_ACCOUNT_ID unset — skipping (exit 0)."
  exit 0
fi

# wrangler-action installs into $GITHUB_WORKSPACE/node_modules/.bin but does not
# put that on PATH for postCommands (issues #104 / #120). Prepend known bin dirs
# inside this script so a single `postCommands: bash …` invocation is enough.
for bin_dir in \
  "${ROOT}/node_modules/.bin" \
  "${GITHUB_WORKSPACE:-}/node_modules/.bin"
do
  if [[ -n "${bin_dir}" && -d "${bin_dir}" ]]; then
    PATH="$(cd "${bin_dir}" && pwd):${PATH}"
    export PATH
  fi
done
if ! command -v wrangler >/dev/null 2>&1; then
  echo "cf_gradual_deploy: wrangler not on PATH (CI should use wrangler-action)" >&2
  exit 2
fi
echo "cf_gradual_deploy: using wrangler at $(command -v wrangler)"

upload_out="$(mktemp)"
tmp_config=""
cleanup_tmp() { rm -f "$upload_out" ${tmp_config:+"$tmp_config"}; }
trap cleanup_tmp EXIT

# Write a JSONC→JSON temp config next to the real file (relative `main` paths).
# Args: strip_build(0|1) strip_analytics_engine(0|1) → sets tmp_config / prints path.
write_upload_config() {
  local strip_build="$1"
  local strip_ae="$2"
  local config_abs config_dir
  config_abs="$(cd "$(dirname "$ROOT/$CONFIG")" && pwd)/$(basename "$CONFIG")"
  config_dir="$(dirname "$config_abs")"
  if [[ -n "${tmp_config}" ]]; then
    rm -f "$tmp_config"
  fi
  tmp_config="$(mktemp "${config_dir}/.wrangler-nobuild.XXXXXX.json")"
  python3 - "$config_abs" "$tmp_config" "$strip_build" "$strip_ae" <<'PY'
import json, pathlib, re, sys
src_path = pathlib.Path(sys.argv[1]).resolve()
src = src_path.read_text(encoding="utf-8")
src = re.sub(r"/\*.*?\*/", "", src, flags=re.S)
src = re.sub(r"//.*?$", "", src, flags=re.M)
data = json.loads(src)
if sys.argv[3] == "1":
    data.pop("build", None)
if sys.argv[4] == "1":
    data.pop("analytics_engine_datasets", None)
pathlib.Path(sys.argv[2]).write_text(json.dumps(data, indent=2) + "\n", encoding="utf-8")
PY
  echo "$tmp_config"
}

# CI already ran worker-build. Wrangler always runs config build.command before
# upload (even with --no-bundle), so strip `build` into a temp config when the
# shim is already present. Keep the temp file next to the real config so relative
# `main` / asset paths still resolve (a /tmp copy breaks entry-point lookup).
UPLOAD_CONFIG="$CONFIG"
STRIP_BUILD=0
if [[ -f "$ROOT/backend/crates/router-worker/build/worker/shim.mjs" ]]; then
  STRIP_BUILD=1
  UPLOAD_CONFIG="$(write_upload_config 1 0)"
  echo "cf_gradual_deploy: prebuilt shim present — uploading without config build.command"
fi

echo "cf_gradual_deploy: uploading new version"
set +e
wrangler versions upload -c "$UPLOAD_CONFIG" 2>&1 | tee "$upload_out"
upload_rc=${PIPESTATUS[0]}
set -e

# Account has not opted into Workers Analytics Engine yet (API code 10089).
# Binding is optional at runtime (worker logs and continues). Retry once without
# the AE datasets so Deploy can succeed; see issue #124.
if [[ "$upload_rc" -ne 0 ]] && grep -Eqi '10089|enable Analytics Engine' "$upload_out"; then
  echo "cf_gradual_deploy: Analytics Engine not enabled on account (10089) — retrying upload without analytics_engine_datasets" >&2
  UPLOAD_CONFIG="$(write_upload_config "$STRIP_BUILD" 1)"
  set +e
  wrangler versions upload -c "$UPLOAD_CONFIG" 2>&1 | tee "$upload_out"
  upload_rc=${PIPESTATUS[0]}
  set -e
fi

if [[ "$upload_rc" -ne 0 ]]; then
  echo "cf_gradual_deploy: wrangler versions upload failed (exit ${upload_rc})" >&2
  exit "$upload_rc"
fi

# Wrangler prints a Version ID UUID in upload output.
NEW_VERSION="$(
  grep -Eo '[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}' "$upload_out" \
    | tail -n1 || true
)"
if [[ -z "$NEW_VERSION" ]]; then
  echo "cf_gradual_deploy: could not parse new version id from upload output" >&2
  exit 1
fi
echo "cf_gradual_deploy: new version=${NEW_VERSION}"

# Current deployment's primary version (best-effort from versions list / deployments).
deploy_out="$(mktemp)"
wrangler deployments list -c "$CONFIG" 2>/dev/null | tee "$deploy_out" || true
OLD_VERSION="$(
  grep -Eo '[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}' "$deploy_out" \
    | head -n1 || true
)"
rm -f "$deploy_out"

if [[ -z "$OLD_VERSION" || "$OLD_VERSION" == "$NEW_VERSION" ]]; then
  echo "cf_gradual_deploy: no distinct prior version — deploying NEW@100%"
  wrangler versions deploy "${NEW_VERSION}@100%" --yes -c "$CONFIG"
  bash "$HEALTH_GATE"
  exit 0
fi

echo "cf_gradual_deploy: prior version=${OLD_VERSION}"
echo "cf_gradual_deploy: splitting traffic NEW@${PERCENT}% OLD@${REMAIN}%"
wrangler versions deploy \
  "${NEW_VERSION}@${PERCENT}%" \
  "${OLD_VERSION}@${REMAIN}%" \
  --yes \
  -c "$CONFIG"

if bash "$HEALTH_GATE"; then
  if [[ "$SKIP_PROMOTE" == "1" ]]; then
    echo "cf_gradual_deploy: healthy; leaving gradual split (CF_GRADUAL_SKIP_PROMOTE=1)"
    exit 0
  fi
  echo "cf_gradual_deploy: healthy — promoting NEW@100%"
  wrangler versions deploy "${NEW_VERSION}@100%" --yes -c "$CONFIG"
  bash "$HEALTH_GATE"
  echo "cf_gradual_deploy: promote complete"
  exit 0
fi

echo "cf_gradual_deploy: health gate FAILED — rolling back to OLD@100%" >&2
wrangler versions deploy "${OLD_VERSION}@100%" --yes -c "$CONFIG"
bash "$HEALTH_GATE" || true
exit 1
