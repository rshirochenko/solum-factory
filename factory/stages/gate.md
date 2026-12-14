# Gate

Human approval of a Spec before Breakdown files implementation issues.
Foreman worker on `gpt-6.3-astra`. Pause via the `human-approval` gate until
Roman answers in Grok Bot / chat.

## Procedure

1. Present the Spec path and a short executive verdict.
2. List locked decisions and remaining open Gate questions.
3. Ask for one of: `approve`, `revise` (with concrete amendments), or `reject`.
4. Do not file issues or start implementation while waiting.

## Output vocabulary

- `approve` → continue to `breakdown`
- `revise` → return to `spec` with named amendments
- `reject` → `handoff` without filing issues
