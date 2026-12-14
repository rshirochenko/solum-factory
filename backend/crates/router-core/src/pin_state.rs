//! Typestate for session-pin freshness.
//!
//! A bare [`SessionPin`] can be fresh or expired; [`classify_pin`] makes that
//! distinction unrepresentable as a single type so sticky refresh paths can
//! require [`FreshPin`] at compile time.

use chrono::{DateTime, Duration, Utc};

use crate::session_pin::SessionPin;

/// Marker: pin is within its sliding TTL at the classification instant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Fresh;

/// Marker: pin's `pinned_until` is at or before the classification instant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Expired;

/// Session pin tagged with a freshness phase.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinPhase<S> {
    pin: SessionPin,
    _phase: std::marker::PhantomData<S>,
}

/// Fresh sticky pin — safe to CAS-refresh / serve as continuity.
pub type FreshPin = PinPhase<Fresh>;

/// Expired pin — must not be served as sticky continuity.
pub type ExpiredPin = PinPhase<Expired>;

impl<S> PinPhase<S> {
    #[must_use]
    pub fn into_inner(self) -> SessionPin {
        self.pin
    }

    #[must_use]
    pub fn as_pin(&self) -> &SessionPin {
        &self.pin
    }
}

impl PinPhase<Fresh> {
    /// Slide TTL forward (only legal on a fresh pin).
    pub fn touch(mut self, now: DateTime<Utc>, ttl: Duration) -> Self {
        self.pin.touch(now, ttl);
        self
    }
}

/// Classify a pin's freshness at `now` into distinct typestate arms.
///
/// Returns an enum (not `Result`) so the large [`SessionPin`] payload is not
/// forced into a Clippy `result_large_err` shape.
#[must_use]
pub fn classify_pin(pin: SessionPin, now: DateTime<Utc>) -> ClassifiedPin {
    if pin.is_fresh(now) {
        ClassifiedPin::Fresh(PinPhase {
            pin,
            _phase: std::marker::PhantomData,
        })
    } else {
        ClassifiedPin::Expired(PinPhase {
            pin,
            _phase: std::marker::PhantomData,
        })
    }
}

/// Outcome of [`classify_pin`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClassifiedPin {
    Fresh(FreshPin),
    Expired(ExpiredPin),
}

impl ClassifiedPin {
    #[must_use]
    pub fn into_inner(self) -> SessionPin {
        match self {
            Self::Fresh(p) => p.into_inner(),
            Self::Expired(p) => p.into_inner(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session_pin::{NewSessionPin, DEFAULT_PIN_TTL};
    use uuid::Uuid;

    fn sample(now: DateTime<Utc>) -> SessionPin {
        SessionPin::new(NewSessionPin {
            session_key: [1u8; 16],
            installation_id: Uuid::nil(),
            provider: "openai".into(),
            model: "gpt-4.1-mini".into(),
            reason: "test".into(),
            strategy: "stub".into(),
            now,
            ttl: DEFAULT_PIN_TTL,
        })
    }

    #[test]
    fn classify_fresh_vs_expired() {
        let now = Utc::now();
        match classify_pin(sample(now), now) {
            ClassifiedPin::Fresh(fresh) => {
                assert_eq!(fresh.as_pin().model.as_str(), "gpt-4.1-mini");
            }
            ClassifiedPin::Expired(_) => panic!("expected fresh"),
        }

        let mut expired_pin = sample(now);
        expired_pin.pinned_until = now - Duration::seconds(1);
        match classify_pin(expired_pin, now) {
            ClassifiedPin::Expired(expired) => {
                assert!(expired.as_pin().is_expired(now));
            }
            ClassifiedPin::Fresh(_) => panic!("expected expired"),
        }
    }

    #[test]
    fn fresh_touch_extends_ttl() {
        let now = Utc::now();
        let ClassifiedPin::Fresh(fresh) = classify_pin(sample(now), now) else {
            panic!("expected fresh");
        };
        let later = now + Duration::minutes(5);
        let touched = fresh.touch(later, DEFAULT_PIN_TTL);
        assert!(touched.as_pin().is_fresh(later));
        assert_eq!(touched.as_pin().turn_count, 2);
    }
}
