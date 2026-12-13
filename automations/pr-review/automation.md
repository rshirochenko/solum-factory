---
displayName: PR adversarial review
enabled: true
stage: review
triggers:
  - provider: origin
    event: pull_request_opened
    filter:
      repos: [roman-mkbxt/solum-factory]
  - provider: origin
    event: pull_request_synchronize
    filter:
      repos: [roman-mkbxt/solum-factory]
      labels: ["factory:solum"]
---
A pull request in `solum-factory` needs adversarial review.

Enter the blueprint at `review`. Apply `interrogate`, `blast-radius`, and
`no-comments`. Keep only proven blockers. If clean, say what `verify` must prove
next; if blocking, send findings back toward the matching implement path.
