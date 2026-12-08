//! Use cases around account capabilities.

use api_types::capabilities::{Capabilities, CapabilitiesResponse, LimitKind};
use uuid::Uuid;

use crate::core::{
    CoreError, CoreResult,
    capabilities::env::CapabilityEnv,
    ports::capabilities::{CapabilityProvider, Entitlements},
};

/// The capabilities and plan display data for `user_id`, as sent to the app
/// by `GET /api/account/capabilities` and in the login response.
pub async fn get_capabilities<E: CapabilityEnv>(
    env: &E,
    user_id: Uuid,
) -> CoreResult<CapabilitiesResponse> {
    let ent = env.capabilities().resolve(user_id).await?;
    Ok(CapabilitiesResponse {
        capabilities: ent.capabilities,
        plan: ent.plan,
    })
}

/// Builds the `LimitReached` refusal for `limit`: the capability's value, the
/// provider's own wording (if any) and the upgrade page (if any).
pub fn limit_reached(
    provider: &dyn CapabilityProvider,
    ent: &Entitlements,
    limit: LimitKind,
) -> CoreError {
    CoreError::limit_reached(
        limit,
        allowed_for(&ent.capabilities, limit),
        provider.limit_message(limit, &ent.capabilities),
        ent.upgrade_url(),
    )
}

/// The value of the capability behind `limit`, for the refusal's `allowed`.
fn allowed_for(caps: &Capabilities, limit: LimitKind) -> Option<u32> {
    match limit {
        LimitKind::MaxDevices => caps.max_devices,
        LimitKind::MaxBackupConfigs => caps.max_backup_configs,
        LimitKind::ScheduleInterval => caps.min_schedule_interval_secs,
        LimitKind::HistoryDays => caps.history_days,
        LimitKind::ReplaceCooldown => caps.replace_cooldown_days,
        LimitKind::ScheduledBackups | LimitKind::Unknown => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infra::capabilities::FixedCapabilities;
    use api_types::capabilities::PlanDisplay;

    /// Minimal env carrying only a capability provider.
    struct Env(FixedCapabilities);
    impl CapabilityEnv for Env {
        fn capabilities(&self) -> &dyn CapabilityProvider {
            &self.0
        }
    }

    /// The response mirrors what the provider resolved; fixed providers send no
    /// plan block.
    #[tokio::test]
    async fn get_capabilities_returns_provider_values() {
        let caps = Capabilities {
            max_devices: Some(2),
            ..Capabilities::unlimited()
        };
        let env = Env(FixedCapabilities::new(caps));
        let resp = get_capabilities(&env, Uuid::now_v7()).await.expect("ok");
        assert_eq!(resp.capabilities, caps);
        assert_eq!(resp.plan, None);
    }

    /// The refusal carries the matching capability value and the upgrade URL
    /// from the plan block.
    #[test]
    fn limit_reached_carries_allowed_and_upgrade_url() {
        let provider = FixedCapabilities::new(Capabilities::unlimited());
        let ent = Entitlements {
            capabilities: Capabilities {
                max_backup_configs: Some(3),
                replace_cooldown_days: Some(30),
                ..Capabilities::unlimited()
            },
            plan: Some(PlanDisplay {
                label: None,
                upgrade_url: Some("https://example.com/up".into()),
                manage_url: None,
            }),
        };
        match limit_reached(&provider, &ent, LimitKind::MaxBackupConfigs) {
            CoreError::LimitReached {
                limit,
                allowed,
                message,
                upgrade_url,
            } => {
                assert_eq!(limit, LimitKind::MaxBackupConfigs);
                assert_eq!(allowed, Some(3));
                assert_eq!(message, None);
                assert_eq!(upgrade_url.as_deref(), Some("https://example.com/up"));
            }
            other => panic!("expected LimitReached, got {other:?}"),
        }
        // Scheduling is on/off, so there is no number to report.
        assert!(matches!(
            limit_reached(&provider, &ent, LimitKind::ScheduledBackups),
            CoreError::LimitReached { allowed: None, .. }
        ));
        assert!(matches!(
            limit_reached(&provider, &ent, LimitKind::ReplaceCooldown),
            CoreError::LimitReached {
                allowed: Some(30),
                ..
            }
        ));
    }

    /// A downstream provider of the kind a private binary ships: deliberately
    /// NOT `Clone`, with its own refusal wording and a plan block.
    struct DownstreamProvider {
        caps: Capabilities,
    }

    #[async_trait::async_trait]
    impl CapabilityProvider for DownstreamProvider {
        async fn resolve(&self, _user_id: Uuid) -> CoreResult<Entitlements> {
            Ok(Entitlements {
                capabilities: self.caps,
                plan: Some(PlanDisplay {
                    label: Some("Custom".into()),
                    upgrade_url: Some("https://example.com/up".into()),
                    manage_url: None,
                }),
            })
        }

        fn limit_message(&self, limit: LimitKind, _caps: &Capabilities) -> Option<String> {
            Some(format!("downstream says no: {limit:?}"))
        }
    }

    /// Env holding the provider exactly the way `AppEnv` does: behind an
    /// `Arc<dyn CapabilityProvider>`.
    struct ArcEnv(std::sync::Arc<dyn CapabilityProvider>);
    impl CapabilityEnv for ArcEnv {
        fn capabilities(&self) -> &dyn CapabilityProvider {
            self.0.as_ref()
        }
    }

    /// Why this test exists: `AppEnv.capabilities` is a trait object so a
    /// private binary can plug in its own provider without making every router
    /// generic. This checks that a non-`Clone` provider works through
    /// `Arc<dyn _>`, that its plan block reaches the response, and that its own
    /// wording ends up on a refusal.
    #[tokio::test]
    async fn non_clone_provider_works_behind_arc_dyn() {
        let caps = Capabilities {
            max_devices: Some(5),
            ..Capabilities::unlimited()
        };
        let env = ArcEnv(std::sync::Arc::new(DownstreamProvider { caps }));

        let resp = get_capabilities(&env, Uuid::now_v7()).await.expect("ok");
        assert_eq!(resp.capabilities, caps);
        assert_eq!(
            resp.plan.and_then(|p| p.label).as_deref(),
            Some("Custom"),
            "the provider's plan block must reach the app unchanged"
        );

        let ent = env
            .capabilities()
            .resolve(Uuid::now_v7())
            .await
            .expect("ok");
        match limit_reached(env.capabilities(), &ent, LimitKind::MaxDevices) {
            CoreError::LimitReached {
                allowed,
                message,
                upgrade_url,
                ..
            } => {
                assert_eq!(allowed, Some(5));
                assert_eq!(message.as_deref(), Some("downstream says no: MaxDevices"));
                assert_eq!(upgrade_url.as_deref(), Some("https://example.com/up"));
            }
            other => panic!("expected LimitReached, got {other:?}"),
        }
    }
}
