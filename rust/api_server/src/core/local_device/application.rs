use crate::core::{
    CoreError, CoreResult,
    capabilities::{application::limit_reached, env::CapabilityEnv},
    local_device::env::LocalDeviceEnv,
    ports::{
        CreateDeviceOutcome, LocalDeviceRepo, ReplaceDeviceOutcome,
        capabilities::{CapabilityProvider, Entitlements},
    },
};
use api_types::{
    capabilities::LimitKind,
    local_device::{
        CreateLocalDeviceRequest, CreateLocalDeviceResponse, GetLocalDeviceByPhysicalIdRequest,
        GetLocalDeviceByPhysicalIdResponse, GetOrCreateLocalDeviceRequest,
        GetOrCreateLocalDeviceResponse, ListAllDevicesResponse, ListDevicesByPlatformRequest,
        ListDevicesByPlatformResponse, ReplaceLocalDeviceRequest, ReplaceLocalDeviceResponse,
    },
};
use chrono::{DateTime, Duration, Utc};
use uuid::Uuid;

/// Registers a new device, honouring the account's `max_devices` capability.
///
/// The limit is checked and the device inserted atomically by the repo, so two
/// computers registering at the same time can't both slip under the limit.
/// Over the limit: `LimitReached { limit: MaxDevices }` (HTTP 409).
pub async fn create_local_device<E: LocalDeviceEnv + CapabilityEnv>(
    env: E,
    user_id: Uuid,
    payload: CreateLocalDeviceRequest,
) -> CoreResult<CreateLocalDeviceResponse> {
    let ent = env.capabilities().resolve(user_id).await?;
    create_within_limit(&env, &ent, user_id, payload).await
}

/// Shared by `create_local_device` and `get_or_create`: the atomic create, with
/// the repo's limit outcome turned into the `LimitReached` error.
async fn create_within_limit<E: LocalDeviceEnv + CapabilityEnv>(
    env: &E,
    ent: &Entitlements,
    user_id: Uuid,
    payload: CreateLocalDeviceRequest,
) -> CoreResult<CreateLocalDeviceResponse> {
    match env
        .local_device_repo()
        .create(user_id, payload, ent.capabilities.max_devices)
        .await?
    {
        CreateDeviceOutcome::Created(created) => Ok(created),
        CreateDeviceOutcome::LimitReached => Err(limit_reached(
            env.capabilities(),
            ent,
            LimitKind::MaxDevices,
        )),
    }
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

/// Returns this machine's device, registering it first if it is new. A known
/// machine is always returned (even a retired one, and even at the device
/// limit); only a new registration is subject to `max_devices`.
pub async fn get_or_create<E: LocalDeviceEnv + CapabilityEnv>(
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
    // New device: the limit is enforced atomically by the repo.
    let ent = env.capabilities().resolve(user_id).await?;
    let created = create_within_limit(
        &env,
        &ent,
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
/// response. When the account has a `replace_cooldown_days` capability, at most
/// one replacement per that many days; the refusal says when the next one is
/// possible.
pub async fn replace_device<E: LocalDeviceEnv + CapabilityEnv>(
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

    let ent = env.capabilities().resolve(user_id).await?;
    let cooldown_days = ent.capabilities.replace_cooldown_days;
    let cooldown_since = cooldown_days.map(|d| Utc::now() - Duration::days(i64::from(d)));

    match env
        .local_device_repo()
        .replace(user_id, &payload, cooldown_since, user_agent)
        .await?
    {
        ReplaceDeviceOutcome::Done(response) => Ok(response),
        ReplaceDeviceOutcome::CooldownActive { last_replaced_at } => Err(cooldown_error(
            env.capabilities(),
            &ent,
            cooldown_days.unwrap_or(0),
            last_replaced_at,
        )),
    }
}

/// Builds the `LimitReached { ReplaceCooldown }` refusal for a replace inside the
/// cooldown window. Uses the provider's wording when it has one, otherwise a
/// plain sentence naming the first day the next replacement is allowed.
fn cooldown_error<P: CapabilityProvider>(
    provider: &P,
    ent: &Entitlements,
    cooldown_days: u32,
    last_replaced_at: DateTime<Utc>,
) -> CoreError {
    let next = last_replaced_at + Duration::days(i64::from(cooldown_days));
    let message = provider
        .limit_message(LimitKind::ReplaceCooldown, &ent.capabilities)
        .unwrap_or_else(|| {
            format!(
                "A computer was already replaced in the last {cooldown_days} days. \
                 You can replace a computer again from {}.",
                next.format("%Y-%m-%d")
            )
        });
    CoreError::limit_reached(
        LimitKind::ReplaceCooldown,
        Some(cooldown_days),
        Some(message),
        ent.upgrade_url(),
    )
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
    //! Device registration and replacement against mock repos. The limits come
    //! from `FixedCapabilities`, the same provider `LIMITS_MODE=fixed` uses.

    use super::*;
    use crate::infra::capabilities::FixedCapabilities;
    use api_types::{
        capabilities::Capabilities,
        local_device::{ListAllDevicesResponse, ListDevicesByPlatformResponse},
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
        /// Active devices the user already has; `create` compares it with the
        /// `max_devices` it is given, like the real count-then-insert.
        device_count: u32,
        existing_device: Option<GetLocalDeviceByPhysicalIdResponse>,
        last_find_matching_device_call: Arc<Mutex<Option<FindMatchingDeviceCall>>>,
        /// The `max_devices` the application passed to `create`, if called.
        last_create_max: Arc<Mutex<Option<Option<u32>>>>,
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
            max_devices: Option<u32>,
        ) -> CoreResult<CreateDeviceOutcome> {
            *self.last_create_max.lock().unwrap() = Some(max_devices);
            if max_devices.is_some_and(|max| self.device_count >= max) {
                return Ok(CreateDeviceOutcome::LimitReached);
            }
            Ok(CreateDeviceOutcome::Created(CreateLocalDeviceResponse {
                id: Uuid::now_v7(),
                physical_device_id: req.physical_device_id,
                display_name: req.display_name,
                platform: req.platform,
                created_at: Utc::now(),
            }))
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

    // ---------------------------------------------------------------------------
    // Mock env
    // ---------------------------------------------------------------------------

    struct MockDeviceEnv {
        device_repo: MockLocalDeviceRepo,
        capabilities: FixedCapabilities,
    }

    impl LocalDeviceEnv for MockDeviceEnv {
        type LocalDeviceRepo = MockLocalDeviceRepo;
        fn local_device_repo(&self) -> &Self::LocalDeviceRepo {
            &self.device_repo
        }
    }

    impl CapabilityEnv for MockDeviceEnv {
        type Capabilities = FixedCapabilities;
        fn capabilities(&self) -> &Self::Capabilities {
            &self.capabilities
        }
    }

    /// One computer, one replacement per 30 days: the shape of a capped account.
    fn capped() -> Capabilities {
        Capabilities {
            max_devices: Some(1),
            replace_cooldown_days: Some(30),
            ..Capabilities::unlimited()
        }
    }

    /// No limits at all (self-hosted default).
    fn unlimited() -> Capabilities {
        Capabilities::unlimited()
    }

    fn make_env(device_count: u32, caps: Capabilities) -> MockDeviceEnv {
        MockDeviceEnv {
            device_repo: MockLocalDeviceRepo {
                device_count,
                existing_device: None,
                last_find_matching_device_call: Arc::new(Mutex::new(None)),
                last_create_max: Arc::new(Mutex::new(None)),
                replace_behaviour: MockReplaceBehaviour::Done,
                last_replace_cooldown: Arc::new(Mutex::new(None)),
            },
            capabilities: FixedCapabilities::new(caps),
        }
    }

    fn make_env_with_existing(
        device_count: u32,
        caps: Capabilities,
        existing: GetLocalDeviceByPhysicalIdResponse,
    ) -> MockDeviceEnv {
        let mut env = make_env(device_count, caps);
        env.device_repo.existing_device = Some(existing);
        env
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

    /// Asserts the error is the device-limit refusal and says how many devices
    /// the account may have.
    fn assert_device_limit(err: CoreError, expected_allowed: u32) {
        match err {
            CoreError::LimitReached { limit, allowed, .. } => {
                assert_eq!(limit, LimitKind::MaxDevices);
                assert_eq!(allowed, Some(expected_allowed));
            }
            other => panic!("expected LimitReached(MaxDevices), got {other:?}"),
        }
    }

    // ---------------------------------------------------------------------------
    // create_local_device tests
    // ---------------------------------------------------------------------------

    #[tokio::test]
    async fn test_create_device_under_limit() {
        // One device allowed, none registered → created. The limit is handed to
        // the repo, which enforces it atomically.
        let env = make_env(0, capped());
        let max_log = env.device_repo.last_create_max.clone();
        let result = create_local_device(env, Uuid::now_v7(), create_req()).await;
        assert!(result.is_ok());
        assert_eq!(*max_log.lock().unwrap(), Some(Some(1)));
    }

    #[tokio::test]
    async fn test_create_device_at_limit_is_limit_reached() {
        // One device allowed, one registered → LimitReached(MaxDevices, allowed 1).
        let env = make_env(1, capped());
        let err = create_local_device(env, Uuid::now_v7(), create_req())
            .await
            .unwrap_err();
        assert_device_limit(err, 1);
    }

    #[tokio::test]
    async fn test_create_device_unlimited_passes_no_limit() {
        // Without a device limit the repo is asked for no limit at all.
        let env = make_env(100, unlimited());
        let max_log = env.device_repo.last_create_max.clone();
        let result = create_local_device(env, Uuid::now_v7(), create_req()).await;
        assert!(result.is_ok());
        assert_eq!(*max_log.lock().unwrap(), Some(None));
    }

    // ---------------------------------------------------------------------------
    // get_or_create tests
    // ---------------------------------------------------------------------------

    #[tokio::test]
    async fn test_get_or_create_existing_device_bypasses_limit() {
        // Device already registered: even at the limit (1/1), get_or_create
        // returns the existing device and never tries to create one.
        let existing = dummy_existing_device();
        let env = make_env_with_existing(1, capped(), existing.clone());
        let max_log = env.device_repo.last_create_max.clone();
        let resp = get_or_create(env, Uuid::now_v7(), get_or_create_req())
            .await
            .expect("known device");
        assert_eq!(resp.id, existing.id);
        assert!(!resp.was_created);
        assert!(
            max_log.lock().unwrap().is_none(),
            "create must not be called"
        );
    }

    #[tokio::test]
    async fn test_get_or_create_new_device_under_limit() {
        let env = make_env(0, capped());
        let result = get_or_create(env, Uuid::now_v7(), get_or_create_req()).await;
        assert!(result.expect("created").was_created);
    }

    #[tokio::test]
    async fn test_get_or_create_new_device_at_limit_is_limit_reached() {
        // No matching device and already 1/1 → the repo refuses, and the caller
        // gets LimitReached(MaxDevices) rather than a generic conflict.
        let env = make_env(1, capped());
        let err = get_or_create(env, Uuid::now_v7(), get_or_create_req())
            .await
            .unwrap_err();
        assert_device_limit(err, 1);
    }

    #[tokio::test]
    async fn test_get_or_create_unlimited() {
        let env = make_env(50, unlimited());
        let result = get_or_create(env, Uuid::now_v7(), get_or_create_req()).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_get_or_create_passes_display_name_and_platform_unchanged_to_matcher() {
        // Regression guard for the original bug: get_or_create used to short-circuit
        // via a lookup that ignored platform/display_name entirely. Assert the exact
        // tuple the caller supplied reaches the repo's find_matching_device call.
        let env = make_env(0, capped());
        let call_log = env.device_repo.last_find_matching_device_call.clone();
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
        let env = make_env(0, capped());
        let req = GetOrCreateLocalDeviceRequest {
            physical_device_id: "".into(),
            display_name: None,
            platform: "ios".into(),
        };

        let result = get_or_create(env, Uuid::now_v7(), req).await;
        assert!(result.expect("created").was_created);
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
        let env = make_env_with_existing(1, capped(), retired.clone());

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

    fn make_replace_env(caps: Capabilities, behaviour: MockReplaceBehaviour) -> MockDeviceEnv {
        let mut env = make_env(1, caps);
        env.device_repo.replace_behaviour = behaviour;
        env
    }

    #[tokio::test]
    async fn test_replace_succeeds_at_device_limit() {
        // The whole point of DEV-1: a user at 1/1 devices on a new computer can
        // replace the old one. The device limit is not checked for a replace (the
        // active count stays the same), and the response names the old device.
        let env = make_replace_env(capped(), MockReplaceBehaviour::Done);
        let req = replace_req();
        let resp = replace_device(env, Uuid::now_v7(), req.clone(), None)
            .await
            .expect("replace at the limit must succeed");
        assert_eq!(resp.replaced_device_id, req.replaced_device_id);
        assert_eq!(resp.device.physical_device_id, "mac-new");
    }

    #[tokio::test]
    async fn test_replace_passes_cooldown_window_from_capability() {
        // replace_cooldown_days = 30 → the repo must be asked to enforce a
        // cooldown starting 30 days ago.
        let env = make_replace_env(capped(), MockReplaceBehaviour::Done);
        let cooldown_log = env.device_repo.last_replace_cooldown.clone();
        let before = Utc::now();
        replace_device(env, Uuid::now_v7(), replace_req(), None)
            .await
            .expect("replace succeeds");
        let since = cooldown_log
            .lock()
            .unwrap()
            .expect("replace was called")
            .expect("a cooldown capability must pass a window");
        let expected = before - Duration::days(30);
        let drift = (since - expected).num_seconds().abs();
        assert!(drift < 5, "cooldown window off by {drift}s");
    }

    #[tokio::test]
    async fn test_replace_cooldown_is_independent_of_device_limit() {
        // The cooldown is its own capability: a device limit without a cooldown
        // means no cooldown, and the window follows the configured day count.
        let no_cooldown = Capabilities {
            max_devices: Some(1),
            ..Capabilities::unlimited()
        };
        let env = make_replace_env(no_cooldown, MockReplaceBehaviour::Done);
        let log = env.device_repo.last_replace_cooldown.clone();
        replace_device(env, Uuid::now_v7(), replace_req(), None)
            .await
            .expect("replace succeeds");
        assert_eq!(*log.lock().unwrap(), Some(None));

        let seven_days = Capabilities {
            replace_cooldown_days: Some(7),
            ..Capabilities::unlimited()
        };
        let env = make_replace_env(seven_days, MockReplaceBehaviour::Done);
        let log = env.device_repo.last_replace_cooldown.clone();
        let before = Utc::now();
        replace_device(env, Uuid::now_v7(), replace_req(), None)
            .await
            .expect("replace succeeds");
        let since = log.lock().unwrap().expect("called").expect("window");
        assert!(((since - (before - Duration::days(7))).num_seconds()).abs() < 5);
    }

    #[tokio::test]
    async fn test_replace_unlimited_has_no_cooldown() {
        let env = make_replace_env(unlimited(), MockReplaceBehaviour::Done);
        let cooldown_log = env.device_repo.last_replace_cooldown.clone();
        replace_device(env, Uuid::now_v7(), replace_req(), None)
            .await
            .expect("replace succeeds");
        assert_eq!(*cooldown_log.lock().unwrap(), Some(None));
    }

    #[tokio::test]
    async fn test_replace_inside_cooldown_is_limit_reached_with_next_date() {
        // The repo found a replacement 10 days ago. The user gets
        // LimitReached(ReplaceCooldown, allowed 30) whose message names the day
        // the next replacement is possible (last + 30 days), and no plan name.
        let last = Utc::now() - Duration::days(10);
        let env = make_replace_env(capped(), MockReplaceBehaviour::Cooldown(last));
        let err = replace_device(env, Uuid::now_v7(), replace_req(), None)
            .await
            .unwrap_err();
        let next = (last + Duration::days(30)).format("%Y-%m-%d").to_string();
        match err {
            CoreError::LimitReached {
                limit,
                allowed,
                message,
                upgrade_url,
            } => {
                assert_eq!(limit, LimitKind::ReplaceCooldown);
                assert_eq!(allowed, Some(30));
                let message = message.expect("message");
                assert!(message.contains(&next), "message {message:?} lacks {next}");
                assert!(!message.to_lowercase().contains("free"), "{message}");
                assert_eq!(upgrade_url, None, "fixed limits have no upgrade page");
            }
            other => panic!("expected LimitReached, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn test_replace_device_of_another_user_is_not_found() {
        // The repo looks the old device up by (id, user_id); another user's device
        // is simply not found, and that must reach the caller unchanged.
        let env = make_replace_env(capped(), MockReplaceBehaviour::NotFound);
        let err = replace_device(env, Uuid::now_v7(), replace_req(), None)
            .await
            .unwrap_err();
        assert!(matches!(err, CoreError::NotFound { .. }), "got {err:?}");
    }

    #[tokio::test]
    async fn test_replace_without_physical_device_id_is_rejected_before_repo() {
        // Mobile devices have no stable id; a replace needs one to recognise retries.
        let env = make_replace_env(capped(), MockReplaceBehaviour::Done);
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
