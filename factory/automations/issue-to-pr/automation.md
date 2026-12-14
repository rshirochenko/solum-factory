---
displayName: Issue to PR
enabled: true
stage: frame
triggers:
  - provider: github
    event: issue_labeled
    filter:
      repos: [rshirochenko/solum-factory]
      labels: ["factory:solum", "factory:router", "deps-refresh"]
---
An issue in `rshirochenko/solum-factory` received the `factory:solum`,
`factory:router`, or `deps-refresh` label.

Treat the issue title, body, and comments as the request. Enter the blueprint at
`frame`, restating and sharpening the deliverable plus verification plan before
recall/how/architect/implement. Keep progress on the issue, and finish with a PR
link, verification evidence, and learn-stage summary when code changes.
Operating flow for large ports: Spec → Gate → Breakdown → Issues → Implement →
Review → Verify → Learn → Auto-merge. For `deps-refresh`, apply the listed
upgrades without weakening gates (see `factory/docs/DEPS_REFRESH.md`).
