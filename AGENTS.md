# AGENTS

`solum-factory` is an Open Factory Spec + pstack repository with a Rust/React ping-pong starter app.

## Required tooling

1. Install pstack in Cursor: `/add-plugin pstack`
2. Use `/poteto-mode` for non-trivial work
3. Model defaults live in `.cursor/rules/pstack-models.mdc`
4. Factory definition lives in `factory.yaml` (`schemaVersion: "0.1"`)

## App layout

- `backend/` — Axum + Tokio HTTP API (`/healthz`, `/api/ping`)
- `frontend/` — Vite + React + TypeScript + Tailwind UI with `/api` proxy to `:8080`

## Verification

- Backend: `cd backend && cargo test`
- Frontend: `cd frontend && npm run build`
- End-to-end recipe: `.cursor/skills/verify-solum/`

## Factory / pstack coherence

Blueprint stages (`triage → implement → review → verify → handoff`) mirror pstack playbooks. Shared bridge notes live in `skills/pstack-workflow/`. Keep both sides updated together when workflow changes.
