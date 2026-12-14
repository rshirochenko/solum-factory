---
name: behavior-tests
description: Grades whether tests assert user-observable behavior, not internals.
stages:
  - implement
  - implement-swarm
  - implement-arena
  - implement-tdd
passingScore: 0.7
samplingRate: 100
labels:
  - value: behavioral
    score: 1.0
    description: Tests fail when user-visible behavior breaks and pass across refactors.
  - value: mixed
    score: 0.5
    description: Some behavior coverage mixed with brittle internal assertions.
  - value: implementation-coupled
    score: 0.0
    description: Tests lock internals or miss the changed behavior.
---
# Test behavior, not implementation

Apply `principle-test-behavior-not-implementation`. Reward tests that observe
API/UI contracts (`reply`, latency display, history, health). Penalize tests that
only assert private helpers, call order, or incidental structure.
