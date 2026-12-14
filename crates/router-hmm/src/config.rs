use std::time::Duration;

/// Behavior when the classifier fails or times out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ClassifierFailureMode {
    /// Reject the turn (HTTP 503 / [`router_core::RouteError::Unavailable`]).
    #[default]
    FailClosed,
    /// Prefer an eligible session pin, else a configured / low-tier baseline arm.
    PinOrBaseline,
}

/// Tunables for [`crate::HmmStrategy`].
#[derive(Debug, Clone, PartialEq)]
pub struct HmmConfig {
    pub failure_mode: ClassifierFailureMode,
    /// Optional baseline model id used by [`ClassifierFailureMode::PinOrBaseline`].
    pub baseline_model: Option<String>,
    /// Quality↔price dial (`0.0`..=`1.0`). Neutral upstream value is `0.70`.
    pub quality_bias: f64,
    /// Soft timeout around `ClassifierClient::classify`.
    pub classifier_timeout: Duration,
}

impl Default for HmmConfig {
    fn default() -> Self {
        Self {
            failure_mode: ClassifierFailureMode::FailClosed,
            baseline_model: None,
            quality_bias: 0.70,
            classifier_timeout: Duration::from_millis(25),
        }
    }
}

impl HmmConfig {
    pub fn fail_closed() -> Self {
        Self {
            failure_mode: ClassifierFailureMode::FailClosed,
            ..Self::default()
        }
    }

    pub fn pin_or_baseline(baseline_model: impl Into<String>) -> Self {
        Self {
            failure_mode: ClassifierFailureMode::PinOrBaseline,
            baseline_model: Some(baseline_model.into()),
            ..Self::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fail_closed_matches_default_pin_or_baseline_differs() {
        assert_eq!(HmmConfig::fail_closed(), HmmConfig::default());
        let pin = HmmConfig::pin_or_baseline("baseline-x");
        assert_ne!(pin.failure_mode, HmmConfig::default().failure_mode);
        assert_eq!(pin.baseline_model.as_deref(), Some("baseline-x"));
        assert_eq!(pin.quality_bias, HmmConfig::default().quality_bias);
        assert_eq!(
            pin.classifier_timeout,
            HmmConfig::default().classifier_timeout
        );
    }
}
