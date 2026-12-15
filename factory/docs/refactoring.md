# Self-directed refactoring policy

The factory **foreman** periodically decides whether a focused,
behavior-preserving refactor is due. Humans do not have to request it.

| Artifact | Path |
|---|---|
| Foreman policy | `factory/workers/foreman/worker.md` → **Refactoring policy** |
| Signals script | `factory/scripts/refactor_signals.sh` |
| Workflow | `.github/workflows/refactor-signals.yml` |
| Signals artifact | `refactor-signals.json` (workflow artifact name `refactor-signals`) |
| Factory wiring | `factory/factory.yaml` → `x-pstack.refactoringPolicy` |

## Decision loop

1. **Signals** — weekly (Monday 07:00 UTC) or manual `workflow_dispatch` runs
   `factory/scripts/refactor_signals.sh`. It writes a job summary and uploads
   `refactor-signals.json`. It **never** opens issues.
2. **Foreman judgment** — read the latest artifact (and open issues/PRs). Using
   churn, size/complexity, duplication, clippy debt, surviving mutants, bug
   hotspots, open verification findings, and `backend/`/`frontend/`/`factory/`
   boundary drift, decide whether a refactor is warranted.
3. **At most one open `refactor` issue** — if none is open and the answer is
   yes, file **one** focused GitHub issue labeled `refactor` with evidence,
   behavior-preserving scope, and acceptance criteria (all tests +
   TLA+/Lean/Kani/fuzz/mutation gates green; no weakened specs/tests/harnesses;
   public API behavior unchanged).
4. **Issue loop** — normal `frame → … → merge → handoff` pickup (prefer the
   pstack **refactoring** playbook).

## Guardrails

- No refactor while a **P0** bug is open.
- Stay within `diffBudgetLines` (default **400** net lines) from
  `x-pstack.refactoringPolicy`.
- Do not refactor paths touched by another **open PR**.
- Never weaken gates to land a refactor.
- **Empty-queue seed:** if the issue auto-resolver finds 0 eligible issues and
  upstream-sync has nothing to file, the foreman may file one refactor
  **outside** the once-a-day cadence — still at most one open `refactor` issue.
  See `factory/docs/QUEUE_SEED.md`.

## Manual signals run

```bash
# Local (skip clippy for a quick sample)
bash factory/scripts/refactor_signals.sh --skip-clippy --output /tmp/refactor-signals.json

# Full local (runs cargo clippy --workspace)
bash factory/scripts/refactor_signals.sh --output refactor-signals.json
```

Or: **Actions → Refactor signals → Run workflow**.

## Related

- Mutation reports: `factory/docs/MUTATION_TESTING.md`
- Verify recipe: `factory/skills/router-verify/SKILL.md`
- Refactoring playbook: `factory/skills/pstack/poteto-mode/playbooks/refactoring.md`
