---
name: verify-solum
description: >
  Retired ping-pong verify. Redirects to factory/skills/router-verify for the Weave
  Router Rust port (pure Rust; no Node frontend).
---
# verify-solum (retired)

The Vite/React ping-pong starter was removed. Use the canonical recipe:

→ **`factory/skills/router-verify`**

```bash
cargo fmt --check
cargo clippy --workspace -- -D warnings
cargo test --workspace
./factory/scripts/smoke.sh
python3 factory/scripts/validate_factory.py
```
