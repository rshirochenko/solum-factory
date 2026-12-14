use thiserror::Error;

/// Configuration loading errors.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum ConfigError {
    #[error("invalid PORT value: {0}")]
    InvalidPort(String),

    #[error("invalid boolean for {key}: {value}")]
    InvalidBool { key: &'static str, value: String },

    #[error("invalid u64 for {key}: {value}")]
    InvalidU64 { key: &'static str, value: String },

    #[error("invalid ROUTER_DEPLOYMENT_MODE: {0} (expected selfhosted|managed)")]
    InvalidDeploymentMode(String),

    #[error("database config incomplete: set DATABASE_URL or all of POSTGRES_USER, POSTGRES_PASSWORD, POSTGRES_DB, POSTGRES_HOST")]
    IncompleteDatabase,
}
