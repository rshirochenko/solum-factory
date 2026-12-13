use serde_json::{json, Map, Value};
use std::collections::BTreeSet;

const MAX_DEPTH: usize = 10;
const MAX_PROPERTIES: usize = 1000;
const OPTIONAL_NOTE: &str = "(Optional; pass null to omit.)";

const BAIL_KEYWORDS: &[&str] = &[
    "oneOf",
    "allOf",
    "not",
    "if",
    "then",
    "else",
    "patternProperties",
    "$ref",
    "dependentSchemas",
    "unevaluatedProperties",
    "unevaluatedItems",
    "prefixItems",
];

const DROP_KEYWORDS: &[&str] = &[
    "format",
    "pattern",
    "default",
    "examples",
    "minimum",
    "maximum",
    "exclusiveMinimum",
    "exclusiveMaximum",
    "multipleOf",
    "minLength",
    "maxLength",
    "minItems",
    "maxItems",
    "uniqueItems",
    "minProperties",
    "maxProperties",
    "propertyNames",
    "contains",
    "minContains",
    "maxContains",
    "dependentRequired",
];

/// Strictify an OpenAI function-parameters JSON schema.
///
/// Returns `None` when the schema cannot be expressed under OpenAI strict mode
/// (caller should fall back to non-strict emission).
pub fn strictify_openai_schema(schema: &Value) -> Option<Value> {
    let root = schema.as_object()?;
    if root.get("type").and_then(Value::as_str) != Some("object") {
        return None;
    }
    let mut prop_count = 0usize;
    let out = strictify_node(root, 0, &mut prop_count)?;
    Some(Value::Object(out))
}

/// Set `additionalProperties: false` on object nodes that declare properties,
/// leaving `allOf` branches open (sibling properties must remain writable).
pub fn close_openai_schema_objects(schema: &Value) -> Option<Value> {
    let root = schema.as_object()?;
    Some(Value::Object(close_node(root)))
}

fn close_node(node: &Map<String, Value>) -> Map<String, Value> {
    let mut closed = node.clone();
    let composed = ["allOf", "anyOf", "oneOf"]
        .iter()
        .any(|k| node.contains_key(*k));
    let has_properties = node.get("properties").and_then(Value::as_object).is_some();
    if schema_node_is_object(node) && has_properties && !composed {
        match node.get("additionalProperties") {
            Some(Value::Bool(false)) => {}
            Some(_) => {}
            None => {
                closed.insert("additionalProperties".into(), Value::Bool(false));
            }
        }
    }

    for keyword in [
        "properties",
        "items",
        "additionalProperties",
        "allOf",
        "anyOf",
        "oneOf",
        "not",
        "if",
        "then",
        "else",
    ] {
        let Some(value) = node.get(keyword) else {
            continue;
        };
        match value {
            Value::Object(nested) if keyword == "properties" => {
                let mut closed_props = Map::new();
                for (name, property) in nested {
                    if let Some(ps) = property.as_object() {
                        closed_props.insert(name.clone(), Value::Object(close_node(ps)));
                    } else {
                        closed_props.insert(name.clone(), property.clone());
                    }
                }
                closed.insert(keyword.into(), Value::Object(closed_props));
            }
            Value::Object(nested) => {
                closed.insert(keyword.into(), Value::Object(close_node(nested)));
            }
            Value::Array(items) => {
                let children: Vec<Value> = items
                    .iter()
                    .map(|item| match item.as_object() {
                        Some(child) if keyword == "allOf" => Value::Object(child.clone()),
                        Some(child) => Value::Object(close_node(child)),
                        None => item.clone(),
                    })
                    .collect();
                closed.insert(keyword.into(), Value::Array(children));
            }
            _ => {}
        }
    }
    closed
}

fn schema_node_is_object(node: &Map<String, Value>) -> bool {
    if node.get("type").and_then(Value::as_str) == Some("object") {
        return true;
    }
    if node.get("properties").and_then(Value::as_object).is_some() {
        return true;
    }
    if let Some(Value::Array(types)) = node.get("type") {
        return types.iter().any(|t| t.as_str() == Some("object"));
    }
    false
}

fn strictify_node(
    node: &Map<String, Value>,
    depth: usize,
    prop_count: &mut usize,
) -> Option<Map<String, Value>> {
    if depth > MAX_DEPTH {
        return None;
    }
    for kw in BAIL_KEYWORDS {
        if node.contains_key(*kw) {
            return None;
        }
    }
    if let Some(additional) = node.get("additionalProperties") {
        if additional != &Value::Bool(false) {
            return None;
        }
    }
    if let Some(Value::Array(types)) = node.get("type") {
        if types.iter().any(|t| t.as_str() == Some("object")) {
            return None;
        }
    }
    let properties = node.get("properties").and_then(Value::as_object);
    let has_properties = properties.is_some();
    if !schema_has_strict_type(node) && !has_properties {
        return None;
    }
    if node.get("type").and_then(Value::as_str) == Some("object")
        && properties.map(|p| p.is_empty()).unwrap_or(true)
        && node.get("additionalProperties") != Some(&Value::Bool(false))
    {
        return None;
    }

    let mut res = Map::new();
    let mut dropped_notes: Vec<String> = Vec::new();
    for (k, v) in node {
        if DROP_KEYWORDS.contains(&k.as_str()) {
            dropped_notes.push(format!("{k}: {}", compact_json_value(v)));
        } else {
            res.insert(k.clone(), v.clone());
        }
    }
    dropped_notes.sort();
    if !dropped_notes.is_empty() {
        let note = format!("({})", dropped_notes.join(", "));
        match res.get("description").and_then(Value::as_str) {
            Some(desc) if !desc.is_empty() => {
                res.insert(
                    "description".into(),
                    Value::String(format!("{desc} {note}")),
                );
            }
            _ => {
                res.insert("description".into(), Value::String(note));
            }
        }
    }

    if let Some(Value::Array(branches)) = res.get("anyOf").cloned() {
        let mut out_branches = Vec::with_capacity(branches.len());
        for branch in branches {
            let bm = branch.as_object()?;
            let sb = strictify_node(bm, depth + 1, prop_count)?;
            if !schema_has_strict_type(&sb) {
                return None;
            }
            out_branches.push(Value::Object(sb));
        }
        res.insert("anyOf".into(), Value::Array(out_branches));
    }

    if let Some(items) = res.get("items").cloned() {
        let im = items.as_object()?;
        let si = strictify_node(im, depth + 1, prop_count)?;
        if !schema_has_strict_type(&si) {
            return None;
        }
        res.insert("items".into(), Value::Object(si));
    } else if type_includes_array(res.get("type")) {
        return None;
    }

    let properties = res.get("properties").and_then(Value::as_object).cloned();
    let mut is_object = res.get("type").and_then(Value::as_str) == Some("object");
    if !is_object && properties.is_some() {
        is_object = true;
    }
    if !is_object {
        return Some(res);
    }

    res.insert("type".into(), Value::String("object".into()));
    res.insert("additionalProperties".into(), Value::Bool(false));

    let mut originally_required = BTreeSet::new();
    if let Some(Value::Array(req)) = res.get("required") {
        for r in req {
            if let Some(name) = r.as_str() {
                originally_required.insert(name.to_string());
            }
        }
    }

    let properties = properties.unwrap_or_default();
    let mut names: Vec<String> = properties.keys().cloned().collect();
    names.sort();
    let mut out_props = Map::new();
    for name in &names {
        *prop_count += 1;
        if *prop_count > MAX_PROPERTIES {
            return None;
        }
        let pm = properties.get(name)?.as_object()?;
        let mut sp = strictify_node(pm, depth + 1, prop_count)?;
        if !originally_required.contains(name) {
            sp = make_nullable(sp);
        }
        out_props.insert(name.clone(), Value::Object(sp));
    }
    let required: Vec<Value> = names.into_iter().map(Value::String).collect();
    res.insert("properties".into(), Value::Object(out_props));
    res.insert("required".into(), Value::Array(required));
    Some(res)
}

fn make_nullable(mut node: Map<String, Value>) -> Map<String, Value> {
    node = with_optional_note(node);
    match node.get("type").cloned() {
        Some(Value::String(t)) if t == "null" => node,
        Some(Value::String(t)) => {
            node.insert("type".into(), json!([t, "null"]));
            add_null_to_enum(&mut node);
            node
        }
        Some(Value::Array(mut types)) => {
            if !types.iter().any(|v| v.as_str() == Some("null")) {
                types.push(Value::String("null".into()));
                node.insert("type".into(), Value::Array(types));
            }
            add_null_to_enum(&mut node);
            node
        }
        _ => {
            if let Some(Value::Array(mut branches)) = node.get("anyOf").cloned() {
                branches.push(json!({ "type": "null" }));
                node.insert("anyOf".into(), Value::Array(branches));
                return node;
            }
            let mut branch = Map::new();
            branch.insert(
                "type".into(),
                json!(["string", "number", "boolean", "object", "array", "null"]),
            );
            branch.insert("additionalProperties".into(), Value::Bool(false));
            branch.insert("properties".into(), json!({}));
            branch.insert("required".into(), json!([]));
            branch.insert("items".into(), permissive_any_schema());
            for (k, v) in node {
                branch.insert(k, v);
            }
            let mut wrapped = Map::new();
            wrapped.insert(
                "anyOf".into(),
                Value::Array(vec![Value::Object(branch), json!({ "type": "null" })]),
            );
            wrapped
        }
    }
}

fn add_null_to_enum(node: &mut Map<String, Value>) {
    let Some(Value::Array(values)) = node.get("enum").cloned() else {
        return;
    };
    if values.iter().any(Value::is_null) {
        return;
    }
    let mut out = values;
    out.push(Value::Null);
    node.insert("enum".into(), Value::Array(out));
}

fn with_optional_note(mut node: Map<String, Value>) -> Map<String, Value> {
    let desc = node
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if desc.contains(OPTIONAL_NOTE) {
        return node;
    }
    if desc.is_empty() {
        node.insert("description".into(), Value::String(OPTIONAL_NOTE.into()));
    } else {
        node.insert(
            "description".into(),
            Value::String(format!("{desc} {OPTIONAL_NOTE}")),
        );
    }
    node
}

fn type_includes_array(t: Option<&Value>) -> bool {
    match t {
        Some(Value::String(s)) => s == "array",
        Some(Value::Array(items)) => items.iter().any(|e| e.as_str() == Some("array")),
        _ => false,
    }
}

fn permissive_any_schema() -> Value {
    json!({ "type": ["string", "number", "boolean", "null"] })
}

fn schema_has_strict_type(node: &Map<String, Value>) -> bool {
    node.contains_key("type") || node.contains_key("anyOf") || node.contains_key("enum")
}

fn compact_json_value(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn optional_becomes_nullable_and_required() {
        let schema = json!({
            "type": "object",
            "properties": {
                "file_path": { "type": "string" },
                "pages": { "type": "string" }
            },
            "required": ["file_path"]
        });
        let out = strictify_openai_schema(&schema).expect("strictify");
        assert_eq!(out["additionalProperties"], false);
        let required = out["required"].as_array().unwrap();
        assert!(required.iter().any(|v| v == "file_path"));
        assert!(required.iter().any(|v| v == "pages"));
        assert_eq!(out["properties"]["file_path"]["type"], "string");
        assert_eq!(
            out["properties"]["pages"]["type"],
            json!(["string", "null"])
        );
    }

    #[test]
    fn bails_on_oneof() {
        let schema = json!({
            "type": "object",
            "properties": {
                "x": { "oneOf": [{ "type": "string" }, { "type": "integer" }] }
            },
            "required": ["x"]
        });
        assert!(strictify_openai_schema(&schema).is_none());
    }
}
