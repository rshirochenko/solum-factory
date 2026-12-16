//! Postgres + moka-cached [`SessionPinStore`] adapters.

mod cached;
mod postgres;
mod row;

#[cfg(test)]
mod tests;

pub use cached::CachedSessionPinStore;
pub use postgres::PostgresSessionPinStore;

// Re-imports for `pins::tests` (`use super::*`) so the moved test bodies keep
// compiling without changing imports after the split.
#[cfg(test)]
#[allow(unused_imports)]
use std::sync::Arc;

#[cfg(test)]
#[allow(unused_imports)]
use chrono::Utc;

#[cfg(test)]
#[allow(unused_imports)]
use router_core::{SessionPin, SessionPinStore};

#[cfg(test)]
#[allow(unused_imports)]
use sqlx::types::Uuid as SqlxUuid;

#[cfg(test)]
#[allow(unused_imports)]
use uuid::Uuid;
