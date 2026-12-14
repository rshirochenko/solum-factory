---
name: blast-radius
description: Grades whether review considered breakage beyond the touched diff.
stages:
  - review
passingScore: 0.7
samplingRate: 100
labels:
  - value: thorough
    score: 1.0
    description: Callers, contracts, proxy/CORS, configs, and factory assumptions checked.
  - value: local-only
    score: 0.4
    description: Review stayed inside the diff without checking dependents.
  - value: missed
    score: 0.0
    description: Obvious cross-surface risk ignored.
---
# Blast radius

Score whether the review asked what else could break: API consumers, Vite proxy,
CORS, health checks, scorers/automations, and docs that encode the old shape.
Apply `factory/skills/pstack/blast-radius`.
