# Implement

Implement only the framed/architected deliverable in
`rshirochenko/solum-factory`. Match the ask to a poteto-mode playbook under
`factory/skills/pstack/poteto-mode/playbooks/` (feature, bug-fix, refactoring,
perf-issue, hillclimb, …). Implementation model: `gpt-6.2-sol`.

## Procedure

1. Read the relevant code and factory docs before editing.
2. Follow pstack feature/bug-fix discipline: model the data shape, keep the diff minimal, avoid speculative refactors (`principle-laziness-protocol`, `principle-subtract-before-you-add`).
3. Update or add tests that assert observable behavior (`principle-test-behavior-not-implementation`).
4. Run local checks that match the touched surface (see `factory/skills/router-verify`):
   - `cargo fmt --check`
   - `cargo clippy --workspace -- -D warnings`
   - `cargo test --workspace`
   - `./factory/scripts/smoke.sh` when HTTP / proxy / admin surfaces changed
   - Factory YAML: `python3 factory/scripts/validate_factory.py`
5. Open or update a pull request with command evidence in the body (`technical-writing`, opening-a-pr playbook).

## Constraints

- Do not weaken verification recipes, tests, or typechecks to force a pass.
- Keep Open Factory Spec files schema-valid (`schemaVersion: "0.1"`).
- Do not add Node.js to factory runners or CI; product direction is Rust-only admin UI.
- Sequence work into verifiable units (`principle-sequence-verifiable-units`).
