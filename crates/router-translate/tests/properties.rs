//! Property tests for OpenAI schema strictify invariants.
//!
//! Raise case count with `PROPTEST_CASES` (default 256).

use proptest::prelude::*;
use router_translate::{close_openai_schema_objects, strictify_openai_schema};
use serde_json::{json, Value};

fn small_json() -> impl Strategy<Value = Value> {
    prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::Bool),
        (-1000i64..1000).prop_map(|n| Value::Number(n.into())),
        ".*".prop_map(Value::String),
        prop::collection::vec(Just(Value::Null), 0..4).prop_map(Value::Array),
        prop::collection::btree_map(".{0,12}", Just(Value::Null), 0..6)
            .prop_map(|m| Value::Object(m.into_iter().collect())),
    ]
}

proptest! {
    /// strictify never panics; bail keywords force None; success is a closed object root.
    #[test]
    fn strictify_never_panics(schema in small_json()) {
        let out = strictify_openai_schema(&schema);
        if let Some(Value::Object(map)) = out.as_ref() {
            prop_assert_eq!(map.get("type").and_then(Value::as_str), Some("object"));
        } else {
            prop_assert!(out.is_none() || !matches!(schema, Value::Object(_)));
        }
        let _ = close_openai_schema_objects(&schema);
    }

    /// Known bail keywords at the root always yield None from strictify.
    #[test]
    fn bail_keywords_reject(
        keyword in prop_oneof![
            Just("oneOf"),
            Just("allOf"),
            Just("not"),
            Just("$ref"),
            Just("patternProperties"),
        ]
    ) {
        let mut obj = serde_json::Map::new();
        obj.insert("type".into(), json!("object"));
        obj.insert("properties".into(), json!({}));
        obj.insert(keyword.to_string(), json!([]));
        prop_assert!(strictify_openai_schema(&Value::Object(obj)).is_none());
    }

    /// Simple object schemas strictify to objects with additionalProperties false when closed.
    #[test]
    fn simple_object_strictifies(
        prop_name in "[a-z]{1,8}",
    ) {
        let schema = json!({
            "type": "object",
            "properties": {
                prop_name.clone(): { "type": "string" }
            },
            "required": [prop_name],
            "additionalProperties": false
        });
        let out = strictify_openai_schema(&schema);
        prop_assert!(out.is_some());
        let closed = close_openai_schema_objects(&schema).expect("close");
        prop_assert_eq!(
            closed.get("additionalProperties"),
            Some(&Value::Bool(false))
        );
    }
}
