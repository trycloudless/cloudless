use api_types::subscription::*;
use uuid::Uuid;

use crate::core::{
    CoreError, CoreResult, ports::SubscriptionRepo, subscription::env::SubscriptionEnv,
};

/// Ensure a subscription exists for a user. Creates a free-tier subscription
/// if none exists. Called during signup.
pub async fn ensure_subscription<E: SubscriptionEnv>(
    env: &E,
    user_id: Uuid,
) -> CoreResult<Subscription> {
    if let Some(sub) = env.subscription_repo().get_by_user_id(user_id).await? {
        return Ok(sub);
    }

    let sub = env
        .subscription_repo()
        .create(user_id, SubscriptionTier::Free, SubscriptionStatus::Active)
        .await?;

    // Record the initial history entry
    env.subscription_repo()
        .record_history(
            sub.id,
            user_id,
            None,
            SubscriptionTier::Free,
            None,
            SubscriptionStatus::Active,
            TierChangeReason::Initial,
            None,
            None,
        )
        .await?;

    Ok(sub)
}

/// Apply a tier/status change to a subscription and record it in history.
///
/// This is the central mutation method — every subscription change (webhook,
/// admin override, plan change) should go through this to ensure the audit
/// trail is always complete.
#[allow(
    clippy::too_many_arguments,
    reason = "existing signature; changing it is out of scope for a lint-only fix"
)]
pub async fn apply_change<E: SubscriptionEnv>(
    env: &E,
    subscription: &Subscription,
    new_tier: SubscriptionTier,
    new_status: SubscriptionStatus,
    reason: TierChangeReason,
    period_start: Option<chrono::DateTime<chrono::Utc>>,
    period_end: Option<chrono::DateTime<chrono::Utc>>,
    cancel_at_period_end: bool,
    external_event_id: Option<&str>,
    metadata: Option<serde_json::Value>,
) -> CoreResult<Subscription> {
    let updated = env
        .subscription_repo()
        .update_tier_and_status(
            subscription.id,
            new_tier,
            new_status,
            period_start,
            period_end,
            cancel_at_period_end,
        )
        .await?;

    env.subscription_repo()
        .record_history(
            subscription.id,
            subscription.user_id,
            Some(subscription.tier),
            new_tier,
            Some(subscription.status),
            new_status,
            reason,
            external_event_id,
            metadata,
        )
        .await?;

    tracing::info!(
        user_id = %subscription.user_id,
        from_tier = %subscription.tier,
        to_tier = %new_tier,
        reason = %reason,
        "Subscription changed"
    );

    Ok(updated)
}

/// Get the full subscription history for a user.
pub async fn get_history<E: SubscriptionEnv>(
    env: &E,
    user_id: Uuid,
) -> CoreResult<SubscriptionHistoryResponse> {
    let entries = env.subscription_repo().get_history(user_id).await?;
    Ok(SubscriptionHistoryResponse { entries })
}

/// Get a subscription by its provider subscription ID.
pub async fn get_by_provider_subscription_id<E: SubscriptionEnv>(
    env: &E,
    provider_subscription_id: &str,
) -> CoreResult<Subscription> {
    env.subscription_repo()
        .get_by_provider_subscription_id(provider_subscription_id)
        .await?
        .ok_or_else(|| {
            CoreError::not_found(format!(
                "Subscription with provider_subscription_id: {}",
                provider_subscription_id
            ))
        })
}
