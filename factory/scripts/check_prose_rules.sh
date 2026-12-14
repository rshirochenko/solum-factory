#!/usr/bin/env bash
# Prose-to-checks gates: no Node, no Python runtime, audit doc + factory.yaml wiring.
set -euo pipefail

FACTORY_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ROOT="$(cd "$FACTORY_ROOT/.." && pwd)"
cd "$ROOT"

bash factory/scripts/check_no_node.sh
bash factory/scripts/check_no_python_runtime.sh

DOC=factory/docs/CODEBASE_SHAPE.md
if test ! -f "$DOC"; then
  echo "error: missing $DOC" >&2
  exit 1
fi

if ! grep -qE '^\|.*Rule.*\|' "$DOC"; then
  echo "error: $DOC must contain a markdown table with a Rule column" >&2
  exit 1
fi

if ! grep -qE 'codebaseShape:' factory/factory.yaml; then
  echo "error: factory/factory.yaml must define x-pstack.codebaseShape" >&2
  exit 1
fi

echo "check_prose_rules: ok"