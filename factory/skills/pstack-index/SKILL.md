---
name: pstack-index
description: >
  Structured catalog mapping every embedded pstack skill and principle-* leaf to
  Open Factory Spec blueprint stages, workers, and scorers in solum-factory.
---
# pstack index

Machine-readable inventory: [`catalog.yaml`](./catalog.yaml).

Skills are embedded under `factory/skills/pstack/` (Agent Skills `SKILL.md` format required by
[open-factory-spec](https://github.com/warpdotdev/open-factory-spec) §4). The blueprint
in `factory/factory.yaml` encodes poteto-mode flow; workers declare `x-pstack.skills` and
`x-pstack.role` for model routing.

## Flow → skills

| Stage | Primary pstack skills |
|---|---|
| frame | sharpen, in-your-own-words, poteto-mode |
| recall | recall |
| how | how, why |
| architect | architect + foundational/domain/boundary principles |
| implement* | poteto-mode playbooks, tdd/swarm/arena as selected |
| review | interrogate, blast-radius, no-comments |
| verify | principle-prove-it-works (+ router-verify, tla-verify) |
| learn | reflect, correct, encode-lessons-in-structure |
| merge | auto-merge + mergePolicy (squash; escalate only if blocked) |
| handoff | unslop, technical-writing |

## Model routing

See `factory/factory.yaml` → `x-pstack.roleModels` and `.cursor/rules/pstack-models.mdc`.

## How to use

1. Open `catalog.yaml` for the full principle and utility lists.
2. Load only the leaf `factory/skills/pstack/<id>/SKILL.md` files the current stage needs.
3. Keep factory stages/workers/scorers aligned when adding or renaming a pstack skill.
