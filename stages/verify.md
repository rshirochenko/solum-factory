# Verify

Prove the change against the running system. Follow
`skills/pstack/principle-prove-it-works`.

Canonical factory recipe (always in-tree): `skills/router-verify`
(`factory.yaml` → `x-pstack.verifySkill`). Always run
`python3 scripts/validate_factory.py` when factory files may have changed.
While the ping-pong starter remains, `.cursor/skills/verify-solum/`
(`x-pstack.verifySkillCursor`) and `skills/ping-pong-verify` still count for
starter-path HTTP evidence.

## Minimum proof

1. `python3 scripts/validate_factory.py` when factory/Open Factory Spec files changed.
2. Rust checks for touched crates (`cargo test`, and workspace commands when available).
3. For transitional ping-pong changes: start the Rust backend, confirm `/healthz` and `/api/ping`, and exercise the UI/proxy path when frontend changed.
4. Capture command output and response bodies as evidence. Keep proof artifacts after teardown.
5. Do not require Node/`npm` for router verification paths.

## Failure handling

If verification fails, report the failing command, observed result, and the smallest implement fix required.
Do not claim success from unit tests alone when the frame/architect plan required an end-to-end path.
"Inconclusive" or wrong-surface is not a pass.
