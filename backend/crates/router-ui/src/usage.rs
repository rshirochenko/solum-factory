//! Usage dashboard store port (Postgres views or empty in-memory).

use async_trait::async_trait;
use router_db::{fetch_usage_dashboard, DbPool, UsageDashboard};

use crate::error::UiError;

/// Persistence port for `GET /admin/v1/metrics/usage`.
#[async_trait]
pub trait UsageStore: Send + Sync {
    async fn usage_dashboard(&self) -> Result<UsageDashboard, UiError>;
}

/// Returns empty aggregates when Postgres is not configured.
#[derive(Debug, Default, Clone, Copy)]
pub struct EmptyUsageStore;

#[async_trait]
impl UsageStore for EmptyUsageStore {
    async fn usage_dashboard(&self) -> Result<UsageDashboard, UiError> {
        Ok(UsageDashboard::empty())
    }
}

/// Reads `router.usage_*` views via sqlx.
#[derive(Debug, Clone)]
pub struct PostgresUsageStore {
    pool: DbPool,
}

impl PostgresUsageStore {
    #[must_use]
    pub fn new(pool: DbPool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl UsageStore for PostgresUsageStore {
    async fn usage_dashboard(&self) -> Result<UsageDashboard, UiError> {
        fetch_usage_dashboard(&self.pool)
            .await
            .map_err(|err| UiError::Store(err.to_string()))
    }
}
