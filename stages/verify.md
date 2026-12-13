# Verify

Prove the change against the running system. Follow
`skills/pstack/principle-prove-it-works`.

Canonical factory recipe (always in-tree): `skills/router-verify`
(`factory.yaml` → `x-pstack.verifySkill`).

## Minimum proof

1. `cargo fmt --check`
2. `cargo clippy --workspace -- -D warnings`
3. `cargo test --workspace`
4. `./scripts/smoke.sh` (wiremock; no live provider keys)
5. `python3 scripts/validate_factory.py` when factory/Open Factory Spec files changed
6. Capture command output as evidence. Keep proof artifacts after teardown.
7. Do not require Node/`npm` or Python HMM sidecars.

## Failure handling

If verification fails, report the failing command, observed result, and the smallest implement fix required.
Do not claim success from unit tests alone when the frame/architect plan required an end-to-end path.
"Inconclusive" or wrong-surface is not a pass.
