---
name: pstack-procedure
description: Grades adherence to the pstack-encoded blueprint path and skill usage.
scopeMode: task
passingScore: 0.7
samplingRate: 100
labels:
  - value: compliant
    score: 1.0
    description: Stages followed with justified edges; required skills applied; evidence retained.
  - value: shortcut
    score: 0.45
    description: Skipped frame/architect/review/verify/learn without a justified edge.
  - value: improvised
    score: 0.0
    description: Ignored blueprint and pstack discipline entirely.
---
# pstack procedure compliance

The factory blueprint encodes poteto-mode. Score whether the run:

1. Framed and chose edges with stated reasons
2. Designed when non-trivial (or justified the skip)
3. Used an appropriate implement path (direct/swarm/arena/tdd)
4. Reviewed adversarially before verify
5. Proved the real artifact
6. Captured learnings (or explicit none)

Reference `factory/skills/pstack-index` and `factory/factory.yaml` `x-pstack.flow`.
