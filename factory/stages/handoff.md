# Handoff

Respond to the requester with a concise outcome. Prose through `factory/skills/pstack/unslop`
and `factory/skills/pstack/technical-writing`.

Include:

- what changed (or the direct answer if no change)
- pull request URL and **merge status** (squash-merged commit SHA, abandoned with
  blocker, or no PR when the path never implemented)
- verification commands and results
- durable learnings from the learn stage (or `none`)
- any residual risk or follow-up

Do **not** ask the requester to merge a green PR. Auto-merge happens in the `merge`
stage when policy preconditions hold. Only report a human decision when
`merge-blocked` ran (`retry` / `override-merge` / `abandon`).

If the path stopped at frame/recall/how because the ask was a question or out of scope, answer directly and stop.
