#!/usr/bin/env bash
# Build with tla-trace, generate NDJSON scenarios, validate each with TLC.
# Shell + Java + Rust only. No Node. No Python.
set -euo pipefail

FACTORY_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ROOT="$(cd "$FACTORY_ROOT/.." && pwd)"
cd "$ROOT"

TLA_VERSION="1.8.0"
TLA_URL="https://github.com/tlaplus/tlaplus/releases/download/v${TLA_VERSION}/tla2tools.jar"
# Keep in sync with factory/scripts/tla_check.sh (v1.8.0 asset re-published 2026-12-15).
TLA_SHA256="23fd7a13617b05a86f2ed3de0d86776968fa1f4096bbff2f5db98190728d091d"

CM_TAG="202612012002"
CM_URL="https://github.com/tlaplus/CommunityModules/releases/download/${CM_TAG}/CommunityModules-deps-${CM_TAG}.jar"
CM_SHA256="8271a0f6aeba89b4491c597a19ddf9c08e38405455d767af622d887892f4d71d"

CACHE_DIR="${TLA_CACHE_DIR:-${XDG_CACHE_HOME:-$HOME/.cache}/solum-tla}"
JAR="${CACHE_DIR}/tla2tools-${TLA_VERSION}.jar"
CM_JAR="${CACHE_DIR}/CommunityModules-deps-${CM_TAG}.jar"
TRACE_DIR="${ROOT}/target/tla-traces"

mkdir -p "$CACHE_DIR" "$TRACE_DIR"

fetch_jar() {
  local url="$1" dest="$2" want="$3" label="$4"
  local need=0
  if [[ ! -f "$dest" ]]; then
    need=1
  else
    local got
    got="$(sha256sum "$dest" | awk '{print $1}')"
    if [[ "$got" != "$want" ]]; then
      echo "tla_trace: checksum mismatch for ${label}; re-downloading" >&2
      need=1
    fi
  fi
  if [[ "$need" -eq 1 ]]; then
    echo "tla_trace: downloading ${label}"
    local tmp
    tmp="$(mktemp)"
    curl -fsSL -o "$tmp" "$url"
    local got
    got="$(sha256sum "$tmp" | awk '{print $1}')"
    if [[ "$got" != "$want" ]]; then
      echo "tla_trace: SHA256 mismatch for ${label} (got $got, want $want)" >&2
      rm -f "$tmp"
      exit 1
    fi
    mv "$tmp" "$dest"
  fi
}

fetch_jar "$TLA_URL" "$JAR" "$TLA_SHA256" "tla2tools.jar"
fetch_jar "$CM_URL" "$CM_JAR" "$CM_SHA256" "CommunityModules-deps.jar"

if ! command -v java >/dev/null 2>&1; then
  echo "tla_trace: java is required" >&2
  exit 1
fi
if ! command -v cargo >/dev/null 2>&1; then
  echo "tla_trace: cargo is required" >&2
  exit 1
fi

echo "tla_trace: generating traces (cargo test --features tla-trace)"
rm -f "$TRACE_DIR"/*.ndjson
cargo test -p router-serving --features tla-trace --test tla_trace_failover -- --nocapture --test-threads=1
cargo test -p router-serving --features tla-trace --test tla_trace_session_pin -- --nocapture --test-threads=1
cargo test -p router-sse --features tla-trace --test tla_trace_sse -- --nocapture --test-threads=1

validate_trace() {
  local dir="$1"
  local module="$2"
  local cfg="$3"
  local ndjson="$4"
  local expect="$5" # pass | fail
  local label="$6"

  if [[ ! -f "$ndjson" ]]; then
    echo "FAIL  ${label}  (missing trace ${ndjson})" >&2
    return 1
  fi

  local events
  events="$(grep -c . "$ndjson" || true)"
  local out
  out="$(mktemp)"
  local rc=0
  set +e
  (
    cd "$dir"
    export TRACE_PATH="$ndjson"
    java -XX:+UseParallelGC -cp "${JAR}:${CM_JAR}" tlc2.TLC \
      -config "$cfg" \
      -workers auto \
      -deadlock \
      "$module"
  ) >"$out" 2>&1
  rc=$?
  set -e

  rm -f "$dir"/*_TTrace_*
  rm -rf "$dir"/states

  local failed=0
  if grep -q 'Error: Parsing or semantic analysis failed' "$out"; then
    failed=1
  elif grep -qE 'Error: (Invariant|Temporal properties|Postcondition|Assumption)' "$out"; then
    failed=1
  elif grep -q 'Model checking completed. No error has been found.' "$out"; then
    failed=0
  elif [[ "$rc" -ne 0 ]]; then
    failed=1
  fi

  local states
  states="$(grep -E '[0-9]+ states generated' "$out" | tail -1 | tr -d ',' | grep -oE '[0-9]+ states generated' | awk '{print $1}' || echo '?')"

  if [[ "$expect" == "pass" ]]; then
    if [[ "$failed" -eq 0 ]]; then
      echo "PASS  ${label}  (events=${events}, states=${states})"
      rm -f "$out"
      return 0
    fi
    echo "FAIL  ${label}  (expected pass; events=${events})" >&2
    # Show first mismatch hint
    grep -E 'Error:|line |State ' "$out" | head -40 >&2 || tail -n 40 "$out" >&2
    rm -f "$out"
    return 1
  fi

  if [[ "$failed" -ne 0 ]]; then
    local hint
    hint="$(grep -E 'Error: (Invariant|Postcondition)' "$out" | head -1 || true)"
    echo "PASS  ${label}  (expected reject; ${hint:-violation}; events=${events})"
    rm -f "$out"
    return 0
  fi
  echo "FAIL  ${label}  (expected TLC reject, but accepted; events=${events})" >&2
  rm -f "$out"
  return 1
}

echo "tla_trace: validating traces with TLC"
failures=0

validate_trace "$FACTORY_ROOT/specs/tla/failover" FailoverTrace FailoverTrace.cfg \
  "$TRACE_DIR/failover_retry_ok.ndjson" pass \
  "trace failover_retry_ok" || failures=$((failures + 1))

validate_trace "$FACTORY_ROOT/specs/tla/failover" FailoverTrace FailoverTrace.cfg \
  "$TRACE_DIR/failover_committed.ndjson" pass \
  "trace failover_committed" || failures=$((failures + 1))

validate_trace "$FACTORY_ROOT/specs/tla/failover" FailoverTrace FailoverTrace.cfg \
  "$TRACE_DIR/failover_buggy_commit.ndjson" fail \
  "trace failover_buggy_commit (must reject)" || failures=$((failures + 1))

validate_trace "$FACTORY_ROOT/specs/tla/sse_lifecycle" SseLifecycleTrace SseLifecycleTrace.cfg \
  "$TRACE_DIR/sse_disconnect.ndjson" pass \
  "trace sse_disconnect" || failures=$((failures + 1))

validate_trace "$FACTORY_ROOT/specs/tla/sse_lifecycle" SseLifecycleTrace SseLifecycleTrace.cfg \
  "$TRACE_DIR/sse_eof.ndjson" pass \
  "trace sse_eof" || failures=$((failures + 1))

validate_trace "$FACTORY_ROOT/specs/tla/session_pin" SessionPinTrace SessionPinTrace.cfg \
  "$TRACE_DIR/session_pin_single.ndjson" pass \
  "trace session_pin_single" || failures=$((failures + 1))

validate_trace "$FACTORY_ROOT/specs/tla/session_pin" SessionPinTrace SessionPinTrace.cfg \
  "$TRACE_DIR/session_pin_concurrent.ndjson" pass \
  "trace session_pin_concurrent" || failures=$((failures + 1))

if [[ "$failures" -ne 0 ]]; then
  echo "tla_trace: ${failures} suite(s) failed" >&2
  exit 1
fi

echo "tla_trace: ok"
exit 0
