#!/usr/bin/env bash
# Run TLC model checking on every specs/tla/* config with pinned tla2tools.jar.
# Shell + Java only. No Node. No Python.
set -euo pipefail

FACTORY_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ROOT="$(cd "$FACTORY_ROOT/.." && pwd)"
cd "$ROOT"

TLA_VERSION="1.8.0"
TLA_URL="https://github.com/tlaplus/tlaplus/releases/download/v${TLA_VERSION}/tla2tools.jar"
TLA_SHA256="a44d1d017b5f3c3c3e55434793e4ab35e740d08f3da2327b4733a184f90ed8b6"
CACHE_DIR="${TLA_CACHE_DIR:-${XDG_CACHE_HOME:-$HOME/.cache}/solum-tla}"
JAR="${CACHE_DIR}/tla2tools-${TLA_VERSION}.jar"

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

  if [[ "$expect" == "pass" ]]; then
    if [[ "$failed" -eq 0 ]]; then
      echo "PASS  ${label}  (states=${states}, distinct=${distinct})"
      rm -f "$out"
      return 0
    fi
    echo "FAIL  ${label}  (expected pass)" >&2
    tail -n 40 "$out" >&2
    rm -f "$out"
    return 1
  fi

  # expect == fail
  if [[ "$failed" -ne 0 ]]; then
    local inv
    inv="$(grep -E 'Error: Invariant .* is violated' "$out" | head -1 || true)"
    echo "PASS  ${label}  (expected counterexample; ${inv:-violation found}; states=${states}, distinct=${distinct})"
    rm -f "$out"
    return 0
  fi
  echo "FAIL  ${label}  (expected TLC counterexample, but model passed)" >&2
  tail -n 20 "$out" >&2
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
  exit 1
fi

echo "tla_check: model configs ok; running trace validation"
if ! "$FACTORY_ROOT/scripts/tla_trace.sh"; then
  echo "tla_check: trace validation failed" >&2
  exit 1
fi

echo "tla_check: ok"
exit 0
