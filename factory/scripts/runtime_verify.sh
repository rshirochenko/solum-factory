#!/usr/bin/env bash
# Runtime verification gate: invariants unit tests, turmoil/deterministic
# simulation, and TLA-NDJSON record/replay. Pure Rust + bash. Zero Node.
set -euo pipefail

FACTORY_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ROOT="$(cd "$FACTORY_ROOT/.." && pwd)"
cd "$ROOT"

echo "runtime_verify: invariants + simulation + replay"

cargo test -p router-serving invariants --lib
cargo test -p router-serving --test simulation
cargo test -p router-serving --test replay
cargo test -p router-config runtime_invariants_flag --lib

echo "runtime_verify: dry-run gradual deploy plan"
CF_GRADUAL_DRY_RUN=1 bash "$FACTORY_ROOT/scripts/cf_gradual_deploy.sh"

echo "runtime_verify: ok"
