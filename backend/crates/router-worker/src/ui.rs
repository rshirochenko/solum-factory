//! Embedded pure-Rust status/admin page for Cloudflare Workers Free.

/// Minimal status page (no Node/Askama dependency — plain HTML string).
///
/// When `web_analytics_token` is set, injects the cookieless Cloudflare Web
/// Analytics beacon. Leave unset to omit the script.
pub fn status_page_html(
    service: &str,
    env_label: &str,
    web_analytics_token: Option<&str>,
    posthog_snippet: &str,
) -> String {
    let beacon = match web_analytics_token.map(str::trim).filter(|t| !t.is_empty()) {
        Some(token) => {
            let escaped = token.replace('\\', "\\\\").replace('\'', "\\'");
            format!(
                r#"<script defer src="https://static.cloudflareinsights.com/beacon.min.js" data-cf-beacon='{{"token":"{escaped}"}}'></script>"#
            )
        }
        None => String::new(),
    };

    format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1" />
  <title>{service} — Cloudflare Workers</title>
  {posthog_snippet}
  <style>
    :root {{
      --bg: #0f1419;
      --fg: #e7ecf3;
      --muted: #9aa7b8;
      --accent: #3d9cf0;
      --panel: #1a222d;
    }}
    * {{ box-sizing: border-box; }}
    body {{
      margin: 0; min-height: 100vh;
      font-family: "IBM Plex Sans", "Segoe UI", sans-serif;
      background:
        radial-gradient(1200px 600px at 10% -10%, #1c3a5a 0%, transparent 55%),
        radial-gradient(900px 500px at 100% 0%, #243447 0%, transparent 50%),
        var(--bg);
      color: var(--fg);
    }}
    main {{
      max-width: 42rem; margin: 0 auto; padding: 4rem 1.5rem;
    }}
    h1 {{
      font-family: "IBM Plex Serif", Georgia, serif;
      font-weight: 600; font-size: clamp(2rem, 5vw, 2.75rem);
      letter-spacing: -0.02em; margin: 0 0 0.5rem;
    }}
    .brand {{ color: var(--accent); font-size: 0.85rem; letter-spacing: 0.08em;
      text-transform: uppercase; margin-bottom: 1rem; }}
    p {{ color: var(--muted); line-height: 1.55; }}
    .panel {{
      margin-top: 2rem; padding: 1.25rem 1.5rem; background: var(--panel);
      border: 1px solid #2a3645; border-radius: 8px;
    }}
    code {{ color: #c5d4e8; font-family: "IBM Plex Mono", ui-monospace, monospace;
      font-size: 0.9em; }}
    ul {{ margin: 0.75rem 0 0; padding-left: 1.2rem; color: var(--muted); }}
  </style>
</head>
<body>
  <main>
    <div class="brand">{service}</div>
    <h1>Router online</h1>
    <p>Free-tier Cloudflare Workers deployment (<code>{env_label}</code>).
       Routing runs in-process Rust (classifier + HMM). Inference proxies to
       OpenAI / Anthropic via Workers Fetch when secrets are configured.</p>
    <div class="panel">
      <strong>Endpoints</strong>
      <ul>
        <li><code>GET /healthz</code></li>
        <li><code>POST /validate</code></li>
        <li><code>POST /v1/route</code></li>
        <li><code>POST /v1/chat/completions</code></li>
        <li><code>POST /v1/messages</code></li>
        <li><code>POST /v1/responses</code></li>
        <li><code>GET /ui</code></li>
      </ul>
    </div>
  </main>
  {beacon}
</body>
</html>
"#,
        service = service,
        env_label = env_label,
        beacon = beacon,
        posthog_snippet = posthog_snippet,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_page_contains_brand() {
        let html = status_page_html("solum-router", "workers-free", None, "");
        assert!(html.contains("solum-router"));
        assert!(html.contains("/healthz"));
        assert!(!html.contains("cloudflareinsights"));
    }

    #[test]
    fn status_page_injects_web_analytics_when_token_set() {
        let html = status_page_html("solum-router", "workers-free", Some("tok_worker"), "");
        assert!(html.contains("static.cloudflareinsights.com/beacon.min.js"));
        assert!(html.contains("tok_worker"));
    }

    #[test]
    fn status_page_injects_posthog_when_provided() {
        let html = status_page_html(
            "solum-router",
            "workers-free",
            None,
            "<script>posthog.init('phc_x')</script>",
        );
        assert!(html.contains("posthog.init"));
    }
}
