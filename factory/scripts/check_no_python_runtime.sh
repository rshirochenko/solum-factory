#!/usr/bin/env bash
# Fail if Python sources appear in product trees (factory/ scripts are OK).
set -euo pipefail

FACTORY_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ROOT="$(cd "$FACTORY_ROOT/.." && pwd)"
cd "$ROOT"

fail=0

for tree in backend frontend; do
  if test ! -d "$tree"; then
    continue
  fi
  while IFS= read -r -d '' f; do
    echo "error: Python runtime file in product tree: $f" >&2
    fail=1
  done < <(find "$tree" -name '*.py' -print0 2>/dev/null || true)
done

if test "$fail" -ne 0; then
  exit 1
fi

echo "check_no_python_runtime: ok"