# AGENTS

`solum-factory` is an Open Factory Spec + pstack repository with a Rust/React ping-pong starter app.

## Required tooling

1. Install pstack in Cursor: `/add-plugin pstack` (optional for interactive `/` commands; factory embeds skills under `skills/pstack/`)
2. Use `/poteto-mode` or follow the factory blueprint for non-trivial work
3. Model defaults: `.cursor/rules/pstack-models.mdc` and `factory.yaml` → `x-pstack.roleModels`
4. Factory definition: `factory.yaml` (`schemaVersion: "0.1"`)

## App layout

- `backend/` — Axum + Tokio HTTP API (`/healthz`, `/api/ping`)
- `frontend/` — Vite + React + TypeScript + Tailwind UI with `/api` proxy to `:8080`

## Factory / pstack coherence

Blueprint stages encode poteto-mode end-to-end:

`frame → recall → how → architect → implement|implement-swarm|implement-arena|implement-tdd → review → verify → learn → handoff`

| Layer | Location |
|---|---|
| Flow + model routing | `factory.yaml` (`blueprint`, `x-pstack`) |
| Stage prompts | `stages/*.md` |
| Workers + roles | `workers/*/worker.md` |
| Embedded pstack skills | `skills/pstack/**` |
| Skill catalog | `skills/pstack-index/catalog.yaml` |
| Quality gates | `scorers/*` |
| Intake | `automations/*` |

## Verification

- Backend: `cd backend && cargo test`
- Frontend: `cd frontend && npm run build`
- End-to-end recipe: `.cursor/skills/verify-solum/`
- Factory YAML: `python3 scripts/validate_factory.py`
