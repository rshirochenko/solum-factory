---
name: subtract-before-add
description: Grades whether the change removed dead weight before adding surface area.
stages:
  - implement
  - implement-swarm
  - implement-arena
  - implement-tdd
passingScore: 0.7
samplingRate: 50
labels:
  - value: lean
    score: 1.0
    description: Diff is minimal; dead paths removed; no speculative abstractions.
  - value: additive
    score: 0.4
    description: Useful change buried in avoidable new layers or leftover code.
  - value: bloated
    score: 0.0
    description: Speculative refactors or frameworks added without necessity.
---
# Subtract before you add

Apply `principle-subtract-before-you-add` and `principle-laziness-protocol`.
Prefer deletion and the smallest change that solves the framed problem.
