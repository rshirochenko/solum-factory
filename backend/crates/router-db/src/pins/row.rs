use chrono::{DateTime, NaiveDateTime, Utc};
use router_core::{CoreError, SessionPin, SESSION_KEY_LEN};
use sqlx::types::Uuid as SqlxUuid;
use uuid::Uuid;

use crate::error::DbError;

#[derive(Debug, sqlx::FromRow)]
pub(crate) struct SessionPinRow {
    session_key: Vec<u8>,
    role: String,
    installation_id: SqlxUuid,
    pinned_provider: String,
    pinned_model: String,
    pinned_effort: String,
    decision_reason: String,
    routing_strategy: String,
    policy_group: String,
    turn_count: i32,
    pinned_until: NaiveDateTime,
    first_pinned_at: NaiveDateTime,
    last_seen_at: NaiveDateTime,
    last_input_tokens: i32,
    last_output_tokens: i32,
    last_served_model: String,
    has_ever_switched: bool,
    paired_provider: String,
    paired_model: String,
}

impl SessionPinRow {
    pub(crate) fn into_pin(self) -> SessionPin {
        let mut session_key = [0u8; SESSION_KEY_LEN];
        let len = self.session_key.len().min(SESSION_KEY_LEN);
        session_key[..len].copy_from_slice(&self.session_key[..len]);
        SessionPin {
            session_key,
            role: self.role,
            installation_id: Uuid::from_bytes(*self.installation_id.as_bytes()),
            provider: self.pinned_provider.into(),
            model: self.pinned_model.into(),
            effort: self.pinned_effort,
            reason: self.decision_reason,
            strategy: self.routing_strategy,
            policy_group: self.policy_group,
            turn_count: self.turn_count,
            pinned_until: naive_to_utc(self.pinned_until),
            first_pinned_at: naive_to_utc(self.first_pinned_at),
            last_seen_at: naive_to_utc(self.last_seen_at),
            last_input_tokens: self.last_input_tokens,
            last_output_tokens: self.last_output_tokens,
            last_served_model: self.last_served_model.into(),
            has_ever_switched: self.has_ever_switched,
            paired_provider: self.paired_provider.into(),
            paired_model: self.paired_model.into(),
        }
    }
}

pub(crate) fn utc_to_naive(ts: DateTime<Utc>) -> NaiveDateTime {
    ts.naive_utc()
}

pub(crate) fn naive_to_utc(ts: NaiveDateTime) -> DateTime<Utc> {
    DateTime::<Utc>::from_naive_utc_and_offset(ts, Utc)
}

pub(crate) fn map_db(err: impl Into<DbError>) -> CoreError {
    CoreError::SessionPin(err.into().to_string())
}
