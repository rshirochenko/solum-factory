# AGENTS

`solum-factory` is an Open Factory Spec + pstack repository targeting the Weave
Router Rust port (transitional Rust/React ping-pong starter still present).

## Required tooling

1. Install pstack in Cursor: `/add-plugin pstack` (optional for interactive `/` commands; factory embeds skills under `skills/pstack/`)
2. Use `/poteto-mode` or follow the factory blueprint for non-trivial work
3. Model defaults: `.cursor/rules/pstack-models.mdc` and `factory.yaml` → `x-pstack.roleModels` (`gpt-6.3-astra` planning / `gpt-6.2-sol` implementation)
4. Factory definition: `factory.yaml` (`schemaVersion: "0.1"`)

## App layout

- `backend/` — Axum + Tokio HTTP API (`/healthz`, `/api/ping`) — transitional until router workspace replaces it
- `frontend/` — Vite + React + TypeScript + Tailwind UI with `/api` proxy to `:8080` — transitional (Gate: no Node in product)

## Factory / pstack coherence

Blueprint stages encode Spec/Gate plus poteto-mode end-to-end:

`Spec → Gate → Breakdown → frame → recall → how → architect → implement|implement-swarm|implement-arena|implement-tdd → review → verify → learn → merge → handoff`

**Auto-merge:** after review + verify + required scorers + clean checks, the `merger` worker squash-merges per `factory.yaml` → `x-pstack.mergePolicy`. Do not wait for chat approval on a green PR. Escalate only via the `merge-blocked` gate when merge is blocked.

| Layer | Location |
|---|---|
| Flow + model routing + merge policy | `factory.yaml` (`blueprint`, `x-pstack`) |
| Stage prompts | `stages/*.md` |
| Workers + roles | `workers/*/worker.md` (includes `merger`) |
| Embedded pstack skills | `skills/pstack/**` |
| Skill catalog | `skills/pstack-index/catalog.yaml` |
| Quality gates | `scorers/*` (incl. `merge-readiness`) |
| Intake / auto-merge | `automations/*` |

## Verification

- Factory YAML: `python3 scripts/validate_factory.py` (kept; Python OK for this check only)
- Canonical recipe: `skills/router-verify`
- Backend (transitional): `cd backend && cargo test`
- Frontend (transitional): `cd frontend && npm run build`
- Ping-pong smoke while starter remains: `.cursor/skills/verify-solum/`
