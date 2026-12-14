---
name: auto-merge
description: >
  Squash-merge a verified Solum factory PR when review, verification, required
  scorers, and forge checks pass; escalate only when merge is blocked.
---
# Auto-merge

Read `factory/factory.yaml` → `x-pstack.mergePolicy` before acting.

## Policy defaults

- `strategy: squash`
- `requireCleanChecks: true`
- `requireScorersPass: true`
- `requiredScorers`: prove-it-works, pstack-procedure, pr-quality, merge-readiness
- `deleteBranch: true`
- `escalateOnBlock: true`

## Steps

1. Pin the PR and expected head SHA from verify/review outputs.
2. Confirm review approval and retained verification evidence for that SHA.
3. Confirm each required scorer is at/above `passingScore`.
4. Confirm required checks are green (or enable merge-when-green / auto-merge on the forge and exit only after it is armed or completed).
5. Squash-merge. Record the merge commit SHA.
6. Delete the head branch when configured.
7. If any step fails, open the stage gate—do not idle waiting for chat approval on an already-green PR.
