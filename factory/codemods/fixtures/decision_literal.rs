//! Fixture for `router-codemod wrap-ids` (after --write migration).
//! Not compiled into the product workspace.

fn sample() -> () {
    let _ = Decision {
        provider: "openai".to_string().into(),
        model: "gpt-4.1-mini".to_string().into(),
        effort: String::new(),
        reason: "fixture".into(),
        metadata: None,
    };
}

// Minimal stand-in so syn can parse the literal without importing router-core.
struct Decision {
    provider: String,
    model: String,
    effort: String,
    reason: String,
    metadata: Option<()>,
}
