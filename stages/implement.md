# Implement

Implement only the triage deliverable in `roman-mkbxt/solum-factory`.

## Procedure

1. Read the relevant code and factory docs before editing.
2. Follow pstack feature/bug-fix discipline: model the data shape, keep the diff minimal, and avoid speculative refactors.
3. Update or add tests with the change.
4. Run local checks that match the touched surface:
   - Backend: `cd backend && cargo test`
   - Frontend: `cd frontend && npm run build`
   - Both when the change spans the ping-pong contract.
5. Open or update a pull request with command evidence in the body.

## Constraints

- Do not weaken verification recipes, tests, or typechecks to force a pass.
- Keep Open Factory Spec files schema-valid (`schemaVersion: "0.1"`).
- Preserve the Vite proxy contract: browser calls `/api/*` and `/healthz`, proxied to the Rust server on port `8080`.
