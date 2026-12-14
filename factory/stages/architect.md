# Architect

Design before code. Follow `factory/skills/pstack/architect` and principles
`principle-foundational-thinking`, `principle-model-the-domain`,
`principle-boundary-discipline`, `principle-type-system-discipline`,
`principle-subtract-before-you-add`, `principle-laziness-protocol`,
`principle-exhaust-the-design-space`, and
`principle-separate-before-serializing-shared-state`.

## Procedure

1. Trace every system the change touches.
2. Name the data shape and organizing structure before logic (state machine, typed model, table/registry, reducer, boundary).
3. Sketch two shapes when the design is non-trivial; pick the one where each piece of state has one owner and callers need to know least.
4. Write the throughput checkpoint as four items (use `n/a: <reason>` rather than dropping):
   - Blocking first steps
   - Independent workstreams
   - Shared mutable state
   - Smallest safe decomposition
5. Choose the implementation path:
   - `implement-arena` when multiple valid shapes should compete
   - `implement-swarm` when independent arms can fan out (cap at `x-pstack.implementParallelism` = 11)
   - `implement-tdd` when failing-test-first was requested or is cheap
   - `implement` otherwise

## Output

Return the chosen shape, boundaries, checkpoint, path, and success criteria for implementers.
Do not write production code in this stage unless a tiny spike is required to settle an experiment.
