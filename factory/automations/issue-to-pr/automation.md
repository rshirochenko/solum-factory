---
displayName: Issue to PR
enabled: true
stage: frame
triggers:
  - provider: github
    event: issue_labeled
    filter:
      repos: [rshirochenko/solum-factory]
      labels: ["factory:solum", "factory:router", "deps-refresh", "verification-escape", "canary-stale"]
---
An issue in `rshirochenko/solum-factory` received the `factory:solum`,
`factory:router`, `deps-refresh`, `verification-escape`, or `canary-stale` label.

Treat the issue title, body, and comments as the request. Enter the blueprint at
`frame`, restating and sharpening the deliverable plus verification plan before
recall/how/architect/implement. Keep progress on the issue, and finish with a PR
link, verification evidence, and learn-stage summary when code changes.
Operating flow for large ports: Spec → Gate → Breakdown → Issues → Implement →
Review → Verify → Learn → Auto-merge. For `deps-refresh`, apply the listed
upgrades without weakening gates (see `factory/docs/DEPS_REFRESH.md`).

For `verification-escape` / `canary-stale`, strengthen detection (tests, harnesses,
or code) per `factory/docs/CANARY.md` — never weaken gates. Skip any PR labeled
`canary` (planted-defect e2e; never merge).

