# Planted-defect canary (`verification-escape` / `canary-stale`)

Solum measures whether verification gates actually catch regressions by planting
known defects daily and requiring **every expected gate to fail**. An escape
(an expected gate stays green) opens a `verification-escape` issue. A patch that
no longer applies opens a `canary-stale` issue. Weekly e2e opens a draft PR
labeled `canary`, proves checks block it, then closes the PR and deletes the
branch. **Never merge canary PRs.**

| Artifact | Path |
|---|---|
| Checker | `factory/scripts/canary.py` (stdlib Python) |
| Offline tests | `factory/scripts/test_canary.py` |
| Fixtures | `factory/scripts/fixtures/canary_*.json` |
| Seeds | `factory/canaries/<name>/{defect.patch, expect.yaml}` |
| Workflow | `.github/workflows/canary.yml` |
| Factory | `factory/factory.yaml` → `x-pstack.canary` |

## Seed canaries (8)

Rotates by UTC day-of-year (`day_index % seedCount`):

| Name | Defect class |
|---|---|
| `session-pin-lww-race` | Sticky session-pin LWW race (#41) |
| `sse-passthrough-no-persist` | SSE usage not persisted (#42 stand-in) |
| `utf8-fingerprint-panic` | Mid-codepoint API-token slice |
| `sse-over-trim` | SSE field over-trim |
| `budget-overspend` | Budget gate skip / wrapping cost |
| `failover-past-first-byte` | Failover after first committed byte |
| `hmm-alpha-oob` | HMM alpha outside `[0.05, 0.95]` |
| `classifier-confidence-oob` | Classifier confidence above 0.95 |

Allowed gate ids in `expect.yaml`: `cargo-test-proptest`, `fuzz-smoke`, `kani`,
`tla_trace`, `lean_diff`, `mutants`.

## Schedule

- **Daily plant:** `30 5 * * *` UTC — apply one canary on an ephemeral checkout,
  run expected gates, report pass/escape/stale + time-to-detect.
- **Weekly e2e:** `0 9 * * 1` UTC — draft PR `canary/<name>-YYYYMMDD` labeled
  `canary`, wait for checks to fail, close + delete branch.
- **Manual:** Actions → **canary** → Run workflow (`daily` or `e2e`).
- **Push:** changes to canary scripts/fixtures/seeds/workflow run **offline
  unit tests only** (no live plant on push).

## Safety

- `revert_patched_files` restores **only** paths listed in the patch
  (`diff --git a/X b/Y` → `Y` via `git checkout -- <paths>`).
- Never wipe the worktree (no clean; no checkout of `.`).
- Never push planted defects to `main`.
- Issue loop / auto-merge / pr-review **skip** PRs labeled `canary`
  (`neverMergeCanaryPrs: true`).

## Issue policy

| Outcome | Exit | Issue |
|---|---|---|
| All expected gates fail | `0` | none (healthy) |
| Expected gate stayed green | `2` | open/update `verification-escape` (dedupe by canary name) |
| `defect.patch` does not apply | `3` | open/update `canary-stale` (dedupe by canary name) |
| Runner error | `1` | fail the job |

Filed issues carry `factory:solum`, `factory:router`, and `factory-practice` so
`factory/automations/issue-to-pr` can pick them up. Strengthen detection in code,
tests, or harnesses — **never** weaken specs, theorems, or gates.

## Local commands

```bash
# Offline fixtures (no network / no cargo gates)
python3 -m unittest factory/scripts/test_canary.py -v

# Verify all 8 seeds still apply on current tree
python3 factory/scripts/canary.py --check-apply

# Select today's canary (or override)
python3 factory/scripts/canary.py --dry-run-select
python3 factory/scripts/canary.py --name utf8-fingerprint-panic --skip-gates kani
```

## Related

- Verification recipe: `factory/skills/router-verify`
- Zero Node gate: `factory/scripts/check_no_node.sh`
- Factory validation: `python3 factory/scripts/validate_factory.py`
