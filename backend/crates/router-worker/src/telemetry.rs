//! Fire-and-forget request telemetry for the Worker (wasm32).
//!
//! Owns Analytics Engine writes and PostHog `/capture/` delivery. Never fails
//! or slows the HTTP response path.

use worker::*;

use crate::analytics_event::{RouterUsageEvent, UsageMeta, ANALYTICS_BINDING};
use crate::env::{secret_or_empty, secret_or_var};

/// Fire-and-forget Analytics Engine write. Errors are logged only.
pub(crate) fn emit_usage_event(
    env: &Env,
    meta: &UsageMeta,
    status: u16,
    latency_ms: f64,
    tenant_raw: &str,
) {
    let event = meta.to_event(status, latency_ms, tenant_raw);
    write_usage_event(env, &event);
}

fn write_usage_event(env: &Env, event: &RouterUsageEvent) {
    let dataset = match env.analytics_engine(ANALYTICS_BINDING) {
        Ok(ds) => ds,
        Err(err) => {
            // Unbound in local/miniflare without AE — do not fail the request.
            console_log!(
                "analytics_engine: binding {} unavailable: {:?}",
                ANALYTICS_BINDING,
                err
            );
            return;
        }
    };

    let fields = event.to_engine_fields();
    let index = fields.index.as_str();
    let result = AnalyticsEngineDataPointBuilder::new()
        .indexes([index])
        .blobs([
            fields.blobs[0].as_str(),
            fields.blobs[1].as_str(),
            fields.blobs[2].as_str(),
            fields.blobs[3].as_str(),
            fields.blobs[4].as_str(),
            fields.blobs[5].as_str(),
        ])
        .doubles(fields.doubles)
        .write_to(&dataset);

    if let Err(err) = result {
        console_log!("analytics_engine: writeDataPoint failed: {:?}", err);
    }
}

/// Fire-and-forget PostHog `/capture/` via `wait_until` (never blocks the response).
pub(crate) fn schedule_posthog(
    ctx: &Context,
    env: &Env,
    distinct_raw: &str,
    meta: &UsageMeta,
    status: u16,
    latency_ms: u64,
) {
    if !meta.route.starts_with("/v1/") {
        return;
    }
    let disabled = secret_or_var(env, "POSTHOG_DISABLED");
    if matches!(
        disabled.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    ) {
        return;
    }
    let api_key = secret_or_empty(env, "POSTHOG_API_KEY");
    let host = secret_or_var(env, "POSTHOG_HOST");
    let event = crate::posthog::RequestCompleted {
        model: meta.model.clone(),
        provider: meta.provider.clone(),
        status,
        stream: meta.stream,
        failover: meta.failover,
        latency_ms,
        input_tokens: meta.prompt_tokens as u64,
        output_tokens: meta.completion_tokens as u64,
        cost_micros: meta.cost_micros as i64,
        route: meta.route.clone(),
    };
    let Some(body) = crate::posthog::build_request_completed_body(&api_key, distinct_raw, &event)
    else {
        return;
    };
    let budget_body = if status == 402 {
        Some(serde_json::json!({
            "api_key": api_key,
            "event": "budget_exceeded",
            "distinct_id": crate::posthog::hash_distinct_id(distinct_raw),
            "properties": {
                "budget_micros": 0,
                "model": event.model,
            }
        }))
    } else {
        None
    };
    let url = crate::posthog::capture_url(&host);
    ctx.wait_until(async move {
        let _ = posthog_post_json(&url, &body).await;
        if let Some(budget) = budget_body {
            let _ = posthog_post_json(&url, &budget).await;
        }
    });
}

async fn posthog_post_json(url: &str, body: &serde_json::Value) -> Result<()> {
    let mut init = RequestInit::new();
    init.with_method(Method::Post);
    init.with_body(Some(serde_json::to_string(body)?.into()));
    let mut req = Request::new_with_init(url, &init)?;
    req.headers_mut()?.set("content-type", "application/json")?;
    let _ = Fetch::Request(req).send().await;
    Ok(())
}
