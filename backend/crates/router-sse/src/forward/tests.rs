use std::time::Duration;

use bytes::Bytes;
use futures_util::stream;
use futures_util::StreamExt;

use crate::error::SseError;

use super::*;

#[test]
fn extracts_openai_usage_and_ttft() {
    let mut f = PassthroughForwarder::new();
    let chunk = Bytes::from_static(
        b"data: {\"id\":\"c\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"x\"},\"finish_reason\":null}],\"usage\":{\"prompt_tokens\":9,\"completion_tokens\":2,\"total_tokens\":11}}\n\n",
    );
    let out = f.observe(chunk.clone()).unwrap();
    assert_eq!(out, chunk);
    assert!(f.telemetry().ttft.is_some());
    assert_eq!(
        f.telemetry().usage,
        Some(StreamUsage {
            input_tokens: 9,
            output_tokens: 2,
            cached_tokens: 0
        })
    );
}

#[test]
fn extracts_openai_usage_from_multiline_sse_data() {
    // Upstream #3214: usage JSON split across data: lines must still account.
    let mut f = PassthroughForwarder::new();
    let chunk = Bytes::from_static(
        b"data: {\ndata: \"usage\":{\"prompt_tokens\":100,\"completion_tokens\":30,\"prompt_tokens_details\":{\"cached_tokens\":80}}}\n\n",
    );
    let _ = f.observe(chunk).unwrap();
    assert_eq!(
        f.telemetry().usage,
        Some(StreamUsage {
            input_tokens: 100,
            output_tokens: 30,
            cached_tokens: 80
        })
    );
}

#[test]
fn extracts_anthropic_usage_and_terminal() {
    let mut f = PassthroughForwarder::new();
    let _ = f
        .observe(Bytes::from_static(
            b"event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"input_tokens\":4,\"output_tokens\":5}}\n\n",
        ))
        .unwrap();
    let _ = f
        .observe(Bytes::from_static(
            b"event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
        ))
        .unwrap();
    assert!(f.telemetry().terminal_seen);
    assert_eq!(
        f.telemetry().usage,
        Some(StreamUsage {
            input_tokens: 4,
            output_tokens: 5,
            cached_tokens: 0
        })
    );
}

#[tokio::test]
async fn drop_mid_stream_does_not_panic() {
    let upstream = stream::iter(vec![
        Ok::<Bytes, String>(Bytes::from_static(b"data: {\"a\":1}\n\n")),
        Ok(Bytes::from_static(b"data: [DONE]\n\n")),
    ]);
    let mut s = Box::pin(passthrough_with_idle(upstream, Duration::from_secs(5)));
    let first = s.next().await.unwrap().unwrap();
    assert!(!first.is_empty());
    drop(s); // client disconnect
}

#[test]
fn finish_replays_trailing_done_and_marks_terminal() {
    let mut f = PassthroughForwarder::new();
    // Non-JSON / non-DONE trailing buffer must stay pending.
    let _ = f
        .observe(Bytes::from_static(b"data: still-streaming"))
        .unwrap();
    assert!(f.finish().unwrap().is_none());

    let mut f = PassthroughForwarder::new();
    let _ = f.observe(Bytes::from_static(b"data: [DONE]")).unwrap();
    let replayed = f.finish().unwrap().expect("trailing DONE");
    assert_eq!(replayed, Bytes::from_static(b"data: [DONE]\n\n"));
    assert!(f.telemetry().terminal_seen);
    assert!(f.telemetry().framed);
    let tel = f.into_telemetry();
    assert!(tel.terminal_seen);
}

#[test]
fn comment_only_frames_count_as_framed_not_terminal() {
    let mut f = PassthroughForwarder::new();
    let _ = f.observe(Bytes::from_static(b": keepalive\n\n")).unwrap();
    assert!(f.telemetry().framed);
    assert!(!f.telemetry().terminal_seen);
}

#[test]
fn usage_ignores_zero_token_anthropic_blocks() {
    let mut f = PassthroughForwarder::new();
    let _ = f
        .observe(Bytes::from_static(
            b"event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"m\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"x\",\"content\":[],\"usage\":{\"input_tokens\":0,\"output_tokens\":0}}}\n\n",
        ))
        .unwrap();
    assert!(f.telemetry().usage.is_none());

    let _ = f
        .observe(Bytes::from_static(
            b"event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"input_tokens\":0,\"output_tokens\":3}}\n\n",
        ))
        .unwrap();
    assert_eq!(
        f.telemetry().usage,
        Some(StreamUsage {
            input_tokens: 0,
            output_tokens: 3,
            cached_tokens: 0
        })
    );
}

#[test]
fn note_frame_marks_done_and_message_stop_terminal_only() {
    let mut f = PassthroughForwarder::new();
    let _ = f
        .observe(Bytes::from_static(
            b"data: {\"choices\":[{\"delta\":{\"content\":\"x\"}}]}\n\n",
        ))
        .unwrap();
    assert!(f.telemetry().framed);
    assert!(!f.telemetry().terminal_seen);

    let _ = f.observe(Bytes::from_static(b"data: [DONE]\n\n")).unwrap();
    assert!(f.telemetry().terminal_seen);

    let mut f2 = PassthroughForwarder::new();
    let _ = f2
        .observe(Bytes::from_static(b"data: {\"type\":\"message_stop\"}\n\n"))
        .unwrap();
    assert!(f2.telemetry().terminal_seen);
    assert!(f2.telemetry().framed);
}

#[test]
fn anthropic_top_level_usage_requires_nonzero_tokens() {
    let mut f = PassthroughForwarder::new();
    let _ = f
        .observe(Bytes::from_static(
            b"event: message_delta\ndata: {\"type\":\"message_delta\",\"usage\":{\"input_tokens\":0,\"output_tokens\":0}}\n\n",
        ))
        .unwrap();
    assert!(f.telemetry().usage.is_none());

    let _ = f
        .observe(Bytes::from_static(
            b"event: message_delta\ndata: {\"type\":\"message_delta\",\"usage\":{\"input_tokens\":2,\"output_tokens\":0}}\n\n",
        ))
        .unwrap();
    assert_eq!(
        f.telemetry().usage,
        Some(StreamUsage {
            input_tokens: 2,
            output_tokens: 0,
            cached_tokens: 0
        })
    );
}

#[test]
fn nested_message_usage_accepts_nonzero_input_or_output() {
    // Nested `message.usage` branch in extract_usage_from_json: either side of
    // `input > 0 || output > 0` must retain usage (catches ||→&& and >→<).
    let mut only_out = PassthroughForwarder::new();
    let _ = only_out
        .observe(Bytes::from_static(
            b"event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"m\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"x\",\"content\":[],\"usage\":{\"input_tokens\":0,\"output_tokens\":7}}}\n\n",
        ))
        .unwrap();
    assert_eq!(
        only_out.telemetry().usage,
        Some(StreamUsage {
            input_tokens: 0,
            output_tokens: 7,
            cached_tokens: 0
        })
    );

    let mut only_in = PassthroughForwarder::new();
    let _ = only_in
        .observe(Bytes::from_static(
            b"event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"m\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"x\",\"content\":[],\"usage\":{\"input_tokens\":5,\"output_tokens\":0}}}\n\n",
        ))
        .unwrap();
    assert_eq!(
        only_in.telemetry().usage,
        Some(StreamUsage {
            input_tokens: 5,
            output_tokens: 0,
            cached_tokens: 0
        })
    );
}

#[test]
fn stream_end_reason_as_str_labels() {
    assert_eq!(StreamEndReason::Eof.as_str(), "eof");
    assert_eq!(StreamEndReason::Disconnect.as_str(), "disconnect");
    assert_eq!(StreamEndReason::Idle.as_str(), "idle");
}

#[test]
fn note_idle_persists_when_framed() {
    let mut empty = PassthroughForwarder::new();
    empty.note_idle();
    assert!(empty.ended());
    assert_eq!(empty.records(), 0);

    let mut framed = PassthroughForwarder::new();
    let _ = framed
        .observe(Bytes::from_static(
            b"data: {\"usage\":{\"prompt_tokens\":1,\"completion_tokens\":1}}\n\n",
        ))
        .unwrap();
    framed.note_idle();
    assert_eq!(framed.records(), 1);
}

#[tokio::test]
async fn passthrough_with_persist_records_on_idle() {
    use std::sync::{Arc, Mutex};

    let seen = Arc::new(Mutex::new(None));
    let seen_c = Arc::clone(&seen);
    let upstream = stream::iter(vec![Ok::<Bytes, String>(Bytes::from_static(
        b"data: {\"usage\":{\"prompt_tokens\":2,\"completion_tokens\":1}}\n\n",
    ))])
    .chain(futures_util::stream::pending());
    let mut s = Box::pin(passthrough_with_persist(
        upstream,
        Duration::from_millis(30),
        move |reason, tel, records| {
            *seen_c.lock().unwrap() = Some((reason, tel.framed, records));
        },
    ));
    let _ = s.next().await.unwrap().unwrap();
    let idle = s.next().await.expect("idle error item");
    assert!(idle.is_err());
    drop(s);

    let guard = seen.lock().unwrap();
    let (reason, framed, records) = guard.as_ref().expect("on_end fired");
    assert_eq!(*reason, StreamEndReason::Idle);
    assert!(*framed);
    assert_eq!(*records, 1);
}

#[test]
fn finish_persists_exactly_once_even_without_usage_frame() {
    let mut f = PassthroughForwarder::new();
    let _ = f
        .observe(Bytes::from_static(
            b"data: {\"choices\":[{\"delta\":{\"content\":\"x\"}}]}\n\n",
        ))
        .unwrap();
    assert!(!f.ended());
    assert_eq!(f.records(), 0);
    let _ = f.finish().unwrap();
    assert!(f.ended());
    assert_eq!(f.records(), 1);
    assert!(f.should_persist());
    // Second finalize is a no-op (AtMostOneRecord).
    f.note_disconnect();
    assert_eq!(f.records(), 1);
}

#[test]
fn finish_marks_end_even_when_trailing_flush_fails() {
    let mut f = PassthroughForwarder::new();
    let _ = f
        .observe(Bytes::from_static(
            b"data: {\"usage\":{\"prompt_tokens\":1,\"completion_tokens\":1}}\n\n",
        ))
        .unwrap();
    // Incomplete UTF-8 trailing buffer makes parser.finish() error.
    let _ = f.observe(Bytes::from(vec![0x80])).unwrap();
    let err = f.finish().expect_err("trailing flush must fail");
    assert!(
        matches!(err, SseError::Parse(_)),
        "expected utf-8 parse error, got {err:?}"
    );
    assert!(f.ended());
    assert_eq!(
        f.records(),
        1,
        "framed stream must still persist on finish Err"
    );
}

#[test]
fn disconnect_persists_only_when_framed() {
    let mut empty = PassthroughForwarder::new();
    empty.note_disconnect();
    assert!(empty.ended());
    assert_eq!(empty.records(), 0);
    assert!(!empty.should_persist());

    let mut framed = PassthroughForwarder::new();
    let _ = framed
        .observe(Bytes::from_static(
            b"data: {\"usage\":{\"prompt_tokens\":1,\"completion_tokens\":2}}\n\n",
        ))
        .unwrap();
    framed.note_disconnect();
    assert_eq!(framed.records(), 1);
    assert_eq!(
        framed.telemetry().usage,
        Some(StreamUsage {
            input_tokens: 1,
            output_tokens: 2,
            cached_tokens: 0
        })
    );
}

#[tokio::test]
async fn passthrough_with_persist_records_on_eof() {
    use std::sync::{Arc, Mutex};

    let seen = Arc::new(Mutex::new(None));
    let seen_c = Arc::clone(&seen);
    let upstream = stream::iter(vec![Ok::<Bytes, String>(Bytes::from_static(
        b"data: {\"usage\":{\"prompt_tokens\":3,\"completion_tokens\":4}}\n\n",
    ))]);
    let mut s = Box::pin(passthrough_with_persist(
        upstream,
        Duration::from_secs(5),
        move |reason, tel, records| {
            *seen_c.lock().unwrap() = Some((reason, tel, records));
        },
    ));
    let chunk = s.next().await.unwrap().unwrap();
    assert!(!chunk.is_empty());
    assert!(s.next().await.is_none());
    drop(s);

    let guard = seen.lock().unwrap();
    let (reason, tel, records) = guard.as_ref().expect("on_end fired");
    assert_eq!(*reason, StreamEndReason::Eof);
    assert_eq!(*records, 1);
    assert_eq!(
        tel.usage,
        Some(StreamUsage {
            input_tokens: 3,
            output_tokens: 4,
            cached_tokens: 0
        })
    );
}

#[tokio::test]
async fn passthrough_with_persist_records_on_disconnect_when_framed() {
    use std::sync::{Arc, Mutex};

    let seen = Arc::new(Mutex::new(None));
    let seen_c = Arc::clone(&seen);
    let upstream = stream::iter(vec![
        Ok::<Bytes, String>(Bytes::from_static(
            b"data: {\"usage\":{\"prompt_tokens\":1,\"completion_tokens\":1}}\n\n",
        )),
        Ok(Bytes::from_static(b"data: [DONE]\n\n")),
    ]);
    let mut s = Box::pin(passthrough_with_persist(
        upstream,
        Duration::from_secs(5),
        move |reason, tel, records| {
            *seen_c.lock().unwrap() = Some((reason, tel.framed, records));
        },
    ));
    let _ = s.next().await.unwrap().unwrap();
    drop(s); // client disconnect mid-stream

    let guard = seen.lock().unwrap();
    let (reason, framed, records) = guard.as_ref().expect("on_end fired");
    assert_eq!(*reason, StreamEndReason::Disconnect);
    assert!(*framed);
    assert_eq!(*records, 1);
}
