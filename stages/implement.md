# Implement

Implement only the framed/architected deliverable in `roman-mkbxt/solum-factory`.
Match the ask to a poteto-mode playbook under `skills/pstack/poteto-mode/playbooks/`
(feature, bug-fix, refactoring, perf-issue, hillclimb, …).

## Procedure

1. Read the relevant code and factory docs before editing.
2. Follow pstack feature/bug-fix discipline: model the data shape, keep the diff minimal, avoid speculative refactors (`principle-laziness-protocol`, `principle-subtract-before-you-add`).
3. Update or add tests that assert observable behavior (`principle-test-behavior-not-implementation`).
4. Run local checks that match the touched surface:
   - Backend: `cd backend && cargo test`
   - Frontend: `cd frontend && npm run build`
   - Both when the change spans the ping-pong contract.
5. Open or update a pull request with command evidence in the body (`technical-writing`, opening-a-pr playbook).

## Constraints

- Do not weaken verification recipes, tests, or typechecks to force a pass.
- Keep Open Factory Spec files schema-valid (`schemaVersion: "0.1"`).
- Preserve the Vite proxy contract: browser calls `/api/*` and `/healthz`, proxied to the Rust server on port `8080`.
- Sequence work into verifiable units (`principle-sequence-verifiable-units`).
