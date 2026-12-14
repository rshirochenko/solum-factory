# TLA+ verification (learner notes)

Solum uses [TLA+](https://lamport.azurewebsites.net/tla/tla.html) and the TLC
model checker to explore **every interleaving** of a few small models of the
Weave Router. Unit tests pick scenarios; TLC picks orders you did not think of.

Run everything with:

```bash
./scripts/tla_check.sh
```

Java + Rust (pinned `tla2tools.jar` + CommunityModules-deps). No Node. Specs
live under `specs/tla/`. `tla_check.sh` also runs **trace validation**
(`tla_trace.sh`). Agent workflow: `skills/tla-verify/SKILL.md`. Read
counterexamples with the pstack `/statechart` skill.

## Why these three areas?

| Area | Why it matters to users |
|---|---|
| **Failover commit** | After the first response byte, switching providers corrupts the stream and can double-charge upstream. |
| **Session pin races** | Concurrent turns on the same session can lose sticky `turn_count` / TTL updates or resurrect an invalidated pin → wrong model next turn. |
| **SSE lifecycle** | Disconnect must cancel upstream; observed usage must be recorded once or session cost / billing lies. |

Budget/circuit-breaker ledgers and HMM selection were skipped: no shared
mutable runtime ledger yet, and HMM routing is per-request pure selection.

## Properties (one sentence each)

### Failover (`specs/tla/failover/`)

| Property | Harm prevented |
|---|---|
| `NoFailoverAfterCommit` | Mid-stream failover after `AttemptFailure.first_byte_committed` (garbled SSE / second upstream). |
| `AttemptsWithinBudget` | Unbounded retries past `FailoverPolicy.max_attempts`. |
| `EventuallyTerminates` | Executor that never settles on ok / exhausted / non-retryable / committed. |

`Failover_Buggy.cfg` sets `BuggyIgnoreCommit = TRUE` so TLC can show
`NoFailoverAfterCommit` fail.

### Session pin (`specs/tla/session_pin/`)

| Property | Harm prevented |
|---|---|
| `PinConsistentWhenStable` | Lost `turn_count` increments when two `lookup_sticky_pin` paths `get`→`touch`→`upsert` with last-write-wins. |
| `NoStaleResurrection` | After `delete` of an ineligible pin, a stale in-flight `upsert` brings the pin back. |
| `WorkersFinish` | Workers never finish their bounded sticky attempts (liveness on the CAS model). |

`SessionPin.cfg` / `_Buggy.cfg` model **today’s** LWW upsert and are
**expected to fail** (see findings). `SessionPin_Fixed.cfg` uses compare-and-swap
and must pass.

### SSE lifecycle (`specs/tla/sse_lifecycle/`)

| Property | Harm prevented |
|---|---|
| `DisconnectImpliesCancelled` | Client disconnect leaves upstream generating tokens (cost + privacy). |
| `AtMostOneRecord` | Duplicate `TelemetrySink::record` for one stream (double count). |
| `MustPersistFramed` | Framed stream ends with zero usage rows (under-charge / empty session cost). |
| `StreamEventuallyEnds` | Stream never reaches EOF, idle, or disconnect handling. |

`SseLifecycle_Buggy.cfg` leaves upstream open on disconnect.
`SseLifecycle_NoPersist.cfg` matches `passthrough_byte_stream` (no persist) and
is **expected to fail** `MustPersistFramed`.

## Bounds and assumptions

- Failover: ≤ 3 candidates, ≤ 3 attempts; outcomes are abstract labels, not full HTTP bodies.
- Session pin: 2 workers, 1 sticky attempt each; one logical `(session_key, role)`; cache is a single optional entry; clock advances at most a few ticks.
- SSE: ≤ 3 frames; usage is a counter, not OpenAI/Anthropic JSON shapes.
- Models omit multi-replica cache buses, Postgres isolation levels beyond LWW upsert, and provider wire protocols.

## What is NOT covered

- Live OpenAI/Anthropic APIs, auth, admin UI, Cloudflare worker.
- Concurrent credit/budget ledgers (not in self-hosted runtime yet).
- HMM arm selection internals (`router-hmm`) — deterministic per request.
- Upstream-sync watermark factory process.
- Full SSE JSON translate correctness (only lifecycle / cancel / record counts).

## Findings

TLC against models of **current** code (not weakened):

1. **Session pin LWW race** — `PinConsistentWhenStable` / `NoStaleResurrection`
   fail on `SessionPin.cfg`. Counterexample shape: two workers both `get` the
   same `turn_count`, both `touch`, both `upsert`; DB keeps a single increment;
   or one `delete`s while the other `upsert`s and the pin returns.
2. **Passthrough usage not persisted** — `MustPersistFramed` fails on
   `SseLifecycle_NoPersist.cfg`. `passthrough_byte_stream` observes frames but
   never records telemetry on disconnect/EOF (translate path finishes the
   translator, not a `TelemetrySink`).

GitHub issues with label `tla-finding` could not be opened from this agent
token (403). Track both findings in the PR that lands TLA verification and
file/label issues once a human or token with `issues: write` is available.

## Trace validation (closing the model↔code gap)

Model checking asks: “do all behaviors of the Spec look safe?” Trace validation
asks: “did **this** run of the Rust code stay inside the Spec?”

1. Build with `--features tla-trace` (zero cost when the feature is off).
2. Scenarios emit NDJSON lines (`event`, `seq`, `node`, Spec fields) via
   `crates/router-tla-trace` into `target/tla-traces/`.
3. `*Trace.tla` modules load the file with CommunityModules
   `ndJsonDeserialize(IOEnv.TRACE_PATH)` and constrain Spec actions so TLC
   only explores behaviors consistent with the log (Calinescu / Kuppe / Merz).
4. Success: `POSTCONDITION TraceAccepted` (diameter covers every event).
5. Deliberate fail: `failover_buggy_commit.ndjson` (from `SOLUM_TLA_TRACE_BUGGY=1`)
   is **rejected** by `FailoverTrace.cfg`.

| Trace | Expect |
|---|---|
| `failover_retry_ok.ndjson` | accept |
| `failover_committed.ndjson` | accept |
| `failover_buggy_commit.ndjson` | **reject** |
| `sse_disconnect.ndjson` / `sse_eof.ndjson` | accept |
| `session_pin_single.ndjson` / `session_pin_concurrent.ndjson` | accept |

If production code emits a trace the Spec rejects, that is a **finding** — fix
the code or (only with evidence) update the Spec; never silent weaken.
