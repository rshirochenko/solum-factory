//! In-process classifier (stub + future feature/scoring). No Python runtime.

pub mod client;
pub mod error;
pub mod stub;

pub use client::ClassifierClient;
pub use error::ClassifierError;
pub use stub::StubClassifier;
