# Learn

Capture durable learnings before auto-merge. Compose `factory/skills/pstack/reflect` and
`factory/skills/pstack/correct`, grounded in `principle-encode-lessons-in-structure`.

## Procedure

1. Mine this run for corrections, skipped checks, skills that should have fired, and repeated mistakes.
2. Keep a finding only if it will still hold in six months and would change what a future agent does.
3. Prefer encodings in this order: architecture → types → lint/CI whose error names the fix → behavior test → docs/rules last.
4. Present Accepted (problem, proposal, destination), Rejected (reason), and Backlog.
5. Apply only durable, approved encodings to factory skills under `skills/` or project skills under `.cursor/skills/`. Never edit `plugins/cache/`.

## Output

A short learnings summary for handoff. Explicit `none` is valid when nothing durable was found.
