//! `$ref` / `$defs` inlining with per-tool and per-request expansion budgets.
//!
//! Mirrors weave-os/router `internal/translate/schema_inline.go` (`91ca3231ecfd`).

use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};
use thiserror::Error;

const MAX_INLINED_SCHEMA_NODES: usize = 10_000;
const MAX_INLINED_SCHEMA_BYTES: usize = 4 << 20;
const MAX_INLINED_REQUEST_SCHEMA_NODES: usize = 100_000;
const MAX_INLINED_REQUEST_SCHEMA_BYTES: usize = 8 << 20;

/// Tool schemas exceeded the `$ref` expansion budget.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("tool schemas exceed $ref expansion budget")]
pub struct SchemaInlineBudgetExceeded;

/// Gemini cannot represent the schema (including budget exhaustion on Gemini paths).
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("{0}")]
pub struct GeminiSchemaIncompatible(pub String);

impl GeminiSchemaIncompatible {
    fn budget() -> Self {
        Self("gemini schema is not representable: tool schemas exceed $ref expansion budget".into())
    }

    /// True when this error indicates `$ref` expansion budget exhaustion.
    pub fn is_budget(&self) -> bool {
        self.0.contains("tool schemas exceed $ref expansion budget")
    }
}

/// Shared expansion budget (per-tool, optionally linked to a per-request budget).
#[derive(Debug)]
pub struct SchemaInlineBudget {
    request: Option<Box<SchemaInlineBudget>>,
    /// Remaining node charges (public for focused budget tests).
    pub remaining_nodes: usize,
    remaining_bytes: usize,
}

impl SchemaInlineBudget {
    pub fn new_tool() -> Self {
        Self {
            request: None,
            remaining_nodes: MAX_INLINED_SCHEMA_NODES,
            remaining_bytes: MAX_INLINED_SCHEMA_BYTES,
        }
    }

    pub fn new_request() -> Self {
        Self {
            request: None,
            remaining_nodes: MAX_INLINED_REQUEST_SCHEMA_NODES,
            remaining_bytes: MAX_INLINED_REQUEST_SCHEMA_BYTES,
        }
    }

    pub fn for_tool(&mut self) -> SchemaInlineBudget {
        let mut tool = Self::new_tool();
        // Link by transferring a mutable view via remaining counters on `self`.
        // We avoid dual borrows by snapshotting request counters into the child
        // and writing back after the tool returns (see `merge_request_spend`).
        tool.request = Some(Box::new(SchemaInlineBudget {
            request: None,
            remaining_nodes: self.remaining_nodes,
            remaining_bytes: self.remaining_bytes,
        }));
        tool
    }

    pub fn merge_request_spend(&mut self, tool: &SchemaInlineBudget) {
        if let Some(req) = &tool.request {
            self.remaining_nodes = req.remaining_nodes;
            self.remaining_bytes = req.remaining_bytes;
        }
    }

    fn charge_string(&mut self, s: &str) -> bool {
        let mut n = s.len() + 3;
        for ch in s.chars() {
            match ch {
                '"' | '\\' | '\u{0008}' | '\u{000C}' | '\n' | '\r' | '\t' => n += 1,
                '\u{2028}' | '\u{2029}' => n += 3,
                '<' | '>' | '&' => n += 5,
                c if (c as u32) < 0x20 => n += 5,
                _ => {}
            }
        }
        self.charge_bytes(n)
    }

    fn charge_node(&mut self, node: &Value) -> bool {
        if self.remaining_nodes == 0 {
            return false;
        }
        if let Some(req) = self.request.as_mut() {
            if req.remaining_nodes == 0 {
                return false;
            }
            req.remaining_nodes -= 1;
        }
        self.remaining_nodes -= 1;
        match node {
            Value::String(s) => self.charge_string(s),
            Value::Number(_) => self.charge_bytes(32),
            _ => self.charge_bytes(8),
        }
    }

    fn charge_bytes(&mut self, n: usize) -> bool {
        if n > self.remaining_bytes {
            self.remaining_bytes = 0;
            return false;
        }
        if let Some(req) = self.request.as_mut() {
            if !req.charge_bytes(n) {
                return false;
            }
        }
        self.remaining_bytes -= n;
        true
    }

    /// Sanitize / inline a Gemini tool parameters schema under this request budget.
    pub fn gemini_parameters(
        &mut self,
        params: &Value,
        name: &str,
    ) -> Result<Value, GeminiSchemaError> {
        let mut tool = self.for_tool();
        let result = inline_gemini_schema_refs(params, &mut tool);
        self.merge_request_spend(&tool);
        match result {
            Ok(v) => Ok(v),
            Err(err) if err.is_budget() => Err(err),
            Err(GeminiSchemaError::Incompatible(err)) => Err(GeminiSchemaError::Incompatible(
                GeminiSchemaIncompatible(format!("function {name:?} parameters: {err}")),
            )),
            Err(err) => Err(err),
        }
    }
}

/// Errors from Gemini schema sanitization / `$ref` expansion.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum GeminiSchemaError {
    #[error(transparent)]
    Budget(#[from] SchemaInlineBudgetExceeded),
    #[error(transparent)]
    Incompatible(#[from] GeminiSchemaIncompatible),
}

impl GeminiSchemaError {
    pub fn is_budget(&self) -> bool {
        matches!(self, Self::Budget(_)) || matches!(self, Self::Incompatible(e) if e.is_budget())
    }

    pub fn is_intrinsically_incompatible(&self) -> bool {
        matches!(self, Self::Incompatible(_)) || matches!(self, Self::Budget(_))
    }
}

/// Inline `$defs` / `definitions` `$ref`s for OpenAI tool schemas.
pub fn inline_schema_defs(node: &Value) -> Result<Value, SchemaInlineBudgetExceeded> {
    inline_schema_defs_with_budget(node, &mut SchemaInlineBudget::new_tool())
}

/// Inline with an explicit budget (shared across tools in one request).
pub fn inline_schema_defs_with_budget(
    node: &Value,
    budget: &mut SchemaInlineBudget,
) -> Result<Value, SchemaInlineBudgetExceeded> {
    let Some(root) = node.as_object() else {
        return Ok(node.clone());
    };
    let defs = collect_schema_defs(root);
    if defs.is_empty() {
        return Ok(node.clone());
    }
    if root.get("$ref").and_then(Value::as_str).is_some() {
        return inline_root_schema_ref(root, &defs, budget);
    }
    if !budget.charge_node(node) {
        return Err(SchemaInlineBudgetExceeded);
    }
    let mut out = Map::new();
    for (k, child) in root {
        if k == "$defs" || k == "definitions" {
            continue;
        }
        if !budget.charge_string(k) {
            return Err(SchemaInlineBudgetExceeded);
        }
        out.insert(
            k.clone(),
            resolve_schema_refs(child, &defs, &mut HashSet::new(), budget)?,
        );
    }
    Ok(Value::Object(out))
}

/// Gemini `$ref` expansion + strip `$defs` (budget-aware; cycles/unresolved → incompatible).
pub fn sanitize_schema_for_gemini(v: &Value) -> Result<Value, GeminiSchemaError> {
    sanitize_schema_for_gemini_with_budget(v, &mut SchemaInlineBudget::new_tool())
}

pub fn sanitize_schema_for_gemini_with_budget(
    v: &Value,
    budget: &mut SchemaInlineBudget,
) -> Result<Value, GeminiSchemaError> {
    inline_gemini_schema_refs(v, budget)
}

fn collect_schema_defs(root: &Map<String, Value>) -> HashMap<String, Value> {
    let mut defs = HashMap::new();
    for key in ["$defs", "definitions"] {
        let Some(Value::Object(d)) = root.get(key) else {
            continue;
        };
        for (name, v) in d {
            defs.insert(format!("{key}/{name}"), v.clone());
        }
    }
    defs
}

fn inline_root_schema_ref(
    root: &Map<String, Value>,
    defs: &HashMap<String, Value>,
    budget: &mut SchemaInlineBudget,
) -> Result<Value, SchemaInlineBudgetExceeded> {
    let resolved = resolve_schema_refs(
        &Value::Object(root.clone()),
        defs,
        &mut HashSet::new(),
        budget,
    )?;
    if let Value::Object(mut map) = resolved {
        map.remove("$defs");
        map.remove("definitions");
        Ok(Value::Object(map))
    } else {
        Ok(resolved)
    }
}

fn resolve_schema_refs(
    node: &Value,
    defs: &HashMap<String, Value>,
    visited: &mut HashSet<String>,
    budget: &mut SchemaInlineBudget,
) -> Result<Value, SchemaInlineBudgetExceeded> {
    if !budget.charge_node(node) {
        return Err(SchemaInlineBudgetExceeded);
    }
    match node {
        Value::Object(map) => {
            if let Some(Value::String(ref_name)) = map.get("$ref") {
                return resolve_openai_schema_ref(map, ref_name, defs, visited, budget);
            }
            let mut out = Map::new();
            for (k, child) in map {
                if !budget.charge_string(k) {
                    return Err(SchemaInlineBudgetExceeded);
                }
                out.insert(
                    k.clone(),
                    resolve_schema_refs(child, defs, visited, budget)?,
                );
            }
            Ok(Value::Object(out))
        }
        Value::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for child in items {
                out.push(resolve_schema_refs(child, defs, visited, budget)?);
            }
            Ok(Value::Array(out))
        }
        other => Ok(other.clone()),
    }
}

fn resolve_openai_schema_ref(
    v: &Map<String, Value>,
    reference: &str,
    defs: &HashMap<String, Value>,
    visited: &mut HashSet<String>,
    budget: &mut SchemaInlineBudget,
) -> Result<Value, SchemaInlineBudgetExceeded> {
    let name = reference.trim_start_matches("#/");
    if visited.contains(name) {
        return copy_json_with_budget(&Value::Object(v.clone()), budget);
    }
    let Some(target) = defs.get(name) else {
        return copy_json_with_budget(&Value::Object(v.clone()), budget);
    };
    visited.insert(name.to_string());
    let out = resolve_schema_refs(target, defs, visited, budget);
    visited.remove(name);
    out
}

fn copy_json_with_budget(
    node: &Value,
    budget: &mut SchemaInlineBudget,
) -> Result<Value, SchemaInlineBudgetExceeded> {
    if !budget.charge_node(node) {
        return Err(SchemaInlineBudgetExceeded);
    }
    match node {
        Value::Object(map) => {
            let mut out = Map::new();
            for (k, c) in map {
                if !budget.charge_string(k) {
                    return Err(SchemaInlineBudgetExceeded);
                }
                out.insert(k.clone(), copy_json_with_budget(c, budget)?);
            }
            Ok(Value::Object(out))
        }
        Value::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for c in items {
                out.push(copy_json_with_budget(c, budget)?);
            }
            Ok(Value::Array(out))
        }
        other => Ok(other.clone()),
    }
}

fn inline_gemini_schema_refs(
    v: &Value,
    budget: &mut SchemaInlineBudget,
) -> Result<Value, GeminiSchemaError> {
    let Some(root) = v.as_object() else {
        return Ok(v.clone());
    };
    let defs = collect_schema_defs(root);
    resolve_gemini_schema_refs(v, &defs, &mut HashSet::new(), "$", budget)
}

fn resolve_gemini_schema_refs(
    v: &Value,
    defs: &HashMap<String, Value>,
    visiting: &mut HashSet<String>,
    path: &str,
    budget: &mut SchemaInlineBudget,
) -> Result<Value, GeminiSchemaError> {
    if !budget.charge_node(v) {
        return Err(GeminiSchemaError::Incompatible(
            GeminiSchemaIncompatible::budget(),
        ));
    }
    match v {
        Value::Object(node) => {
            if let Some(Value::String(reference)) = node.get("$ref") {
                return resolve_gemini_schema_ref(reference, defs, visiting, path, budget);
            }
            resolve_gemini_schema_object(node, defs, visiting, path, budget)
        }
        Value::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for (i, child) in items.iter().enumerate() {
                let child_path = format!("{path}[{i}]");
                out.push(resolve_gemini_schema_refs(
                    child,
                    defs,
                    visiting,
                    &child_path,
                    budget,
                )?);
            }
            Ok(Value::Array(out))
        }
        other => Ok(other.clone()),
    }
}

fn resolve_gemini_schema_ref(
    reference: &str,
    defs: &HashMap<String, Value>,
    visiting: &mut HashSet<String>,
    path: &str,
    budget: &mut SchemaInlineBudget,
) -> Result<Value, GeminiSchemaError> {
    let name = reference.trim_start_matches("#/");
    let Some(target) = defs.get(name) else {
        return Err(GeminiSchemaError::Incompatible(GeminiSchemaIncompatible(
            format!("{path}: unresolved reference {reference:?}"),
        )));
    };
    if visiting.contains(name) {
        return Err(GeminiSchemaError::Incompatible(GeminiSchemaIncompatible(
            format!("{path}: cyclic reference {reference:?}"),
        )));
    }
    visiting.insert(name.to_string());
    let resolved = resolve_gemini_schema_refs(target, defs, visiting, path, budget);
    visiting.remove(name);
    resolved
}

fn resolve_gemini_schema_object(
    node: &Map<String, Value>,
    defs: &HashMap<String, Value>,
    visiting: &mut HashSet<String>,
    path: &str,
    budget: &mut SchemaInlineBudget,
) -> Result<Value, GeminiSchemaError> {
    let mut out = Map::new();
    for (key, child) in node {
        if key == "$defs" || key == "definitions" {
            continue;
        }
        if !budget.charge_string(key) {
            return Err(GeminiSchemaError::Incompatible(
                GeminiSchemaIncompatible::budget(),
            ));
        }
        let child_path = format!("{path}.{key}");
        out.insert(
            key.clone(),
            resolve_gemini_schema_refs(child, defs, visiting, &child_path, budget)?,
        );
    }
    Ok(Value::Object(out))
}

/// Whether a schema tree still contains `$defs` / `definitions` / `$ref`.
pub fn schema_contains_definitions_or_refs(node: &Value) -> bool {
    match node {
        Value::Object(map) => {
            if map.contains_key("$ref")
                || map.contains_key("$defs")
                || map.contains_key("definitions")
            {
                return true;
            }
            map.values().any(schema_contains_definitions_or_refs)
        }
        Value::Array(items) => items.iter().any(schema_contains_definitions_or_refs),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::time::Instant;

    fn diamond_ref_bomb_schema(levels: usize) -> Value {
        let mut defs = Map::new();
        defs.insert("d0".into(), json!({"type": "string"}));
        for i in 1..=levels {
            let prev = format!("#/$defs/d{}", i - 1);
            defs.insert(
                format!("d{i}"),
                json!({
                    "type": "object",
                    "properties": {
                        "a": { "$ref": prev },
                        "b": { "$ref": prev }
                    }
                }),
            );
        }
        json!({
            "type": "object",
            "properties": {
                "root": { "$ref": format!("#/$defs/d{levels}") }
            },
            "$defs": defs
        })
    }

    #[test]
    fn resolves_defs_ref() {
        let input = json!({
            "type": "object",
            "properties": { "x": { "$ref": "#/$defs/Foo" } },
            "$defs": { "Foo": { "type": "string" } }
        });
        let out = inline_schema_defs(&input).unwrap();
        assert!(!schema_contains_definitions_or_refs(&out));
        assert_eq!(out["properties"]["x"]["type"], "string");
    }

    #[test]
    fn ref_bomb_stops_at_budget() {
        let input = diamond_ref_bomb_schema(30);
        let start = Instant::now();
        let err = inline_schema_defs(&input).unwrap_err();
        assert_eq!(err, SchemaInlineBudgetExceeded);
        assert!(start.elapsed().as_secs_f64() < 1.0);
    }

    #[test]
    fn small_diamond_inlines() {
        let out = inline_schema_defs(&diamond_ref_bomb_schema(5)).unwrap();
        assert!(!schema_contains_definitions_or_refs(&out));
    }

    #[test]
    fn gemini_ref_bomb_incompatible() {
        let start = Instant::now();
        let err = sanitize_schema_for_gemini(&diamond_ref_bomb_schema(30)).unwrap_err();
        assert!(err.is_intrinsically_incompatible());
        assert!(start.elapsed().as_secs_f64() < 1.0);
    }

    #[test]
    fn request_budget_exhaustion_rejects_later_plain_schema() {
        let mut budget = SchemaInlineBudget::new_request();
        budget.remaining_nodes = 2;
        let schema = json!({"type": "object"});
        budget.gemini_parameters(&schema, "first").unwrap();
        let err = budget.gemini_parameters(&schema, "later").unwrap_err();
        assert!(err.is_budget());
    }

    #[test]
    fn handles_cycle_without_hanging() {
        let input = json!({
            "type": "object",
            "properties": {
                "root": { "$ref": "#/$defs/Node" }
            },
            "$defs": {
                "Node": {
                    "type": "object",
                    "properties": {
                        "next": { "$ref": "#/$defs/Node" }
                    }
                }
            }
        });
        let out = inline_schema_defs(&input).unwrap();
        assert_eq!(
            out["properties"]["root"]["properties"]["next"]["$ref"],
            "#/$defs/Node"
        );
    }
}
