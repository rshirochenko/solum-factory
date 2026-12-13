---
name: merge-readiness
description: Grades whether a Solum PR head is ready for policy-driven squash auto-merge.
stages:
  - merge
passingScore: 0.7
samplingRate: 100
labels:
  - value: mergeable
    score: 1.0
    description: Review + verify evidence present; checks clean; squash merge completed or correctly armed.
  - value: blocked
    score: 0.3
    description: Preconditions failed and the merge-blocked gate was used appropriately.
  - value: unsafe
    score: 0.0
    description: Merged without verify/scorer/check evidence, or waited on chat for an already-green PR.
---
# Merge readiness

Award **mergeable** when the merger followed `x-pstack.mergePolicy`: squash strategy,
required scorers at/above passingScore, clean checks, verified head SHA, and no
unnecessary human wait.

Award **blocked** when escalation was correct.

Award **unsafe** for merging an unverified head, skipping required scorers/checks,
or asking chat to approve a green auto-merge.
