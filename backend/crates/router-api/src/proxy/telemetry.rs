//! Telemetry persistence and stream cost estimation for the inference proxy.

use std::sync::Arc;

use axum::http::HeaderMap;
use router_auth::AuthContext;
use router_core::{add_cost_micros, Catalog};
use router_sse::{StreamTelemetry, StreamUsage};
use router_telemetry::{TelemetryRecord, TelemetrySink};
use uuid::Uuid;

use crate::health::AppState;

use super::fields::session_id_from_headers;

/// Context for a single streaming request's telemetry + PostHog emit.
#[derive(Clone)]
pub(super) struct StreamPersistCtx {
    sink: Option<Arc<dyn TelemetrySink>>,
    analytics: Arc<dyn router_analytics::AnalyticsEmitter>,
    installation_id: Uuid,
    api_key_id: Uuid,
    session_id: String,
    provider: String,
    model: String,
    strategy: String,
    route_latency_ms: i64,
    route: String,
    ordinal_tail_shadow: Option<serde_json::Value>,
}

pub(super) struct PersistArgs<'a> {
    pub(super) state: &'a AppState,
    pub(super) auth: &'a AuthContext,
    pub(super) headers: &'a HeaderMap,
    pub(super) provider: &'a str,
    pub(super) model: &'a str,
    pub(super) strategy: &'a str,
    pub(super) latency_ms: u64,
    pub(super) route: &'a str,
    pub(super) ordinal_tail_shadow: Option<serde_json::Value>,
}

pub(super) fn stream_persist_ctx(args: PersistArgs<'_>) -> StreamPersistCtx {
    StreamPersistCtx {
        sink: args.state.telemetry.clone(),
        analytics: args.state.analytics.clone(),
        installation_id: args.auth.installation_id,
        api_key_id: args.auth.api_key_id,
        session_id: session_id_from_headers(args.headers),
        provider: args.provider.to_string(),
        model: args.model.to_string(),
        strategy: args.strategy.to_string(),
        route_latency_ms: args.latency_ms as i64,
        route: args.route.to_string(),
        ordinal_tail_shadow: args.ordinal_tail_shadow,
    }
}

pub(super) fn persist_request_telemetry(args: PersistArgs<'_>, status_code: Option<i32>) {
    let Some(sink) = args.state.telemetry.clone() else {
        return;
    };
    let mut row = TelemetryRecord::request(
        args.auth.installation_id,
        Some(args.auth.api_key_id),
        session_id_from_headers(args.headers),
        args.provider.to_string(),
        args.model.to_string(),
        args.strategy.to_string(),
    );
    row.route_latency_ms = Some(args.latency_ms as i64);
    row.status_code = status_code;
    row.ordinal_tail_shadow = args.ordinal_tail_shadow;
    let Some(handle) = tokio::runtime::Handle::try_current().ok() else {
        tracing::warn!("no tokio runtime; dropping request telemetry persist");
        return;
    };
    handle.spawn(async move {
        if let Err(err) = sink.record(row).await {
            tracing::warn!(error = %err, "failed to persist request telemetry");
        }
    });
}

pub(super) fn spawn_stream_telemetry(
    persist: StreamPersistCtx,
    telemetry: StreamTelemetry,
    records: u64,
) {
    if records == 0 {
        return;
    }
    let usage = telemetry.usage.unwrap_or_default();
    let input_tokens = i32::try_from(usage.input_tokens).unwrap_or(i32::MAX);
    let output_tokens = i32::try_from(usage.output_tokens).unwrap_or(i32::MAX);
    let cost_micros = estimate_stream_cost_micros(&persist.model, &persist.provider, &usage);
    let ttft_ms = telemetry
        .ttft
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX));

    crate::analytics::emit_request_completed(
        &persist.analytics,
        &persist.api_key_id.to_string(),
        crate::analytics::request_completed_props(
            persist.model.clone(),
            persist.provider.clone(),
            200,
            true,
            false,
            persist.route_latency_ms.max(0) as u64,
            usage.input_tokens,
            usage.output_tokens,
            cost_micros,
            Some(persist.route.clone()),
        ),
    );

    let Some(sink) = persist.sink.clone() else {
        return;
    };
    let Some(handle) = tokio::runtime::Handle::try_current().ok() else {
        tracing::warn!("no tokio runtime; dropping SSE stream telemetry persist");
        return;
    };
    handle.spawn(async move {
        let mut row = TelemetryRecord::request(
            persist.installation_id,
            Some(persist.api_key_id),
            persist.session_id,
            persist.provider,
            persist.model,
            persist.strategy,
        );
        row.route_latency_ms = Some(persist.route_latency_ms);
        row.ttft_ms = ttft_ms;
        row.input_tokens = input_tokens;
        row.output_tokens = output_tokens;
        row.cost_micros = cost_micros;
        row.status_code = Some(200);
        row.ordinal_tail_shadow = persist.ordinal_tail_shadow;
        if let Err(err) = sink.record(row).await {
            tracing::warn!(error = %err, "failed to persist SSE stream telemetry");
        }
    });
}

pub(super) fn estimate_stream_cost_micros(model: &str, provider: &str, usage: &StreamUsage) -> i64 {
    let catalog = router_core::StaticCatalog;
    let Some(entry) = catalog.by_id(model) else {
        return 0;
    };
    // Exact provider match only — no primary-binding fallback (keeps `==` vs `!=`
    // distinguishable under mutation testing).
    let Some(binding) = entry.providers.iter().find(|b| b.provider == provider) else {
        return 0;
    };
    let input = i64::try_from(usage.input_tokens).unwrap_or(i64::MAX);
    let output = i64::try_from(usage.output_tokens).unwrap_or(i64::MAX);
    add_cost_micros(
        binding.price.input_cost_micros(input),
        binding.price.output_cost_micros(output),
    )
}

pub(super) fn emit_nonstream_completed(
    state: &AppState,
    auth: &AuthContext,
    model: &str,
    provider: &str,
    latency_ms: u64,
    route: &str,
) {
    crate::analytics::emit_request_completed_for_auth(
        &state.analytics,
        auth,
        crate::analytics::request_completed_props(
            model,
            provider,
            200,
            false,
            false,
            latency_ms,
            0,
            0,
            0,
            Some(route.to_string()),
        ),
    );
}

pub(super) fn chrono_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
