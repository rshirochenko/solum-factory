use async_trait::async_trait;
use chrono::{DateTime, Utc};
use router_core::{CoreError, SessionPin, SessionPinStore, SESSION_KEY_LEN};
use sqlx::types::Uuid as SqlxUuid;

use crate::DbPool;

use super::row::{map_db, utc_to_naive, SessionPinRow};

/// Direct Postgres-backed session pin store.
#[derive(Debug, Clone)]
pub struct PostgresSessionPinStore {
    pool: DbPool,
}

impl PostgresSessionPinStore {
    pub fn new(pool: DbPool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl SessionPinStore for PostgresSessionPinStore {
    async fn get(
        &self,
        session_key: &[u8; SESSION_KEY_LEN],
        role: &str,
    ) -> Result<Option<SessionPin>, CoreError> {
        let row = sqlx::query_as::<_, SessionPinRow>(
            r#"
            SELECT
              session_key,
              role,
              installation_id,
              pinned_provider,
              pinned_model,
              pinned_effort,
              decision_reason,
              routing_strategy,
              policy_group,
              turn_count,
              pinned_until,
              first_pinned_at,
              last_seen_at,
              last_input_tokens,
              last_output_tokens,
              last_served_model,
              has_ever_switched,
              paired_provider,
              paired_model
            FROM router.session_pins
            WHERE session_key = $1 AND role = $2
            "#,
        )
        .bind(session_key.as_slice())
        .bind(role)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_db)?;

        Ok(row.map(SessionPinRow::into_pin))
    }

    async fn upsert(&self, pin: SessionPin) -> Result<(), CoreError> {
        let installation_id = SqlxUuid::from_bytes(*pin.installation_id.as_bytes());
        sqlx::query(
            r#"
            INSERT INTO router.session_pins (
              session_key,
              role,
              installation_id,
              pinned_provider,
              pinned_model,
              pinned_effort,
              decision_reason,
              routing_strategy,
              policy_group,
              turn_count,
              pinned_until,
              first_pinned_at,
              last_seen_at,
              last_input_tokens,
              last_output_tokens,
              last_served_model,
              has_ever_switched,
              paired_provider,
              paired_model
            ) VALUES (
              $1, $2, $3, $4, $5, $6, $7, $8, $9, $10,
              $11, $12, $13, $14, $15, $16, $17, $18, $19
            )
            ON CONFLICT (session_key, role) DO UPDATE SET
              installation_id = EXCLUDED.installation_id,
              pinned_provider = EXCLUDED.pinned_provider,
              pinned_model = EXCLUDED.pinned_model,
              pinned_effort = EXCLUDED.pinned_effort,
              decision_reason = EXCLUDED.decision_reason,
              routing_strategy = EXCLUDED.routing_strategy,
              policy_group = EXCLUDED.policy_group,
              turn_count = EXCLUDED.turn_count,
              pinned_until = EXCLUDED.pinned_until,
              last_seen_at = EXCLUDED.last_seen_at,
              last_input_tokens = EXCLUDED.last_input_tokens,
              last_output_tokens = EXCLUDED.last_output_tokens,
              last_served_model = EXCLUDED.last_served_model,
              has_ever_switched = EXCLUDED.has_ever_switched,
              paired_provider = EXCLUDED.paired_provider,
              paired_model = EXCLUDED.paired_model
            "#,
        )
        .bind(pin.session_key.as_slice())
        .bind(&pin.role)
        .bind(installation_id)
        .bind(pin.provider.as_str())
        .bind(pin.model.as_str())
        .bind(&pin.effort)
        .bind(&pin.reason)
        .bind(&pin.strategy)
        .bind(&pin.policy_group)
        .bind(pin.turn_count)
        .bind(utc_to_naive(pin.pinned_until))
        .bind(utc_to_naive(pin.first_pinned_at))
        .bind(utc_to_naive(pin.last_seen_at))
        .bind(pin.last_input_tokens)
        .bind(pin.last_output_tokens)
        .bind(pin.last_served_model.as_str())
        .bind(pin.has_ever_switched)
        .bind(pin.paired_provider.as_str())
        .bind(pin.paired_model.as_str())
        .execute(&self.pool)
        .await
        .map_err(map_db)?;
        Ok(())
    }

    async fn compare_and_swap(
        &self,
        pin: SessionPin,
        expected_turn_count: i32,
    ) -> Result<bool, CoreError> {
        // UPDATE-only: never INSERT, so a racing refresh cannot resurrect a deleted pin.
        // first_pinned_at is the incarnation guard against delete→recreate ABA on turn_count.
        let result = sqlx::query(
            r#"
            UPDATE router.session_pins SET
              installation_id = $3,
              pinned_provider = $4,
              pinned_model = $5,
              pinned_effort = $6,
              decision_reason = $7,
              routing_strategy = $8,
              policy_group = $9,
              turn_count = $10,
              pinned_until = $11,
              last_seen_at = $12,
              last_input_tokens = $13,
              last_output_tokens = $14,
              last_served_model = $15,
              has_ever_switched = $16,
              paired_provider = $17,
              paired_model = $18
            WHERE session_key = $1
              AND role = $2
              AND turn_count = $19
              AND first_pinned_at = $20
            "#,
        )
        .bind(pin.session_key.as_slice())
        .bind(&pin.role)
        .bind(SqlxUuid::from_bytes(*pin.installation_id.as_bytes()))
        .bind(pin.provider.as_str())
        .bind(pin.model.as_str())
        .bind(&pin.effort)
        .bind(&pin.reason)
        .bind(&pin.strategy)
        .bind(&pin.policy_group)
        .bind(pin.turn_count)
        .bind(utc_to_naive(pin.pinned_until))
        .bind(utc_to_naive(pin.last_seen_at))
        .bind(pin.last_input_tokens)
        .bind(pin.last_output_tokens)
        .bind(pin.last_served_model.as_str())
        .bind(pin.has_ever_switched)
        .bind(pin.paired_provider.as_str())
        .bind(pin.paired_model.as_str())
        .bind(expected_turn_count)
        .bind(utc_to_naive(pin.first_pinned_at))
        .execute(&self.pool)
        .await
        .map_err(map_db)?;
        Ok(result.rows_affected() == 1)
    }

    async fn upsert_absent_or_expired(
        &self,
        pin: SessionPin,
        now: DateTime<Utc>,
    ) -> Result<bool, CoreError> {
        let installation_id = SqlxUuid::from_bytes(*pin.installation_id.as_bytes());
        let result = sqlx::query(
            r#"
            INSERT INTO router.session_pins (
              session_key,
              role,
              installation_id,
              pinned_provider,
              pinned_model,
              pinned_effort,
              decision_reason,
              routing_strategy,
              policy_group,
              turn_count,
              pinned_until,
              first_pinned_at,
              last_seen_at,
              last_input_tokens,
              last_output_tokens,
              last_served_model,
              has_ever_switched,
              paired_provider,
              paired_model
            ) VALUES (
              $1, $2, $3, $4, $5, $6, $7, $8, $9, $10,
              $11, $12, $13, $14, $15, $16, $17, $18, $19
            )
            ON CONFLICT (session_key, role) DO UPDATE SET
              installation_id = EXCLUDED.installation_id,
              pinned_provider = EXCLUDED.pinned_provider,
              pinned_model = EXCLUDED.pinned_model,
              pinned_effort = EXCLUDED.pinned_effort,
              decision_reason = EXCLUDED.decision_reason,
              routing_strategy = EXCLUDED.routing_strategy,
              policy_group = EXCLUDED.policy_group,
              turn_count = EXCLUDED.turn_count,
              pinned_until = EXCLUDED.pinned_until,
              first_pinned_at = EXCLUDED.first_pinned_at,
              last_seen_at = EXCLUDED.last_seen_at,
              last_input_tokens = EXCLUDED.last_input_tokens,
              last_output_tokens = EXCLUDED.last_output_tokens,
              last_served_model = EXCLUDED.last_served_model,
              has_ever_switched = EXCLUDED.has_ever_switched,
              paired_provider = EXCLUDED.paired_provider,
              paired_model = EXCLUDED.paired_model
            WHERE router.session_pins.pinned_until <= $20
            "#,
        )
        .bind(pin.session_key.as_slice())
        .bind(&pin.role)
        .bind(installation_id)
        .bind(pin.provider.as_str())
        .bind(pin.model.as_str())
        .bind(&pin.effort)
        .bind(&pin.reason)
        .bind(&pin.strategy)
        .bind(&pin.policy_group)
        .bind(pin.turn_count)
        .bind(utc_to_naive(pin.pinned_until))
        .bind(utc_to_naive(pin.first_pinned_at))
        .bind(utc_to_naive(pin.last_seen_at))
        .bind(pin.last_input_tokens)
        .bind(pin.last_output_tokens)
        .bind(pin.last_served_model.as_str())
        .bind(pin.has_ever_switched)
        .bind(pin.paired_provider.as_str())
        .bind(pin.paired_model.as_str())
        .bind(utc_to_naive(now))
        .execute(&self.pool)
        .await
        .map_err(map_db)?;
        Ok(result.rows_affected() == 1)
    }

    async fn delete(
        &self,
        session_key: &[u8; SESSION_KEY_LEN],
        role: &str,
    ) -> Result<(), CoreError> {
        sqlx::query("DELETE FROM router.session_pins WHERE session_key = $1 AND role = $2")
            .bind(session_key.as_slice())
            .bind(role)
            .execute(&self.pool)
            .await
            .map_err(map_db)?;
        Ok(())
    }
}
