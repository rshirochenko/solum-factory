#!/usr/bin/env bash
# Fail if Node/npm/pnpm/yarn appear in GitHub workflows or product package.json.
set -euo pipefail

FACTORY_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ROOT="$(cd "$FACTORY_ROOT/.." && pwd)"
cd "$ROOT"

fail=0

if test -f package.json || test -f frontend/package.json || test -f backend/package.json; then
  echo "error: product package.json must not exist (zero Node Gate)" >&2
  fail=1
fi

if test -d .github/workflows; then
  # Match real toolchain usage; ignore this script's own source if ever copied.
  matches="$(
    grep -RInE \
      -e 'setup-node' \
      -e 'actions/setup-node' \
      -e '(^|[[:space:]])npm[[:space:]]+(ci|install|run|test|pack)' \
      -e '(^|[[:space:]])pnpm[[:space:]]+' \
      -e '(^|[[:space:]])yarn[[:space:]]+' \
      -e '(^|[[:space:]])npx[[:space:]]+' \
      .github/workflows || true
  )"
  if test -n "$matches"; then
    echo "error: Node/JS package-manager steps found in workflows:" >&2
    echo "$matches" >&2
    fail=1
  fi
fi

if test "$fail" -ne 0; then
  exit 1
fi

echo "check_no_node: ok"