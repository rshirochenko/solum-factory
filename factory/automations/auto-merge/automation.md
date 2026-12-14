---
displayName: Auto-merge labeled PR
enabled: true
stage: merge
triggers:
  - provider: github
    event: pull_request_labeled
    filter:
      repos: [rshirochenko/solum-factory]
      labels: ["factory:automerge"]
  - provider: github
    event: check_suite_completed
    filter:
      repos: [rshirochenko/solum-factory]
      labels: ["factory:automerge"]
---
A pull request is labeled `factory:automerge` (or its checks completed while that
label is present).

Enter the blueprint at `merge`. Squash-merge only when review + verify evidence
for the current head, required scorers, and clean checks all pass per
`x-pstack.mergePolicy`. Do not wait for a human in chat when green. Escalate via
`merge-blocked` only if a precondition fails or the forge rejects the merge.

Skip PRs labeled `canary` (planted-defect e2e drafts). Never squash-merge them
(`x-pstack.canary.neverMergeCanaryPrs`). Close/delete is owned by the canary
workflow, not auto-merge.

