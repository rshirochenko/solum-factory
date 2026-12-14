#!/usr/bin/env bash
# Local wiremock smoke suite — no live provider keys required.
set -euo pipefail

FACTORY_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ROOT="$(cd "$FACTORY_ROOT/.." && pwd)"
cd "$ROOT"

echo "==> router smoke (wiremock; cargo test -p router-api --test smoke --locked)"
cargo test -p router-api --locked --test smoke -- --nocapture

echo "==> smoke ok"
