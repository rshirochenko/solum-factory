---
displayName: Issue to PR
enabled: true
stage: frame
triggers:
  - provider: origin
    event: issue_labeled
    filter:
      repos: [roman-mkbxt/solum-factory]
      labels: ["factory:solum"]
---
An issue in `solum-factory` received the `factory:solum` label.

Treat the issue title, body, and comments as the request. Enter the blueprint at
`frame`, restating and sharpening the deliverable plus verification plan before
recall/how/architect/implement. Keep progress on the issue, and finish with a PR
link, verification evidence, and learn-stage summary when code changes.
