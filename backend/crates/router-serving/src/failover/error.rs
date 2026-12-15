use router_core::{ModelId, ProviderId};
use thiserror::Error;

/// Typed dispatch failure used by [`super::FailoverExecutor`].
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum AttemptError {
    #[error("upstream status {status}: {message}")]
    Status { status: u16, message: String },

    #[error("upstream timeout")]
    Timeout,

    #[error("upstream network error: {0}")]
    Network(String),

    /// First byte already committed — failover is forbidden.
    #[error("response already committed; failover forbidden")]
    Committed,

    #[error("{0}")]
    Other(String),
}

impl AttemptError {
    pub fn from_status(status: u16, message: impl Into<String>) -> Self {
        Self::Status {
            status,
            message: message.into(),
        }
    }

    pub fn status(&self) -> Option<u16> {
        match self {
            Self::Status { status, .. } => Some(*status),
            Self::Timeout => Some(504),
            Self::Committed => None,
            Self::Network(_) | Self::Other(_) => None,
        }
    }
}

/// Failure returned by a dispatch attempt, including commit state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttemptFailure {
    pub error: AttemptError,
    /// When true, the executor must not switch candidates.
    pub first_byte_committed: bool,
}

impl AttemptFailure {
    pub fn new(error: AttemptError) -> Self {
        Self {
            error,
            first_byte_committed: false,
        }
    }

    pub fn committed(error: AttemptError) -> Self {
        Self {
            error,
            first_byte_committed: true,
        }
    }
}

impl From<AttemptError> for AttemptFailure {
    fn from(error: AttemptError) -> Self {
        Self::new(error)
    }
}

/// Errors returned when failover cannot produce a successful decision.
#[derive(Debug, Error)]
pub enum FailoverError {
    #[error("failover exhausted after {attempts} attempt(s); last error: {last_error}")]
    Exhausted {
        attempts: usize,
        failed_models: Vec<ModelId>,
        last_error: AttemptError,
    },

    #[error("non-retryable upstream error on {model}: {error}")]
    NonRetryable {
        model: ModelId,
        provider: ProviderId,
        error: AttemptError,
        attempts: usize,
        failed_models: Vec<ModelId>,
    },

    /// First byte was committed; candidate switching is forbidden.
    #[error("failover forbidden after first byte committed on {model}: {error}")]
    Committed {
        model: ModelId,
        provider: ProviderId,
        error: AttemptError,
        attempts: usize,
        failed_models: Vec<ModelId>,
    },

    #[error("failover plan has no candidates")]
    EmptyPlan,
}

impl FailoverError {
    pub fn attempts(&self) -> usize {
        match self {
            Self::Exhausted { attempts, .. }
            | Self::NonRetryable { attempts, .. }
            | Self::Committed { attempts, .. } => *attempts,
            Self::EmptyPlan => 0,
        }
    }

    pub fn failed_models(&self) -> &[ModelId] {
        match self {
            Self::Exhausted { failed_models, .. }
            | Self::NonRetryable { failed_models, .. }
            | Self::Committed { failed_models, .. } => failed_models,
            Self::EmptyPlan => &[],
        }
    }

    pub fn last_error(&self) -> Option<&AttemptError> {
        match self {
            Self::Exhausted { last_error, .. }
            | Self::NonRetryable {
                error: last_error, ..
            }
            | Self::Committed {
                error: last_error, ..
            } => Some(last_error),
            Self::EmptyPlan => None,
        }
    }
}
