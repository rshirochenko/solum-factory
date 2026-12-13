---
name: fix-root-causes
description: Grades whether fixes address the first wrong place, not symptom guards.
stages:
  - review
passingScore: 0.7
samplingRate: 100
labels:
  - value: root-cause
    score: 1.0
    description: Fix lands at the first divergence; guards only for legitimate states.
  - value: symptomatic
    score: 0.3
    description: Belt-and-suspenders or null-checks paper over the real bug.
  - value: unfounded
    score: 0.0
    description: Change lacks runtime evidence tying it to the failure.
---
# Fix root causes

Apply `principle-fix-root-causes` and `principle-attack-the-premise`.
Demand evidence that the shipped lines trace to the mechanism, not a hopeful guard.
