# solum-factory

Brand-new Origin repository that combines three layers:

1. **pstack** — Cursor agent workflows for rigorous implementation and review
2. **open-factory-spec** — declarative software-factory definition (`factory.yaml` and friends)
3. **Ping-pong starter app** — Rust (Axum) backend + React/TypeScript/Tailwind frontend

Repository: `https://origin.cursor.com/git/roman-mkbxt/solum-factory.git`

## Layout

```text
solum-factory/
├── AGENTS.md                          # agent entrypoint
├── factory.yaml                       # Open Factory Spec root (v0.1)
├── stages/                            # blueprint stage prompts
├── workers/                           # foreman / implementer / reviewer / verifier
├── runners/linux-rust-node.yaml       # sandbox definition
├── skills/                            # factory-shared skills
├── scorers/pr-quality/                # LLM-as-judge rubric
├── automations/issue-to-pr/           # labeled-issue intake
├── .cursor/
│   ├── rules/pstack*.mdc              # always-on pstack wiring + model map
│   └── skills/verify-solum/           # project verification skill
├── backend/                           # Rust Axum API
└── frontend/                          # Vite + React + TS + Tailwind UI
```

## pstack setup

pstack is the Cursor plugin at [cursor/plugins/pstack](https://github.com/cursor/plugins/tree/main/pstack).

This repo is pre-wired so agents can use it out of the box after one plugin install:

| Piece | Purpose |
|---|---|
| `/add-plugin pstack` | Installs poteto-mode and the rest of the skill pack |
| `.cursor/rules/pstack.mdc` | Always-on rule: use pstack for non-trivial work |
| `.cursor/rules/pstack-models.mdc` | Repo-local role → model map (`large` / xhigh defaults) |
| `.cursor/skills/verify-solum/` | Project-local verification skill generated in the pstack style |
| `AGENTS.md` | Short agent onboarding |

Recommended day-to-day entrypoint: `/poteto-mode`.

## open-factory-spec onboarding

Factory tree follows [open-factory-spec](https://github.com/warpdotdev/open-factory-spec) `schemaVersion: "0.1"`:

- **Blueprint:** `triage → implement → review → verify → handoff`
- **Workers:** `foreman`, `implementer`, `reviewer`, `verifier`
- **Runner:** `linux-rust-node` (Rust + Node image assumptions)
- **Automation:** `issue-to-pr` enters the blueprint at `triage` on `factory:solum`
- **Scorer:** `pr-quality` grades handoff outcomes for evidence-backed delivery
- **Shared skills:** `pstack-workflow` and `ping-pong-verify` bridge factory stages to local Cursor practice

pstack and the factory are intentionally complementary:

- Open Factory Spec owns durable orchestration, runners, automations, and scoring
- pstack owns deep local agent playbooks, model routing, and project verification

## Ping-pong app

### Backend (`backend/`)

- Axum + Tokio HTTP server
- `GET /healthz` → health JSON
- `GET /api/ping` → structured `pong`
- `POST /api/ping` → structured `pong` with optional `message` / `clientId` echo
- CORS enabled for local UI work

### Frontend (`frontend/`)

- Vite + React + TypeScript + Tailwind CSS v4
- Send ping, show latest pong, latency, and recent history
- Dev proxy: `/api` and `/healthz` → `http://127.0.0.1:8080`

## Run locally

### Backend

```bash
cd backend
cargo run
# listens on :8080 (override with PORT)
```

### Frontend

```bash
cd frontend
npm install
npm run dev
# http://127.0.0.1:5173
```

## Test / verify

```bash
# backend unit/integration tests
cd backend && cargo test

# frontend typecheck + production build
cd frontend && npm run build

# end-to-end API smoke (backend must be running)
./.cursor/skills/verify-solum/scripts/smoke.sh
```

Full agent recipe: `.cursor/skills/verify-solum/SKILL.md`.

## Notes

- Draft Origin repos are created under a temporary name and published as `solum-factory`.
- Keep factory YAML/Markdown schema-valid when editing workers, scorers, or the blueprint.
- Prefer updating pstack rules/skills and Open Factory Spec stages together when the workflow changes.
