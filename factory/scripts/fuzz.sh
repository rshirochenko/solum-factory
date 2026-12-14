#!/usr/bin/env bash
# Run cargo-fuzz targets for the Weave Router.
#
# Usage:
#   ./factory/scripts/fuzz.sh smoke              # ~60s per target (CI PR smoke)
#   ./factory/scripts/fuzz.sh <target> <secs>    # one target for N seconds
#   ./factory/scripts/fuzz.sh list               # list targets
#
# Requires nightly + cargo-fuzz (installed automatically when missing).
# Stable workspace builds are unaffected — factory/fuzz/ is excluded from the workspace.
set -euo pipefail

FACTORY_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ROOT="$(cd "$FACTORY_ROOT/.." && pwd)"
cd "$ROOT"

# shellcheck source=lib/proof_fragment.sh
source "$FACTORY_ROOT/scripts/lib/proof_fragment.sh"

TARGETS=(
  sse_parser
  aes_gcm_decrypt
  strictify_schema
  bearer_token
  classify_prompt
  worker_openai_chat
)

SMOKE_SECS="${FUZZ_SMOKE_SECS:-60}"
# Prefer a dated nightly for hermetic CI; local default follows FUZZ_NIGHTLY_TOOLCHAIN.
NIGHTLY_TOOLCHAIN="${FUZZ_NIGHTLY_TOOLCHAIN:-nightly-2026-11-26}"
FUZZ_FRAGMENT_ROWS="$(mktemp)"
trap 'rm -f "$FUZZ_FRAGMENT_ROWS"' EXIT

record_fuzz_target() {
  local name="$1" secs="$2" result="$3"
  proof_fragment_enabled || return 0
  jq -n --arg name "$name" --argjson secs "$secs" --arg result "$result" \
    '{name:$name, secs:$secs, result:$result}' >>"$FUZZ_FRAGMENT_ROWS"
}

write_fuzz_fragment() {
  local status="$1"
  proof_fragment_enabled || return 0
  local targets
  if [[ -s "$FUZZ_FRAGMENT_ROWS" ]]; then
    targets="$(jq -s '.' "$FUZZ_FRAGMENT_ROWS")"
  else
    targets='[]'
  fi
  local fuzz_ver
  fuzz_ver="$(cargo +"$NIGHTLY_TOOLCHAIN" fuzz --version 2>/dev/null | head -1 || true)"
  local body
  body="$(jq -n \
    --arg status "$status" \
    --arg rerun "./factory/scripts/fuzz.sh smoke" \
    --arg version "$fuzz_ver" \
    --argjson targets "$targets" \
    '{
      status: $status,
      summary: (if $status == "pass" then
        ("fuzz smoke ok (" + ($targets|length|tostring) + " targets)")
      else
        "fuzz smoke failed"
      end),
      rerun: $rerun,
      tool: {name: "cargo-fuzz", version: $version},
      details: {targets: $targets, smoke_secs: '"$SMOKE_SECS"'},
      artifact_hashes: {}
    }')"
  write_proof_fragment "fuzz" "$body"
}

ensure_toolchain() {
  if ! command -v rustup >/dev/null 2>&1; then
    echo "error: rustup is required for cargo-fuzz (nightly)" >&2
    exit 1
  fi
  rustup toolchain install "$NIGHTLY_TOOLCHAIN" --profile minimal >/dev/null
  rustup component add rust-src --toolchain "$NIGHTLY_TOOLCHAIN" >/dev/null 2>&1 || true
  if ! cargo +"$NIGHTLY_TOOLCHAIN" fuzz --version >/dev/null 2>&1; then
    echo "installing cargo-fuzz…"
    cargo +"$NIGHTLY_TOOLCHAIN" install cargo-fuzz --locked
  fi
  # libFuzzer is C++: prefer g++ includes/libs when the default `c++` is clang
  # without libstdc++ on the search path (common on minimal cloud images).
  if command -v g++ >/dev/null 2>&1; then
    export CXX="${CXX:-g++}"
    local gcc_ver
    gcc_ver="$(g++ -dumpversion | cut -d. -f1)"
    local cpp_inc="/usr/include/c++/${gcc_ver}"
    local cpp_multi="/usr/include/x86_64-linux-gnu/c++/${gcc_ver}"
    local gcc_lib="/usr/lib/gcc/x86_64-linux-gnu/${gcc_ver}"
    if [[ -d "$cpp_inc" ]]; then
      export CXXFLAGS="${CXXFLAGS:-} -isystem ${cpp_inc} -isystem ${cpp_multi}"
    fi
    if [[ -d "$gcc_lib" ]]; then
      export LIBRARY_PATH="${gcc_lib}:/usr/lib/x86_64-linux-gnu:${LIBRARY_PATH:-}"
      export LD_LIBRARY_PATH="${gcc_lib}:/usr/lib/x86_64-linux-gnu:${LD_LIBRARY_PATH:-}"
      export RUSTFLAGS="${RUSTFLAGS:-} -Lnative=${gcc_lib} -Lnative=/usr/lib/x86_64-linux-gnu"
    fi
  fi
}

dict_for() {
  case "$1" in
    sse_parser) echo "factory/fuzz/dictionaries/sse.dict" ;;
    strictify_schema|worker_openai_chat) echo "factory/fuzz/dictionaries/json.dict" ;;
    *) echo "" ;;
  esac
}

run_target() {
  local target="$1"
  local secs="$2"
  local dict
  dict="$(dict_for "$target")"
  local args=(fuzz run --fuzz-dir factory/fuzz "$target" -- -max_total_time="$secs" -timeout=5)
  if [[ -n "$dict" && -f "$dict" ]]; then
    args+=("-dict=$dict")
  fi
  echo "==> fuzz $target (${secs}s)"
  cargo +"$NIGHTLY_TOOLCHAIN" "${args[@]}"
}

cmd="${1:-smoke}"

case "$cmd" in
  list)
    printf '%s\n' "${TARGETS[@]}"
    exit 0
    ;;
  smoke)
    ensure_toolchain
    fuzz_failed=0
    if [[ "${FUZZ_SMOKE_PARALLEL:-0}" == "1" ]]; then
      # CI: run all targets concurrently after one toolchain install (wall-clock
      # ≈ slowest target; coverage still SMOKE_SECS each).
      echo "==> fuzz smoke parallel (${#TARGETS[@]} targets × ${SMOKE_SECS}s)"
      pids=()
      declare -A pid_target=()
      for t in "${TARGETS[@]}"; do
        (
          run_target "$t" "$SMOKE_SECS"
        ) &
        pid=$!
        pids+=("$pid")
        pid_target["$pid"]="$t"
      done
      for pid in "${pids[@]}"; do
        set +e
        wait "$pid"
        rc=$?
        set -e
        t="${pid_target[$pid]}"
        if [[ "$rc" -eq 0 ]]; then
          record_fuzz_target "$t" "$SMOKE_SECS" "pass"
        else
          record_fuzz_target "$t" "$SMOKE_SECS" "fail"
          fuzz_failed=1
        fi
      done
    else
      for t in "${TARGETS[@]}"; do
        set +e
        run_target "$t" "$SMOKE_SECS"
        rc=$?
        set -e
        if [[ "$rc" -eq 0 ]]; then
          record_fuzz_target "$t" "$SMOKE_SECS" "pass"
        else
          record_fuzz_target "$t" "$SMOKE_SECS" "fail"
          fuzz_failed=1
        fi
      done
    fi
    if [[ "$fuzz_failed" -ne 0 ]]; then
      write_fuzz_fragment "fail"
      echo "fuzz smoke: FAILED" >&2
      exit 1
    fi
    write_fuzz_fragment "pass"
    echo "fuzz smoke: ok (${#TARGETS[@]} targets × ${SMOKE_SECS}s${FUZZ_SMOKE_PARALLEL:+, parallel})"
    ;;
  *)
    target="$cmd"
    secs="${2:-60}"
    found=0
    for t in "${TARGETS[@]}"; do
      if [[ "$t" == "$target" ]]; then
        found=1
        break
      fi
    done
    if [[ "$found" -ne 1 ]]; then
      echo "error: unknown target '$target' (try: ./factory/scripts/fuzz.sh list)" >&2
      exit 1
    fi
    ensure_toolchain
    run_target "$target" "$secs"
    ;;
esac
