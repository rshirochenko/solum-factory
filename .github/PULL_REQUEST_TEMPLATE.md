## Summary

<!-- What changed and why. -->

## Proof evidence

Verification evidence for this PR is produced by the **Proof report** check
(`.github/workflows/proof-report.yml`). It aggregates fragments from the existing
TLA+, Lean, Kani, fuzz, and cargo-mutants jobs (no second heavy re-run).

After CI settles, confirm:

- [ ] Sticky PR comment `<!-- solum-proof-report -->` updated in place
- [ ] Job summary on the **Proof report** check shows aggregate `pass`
- [ ] `proof-report` artifact uploaded (`REPORT.md` + `report.json` + hashes)
- [ ] No gate weakened (specs, proofs, harnesses, tests, thresholds unchanged unless intentional)

Local regenerate (after running the checkers with `PROOF_FRAGMENT_DIR` set):

```bash
PROOF_FRAGMENT_DIR=proof-fragments ./factory/scripts/tla_check.sh
PROOF_FRAGMENT_DIR=proof-fragments ./factory/scripts/lean_check.sh
PROOF_FRAGMENT_DIR=proof-fragments ./factory/scripts/kani.sh
PROOF_FRAGMENT_DIR=proof-fragments ./factory/scripts/fuzz.sh smoke
PROOF_FRAGMENT_DIR=proof-fragments ./factory/scripts/mutants.sh diff
PROOF_FRAGMENT_DIR=proof-fragments ./factory/scripts/proof_report.sh local
```

See `factory/docs/PROOF_REPORT.md`.

## Test plan

<!-- Commands / paths exercised. Prefer factory/skills/router-verify. -->
