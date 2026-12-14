//! Installations and API-key repository helpers.

use async_trait::async_trait;
use router_auth::{AuthError, AuthStore, ResolvedApiKey};
use sqlx::PgPool;
use uuid::Uuid;

use crate::error::DbError;

/// Active installation row used by auth / seed paths.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Installation {
    pub id: Uuid,
    pub external_id: String,
    pub name: String,
}

/// Active API key row (hash + display prefix/suffix; never plaintext).
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct ApiKey {
    pub id: Uuid,
    pub installation_id: Uuid,
    pub external_id: String,
    pub name: Option<String>,
    pub key_prefix: String,
    pub key_hash: String,
    pub key_suffix: String,
    pub scope: String,
}

/// Join result for bearer auth hot path.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct ApiKeyWithInstallation {
    pub api_key_id: Uuid,
    pub api_key_external_id: String,
    pub key_prefix: String,
    pub key_hash: String,
    pub key_suffix: String,
    pub scope: String,
    pub installation_id: Uuid,
    pub installation_external_id: String,
    pub installation_name: String,
}

/// Parameters for inserting an installation.
#[derive(Debug, Clone)]
pub struct CreateInstallation {
    pub external_id: String,
    pub name: String,
    pub created_by: Option<String>,
}

/// Parameters for inserting a hashed API key.
#[derive(Debug, Clone)]
pub struct CreateApiKey {
    pub installation_id: Uuid,
    pub external_id: String,
    pub name: Option<String>,
    pub key_prefix: String,
    pub key_hash: String,
    pub key_suffix: String,
    pub scope: String,
    pub created_by: Option<String>,
}

/// Insert a new installation and return it.
pub async fn create_installation(
    pool: &PgPool,
    params: CreateInstallation,
) -> Result<Installation, DbError> {
    let row = sqlx::query_as::<_, Installation>(
        r#"
        INSERT INTO router.model_router_installations (external_id, name, created_by)
        VALUES ($1, $2, $3)
        RETURNING id, external_id, name
        "#,
    )
    .bind(&params.external_id)
    .bind(&params.name)
    .bind(params.created_by.as_deref())
    .fetch_one(pool)
    .await?;
    Ok(row)
}

/// Find an active installation by external id + name.
pub async fn find_installation_by_external_id_name(
    pool: &PgPool,
    external_id: &str,
    name: &str,
) -> Result<Option<Installation>, DbError> {
    let row = sqlx::query_as::<_, Installation>(
        r#"
        SELECT id, external_id, name
        FROM router.model_router_installations
        WHERE external_id = $1
          AND name = $2
          AND deleted_at IS NULL
        "#,
    )
    .bind(external_id)
    .bind(name)
    .fetch_optional(pool)
    .await?;
    Ok(row)
}

/// Ensure the admin/dashboard installation exists (idempotent).
pub async fn ensure_installation(
    pool: &PgPool,
    params: CreateInstallation,
) -> Result<Installation, DbError> {
    if let Some(existing) =
        find_installation_by_external_id_name(pool, &params.external_id, &params.name).await?
    {
        return Ok(existing);
    }

    match create_installation(pool, params.clone()).await {
        Ok(created) => Ok(created),
        Err(err) => {
            // Concurrent seed: unique index may race; re-select.
            if let Some(existing) =
                find_installation_by_external_id_name(pool, &params.external_id, &params.name)
                    .await?
            {
                Ok(existing)
            } else {
                Err(err)
            }
        }
    }
}

/// Soft-delete all active API keys for an installation.
pub async fn soft_delete_api_keys_for_installation(
    pool: &PgPool,
    installation_id: Uuid,
) -> Result<u64, DbError> {
    soft_delete_api_keys_for_installation_exec(pool, installation_id).await
}

/// Soft-delete active API keys inside an open transaction.
pub async fn soft_delete_api_keys_for_installation_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    installation_id: Uuid,
) -> Result<u64, DbError> {
    soft_delete_api_keys_for_installation_exec(&mut **tx, installation_id).await
}

async fn soft_delete_api_keys_for_installation_exec<'e, E>(
    executor: E,
    installation_id: Uuid,
) -> Result<u64, DbError>
where
    E: sqlx::Executor<'e, Database = sqlx::Postgres>,
{
    let result = sqlx::query(
        r#"
        UPDATE router.model_router_api_keys
        SET deleted_at = CURRENT_TIMESTAMP
        WHERE installation_id = $1
          AND deleted_at IS NULL
        "#,
    )
    .bind(installation_id)
    .execute(executor)
    .await?;
    Ok(result.rows_affected())
}

/// Insert a new API key row (hash only; plaintext is never stored).
pub async fn create_api_key(pool: &PgPool, params: CreateApiKey) -> Result<ApiKey, DbError> {
    create_api_key_exec(pool, params).await
}

/// Insert an API key inside an open transaction.
pub async fn create_api_key_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    params: CreateApiKey,
) -> Result<ApiKey, DbError> {
    create_api_key_exec(&mut **tx, params).await
}

async fn create_api_key_exec<'e, E>(executor: E, params: CreateApiKey) -> Result<ApiKey, DbError>
where
    E: sqlx::Executor<'e, Database = sqlx::Postgres>,
{
    let scope = if params.scope.is_empty() {
        "routing".to_string()
    } else {
        params.scope
    };
    let row = sqlx::query_as::<_, ApiKey>(
        r#"
        INSERT INTO router.model_router_api_keys (
            installation_id,
            external_id,
            name,
            key_prefix,
            key_hash,
            key_suffix,
            created_by,
            scope
        )
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
        RETURNING
            id,
            installation_id,
            external_id,
            name,
            key_prefix,
            key_hash,
            key_suffix,
            scope
        "#,
    )
    .bind(params.installation_id)
    .bind(&params.external_id)
    .bind(params.name.as_deref())
    .bind(&params.key_prefix)
    .bind(&params.key_hash)
    .bind(&params.key_suffix)
    .bind(params.created_by.as_deref())
    .bind(&scope)
    .fetch_one(executor)
    .await?;
    Ok(row)
}

/// Hot-path auth lookup: active key hash → key + installation.
pub async fn get_active_api_key_with_installation_by_hash(
    pool: &PgPool,
    key_hash: &str,
) -> Result<Option<ApiKeyWithInstallation>, DbError> {
    let row = sqlx::query_as::<_, ApiKeyWithInstallation>(
        r#"
        SELECT
            k.id AS api_key_id,
            k.external_id AS api_key_external_id,
            k.key_prefix,
            k.key_hash,
            k.key_suffix,
            k.scope,
            i.id AS installation_id,
            i.external_id AS installation_external_id,
            i.name AS installation_name
        FROM router.model_router_api_keys k
        INNER JOIN router.model_router_installations i ON i.id = k.installation_id
        WHERE k.key_hash = $1
          AND k.deleted_at IS NULL
          AND i.deleted_at IS NULL
        "#,
    )
    .bind(key_hash)
    .fetch_optional(pool)
    .await?;
    Ok(row)
}

/// Touch `last_used_at` for an API key (best-effort; ignores rate limiting).
pub async fn mark_api_key_used(pool: &PgPool, api_key_id: Uuid) -> Result<(), DbError> {
    sqlx::query(
        r#"
        UPDATE router.model_router_api_keys
        SET last_used_at = CURRENT_TIMESTAMP
        WHERE id = $1
          AND deleted_at IS NULL
        "#,
    )
    .bind(api_key_id)
    .execute(pool)
    .await?;
    Ok(())
}

/// [`AuthStore`] backed by Postgres.
#[derive(Debug, Clone)]
pub struct DbAuthStore {
    pool: PgPool,
}

impl DbAuthStore {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    pub fn pool(&self) -> &PgPool {
        &self.pool
    }
}

#[async_trait]
impl AuthStore for DbAuthStore {
    async fn lookup_active_routing_key_by_hash(
        &self,
        key_hash: &str,
    ) -> Result<Option<ResolvedApiKey>, AuthError> {
        let row = get_active_api_key_with_installation_by_hash(&self.pool, key_hash)
            .await
            .map_err(|err| AuthError::Failed(err.to_string()))?;
        Ok(row.map(|row| ResolvedApiKey {
            installation_id: row.installation_id,
            installation_external_id: row.installation_external_id,
            installation_name: row.installation_name,
            api_key_id: row.api_key_id,
            api_key_scope: row.scope,
            key_hash: row.key_hash,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{connect, run_migrations};

    async fn setup_pool() -> Option<PgPool> {
        let Ok(url) = std::env::var("DATABASE_URL") else {
            eprintln!("skipping auth db integration test: DATABASE_URL unset");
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
    async fn seed_installation_and_key_round_trip_when_postgres_available() {
        let Some(pool) = setup_pool().await else {
            return;
        };

        let installation = ensure_installation(
            &pool,
            CreateInstallation {
                external_id: "__router_admin__".into(),
                name: "Dashboard".into(),
                created_by: Some("test".into()),
            },
        )
        .await
        .expect("ensure installation");

        let again = ensure_installation(
            &pool,
            CreateInstallation {
                external_id: "__router_admin__".into(),
                name: "Dashboard".into(),
                created_by: Some("test".into()),
            },
        )
        .await
        .expect("ensure again");
        assert_eq!(installation.id, again.id);

        let key = create_api_key(
            &pool,
            CreateApiKey {
                installation_id: installation.id,
                external_id: "__router_admin__".into(),
                name: Some("Dashboard".into()),
                key_prefix: "rk_abcde".into(),
                key_hash: "a".repeat(64),
                key_suffix: "wxyz".into(),
                scope: "routing".into(),
                created_by: Some("test".into()),
            },
        )
        .await
        .expect("create key");

        let found = get_active_api_key_with_installation_by_hash(&pool, &key.key_hash)
            .await
            .expect("lookup")
            .expect("present");
        assert_eq!(found.api_key_id, key.id);
        assert_eq!(found.installation_id, installation.id);
        assert_eq!(found.installation_name, "Dashboard");

        soft_delete_api_keys_for_installation(&pool, installation.id)
            .await
            .expect("soft delete");
        let missing = get_active_api_key_with_installation_by_hash(&pool, &key.key_hash)
            .await
            .expect("lookup after delete");
        assert!(missing.is_none());
    }
}
