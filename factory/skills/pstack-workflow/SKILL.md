---
name: pstack-workflow
description: >
  Bridge Open Factory Spec blueprint stages to pstack poteto-mode playbooks and
  principles for solum-factory work.
---
# pstack workflow bridge

Use with `factory/skills/pstack-index` when factory stages and Cursor pstack skills must stay aligned.

| Factory stage | pstack move |
|---|---|
| frame | sharpen + poteto-mode kickoff / investigation scoping |
| recall | `/recall` |
| how | `/how` (and `/why` for rationale) |
| architect | `/architect` + foundational-thinking principles |
| implement | feature / bug-fix / refactoring playbook |
| implement-swarm | `/swarm` |
| implement-arena | `/arena` |
| implement-tdd | `/tdd` |
| review | `/interrogate` + `/blast-radius` + `/no-comments` |
| verify | `.cursor/skills/verify-solum/` + prove-it-works |
| learn | `/reflect` + `/correct` |
| merge | `skills/auto-merge` + `x-pstack.mergePolicy` (squash; no chat wait when green) |
| handoff | opening-a-pr playbook summary style + merge SHA |

## Rules

1. Prefer embedded copies under `factory/skills/pstack/` inside factory runs; install the Cursor plugin with `/add-plugin pstack` for interactive `/` commands.
2. Read `.cursor/rules/pstack-models.mdc` or `factory/factory.yaml` `x-pstack.roleModels` for role model choices.
3. Do not skip verify for behavior-changing ping-pong work.
4. Do not skip learn when the same class of mistake appeared twice in the run.
5. Do not ask a human to merge a green PR; `merge` squash-merges when policy passes and escalates only when blocked.
