//! Deterministic HMM / scoring selection (scaffold).

pub mod error;
pub mod selection;

pub use error::HmmError;
pub use selection::select_arm;
