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
`factory/skills/router-verify` against the PR head:

- `cargo fmt --check`
- `cargo clippy --workspace -- -D warnings`
- `cargo test --workspace`
- `./factory/scripts/smoke.sh`
- `python3 factory/scripts/validate_factory.py` when factory files changed

Retain evidence. On failure, report the failing command and the smallest fix; on
success, continue toward `learn` then `handoff` when the runtime follows
outgoing edges. Do not require Node/`npm` or live provider keys.
