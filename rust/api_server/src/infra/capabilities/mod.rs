//! Plan-free [`CapabilityProvider`] adapters shipped with the public server.
//!
//! - [`UnlimitedCapabilities`]: the self-hosted default; nothing is capped.
//! - [`FixedCapabilities`]: the same capabilities for every user, set from
//!   `LIMITS_MODE=fixed` and `LIMIT_*` env vars; used by tests and CI to
//!   exercise limit enforcement against a real server.
//!
//! `AppServerConfig::capabilities` picks one of them from `LIMITS_MODE` and
//! hands it to `AppEnv` as an `Arc<dyn CapabilityProvider>`.

use api_types::capabilities::Capabilities;
use async_trait::async_trait;
use uuid::Uuid;

use crate::core::{
    CoreResult,
    ports::capabilities::{CapabilityProvider, Entitlements},
};

/// Every user may do everything. The default for self-hosted servers.
#[derive(Debug, Clone, Copy, Default)]
pub struct UnlimitedCapabilities;

#[async_trait]
impl CapabilityProvider for UnlimitedCapabilities {
    /// Always unlimited, never fails.
    async fn resolve(&self, _user_id: Uuid) -> CoreResult<Entitlements> {
        Ok(Entitlements::plain(Capabilities::unlimited()))
    }
}

/// Every user gets the same fixed capabilities.
#[derive(Debug, Clone, Copy)]
pub struct FixedCapabilities {
    capabilities: Capabilities,
}

impl FixedCapabilities {
    /// A provider handing out `capabilities` to everyone.
    pub fn new(capabilities: Capabilities) -> Self {
        Self { capabilities }
    }
}

#[async_trait]
impl CapabilityProvider for FixedCapabilities {
    /// The configured capabilities, with no plan display data.
    async fn resolve(&self, _user_id: Uuid) -> CoreResult<Entitlements> {
        Ok(Entitlements::plain(self.capabilities))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Self-hosted default: unlimited, no plan block.
    #[tokio::test]
    async fn unlimited_resolves_unlimited() {
        let ent = UnlimitedCapabilities
            .resolve(Uuid::now_v7())
            .await
            .expect("ok");
        assert_eq!(ent.capabilities, Capabilities::unlimited());
        assert_eq!(ent.plan, None);
    }

    /// Fixed hands out exactly what it was configured with.
    #[tokio::test]
    async fn fixed_resolves_configured_values() {
        let caps = Capabilities {
            max_devices: Some(1),
            max_backup_configs: Some(1),
            scheduled_backups: false,
            min_schedule_interval_secs: None,
            history_days: Some(7),
            replace_cooldown_days: Some(30),
        };
        let ent = FixedCapabilities::new(caps)
            .resolve(Uuid::now_v7())
            .await
            .expect("ok");
        assert_eq!(ent.capabilities, caps);
    }
}
