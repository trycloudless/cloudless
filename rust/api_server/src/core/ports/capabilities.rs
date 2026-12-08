//! Port for resolving what an account may do.
//!
//! The public server ships plan-free adapters (`infra::capabilities`); a hosted
//! deployment supplies its own [`CapabilityProvider`] backed by its own account
//! data. Core code only ever sees [`Capabilities`] and never a plan or tier.

use api_types::capabilities::{Capabilities, LimitKind, PlanDisplay};
use async_trait::async_trait;
use uuid::Uuid;

use crate::core::CoreResult;

/// What a user may do, plus optional display data the server shows the app.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Entitlements {
    pub capabilities: Capabilities,
    /// Plan label and upgrade/manage pages; `None` on self-hosted servers.
    pub plan: Option<PlanDisplay>,
}

impl Entitlements {
    /// Entitlements with the given capabilities and no display data.
    pub fn plain(capabilities: Capabilities) -> Self {
        Self {
            capabilities,
            plan: None,
        }
    }

    /// The upgrade page to put on a `LimitReached` refusal, if any.
    pub fn upgrade_url(&self) -> Option<String> {
        self.plan.as_ref().and_then(|p| p.upgrade_url.clone())
    }
}

/// Resolves a user's [`Entitlements`].
///
/// Implementations must fail closed: if the entitlements can't be worked out
/// (e.g. its account store is unreachable), return an error rather than
/// guessing. Callers refuse the gated action when this errors.
///
/// The server holds the provider as `Arc<dyn CapabilityProvider>` (see
/// `AppEnv::capabilities`), so the trait must stay object safe: no `Clone`
/// supertrait, no generic methods. A private binary supplies its own
/// implementation without the type showing up in any router, handler or
/// middleware signature.
#[async_trait]
pub trait CapabilityProvider: Send + Sync + 'static {
    /// The entitlements for `user_id` right now.
    async fn resolve(&self, user_id: Uuid) -> CoreResult<Entitlements>;

    /// Deployment-specific wording for a `LimitReached` refusal. `None` lets
    /// the client fall back to its plan-free default sentence.
    fn limit_message(&self, _limit: LimitKind, _caps: &Capabilities) -> Option<String> {
        None
    }
}
