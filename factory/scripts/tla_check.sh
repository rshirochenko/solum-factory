#!/usr/bin/env bash
# Run TLC model checking on every specs/tla/* config with pinned tla2tools.jar.
# Shell + Java only. No Node. No Python.
set -euo pipefail

FACTORY_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ROOT="$(cd "$FACTORY_ROOT/.." && pwd)"
cd "$ROOT"

# shellcheck source=lib/proof_fragment.sh
source "$FACTORY_ROOT/scripts/lib/proof_fragment.sh"

TLA_VERSION="1.8.0"
TLA_URL="https://github.com/tlaplus/tlaplus/releases/download/v${TLA_VERSION}/tla2tools.jar"
# GitHub re-published the v1.8.0 asset on 2026-12-15 (jar reports Version 2026.12.15.015602).
TLA_SHA256="23fd7a13617b05a86f2ed3de0d86776968fa1f4096bbff2f5db98190728d091d"
CACHE_DIR="${TLA_CACHE_DIR:-${XDG_CACHE_HOME:-$HOME/.cache}/solum-tla}"
JAR="${CACHE_DIR}/tla2tools-${TLA_VERSION}.jar"

# Accumulator for proof fragments (JSON lines of model rows).
TLA_FRAGMENT_MODELS="$(mktemp)"
trap 'rm -f "$TLA_FRAGMENT_MODELS"' EXIT

cfg_invariants() {
  local cfg="$1"
  if [[ -f "$cfg" ]]; then
    local lines
    lines="$(grep -E '^(INVARIANT|PROPERTY) ' "$cfg" | awk '{print $2}' || true)"
    if [[ -z "$lines" ]]; then
      printf '[]'
    else
      printf '%s\n' "$lines" | jq -R . | jq -s .
    fi
  else
    printf '[]'
  fi
}

record_tla_model() {
  local label="$1" expect="$2" result="$3" states="$4" distinct="$5" cfg="$6"
  proof_fragment_enabled || return 0
  local inv
  inv="$(cfg_invariants "$cfg")"
  jq -n \
    --arg label "$label" \
    --arg expect "$expect" \
    --arg result "$result" \
    --arg states "$states" \
    --arg distinct "$distinct" \
    --argjson invariants "$inv" \
    '{label:$label, expect:$expect, result:$result, states:$states, distinct:$distinct, invariants:$invariants}' \
    >>"$TLA_FRAGMENT_MODELS"
}

write_tla_fragment() {
  local status="$1"
  proof_fragment_enabled || return 0
  local models
  if [[ -s "$TLA_FRAGMENT_MODELS" ]]; then
    models="$(jq -s '.' "$TLA_FRAGMENT_MODELS")"
  else
    models='[]'
  fi
  local jar_hash
  jar_hash="$(proof_sha256 "$JAR")"
  local body
  body="$(jq -n \
    --arg status "$status" \
    --arg rerun "./factory/scripts/tla_check.sh" \
    --arg version "$TLA_VERSION" \
    --arg sha "$TLA_SHA256" \
    --arg jar_hash "$jar_hash" \
    --argjson models "$models" \
    '{
      status: $status,
      summary: (if $status == "pass" then "TLC model configs + Rust NDJSON traces ok" else "TLA+/TLC verification failed" end),
      rerun: $rerun,
      tool: {name: "tla2tools", version: $version, sha256: $sha},
      details: {models: $models},
      artifact_hashes: (if $jar_hash == "" then {} else {"tla2tools.jar": $jar_hash} end)
    }')"
  write_proof_fragment "tla" "$body"
}

mkdir -p "$CACHE_DIR"

need_download=0
if [[ ! -f "$JAR" ]]; then
  need_download=1
else
  got="$(sha256sum "$JAR" | awk '{print $1}')"
  if [[ "$got" != "$TLA_SHA256" ]]; then
    echo "tla_check: checksum mismatch for cached jar; re-downloading" >&2
    need_download=1
  fi
fi

if [[ "$need_download" -eq 1 ]]; then
  echo "tla_check: downloading tla2tools.jar v${TLA_VERSION}"
  tmp="$(mktemp)"
  curl -fsSL -o "$tmp" "$TLA_URL"
  got="$(sha256sum "$tmp" | awk '{print $1}')"
  if [[ "$got" != "$TLA_SHA256" ]]; then
    echo "tla_check: SHA256 mismatch (got $got, want $TLA_SHA256)" >&2
    rm -f "$tmp"
    exit 1
  fi
  mv "$tmp" "$JAR"
fi

if ! command -v java >/dev/null 2>&1; then
  echo "tla_check: java is required" >&2
  exit 1
fi

run_tlc() {
  local dir="$1"
  local module="$2"
  local cfg="$3"
  local expect="$4" # pass | fail
  local label="$5"

  local out
  out="$(mktemp)"
  local rc=0
  set +e
  (
    cd "$dir"
    # shellcheck disable=SC2086
    java -XX:+UseParallelGC -cp "$JAR" tlc2.TLC \
      -config "$cfg" \
      -workers auto \
      -deadlock \
      "$module"
  ) >"$out" 2>&1
  rc=$?
  set -e

  # Drop TLC scratch so it is not committed.
  rm -f "$dir"/*_TTrace_*
  rm -rf "$dir"/states

  local states distinct
  states="$(grep -E '[0-9]+ states generated' "$out" | tail -1 | grep -oE '[0-9,]+ states generated' | head -1 | tr -d ',' | awk '{print $1}')"
  distinct="$(grep -E '[0-9]+ distinct states found' "$out" | tail -1 | grep -oE '[0-9,]+ distinct' | head -1 | tr -d ',' | awk '{print $1}')"
  states="${states:-?}"
  distinct="${distinct:-?}"

  local failed=0
  if grep -q 'Error: Parsing or semantic analysis failed' "$out"; then
    failed=1
  elif grep -q 'Error: Invariant' "$out" || grep -q 'Error: Temporal properties were violated' "$out" || grep -q 'Error: Deadlock reached' "$out"; then
    failed=1
  elif grep -q 'Model checking completed. No error has been found.' "$out"; then
    failed=0
  elif [[ "$rc" -ne 0 ]]; then
    failed=1
  fi

  local cfg_path="$dir/$cfg"
  if [[ "$expect" == "pass" ]]; then
    if [[ "$failed" -eq 0 ]]; then
      echo "PASS  ${label}  (states=${states}, distinct=${distinct})"
      record_tla_model "$label" "$expect" "pass" "$states" "$distinct" "$cfg_path"
      rm -f "$out"
      return 0
    fi
    echo "FAIL  ${label}  (expected pass)" >&2
    tail -n 40 "$out" >&2
    record_tla_model "$label" "$expect" "fail" "$states" "$distinct" "$cfg_path"
    rm -f "$out"
    return 1
  fi

  # expect == fail
  if [[ "$failed" -ne 0 ]]; then
    local inv
    inv="$(grep -E 'Error: Invariant .* is violated' "$out" | head -1 || true)"
    echo "PASS  ${label}  (expected counterexample; ${inv:-violation found}; states=${states}, distinct=${distinct})"
    record_tla_model "$label" "$expect" "pass" "$states" "$distinct" "$cfg_path"
    rm -f "$out"
    return 0
  fi
  echo "FAIL  ${label}  (expected TLC counterexample, but model passed)" >&2
  tail -n 20 "$out" >&2
  record_tla_model "$label" "$expect" "fail" "$states" "$distinct" "$cfg_path"
  rm -f "$out"
  return 1
}

echo "tla_check: using ${JAR}"
echo "tla_check: java $(java -version 2>&1 | head -1)"

failures=0

run_tlc "$FACTORY_ROOT/specs/tla/failover" Failover Failover.cfg pass \
  "failover/Failover.cfg" || failures=$((failures + 1))
run_tlc "$FACTORY_ROOT/specs/tla/failover" Failover Failover_Buggy.cfg fail \
  "failover/Failover_Buggy.cfg" || failures=$((failures + 1))

run_tlc "$FACTORY_ROOT/specs/tla/sse_lifecycle" SseLifecycle SseLifecycle.cfg pass \
  "sse_lifecycle/SseLifecycle.cfg" || failures=$((failures + 1))
run_tlc "$FACTORY_ROOT/specs/tla/sse_lifecycle" SseLifecycle SseLifecycle_Buggy.cfg fail \
  "sse_lifecycle/SseLifecycle_Buggy.cfg" || failures=$((failures + 1))
run_tlc "$FACTORY_ROOT/specs/tla/sse_lifecycle" SseLifecycle SseLifecycle_NoPersist.cfg fail \
  "sse_lifecycle/SseLifecycle_NoPersist.cfg (historical no-persist)" || failures=$((failures + 1))

run_tlc "$FACTORY_ROOT/specs/tla/session_pin" SessionPin SessionPin.cfg pass \
  "session_pin/SessionPin.cfg (CAS sticky refresh)" || failures=$((failures + 1))
run_tlc "$FACTORY_ROOT/specs/tla/session_pin" SessionPin SessionPin_Buggy.cfg fail \
  "session_pin/SessionPin_Buggy.cfg (historical LWW)" || failures=$((failures + 1))
run_tlc "$FACTORY_ROOT/specs/tla/session_pin" SessionPin SessionPin_Fixed.cfg pass \
  "session_pin/SessionPin_Fixed.cfg" || failures=$((failures + 1))

if [[ "$failures" -ne 0 ]]; then
  echo "tla_check: ${failures} suite(s) failed" >&2
  write_tla_fragment "fail"
  exit 1
fi

echo "tla_check: model configs ok; running trace validation"
if ! "$FACTORY_ROOT/scripts/tla_trace.sh"; then
  echo "tla_check: trace validation failed" >&2
  write_tla_fragment "fail"
  exit 1
fi

write_tla_fragment "pass"
echo "tla_check: ok"
exit 0
