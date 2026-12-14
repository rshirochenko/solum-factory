//! Postgres [`TelemetrySink`] adapter for `router.model_router_request_telemetry`.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use router_telemetry::{
    cost_micros_to_usd, format_cost_usd_str, SessionCostSummary, SessionModelCost, TelemetryError,
    TelemetryRecord, TelemetrySink,
};
use sqlx::types::Uuid as SqlxUuid;
use uuid::Uuid;

use crate::DbPool;

/// Postgres-backed telemetry sink.
#[derive(Debug, Clone)]
pub struct PostgresTelemetrySink {
    pool: DbPool,
}

impl PostgresTelemetrySink {
    #[must_use]
    pub fn new(pool: DbPool) -> Self {
        Self { pool }
    }

    pub fn pool(&self) -> &DbPool {
        &self.pool
    }
}

#[derive(Debug, sqlx::FromRow)]
struct SessionCostTotalsRow {
    cost_micros: i64,
    request_count: i64,
    input_tokens: i64,
    output_tokens: i64,
}

#[derive(Debug, sqlx::FromRow)]
struct SessionModelCostRow {
    provider: Option<String>,
    model: Option<String>,
    cost_micros: i64,
    request_count: i64,
    input_tokens: i64,
    output_tokens: i64,
}

fn map_err(err: sqlx::Error) -> TelemetryError {
    TelemetryError::Failed(err.to_string())
}

#[async_trait]
impl TelemetrySink for PostgresTelemetrySink {
    async fn record(&self, record: TelemetryRecord) -> Result<(), TelemetryError> {
        let installation_id = SqlxUuid::from_bytes(*record.installation_id.as_bytes());
        let api_key_id = record
            .api_key_id
            .map(|id| SqlxUuid::from_bytes(*id.as_bytes()));
        let timestamp: DateTime<Utc> = record.created_at;

        // Map domain `cost_micros` onto the schema's actual_*_cost_usd BIGINT
        // columns (USD micros despite the `_usd` suffix — matches catalog helpers).
        sqlx::query(
            r#"
            INSERT INTO router.model_router_request_telemetry (
              installation_id,
              request_id,
              span_type,
              trace_id,
              timestamp,
              requested_model,
              decision_model,
              decision_provider,
              input_tokens,
              output_tokens,
              actual_input_cost_usd,
              actual_output_cost_usd,
              route_latency_ms,
              upstream_latency_ms,
              ttft_ms,
              upstream_status_code,
              created_at,
              session_id,
              api_key_id,
              strategy,
              effective_strategy,
              error_class,
              ordinal_tail_shadow
            ) VALUES (
              $1, $2, $3, $4, $5,
              $6, $6, $7,
              $8, $9,
              $10, 0,
              $11, $12, $13,
              $14, $15,
              $16, $17, $18, $18, $19,
              $20
            )
            "#,
        )
        .bind(installation_id)
        .bind(&record.request_id)
        .bind(&record.span_type)
        .bind(&record.trace_id)
        .bind(timestamp)
        .bind(&record.model)
        .bind(&record.provider)
        .bind(record.input_tokens)
        .bind(record.output_tokens)
        .bind(record.cost_micros)
        .bind(record.route_latency_ms)
        .bind(record.upstream_latency_ms)
        .bind(record.ttft_ms)
        .bind(record.status_code)
        .bind(record.created_at)
        .bind(&record.session_id)
        .bind(api_key_id)
        .bind(&record.strategy)
        .bind(record.error_code.as_deref())
        .bind(record.ordinal_tail_shadow.clone())
        .execute(&self.pool)
        .await
        .map_err(map_err)?;

        Ok(())
    }

    async fn session_cost(
        &self,
        installation_id: Uuid,
        api_key_id: Uuid,
        session_id: &str,
    ) -> Result<SessionCostSummary, TelemetryError> {
        let installation_id = SqlxUuid::from_bytes(*installation_id.as_bytes());
        let api_key_id = SqlxUuid::from_bytes(*api_key_id.as_bytes());

        // Strict scope: caller's installation_id AND api_key_id only.
        let totals = sqlx::query_as::<_, SessionCostTotalsRow>(
            r#"
            SELECT
              COALESCE(SUM(
                COALESCE(actual_input_cost_usd, 0) + COALESCE(actual_output_cost_usd, 0)
              ), 0)::BIGINT AS cost_micros,
              COUNT(*)::BIGINT AS request_count,
              COALESCE(SUM(COALESCE(input_tokens, 0)), 0)::BIGINT AS input_tokens,
              COALESCE(SUM(COALESCE(output_tokens, 0)), 0)::BIGINT AS output_tokens
            FROM router.model_router_request_telemetry
            WHERE installation_id = $1
              AND api_key_id = $2
              AND session_id = $3
              AND span_type = 'request'
            "#,
        )
        .bind(installation_id)
        .bind(api_key_id)
        .bind(session_id)
        .fetch_one(&self.pool)
        .await
        .map_err(map_err)?;

        let model_rows = sqlx::query_as::<_, SessionModelCostRow>(
            r#"
            SELECT
              decision_provider AS provider,
              decision_model AS model,
              COALESCE(SUM(
                COALESCE(actual_input_cost_usd, 0) + COALESCE(actual_output_cost_usd, 0)
              ), 0)::BIGINT AS cost_micros,
              COUNT(*)::BIGINT AS request_count,
              COALESCE(SUM(COALESCE(input_tokens, 0)), 0)::BIGINT AS input_tokens,
              COALESCE(SUM(COALESCE(output_tokens, 0)), 0)::BIGINT AS output_tokens
            FROM router.model_router_request_telemetry
            WHERE installation_id = $1
              AND api_key_id = $2
              AND session_id = $3
              AND span_type = 'request'
            GROUP BY decision_provider, decision_model
            ORDER BY decision_provider NULLS LAST, decision_model NULLS LAST
            "#,
        )
        .bind(installation_id)
        .bind(api_key_id)
        .bind(session_id)
        .fetch_all(&self.pool)
        .await
        .map_err(map_err)?;

        let models = model_rows
            .into_iter()
            .map(|row| SessionModelCost {
                provider: row.provider.unwrap_or_default(),
                model: row.model.unwrap_or_default(),
                cost_micros: row.cost_micros,
                request_count: row.request_count.max(0) as u64,
                input_tokens: row.input_tokens,
                output_tokens: row.output_tokens,
            })
            .collect();

        Ok(SessionCostSummary {
            session_id: session_id.to_string(),
            cost_micros: totals.cost_micros,
            cost_usd: cost_micros_to_usd(totals.cost_micros),
            cost_usd_str: format_cost_usd_str(totals.cost_micros),
            request_count: totals.request_count.max(0) as u64,
            input_tokens: totals.input_tokens,
            output_tokens: totals.output_tokens,
            models,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        connect, create_api_key, create_installation, run_migrations, CreateApiKey,
        CreateInstallation,
    };
    use router_telemetry::TelemetrySink;

    async fn setup_pool() -> Option<DbPool> {
        let Ok(url) = std::env::var("DATABASE_URL") else {
            eprintln!("skipping telemetry db integration test: DATABASE_URL unset");
            return None;
        };
        let pool = connect(&url).await.expect("connect");
        let _ = sqlx::query("DROP TABLE IF EXISTS _sqlx_migrations")
            .execute(&pool)
            .await;
        let _ = sqlx::query("DROP SCHEMA IF EXISTS router CASCADE")
            .execute(&pool)
            .await;
        run_migrations(&pool).await.expect("migrate");
        Some(pool)
    }

    async fn seed_installation_key(
        pool: &DbPool,
        external_id: &str,
        name: &str,
        key_hash: &str,
    ) -> (Uuid, Uuid) {
        let installation = create_installation(
            pool,
            CreateInstallation {
                external_id: external_id.into(),
                name: name.into(),
                created_by: Some("telemetry-test".into()),
            },
        )
        .await
        .expect("installation");
        let key = create_api_key(
            pool,
            CreateApiKey {
                installation_id: installation.id,
                external_id: external_id.into(),
                name: Some(name.into()),
                key_prefix: "rk_test0".into(),
                key_hash: key_hash.into(),
                key_suffix: "zzzz".into(),
                scope: "routing".into(),
                created_by: Some("telemetry-test".into()),
            },
        )
        .await
        .expect("api key");
        (installation.id, key.id)
    }

    #[tokio::test]
    async fn persists_route_latency_and_scopes_session_cost_when_postgres_available() {
        let Some(pool) = setup_pool().await else {
            return;
        };
        let sink = PostgresTelemetrySink::new(pool.clone());

        let (inst_a, key_a) = seed_installation_key(&pool, "inst-a", "A", &"a".repeat(64)).await;
        let (inst_b, key_b) = seed_installation_key(&pool, "inst-b", "B", &"b".repeat(64)).await;

        let mut row = TelemetryRecord::request(
            inst_a,
            Some(key_a),
            "sess-shared",
            "anthropic",
            "claude-haiku-4-5",
            "stub",
        );
        row.route_latency_ms = Some(37);
        row.upstream_latency_ms = Some(120);
        row.ttft_ms = Some(45);
        row.input_tokens = 100;
        row.output_tokens = 20;
        row.cost_micros = 2_500_000;
        row.status_code = Some(200);
        sink.record(row).await.expect("record a");

        let mut foreign = TelemetryRecord::request(
            inst_b,
            Some(key_b),
            "sess-shared",
            "openai",
            "gpt-4.1-mini",
            "stub",
        );
        foreign.route_latency_ms = Some(99);
        foreign.cost_micros = 8_000_000;
        sink.record(foreign).await.expect("record b");

        let stored: (Option<i64>,) = sqlx::query_as(
            r#"
            SELECT route_latency_ms
            FROM router.model_router_request_telemetry
            WHERE installation_id = $1 AND session_id = $2
            "#,
        )
        .bind(SqlxUuid::from_bytes(*inst_a.as_bytes()))
        .bind("sess-shared")
        .fetch_one(&pool)
        .await
        .expect("select");
        assert_eq!(stored.0, Some(37));

        let cost = sink
            .session_cost(inst_a, key_a, "sess-shared")
            .await
            .expect("cost a");
        assert_eq!(cost.request_count, 1);
        assert_eq!(cost.cost_micros, 2_500_000);
        assert_eq!(cost.cost_usd_str, "2.500000");
        assert_eq!(cost.input_tokens, 100);
        assert_eq!(cost.output_tokens, 20);
        assert_eq!(cost.models.len(), 1);
        assert_eq!(cost.models[0].model, "claude-haiku-4-5");

        // Other installation must not see inst_a's spend for the same session id.
        let leaked = sink
            .session_cost(inst_b, key_b, "sess-shared")
            .await
            .expect("cost b");
        assert_eq!(leaked.request_count, 1);
        assert_eq!(leaked.cost_micros, 8_000_000);

        let cross = sink
            .session_cost(inst_a, key_b, "sess-shared")
            .await
            .expect("cross key");
        assert_eq!(cross.request_count, 0);
        assert_eq!(cross.cost_micros, 0);
    }
}
