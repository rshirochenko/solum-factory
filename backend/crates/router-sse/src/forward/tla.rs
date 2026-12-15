//! TLA+ SSE lifecycle conformance hooks (`tla-trace` feature).

#[inline(always)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn tla_sse_event(
    event: &str,
    upstream: &str,
    client: &str,
    usage: u64,
    terminal_seen: bool,
    framed: bool,
    records: u64,
    ended: bool,
    end_reason: &str,
) {
    #[cfg(feature = "tla-trace")]
    {
        use serde_json::json;
        router_tla_trace::emit(
            event,
            "sse",
            router_tla_trace::fields_from(&[
                ("upstream", json!(upstream)),
                ("client", json!(client)),
                ("usage", json!(usage)),
                ("terminalSeen", json!(terminal_seen)),
                ("framed", json!(framed)),
                ("records", json!(records)),
                ("ended", json!(ended)),
                ("endReason", json!(end_reason)),
            ]),
        );
    }
    #[cfg(not(feature = "tla-trace"))]
    {
        let _ = (
            event,
            upstream,
            client,
            usage,
            terminal_seen,
            framed,
            records,
            ended,
            end_reason,
        );
    }
}

#[inline(always)]
pub(crate) fn tla_sse_end(
    reason: &str,
    usage: u64,
    terminal_seen: bool,
    framed: bool,
    records: u64,
) {
    let (event, upstream, client) = match reason {
        "disconnect" => ("ClientDisconnect", "cancelled", "disconnected"),
        "idle" => ("IdleTimeout", "cancelled", "connected"),
        _ => ("CleanEof", "eof", "connected"),
    };
    // PersistTelemetry=TRUE: records is 1 when usage must be sunk (issue #42).
    tla_sse_event(
        event,
        upstream,
        client,
        usage,
        terminal_seen,
        framed,
        records,
        true,
        reason,
    );
}
