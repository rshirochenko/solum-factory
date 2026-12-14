#!/usr/bin/env bash
# Runtime verification gate: invariants unit tests, turmoil/deterministic
# simulation, and TLA-NDJSON record/replay. Pure Rust + bash. Zero Node.
set -euo pipefail

FACTORY_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ROOT="$(cd "$FACTORY_ROOT/.." && pwd)"
cd "$ROOT"

echo "runtime_verify: invariants + simulation + replay"

# Single-threaded: disable_flag test mutates process env (see ENV_LOCK in
# invariants.rs). Defense in depth alongside that mutex.
cargo test -p router-serving --lib invariants -- --test-threads=1
cargo test -p router-serving --test simulation -- --nocapture
cargo test -p router-serving --test replay -- --nocapture
cargo test -p router-config --lib runtime_invariants_flag

echo "runtime_verify: dry-run gradual deploy plan"
CF_GRADUAL_DRY_RUN=1 bash "$FACTORY_ROOT/scripts/cf_gradual_deploy.sh"

echo "runtime_verify: ok"
