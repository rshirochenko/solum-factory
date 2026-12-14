# Hermetic builds, fast loops, and agent evals

Solum keeps CI reproducible and fast without cutting verification coverage:
locked builds, pinned toolchains/tools, a two-build hash check, cargo-nextest
with caching and sharding, a CI time-budget gate, and a weekly structural eval
of factory agent rules / skills / prompts.

| Artifact | Path |
|---|---|
| Docs (this page) | `factory/docs/HERMETIC_BUILDS.md` |
| Time budgets | `factory/docs/ci-time-budget.json` |
| Repro check | `factory/scripts/repro_build.sh` |
| CI budget gate | `factory/scripts/ci_time_budget.sh` |
| Nextest config | `.config/nextest.toml` |
| Agent evals | `factory/scripts/agent_evals.py` + `factory/evals/` |
| Evals workflow | `.github/workflows/agent-evals.yml` |
| Factory | `factory/factory.yaml` → `x-pstack.hermeticBuilds` |

## Locked builds and pins

- Workspace builds/tests use **`--locked`** so `Cargo.lock` is never
  re-resolved in CI.
- `rust-toolchain.toml` pins an exact stable channel (not floating `stable`).
- Fuzz uses a dated nightly (`nightly-2026-11-26` via `FUZZ_NIGHTLY_TOOLCHAIN`).
- Tool versions (nextest, sccache, cargo-fuzz, scanners, …) are pinned in
  `x-pstack.hermeticBuilds.tools` and workflow `env` blocks. Bump them
  deliberately with this doc.

## Reproducible-build check

`./factory/scripts/repro_build.sh` builds `router-bin` twice into independent
target dirs with:

- `SOURCE_DATE_EPOCH` fixed
- `CARGO_INCREMENTAL=0`
- `RUSTFLAGS=--remap-path-prefix` for the checkout path

Then compares SHA-256 digests of the two binaries. A mismatch is a real
nondeterminism to fix in the build (or file a finding) — never ignore it to
go green.

CI job: **repro-build** in `.github/workflows/ci.yml`.

## nextest + caching + sharding

| Piece | How |
|---|---|
| Runner | `cargo nextest` (pinned), config in `.config/nextest.toml` |
| Dependency / target cache | `Swatinem/rust-cache@v2` with a shared key across build + shards |
| Compiler cache | `sccache` via `cargo-binstall` + `actions/cache` on `SCCACHE_DIR` (no Node install action) |
| Sharding | CI builds once (`nextest run --no-run --locked`), then runs `--partition hash:1/N` … `hash:N/N` in the same job |

Property tests (`proptest`) still ride along in the workspace nextest run.
Smoke and expanded suites keep their dedicated scripts (also `--locked`).

### Local

```bash
cargo binstall -y cargo-nextest@0.9.152
cargo nextest run --workspace --locked
# optional shard:
cargo nextest run --workspace --locked --partition hash:1/2
```

## Fuzz smoke wall-clock

PR fuzz smoke still runs **~60s per target** (coverage unchanged). CI sets
`FUZZ_SMOKE_PARALLEL=1` so targets run concurrently in one job (wall-clock ≈
slowest target + compile, not `6 × 60s`). Local `./factory/scripts/fuzz.sh smoke`
stays sequential unless `FUZZ_SMOKE_PARALLEL=1` is set.

## CI time-budget gate

`factory/docs/ci-time-budget.json` lists max minutes per named job.
`./factory/scripts/ci_time_budget.sh <job-name> <elapsed-secs>` exits non-zero
when a job exceeds its budget. Wired at the end of budgeted CI jobs so
regressions in loop speed fail loudly without dropping gates.

Budgets are ceilings with headroom for cold caches; tighten as warm-cache
baselines improve. Do **not** raise a budget to hide a coverage cut.

## Agent evals (rules / skills / prompts)

Structural eval suite (stdlib Python, no LLM, no Node):

```bash
python3 factory/scripts/agent_evals.py
python3 -m unittest factory/scripts/test_agent_evals.py -v
```

Checks include:

- Every factory skill `SKILL.md` has YAML frontmatter `name` + `description`
- Blueprint stages exist under `factory/stages/` and workers under `factory/workers/`
- `x-pstack.roleModels` / worker role map stay coherent
- Catalog stage skills resolve under `factory/skills/pstack/`
- Runtime/product paths must not instruct agents to use Node or Python sidecars
- `router-verify` and zero-Node / zero-Python runtime rules remain present

Schedule: **weekly** cron + `workflow_dispatch` (`.github/workflows/agent-evals.yml`).
Results land in the job summary and `agent-evals` artifact.

## Rules

- Pure Rust runtime (axum 0.8 / tokio / tower / reqwest / sqlx).
- Zero Node.js in product or CI toolchains (`check_no_node.sh`).
- Zero Python in runtime; factory scripts may use stdlib (+ PyYAML/jsonschema
  only for `validate_factory.py`).
- Never weaken specs, theorems, harnesses, tests, or gates to pass.
