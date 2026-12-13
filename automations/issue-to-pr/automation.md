---
displayName: Issue to PR
enabled: true
stage: triage
triggers:
  - provider: origin
    event: issue_labeled
    filter:
      repos: [roman-mkbxt/solum-factory]
      labels: ["factory:solum"]
---
An issue in `solum-factory` received the `factory:solum` label.

Treat the issue title, body, and comments as the request. Enter the blueprint at triage, restating the deliverable and verification plan before implementation. Keep progress on the issue, and finish with a PR link plus verification evidence when code changes.
