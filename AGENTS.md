# AGENTS

`solum-factory` is an Open Factory Spec + pstack repository for the Weave
Router Rust port (pure Rust Axum workspace + Postgres; **zero Node**, **zero
Python** in the router runtime).

## Required tooling

1. Install pstack in Cursor: `/add-plugin pstack` (optional for interactive `/` commands; factory embeds skills under `factory/skills/pstack/`)
2. Use `/poteto-mode` or follow the factory blueprint for non-trivial work
3. Model defaults: `.cursor/rules/pstack-models.mdc` and `factory/factory.yaml` → `x-pstack.roleModels` (`gpt-6.3-astra` planning / `gpt-6.2-sol` implementation)
4. Factory definition: `factory/factory.yaml` (`schemaVersion: "0.1"`)

## App layout

- `backend/crates/router-bin` — Axum HTTP binary (`/healthz`, `/validate`, `/v1/*`, `/ui`, `/admin/v1/*`)
- `backend/crates/router-*` — workspace libraries (api, auth, serving, providers, sse, ui, …)
- `frontend/` — plain HTML/CSS for `/ui` (embedded by `router-ui` via `include_str!`)
- `backend/db/migrations/` — squashed sqlx baseline (self-hosted P0–P3)
- `factory/scripts/validate_factory.py` — factory YAML/schema only (Python OK here)

## Factory / pstack coherence

Blueprint stages encode Spec/Gate plus poteto-mode end-to-end:

`Spec → Gate → Breakdown → frame → recall → how → architect → implement|implement-swarm|implement-arena|implement-tdd → review → verify → learn → merge → handoff`

**Auto-merge:** after review + verify + required scorers + clean checks, the `merger` worker squash-merges per `factory/factory.yaml` → `x-pstack.mergePolicy`. Do not wait for chat approval on a green PR. Escalate only via the `merge-blocked` gate when merge is blocked.

| Layer | Location |
|---|---|
| Flow + model routing + merge policy | `factory/factory.yaml` (`blueprint`, `x-pstack`) |
| Stage prompts | `factory/stages/*.md` |
| Workers + roles | `factory/workers/*/worker.md` (includes `merger`) |
| Embedded pstack skills | `factory/skills/pstack/**` |
| Skill catalog | `factory/skills/pstack-index/catalog.yaml` |
| Quality gates | `factory/scorers/*` (incl. `merge-readiness`) |
| Intake / auto-merge | `factory/automations/*` |

## Verification

Canonical recipe: `factory/skills/router-verify`

```bash
cargo fmt --check
cargo clippy --workspace --locked -- -D warnings
cargo nextest run --workspace --locked   # or: cargo test --workspace --locked
./factory/scripts/smoke.sh
./factory/scripts/expanded_tests.sh
python3 factory/scripts/validate_factory.py
./factory/scripts/repro_build.sh
python3 factory/scripts/agent_evals.py
cargo deny check advisories bans licenses sources
cargo audit
```

Hermetic / fast loops: `factory/docs/HERMETIC_BUILDS.md` (`x-pstack.hermeticBuilds`).

Per-PR sticky proof report (TLA / Lean / Kani / fuzz / mutants): `factory/docs/PROOF_REPORT.md`,
`.github/workflows/proof-report.yml`, `./factory/scripts/proof_report.sh`.

No `npm` / Node. No Python HMM sidecars. Smoke uses wiremock (no live provider keys).
Security: `deny.toml` + `.github/workflows/security.yml` (see `factory/docs/SECURITY_SCANNING.md`).
Canary: daily planted-defect check (see `factory/docs/CANARY.md`); never merge `canary` PRs.
Foreman scheduler: pinned `rshirochenko/foreman-cf` v0.2.0 schedule mirror for maintenance workflows (see `factory/docs/FOREMAN_CF.md`, `.github/workflows/deploy-foreman.yml`).
Empty-queue seed: when the issue auto-resolver finds 0 eligible issues, seed via
upstream-sync → foreman-refactor → promote severity=`error` log-error (cap =
`implementParallelism`); see `factory/docs/QUEUE_SEED.md`.
