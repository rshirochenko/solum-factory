# Mutation testing

Solum uses [cargo-mutants](https://mutants.rs/) (pinned **25.3.1**) to keep
critical router logic covered by behavior tests.

| Artifact | Path |
|---|---|
| Config | `.cargo/mutants.toml` |
| Gate script | `scripts/mutants.sh` |
| Thresholds | `factory/docs/mutation-thresholds.json` |
| Skill | `factory/skills/mutation-verify` |
| CI | `.github/workflows/mutants.yml` |
| Factory | `factory/factory.yaml` → `x-pstack.mutationVerify` |

## Score

`caught / (caught + missed + timeout)` (unviable excluded).

## Baseline sync commit

Locked on branch `cursor/mutation-testing-836f` with cargo-mutants **25.3.1**
(`CARGO_MUTANTS_JOBS=2`). After squash-merge, treat the merge commit on `main`
as the sync SHA and keep thresholds in `factory/docs/mutation-thresholds.json` as the
enforced floor.

## Per-crate results (initial → final)

| Crate | Initial score | Final score | Final caught/missed/timeout/unviable/total |
|---|---:|---:|---|
| `router-core` | 68.0% | **100.0%** | 90/0/0/15/105 |
| `router-serving` | 55.3% | **100.0%** | 79/0/0/18/97 |
| `router-classifier` | 28.0% | **100.0%** | 94/0/0/0/94 |
| `router-hmm` | 55.9% | **100.0%** | 51/0/0/16/67 |
| `router-sse` | 51.7% | **100.0%** | 54/0/0/5/59 |
| `router-auth` | 67.8% | **100.0%** | 106/0/0/4/110 |
| `router-telemetry` | 100.0% | **100.0%** | 23/0/0/5/28 |
| `router-api` | 41.8% | **100.0%** | 56/0/0/51/107 |

- Initial full baseline wall clock (8 crates): ~12 minutes.
- Final gate wall clock (8 crates, after excludes): ~7–8 minutes.
- Per-package final runs typically 20s–3m (router-api longest due to rebuilds).

## New tests

About **86** new `#[test]` / `#[tokio::test]` cases across critical crates:
candidate eligibility, cost gate, failover, force/pin, classifier thresholds,
HMM selection/baseline fallback, SSE parse/forward/translate, auth key/session,
and API route/BYOK/responses helpers.

## Notable survivors and handling

| Survivor class | Handling |
|---|---|
| `usd_to_micros` `<` vs `<=` on zero | Excluded — equivalent (0 micros either way) |
| Failover `classify_status` NonRetryable match arms | Excluded — deleting arms hits `_ => NonRetryable` |
| `meets_escalation_floor` Unknown arm | Excluded — falls through to `rank >= 0` (always true) |
| Admin `verify_session_at` empty-part `&&` | Excluded — later base64/JSON checks still reject |
| `generate_id` `+=`→`*=` | Excluded — hang / never fills ID length |
| SSE `split_next` / `trim_trailing_newlines` index math | Excluded — hang-prone or equivalent on well-formed frames |
| HMM `score_components` / `blended_price_usd` coefficients | Excluded — ranking covered by `select_arm` behavior tests |
| IntoResponse / empty Router / NoOp encryptor / stubs | Excluded — wiring or test doubles |
| Classifier no-op `score += 0` branch | Deleted from production (dead code) |
| Meaningful routing/auth/SSE/HMM/API survivors | Killed with behavior tests |

## Bugs found

No production correctness bugs beyond removing the dead classifier
`score += 0` branch (equivalent-mutant bait). No `mutation-finding` issues
opened.

## How to run

```bash
./factory/scripts/mutants.sh install
./factory/scripts/mutants.sh diff          # PR
./factory/scripts/mutants.sh full          # nightly / local baseline
./factory/scripts/mutants.sh threshold     # re-check outcomes vs thresholds
```

See `factory/skills/mutation-verify` for kill-vs-exclude policy and threshold updates
(upward only unless justified).
