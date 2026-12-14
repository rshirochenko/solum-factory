//! Plain PostHog JS snippet for `/ui` (no bundler).

use crate::config::DEFAULT_POSTHOG_HOST;

/// Browser-safe PostHog project settings (project key is designed for client use).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostHogUiConfig {
    pub api_key: String,
    pub host: String,
}

impl PostHogUiConfig {
    #[must_use]
    pub fn new(api_key: impl Into<String>, host: impl Into<String>) -> Self {
        Self {
            api_key: api_key.into(),
            host: host.into(),
        }
    }
}

/// Build the PostHog JS loader snippet (empty when no key).
#[must_use]
pub fn posthog_snippet(cfg: Option<&PostHogUiConfig>) -> String {
    let Some(cfg) = cfg else {
        return String::new();
    };
    if cfg.api_key.trim().is_empty() {
        return String::new();
    }
    let host = if cfg.host.trim().is_empty() {
        DEFAULT_POSTHOG_HOST
    } else {
        cfg.host.trim().trim_end_matches('/')
    };
    let api_key = cfg.api_key.trim();
    // Project API keys are public-by-design for browser snippets. Still never
    // commit a real key — inject at serve time from env / Worker secret.
    format!(
        r#"<script>
!function(t,e){{var o,n,p,r;e.__SV||(window.posthog=e,e._i=[],e.init=function(i,s,a){{function g(t,e){{var o=e.split(".");2==o.length&&(t=t[o[0]],e=o[1]),t[e]=function(){{t.push([e].concat(Array.prototype.slice.call(arguments,0)))}}}}(p=t.createElement("script")).type="text/javascript",p.crossOrigin="anonymous",p.async=!0,p.src=s.api_host.replace(".i.posthog.com","-assets.i.posthog.com")+"/static/array.js",(r=t.getElementsByTagName("script")[0]).parentNode.insertBefore(p,r);var u=e;for(void 0!==a?u=e[a]=[]:a="posthog",u.people=u.people||[],u.toString=function(t){{var e="posthog";return"posthog"!==a&&(e+="."+a),t||(e+=" (stub)"),e}},u.people.toString=function(){{return u.toString(1)+".people (stub)"}},o="init capture register register_once register_for_session unregister unregister_for_session getFeatureFlag getFeatureFlagPayload isFeatureEnabled reloadFeatureFlags updateEarlyAccessFeatureEnrollment getEarlyAccessFeatures on onFeatureFlags onSessionId getSurveys getActiveMatchingSurveys renderSurvey canRenderSurvey getNextSurveyStep identify setPersonProperties group resetGroups setPersonPropertiesForFlags resetPersonPropertiesForFlags setGroupPropertiesForFlags resetGroupPropertiesForFlags reset get_distinct_id getGroups get_session_id get_session_replay_url alias set_config startSessionRecording stopSessionRecording sessionRecordingStarted captureException loadToolbar get_property getSessionProperty createPersonProfile opt_in_capturing opt_out_capturing has_opted_in_capturing has_opted_out_capturing clear_opt_in_out_capturing debug".split(" "),n=0;n<o.length;n++)g(u,o[n]);e._i.push([i,s,a])}},e.__SV=1)}}(document,window.posthog||[]);
posthog.init({api_key:?},{{api_host:{host:?},person_profiles:'identified_only',capture_pageview:true,capture_pageleave:true}});
</script>"#,
        api_key = api_key,
        host = host,
    )
}

/// Insert the snippet before `</head>` when configured; otherwise return `html` unchanged.
#[must_use]
pub fn inject_posthog_snippet(html: &str, cfg: Option<&PostHogUiConfig>) -> String {
    let snippet = posthog_snippet(cfg);
    if snippet.is_empty() {
        return html.to_string();
    }
    if let Some(idx) = html.to_ascii_lowercase().find("</head>") {
        let mut out = String::with_capacity(html.len() + snippet.len() + 1);
        out.push_str(&html[..idx]);
        out.push_str(&snippet);
        out.push('\n');
        out.push_str(&html[idx..]);
        out
    } else {
        format!("{snippet}\n{html}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_snippet_without_key() {
        assert!(posthog_snippet(None).is_empty());
        let html = "<html><head></head><body>hi</body></html>";
        assert_eq!(inject_posthog_snippet(html, None), html);
    }

    #[test]
    fn injects_before_head_close() {
        let cfg = PostHogUiConfig::new("phc_test", "https://us.i.posthog.com");
        let html = "<html><head><title>x</title></head><body></body></html>";
        let out = inject_posthog_snippet(html, Some(&cfg));
        assert!(out.contains("posthog.init"));
        assert!(out.contains("phc_test"));
        assert!(out.contains("https://us.i.posthog.com"));
        let head_end = out.to_ascii_lowercase().find("</head>").unwrap();
        let init_at = out.find("posthog.init").unwrap();
        assert!(init_at < head_end);
    }
}
