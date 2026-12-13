//! Installation cache invalidation bus (replaces GCP PubSub for Solum MVP).

use async_trait::async_trait;

use crate::error::CoreError;

/// Publishes installation-scoped cache invalidation events.
///
/// Upstream Weave uses GCP PubSub across replicas. Solum MVP uses an
/// in-process no-op so compose boots without a PubSub emulator.
#[async_trait]
pub trait InvalidationBus: Send + Sync {
    /// Notify listeners that caches for `installation_id` are stale.
    async fn publish_installation_invalidation(
        &self,
        installation_id: &str,
    ) -> Result<(), CoreError>;
}

/// No-op bus used by self-hosted Solum until a real fan-out is needed.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopInvalidationBus;

#[async_trait]
impl InvalidationBus for NoopInvalidationBus {
    async fn publish_installation_invalidation(
        &self,
        _installation_id: &str,
    ) -> Result<(), CoreError> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn noop_bus_succeeds() {
        let bus = NoopInvalidationBus;
        bus.publish_installation_invalidation("inst-1")
            .await
            .expect("noop");
    }
}
