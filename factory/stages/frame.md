# Frame

Sharpen and scope the incoming ask for `solum-factory` before any code changes.
Apply pstack **sharpen** and **in-your-own-words**, grounded in the Principles index
under `factory/skills/pstack/` (especially laziness-protocol, never-block-on-the-human,
and prove-it-works for the verification plan).

## Goals

1. Restate the request as one concrete deliverable (or a direct answer if no change).
2. Say what a top professional would do here that the ask is missing; deepen, do not widen.
3. Identify affected surfaces: `backend/crates/`, Open Factory Spec files, docs, or pstack skills/rules.
4. Write a verification plan that names exact commands and the user path that proves success (`factory/skills/router-verify`).
5. Choose the next stage: `spec` (large port needing Gate), `recall`, `how`, `architect`, `implement`, or `handoff`.

## pstack skills

Read when relevant: `factory/skills/pstack/sharpen`, `factory/skills/pstack/in-your-own-words`,
`factory/skills/pstack/poteto-mode`, `factory/skills/pstack-index`.

## Constraints

- Prefer evidence over assumption.
- Keep scope tight; do not invent adjacent work.
- Name `factory/skills/router-verify` when HTTP, proxy, or admin `/ui` behavior changes.

## Canary / verification-escape intake

When the issue is labeled `verification-escape` or `canary-stale`, read
`factory/docs/CANARY.md`. Strengthen detection in code, tests, or harnesses;
never weaken gates. Ignore PRs labeled `canary`.

