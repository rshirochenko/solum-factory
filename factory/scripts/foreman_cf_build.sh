#!/usr/bin/env bash
# Fetch pinned rshirochenko/foreman-cf into factory/foreman-cf/.build/foreman-cf
# and compile/plan Solum's v0.2.0 scheduled maintenance factory.
# Zero Node.js — bash + git + python3 stdlib + cargo + wasm-bindgen only.
#
# Usage:
#   bash factory/scripts/foreman_cf_build.sh build
#   bash factory/scripts/foreman_cf_build.sh plan [UTC_TIMESTAMP]
#   bash factory/scripts/foreman_cf_build.sh checkout-only
set -euo pipefail

FACTORY_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ROOT="$(cd "$FACTORY_ROOT/.." && pwd)"
PIN_FILE="$FACTORY_ROOT/foreman-cf/pin.json"
FACTORIES_DIR_ABS="$FACTORY_ROOT/foreman-cf/factories"
BUILD_DIR="${FOREMAN_CF_BUILD_DIR:-$FACTORY_ROOT/foreman-cf/.build/foreman-cf}"

die() { printf 'foreman-cf-build: error: %s\n' "$*" >&2; exit 1; }
log() { printf 'foreman-cf-build: %s\n' "$*"; }

[[ -f "$PIN_FILE" ]] || die "missing pin file: $PIN_FILE"

read_pin() {
  python3 - "$PIN_FILE" "$1" <<'PY'
import json, sys
data = json.load(open(sys.argv[1], encoding="utf-8"))
val = data.get(sys.argv[2])
if not isinstance(val, str) or not val:
    sys.exit(f"missing string field {sys.argv[2]} in {sys.argv[1]}")
print(val)
PY
}

REPO_URL="$(read_pin url)"
PIN_REF="$(read_pin ref)"
WASM_BINDGEN_VER="$(read_pin wasm_bindgen_version)"

checkout_pinned() {
  if [[ -d "$BUILD_DIR/.git" ]]; then
    local current
    current="$(git -C "$BUILD_DIR" rev-parse HEAD 2>/dev/null || true)"
    if [[ "$current" == "$PIN_REF" ]]; then
      log "reusing pinned checkout $PIN_REF at $BUILD_DIR"
      return 0
    fi
    log "updating checkout at $BUILD_DIR to $PIN_REF"
    git -C "$BUILD_DIR" fetch --depth 1 origin "$PIN_REF"
    git -C "$BUILD_DIR" checkout --detach "$PIN_REF"
  else
    mkdir -p "$(dirname "$BUILD_DIR")"
    log "cloning $REPO_URL @ $PIN_REF into $BUILD_DIR"
    git init -q "$BUILD_DIR"
    git -C "$BUILD_DIR" remote add origin "$REPO_URL"
    git -C "$BUILD_DIR" fetch --depth 1 origin "$PIN_REF"
    git -C "$BUILD_DIR" checkout --detach "$PIN_REF"
  fi
  local actual
  actual="$(git -C "$BUILD_DIR" rev-parse HEAD)"
  [[ "$actual" == "$PIN_REF" ]] || die "checked out SHA $actual != pinned $PIN_REF"
}

cmd="${1:-build}"
shift || true

case "$cmd" in
  checkout-only)
    checkout_pinned
    ;;
  plan)
    checkout_pinned
    log "planning $FACTORIES_DIR_ABS"
    (
      cd "$BUILD_DIR"
      FACTORIES_DIR="$FACTORIES_DIR_ABS" cargo run --locked --quiet -- plan "$@"
    )
    ;;
  build)
    checkout_pinned
    if ! command -v wasm-bindgen >/dev/null 2>&1 || [[ "$(wasm-bindgen --version)" != "wasm-bindgen ${WASM_BINDGEN_VER}" ]]; then
      die "wasm-bindgen ${WASM_BINDGEN_VER} required (install via cargo install --locked wasm-bindgen-cli --version ${WASM_BINDGEN_VER})"
    fi
    log "building coordinator wasm + compiled manifest from $FACTORIES_DIR_ABS"
    (
      cd "$BUILD_DIR"
      FACTORIES_DIR="$FACTORIES_DIR_ABS" sh scripts/build.sh
    )
    [[ -f "$BUILD_DIR/build/manifest.json" ]] || die "missing compiled manifest.json"
    [[ -f "$BUILD_DIR/build/wasm/foreman_cf_bg.wasm" ]] || die "missing compiled wasm"
    log "ok: $BUILD_DIR/bridge/index.js ready for wrangler deploy -c factory/foreman-cf/wrangler.coordinator.jsonc"
    ;;
  *)
    die "usage: $0 {build|plan [UTC_TIMESTAMP]|checkout-only}"
    ;;
esac
