//! Token pricing and USD-micros money math.

use serde::{Deserialize, Serialize};

use crate::money::UsdMicros;

/// Long-context price step (upstream `LongContextPricing`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct LongContextPricing {
    pub threshold_tokens: u32,
    pub input_usd_per_1m: f64,
    pub output_usd_per_1m: f64,
    pub cache_write_multiplier: f64,
    pub cache_read_multiplier: f64,
}

/// Token pricing in USD per 1M tokens (converted to micros at the boundary).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
pub struct Pricing {
    pub input_usd_per_1m: f64,
    pub output_usd_per_1m: f64,
    pub cache_read_multiplier: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub long_context: Option<LongContextPricing>,
}

impl Pricing {
    pub const fn new(input_usd_per_1m: f64, output_usd_per_1m: f64) -> Self {
        Self {
            input_usd_per_1m,
            output_usd_per_1m,
            cache_read_multiplier: 0.0,
            long_context: None,
        }
    }

    pub const fn with_cache_read(mut self, multiplier: f64) -> Self {
        self.cache_read_multiplier = multiplier;
        self
    }

    pub fn with_long_context(mut self, long: LongContextPricing) -> Self {
        self.long_context = Some(long);
        self
    }

    /// Estimate input cost in USD micros for `tokens` fresh input tokens.
    pub fn input_cost_micros(&self, tokens: i64) -> i64 {
        self.input_cost(tokens).as_i64()
    }

    /// Estimate output cost in USD micros for `tokens` output tokens.
    pub fn output_cost_micros(&self, tokens: i64) -> i64 {
        self.output_cost(tokens).as_i64()
    }

    /// Typed input cost in [`UsdMicros`].
    pub fn input_cost(&self, tokens: i64) -> UsdMicros {
        UsdMicros::from_raw(usd_to_micros(
            tokens as f64 / 1_000_000.0 * self.input_usd_per_1m,
        ))
    }

    /// Typed output cost in [`UsdMicros`].
    pub fn output_cost(&self, tokens: i64) -> UsdMicros {
        UsdMicros::from_raw(usd_to_micros(
            tokens as f64 / 1_000_000.0 * self.output_usd_per_1m,
        ))
    }
}

/// Convert a USD amount to integer micros (1 USD = 1_000_000 micros).
///
/// Non-finite and negative inputs clamp to `0`. Out-of-range finite values
/// saturate at `i64` bounds via the float→int cast rules (still non-negative
/// for non-negative inputs).
///
/// Note for Kani: full IEEE-754 coverage of `f64` multiply/round is limited;
/// harnesses assume finite inputs or assert only sign/NaN clamps.
#[cfg_attr(kani, kani::requires(true))]
#[cfg_attr(kani, kani::ensures(|result| *result >= 0))]
pub fn usd_to_micros(usd: f64) -> i64 {
    let result = if !usd.is_finite() || usd < 0.0 {
        0
    } else {
        (usd * 1_000_000.0).round() as i64
    };
    crate::contract::ensures(
        crate::contract::pricing::usd_to_micros_post(result),
        "usd_to_micros >= 0",
    );
    result
}

/// Saturating sum of two USD-micros quantities used by cost gates / telemetry.
///
/// Both sides are expected to be non-negative; the result never wraps to a
/// negative value (debug overflow panics are also avoided).
#[cfg_attr(kani, kani::requires(a >= 0 && b >= 0))]
#[cfg_attr(kani, kani::ensures(|result| *result >= 0))]
pub fn add_cost_micros(a: i64, b: i64) -> i64 {
    crate::contract::requires(
        crate::contract::pricing::add_cost_micros_pre(a, b),
        "add_cost_micros nonneg inputs",
    );
    let result = a.saturating_add(b);
    crate::contract::ensures(
        crate::contract::pricing::add_cost_micros_post(result),
        "add_cost_micros >= 0",
    );
    result
}
