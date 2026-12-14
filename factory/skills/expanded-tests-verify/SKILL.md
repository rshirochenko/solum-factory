---
name: expanded-tests-verify
description: >
  Run and extend Solum expanded test layers: Postgres+wiremock integration/e2e,
  insta snapshots, proptest-state-machine (failover/pin/SSE), differential
  goldens vs weave-os/router, and OpenAPI /v1 contract checks. Use when changing
  HTTP /v1 surfaces, failover/pin/SSE semantics, or the OpenAPI document.
---

# Expanded tests verify

Pure Rust only. **No Node.** Python is allowed only for `validate_factory.py`.

## When to use

- Diff touches `backend/crates/router-api/**`, OpenAPI, failover/pin/SSE, or
  `factory/fixtures/differential/**`
- Adding a `/v1` field or changing routing decision JSON
- After fixing a TLA finding that should gain a model-based regression

## How to run

```bash
./factory/scripts/expanded_tests.sh
./factory/scripts/live_worker_smoke.sh   # scheduled / post-deploy
```

Focused:

```bash
cargo test -p router-api --test integration
cargo test -p router-api --test snapshots
cargo test -p router-api --test differential
cargo test -p router-api --test openapi_contract
cargo test -p router-serving --test model_based_failover
cargo test -p router-core --test model_based_pin
cargo test -p router-sse --test model_based_sse
```

Refresh snapshots only when intentional:

```bash
INSTA_UPDATE=1 cargo test -p router-api --test snapshots
```

## Coverage table

| Path | Suite |
|---|---|
| `backend/crates/router-api/**` | integration, snapshots, openapi, differential |
| `backend/openapi/v1.yaml` / `v1.json` | openapi_contract |
| `backend/crates/router-serving/src/failover.rs` | model_based_failover |
| `backend/crates/router-core/src/session_pin.rs` | model_based_pin |
| `backend/crates/router-sse/src/forward.rs` | model_based_sse |
| `factory/fixtures/differential/**` | differential |
| `factory/specs/tla/{failover,session_pin,sse_lifecycle}/**` | model-based mirrors |

See `factory/docs/EXPANDED_TESTING.md`.
