#!/usr/bin/env bash
# Two independent release builds; compare SHA-256 of router-bin.
# Fails on digest mismatch (real nondeterminism) — do not weaken to pass.
set -euo pipefail

FACTORY_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ROOT="$(cd "$FACTORY_ROOT/.." && pwd)"
cd "$ROOT"

BIN_NAME="${REPRO_BIN_NAME:-router}"
PACKAGE="${REPRO_PACKAGE:-router-bin}"
SOURCE_DATE_EPOCH="${SOURCE_DATE_EPOCH:-1700000000}"
export SOURCE_DATE_EPOCH
export CARGO_INCREMENTAL=0
# Remap absolute checkout paths so DWARF / file!() metadata matches across dirs.
export RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=${ROOT}=. --remap-path-prefix=$(pwd)=."

DIR_A="${REPRO_TARGET_A:-${ROOT}/target-repro-a}"
DIR_B="${REPRO_TARGET_B:-${ROOT}/target-repro-b}"
rm -rf "$DIR_A" "$DIR_B"
mkdir -p "$DIR_A" "$DIR_B"

echo "==> repro build A (SOURCE_DATE_EPOCH=${SOURCE_DATE_EPOCH})"
cargo build -p "$PACKAGE" --release --locked --target-dir "$DIR_A"

echo "==> repro build B"
cargo build -p "$PACKAGE" --release --locked --target-dir "$DIR_B"

BIN_A="${DIR_A}/release/${BIN_NAME}"
BIN_B="${DIR_B}/release/${BIN_NAME}"
if [[ ! -f "$BIN_A" || ! -f "$BIN_B" ]]; then
  echo "error: expected binaries missing:" >&2
  echo "  $BIN_A" >&2
  echo "  $BIN_B" >&2
  exit 1
fi

HASH_A="$(sha256sum "$BIN_A" | awk '{print $1}')"
HASH_B="$(sha256sum "$BIN_B" | awk '{print $1}')"

echo "build A sha256: ${HASH_A}"
echo "build B sha256: ${HASH_B}"

if [[ "$HASH_A" != "$HASH_B" ]]; then
  echo "error: reproducible-build check FAILED (digests differ)" >&2
  echo "Investigate nondeterminism (timestamps, paths, embeded env)." >&2
  echo "Do not ignore this gate — fix the build." >&2
  exit 1
fi

echo "repro_build: ok (identical sha256)"
# Optional machine-readable line for CI summaries.
echo "REPRO_SHA256=${HASH_A}"
