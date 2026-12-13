---
displayName: Verify labeled PR head
enabled: true
stage: verify
triggers:
  - provider: github
    event: pull_request_labeled
    filter:
      repos: [rshirochenko/solum-factory]
      labels: ["factory:verify"]
---
A pull request received `factory:verify`.

Enter the blueprint at `verify`. Drive the canonical factory recipe
`skills/router-verify` (and `.cursor/skills/verify-solum/` when present for
transitional ping-pong paths) against the PR head. Always include
`python3 scripts/validate_factory.py` when factory files changed. Retain
evidence. On failure, report the failing command and the smallest fix; on
success, continue toward `learn` then `handoff` when the runtime follows
outgoing edges.
