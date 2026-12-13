# Triage

Assess the incoming ask for `solum-factory` before any code changes.

## Goals

1. Restate the request as one concrete deliverable.
2. Identify affected surfaces: `backend/`, `frontend/`, Open Factory Spec files, or pstack rules/skills.
3. Decide whether the change is implementable now or should hand off as a question/clarification.
4. Write a verification plan that names the exact commands and user path that will prove success.

## pstack alignment

Use the same judgment as a `/poteto-mode` investigation or feature kickoff:

- Prefer evidence over assumption.
- Keep scope tight; do not invent adjacent work.
- Name the verification skill path `.cursor/skills/verify-solum/` when UI or API behavior changes.
