# Review

Review the implementation as an adversarial teammate. Compose:

- `factory/skills/pstack/interrogate` — multi-model challenge; keep only proven findings
- `factory/skills/pstack/blast-radius` — what else could break beyond the diff
- `factory/skills/pstack/no-comments` — strip/encode comments; no comment-driven design
- Principles: `principle-minimize-reader-load`, `principle-fix-root-causes`,
  `principle-test-behavior-not-implementation`, `principle-boundary-discipline`

## Checklist

- Does the diff match the framed/architected deliverable and nothing else?
- Are tests covering changed behavior rather than implementation trivia?
- Do API field names stay camelCase in JSON (`requestId`, `serverTime`, `clientId`)?
- Would a regression in ping-pong latency display, history, proxying, CORS, or health checks slip through?
- Are factory/pstack docs and `factory/skills/pstack/**` references still accurate if behavior or layout changed?
- Blast radius: callers, configs, proxy, CORS, scorers/automations that assume old shapes?

## Output

Return either:

- blocking findings with reproduction or reasoning strong enough to require another implement pass, or
- an approve-to-verify decision listing what the verifier must prove.

Panel models (when the runtime can fan out): `x-pstack.roleModels["interrogate reviewers"]`.
