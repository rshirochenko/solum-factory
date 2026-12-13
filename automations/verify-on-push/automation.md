---
displayName: Verify labeled PR head
enabled: true
stage: verify
triggers:
  - provider: origin
    event: pull_request_labeled
    filter:
      repos: [roman-mkbxt/solum-factory]
      labels: ["factory:verify"]
---
A pull request received `factory:verify`.

Enter the blueprint at `verify`. Drive the canonical factory recipe
`skills/ping-pong-verify` (and `.cursor/skills/verify-solum/` when present)
against the PR head. Retain evidence. On failure, report the failing command
and the smallest fix; on success, continue toward `learn` then `handoff` when
the runtime follows outgoing edges.
