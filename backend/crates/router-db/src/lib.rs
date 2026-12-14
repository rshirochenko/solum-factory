//! Database pool helpers and sqlx migrations for Solum.

pub mod auth;
pub mod error;
pub mod pins;
pub mod telemetry;
pub mod usage;

pub use auth::{
    create_api_key, create_api_key_tx, create_installation, ensure_installation,
    find_installation_by_external_id_name, get_active_api_key_with_installation_by_hash,
    mark_api_key_used, soft_delete_api_keys_for_installation,
    soft_delete_api_keys_for_installation_tx, ApiKey, ApiKeyWithInstallation, CreateApiKey,
    CreateInstallation, DbAuthStore, Installation,
};
pub use error::DbError;
pub use pins::{CachedSessionPinStore, PostgresSessionPinStore};
pub use telemetry::PostgresTelemetrySink;
pub use usage::{
    fetch_usage_dashboard, UsageByDayRow, UsageByModelRow, UsageByProviderRow, UsageDashboard,
    UsageFailoverRow,
};

use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;
use tracing::info;

/// Shared Postgres pool handle.
pub type DbPool = PgPool;

/// Embedded Solum migrations from `backend/db/migrations` (sqlx path relative to this crate).
pub fn migrator() -> sqlx::migrate::Migrator {
    sqlx::migrate!("../../db/migrations")
}

/// Connect a pool using `DATABASE_URL` (or equivalent connection string).
///
/// Forces `search_path=public` so sqlx's `_sqlx_migrations` table is not
/// created under schema `router` when the DB role name matches that schema
/// (Postgres default `"$user", public`).
pub async fn connect(database_url: &str) -> Result<DbPool, DbError> {
    let pool = PgPoolOptions::new()
        .max_connections(10)
        .after_connect(|conn, _meta| {
            Box::pin(async move {
                sqlx::query("SELECT set_config('search_path', 'public', false)")
                    .execute(conn)
                    .await?;
                Ok(())
            })
        })
        .connect(database_url)
        .await?;
    Ok(pool)
}

/// Connect and apply all pending sqlx migrations.
pub async fn connect_and_migrate(database_url: &str) -> Result<DbPool, DbError> {
    let pool = connect(database_url).await?;
    run_migrations(&pool).await?;
    Ok(pool)
}

/// Apply pending migrations against an existing pool.
pub async fn run_migrations(pool: &DbPool) -> Result<(), DbError> {
    migrator().run(pool).await?;
    info!("sqlx migrations applied");
    Ok(())
}

/// Ping Postgres (`SELECT 1`) for readiness / startup probes.
pub async fn ping(pool: &DbPool) -> Result<(), DbError> {
    sqlx::query("SELECT 1").execute(pool).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrator_embeds_exactly_one_version() {
        let migrator = migrator();
        let mut versions: Vec<_> = migrator.iter().map(|m| m.version).collect();
        versions.sort_unstable();
        versions.dedup();
        assert_eq!(versions, vec![1], "Solum ships a single squashed baseline");

        let up = migrator
            .iter()
            .find(|m| m.migration_type.is_up_migration())
            .expect("up migration");
        let down = migrator
            .iter()
            .find(|m| m.migration_type.is_down_migration())
            .expect("down migration");
        assert!(
            up.description.contains("solum init"),
            "unexpected up description: {}",
            up.description
        );
        assert!(
            !down.sql.as_str().trim().is_empty(),
            "down migration SQL must not be empty"
        );
    }

    #[tokio::test]
    async fn migrate_up_and_down_against_postgres_when_available() {
        let Ok(url) = std::env::var("DATABASE_URL") else {
            eprintln!("skipping migrate integration test: DATABASE_URL unset");
            return;
        };

        let pool = connect(&url).await.expect("connect");
        // Fresh bookkeeping if a prior failed run left rows behind.
        let _ = sqlx::query("DROP TABLE IF EXISTS _sqlx_migrations")
            .execute(&pool)
            .await;
        let _ = sqlx::query("DROP SCHEMA IF EXISTS router CASCADE")
            .execute(&pool)
            .await;

        run_migrations(&pool).await.expect("migrate up");
        ping(&pool).await.expect("ping");

        let tables: Vec<(String,)> = sqlx::query_as(
            "SELECT tablename FROM pg_tables WHERE schemaname = 'router' ORDER BY tablename",
        )
        .fetch_all(&pool)
        .await
        .expect("list tables");

        let names: Vec<&str> = tables.iter().map(|t| t.0.as_str()).collect();
        for required in [
            "model_router_installations",
            "model_router_api_keys",
            "model_router_external_api_keys",
            "session_pins",
            "model_router_request_telemetry",
            "model_router_users",
        ] {
            assert!(
                names.contains(&required),
                "missing allowlisted table {required}; have {names:?}"
            );
        }

        let views: Vec<(String,)> = sqlx::query_as(
            r#"
            SELECT viewname FROM pg_views
            WHERE schemaname = 'router'
              AND viewname LIKE 'usage_%'
            ORDER BY viewname
            "#,
        )
        .fetch_all(&pool)
        .await
        .expect("list usage views");
        let view_names: Vec<&str> = views.iter().map(|v| v.0.as_str()).collect();
        for required in [
            "usage_by_day",
            "usage_by_model",
            "usage_by_provider",
            "usage_failover_rate",
        ] {
            assert!(
                view_names.contains(&required),
                "missing usage view {required}; have {view_names:?}"
            );
        }
        for forbidden in [
            "organization_credit_ledger",
            "agreement_shadow_states",
            "serving_request_attribution",
            "model_router_subscription_accounts",
            "subscriber_entitlements",
        ] {
            assert!(
                !names.contains(&forbidden),
                "managed-only table {forbidden} must not appear"
            );
        }

        migrator().undo(&pool, 0).await.expect("migrate down");

        let remaining: Vec<(String,)> = sqlx::query_as(
            "SELECT tablename FROM pg_tables WHERE schemaname = 'router' ORDER BY tablename",
        )
        .fetch_all(&pool)
        .await
        .expect("list after down");
        assert!(
            remaining.is_empty(),
            "down migration must drop Solum tables; remaining {remaining:?}"
        );
    }
}
