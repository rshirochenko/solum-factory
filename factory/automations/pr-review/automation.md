---
displayName: PR adversarial review
enabled: true
stage: review
triggers:
  - provider: github
    event: pull_request_opened
    filter:
      repos: [rshirochenko/solum-factory]
  - provider: github
    event: pull_request_synchronize
    filter:
      repos: [rshirochenko/solum-factory]
      labels: ["factory:solum", "factory:router"]
---
A pull request in `rshirochenko/solum-factory` needs adversarial review.

Enter the blueprint at `review`. Apply `interrogate`, `blast-radius`, and
`no-comments`. Keep only proven blockers. If clean, say what `verify` must prove
next; if blocking, send findings back toward the matching implement path.

Skip PRs labeled `canary` (ephemeral planted-defect e2e). Do not run adversarial
review or request changes that would merge the planted defect.

