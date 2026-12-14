#!/usr/bin/env bash
# Domain shape gates: ProviderId/ModelId on Decision, ast-grep rules, router-core tests.
set -euo pipefail

FACTORY_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ROOT="$(cd "$FACTORY_ROOT/.." && pwd)"
cd "$ROOT"

echo "check_codebase_shape: router-codemod check-ids"
cargo run --quiet --manifest-path factory/tools/router-codemod/Cargo.toml -- check-ids

if command -v ast-grep >/dev/null 2>&1; then
  echo "check_codebase_shape: ast-grep scan"
  # Errors fail the job; warnings (bare String id fields on DTOs) are reported only.
  ast-grep scan --config factory/codemods/sgconfig.yml backend/crates
else
  echo "check_codebase_shape: ast-grep not on PATH — skipping structural scan (CI installs ast-grep)"
fi

echo "check_codebase_shape: router-core id / money / pin_state tests"
for mod_filter in ids:: money:: pin_state::; do
  cargo test -p router-core --lib "$mod_filter"
done

if cargo test -p router-serving --lib failover::tests -- --list 2>/dev/null | grep -q ': test$'; then
  echo "check_codebase_shape: router-serving failover tests"
  cargo test -p router-serving --lib failover::tests
else
  echo "check_codebase_shape: router-serving failover module check"
  cargo check -p router-serving
fi

echo "check_codebase_shape: ok"