//! Failover / rescue orchestration (pre-first-byte only).
//!
//! # Pre-first-byte boundary
//!
//! Failover is only safe **before** any response byte (or SSE chunk) has been
//! committed to the downstream client. Once the first byte is committed, the
//! executor refuses further candidate switches and surfaces
//! [`FailoverError::Committed`] (or returns the terminal dispatch error).
//!
//! Dispatch closures must set [`AttemptFailure::first_byte_committed`] when the
//! upstream stream/body has already been forwarded.

mod error;
mod executor;
mod gate;
#[cfg(kani)]
mod kani_proofs;
mod plan;
mod policy;
#[cfg(test)]
mod tests;

pub use error::{AttemptError, AttemptFailure, FailoverError};
pub use executor::FailoverExecutor;
pub use gate::{Committed, FailoverGate, PreCommit};
pub use plan::{build_failover_plan, FailoverAttempt, FailoverPlan, FailoverTrace};
pub use policy::{
    attempt_budget, classify_status, normalize_max_attempts, FailoverClass, FailoverPolicy,
    DEFAULT_MAX_FAILOVER_ATTEMPTS,
};
