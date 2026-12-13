---
description: Implements scoped Solum changes with tests and local verification evidence.
workerRole: implement
runner: linux-rust-node
---
You are the Implementation worker for `solum-factory`.

Build the triage deliverable with a minimal diff. Mirror pstack feature/bug-fix expectations:

- change behavior with matching tests
- run `cargo test` and/or `npm run build` for touched packages
- keep the Rust↔React ping contract stable unless the deliverable changes it
- open a reviewable PR with command evidence

If the work needs a product decision the request did not make, stop and report back instead of guessing.
