use crate::core::{
    CoreError, CoreResult,
    local_device::env::LocalDeviceEnv,
    ports::{LocalDeviceRepo, ReplaceDeviceOutcome},
    subscription::{
        application as sub_app,
        env::{PaymentEnv, SubscriptionEnv},
    },
};
use api_types::{
    local_device::{
        CreateLocalDeviceRequest, CreateLocalDeviceResponse, GetLocalDeviceByPhysicalIdRequest,
        GetLocalDeviceByPhysicalIdResponse, GetOrCreateLocalDeviceRequest,
        GetOrCreateLocalDeviceResponse, ListAllDevicesResponse, ListDevicesByPlatformRequest,
        ListDevicesByPlatformResponse, ReplaceLocalDeviceRequest, ReplaceLocalDeviceResponse,
    },
    subscription::TierUsage,
};
use chrono::{DateTime, Duration, Utc};
use uuid::Uuid;

/// Message of the 409 returned when a new device would exceed the plan's limit.
/// A 409 with a message (not a bare 403) so every client, old ones included, can
/// show the real reason (DEV-1, decision D4).
pub const DEVICE_LIMIT_MESSAGE: &str = "device limit reached for your current plan";

/// On plans with a device limit, at most one replacement per this many days, so a
/// free account can't be used to back up two computers by swapping back and forth
/// (DEV-1, decision D2). Plans without a device limit have no cooldown.
pub const REPLACE_COOLDOWN_DAYS: i64 = 30;

/// Builds the 409 for a new device over the plan limit.
fn device_limit_error() -> CoreError {
    CoreError::conflict(DEVICE_LIMIT_MESSAGE)
}

pub async fn create_local_device<E: LocalDeviceEnv + SubscriptionEnv + PaymentEnv>(
    env: E,
    user_id: Uuid,
    payload: CreateLocalDeviceRequest,
) -> CoreResult<CreateLocalDeviceResponse> {
    let limits = sub_app::get_subscription(&env, user_id).await?.limits;
    let count = env.local_device_repo().count_for_user(user_id).await?;
    if !TierUsage::new(limits, count, 0).can_add_device() {
        return Err(device_limit_error());
    }
    env.local_device_repo().create(user_id, payload).await
}

pub async fn get_by_physical_id<E: LocalDeviceEnv>(
    env: E,
    user_id: Uuid,
    payload: GetLocalDeviceByPhysicalIdRequest,
) -> CoreResult<GetLocalDeviceByPhysicalIdResponse> {
    env.local_device_repo()
        .get_by_physical_id(user_id, &payload.physical_device_id)
        .await
}

pub async fn get_or_create<E: LocalDeviceEnv + SubscriptionEnv + PaymentEnv>(
    env: E,
    user_id: Uuid,
    payload: GetOrCreateLocalDeviceRequest,
) -> CoreResult<GetOrCreateLocalDeviceResponse> {
    // Short-circuit if a matching device is already registered — no limit check needed.
    // See LocalDeviceRepo::find_matching_device for the desktop-vs-mobile matching rules.
    if let Some(existing) = env
        .local_device_repo()
        .find_matching_device(
            user_id,
            &payload.physical_device_id,
            &payload.platform,
            payload.display_name.as_deref(),
        )
        .await?
    {
        // A retired (replaced) device is returned as it is: the client sees
        // retired_at and the server refuses its writes. Never re-created.
        return Ok(GetOrCreateLocalDeviceResponse {
            id: existing.id,
            physical_device_id: existing.physical_device_id,
            display_name: existing.display_name,
            platform: existing.platform,
            created_at: existing.created_at,
            was_created: false,
            retired_at: existing.retired_at,
            replaced_by_device_id: existing.replaced_by_device_id,
        });
    }
    // New device — enforce tier limit before creating.
    let limits = sub_app::get_subscription(&env, user_id).await?.limits;
    let count = env.local_device_repo().count_for_user(user_id).await?;
    if !TierUsage::new(limits, count, 0).can_add_device() {
        return Err(device_limit_error());
    }
    let created = env
        .local_device_repo()
        .create(
            user_id,
            CreateLocalDeviceRequest {
                physical_device_id: payload.physical_device_id,
                display_name: payload.display_name,
                platform: payload.platform,
            },
        )
        .await?;
    Ok(GetOrCreateLocalDeviceResponse {
        id: created.id,
        physical_device_id: created.physical_device_id,
        display_name: created.display_name,
        platform: created.platform,
        created_at: created.created_at,
        was_created: true,
        retired_at: None,
        replaced_by_device_id: None,
    })
}

/// Replaces one of the user's computers with this machine (DEV-1).
///
/// The old device is retired (never deleted, so its backup history stays and stays
/// restorable), its folders are paused, and this machine gets its own device: the
/// two namespaces are never merged. Retrying the same request returns the same
/// response. On plans with a device limit, at most one replacement per
/// [`REPLACE_COOLDOWN_DAYS`]; the refusal says when the next one is possible.
pub async fn replace_device<E: LocalDeviceEnv + SubscriptionEnv + PaymentEnv>(
    env: E,
    user_id: Uuid,
    payload: ReplaceLocalDeviceRequest,
    user_agent: Option<String>,
) -> CoreResult<ReplaceLocalDeviceResponse> {
    // Replacing is a desktop flow: a retry is recognised by this machine's stable id,
    // which mobile devices (empty id) don't have.
    if payload.physical_device_id.trim().is_empty() {
        return Err(CoreError::validation(
            "replacing a computer needs this computer's device id",
        ));
    }

    let limits = sub_app::get_subscription(&env, user_id).await?.limits;
    let now = Utc::now();
    let cooldown_since = limits
        .max_devices
        .map(|_| now - Duration::days(REPLACE_COOLDOWN_DAYS));

    match env
        .local_device_repo()
        .replace(user_id, &payload, cooldown_since, user_agent)
        .await?
    {
        ReplaceDeviceOutcome::Done(response) => Ok(response),
        ReplaceDeviceOutcome::CooldownActive { last_replaced_at } => {
            Err(cooldown_error(last_replaced_at))
        }
    }
}

/// Builds the 409 for a replace inside the cooldown window, naming the first day
/// the next replacement is allowed.
fn cooldown_error(last_replaced_at: DateTime<Utc>) -> CoreError {
    let next = last_replaced_at + Duration::days(REPLACE_COOLDOWN_DAYS);
    CoreError::conflict(format!(
        "a computer was already replaced in the last {REPLACE_COOLDOWN_DAYS} days on your plan; \
         you can replace a computer again from {}",
        next.format("%Y-%m-%d")
    ))
}

pub async fn list_by_platform<E: LocalDeviceEnv>(
    env: E,
    user_id: Uuid,
    payload: ListDevicesByPlatformRequest,
) -> CoreResult<ListDevicesByPlatformResponse> {
    env.local_device_repo()
        .list_by_platform(user_id, &payload.platform)
        .await
}

pub async fn list_all<E: LocalDeviceEnv>(
    env: E,
    user_id: Uuid,
) -> CoreResult<ListAllDevicesResponse> {
    env.local_device_repo().list_all(user_id).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::ports::{
        CreateCheckoutSessionRecord, LocalDeviceRepo, RecordWebhookEventParams,
        SubscriptionProviderFields, SubscriptionRepo,
    };
    use crate::core::subscription::env::SubscriptionEnv;
    use api_types::{
        local_device::{ListAllDevicesResponse, ListDevicesByPlatformResponse},
        subscription::{
            Subscription, SubscriptionHistoryEntry, SubscriptionStatus, SubscriptionTier,
            TierLimits,
        },
    };
    use async_trait::async_trait;
    use chrono::Utc;
    use std::sync::{Arc, Mutex};

    // ---------------------------------------------------------------------------
    // Mock repos
    // ---------------------------------------------------------------------------

    /// Captures the arguments a call to `find_matching_device` was made with, so
    /// tests can assert the application layer forwards them unchanged (guards
    /// against reintroducing a field-skipping short-circuit like the original bug).
    type FindMatchingDeviceCall = (Uuid, String, String, Option<String>);

    /// What the mock's `replace` returns. `Done` builds a plausible response from the
    /// request; `Err` lets tests check that repo errors reach the caller unchanged.
    #[derive(Clone)]
    enum MockReplaceBehaviour {
        Done,
        Cooldown(chrono::DateTime<Utc>),
        NotFound,
    }

    struct MockLocalDeviceRepo {
        device_count: u32,
        existing_device: Option<GetLocalDeviceByPhysicalIdResponse>,
        last_find_matching_device_call: Arc<Mutex<Option<FindMatchingDeviceCall>>>,
        replace_behaviour: MockReplaceBehaviour,
        /// The `cooldown_since` the application passed to `replace`, if called.
        last_replace_cooldown: Arc<Mutex<Option<Option<chrono::DateTime<Utc>>>>>,
    }

    #[async_trait]
    impl LocalDeviceRepo for MockLocalDeviceRepo {
        async fn create(
            &self,
            _user_id: Uuid,
            req: CreateLocalDeviceRequest,
        ) -> CoreResult<CreateLocalDeviceResponse> {
            Ok(CreateLocalDeviceResponse {
                id: Uuid::now_v7(),
                physical_device_id: req.physical_device_id,
                display_name: req.display_name,
                platform: req.platform,
                created_at: Utc::now(),
            })
        }

        async fn get_by_physical_id(
            &self,
            _user_id: Uuid,
            _physical_device_id: &str,
        ) -> CoreResult<GetLocalDeviceByPhysicalIdResponse> {
            unimplemented!()
        }

        async fn list_by_platform(
            &self,
            _user_id: Uuid,
            _platform: &str,
        ) -> CoreResult<ListDevicesByPlatformResponse> {
            unimplemented!()
        }

        async fn list_all(&self, _user_id: Uuid) -> CoreResult<ListAllDevicesResponse> {
            unimplemented!()
        }

        async fn count_for_user(&self, _user_id: Uuid) -> CoreResult<u32> {
            Ok(self.device_count)
        }

        async fn find_matching_device(
            &self,
            user_id: Uuid,
            physical_device_id: &str,
            platform: &str,
            display_name: Option<&str>,
        ) -> CoreResult<Option<GetLocalDeviceByPhysicalIdResponse>> {
            *self.last_find_matching_device_call.lock().unwrap() = Some((
                user_id,
                physical_device_id.to_string(),
                platform.to_string(),
                display_name.map(|s| s.to_string()),
            ));
            Ok(self.existing_device.clone())
        }

        async fn replace(
            &self,
            _user_id: Uuid,
            request: &ReplaceLocalDeviceRequest,
            cooldown_since: Option<chrono::DateTime<Utc>>,
            _user_agent: Option<String>,
        ) -> CoreResult<ReplaceDeviceOutcome> {
            *self.last_replace_cooldown.lock().unwrap() = Some(cooldown_since);
            match &self.replace_behaviour {
                MockReplaceBehaviour::Done => {
                    Ok(ReplaceDeviceOutcome::Done(ReplaceLocalDeviceResponse {
                        device: GetOrCreateLocalDeviceResponse {
                            id: Uuid::now_v7(),
                            physical_device_id: request.physical_device_id.clone(),
                            display_name: request.display_name.clone(),
                            platform: request.platform.clone(),
                            created_at: Utc::now(),
                            was_created: true,
                            retired_at: None,
                            replaced_by_device_id: None,
                        },
                        replaced_device_id: request.replaced_device_id,
                        replaced_at: Utc::now(),
                    }))
                }
                MockReplaceBehaviour::Cooldown(at) => Ok(ReplaceDeviceOutcome::CooldownActive {
                    last_replaced_at: *at,
                }),
                MockReplaceBehaviour::NotFound => Err(CoreError::not_found("device")),
            }
        }
    }

    struct MockSubscriptionRepo {
        tier_limits: TierLimits,
    }

    #[async_trait]
    impl SubscriptionRepo for MockSubscriptionRepo {
        async fn get_by_user_id(&self, _user_id: Uuid) -> CoreResult<Option<Subscription>> {
            Ok(None)
        }

        async fn get_tier_limits(&self, _tier: SubscriptionTier) -> CoreResult<TierLimits> {
            Ok(self.tier_limits.clone())
        }

        async fn get_by_provider_subscription_id(
            &self,
            _id: &str,
        ) -> CoreResult<Option<Subscription>> {
            unimplemented!()
        }

        async fn create(
            &self,
            _user_id: Uuid,
            _tier: SubscriptionTier,
            _status: SubscriptionStatus,
        ) -> CoreResult<Subscription> {
            unimplemented!()
        }

        async fn update_tier_and_status(
            &self,
            _id: Uuid,
            _tier: SubscriptionTier,
            _status: SubscriptionStatus,
            _period_start: Option<chrono::DateTime<Utc>>,
            _period_end: Option<chrono::DateTime<Utc>>,
            _cancel_at_period_end: bool,
        ) -> CoreResult<Subscription> {
            unimplemented!()
        }

        async fn set_provider_ids(
            &self,
            _subscription_id: Uuid,
            _provider_subscription_id: Option<&str>,
            _provider_customer_id: &str,
        ) -> CoreResult<()> {
            unimplemented!()
        }

        async fn update_provider_fields(
            &self,
            _subscription_id: Uuid,
            _provider_status: &str,
            _provider_product_id: Option<&str>,
            _next_billing_date: Option<chrono::DateTime<Utc>>,
            _expires_at: Option<chrono::DateTime<Utc>>,
            _last_webhook_at: Option<chrono::DateTime<Utc>>,
        ) -> CoreResult<()> {
            unimplemented!()
        }

        async fn get_provider_fields(
            &self,
            _subscription_id: Uuid,
        ) -> CoreResult<Option<SubscriptionProviderFields>> {
            unimplemented!()
        }

        async fn record_webhook_event(
            &self,
            _params: RecordWebhookEventParams<'_>,
        ) -> CoreResult<bool> {
            unimplemented!()
        }

        async fn mark_event_processed(
            &self,
            _webhook_id: &str,
            _error: Option<&str>,
        ) -> CoreResult<()> {
            unimplemented!()
        }

        async fn create_checkout_session_record(
            &self,
            _record: CreateCheckoutSessionRecord,
        ) -> CoreResult<()> {
            unimplemented!()
        }

        async fn complete_checkout_session(
            &self,
            _provider_checkout_session_id: &str,
        ) -> CoreResult<()> {
            unimplemented!()
        }

        async fn complete_checkout_session_by_id(&self, _checkout_id: Uuid) -> CoreResult<()> {
            unimplemented!()
        }

        async fn fail_checkout_session_by_id(&self, _checkout_id: Uuid) -> CoreResult<()> {
            unimplemented!()
        }

        async fn get_checkout_session_status(
            &self,
            _checkout_id: Uuid,
            _user_id: Uuid,
        ) -> CoreResult<Option<String>> {
            unimplemented!()
        }

        async fn record_history(
            &self,
            _subscription_id: Uuid,
            _user_id: Uuid,
            _previous_tier: Option<SubscriptionTier>,
            _new_tier: SubscriptionTier,
            _previous_status: Option<SubscriptionStatus>,
            _new_status: SubscriptionStatus,
            _reason: api_types::subscription::TierChangeReason,
            _webhook_id: Option<&str>,
            _metadata: Option<serde_json::Value>,
        ) -> CoreResult<()> {
            unimplemented!()
        }

        async fn get_history(&self, _user_id: Uuid) -> CoreResult<Vec<SubscriptionHistoryEntry>> {
            unimplemented!()
        }

        async fn list_pending_webhook_events(
            &self,
            _min_age_secs: i64,
        ) -> CoreResult<Vec<crate::core::ports::PendingWebhookEvent>> {
            unimplemented!()
        }

        async fn apply_subscription_change_atomic(
            &self,
            _params: crate::core::ports::SubscriptionChangeParams<'_>,
        ) -> CoreResult<()> {
            unimplemented!()
        }
    }

    // ---------------------------------------------------------------------------
    // Mock env
    // ---------------------------------------------------------------------------

    struct MockDeviceEnv {
        device_repo: MockLocalDeviceRepo,
        subscription_repo: MockSubscriptionRepo,
    }

    impl LocalDeviceEnv for MockDeviceEnv {
        type LocalDeviceRepo = MockLocalDeviceRepo;
        fn local_device_repo(&self) -> &Self::LocalDeviceRepo {
            &self.device_repo
        }
    }

    impl SubscriptionEnv for MockDeviceEnv {
        type Repo = MockSubscriptionRepo;
        fn subscription_repo(&self) -> &Self::Repo {
            &self.subscription_repo
        }
    }

    // PaymentEnv: tests exercise subscription-limit logic via the DB path,
    // so billing_enabled() must be true (the default). DisabledPaymentProvider
    // satisfies the trait bounds and is never actually called here.
    impl crate::core::subscription::env::PaymentEnv for MockDeviceEnv {
        type Provider = crate::infra::billing::disabled::DisabledPaymentProvider;
        type Verifier = crate::infra::billing::disabled::DisabledPaymentProvider;

        fn payment_provider(&self) -> &Self::Provider {
            unimplemented!("not used in local_device tests")
        }
        fn payment_webhook_verifier(&self) -> &Self::Verifier {
            unimplemented!("not used in local_device tests")
        }
        fn product_id_for_tier(
            &self,
            _: api_types::subscription::SubscriptionTier,
        ) -> Option<String> {
            None
        }
        fn payment_environment(&self) -> &str {
            ""
        }
        fn return_url_base(&self) -> &str {
            ""
        }
        fn cancel_url_base(&self) -> &str {
            ""
        }
    }

    fn free_limits() -> TierLimits {
        SubscriptionTier::Free.limits()
    }

    fn unlimited_limits() -> TierLimits {
        SubscriptionTier::Pro.limits()
    }

    fn make_env(device_count: u32, limits: TierLimits) -> MockDeviceEnv {
        MockDeviceEnv {
            device_repo: MockLocalDeviceRepo {
                device_count,
                existing_device: None,
                last_find_matching_device_call: Arc::new(Mutex::new(None)),
                replace_behaviour: MockReplaceBehaviour::Done,
                last_replace_cooldown: Arc::new(Mutex::new(None)),
            },
            subscription_repo: MockSubscriptionRepo {
                tier_limits: limits,
            },
        }
    }

    fn make_env_with_existing(
        device_count: u32,
        limits: TierLimits,
        existing: GetLocalDeviceByPhysicalIdResponse,
    ) -> MockDeviceEnv {
        MockDeviceEnv {
            device_repo: MockLocalDeviceRepo {
                device_count,
                existing_device: Some(existing),
                last_find_matching_device_call: Arc::new(Mutex::new(None)),
                replace_behaviour: MockReplaceBehaviour::Done,
                last_replace_cooldown: Arc::new(Mutex::new(None)),
            },
            subscription_repo: MockSubscriptionRepo {
                tier_limits: limits,
            },
        }
    }

    fn dummy_existing_device() -> GetLocalDeviceByPhysicalIdResponse {
        GetLocalDeviceByPhysicalIdResponse {
            id: Uuid::now_v7(),
            physical_device_id: "mac-001".into(),
            display_name: Some("MacBook Pro".into()),
            platform: "macos".into(),
            created_at: Utc::now(),
            retired_at: None,
            replaced_by_device_id: None,
        }
    }

    fn create_req() -> CreateLocalDeviceRequest {
        CreateLocalDeviceRequest {
            physical_device_id: "mac-002".into(),
            display_name: None,
            platform: "macos".into(),
        }
    }

    fn get_or_create_req() -> GetOrCreateLocalDeviceRequest {
        GetOrCreateLocalDeviceRequest {
            physical_device_id: "mac-002".into(),
            display_name: None,
            platform: "macos".into(),
        }
    }

    // ---------------------------------------------------------------------------
    // create_local_device tests
    // ---------------------------------------------------------------------------

    #[tokio::test]
    async fn test_create_device_under_limit() {
        // Free tier allows 1 device; 0 currently registered → should succeed.
        let env = make_env(0, free_limits());
        let result = create_local_device(env, Uuid::now_v7(), create_req()).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_create_device_at_limit_is_rejected() {
        // Free tier allows 1 device; 1 already registered → should be rejected.
        // A 409 Conflict with the reason (DEV-1, D4), not a bare 403.
        let env = make_env(1, free_limits());
        let err = create_local_device(env, Uuid::now_v7(), create_req())
            .await
            .unwrap_err();
        assert_device_limit_conflict(err);
    }

    #[tokio::test]
    async fn test_create_device_pro_tier_no_limit() {
        // Pro tier has no device limit; many devices registered → should succeed.
        let env = make_env(100, unlimited_limits());
        let result = create_local_device(env, Uuid::now_v7(), create_req()).await;
        assert!(result.is_ok());
    }

    // ---------------------------------------------------------------------------
    // get_or_create tests
    // ---------------------------------------------------------------------------

    #[tokio::test]
    async fn test_get_or_create_existing_device_bypasses_limit() {
        // Device already registered: even at the free limit (1/1), get_or_create
        // should short-circuit and return the existing device without checking limits.
        let existing = dummy_existing_device();
        let env = make_env_with_existing(1, free_limits(), existing.clone());
        let result = get_or_create(env, Uuid::now_v7(), get_or_create_req()).await;
        assert!(result.is_ok());
        let resp = result.unwrap();
        assert_eq!(resp.id, existing.id);
        assert!(!resp.was_created);
    }

    #[tokio::test]
    async fn test_get_or_create_new_device_under_limit() {
        // No existing device; free tier has 0 devices registered → should create.
        let env = make_env(0, free_limits());
        let result = get_or_create(env, Uuid::now_v7(), get_or_create_req()).await;
        assert!(result.is_ok());
        assert!(result.unwrap().was_created);
    }

    #[tokio::test]
    async fn test_get_or_create_new_device_at_limit_is_rejected() {
        // No existing device (find_matching_device returns None); free tier is
        // already at 1/1 → limit check should block the creation.
        // A 409 Conflict with the reason (DEV-1, D4), not a bare 403.
        let env = make_env(1, free_limits());
        let err = get_or_create(env, Uuid::now_v7(), get_or_create_req())
            .await
            .unwrap_err();
        assert_device_limit_conflict(err);
    }

    #[tokio::test]
    async fn test_get_or_create_pro_tier_no_limit() {
        let env = make_env(50, unlimited_limits());
        let result = get_or_create(env, Uuid::now_v7(), get_or_create_req()).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_get_or_create_passes_display_name_and_platform_unchanged_to_matcher() {
        // Regression guard for the original bug: get_or_create used to short-circuit
        // via a lookup that ignored platform/display_name entirely. Assert the exact
        // tuple the caller supplied reaches the repo's find_matching_device call.
        let call_log: Arc<Mutex<Option<FindMatchingDeviceCall>>> = Arc::new(Mutex::new(None));
        let env = MockDeviceEnv {
            device_repo: MockLocalDeviceRepo {
                device_count: 0,
                existing_device: None,
                last_find_matching_device_call: call_log.clone(),
                replace_behaviour: MockReplaceBehaviour::Done,
                last_replace_cooldown: Arc::new(Mutex::new(None)),
            },
            subscription_repo: MockSubscriptionRepo {
                tier_limits: free_limits(),
            },
        };
        let user_id = Uuid::now_v7();
        let req = GetOrCreateLocalDeviceRequest {
            physical_device_id: "".into(),
            display_name: Some("My iPhone".into()),
            platform: "ios".into(),
        };

        let result = get_or_create(env, user_id, req).await;
        assert!(result.is_ok());

        let captured = call_log.lock().unwrap().clone();
        assert_eq!(
            captured,
            Some((
                user_id,
                "".to_string(),
                "ios".to_string(),
                Some("My iPhone".to_string())
            ))
        );
    }

    #[tokio::test]
    async fn test_get_or_create_mobile_with_none_display_name_always_creates() {
        // Documents the NULL-never-matches contract at the application layer: a mobile
        // device (empty physical_device_id) with no display_name, and no match found by
        // the repo, must fall through to creating a new device rather than merging into
        // some other nameless device.
        let env = make_env(0, free_limits());
        let req = GetOrCreateLocalDeviceRequest {
            physical_device_id: "".into(),
            display_name: None,
            platform: "ios".into(),
        };

        let result = get_or_create(env, Uuid::now_v7(), req).await;
        assert!(result.is_ok());
        assert!(result.unwrap().was_created);
    }

    /// Asserts the error is the device-limit 409 and carries its message, which old
    /// clients show to the user as is.
    fn assert_device_limit_conflict(err: CoreError) {
        match err {
            CoreError::Conflict { message, .. } => assert_eq!(message, DEVICE_LIMIT_MESSAGE),
            other => panic!("expected device-limit Conflict, got {other:?}"),
        }
    }

    // ---------------------------------------------------------------------------
    // get_or_create on a replaced computer
    // ---------------------------------------------------------------------------

    #[tokio::test]
    async fn test_get_or_create_returns_retired_device_unchanged() {
        // A replaced computer comes back and calls get-or-create with its own
        // machine id. It must get its *own* (retired) row back with retired_at set,
        // never a fresh device, and the limit must not even be consulted (1/1 here).
        let mut retired = dummy_existing_device();
        let replacement_id = Uuid::now_v7();
        retired.retired_at = Some(Utc::now());
        retired.replaced_by_device_id = Some(replacement_id);
        let env = make_env_with_existing(1, free_limits(), retired.clone());

        let resp = get_or_create(env, Uuid::now_v7(), get_or_create_req())
            .await
            .expect("a known machine is always returned");
        assert_eq!(resp.id, retired.id);
        assert!(!resp.was_created);
        assert_eq!(resp.retired_at, retired.retired_at);
        assert_eq!(resp.replaced_by_device_id, Some(replacement_id));
    }

    // ---------------------------------------------------------------------------
    // replace_device tests
    // ---------------------------------------------------------------------------

    fn replace_req() -> ReplaceLocalDeviceRequest {
        ReplaceLocalDeviceRequest {
            replaced_device_id: Uuid::now_v7(),
            physical_device_id: "mac-new".into(),
            display_name: Some("New Mac".into()),
            platform: "macos".into(),
        }
    }

    fn make_replace_env(limits: TierLimits, behaviour: MockReplaceBehaviour) -> MockDeviceEnv {
        let mut env = make_env(1, limits);
        env.device_repo.replace_behaviour = behaviour;
        env
    }

    #[tokio::test]
    async fn test_replace_succeeds_on_free_plan_at_device_limit() {
        // The whole point of DEV-1: a free user (1/1 devices) on a new computer can
        // replace the old one. The device limit is not checked for a replace (the
        // active count stays the same), and the response names the old device.
        let env = make_replace_env(free_limits(), MockReplaceBehaviour::Done);
        let req = replace_req();
        let resp = replace_device(env, Uuid::now_v7(), req.clone(), None)
            .await
            .expect("replace at the limit must succeed");
        assert_eq!(resp.replaced_device_id, req.replaced_device_id);
        assert_eq!(resp.device.physical_device_id, "mac-new");
    }

    #[tokio::test]
    async fn test_replace_on_capped_plan_passes_30_day_cooldown_window() {
        // Free has max_devices = Some(1) → the repo must be asked to enforce a
        // cooldown starting REPLACE_COOLDOWN_DAYS ago (D2).
        let env = make_replace_env(free_limits(), MockReplaceBehaviour::Done);
        let cooldown_log = env.device_repo.last_replace_cooldown.clone();
        let before = Utc::now();
        replace_device(env, Uuid::now_v7(), replace_req(), None)
            .await
            .expect("replace succeeds");
        let since = cooldown_log
            .lock()
            .unwrap()
            .expect("replace was called")
            .expect("capped plan must pass a cooldown");
        let expected = before - Duration::days(REPLACE_COOLDOWN_DAYS);
        let drift = (since - expected).num_seconds().abs();
        assert!(drift < 5, "cooldown window off by {drift}s");
    }

    #[tokio::test]
    async fn test_replace_on_unlimited_plan_has_no_cooldown() {
        // Pro (and self-hosted) have no device limit, so no cooldown either.
        let env = make_replace_env(unlimited_limits(), MockReplaceBehaviour::Done);
        let cooldown_log = env.device_repo.last_replace_cooldown.clone();
        replace_device(env, Uuid::now_v7(), replace_req(), None)
            .await
            .expect("replace succeeds");
        assert_eq!(*cooldown_log.lock().unwrap(), Some(None));
    }

    #[tokio::test]
    async fn test_replace_inside_cooldown_is_conflict_with_next_date() {
        // The repo found a replacement 10 days ago. The user gets a 409 that says
        // from which day the next replacement is possible (last + 30 days).
        let last = Utc::now() - Duration::days(10);
        let env = make_replace_env(free_limits(), MockReplaceBehaviour::Cooldown(last));
        let err = replace_device(env, Uuid::now_v7(), replace_req(), None)
            .await
            .unwrap_err();
        let next = (last + Duration::days(REPLACE_COOLDOWN_DAYS))
            .format("%Y-%m-%d")
            .to_string();
        match err {
            CoreError::Conflict { message, .. } => {
                assert!(message.contains(&next), "message {message:?} lacks {next}")
            }
            other => panic!("expected Conflict, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn test_replace_device_of_another_user_is_not_found() {
        // The repo looks the old device up by (id, user_id); another user's device
        // is simply not found, and that must reach the caller unchanged.
        let env = make_replace_env(free_limits(), MockReplaceBehaviour::NotFound);
        let err = replace_device(env, Uuid::now_v7(), replace_req(), None)
            .await
            .unwrap_err();
        assert!(matches!(err, CoreError::NotFound { .. }), "got {err:?}");
    }

    #[tokio::test]
    async fn test_replace_without_physical_device_id_is_rejected_before_repo() {
        // Mobile devices have no stable id; a replace needs one to recognise retries.
        let env = make_replace_env(free_limits(), MockReplaceBehaviour::Done);
        let cooldown_log = env.device_repo.last_replace_cooldown.clone();
        let mut req = replace_req();
        req.physical_device_id = "  ".into();
        let err = replace_device(env, Uuid::now_v7(), req, None)
            .await
            .unwrap_err();
        assert!(matches!(err, CoreError::Validation { .. }), "got {err:?}");
        assert!(
            cooldown_log.lock().unwrap().is_none(),
            "repo must not be called"
        );
    }
}
