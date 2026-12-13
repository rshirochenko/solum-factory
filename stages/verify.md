# Verify

Prove the change against the running system. Follow
`skills/pstack/principle-prove-it-works`.

Canonical factory recipe (always in-tree): `skills/ping-pong-verify`
(`factory.yaml` → `x-pstack.verifySkill`). When this checkout includes Cursor
project skills, prefer the richer `.cursor/skills/verify-solum/` path
(`x-pstack.verifySkillCursor`) and still keep ping-pong HTTP evidence.

## Minimum proof for ping-pong work

1. Start the Rust backend and confirm `GET /healthz` returns `status: ok`.
2. Exercise `GET /api/ping` and/or `POST /api/ping` and confirm a structured `pong` payload.
3. For frontend changes, run the Vite app with proxying and send a ping from the UI path (or an equivalent proxied HTTP call through the frontend origin).
4. Capture command output and response bodies as evidence. Keep proof artifacts after teardown.
5. Run package checks for touched surfaces (`cargo test`, `npm run build`).

## Failure handling

If verification fails, report the failing command, observed result, and the smallest implement fix required.
Do not claim success from unit tests alone when the frame/architect plan required an end-to-end path.
"Inconclusive" or wrong-surface is not a pass.
