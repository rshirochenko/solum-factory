//! Anthropic HTTP passthrough URL + model path safety (upstream `b276f80`).

use crate::error::ProviderError;

/// BYOK Anthropic gateway provider id.
pub const PROVIDER_ANTHROPIC_GATEWAY: &str = "anthropic_gateway";

/// BYOK OpenAI gateway provider id.
pub const PROVIDER_OPENAI_GATEWAY: &str = "openai_gateway";

/// Direct Anthropic provider id.
pub const PROVIDER_ANTHROPIC: &str = "anthropic";

/// True when `provider` is a BYOK gateway key family.
pub fn is_gateway_provider(provider: &str) -> bool {
    let normalized = provider.trim().to_ascii_lowercase();
    normalized == PROVIDER_ANTHROPIC_GATEWAY
        || normalized == PROVIDER_OPENAI_GATEWAY
        || normalized.ends_with("_gateway")
}

/// Validate a `:model` path segment (upstream `modelPathSegment`).
///
/// Pattern: `^[A-Za-z0-9](?:\.?[A-Za-z0-9_:@-])*$` — rejects traversal,
/// query/fragment injection, and other IDs that escape `/v1/models/{model}`.
pub fn is_valid_model_path_segment(model: &str) -> bool {
    let mut chars = model.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !first.is_ascii_alphanumeric() {
        return false;
    }
    let mut saw_dot = false;
    for ch in chars {
        if ch == '.' {
            if saw_dot {
                return false;
            }
            saw_dot = true;
            continue;
        }
        saw_dot = false;
        if !(ch.is_ascii_alphanumeric() || matches!(ch, '_' | ':' | '@' | '-')) {
            return false;
        }
    }
    // Trailing `.` is invalid: `(?:\.?[A-Za-z0-9_:@-])` requires a char after `.`.
    !saw_dot
}

/// Reject passthrough paths that can escape the intended upstream URL.
pub fn validate_passthrough_path(path: &str, raw_path: Option<&str>) -> Result<(), ProviderError> {
    if !path.starts_with('/') {
        return Err(ProviderError::InvalidResponse(
            "passthrough path must start with /".into(),
        ));
    }
    if path.contains(['\\', '?', '#']) {
        return Err(ProviderError::InvalidResponse(
            "passthrough path contains disallowed characters".into(),
        ));
    }
    if path.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return Err(ProviderError::InvalidResponse(
            "passthrough path contains control characters".into(),
        ));
    }
    for seg in path.split('/') {
        if seg == "." || seg == ".." {
            return Err(ProviderError::InvalidResponse(
                "passthrough path contains dot segment".into(),
            ));
        }
    }
    if let Some(raw) = raw_path.filter(|s| !s.is_empty()) {
        let lower = raw.to_ascii_lowercase();
        for forbidden in ["%2f", "%5c", "%3f", "%23"] {
            if lower.contains(forbidden) {
                return Err(ProviderError::InvalidResponse(
                    "passthrough raw path contains encoded delimiter".into(),
                ));
            }
        }
    }
    Ok(())
}

/// Build an upstream passthrough URL, preserving an encoded base-path prefix.
///
/// Mirrors upstream `buildPassthroughURL`: validate the request path, require a
/// scheme+host base URL, and append `path` (+ optional query) without allowing
/// traversal or injected delimiters.
pub fn build_passthrough_url(
    base_url: &str,
    path: &str,
    raw_path: Option<&str>,
    query: Option<&str>,
) -> Result<String, ProviderError> {
    validate_passthrough_path(path, raw_path)?;

    let parsed = reqwest::Url::parse(base_url).map_err(|err| {
        ProviderError::InvalidResponse(format!("parse passthrough base URL: {err}"))
    })?;
    if parsed.scheme().is_empty() || parsed.host_str().is_none() {
        return Err(ProviderError::InvalidResponse(
            "passthrough base URL must include scheme and host".into(),
        ));
    }

    let origin = origin_string(&parsed);
    let encoded_prefix = encoded_base_path_prefix(base_url);
    let trimmed = encoded_prefix.trim_end_matches('/');
    // Percent-encode only characters that must be escaped in a path segment,
    // keeping `/` as path separators (Go `url.URL{Path}.EscapedPath()`).
    let escaped_path = escape_path_keep_slashes(path);

    let mut out = String::with_capacity(origin.len() + trimmed.len() + escaped_path.len() + 16);
    out.push_str(&origin);
    out.push_str(trimmed);
    out.push_str(&escaped_path);
    if let Some(q) = query.filter(|q| !q.is_empty()) {
        out.push('?');
        out.push_str(q);
    }
    Ok(out)
}

fn origin_string(url: &reqwest::Url) -> String {
    let host = url.host_str().unwrap_or_default();
    match url.port() {
        Some(port) => format!("{}://{}:{}", url.scheme(), host, port),
        None => format!("{}://{}", url.scheme(), host),
    }
}

/// Path portion of `base_url` after the authority, preserving percent-encoding.
fn encoded_base_path_prefix(base_url: &str) -> &str {
    let Some((_, after_scheme)) = base_url.split_once("://") else {
        return "";
    };
    match after_scheme.find('/') {
        Some(idx) => {
            let path = &after_scheme[idx..];
            path.split(['?', '#']).next().unwrap_or(path)
        }
        None => "",
    }
}

fn escape_path_keep_slashes(path: &str) -> String {
    if path == "/" {
        return "/".into();
    }
    let mut out = String::with_capacity(path.len());
    for (idx, seg) in path.split('/').enumerate() {
        // Absolute paths yield a leading empty segment from `split`.
        if idx == 0 && seg.is_empty() {
            continue;
        }
        out.push('/');
        out.push_str(&utf8_percent_encode_path_segment(seg));
    }
    if out.is_empty() && path.starts_with('/') {
        out.push('/');
    }
    out
}

fn utf8_percent_encode_path_segment(seg: &str) -> String {
    let mut out = String::with_capacity(seg.len());
    for b in seg.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b':' | b'@' => {
                out.push(b as char)
            }
            _ => {
                out.push('%');
                out.push(HEX[(b >> 4) as usize] as char);
                out.push(HEX[(b & 0xf) as usize] as char);
            }
        }
    }
    out
}

const HEX: &[u8; 16] = b"0123456789ABCDEF";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_path_accepts_anthropic_ids() {
        for id in [
            "claude-sonnet-4-6",
            "claude-3-5-sonnet-20241022",
            "claude-opus-4.5",
            "anthropic.claude-3-5-sonnet-20241022-v2:0",
            "claude-sonnet-4-5@20250929",
        ] {
            assert!(is_valid_model_path_segment(id), "{id}");
        }
    }

    #[test]
    fn model_path_rejects_escape_attempts() {
        for id in [
            "..",
            "claude-sonnet-4-6..",
            r"claude\sonnet",
            "claude/sonnet",
            "?limit=1000",
            "claude#frag",
            "a%2Fb",
        ] {
            assert!(!is_valid_model_path_segment(id), "{id}");
        }
    }

    #[test]
    fn validate_rejects_traversal_and_injection() {
        assert!(validate_passthrough_path("/v1/models/../../v1/messages/batches", None).is_err());
        assert!(validate_passthrough_path("/v1/models/..", None).is_err());
        assert!(validate_passthrough_path("/v1/models/a/b", Some("/v1/models/a%2Fb")).is_err());
        assert!(validate_passthrough_path("/v1/models/?limit=1000", None).is_err());
        assert!(validate_passthrough_path("/v1/models/claude#frag", None).is_err());
        assert!(validate_passthrough_path(r"/v1/models/claude\sonnet", None).is_err());
    }

    #[test]
    fn build_url_preserves_encoded_base_prefix() {
        for prefix in ["/tenant%2F1", "/tenant%2F"] {
            let base = format!("https://gateway.example.com{prefix}");
            let got =
                build_passthrough_url(&base, "/v1/models/claude-sonnet-4-6", None, None).unwrap();
            assert_eq!(
                got,
                format!("https://gateway.example.com{prefix}/v1/models/claude-sonnet-4-6")
            );
        }
    }

    #[test]
    fn build_url_appends_query() {
        let got = build_passthrough_url(
            "https://api.anthropic.com",
            "/v1/models",
            None,
            Some("limit=10"),
        )
        .unwrap();
        assert_eq!(got, "https://api.anthropic.com/v1/models?limit=10");
    }

    #[test]
    fn gateway_provider_detection() {
        assert!(is_gateway_provider(PROVIDER_ANTHROPIC_GATEWAY));
        assert!(is_gateway_provider(PROVIDER_OPENAI_GATEWAY));
        assert!(!is_gateway_provider(PROVIDER_ANTHROPIC));
    }
}
