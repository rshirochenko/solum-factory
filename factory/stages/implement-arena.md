# Implement (arena)

Run a multi-model bakeoff when multiple valid shapes exist. Follow `factory/skills/pstack/arena`.

## Procedure

1. Freeze the brief: goal, constraints, success criteria, contested dimensions.
2. Spawn arena runners per `x-pstack.roleModels["arena runners"]` (Fable, Opus, Gemini seats).
3. Cross-judge with a vendor other than the parent, using `arena cross-judge pool` order.
4. Graft the strongest patches onto the winning base. Do not average mediocre arms.
5. Run package checks and open/update the PR with the judge rationale.

## Constraints

Same constraints as `stages/implement.md`. Laziness Protocol does not skip arena when shapes genuinely compete.
