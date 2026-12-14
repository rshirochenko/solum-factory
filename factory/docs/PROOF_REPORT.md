# Proof report (learner notes)

Every PR gets a **reproducible verification report** that records what the
existing formal/fuzz/mutation gates proved on that head SHA — without re-running
the heavy jobs a second time.

## What it covers

| Gate | Evidence |
|---|---|
| **TLA+ / TLC** | Per-model states explored, distinct states, invariants/properties checked |
| **Lean 4** | Theorem count, zero `sorry`/`admit`, toolchain pin |
| **Kani** | Pass/fail per harness (package + name) |
| **Fuzz smoke** | Pass/fail per libFuzzer target (+ seconds) |
| **cargo-mutants (diff)** | Caught / missed / timeout per critical package touched by the diff |

Each section includes the **exact rerun command**, **commit SHA**, **tool
name/version** (and jar sha256 for TLC), and **artifact hashes** when present.

## Where it shows up

1. **Sticky PR comment** — body contains `<!-- solum-proof-report -->`; the
   Proof report job updates that comment in place (bash + `gh`, no Node).
2. **Job summary** — same markdown on the **Proof report** check.
3. **Artifact** — `proof-report` upload (`REPORT.md`, `report.json`,
   `hashes.json`, plus collected fragments).

## How it reuses work

Verification jobs already run in `.github/workflows/ci.yml` (TLA / Lean / Kani),
`fuzz.yml`, and `mutants.yml`. When `PROOF_FRAGMENT_DIR` is set they also write a
small JSON fragment (`tla.json`, …) and upload it as `proof-fragment-*`.

The **Proof report** workflow then:

1. Waits for those source checks to finish (does **not** wait on itself).
2. Downloads the fragments via `gh run download` (no re-execution of TLC/lake/Kani/fuzz/mutants).
   Lookup accepts **in_progress** sibling workflow runs: TLA/Lean/Kani upload
   `proof-fragment-*` while Rust (and other CI jobs) may still be running; a
   completed-only filter raced and left required fragments missing. Collect
   retries until `tla.json` / `lean.json` / `kani.json` are present.
3. Aggregates with `./factory/scripts/proof_report.sh generate`.
4. Posts/updates the sticky comment and fails the aggregate gate on any `fail`
   fragment (skipped path-filter gates are OK; missing required fragments fail).

## Local usage

```bash
export PROOF_FRAGMENT_DIR=proof-fragments
./factory/scripts/tla_check.sh
./factory/scripts/lean_check.sh
./factory/scripts/kani.sh
./factory/scripts/fuzz.sh smoke
./factory/scripts/mutants.sh diff
./factory/scripts/proof_report.sh local
# → proof-report/REPORT.md + report.json
```

## Factory wiring

- Script: `factory/scripts/proof_report.sh` (+ `factory/scripts/lib/proof_fragment.sh`)
- Workflow: `.github/workflows/proof-report.yml`
- PR template section: **Proof evidence** in `.github/PULL_REQUEST_TEMPLATE.md`
- `factory/factory.yaml` → `x-pstack.proofReport`
- `validate_factory.py` asserts the template section + workflow + x-pstack entry exist

## Hard rules

- Never weaken a spec, proof, harness, test, or threshold to make the report green.
- No Node / no third-party JS actions in the report path (`actions/*` + bash + `gh` only).
- Skipped (path-filter) is not a regression; **fail** or **missing required fragment** is.
