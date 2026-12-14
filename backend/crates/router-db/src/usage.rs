//! Read models for admin usage dashboard views.

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

use crate::{DbError, DbPool};

/// Daily aggregate from `router.usage_by_day`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, sqlx::FromRow)]
pub struct UsageByDayRow {
    pub day: NaiveDate,
    pub request_count: i64,
    pub cost_micros: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub failover_count: i64,
}

/// Per-model aggregate from `router.usage_by_model`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, sqlx::FromRow)]
pub struct UsageByModelRow {
    pub model: String,
    pub request_count: i64,
    pub cost_micros: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
}

/// Per-provider aggregate from `router.usage_by_provider`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, sqlx::FromRow)]
pub struct UsageByProviderRow {
    pub provider: String,
    pub request_count: i64,
    pub cost_micros: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
}

/// Overall failover rate from `router.usage_failover_rate`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, sqlx::FromRow)]
pub struct UsageFailoverRow {
    pub request_count: i64,
    pub failover_count: i64,
    pub failover_rate: f64,
}

impl Default for UsageFailoverRow {
    fn default() -> Self {
        Self {
            request_count: 0,
            failover_count: 0,
            failover_rate: 0.0,
        }
    }
}

/// Combined payload for `GET /admin/v1/metrics/usage`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UsageDashboard {
    pub by_day: Vec<UsageByDayRow>,
    pub by_model: Vec<UsageByModelRow>,
    pub by_provider: Vec<UsageByProviderRow>,
    pub failover: UsageFailoverRow,
}

impl UsageDashboard {
    #[must_use]
    pub fn empty() -> Self {
        Self {
            by_day: Vec::new(),
            by_model: Vec::new(),
            by_provider: Vec::new(),
            failover: UsageFailoverRow::default(),
        }
    }
}

/// Load the usage dashboard from SQL views.
pub async fn fetch_usage_dashboard(pool: &DbPool) -> Result<UsageDashboard, DbError> {
    let by_day = sqlx::query_as::<_, UsageByDayRow>(
        r#"
        SELECT day, request_count, cost_micros, input_tokens, output_tokens, failover_count
        FROM router.usage_by_day
        ORDER BY day DESC
        LIMIT 90
        "#,
    )
    .fetch_all(pool)
    .await?;

    let by_model = sqlx::query_as::<_, UsageByModelRow>(
        r#"
        SELECT model, request_count, cost_micros, input_tokens, output_tokens
        FROM router.usage_by_model
        ORDER BY cost_micros DESC, request_count DESC, model ASC
        LIMIT 100
        "#,
    )
    .fetch_all(pool)
    .await?;

    let by_provider = sqlx::query_as::<_, UsageByProviderRow>(
        r#"
        SELECT provider, request_count, cost_micros, input_tokens, output_tokens
        FROM router.usage_by_provider
        ORDER BY cost_micros DESC, request_count DESC, provider ASC
        LIMIT 100
        "#,
    )
    .fetch_all(pool)
    .await?;

    let failover = sqlx::query_as::<_, UsageFailoverRow>(
        r#"
        SELECT request_count, failover_count, failover_rate
        FROM router.usage_failover_rate
        "#,
    )
    .fetch_optional(pool)
    .await?
    .unwrap_or_default();

    Ok(UsageDashboard {
        by_day,
        by_model,
        by_provider,
        failover,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        connect, create_api_key, create_installation, run_migrations, CreateApiKey,
        CreateInstallation, PostgresTelemetrySink,
    };
    use router_telemetry::{TelemetryRecord, TelemetrySink};
    use uuid::Uuid;

    async fn setup_pool() -> Option<DbPool> {
        let Ok(url) = std::env::var("DATABASE_URL") else {
            eprintln!("skipping usage db integration test: DATABASE_URL unset");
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

    #[tokio::test]
    async fn usage_views_aggregate_requests_cost_and_failover_when_postgres_available() {
        let Some(pool) = setup_pool().await else {
            return;
        };

        let views: Vec<(String,)> = sqlx::query_as(
            r#"
            SELECT viewname FROM pg_views
            WHERE schemaname = 'router'
              AND viewname IN (
                'usage_by_day', 'usage_by_model', 'usage_by_provider', 'usage_failover_rate'
              )
            ORDER BY viewname
            "#,
        )
        .fetch_all(&pool)
        .await
        .expect("list views");
        assert_eq!(
            views.iter().map(|v| v.0.as_str()).collect::<Vec<_>>(),
            [
                "usage_by_day",
                "usage_by_model",
                "usage_by_provider",
                "usage_failover_rate"
            ]
        );

        let installation = create_installation(
            &pool,
            CreateInstallation {
                external_id: "usage-dash".into(),
                name: "Usage".into(),
                created_by: Some("usage-test".into()),
            },
        )
        .await
        .expect("installation");
        let key = create_api_key(
            &pool,
            CreateApiKey {
                installation_id: installation.id,
                external_id: "usage-dash".into(),
                name: Some("Usage".into()),
                key_prefix: "rk_usage0".into(),
                key_hash: "c".repeat(64),
                key_suffix: "dash".into(),
                scope: "routing".into(),
                created_by: Some("usage-test".into()),
            },
        )
        .await
        .expect("api key");

        let sink = PostgresTelemetrySink::new(pool.clone());
        let mut ok = TelemetryRecord::request(
            installation.id,
            Some(key.id),
            "sess-usage",
            "anthropic",
            "claude-haiku-4-5",
            "stub",
        );
        ok.cost_micros = 1_000_000;
        ok.input_tokens = 10;
        ok.output_tokens = 5;
        ok.status_code = Some(200);
        sink.record(ok).await.expect("record ok");

        let mut failover = TelemetryRecord::request(
            installation.id,
            Some(key.id),
            "sess-usage",
            "openai",
            "gpt-4.1-mini",
            "stub",
        );
        failover.request_id = Uuid::new_v4().to_string();
        failover.trace_id = Uuid::new_v4().to_string();
        failover.cost_micros = 2_000_000;
        failover.input_tokens = 20;
        failover.output_tokens = 8;
        failover.status_code = Some(500);
        sink.record(failover).await.expect("record failover row");

        // Mark failover flags on the second row (insert path does not set them yet).
        sqlx::query(
            r#"
            UPDATE router.model_router_request_telemetry
            SET failover_used = TRUE, failover_attempted = TRUE
            WHERE decision_model = 'gpt-4.1-mini'
            "#,
        )
        .execute(&pool)
        .await
        .expect("mark failover");

        let dash = fetch_usage_dashboard(&pool).await.expect("dashboard");
        assert_eq!(dash.failover.request_count, 2);
        assert_eq!(dash.failover.failover_count, 1);
        assert!((dash.failover.failover_rate - 0.5).abs() < f64::EPSILON);
        assert_eq!(dash.by_day.len(), 1);
        assert_eq!(dash.by_day[0].request_count, 2);
        assert_eq!(dash.by_day[0].cost_micros, 3_000_000);
        assert_eq!(dash.by_day[0].failover_count, 1);

        let models: Vec<_> = dash.by_model.iter().map(|m| m.model.as_str()).collect();
        assert!(models.contains(&"claude-haiku-4-5"));
        assert!(models.contains(&"gpt-4.1-mini"));

        let providers: Vec<_> = dash
            .by_provider
            .iter()
            .map(|p| p.provider.as_str())
            .collect();
        assert!(providers.contains(&"anthropic"));
        assert!(providers.contains(&"openai"));
    }
}
