---
name: pr-quality
description: Scores completed Solum factory tasks for evidence-backed delivery quality.
stages:
  - merge
  - handoff
passingScore: 0.7
samplingRate: 100
labels:
  - value: excellent
    score: 1.0
    description: Minimal correct diff, strong behavior tests, end-to-end proof, and honest residual risk.
  - value: acceptable
    score: 0.75
    description: Deliverable met with adequate tests and verification evidence.
  - value: needs-work
    score: 0.4
    description: Partial delivery, weak evidence, or unverified claims.
  - value: failed
    score: 0.0
    description: Incorrect, unscoped, or unverified outcome.
---
# PR quality rubric

Score the completed task, not the eloquence of the writeup.

Award **excellent** only when all are true:

- the change matches the framed/architected deliverable
- automated checks for touched packages passed
- end-to-end ping-pong proof exists when behavior changed (`principle-prove-it-works`)
- tests assert observable behavior (`principle-test-behavior-not-implementation`)
- residual risks and learn-stage outcomes are named honestly

Downgrade for speculative diffs, missing tests, verification skipped, skipped learnings when mistakes repeated, or factory/pstack docs left inconsistent with the code.
