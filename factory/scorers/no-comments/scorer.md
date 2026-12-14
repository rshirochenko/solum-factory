---
name: no-comments
description: Grades comment hygiene and preference for structural encodings over prose.
stages:
  - review
passingScore: 0.7
samplingRate: 50
labels:
  - value: clean
    score: 1.0
    description: No explanatory comment debt; invariants enforced in types/tests/lints.
  - value: noisy
    score: 0.3
    description: New comments explain what code should encode instead.
  - value: comment-driven
    score: 0.0
    description: Design or correctness depends on comments agents must re-read.
---
# No comments

Prefer types, tests, and lints over comments. Penalize new narrative comments that
restate the code or paper over unclear structure. Align with `factory/skills/pstack/no-comments`
and `principle-encode-lessons-in-structure`.
