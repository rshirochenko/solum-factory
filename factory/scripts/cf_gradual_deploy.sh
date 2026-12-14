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
# always export that onto PATH for a follow-up step / postCommands (issue #104).
if ! command -v wrangler >/dev/null 2>&1; then
  for candidate in \
    "${ROOT}/node_modules/.bin/wrangler" \
    "${GITHUB_WORKSPACE:-}/node_modules/.bin/wrangler"
  do
    if [[ -n "${candidate}" && -x "${candidate}" ]]; then
      PATH="$(cd "$(dirname "${candidate}")" && pwd):${PATH}"
      export PATH
      break
    fi
  done
fi
if ! command -v wrangler >/dev/null 2>&1; then
  echo "cf_gradual_deploy: wrangler not on PATH (CI should use wrangler-action)" >&2
  exit 2
fi

upload_out="$(mktemp)"
trap 'rm -f "$upload_out"' EXIT

echo "cf_gradual_deploy: uploading new version"
wrangler versions upload -c "$CONFIG" | tee "$upload_out"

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
