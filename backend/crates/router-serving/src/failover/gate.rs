use std::marker::PhantomData;

/// Marker: no client-visible byte has been committed — failover is allowed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct PreCommit;

/// Marker: at least one client-visible byte was committed — failover forbidden.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Committed;

/// Typestate gate for the pre-first-byte failover boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FailoverGate<P> {
    _phase: PhantomData<P>,
}

impl FailoverGate<PreCommit> {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            _phase: PhantomData,
        }
    }

    #[must_use]
    pub const fn may_failover(&self) -> bool {
        true
    }

    /// Transition to the committed phase (illegal to switch candidates after).
    #[must_use]
    pub const fn commit(self) -> FailoverGate<Committed> {
        FailoverGate {
            _phase: PhantomData,
        }
    }
}

impl Default for FailoverGate<PreCommit> {
    fn default() -> Self {
        Self::new()
    }
}

impl FailoverGate<Committed> {
    #[must_use]
    pub const fn may_failover(&self) -> bool {
        false
    }
}
