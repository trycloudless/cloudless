use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

// ---------------------------------------------------------------------------
// Enums
// ---------------------------------------------------------------------------

/// Subscription pricing tier.
///
/// Stored as lowercase snake_case in PostgreSQL (`subscription_tier` enum)
/// and serialized the same way over the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
#[derive(Default)]
pub enum SubscriptionTier {
    #[default]
    Free,
    Starter,
    Pro,
    Lifetime,
}

impl std::fmt::Display for SubscriptionTier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Free => write!(f, "free"),
            Self::Starter => write!(f, "starter"),
            Self::Pro => write!(f, "pro"),
            Self::Lifetime => write!(f, "lifetime"),
        }
    }
}

impl std::str::FromStr for SubscriptionTier {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "free" => Ok(Self::Free),
            "starter" => Ok(Self::Starter),
            "pro" => Ok(Self::Pro),
            "lifetime" => Ok(Self::Lifetime),
            other => Err(format!("unknown subscription tier: '{}'", other)),
        }
    }
}

/// Subscription lifecycle status.
///
/// Stored as lowercase snake_case in PostgreSQL (`subscription_status` enum).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
#[derive(Default)]
pub enum SubscriptionStatus {
    #[default]
    Active,
    PastDue,
    /// Dodo payment retry in progress. User retains paid-tier read-only access
    /// during this grace period until the subscription is resolved or expires.
    OnHold,
    Canceled,
    Expired,
}

impl std::fmt::Display for SubscriptionStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Active => write!(f, "active"),
            Self::PastDue => write!(f, "past_due"),
            Self::OnHold => write!(f, "on_hold"),
            Self::Canceled => write!(f, "canceled"),
            Self::Expired => write!(f, "expired"),
        }
    }
}

impl std::str::FromStr for SubscriptionStatus {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "active" => Ok(Self::Active),
            "past_due" => Ok(Self::PastDue),
            "on_hold" => Ok(Self::OnHold),
            "canceled" => Ok(Self::Canceled),
            "expired" => Ok(Self::Expired),
            other => Err(format!("unknown subscription status: '{}'", other)),
        }
    }
}

/// Reason for a subscription tier or status change. Recorded in the
/// `subscription_history` table for every mutation.
///
/// Stored as lowercase snake_case in PostgreSQL (`tier_change_reason` enum).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TierChangeReason {
    Initial,
    Upgrade,
    Downgrade,
    Renewal,
    Cancellation,
    Expiration,
    Reactivation,
    LifetimePurchase,
    AdminOverride,
}

impl std::fmt::Display for TierChangeReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Initial => write!(f, "initial"),
            Self::Upgrade => write!(f, "upgrade"),
            Self::Downgrade => write!(f, "downgrade"),
            Self::Renewal => write!(f, "renewal"),
            Self::Cancellation => write!(f, "cancellation"),
            Self::Expiration => write!(f, "expiration"),
            Self::Reactivation => write!(f, "reactivation"),
            Self::LifetimePurchase => write!(f, "lifetime_purchase"),
            Self::AdminOverride => write!(f, "admin_override"),
        }
    }
}

impl std::str::FromStr for TierChangeReason {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "initial" => Ok(Self::Initial),
            "upgrade" => Ok(Self::Upgrade),
            "downgrade" => Ok(Self::Downgrade),
            "renewal" => Ok(Self::Renewal),
            "cancellation" => Ok(Self::Cancellation),
            "expiration" => Ok(Self::Expiration),
            "reactivation" => Ok(Self::Reactivation),
            "lifetime_purchase" => Ok(Self::LifetimePurchase),
            "admin_override" => Ok(Self::AdminOverride),
            other => Err(format!("unknown tier change reason: '{}'", other)),
        }
    }
}

// ---------------------------------------------------------------------------
// Core domain types
// ---------------------------------------------------------------------------

/// A user's subscription record.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Subscription {
    pub id: Uuid,
    pub user_id: Uuid,
    pub tier: SubscriptionTier,
    pub status: SubscriptionStatus,
    pub current_period_start: Option<DateTime<Utc>>,
    pub current_period_end: Option<DateTime<Utc>>,
    pub cancel_at_period_end: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

// ---------------------------------------------------------------------------
// Tier logic
// ---------------------------------------------------------------------------

impl SubscriptionTier {
    /// Whether the tier is a paid tier.
    pub fn is_paid(&self) -> bool {
        !matches!(self, Self::Free)
    }

    /// Numeric rank for comparing tiers. Higher = more premium.
    pub fn rank(&self) -> u8 {
        match self {
            Self::Free => 0,
            Self::Starter => 1,
            Self::Pro => 2,
            Self::Lifetime => 3,
        }
    }

    /// Determines the change reason when transitioning between tiers.
    pub fn change_reason(from: &Self, to: &Self) -> TierChangeReason {
        match to.rank().cmp(&from.rank()) {
            std::cmp::Ordering::Greater => {
                if matches!(to, Self::Lifetime) {
                    TierChangeReason::LifetimePurchase
                } else {
                    TierChangeReason::Upgrade
                }
            }
            std::cmp::Ordering::Less => TierChangeReason::Downgrade,
            std::cmp::Ordering::Equal => TierChangeReason::Renewal,
        }
    }

    /// Computes the effective tier based on the subscription status.
    ///
    /// - Lifetime subscriptions are never downgraded.
    /// - Active and past-due (grace period) subscriptions keep their tier.
    /// - Canceled or expired paid subscriptions fall back to free limits.
    pub fn effective_tier(tier: &Self, status: &SubscriptionStatus) -> Self {
        match (tier, status) {
            (Self::Lifetime, _) => Self::Lifetime,
            // OnHold = Dodo payment retry in progress; user retains access during grace period
            (
                _,
                SubscriptionStatus::Active
                | SubscriptionStatus::PastDue
                | SubscriptionStatus::OnHold,
            ) => *tier,
            _ => Self::Free,
        }
    }
}

impl Subscription {
    /// Returns the effective tier for this subscription, accounting for status and period.
    ///
    /// A subscription cancelled with `cancel_at_period_end = true` retains its paid tier
    /// until `current_period_end` passes, matching the architecture's "access until period
    /// end" contract. Once `subscription.expired` fires, status becomes Expired and the
    /// tier falls to Free via the static fallback.
    pub fn effective_tier(&self) -> SubscriptionTier {
        if self.status == SubscriptionStatus::Canceled
            && self.cancel_at_period_end
            && self.current_period_end.is_some_and(|end| end > Utc::now())
        {
            return self.tier;
        }
        SubscriptionTier::effective_tier(&self.tier, &self.status)
    }
}

impl Subscription {
    /// Returns a placeholder free-tier active subscription (nil IDs).
    pub fn default_free() -> Self {
        let now = Utc::now();
        Self {
            id: Uuid::nil(),
            user_id: Uuid::nil(),
            tier: SubscriptionTier::Free,
            status: SubscriptionStatus::Active,
            current_period_start: None,
            current_period_end: None,
            cancel_at_period_end: false,
            created_at: now,
            updated_at: now,
        }
    }
}

// ---------------------------------------------------------------------------
// Subscription history types
// ---------------------------------------------------------------------------

/// A single entry in the subscription change history.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubscriptionHistoryEntry {
    pub id: Uuid,
    pub subscription_id: Uuid,
    pub user_id: Uuid,
    pub previous_tier: Option<SubscriptionTier>,
    pub new_tier: SubscriptionTier,
    pub previous_status: Option<SubscriptionStatus>,
    pub new_status: SubscriptionStatus,
    pub reason: TierChangeReason,
    pub external_event_id: Option<String>,
    pub metadata: Option<serde_json::Value>,
    pub changed_at: DateTime<Utc>,
}

/// Response for the subscription history endpoint.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubscriptionHistoryResponse {
    pub entries: Vec<SubscriptionHistoryEntry>,
}

// ---------------------------------------------------------------------------
// Plan change request
// ---------------------------------------------------------------------------

/// Request to change the current subscription plan mid-cycle.
#[derive(Debug, Serialize, Deserialize)]
pub struct ChangePlanRequest {
    pub new_tier: SubscriptionTier,
}

// ---------------------------------------------------------------------------
// Checkout / webhook request/response types
// ---------------------------------------------------------------------------

/// Request to create a payment checkout session for a given tier.
#[derive(Debug, Serialize, Deserialize)]
pub struct CreateCheckoutRequest {
    pub tier: SubscriptionTier,
}

/// Response containing the hosted checkout URL and the internal checkout session ID.
#[derive(Debug, Serialize, Deserialize)]
pub struct CreateCheckoutResponse {
    pub checkout_url: String,
    pub checkout_id: Uuid,
}

/// Response containing the Dodo customer portal URL.
#[derive(Debug, Serialize, Deserialize)]
pub struct CreatePortalResponse {
    pub portal_url: String,
}

/// Status of a checkout session, returned by the public status endpoint.
/// Clients use this to show real-time feedback on the billing return page.
#[derive(Debug, Serialize, Deserialize, PartialEq)]
pub struct CheckoutStatusResponse {
    /// "pending" | "completed" | "failed"
    pub status: String,
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_effective_tier_active_paid() {
        assert_eq!(
            SubscriptionTier::effective_tier(&SubscriptionTier::Pro, &SubscriptionStatus::Active),
            SubscriptionTier::Pro
        );
    }

    #[test]
    fn test_effective_tier_past_due_keeps_tier() {
        assert_eq!(
            SubscriptionTier::effective_tier(
                &SubscriptionTier::Starter,
                &SubscriptionStatus::PastDue
            ),
            SubscriptionTier::Starter
        );
    }

    #[test]
    fn test_effective_tier_on_hold_keeps_tier() {
        assert_eq!(
            SubscriptionTier::effective_tier(&SubscriptionTier::Pro, &SubscriptionStatus::OnHold),
            SubscriptionTier::Pro
        );
        assert_eq!(
            SubscriptionTier::effective_tier(
                &SubscriptionTier::Starter,
                &SubscriptionStatus::OnHold
            ),
            SubscriptionTier::Starter
        );
    }

    #[test]
    fn test_effective_tier_canceled_falls_to_free() {
        assert_eq!(
            SubscriptionTier::effective_tier(&SubscriptionTier::Pro, &SubscriptionStatus::Canceled),
            SubscriptionTier::Free
        );
    }

    #[test]
    fn test_effective_tier_expired_falls_to_free() {
        assert_eq!(
            SubscriptionTier::effective_tier(
                &SubscriptionTier::Starter,
                &SubscriptionStatus::Expired
            ),
            SubscriptionTier::Free
        );
    }

    #[test]
    fn test_effective_tier_lifetime_never_downgrades() {
        assert_eq!(
            SubscriptionTier::effective_tier(
                &SubscriptionTier::Lifetime,
                &SubscriptionStatus::Canceled
            ),
            SubscriptionTier::Lifetime
        );
        assert_eq!(
            SubscriptionTier::effective_tier(
                &SubscriptionTier::Lifetime,
                &SubscriptionStatus::Expired
            ),
            SubscriptionTier::Lifetime
        );
    }

    #[test]
    fn test_is_paid() {
        assert!(!SubscriptionTier::Free.is_paid());
        assert!(SubscriptionTier::Starter.is_paid());
        assert!(SubscriptionTier::Pro.is_paid());
        assert!(SubscriptionTier::Lifetime.is_paid());
    }

    #[test]
    fn test_tier_from_str() {
        assert_eq!(
            "free".parse::<SubscriptionTier>().unwrap(),
            SubscriptionTier::Free
        );
        assert_eq!(
            "starter".parse::<SubscriptionTier>().unwrap(),
            SubscriptionTier::Starter
        );
        assert_eq!(
            "pro".parse::<SubscriptionTier>().unwrap(),
            SubscriptionTier::Pro
        );
        assert_eq!(
            "lifetime".parse::<SubscriptionTier>().unwrap(),
            SubscriptionTier::Lifetime
        );
        assert!("invalid".parse::<SubscriptionTier>().is_err());
    }

    #[test]
    fn test_status_from_str() {
        assert_eq!(
            "active".parse::<SubscriptionStatus>().unwrap(),
            SubscriptionStatus::Active
        );
        assert_eq!(
            "past_due".parse::<SubscriptionStatus>().unwrap(),
            SubscriptionStatus::PastDue
        );
        assert_eq!(
            "on_hold".parse::<SubscriptionStatus>().unwrap(),
            SubscriptionStatus::OnHold
        );
        assert_eq!(
            "canceled".parse::<SubscriptionStatus>().unwrap(),
            SubscriptionStatus::Canceled
        );
        assert_eq!(
            "expired".parse::<SubscriptionStatus>().unwrap(),
            SubscriptionStatus::Expired
        );
        assert!("invalid".parse::<SubscriptionStatus>().is_err());
    }

    #[test]
    fn test_tier_display_roundtrip() {
        for tier in [
            SubscriptionTier::Free,
            SubscriptionTier::Starter,
            SubscriptionTier::Pro,
            SubscriptionTier::Lifetime,
        ] {
            assert_eq!(tier.to_string().parse::<SubscriptionTier>().unwrap(), tier);
        }
    }

    #[test]
    fn test_status_display_roundtrip() {
        for status in [
            SubscriptionStatus::Active,
            SubscriptionStatus::PastDue,
            SubscriptionStatus::OnHold,
            SubscriptionStatus::Canceled,
            SubscriptionStatus::Expired,
        ] {
            assert_eq!(
                status.to_string().parse::<SubscriptionStatus>().unwrap(),
                status
            );
        }
    }

    #[test]
    fn test_serde_tier_roundtrip() {
        let tier = SubscriptionTier::Starter;
        let json = serde_json::to_string(&tier).unwrap();
        assert_eq!(json, "\"starter\"");
        let parsed: SubscriptionTier = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, tier);
    }

    #[test]
    fn test_serde_status_roundtrip() {
        let status = SubscriptionStatus::PastDue;
        let json = serde_json::to_string(&status).unwrap();
        assert_eq!(json, "\"past_due\"");
        let parsed: SubscriptionStatus = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, status);
    }

    // --- Tier ranking & change reason ---

    #[test]
    fn test_tier_rank_ordering() {
        assert!(SubscriptionTier::Free.rank() < SubscriptionTier::Starter.rank());
        assert!(SubscriptionTier::Starter.rank() < SubscriptionTier::Pro.rank());
        assert!(SubscriptionTier::Pro.rank() < SubscriptionTier::Lifetime.rank());
    }

    #[test]
    fn test_change_reason_upgrade() {
        assert_eq!(
            SubscriptionTier::change_reason(&SubscriptionTier::Free, &SubscriptionTier::Starter),
            TierChangeReason::Upgrade
        );
        assert_eq!(
            SubscriptionTier::change_reason(&SubscriptionTier::Starter, &SubscriptionTier::Pro),
            TierChangeReason::Upgrade
        );
    }

    #[test]
    fn test_change_reason_downgrade() {
        assert_eq!(
            SubscriptionTier::change_reason(&SubscriptionTier::Pro, &SubscriptionTier::Starter),
            TierChangeReason::Downgrade
        );
        assert_eq!(
            SubscriptionTier::change_reason(&SubscriptionTier::Starter, &SubscriptionTier::Free),
            TierChangeReason::Downgrade
        );
    }

    #[test]
    fn test_change_reason_renewal_same_tier() {
        assert_eq!(
            SubscriptionTier::change_reason(&SubscriptionTier::Pro, &SubscriptionTier::Pro),
            TierChangeReason::Renewal
        );
    }

    #[test]
    fn test_change_reason_lifetime_purchase() {
        assert_eq!(
            SubscriptionTier::change_reason(&SubscriptionTier::Free, &SubscriptionTier::Lifetime),
            TierChangeReason::LifetimePurchase
        );
        assert_eq!(
            SubscriptionTier::change_reason(&SubscriptionTier::Pro, &SubscriptionTier::Lifetime),
            TierChangeReason::LifetimePurchase
        );
    }

    // --- TierChangeReason FromStr/Display ---

    #[test]
    fn test_tier_change_reason_roundtrip() {
        let reasons = [
            TierChangeReason::Initial,
            TierChangeReason::Upgrade,
            TierChangeReason::Downgrade,
            TierChangeReason::Renewal,
            TierChangeReason::Cancellation,
            TierChangeReason::Expiration,
            TierChangeReason::Reactivation,
            TierChangeReason::LifetimePurchase,
            TierChangeReason::AdminOverride,
        ];
        for reason in reasons {
            assert_eq!(
                reason.to_string().parse::<TierChangeReason>().unwrap(),
                reason
            );
        }
    }

    #[test]
    fn test_tier_change_reason_from_str_invalid() {
        assert!("invalid".parse::<TierChangeReason>().is_err());
    }

    // ── Subscription::effective_tier() — period-aware cancellation ───

    fn make_sub(
        tier: SubscriptionTier,
        status: SubscriptionStatus,
        cancel_at_period_end: bool,
        period_end: Option<DateTime<Utc>>,
    ) -> Subscription {
        Subscription {
            id: Uuid::now_v7(),
            user_id: Uuid::now_v7(),
            tier,
            status,
            current_period_start: None,
            current_period_end: period_end,
            cancel_at_period_end,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        }
    }

    #[test]
    fn test_canceled_with_future_period_end_keeps_paid_tier() {
        let future = Utc::now() + chrono::Duration::days(10);
        let sub = make_sub(
            SubscriptionTier::Pro,
            SubscriptionStatus::Canceled,
            true,
            Some(future),
        );
        // User cancelled but still within paid period — must retain Pro limits
        assert_eq!(sub.effective_tier(), SubscriptionTier::Pro);
    }

    #[test]
    fn test_canceled_with_past_period_end_falls_to_free() {
        let past = Utc::now() - chrono::Duration::days(1);
        let sub = make_sub(
            SubscriptionTier::Pro,
            SubscriptionStatus::Canceled,
            true,
            Some(past),
        );
        // Period has elapsed — falls to Free
        assert_eq!(sub.effective_tier(), SubscriptionTier::Free);
    }

    #[test]
    fn test_canceled_without_cancel_at_period_end_falls_to_free_immediately() {
        let future = Utc::now() + chrono::Duration::days(10);
        // cancel_at_period_end = false: no grace period, revoke immediately
        let sub = make_sub(
            SubscriptionTier::Starter,
            SubscriptionStatus::Canceled,
            false,
            Some(future),
        );
        assert_eq!(sub.effective_tier(), SubscriptionTier::Free);
    }

    #[test]
    fn test_canceled_with_no_period_end_falls_to_free() {
        let sub = make_sub(
            SubscriptionTier::Starter,
            SubscriptionStatus::Canceled,
            true,
            None,
        );
        // cancel_at_period_end but no period_end recorded — fall to Free conservatively
        assert_eq!(sub.effective_tier(), SubscriptionTier::Free);
    }

    #[test]
    fn test_active_subscription_keeps_tier_regardless_of_cancel_flag() {
        let future = Utc::now() + chrono::Duration::days(10);
        let sub = make_sub(
            SubscriptionTier::Pro,
            SubscriptionStatus::Active,
            true,
            Some(future),
        );
        assert_eq!(sub.effective_tier(), SubscriptionTier::Pro);
    }
}
