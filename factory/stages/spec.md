# Spec

Produce or refresh a durable specification under `factory/docs/specs/` for a large port
or multi-issue program. Planning model: `gpt-6.3-astra` (architect worker).

Follow `factory/skills/pstack/architect`, `factory/skills/pstack/technical-writing`, and
`principle-foundational-thinking` / `principle-model-the-domain`.

## Procedure

1. Inventory the source system and Solum constraints (HTTP, DB, zero Node, zero Python router runtime, keep `factory/scripts/validate_factory.py`).
2. Write or update `factory/docs/specs/<topic>.md` with executive verdict, architecture, factory pipeline notes, issue breakdown sketch, verification plan, risks, and open Gate decisions.
3. Prefer deepening one coherent Spec over adjacent docs.
4. Do not file GitHub issues in this stage — that is `breakdown` after Gate approve.
5. Do not implement product code here.

## Output

Return the Spec path, summary of locked vs open decisions, and readiness for the
`gate` human-approval stage.
