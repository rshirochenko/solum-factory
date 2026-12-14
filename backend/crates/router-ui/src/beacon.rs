//! Cloudflare Web Analytics beacon injection for embedded `/ui` HTML.

const BEACON_PLACEHOLDER: &str = "<!--CF_WEB_ANALYTICS-->";

/// Replace the HTML placeholder with a cookieless Cloudflare Web Analytics
/// script when `token` is present; otherwise strip the placeholder.
#[must_use]
pub fn inject_web_analytics_beacon(html: &str, token: Option<&str>) -> String {
    let snippet = match token.map(str::trim).filter(|t| !t.is_empty()) {
        Some(token) => {
            // Token is an opaque CF token; escape for embedding in a single-quoted
            // JSON attribute value.
            let escaped = token.replace('\\', "\\\\").replace('\'', "\\'");
            format!(
                r#"<script defer src="https://static.cloudflareinsights.com/beacon.min.js" data-cf-beacon='{{"token":"{escaped}"}}'></script>"#
            )
        }
        None => String::new(),
    };
    html.replace(BEACON_PLACEHOLDER, &snippet)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn omits_script_when_token_unset() {
        let html = format!("<body>{BEACON_PLACEHOLDER}</body>");
        let out = inject_web_analytics_beacon(&html, None);
        assert_eq!(out, "<body></body>");
        assert!(!out.contains("cloudflareinsights"));
    }

    #[test]
    fn injects_script_when_token_set() {
        let html = format!("<body>{BEACON_PLACEHOLDER}</body>");
        let out = inject_web_analytics_beacon(&html, Some("test-token-123"));
        assert!(out.contains("static.cloudflareinsights.com/beacon.min.js"));
        assert!(out.contains(r#"data-cf-beacon='{"token":"test-token-123"}'"#));
        assert!(!out.contains(BEACON_PLACEHOLDER));
    }
}
