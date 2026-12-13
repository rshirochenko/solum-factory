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

Enter the blueprint at `verify`. Drive `.cursor/skills/verify-solum/` and
`skills/ping-pong-verify` against the PR head. Retain evidence. On failure,
report the failing command and the smallest fix; on success, continue toward
`learn` then `handoff` when the runtime follows outgoing edges.
