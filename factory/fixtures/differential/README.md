# Differential fixtures vs weave-os/router

Recorded golden contracts for Solum's Rust port. Fixtures are **JSON only**
(no Node, no Go runtime in CI). Each file cites the upstream path that defined
the behavior when recorded.

| Fixture | Upstream anchor | Solum check |
|---|---|---|
| `failover_status_class.json` | weave-os/router failover / retryable status classes | `classify_status` |
| `route_response_required_fields.json` | Solum `/v1/route` + upstream decision headers | response field presence |
| `validate_response_shape.json` | `/validate` auth success body | field types |
| `sse_done_sentinel.json` | SSE `[DONE]` framing parity | encode/parse |

Update fixtures when intentionally changing the shared contract; never weaken a
gate to match a regression.
