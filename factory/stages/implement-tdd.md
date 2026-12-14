# Implement (TDD)

Failing-test-first cadence. Follow `factory/skills/pstack/tdd` and
`principle-sequence-verifiable-units` / `principle-test-behavior-not-implementation`.

## Procedure

1. Name the observable behavior under test before writing production code.
2. Land the failing test (or failing repro) in git history first.
3. Implement the smallest fix that turns the failure green.
4. Refactor only after green, without changing behavior.
5. Keep the failing-then-passing evidence in the PR body.

## Constraints

Same constraints as `stages/implement.md`. Skip TDD only when the architect path did not select it.
