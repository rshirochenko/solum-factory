---
name: contract-verify
description: >
  Run design-by-contract checks, the Z3 routing-config SMT gate, and review
  TLA-aligned state machines / Mermaid diagrams. Use when editing contract.rs,
  routing_smt.rs, failover/session/SSE machines, factory/docs/DESIGN_BY_CONTRACT.md,
  factory/docs/statecharts/, or factory.yaml designByContract.
---

# Contract / SMT / statechart verify (Solum)

Cold-start skill for agents. Complements Kani (bit-precise helpers), TLA+
(concurrency models), and Lean (unbounded proofs). No Node / Python runners.

## One command

```bash
./factory/scripts/smt_routing_check.sh
```

Also run (contracts reused as Kani function contracts):

```bash
./factory/scripts/kani.sh
cargo test -p router-core -p router-serving -p router-sse
./factory/scripts/tla_check.sh
```

## Sync commit

Contracts + SMT + machines last confirmed at:

```
SYNC_COMMIT: c3b30f3242e8cd0a7be637ef4247f8b5e03f044d
```

Move `SYNC_COMMIT` forward only after `./factory/scripts/smt_routing_check.sh`
and the related crate tests are green.

## Coverage

| Area | Artifact |
|---|---|
| DbC predicates | `router-core/src/contract.rs` |
| Routing SMT | `router-core/src/routing_smt.rs` + `smt_routing_check` bin |
| Failover FSM | `router-serving/src/failover_machine.rs` |
| Session-pin FSM | `router-core/src/session_pin_machine.rs` |
| SSE FSM | `router-sse/src/sse_machine.rs` |
| Mermaid | `factory/docs/statecharts/*.mmd` |

## Does my change touch covered code?

If you edit any path above, `scripts/smt_routing_check.sh`, this skill,
`factory/docs/DESIGN_BY_CONTRACT.md`, or `x-pstack.designByContract`, run the
one command. CI job `smt-routing` runs on main and on PRs that touch those paths.

## Real bug vs bad encoding

1. **Real bug** — catalog cannot serve a request class; fix catalog/filters,
   add a regression in `routing_smt` tests.
2. **Bad SMT encoding** — Rust check passes but Z3 disagrees; fix `emit_routing_smtlib`
   without weakening the property.
3. **Machine drift** — Rust transitions disagree with TLA; update both and
   re-run TLC / tla-trace.

Never weaken specs, harnesses, or gates to go green. File `kani-finding` /
`tla-finding` / `verification-escape` for out-of-scope findings.
