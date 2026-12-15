//! Request-body JSON object validation (nesting depth + duplicate top-level keys).
//!
//! Mirrors weave-os/router `internal/translate/envelope_root_members.go`
//! (`91ca3231ecfd` / #3290).

use std::collections::HashSet;
use std::fmt;

/// Maximum `{`/`[` nesting depth accepted for ingress JSON objects.
pub const MAX_JSON_NESTING_DEPTH: usize = 256;

/// Sentinel: body is not a usable JSON object (depth / duplicates / shape).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotJsonObjectError {
    detail: NotJsonObjectDetail,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum NotJsonObjectDetail {
    NestingDepth { max: usize },
    InvalidJson,
    DuplicateKey { key: String },
    NotObject,
}

impl NotJsonObjectError {
    fn nesting(max: usize) -> Self {
        Self {
            detail: NotJsonObjectDetail::NestingDepth { max },
        }
    }

    fn invalid_json() -> Self {
        Self {
            detail: NotJsonObjectDetail::InvalidJson,
        }
    }

    fn duplicate(key: String) -> Self {
        Self {
            detail: NotJsonObjectDetail::DuplicateKey { key },
        }
    }

    fn not_object() -> Self {
        Self {
            detail: NotJsonObjectDetail::NotObject,
        }
    }
}

impl fmt::Display for NotJsonObjectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.detail {
            NotJsonObjectDetail::NestingDepth { max } => {
                write!(
                    f,
                    "request body must be a JSON object: nesting depth exceeds {max}"
                )
            }
            NotJsonObjectDetail::InvalidJson => {
                write!(f, "request body must be a JSON object: invalid JSON")
            }
            NotJsonObjectDetail::DuplicateKey { key } => {
                write!(
                    f,
                    "request body must be a JSON object: duplicate top-level key {key:?}"
                )
            }
            NotJsonObjectDetail::NotObject => {
                write!(
                    f,
                    "request body must be a JSON object: body is not a JSON object"
                )
            }
        }
    }
}

impl std::error::Error for NotJsonObjectError {}

/// Validate that `body` is a JSON object within nesting limits and without
/// duplicate top-level keys (including unicode-escaped key collisions).
pub fn validate_json_object(body: &[u8]) -> Result<(), NotJsonObjectError> {
    if json_nesting_depth_exceeded(body, MAX_JSON_NESTING_DEPTH) {
        return Err(NotJsonObjectError::nesting(MAX_JSON_NESTING_DEPTH));
    }
    if !is_valid_json(body) {
        return Err(NotJsonObjectError::invalid_json());
    }
    let mut seen = HashSet::with_capacity(8);
    let mut duplicate = None;
    let ok = visit_root_members(body, |key, _, _, _| {
        if !seen.insert(key.to_string()) {
            duplicate = Some(key.to_string());
            return false;
        }
        true
    });
    if let Some(key) = duplicate {
        return Err(NotJsonObjectError::duplicate(key));
    }
    if !ok {
        return Err(NotJsonObjectError::not_object());
    }
    Ok(())
}

/// True when `{`/`[` nesting (outside strings) exceeds `max_depth`.
pub fn json_nesting_depth_exceeded(body: &[u8], max_depth: usize) -> bool {
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    for &b in body {
        if in_string {
            if escaped {
                escaped = false;
                continue;
            }
            if b == b'\\' {
                escaped = true;
                continue;
            }
            if b == b'"' {
                in_string = false;
            }
            continue;
        }
        match b {
            b'"' => in_string = true,
            b'{' | b'[' => {
                depth += 1;
                if depth > max_depth {
                    return true;
                }
            }
            b'}' | b']' => {
                depth = depth.saturating_sub(1);
            }
            _ => {}
        }
    }
    false
}

/// Count how many times a decoded top-level key appears (for prepared-body checks).
pub fn count_top_level_key(body: &[u8], name: &str) -> Option<usize> {
    let mut count = 0usize;
    let ok = visit_root_members(body, |key, _, _, _| {
        if key == name {
            count += 1;
        }
        true
    });
    if ok {
        Some(count)
    } else {
        None
    }
}

fn is_valid_json(body: &[u8]) -> bool {
    use serde::de::IgnoredAny;
    use serde::Deserialize;
    let mut de = serde_json::Deserializer::from_slice(body);
    de.disable_recursion_limit();
    IgnoredAny::deserialize(&mut de).is_ok() && de.end().is_ok()
}

fn visit_root_members(
    body: &[u8],
    mut visit: impl FnMut(&str, usize, usize, usize) -> bool,
) -> bool {
    let mut i = skip_json_space(body, 0);
    if i >= body.len() || body[i] != b'{' {
        return false;
    }
    i = skip_json_space(body, i + 1);
    if i >= body.len() {
        return false;
    }
    if body[i] == b'}' {
        return true;
    }
    loop {
        let Some((key, key_start, value_start, value_end)) = parse_root_member(body, i) else {
            return false;
        };
        if !visit(&key, key_start, value_start, value_end) {
            return true;
        }
        i = skip_json_space(body, value_end);
        if i >= body.len() {
            return false;
        }
        if body[i] == b'}' {
            return true;
        }
        if body[i] != b',' {
            return false;
        }
        i = skip_json_space(body, i + 1);
    }
}

fn parse_root_member(body: &[u8], i: usize) -> Option<(String, usize, usize, usize)> {
    if i >= body.len() || body[i] != b'"' {
        return None;
    }
    let key_start = i;
    let key_end = skip_json_string(body, i)?;
    let key = decode_json_key(&body[key_start..key_end])?;
    let i = skip_json_space(body, key_end);
    if i >= body.len() || body[i] != b':' {
        return None;
    }
    let value_start = skip_json_space(body, i + 1);
    let value_end = skip_json_value(body, value_start)?;
    Some((key, key_start, value_start, value_end))
}

fn decode_json_key(raw: &[u8]) -> Option<String> {
    if raw.len() < 2 {
        return None;
    }
    let inner = &raw[1..raw.len() - 1];
    if inner.contains(&b'\\') {
        serde_json::from_slice::<String>(raw).ok()
    } else {
        std::str::from_utf8(inner).ok().map(str::to_owned)
    }
}

fn skip_json_space(body: &[u8], mut i: usize) -> usize {
    while i < body.len() {
        match body[i] {
            b' ' | b'\t' | b'\r' | b'\n' => i += 1,
            _ => break,
        }
    }
    i
}

fn skip_json_string(body: &[u8], i: usize) -> Option<usize> {
    if i >= body.len() || body[i] != b'"' {
        return None;
    }
    let mut j = i + 1;
    while j < body.len() {
        match body[j] {
            b'\\' => {
                j += 2;
                if j > body.len() {
                    return None;
                }
            }
            b'"' => return Some(j + 1),
            _ => j += 1,
        }
    }
    None
}

fn skip_json_value(body: &[u8], i: usize) -> Option<usize> {
    if i >= body.len() {
        return None;
    }
    match body[i] {
        b'"' => skip_json_string(body, i),
        b'{' | b'[' => skip_json_container(body, i),
        _ => skip_json_scalar(body, i),
    }
}

fn skip_json_container(body: &[u8], i: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut j = i;
    while j < body.len() {
        match body[j] {
            b'"' => {
                j = skip_json_string(body, j)?;
                continue;
            }
            b'{' | b'[' => depth += 1,
            b'}' | b']' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(j + 1);
                }
            }
            _ => {}
        }
        j += 1;
    }
    None
}

fn skip_json_scalar(body: &[u8], i: usize) -> Option<usize> {
    let mut j = i;
    while j < body.len() {
        match body[j] {
            b',' | b'}' | b']' | b' ' | b'\t' | b'\r' | b'\n' => {
                if j == i {
                    return None;
                }
                return Some(j);
            }
            _ => j += 1,
        }
    }
    if i >= body.len() {
        None
    } else {
        Some(body.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn nested_json_object(depth: usize) -> Vec<u8> {
        let mut b = String::from(r#"{"a":"#);
        for _ in 1..depth {
            b.push('[');
        }
        b.push('1');
        for _ in 1..depth {
            b.push(']');
        }
        b.push('}');
        b.into_bytes()
    }

    #[test]
    fn rejects_deep_nesting() {
        assert!(validate_json_object(&nested_json_object(MAX_JSON_NESTING_DEPTH)).is_ok());
        let err =
            validate_json_object(&nested_json_object(MAX_JSON_NESTING_DEPTH + 1)).unwrap_err();
        assert!(err.to_string().contains("nesting depth"));
    }

    #[test]
    fn brackets_inside_strings_do_not_count() {
        let mut body = br#"{"model":"m","text":""#.to_vec();
        body.extend(std::iter::repeat(b'[').take(MAX_JSON_NESTING_DEPTH + 50));
        body.extend(br#"\""#);
        body.extend(std::iter::repeat(b'{').take(MAX_JSON_NESTING_DEPTH + 50));
        body.extend(br#"\\"}"#);
        assert!(validate_json_object(&body).is_ok());
    }

    #[test]
    fn deep_body_rejected_quickly() {
        let huge = nested_json_object(100_000);
        let start = Instant::now();
        assert!(validate_json_object(&huge).is_err());
        assert!(start.elapsed().as_secs_f64() < 1.0);
    }

    #[test]
    fn rejects_duplicate_top_level_keys() {
        let cases = [
            br#"{"model":"claude-haiku-4-5","model":"claude-opus-4-6","messages":[]}"#.as_slice(),
            br#"{"model":"claude-haiku-4-5","\u006dodel":"claude-opus-4-6","messages":[]}"#,
            br#"{"model":"m","stream":false,"stream":true}"#,
        ];
        for body in cases {
            assert!(
                validate_json_object(body).is_err(),
                "expected reject for {}",
                String::from_utf8_lossy(body)
            );
        }
    }

    #[test]
    fn accepts_nested_matching_child_keys() {
        let body = br#"{
			"model":"claude-haiku-4-5",
			"metadata":{"model":"nested-ok"},
			"messages":[{"role":"user","content":"hi","model":"nested-ok"}]
		}"#;
        assert!(validate_json_object(body).is_ok());
    }

    #[test]
    fn count_top_level_model_key() {
        assert_eq!(
            count_top_level_key(br#"{"model":"a","messages":[]}"#, "model"),
            Some(1)
        );
        assert_eq!(
            count_top_level_key(br#"{"model":"a","model":"b"}"#, "model"),
            Some(2)
        );
    }
}
