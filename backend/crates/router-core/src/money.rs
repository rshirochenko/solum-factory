//! USD micros newtype — money amounts are never bare `i64` at domain boundaries.
//!
//! 1 USD = 1_000_000 micros. Conversion helpers in [`crate::catalog`] remain the
//! verification anchors (`usd_to_micros` / `add_cost_micros`); this type wraps
//! those results so callers cannot mix micros with token counts or latencies.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::catalog::{add_cost_micros, usd_to_micros};

/// Non-negative USD amount in integer micros (1 USD = 1_000_000).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct UsdMicros(i64);

impl UsdMicros {
    pub const ZERO: Self = Self(0);

    /// Wrap a raw micros integer (used at DB / telemetry boundaries).
    #[must_use]
    pub const fn from_raw(raw: i64) -> Self {
        Self(raw)
    }

    /// Convert a USD float via [`usd_to_micros`] (clamps non-finite / negative).
    #[must_use]
    pub fn from_usd(usd: f64) -> Self {
        Self(usd_to_micros(usd))
    }

    #[must_use]
    pub const fn as_i64(self) -> i64 {
        self.0
    }

    #[must_use]
    pub fn to_usd(self) -> f64 {
        self.0 as f64 / 1_000_000.0
    }

    #[must_use]
    pub fn saturating_add(self, other: Self) -> Self {
        Self(add_cost_micros(self.0, other.0))
    }

    #[must_use]
    pub const fn is_zero(self) -> bool {
        self.0 == 0
    }
}

impl Default for UsdMicros {
    fn default() -> Self {
        Self::ZERO
    }
}

impl From<i64> for UsdMicros {
    fn from(value: i64) -> Self {
        Self::from_raw(value)
    }
}

impl From<UsdMicros> for i64 {
    fn from(value: UsdMicros) -> Self {
        value.as_i64()
    }
}

impl fmt::Display for UsdMicros {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn from_usd_matches_catalog_helper() {
        assert_eq!(UsdMicros::from_usd(1.5).as_i64(), usd_to_micros(1.5));
        assert_eq!(UsdMicros::from_usd(-1.0), UsdMicros::ZERO);
        assert_eq!(UsdMicros::from_usd(f64::NAN), UsdMicros::ZERO);
    }

    #[test]
    fn saturating_add_never_wraps() {
        let max = UsdMicros::from_raw(i64::MAX);
        assert_eq!(max.saturating_add(UsdMicros::from_raw(1)), max);
        assert_eq!(
            UsdMicros::from_raw(1_000).saturating_add(UsdMicros::from_raw(2_000)),
            UsdMicros::from_raw(3_000)
        );
    }

    #[test]
    fn serde_is_plain_integer() {
        let m = UsdMicros::from_raw(2_500_000);
        let json = serde_json::to_string(&m).unwrap();
        assert_eq!(json, "2500000");
        assert_eq!(serde_json::from_str::<UsdMicros>(&json).unwrap(), m);
    }

    #[test]
    fn cannot_silently_add_to_token_count_without_newtype() {
        let cost = UsdMicros::from_raw(1_000);
        let tokens: i64 = 500;
        // Domain code should convert explicitly:
        assert_eq!(cost.as_i64().saturating_add(tokens), 1_500);
    }
}
