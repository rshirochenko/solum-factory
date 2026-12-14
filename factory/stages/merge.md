# Merge (auto)

Squash-merge the verified PR without waiting for a human in chat when the
auto-merge policy in `factory/factory.yaml` → `x-pstack.mergePolicy` is satisfied.

## Preconditions (all required)

1. **Review passed** — `review` approved the head for verify (no open blockers).
2. **Verification passed** — `verify` retained real-artifact evidence for this head.
3. **Scorers pass** — every slug in `x-pstack.mergePolicy.requiredScorers` has a
   latest label score ≥ that scorer's `passingScore` (or an equivalent inline
   rubric pass against the same criteria when runtime scores are not yet attached).
4. **Checks clean** — required forge checks / CI for the PR head are green when
   `requireCleanChecks: true`.
5. **Mergeable** — PR is open, not draft, and the forge reports a squash-mergeable state.

## Procedure

1. Confirm the PR URL/number and expected head SHA from prior stages.
2. Mark the PR ready for review if it is still draft (do not wait on humans).
3. Re-read mergeability and check status for that exact head SHA.
4. If preconditions hold, squash-merge with `x-pstack.mergePolicy.strategy: squash`.
   Prefer a forge auto-merge / merge-when-green API when available; otherwise merge
   immediately once checks are already green.
5. Optionally delete the head branch when `deleteBranch: true`.
6. Record merge commit SHA and PR URL for handoff.

## Failure / escalation

Do **not** invent a chat approval for a green PR. Only open the `merge-blocked`
gate when a precondition fails or the forge rejects the merge. Then present the
blocker and wait for `retry`, `override-merge`, or `abandon`.

Never force-push. Never merge a different SHA than the verified head without a
fresh verify pass.

## Canary PRs

Never merge a PR labeled `canary`. Those are planted-defect e2e drafts owned by
`.github/workflows/canary.yml` (`x-pstack.canary.neverMergeCanaryPrs`). Close and
delete the branch via the canary workflow only.

