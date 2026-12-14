//! Generate NDJSON SSE lifecycle traces (`--features tla-trace`).

#![cfg(feature = "tla-trace")]

use bytes::Bytes;
use router_sse::PassthroughForwarder;

fn trace_path(name: &str) -> std::path::PathBuf {
    let out_dir =
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../target/tla-traces");
    std::fs::create_dir_all(&out_dir).ok();
    out_dir.join(name)
}

#[test]
fn trace_observe_then_disconnect() {
    let _guard = router_tla_trace::test_lock();
    let path = trace_path("sse_disconnect.ndjson");
    std::env::set_var("SOLUM_TLA_TRACE", &path);
    router_tla_trace::init_from_env();

    let mut f = PassthroughForwarder::new();
    let _ = f
        .observe(Bytes::from_static(
            b"data: {\"id\":\"c\",\"choices\":[{\"delta\":{\"content\":\"x\"}}],\"usage\":{\"prompt_tokens\":1,\"completion_tokens\":1}}\n\n",
        ))
        .unwrap();
    let _ = f
        .observe(Bytes::from_static(
            b"data: {\"choices\":[{\"delta\":{\"content\":\"y\"}}],\"usage\":{\"prompt_tokens\":1,\"completion_tokens\":2}}\n\n",
        ))
        .unwrap();
    f.tla_note_disconnect();

    std::env::remove_var("SOLUM_TLA_TRACE");
    let text = std::fs::read_to_string(&path).expect("read");
    assert!(text.contains("ObserveFrame"));
    assert!(text.contains("ClientDisconnect"));
    assert!(text.contains("\"ended\":true"));
    eprintln!("wrote {}", path.display());
}

#[test]
fn trace_observe_then_eof() {
    let _guard = router_tla_trace::test_lock();
    let path = trace_path("sse_eof.ndjson");
    std::env::set_var("SOLUM_TLA_TRACE", &path);
    router_tla_trace::init_from_env();

    let mut f = PassthroughForwarder::new();
    let _ = f
        .observe(Bytes::from_static(
            b"data: {\"usage\":{\"prompt_tokens\":1,\"completion_tokens\":1}}\n\n",
        ))
        .unwrap();
    let _ = f.finish().unwrap();

    std::env::remove_var("SOLUM_TLA_TRACE");
    let text = std::fs::read_to_string(&path).expect("read");
    assert!(text.contains("ObserveFrame"));
    assert!(text.contains("CleanEof"));
    eprintln!("wrote {}", path.display());
}
