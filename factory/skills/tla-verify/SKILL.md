---
name: tla-verify
description: >
  Run and maintain TLA+/TLC formal checks and NDJSON trace validation for Weave
  Router concurrency hazards (failover commit, sticky session-pin races, SSE
  disconnect/usage). Use when editing covered Rust, factory/specs/tla/**, tla_check /
  tla_trace scripts, or the `tla-trace` cargo feature.
---

# TLA+ verify (Solum Weave Router)

Cold-start skill for agents. Model-check properties with TLC **and** check that
real Rust executions are behaviors of those models (trace validation). No Node /
Python runners. Read TLC counterexamples with the pstack `/statechart` skill
(by name only — copy none of its commands here).

## One command

```bash
./factory/scripts/tla_check.sh
```

Runs model configs, then `./factory/scripts/tla_trace.sh` (build with `--features tla-trace`,
generate NDJSON, validate each trace). Pins `tla2tools` v1.8.0 and
CommunityModules-deps `202612012002` (SHA256 in the scripts / `factory/factory.yaml`).

## Sync commit

Specs + instrumentation last confirmed at:

```
SYNC_COMMIT: 877cd3e9e5b85e370618f2453090d489f061a279
```

Move `SYNC_COMMIT` forward **only after** covered functions, emit sites, and
Trace modules still match, and `./factory/scripts/tla_check.sh` is green.

## Coverage table

| Spec dir | Model configs | Trace module | Rust + emit sites |
|---|---|---|---|
| `factory/specs/tla/failover/` | `Failover.cfg` pass · `_Buggy.cfg` fail | `FailoverTrace.tla` | `FailoverExecutor::execute` — `backend/crates/router-serving/src/failover/executor.rs` (`tla_failover_dispatch`); bug switch `SOLUM_TLA_TRACE_BUGGY` |
| `factory/specs/tla/session_pin/` | `SessionPin.cfg` pass (CAS) · `_Buggy.cfg` fail (LWW) · `_Fixed.cfg` pass | `SessionPinTrace.tla` | `TurnRouter::lookup_sticky_pin` — `turn/pin.rs` (`Load`/`Decide`/`Upsert`/`DeletePin`/`MarkIneligible`); `SessionPinStore::compare_and_swap` in `router-db` / `session_pin.rs` |
| `factory/specs/tla/sse_lifecycle/` | `SseLifecycle.cfg` pass (persist) · `_Buggy` / `_NoPersist` fail | `SseLifecycleTrace.tla` | `PassthroughForwarder::{observe,finish,note_disconnect,note_idle}` + `passthrough_with_persist` — `backend/crates/router-sse/src/forward/` |

Sink: `backend/crates/router-tla-trace` (feature `enabled`). Dependents enable via
`tla-trace` feature. Production builds without the feature compile emits away.

## Trace validation (model ↔ code)

1. Scenarios under `backend/crates/router-serving/tests/tla_trace_*.rs` and
   `backend/crates/router-sse/tests/tla_trace_sse.rs` write `target/tla-traces/*.ndjson`.
2. `*Trace.tla` loads the file with `ndJsonDeserialize(IOEnv.TRACE_PATH)` and
   constrains Spec `Next` (Calinescu/Kuppe/Merz). Partial fields are allowed.
3. `POSTCONDITION TraceAccepted` requires TLC’s diameter to cover every event.
4. `failover_buggy_commit.ndjson` **must be rejected** by `FailoverTrace.cfg`.

### Reading a trace-validation failure

1. Open the NDJSON; note the first `event` / `seq` that TLC could not extend.
2. Run `/statechart` on the TLC output.
3. Decide:
   - **Implementation bug** — every logged step is a real code step, but Spec
     forbids the successor (e.g. dispatch after commit). File `tla-finding`;
     do **not** loosen the Spec.
   - **Missing/incorrect instrumentation** — code took a Spec step that was not
     logged, logged the wrong `event` name, wrong atomicity (two Spec steps in
     one line or vice versa), or wrong field types. Fix emits / Trace mapping.
   - **Modeling error** — Spec action does not match code atomicity. Fix Spec
     (and model cfg), keep buggy cfg able to fail.

### Updating instrumentation when code changes

1. Keep one Spec action ↔ one emit at the same await/atomic boundary.
2. Use repo names (`Dispatch`, `Load`, `ObserveFrame`, …).
3. Regenerate traces; confirm good traces pass and the buggy commit trace fails.
4. Advance `SYNC_COMMIT`.

## Does my change touch covered code?

Paths in the table, `backend/crates/router-tla-trace/**`, `scripts/tla_*.sh`, or new
writers to the same state. Diff against `SYNC_COMMIT`, then run
`./factory/scripts/tla_check.sh` (models + traces).

## Real bug vs modeling error (unconstrained models)

Same as before for `*_Buggy.cfg` / finding configs. Known findings:

- [#41](https://github.com/rshirochenko/solum-factory/issues/41) —
  `session_pin/SessionPin_Buggy.cfg` — historical LWW lost updates / stale
  resurrection (**fixed** in code; buggy cfg kept as regression oracle).
- [#42](https://github.com/rshirochenko/solum-factory/issues/42) —
  `sse_lifecycle/SseLifecycle_NoPersist.cfg` — historical no-persist on
  passthrough end (**fixed** in code; NoPersist cfg kept as oracle).

A **trace** the real code produces that Spec rejects is also a finding.

## Related

- `factory/docs/TLA_VERIFICATION.md`
- `factory/factory.yaml` → `x-pstack.formalVerification`
- `/maintain-formal-verification-skill`
- `factory/skills/router-verify`
