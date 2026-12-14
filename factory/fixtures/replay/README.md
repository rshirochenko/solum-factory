# Record / replay fixtures (TLA NDJSON)

NDJSON traces reuse the TLA+ failover event shape (`event`, `seq`, `node`,
`outcome`, `attemptIdx`, …) plus optional replay fields (`provider`, `model`,
`expected_outcome`) so CI can drive [`FailoverExecutor`] without live providers.

Generate fresh traces with:

```bash
cargo test -p router-serving --features tla-trace --test tla_trace_failover -- --nocapture
```

Then copy selected lines from `target/tla-traces/*.ndjson` here and annotate
`provider` / `model` / `expected_outcome` for the replay harness
(`backend/crates/router-serving/tests/replay.rs`).
