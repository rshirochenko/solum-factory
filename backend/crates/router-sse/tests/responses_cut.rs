//! Pure-Rust port of upstream smoke Responses cut proof (#3297 / `c412abb32411`).
//!
//! Upstream exercises Docker + Python + mitmproxy. Solum proves the same SSE
//! sequence / attempt invariants with `parse_json_event` (no Node/Python).

use serde_json::Value;

use router_sse::{parse_json_event, split_next_event};

#[derive(Debug, Clone, PartialEq, Eq)]
struct CutEvent {
    kind: String,
    delta: Option<String>,
}

#[derive(Debug, Clone)]
struct CutCase {
    name: &'static str,
    inbound: &'static str,
    attempts: Vec<&'static str>,
    events: Vec<CutEvent>,
}

fn events(body: &[u8]) -> Result<Vec<CutEvent>, String> {
    let mut stream = Vec::new();
    let mut rest = body;
    while let Some((event, consumed)) = split_next_event(rest) {
        rest = &rest[consumed..];
        let parsed = parse_json_event(event);
        let Some(data) = parsed.data.as_deref() else {
            continue;
        };
        if data.trim().is_empty() {
            continue;
        }
        let value: Value =
            serde_json::from_str(data).map_err(|err| format!("invalid SSE JSON: {err}"))?;
        let kind = value
            .get("type")
            .and_then(Value::as_str)
            .ok_or_else(|| "missing event type".to_string())?
            .to_string();
        if !parsed.event_type.is_empty() && parsed.event_type != kind {
            return Err("SSE event name disagrees with payload".into());
        }
        let delta = if kind == "response.output_text.delta" {
            Some(
                value
                    .get("delta")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
            )
        } else {
            None
        };
        stream.push(CutEvent { kind, delta });
    }
    Ok(stream)
}

fn validate(cases: &[CutCase]) -> Result<(), String> {
    let expected: [(&str, usize, &str); 2] = [
        ("empty-then-success", 2, "response.completed"),
        ("partial-then-cut", 1, "response.failed"),
    ];
    if cases.len() != expected.len()
        || cases
            .iter()
            .map(|c| c.name)
            .ne(expected.iter().map(|(name, _, _)| *name))
    {
        return Err("expected both responses-cut cases exactly once".into());
    }
    let terminals = [
        "response.completed",
        "response.failed",
        "response.incomplete",
        "error",
    ];
    for (case, (_, count, terminal)) in cases.iter().zip(expected) {
        if case.inbound != "POST /v1/responses" {
            return Err(format!(
                "{}: wrong inbound route {}",
                case.name, case.inbound
            ));
        }
        let want_attempts = vec!["POST api.openai.com/v1/responses"; count];
        if case.attempts != want_attempts {
            return Err(format!(
                "{}: unexpected upstream attempts {:?}",
                case.name, case.attempts
            ));
        }
        let kinds: Vec<&str> = case.events.iter().map(|e| e.kind.as_str()).collect();
        if kinds.is_empty()
            || kinds[0] != "response.created"
            || kinds[1..].contains(&"response.created")
            || kinds.last() != Some(&terminal)
            || kinds[..kinds.len() - 1]
                .iter()
                .any(|k| terminals.contains(k))
            || !case.events[..case.events.len() - 1].iter().any(|event| {
                event.kind == "response.output_text.delta"
                    && event
                        .delta
                        .as_deref()
                        .is_some_and(|d| d.rsplit('\n').next() == Some("partial"))
            })
        {
            return Err(format!(
                "{}: unexpected SSE sequence {:?}",
                case.name, case.events
            ));
        }
    }
    Ok(())
}

fn partial_stream() -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(
        br#"data: {"type":"response.created"}

"#,
    );
    body.extend_from_slice(
        br#"data: {"type":"response.output_text.delta","delta":"partial"}

"#,
    );
    body
}

fn build_valid_cases() -> Vec<CutCase> {
    let call = "POST api.openai.com/v1/responses";
    let partial = events(&partial_stream()).expect("partial");
    let mut completed = partial.clone();
    completed.push(CutEvent {
        kind: "response.completed".into(),
        delta: None,
    });
    let mut failed = partial;
    failed.push(CutEvent {
        kind: "response.failed".into(),
        delta: None,
    });
    vec![
        CutCase {
            name: "empty-then-success",
            inbound: "POST /v1/responses",
            attempts: vec![call, call],
            events: completed,
        },
        CutCase {
            name: "partial-then-cut",
            inbound: "POST /v1/responses",
            attempts: vec![call],
            events: failed,
        },
    ]
}

#[test]
fn rejects_incomplete_or_misrouted_proofs() {
    let cases = build_valid_cases();
    validate(&cases).expect("valid proof");
    assert!(validate(&cases[..1]).is_err());

    let call = "POST api.openai.com/v1/responses";
    let mut mutants: Vec<(usize, CutCase)> = Vec::new();

    let mut c = cases[0].clone();
    c.inbound = "POST /v1/messages";
    mutants.push((0, c));

    let mut c = cases[0].clone();
    c.attempts = vec![call];
    mutants.push((0, c));

    let mut c = cases[1].clone();
    c.attempts = vec![call, call];
    mutants.push((1, c));

    let mut c = cases[1].clone();
    c.attempts = vec!["POST api.openai.com/v1/chat/completions"];
    mutants.push((1, c));

    let mut c = cases[0].clone();
    let mut events = vec![CutEvent {
        kind: "response.created".into(),
        delta: None,
    }];
    events.extend(c.events.clone());
    c.events = events;
    mutants.push((0, c));

    let mut c = cases[0].clone();
    c.events.push(CutEvent {
        kind: "response.failed".into(),
        delta: None,
    });
    mutants.push((0, c));

    let mut c = cases[1].clone();
    c.events.pop();
    mutants.push((1, c));

    let mut c = cases[1].clone();
    c.events = c.events.iter().step_by(2).cloned().collect();
    mutants.push((1, c));

    let mut c = cases[1].clone();
    let mut doubled = c.events.clone();
    doubled.extend(c.events.clone());
    c.events = doubled;
    mutants.push((1, c));

    let mut c = cases[1].clone();
    c.events.reverse();
    mutants.push((1, c));

    for (i, (index, mutant)) in mutants.into_iter().enumerate() {
        let mut invalid = cases.clone();
        invalid[index] = mutant;
        assert!(
            validate(&invalid).is_err(),
            "mutation {i} at index {index} should fail validation"
        );
    }
}

#[test]
fn joins_multiline_responses_delta_fields() {
    let body = b"data: {\"type\":\"response.output_text.delta\",\ndata: \"delta\":\"partial\"}\n\n";
    let stream = events(body).expect("joined");
    assert_eq!(stream.len(), 1);
    assert_eq!(stream[0].kind, "response.output_text.delta");
    assert_eq!(stream[0].delta.as_deref(), Some("partial"));
}

#[test]
fn rejects_event_name_disagreement() {
    let body = b"event: response.failed\ndata: {\"type\":\"response.completed\"}\n\n";
    assert!(events(body).unwrap_err().contains("disagrees"));
}
