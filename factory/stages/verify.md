# Verify

Prove the change against the running system. Follow
`factory/skills/pstack/principle-prove-it-works`.

Canonical factory recipe (always in-tree): `factory/skills/router-verify`
(`factory/factory.yaml` → `x-pstack.verifySkill`).

## Minimum proof

1. `cargo fmt --check`
2. `cargo clippy --workspace -- -D warnings` (and `./factory/scripts/static_analysis.sh` for Clippy+ast-grep+DAG+machete)
3. `cargo test --workspace`
4. `./factory/scripts/smoke.sh` (wiremock; no live provider keys)
5. `python3 factory/scripts/validate_factory.py` when factory/Open Factory Spec files changed
6. Capture command output as evidence. Keep proof artifacts after teardown.
7. Do not require Node/`npm` or Python HMM sidecars.

## Failure handling

If verification fails, report the failing command, observed result, and the smallest implement fix required.
Do not claim success from unit tests alone when the frame/architect plan required an end-to-end path.
"Inconclusive" or wrong-surface is not a pass.
