---
name: mutation-verify
description: >
  Run and interpret cargo-mutants for the Solum Weave Router. Use when changing
  routing, failover/retry, cost gates, classifier, HMM, SSE, or auth/key logic;
  when updating factory/docs/mutation-thresholds.json; or when a mutants CI job fails.
  Covers diff vs full modes, reading mutants.out, kill-vs-exclude decisions, and
  upward-only threshold policy. Zero Node; shell + Rust + jq only.
---
# Mutation verify

Project-local gate for **cargo-mutants** on critical router crates. Complements
`factory/skills/router-verify` (fmt/clippy/test/smoke/factory) with a mutation-score
floor so weak tests cannot silently regress.

## Covered packages (critical)

| Crate | Why |
|---|---|
| `router-core` | Candidate eligibility, catalog pricing, session pins |
| `router-serving` | Failover/retry, cost gate, turn force |
| `router-classifier` | Feature/heuristic classification |
| `router-hmm` | Within-pool scoring / stub strategy |
| `router-sse` | SSE parse + cross-provider translate |
| `router-auth` | API key / admin session checks |
| `router-telemetry` | Cost aggregation |
| `router-api` | HTTP route / proxy / responses wiring |

Config: `.cargo/mutants.toml`  
Thresholds: `factory/docs/mutation-thresholds.json`  
Report: `factory/docs/MUTATION_TESTING.md`  
Script: `scripts/mutants.sh`  
Pinned tool: **cargo-mutants 25.3.1** (`CARGO_MUTANTS_VERSION`)

## Sync commit SHA

After updating excludes, killer tests, or thresholds, record the git commit SHA
that produced the accepted full-run baseline in `factory/docs/MUTATION_TESTING.md`
(`Baseline sync commit`). CI artifacts and local `mutants.out/` are not the
source of truth — the doc + thresholds file are.

## Install

```bash
./factory/scripts/mutants.sh install
# or:
cargo binstall -y cargo-mutants@25.3.1
# or:
cargo install cargo-mutants --locked --version 25.3.1
```

## How to run

```bash
# PR / local: only mutants in the diff vs origin/main
./factory/scripts/mutants.sh diff
./factory/scripts/mutants.sh diff --base origin/main --head HEAD

# Nightly / baseline: every mutant in critical crates + threshold check
./factory/scripts/mutants.sh full
./factory/scripts/mutants.sh full --packages router-core,router-serving --output /tmp/mutants

# Re-score an existing outcomes.json
./factory/scripts/mutants.sh threshold --package router-core --outcomes path/to/outcomes.json
```

Environment knobs: `CARGO_MUTANTS_VERSION`, `CARGO_MUTANTS_JOBS`,
`MUTANTS_OUTPUT`, `MUTANTS_PACKAGES`, `MUTANTS_THRESHOLDS`,
`MUTANTS_DIFF_BASE`, `MUTANTS_DIFF_HEAD`.

## Reading `mutants.out`

Each package run writes `$OUT/<pkg>/mutants.out/`:

| File | Meaning |
|---|---|
| `outcomes.json` | Counts: `caught`, `missed`, `timeout`, `unviable`, `total_mutants` |
| `missed.txt` | Survivors (tests still green with the mutation) |
| `timeout.txt` | Mutants that hung past the test timeout |
| `caught.txt` | Killed mutants (optional interest) |
| `unviable.txt` | Mutants that failed to compile |

**Score** (enforced): `caught / (caught + missed + timeout)` — unviable excluded.

```bash
jq '{caught,missed,timeout,unviable,total_mutants}' \
  mutants.out/router-core/mutants.out/outcomes.json
```

## Kill vs exclude

For each meaningful survivor in critical logic:

1. **Kill** — add a test that asserts *observable behavior* (routing choice,
   retry eligibility, budget rejection, key accept/reject, SSE frame shape).
   Prefer public APIs. Do not assert private helpers or formatting.
2. **Exclude** — if the mutant is equivalent, logging-only, a trivial getter,
   hang-prone arithmetic, or not worth the test noise, add a targeted
   `exclude_globs` / `exclude_re` / `skip_calls` entry in `.cargo/mutants.toml`
   with a **one-line reason** in the comment above it.
3. **Bug** — if the survivor reveals wrong production behavior: fix if small
   and obviously correct (with test); otherwise open a GitHub issue labeled
   `mutation-finding`.

## Updating thresholds

- After a full run that improves the score, raise `min_score` / tighten
  `max_missed` in `factory/docs/mutation-thresholds.json`.
- **Only move thresholds upward** (stricter) unless a justified exclusion or
  intentional API change lands with a note in `factory/docs/MUTATION_TESTING.md`.
- Diff mode does not use scores — it fails on any new `missed` / `timeout` in
  touched critical package lines.

## CI

`.github/workflows/mutants.yml`:

- **pull_request** → `scripts/mutants.sh diff`
- **schedule (weekly)** / **workflow_dispatch full** → `scripts/mutants.sh full`,
  upload `mutants.out` artifact; on regression open/update an issue labeled
  `mutation-finding`

Stay clear of concurrent agent paths: `factory/specs/tla/`, `factory/skills/tla-verify`,
`fuzz/`, `factory/skills/fuzz-verify`. Expect conflicts only in shared CI/factory files
— rebase on `main` before merge.

## Factory registration

`factory/factory.yaml` → `x-pstack.mutationVerify` points at this skill, the script,
thresholds, and workflow. Keep it aligned when renaming paths.
