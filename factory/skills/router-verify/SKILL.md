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

cargo clippy --workspace --locked -- -D warnings

# Prefer nextest (CI shards with --partition hash:M/N). Requires cargo-nextest.
cargo nextest run --workspace --locked
# fallback: cargo test --workspace --locked
# includes proptest property tests; raise cases with PROPTEST_CASES

./factory/scripts/smoke.sh

# Expanded layers (integration needs DATABASE_URL; see expanded-tests-verify):
./factory/scripts/expanded_tests.sh

# Runtime verification + safe rollout (invariants, turmoil/sim, NDJSON replay):
./factory/scripts/runtime_verify.sh
# See factory/docs/RUNTIME_VERIFICATION.md and x-pstack.runtimeVerification

python3 factory/scripts/validate_factory.py

# Hermetic / fast-loop companions (Issue #68):
#   ./factory/scripts/repro_build.sh
#   ./factory/scripts/ci_time_budget.sh "<job>" <elapsed-secs>
#   python3 factory/scripts/agent_evals.py
# See factory/docs/HERMETIC_BUILDS.md and x-pstack.hermeticBuilds

# Static analysis gates (stricter Clippy + ast-grep + crate DAG + machete):
./factory/scripts/static_analysis.sh
# See factory/docs/STATIC_ANALYSIS.md and x-pstack.staticAnalysis

# When specs/tla or covered Rust changed (see factory/skills/tla-verify):
./factory/scripts/tla_check.sh

# When proofs/lean or covered pure helpers changed (see factory/skills/lean-verify):
./factory/scripts/lean_check.sh

# When Kani-covered helpers changed (see factory/skills/kani-verify):
./factory/scripts/kani.sh

# When parsers / scoring / auth / cost math change, also:
#   ./factory/scripts/fuzz.sh smoke
# See factory/skills/fuzz-verify and factory/docs/FUZZ_AND_PROPERTY_TESTING.md
```

`./factory/scripts/smoke.sh` runs the wiremock end-to-end suite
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
| `/ui`, `/ui/login`, `/admin/v1/*` | Admin login + dashboard + status + usage metrics |

No live OpenAI / Anthropic keys are required — upstreams are `wiremock`.

## CI

GitHub Actions (`.github/workflows/ci.yml`) runs the same set on Linux with a
**pinned** Rust toolchain (`rust-toolchain.toml`) + Python3 for
`validate_factory.py` only. Builds use `--locked`. Property tests ride along
in sharded `cargo nextest`. A `tla` job (`./factory/scripts/tla_check.sh`,
Java), a `lean` job (`./factory/scripts/lean_check.sh`, elan/lake), and a
`kani` job (`./factory/scripts/kani.sh`, pinned kani-verifier) run on main and
on PRs that touch covered paths. Fuzz smoke/nightly lives in
`.github/workflows/fuzz.yml` (nightly toolchain + `cargo-fuzz` only there;
PR smoke targets run in parallel matrix, still ~60s each).
Workflows must not invoke `npm` / `node` / `pnpm` / `yarn`.

## Factory / schema only

```bash
python3 factory/scripts/validate_factory.py
```

Keep this Python check — factory YAML/schema only, not part of the router
runtime.

## Mutation testing (optional companion)

For routing / failover / cost / classifier / HMM / SSE / auth changes, also run
`factory/skills/mutation-verify` (`./factory/scripts/mutants.sh diff` on PRs,
`./factory/scripts/mutants.sh full` for baselines). See `factory/docs/MUTATION_TESTING.md`.

Per-PR sticky aggregate evidence: `./factory/scripts/proof_report.sh` +
`.github/workflows/proof-report.yml` (see `factory/docs/PROOF_REPORT.md`).

## Explicit non-goals

- Do **not** run `npm`, `pnpm`, `yarn`, or Node for product verification.
- Do **not** start Python HMM / task-domain sidecars.
- Do **not** require live provider API keys for CI or local smoke.
- Legacy ping-pong (`skills/ping-pong-verify`, `.cursor/skills/verify-solum`)
  is retired; use this skill only.
