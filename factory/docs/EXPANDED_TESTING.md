# Expanded testing

Broader coverage beyond unit and property tests: integration/e2e, `insta`
snapshots, model-based (`proptest-state-machine`) suites mirroring TLA models,
differential goldens vs weave-os/router, and OpenAPI `/v1` contract checks.

| Artifact | Path |
|---|---|
| OpenAPI contract | `backend/openapi/v1.yaml` (source) + `v1.json` (test load) |
| Differential fixtures | `factory/fixtures/differential/` |
| Gate script | `factory/scripts/expanded_tests.sh` |
| Live Worker smoke | `factory/scripts/live_worker_smoke.sh` |
| Skill | `factory/skills/expanded-tests-verify` |
| CI (in-process suites) | `.github/workflows/ci.yml` (`cargo test` + Postgres) |
| CI (live Worker) | `.github/workflows/live-worker-smoke.yml` |
| Factory | `factory/factory.yaml` → `x-pstack.expandedTesting` |

## Suites

### Integration / e2e (Postgres + wiremock)

`cargo test -p router-api --test integration` (also via
`./factory/scripts/expanded_tests.sh`).

Requires `DATABASE_URL`. CI starts Postgres 16 and sets
`EXPAND_TESTS_REQUIRE_DB=1` so a missing URL fails hard. Covers `/startupz`
DB ping, `DbAuthStore` `/validate` + `/v1/route`, and chat completions through
wiremock with Postgres-backed session cost.

### Live Worker smoke

`./factory/scripts/live_worker_smoke.sh` hits
`https://solum-router.rshirochenko.workers.dev` (`/healthz` → `status=ok`;
`/validate` → `401` when `ROUTER_API_KEY` is set, or `200` + `valid=true` in
open-Worker mode). Scheduled daily and runnable after Cloudflare deploy
(`workflow_dispatch`). Soft-skips when the host is unreachable (DNS/network)
unless `LIVE_WORKER_SMOKE_STRICT=1`.

### Insta snapshots

`cargo test -p router-api --test snapshots` — committed under
`backend/crates/router-api/tests/snapshots/`. Redacts latency and installation
UUIDs. Review snapshot diffs in PRs (`INSTA_UPDATE=1` to refresh intentionally).

### Model-based (proptest-state-machine)

| Suite | Crate test | TLA model |
|---|---|---|
| Failover terminals | `router-serving` `--test model_based_failover` | `factory/specs/tla/failover` |
| Session pin CAS / TTL | `router-core` `--test model_based_pin` | `factory/specs/tla/session_pin` |
| SSE lifecycle persist | `router-sse` `--test model_based_sse` | `factory/specs/tla/sse_lifecycle` |

### Differential goldens

`cargo test -p router-api --test differential` loads JSON fixtures under
`factory/fixtures/differential/` (no Node, no Go). Fixtures cite upstream
paths; Solum behavior must match the recorded oracle.

### OpenAPI contract

`cargo test -p router-api --test openapi_contract` validates request fixtures
and live `/v1/route` + `/v1/route/strategies` responses against
`backend/openapi/v1.json` (both directions; YAML source kept in sync).

## How to run

```bash
# All expanded suites that do not need the public Worker:
./factory/scripts/expanded_tests.sh

# With local Postgres (compose maps host 5433):
DATABASE_URL=postgresql://router:router@localhost:5433/router?sslmode=disable \
  EXPAND_TESTS_REQUIRE_DB=1 ./factory/scripts/expanded_tests.sh

# Live Worker (scheduled / post-deploy):
./factory/scripts/live_worker_smoke.sh
```

## Known gap (out of scope for #65)

Non-stream `/v1/chat/completions` and `/v1/messages` do not yet call
`TelemetrySink::record` (stream paths do via `spawn_stream_telemetry`).
Integration asserts cost after a **stream** turn. Fix as a follow-up
(`telemetry` / router issue) rather than weakening the suite.

## Rules

- Pure Rust runtime and tests (axum/tokio/tower/reqwest/sqlx/wiremock/insta/proptest).
- Zero Node.js in product or CI.
- Zero Python in runtime; `factory/scripts/validate_factory.py` stays stdlib+PyYAML/jsonschema for factory YAML only.
- Never weaken specs, theorems, harnesses, tests, or gates. File labeled findings instead.
