use thiserror::Error;

/// Database layer errors.
#[derive(Debug, Error)]
pub enum DbError {
    #[error("database error: {0}")]
    Failed(String),
}
