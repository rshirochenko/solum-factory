---
name: router-verify
description: >
  Canonical pure-Rust verification recipe for the Solum Weave Router.
  Prove health, auth, route, proxy (stream + non-stream), responses failover,
  session cost, and admin /ui without live provider keys or Node.
---
# Router verify

Canonical factory recipe for the Weave Router Rust port. **No Node / npm /
pnpm / yarn.** **No Python in the router runtime** (no HMM/task-domain
sidecars). Python is allowed only for factory YAML validation.

## Commands (run all before merge)

```bash
cargo fmt --check
# or: cargo fmt --all -- --check

cargo clippy --workspace -- -D warnings

cargo test --workspace
# includes proptest property tests; raise cases with PROPTEST_CASES

./scripts/smoke.sh

python3 scripts/validate_factory.py

# When specs/tla or covered Rust changed (see skills/tla-verify):
./scripts/tla_check.sh

# When proofs/lean or covered pure helpers changed (see skills/lean-verify):
./scripts/lean_check.sh

# When Kani-covered helpers changed (see skills/kani-verify):
./scripts/kani.sh

# When parsers / scoring / auth / cost math change, also:
#   ./scripts/fuzz.sh smoke
# See skills/fuzz-verify and docs/FUZZ_AND_PROPERTY_TESTING.md
```

`./scripts/smoke.sh` runs the wiremock end-to-end suite
(`cargo test -p router-api --test smoke`) covering:

| Surface | Assertion |
|---|---|
| `GET /healthz` | `200` + `{"status":"ok"}` |
| Auth / `GET /validate` | `401` without key; `200` with `rk_` |
| `POST /v1/route` | Deterministic stub/HMM selection (no upstream) |
| `POST /v1/chat/completions` | Non-stream + `stream: true` SSE; cross-provider translate |
| `POST /v1/messages` | Non-stream + stream SSE; cross-provider translate |
| `POST /v1/responses` | Failover when primary upstream fails |
| `GET /v1/sessions/{id}/cost` | Telemetry aggregation scoped to key |
| `/ui`, `/ui/login`, `/admin/v1/*` | Admin login + dashboard + status |

No live OpenAI / Anthropic keys are required — upstreams are `wiremock`.

## CI

GitHub Actions (`.github/workflows/ci.yml`) runs the same set on Linux with
Rust stable + Python3 for `validate_factory.py` only. Property tests ride
along in `cargo test`. A `tla` job (`./scripts/tla_check.sh`, Java), a
`lean` job (`./scripts/lean_check.sh`, elan/lake), and a `kani` job
(`./scripts/kani.sh`, pinned kani-verifier) run on main and on PRs that
touch covered paths. Fuzz smoke/nightly lives in `.github/workflows/fuzz.yml`
(nightly toolchain + `cargo-fuzz` only there).
Workflows must not invoke `npm` / `node` / `pnpm` / `yarn`.

## Factory / schema only

```bash
python3 scripts/validate_factory.py
```

Keep this Python check — factory YAML/schema only, not part of the router
runtime.

## Mutation testing (optional companion)

For routing / failover / cost / classifier / HMM / SSE / auth changes, also run
`skills/mutation-verify` (`./scripts/mutants.sh diff` on PRs,
`./scripts/mutants.sh full` for baselines). See `docs/MUTATION_TESTING.md`.

## Explicit non-goals

- Do **not** run `npm`, `pnpm`, `yarn`, or Node for product verification.
- Do **not** start Python HMM / task-domain sidecars.
- Do **not** require live provider API keys for CI or local smoke.
- Legacy ping-pong (`skills/ping-pong-verify`, `.cursor/skills/verify-solum`)
  is retired; use this skill only.
