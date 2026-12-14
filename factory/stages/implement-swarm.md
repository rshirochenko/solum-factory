# Implement (swarm)

Fan out parallel workers for independent workstreams. Follow `factory/skills/pstack/swarm`
and `principle-guard-the-context-window` / `principle-separate-before-serializing-shared-state`.

## Procedure

1. Start from the architect throughput checkpoint. Only arms with disjoint files/services parallelize.
2. Serialize shared mutable state (or split the target first). Do not fan out writers to the same file/branch/key.
3. Spawn at most `x-pstack.implementParallelism` (11) arms on the swarm-workers model (`gpt-6.2-sol` per `x-pstack.roleModels`).
4. Drain arms, merge into one coherent diff, and run the same package checks as `stages/implement.md`.
5. Return one report: per-arm outcomes, merge decisions, PR/evidence.

## Constraints

Same constraints as `stages/implement.md`. Fresh arms by default; resume only when checkout/process state is costly to move.
