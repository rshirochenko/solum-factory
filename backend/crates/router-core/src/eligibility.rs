//! Product / plan eligibility boundaries over catalog [`Source`](crate::Source).

use std::collections::HashSet;

use thiserror::Error;

use crate::catalog::Source;

/// Product label used in eligibility error messages.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Product(pub &'static str);

/// Max-subscription open-source-only product (upstream `max_subscription`).
pub const PRODUCT_MAX_SUBSCRIPTION: Product = Product("max_subscription");

/// Model is not eligible for the requested product boundary.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
#[error("model is not eligible for this product")]
pub struct ModelIneligible;

/// Restricts catalog models by [`Source`].
///
/// An unrestricted boundary permits every source. A restricting boundary
/// permits only the listed sources (unknown / missing catalog ids fail).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Boundary {
    product: Option<Product>,
    permitted: Option<HashSet<Source>>,
}

impl Boundary {
    /// Boundary that permits only the given sources for `product`.
    pub fn new(product: Product, permitted: impl IntoIterator<Item = Source>) -> Self {
        Self {
            product: Some(product),
            permitted: Some(permitted.into_iter().collect()),
        }
    }

    /// No source restrictions.
    pub fn unrestricted() -> Self {
        Self::default()
    }

    /// Max plan that only permits open-source models.
    pub fn max_open_source_only() -> Self {
        Self::new(PRODUCT_MAX_SUBSCRIPTION, [Source::OpenSource])
    }

    pub fn restricts(&self) -> bool {
        self.permitted.is_some()
    }

    pub fn product(&self) -> Option<&Product> {
        self.product.as_ref()
    }

    pub fn permits_source(&self, source: Source) -> bool {
        match &self.permitted {
            None => true,
            Some(permitted) => {
                if matches!(source, Source::Unknown) {
                    return false;
                }
                permitted.contains(&source)
            }
        }
    }
}
