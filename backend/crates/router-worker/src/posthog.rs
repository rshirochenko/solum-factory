//! PostHog capture helpers for the Cloudflare Worker surface.
//!
//! Uses Workers `fetch` + `wait_until` so capture never blocks the response.
//! Shared event schema lives in `router-analytics` (native-tested); this module
//! mirrors the minimal capture payload for wasm without pulling reqwest.

use sha2::{Digest, Sha256};

/// Default US cloud host when `POSTHOG_HOST` is unset.
pub const DEFAULT_POSTHOG_HOST: &str = "https://us.i.posthog.com";

/// Anonymous distinct id when no API key is present.
pub const ANONYMOUS_DISTINCT_ID: &str = "anonymous";

/// SHA-256 hex distinct_id (never raw keys).
#[must_use]
pub fn hash_distinct_id(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return ANONYMOUS_DISTINCT_ID.to_string();
    }
    hex::encode(Sha256::digest(trimmed.as_bytes()))
}

/// Coarse HTTP status class.
#[must_use]
pub fn status_class(status: u16) -> String {
    let hundred = status / 100;
    match hundred {
        1..=5 => format!("{hundred}xx"),
        _ => "0xx".to_string(),
    }
}

/// Fields for a `request_completed` event.
#[derive(Debug, Clone)]
pub struct RequestCompleted {
    pub model: String,
    pub provider: String,
    pub status: u16,
    pub stream: bool,
    pub failover: bool,
    pub latency_ms: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cost_micros: i64,
    pub route: String,
}

/// Build PostHog `/capture/` JSON body, or `None` when disabled / misconfigured.
#[must_use]
pub fn build_request_completed_body(
    api_key: &str,
    distinct_raw: &str,
    event: &RequestCompleted,
) -> Option<serde_json::Value> {
    let key = api_key.trim();
    if key.is_empty() {
        return None;
    }
    let distinct_id = hash_distinct_id(distinct_raw);
    let body = serde_json::json!({
        "api_key": key,
        "event": "request_completed",
        "distinct_id": distinct_id,
        "properties": {
            "model": event.model,
            "provider": event.provider,
            "status_class": status_class(event.status),
            "stream": event.stream,
            "failover": event.failover,
            "latency_ms": event.latency_ms,
            "input_tokens": event.input_tokens,
            "output_tokens": event.output_tokens,
            "cost_micros": event.cost_micros,
            "route": event.route,
        }
    });
    let scan = {
        let mut scrubbed = body.clone();
        if let Some(obj) = scrubbed.as_object_mut() {
            obj.remove("api_key");
        }
        scrubbed.to_string()
    };
    if scan.contains("rk_") || scan.contains("sk-") || scan.contains("Bearer ") {
        return None;
    }
    Some(body)
}

/// Absolute capture URL.
#[must_use]
pub fn capture_url(host: &str) -> String {
    let host = if host.trim().is_empty() {
        DEFAULT_POSTHOG_HOST
    } else {
        host.trim().trim_end_matches('/')
    };
    format!("{host}/capture/")
}

/// Minimal PostHog JS snippet for the Worker `/ui` status page.
#[must_use]
pub fn ui_snippet(api_key: &str, host: &str) -> String {
    let key = api_key.trim();
    if key.is_empty() {
        return String::new();
    }
    let host = if host.trim().is_empty() {
        DEFAULT_POSTHOG_HOST
    } else {
        host.trim().trim_end_matches('/')
    };
    format!(
        r#"<script>
!function(t,e){{var o,n,p,r;e.__SV||(window.posthog=e,e._i=[],e.init=function(i,s,a){{function g(t,e){{var o=e.split(".");2==o.length&&(t=t[o[0]],e=o[1]),t[e]=function(){{t.push([e].concat(Array.prototype.slice.call(arguments,0)))}}}}(p=t.createElement("script")).type="text/javascript",p.crossOrigin="anonymous",p.async=!0,p.src=s.api_host.replace(".i.posthog.com","-assets.i.posthog.com")+"/static/array.js",(r=t.getElementsByTagName("script")[0]).parentNode.insertBefore(p,r);var u=e;for(void 0!==a?u=e[a]=[]:a="posthog",u.people=u.people||[],u.toString=function(t){{var e="posthog";return"posthog"!==a&&(e+="."+a),t||(e+=" (stub)"),e}},u.people.toString=function(){{return u.toString(1)+".people (stub)"}},o="init capture register register_once register_for_session unregister unregister_for_session getFeatureFlag getFeatureFlagPayload isFeatureEnabled reloadFeatureFlags updateEarlyAccessFeatureEnrollment getEarlyAccessFeatures on onFeatureFlags onSessionId getSurveys getActiveMatchingSurveys renderSurvey canRenderSurvey getNextSurveyStep identify setPersonProperties group resetGroups setPersonPropertiesForFlags resetPersonPropertiesForFlags setGroupPropertiesForFlags resetGroupPropertiesForFlags reset get_distinct_id getGroups get_session_id get_session_replay_url alias set_config startSessionRecording stopSessionRecording sessionRecordingStarted captureException loadToolbar get_property getSessionProperty createPersonProfile opt_in_capturing opt_out_capturing has_opted_in_capturing has_opted_out_capturing clear_opt_in_out_capturing debug".split(" "),n=0;n<o.length;n++)g(u,o[n]);e._i.push([i,s,a])}},e.__SV=1)}}(document,window.posthog||[]);
posthog.init({key:?},{{api_host:{host:?},person_profiles:'identified_only',capture_pageview:true}});
</script>"#,
        key = key,
        host = host,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unset_key_is_noop() {
        let event = RequestCompleted {
            model: "gpt-4.1-mini".into(),
            provider: "openai".into(),
            status: 200,
            stream: false,
            failover: false,
            latency_ms: 1,
            input_tokens: 0,
            output_tokens: 0,
            cost_micros: 0,
            route: "/v1/route".into(),
        };
        assert!(build_request_completed_body("", "rk_test", &event).is_none());
    }

    #[test]
    fn body_never_contains_raw_key() {
        let event = RequestCompleted {
            model: "gpt-4.1-mini".into(),
            provider: "openai".into(),
            status: 200,
            stream: true,
            failover: false,
            latency_ms: 12,
            input_tokens: 3,
            output_tokens: 4,
            cost_micros: 100,
            route: "/v1/chat/completions".into(),
        };
        let raw = "rk_super_secret_worker_key";
        let body = build_request_completed_body("phc_test", raw, &event).unwrap();
        let rendered = body.to_string();
        assert!(!rendered.contains(raw));
        assert_eq!(body["event"], "request_completed");
        assert_eq!(body["distinct_id"], hash_distinct_id(raw));
    }

    #[test]
    fn ui_snippet_empty_without_key() {
        assert!(ui_snippet("", DEFAULT_POSTHOG_HOST).is_empty());
        assert!(ui_snippet("phc_x", DEFAULT_POSTHOG_HOST).contains("posthog.init"));
    }
}
