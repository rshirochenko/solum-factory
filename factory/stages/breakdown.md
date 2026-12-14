# Breakdown

File ordered GitHub issues from a Gate-approved Spec. Architect worker on
`gpt-6.3-astra`. Target forge: GitHub `rshirochenko/solum-factory`.

## Procedure

1. Read the Spec's issue breakdown section (template in
   `factory/docs/specs/weave-router-rust-port.md` §5 or the approved Spec's equivalent).
2. Create one issue per PR-sized unit, in dependency order.
3. Label each issue `factory:router` and `factory:solum` so `issue-to-pr` can pick them up.
4. Keep issue bodies scoped: deliverable, deps, acceptance criteria, verification commands.
5. Do not start implementation in this stage — pickup enters at `frame` via labels.

## Output

Return filed issue numbers/URLs, labels applied, and any sequencing notes for
handoff. Next pickup is Spec → Gate → Issues → Implement → Review → Verify →
Learn → Auto-merge via labeled issues.
