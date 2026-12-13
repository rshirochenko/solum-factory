---
name: pstack-workflow
description: Map Open Factory Spec stages to pstack playbooks for solum-factory work.
---
# pstack workflow bridge

Use this skill when factory stages and Cursor pstack skills must stay aligned.

| Factory stage | pstack move |
|---|---|
| triage | `/poteto-mode` investigation or feature kickoff scoping |
| implement | feature / bug-fix / refactoring playbook |
| review | `/interrogate` |
| verify | `.cursor/skills/verify-solum/` |
| handoff | opening-a-pr playbook summary style |

Rules:

1. Install pstack with `/add-plugin pstack` when `/poteto-mode` is unavailable.
2. Read `.cursor/rules/pstack-models.mdc` for role model choices.
3. Do not skip verify for behavior-changing ping-pong work.
