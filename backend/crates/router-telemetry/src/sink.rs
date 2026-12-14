//! Telemetry record shape, sink port, and in-memory test adapter.

use std::collections::BTreeMap;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

/// Convert USD micros (1 USD = 1_000_000) to a floating USD amount.
pub fn cost_micros_to_usd(micros: i64) -> f64 {
    micros as f64 / 1_000_000.0
}

/// Errors from [`TelemetrySink`] adapters.
#[derive(Debug, Error)]
pub enum TelemetryError {
    #[error("telemetry store unavailable")]
    Unavailable,

    #[error("telemetry error: {0}")]
    Failed(String),
}

/// Domain row matching the Solum subset of `router.model_router_request_telemetry`.
///
/// Persistence adapters map these fields onto the squashed schema
/// (`decision_provider` / `decision_model` / `upstream_status_code` /
/// `error_class` / `actual_*_cost_usd`, plus required span identity columns).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TelemetryRecord {
    pub installation_id: Uuid,
    pub api_key_id: Option<Uuid>,
    pub session_id: String,
    pub provider: String,
    pub model: String,
    pub strategy: String,
    pub route_latency_ms: Option<i64>,
    pub upstream_latency_ms: Option<i64>,
    pub ttft_ms: Option<i64>,
    pub input_tokens: i32,
    pub output_tokens: i32,
    /// Total request cost in USD micros (1 USD = 1_000_000 micros).
    pub cost_micros: i64,
    pub status_code: Option<i32>,
    pub error_code: Option<String>,
    pub created_at: DateTime<Utc>,
    /// Unique per `(installation_id, span_type)` for the DB unique index.
    pub request_id: String,
    /// Span kind; defaults to `"request"` via [`TelemetryRecord::request`].
    pub span_type: String,
    pub trace_id: String,
    /// Optional ordinal-tail shadow JSON (upstream `ordinal_tail_shadow`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ordinal_tail_shadow: Option<serde_json::Value>,
}

impl TelemetryRecord {
    /// Build a request-span record with generated `request_id` / `trace_id`.
    #[must_use]
    pub fn request(
        installation_id: Uuid,
        api_key_id: Option<Uuid>,
        session_id: impl Into<String>,
        provider: impl Into<String>,
        model: impl Into<String>,
        strategy: impl Into<String>,
    ) -> Self {
        let request_id = Uuid::new_v4().to_string();
        Self {
            installation_id,
            api_key_id,
            session_id: session_id.into(),
            provider: provider.into(),
            model: model.into(),
            strategy: strategy.into(),
            route_latency_ms: None,
            upstream_latency_ms: None,
            ttft_ms: None,
            input_tokens: 0,
            output_tokens: 0,
            cost_micros: 0,
            status_code: None,
            error_code: None,
            created_at: Utc::now(),
            request_id: request_id.clone(),
            span_type: "request".to_string(),
            trace_id: request_id,
            ordinal_tail_shadow: None,
        }
    }
}

/// Per-model breakdown inside a session cost aggregate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionModelCost {
    pub provider: String,
    pub model: String,
    pub cost_micros: i64,
    pub request_count: u64,
    pub input_tokens: i64,
    pub output_tokens: i64,
}

/// Aggregated cost for `GET /v1/sessions/:id/cost`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionCostSummary {
    pub session_id: String,
    pub cost_micros: i64,
    /// Floating USD (`cost_micros / 1e6`).
    pub cost_usd: f64,
    /// Stable decimal string for clients that prefer exact display.
    pub cost_usd_str: String,
    pub request_count: u64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub models: Vec<SessionModelCost>,
}

impl SessionCostSummary {
    /// Empty / zero-cost summary for an unknown or unauthorized session view.
    #[must_use]
    pub fn empty(session_id: impl Into<String>) -> Self {
        let session_id = session_id.into();
        Self {
            session_id,
            cost_micros: 0,
            cost_usd: 0.0,
            cost_usd_str: format_cost_usd_str(0),
            request_count: 0,
            input_tokens: 0,
            output_tokens: 0,
            models: Vec::new(),
        }
    }

    /// Build a summary from already-filtered records.
    #[must_use]
    pub fn from_records(session_id: &str, records: &[TelemetryRecord]) -> Self {
        let mut cost_micros: i64 = 0;
        let mut input_tokens: i64 = 0;
        let mut output_tokens: i64 = 0;
        let mut models: BTreeMap<(String, String), SessionModelCost> = BTreeMap::new();

        for row in records {
            cost_micros = accumulate_cost_micros(cost_micros, row.cost_micros);
            input_tokens = input_tokens.saturating_add(i64::from(row.input_tokens));
            output_tokens = output_tokens.saturating_add(i64::from(row.output_tokens));

            let entry = models
                .entry((row.provider.clone(), row.model.clone()))
                .or_insert_with(|| SessionModelCost {
                    provider: row.provider.clone(),
                    model: row.model.clone(),
                    cost_micros: 0,
                    request_count: 0,
                    input_tokens: 0,
                    output_tokens: 0,
                });
            entry.cost_micros = accumulate_cost_micros(entry.cost_micros, row.cost_micros);
            entry.request_count = entry.request_count.saturating_add(1);
            entry.input_tokens = entry
                .input_tokens
                .saturating_add(i64::from(row.input_tokens));
            entry.output_tokens = entry
                .output_tokens
                .saturating_add(i64::from(row.output_tokens));
        }

        Self {
            session_id: session_id.to_string(),
            cost_micros,
            cost_usd: cost_micros_to_usd(cost_micros),
            cost_usd_str: format_cost_usd_str(cost_micros),
            request_count: records.len() as u64,
            input_tokens,
            output_tokens,
            models: models.into_values().collect(),
        }
    }
}

/// Absolute whole/frac USD-micros parts (`1 USD = 1_000_000 micros`).
///
/// Shared by [`format_cost_usd_str`] and the Kani well-formedness proof so the
/// harness cannot drift from the formatter.
#[must_use]
pub fn cost_usd_abs_parts(micros: i64) -> (u64, u64) {
    let abs = micros.unsigned_abs();
    (abs / 1_000_000, abs % 1_000_000)
}

/// Saturating session cost accumulator used by [`SessionCostSummary::from_records`].
#[must_use]
pub fn accumulate_cost_micros(acc: i64, delta: i64) -> i64 {
    acc.saturating_add(delta)
}

/// Format USD micros as a fixed 6-decimal string (e.g. `1.500000`).
#[must_use]
pub fn format_cost_usd_str(micros: i64) -> String {
    let sign = if micros < 0 { "-" } else { "" };
    let (whole, frac) = cost_usd_abs_parts(micros);
    format!("{sign}{whole}.{frac:06}")
}

/// Persistence / export port for request telemetry and session cost queries.
#[async_trait]
pub trait TelemetrySink: Send + Sync {
    /// Persist one telemetry span (including `route_latency_ms` when set).
    async fn record(&self, record: TelemetryRecord) -> Result<(), TelemetryError>;

    /// Aggregate cost for `session_id`, scoped to the caller's installation + API key.
    async fn session_cost(
        &self,
        installation_id: Uuid,
        api_key_id: Uuid,
        session_id: &str,
    ) -> Result<SessionCostSummary, TelemetryError>;
}

/// In-memory sink for unit tests and DB-less smoke paths.
#[derive(Debug, Default)]
pub struct InMemoryTelemetrySink {
    inner: tokio::sync::RwLock<Vec<TelemetryRecord>>,
}

impl InMemoryTelemetrySink {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Snapshot of recorded rows (test helper).
    pub async fn records(&self) -> Vec<TelemetryRecord> {
        self.inner.read().await.clone()
    }
}

#[async_trait]
impl TelemetrySink for InMemoryTelemetrySink {
    async fn record(&self, record: TelemetryRecord) -> Result<(), TelemetryError> {
        self.inner.write().await.push(record);
        Ok(())
    }

    async fn session_cost(
        &self,
        installation_id: Uuid,
        api_key_id: Uuid,
        session_id: &str,
    ) -> Result<SessionCostSummary, TelemetryError> {
        let guard = self.inner.read().await;
        let filtered: Vec<TelemetryRecord> = guard
            .iter()
            .filter(|row| {
                row.installation_id == installation_id
                    && row.session_id == session_id
                    && row.api_key_id == Some(api_key_id)
                    // Only request spans contribute to session cost (avoid
                    // double-counting if later stages write nested spans).
                    && row.span_type == "request"
            })
            .cloned()
            .collect();
        Ok(SessionCostSummary::from_records(session_id, &filtered))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_record(
        installation_id: Uuid,
        api_key_id: Uuid,
        session_id: &str,
        route_latency_ms: i64,
        cost_micros: i64,
    ) -> TelemetryRecord {
        let mut row = TelemetryRecord::request(
            installation_id,
            Some(api_key_id),
            session_id,
            "openai",
            "gpt-4.1-mini",
            "stub",
        );
        row.route_latency_ms = Some(route_latency_ms);
        row.input_tokens = 10;
        row.output_tokens = 5;
        row.cost_micros = cost_micros;
        row.status_code = Some(200);
        row
    }

    #[tokio::test]
    async fn records_route_latency_ms() {
        let sink = InMemoryTelemetrySink::new();
        let installation = Uuid::from_u128(1);
        let key = Uuid::from_u128(2);
        let row = sample_record(installation, key, "sess-a", 42, 1_500);

        sink.record(row).await.unwrap();

        let stored = sink.records().await;
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].route_latency_ms, Some(42));
        assert_eq!(stored[0].cost_micros, 1_500);
    }

    #[tokio::test]
    async fn session_cost_scopes_to_installation_and_key() {
        let sink = InMemoryTelemetrySink::new();
        let inst_a = Uuid::from_u128(10);
        let inst_b = Uuid::from_u128(11);
        let key_a = Uuid::from_u128(20);
        let key_b = Uuid::from_u128(21);

        sink.record(sample_record(
            inst_a,
            key_a,
            "shared-session",
            10,
            1_000_000,
        ))
        .await
        .unwrap();
        sink.record(sample_record(inst_a, key_a, "shared-session", 12, 500_000))
            .await
            .unwrap();
        // Same session id, different installation — must not leak.
        sink.record(sample_record(
            inst_b,
            key_b,
            "shared-session",
            99,
            9_000_000,
        ))
        .await
        .unwrap();
        // Same installation, different API key — must not leak.
        sink.record(sample_record(
            inst_a,
            key_b,
            "shared-session",
            11,
            7_000_000,
        ))
        .await
        .unwrap();

        let cost = sink
            .session_cost(inst_a, key_a, "shared-session")
            .await
            .unwrap();
        assert_eq!(cost.request_count, 2);
        assert_eq!(cost.cost_micros, 1_500_000);
        assert!((cost.cost_usd - 1.5).abs() < f64::EPSILON);
        assert_eq!(cost.cost_usd_str, "1.500000");
        assert_eq!(cost.input_tokens, 20);
        assert_eq!(cost.output_tokens, 10);
        assert_eq!(cost.models.len(), 1);
        assert_eq!(cost.models[0].model, "gpt-4.1-mini");

        let other = sink
            .session_cost(inst_b, key_a, "shared-session")
            .await
            .unwrap();
        assert_eq!(other.request_count, 0);
        assert_eq!(other.cost_micros, 0);
    }

    #[test]
    fn format_cost_usd_str_pads_fraction() {
        assert_eq!(format_cost_usd_str(0), "0.000000");
        assert_eq!(format_cost_usd_str(1), "0.000001");
        assert_eq!(format_cost_usd_str(1_000_000), "1.000000");
        assert_eq!(format_cost_usd_str(-2_500_000), "-2.500000");
    }
}

#[cfg(kani)]
mod kani_proofs {
    use super::*;

    /// Integer-only shape check via the production splitter (avoids `format!`
    /// in CBMC — string formatting blows the unwind budget).
    #[kani::proof]
    fn cost_usd_parts_are_well_formed() {
        let micros: i64 = kani::any();
        let (_whole, frac) = cost_usd_abs_parts(micros);
        assert!(frac < 1_000_000);
    }

    #[kani::proof]
    fn saturating_session_add_stays_nonneg() {
        let a: i64 = kani::any();
        let b: i64 = kani::any();
        kani::assume(a >= 0);
        kani::assume(b >= 0);
        let sum = accumulate_cost_micros(a, b);
        assert!(sum >= 0);
        assert!(sum >= a);
        assert!(sum >= b);
    }
}
