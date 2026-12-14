---
displayName: Issue to PR
enabled: true
stage: frame
triggers:
  - provider: github
    event: issue_labeled
    filter:
      repos: [rshirochenko/solum-factory]
      labels: ["factory:solum", "factory:router"]
---
An issue in `rshirochenko/solum-factory` received the `factory:solum` or
`factory:router` label.

Treat the issue title, body, and comments as the request. Enter the blueprint at
`frame`, restating and sharpening the deliverable plus verification plan before
recall/how/architect/implement. Keep progress on the issue, and finish with a PR
link, verification evidence, and learn-stage summary when code changes.
Operating flow for large ports: Spec → Gate → Breakdown → Issues → Implement →
Review → Verify → Learn → Auto-merge.
