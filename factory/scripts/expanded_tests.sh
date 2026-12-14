#!/usr/bin/env bash
# Expanded test layers: integration (optional DB), snapshots, model-based,
# differential, OpenAPI contract. No Node. Live Worker smoke is separate.
set -euo pipefail

FACTORY_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ROOT="$(cd "$FACTORY_ROOT/.." && pwd)"
cd "$ROOT"

echo "==> model-based failover (TLA mirror)"
cargo test -p router-serving --locked --test model_based_failover -- --nocapture

echo "==> model-based session pin (TLA mirror)"
cargo test -p router-core --locked --test model_based_pin -- --nocapture

echo "==> model-based SSE lifecycle (TLA mirror)"
cargo test -p router-sse --locked --test model_based_sse -- --nocapture

echo "==> insta snapshots"
cargo test -p router-api --locked --test snapshots -- --nocapture

echo "==> differential goldens"
cargo test -p router-api --locked --test differential -- --nocapture

echo "==> OpenAPI contract"
cargo test -p router-api --locked --test openapi_contract -- --nocapture

echo "==> integration / e2e (Postgres + wiremock; skips if DATABASE_URL unset unless REQUIRE)"
cargo test -p router-api --locked --test integration -- --nocapture

echo "==> expanded_tests ok"
