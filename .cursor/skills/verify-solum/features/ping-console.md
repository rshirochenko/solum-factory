# Ping console

The React console lets a user send a ping, inspect the latest pong, see round-trip latency, and review recent history.

## Sub-features

- `console-send` submits the message form
- `console-latest` shows reply, request id, latency, and echo
- `console-history` appends recent successful pings

## How to get to it (user POV)

- Open `http://127.0.0.1:5173`
- Enter an optional message
- Choose **Send ping**

## Driving it with verify-solum

Preconditions:

- Backend and frontend are healthy
- Browser or computer-use harness can open the Vite URL

- **Send.** Enter `ui-check` and choose **Send ping**. Latest pong shows `pong` and a latency in ms.
- **History.** Send a second ping. Recent history lists both messages with latencies.
- **Proof.** Capture the latest pong panel and history list, or use the proxy HTTP path as a stand-in when browser tooling is unavailable and note that UI rendering was not exercised.

## Gotchas

- Empty message is allowed; history stores `(empty)`.
- Failed requests show an error banner and must not invent history rows.
