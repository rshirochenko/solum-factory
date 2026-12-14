//! Strategy port: choose an eligible model for a filtered request.

use std::sync::Arc;

use async_trait::async_trait;

use crate::catalog::Catalog;
use crate::error::RouteError;
use crate::types::{Decision, Request};

/// Per-request routing context handed to strategies.
#[derive(Clone)]
pub struct RouteCtx {
    pub catalog: Arc<dyn Catalog>,
}

impl RouteCtx {
    pub fn new(catalog: Arc<dyn Catalog>) -> Self {
        Self { catalog }
    }
}

impl std::fmt::Debug for RouteCtx {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RouteCtx")
            .field("catalog_models", &self.catalog.models().len())
            .finish()
    }
}

/// Router-layer strategy (HMM / stub / decision-model / …).
///
/// Serving must pass **already-filtered** [`Request::candidates`]. Strategies
/// must not import serving adapters (auth, billing, postgres, dispatch).
#[async_trait]
pub trait Strategy: Send + Sync {
    async fn route(&self, ctx: &RouteCtx, req: Request) -> Result<Decision, RouteError>;
}
