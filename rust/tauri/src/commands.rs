use crate::account_state::{
    backup_env, close_account_index, load_auto_backup, save_auto_backup, turn_off_auto_backup,
    PluginKeyValueStore, AUTO_BACKUP_STORE,
};
use crate::error::{TauriError, TauriResult};
use crate::models::*;
use crate::restore_media_scan::RestoreJobRef;
use crate::session_keys::KeySlots;
use api_types::{
    auth::{LoginRequest, LoginResponse},
    backup_config::{
        BackupExclusionConfig, CreateBackupConfigResponse, CreateBackupConfigUiRequest,
        DecryptedBackupConfigWithRemoteStorage, PreviewBackupExclusionsRequest,
        PreviewBackupExclusionsResponse, RenameBackupConfigRequest, RenameBackupConfigResponse,
        ToggleBackupConfigRequest, ToggleBackupConfigResponse, UnreadableBackupConfig,
        UpdateCleanupTypeRequest, UpdateCleanupTypeResponse, UpdateExclusionConfigResponse,
    },
    backup_job::{
        DecryptedBackupJobDetailResponse, GetBackupJobDetailRequest, GetLatestBackupJobResponse,
        GetResumableBackupJobRequest, GetResumableBackupJobResponse, ListBackupJobsRequest,
        ListBackupJobsResponse,
    },
    capabilities::{Capabilities, CapabilitiesResponse, LimitKind},
    dashboard::GetDashboardStatsResponse,
    email_verification::{
        ResendVerificationRequest, ResendVerificationResponse, VerifyEmailRequest,
        VerifyEmailResponse,
    },
    encrypted_dek::DekKeyType,
    local_device::{
        CreateLocalDeviceRequest, CreateLocalDeviceResponse, DeviceStep,
        GetLocalDeviceByPhysicalIdResponse, GetOrCreateLocalDeviceRequest,
        GetOrCreateLocalDeviceResponse, ListAllDevicesResponse, ReplaceLocalDeviceRequest,
        ReplaceLocalDeviceResponse, RETIRED_DEVICE_MESSAGE,
    },
    policy::{
        AcceptPolicyRequest, AcceptPolicyResponse, GetPendingPoliciesResponse, SkipPolicyRequest,
        SkipPolicyResponse,
    },
    remote_file_version::{
        ListBackedUpFilesResponse, ListBinVersionsResponse, MoveAllVersionsToBinRequest,
        MoveVersionToBinRequest, RestoreVersionFromBinRequest,
    },
    remote_storage::{
        ConnectionProbeReport, CreateRemoteStorageRequest, CreateRemoteStorageResponse,
        DropboxCredentials, GetRemoteStorageRequest, GoogleDriveCredentials,
        ListRemoteStoragesResponse, LocalFilesystemConfig, OneDriveCredentials,
        ReauthRemoteStorageRequest, ReauthRemoteStorageResponse, ReconnectS3StorageRequest,
        ReconnectS3StorageResponse, RemoteStorageConfig, RemoteStorageType, S3Credentials,
        SftpAuthConfig, SftpCredentials, SftpHostKeyPolicy,
    },
    restore_job::{
        DecryptedRestoreJobDetailResponse, GetLatestRestoreJobResponse, GetRestoreJobDetailRequest,
        InterruptedRestoreSummary, ListRestoreJobsRequest, ListRestoreJobsResponse,
    },
    user::{UserCreateRequest, UserCreateResponse},
};
use cloudless_core::applications::restore::storage_factory::ensure_supported_storage_type;
use cloudless_core::{
    adapters::aes_gcm_encryptor::AesGcmEncryptor,
    adapters::google_drive_storage_adaptor::GoogleDriveStorageAdaptor,
    adapters::onedrive_storage_adaptor::OneDriveStorageAdaptor,
    adapters::s3_storage_adaptor::S3StorageAdaptor,
    adapters::sftp_storage_adaptor::SftpStorageAdaptor,
    applications::active_jobs::{ActiveJobGuard, ActiveJobs},
    applications::backup::backup_config::{
        decrypt_backup_job_detail, decrypt_restore_job_detail, encrypt_create_config_request,
        partition_backup_configs,
    },
    applications::backup::backup_job::start_backup,
    applications::backup::env::BackupEnv,
    applications::backup::scheduler::{self, SchedulerConfig, SchedulerEvent, SchedulerExit},
    applications::restore::application::{
        discard_interrupted_restore, find_interrupted_restore, resume_restore,
    },
    applications::restore::env::RestoreEnv,
    applications::restore::restore_job::{start_restore, RestoreFileSelection, RestoreResultType},
    domain::{dek::Dek, derived_keys::DerivedKeys},
    model::file::ObjectKey,
    ports::api::backup_job_api_port::BackupJobApiPort,
    ports::api::policy_api_port::PolicyApiPort,
    ports::api::remote_file_version_api_port::RemoteFileVersionApiPort,
    ports::api::remote_storage_api_port::RemoteStorageApiPort,
    ports::api::restore_job_api_port::RestoreJobApiPort,
    ports::Encryptor,
};
use tauri::{AppHandle, Emitter, State};
use tokio::sync::RwLock;
use tokio_util::sync::CancellationToken;

// ── Phone device id (per account, see `account_state`) ─────────────

/// Opens the store holding the phone's per-account device id.
#[cfg(any(target_os = "android", target_os = "ios"))]
fn phone_device_store(app: &AppHandle) -> TauriResult<PluginKeyValueStore<tauri::Wry>> {
    PluginKeyValueStore::open(app, crate::account_state::PHONE_DEVICE_STORE)
}

/// The signed-in account and this phone's saved device id for it (`None` when
/// nothing is saved for this account; another account's id is never used).
#[cfg(any(target_os = "android", target_os = "ios"))]
async fn phone_account_device_id(
    state: &AppState,
    app: &AppHandle,
) -> TauriResult<(uuid::Uuid, Option<String>)> {
    let user = KeySlots::of(state).current_user().await?;
    let store = phone_device_store(app)?;
    Ok((
        user,
        crate::account_state::stored_phone_device_id(&store, user),
    ))
}

/// Saves `physical_device_id` as this phone's id for `user`, after the server
/// accepted it (register or replace). A failed save is logged, not returned:
/// the server change is done, and failing here would make the user retry with
/// a new id, which registers a duplicate device or hits "already replaced".
/// The next unlock then offers "This is my existing phone" instead.
#[cfg(any(target_os = "android", target_os = "ios"))]
fn persist_phone_device_id_after_success(
    app: &AppHandle,
    user: uuid::Uuid,
    physical_device_id: &str,
) {
    let saved = phone_device_store(app).and_then(|store| {
        crate::account_state::save_phone_device_id(&store, user, physical_device_id)
    });
    if let Err(e) = saved {
        tracing::error!(
            "The server registered this phone but its device id couldn't be saved: {e}"
        );
    }
}

/// Resolves this phone's device step for `user` (MOB-DEV-1). `resolve` is
/// the core `resolve_device_step` with the looked-up id; it is a parameter so
/// the store handling is tested on the host.
///
/// Never registers or adopts a device: a phone with no id saved for this
/// account (or a legacy id the server doesn't know for it) gets a step that
/// asks the user. A failed lookup is returned as the error with the store left
/// unchanged, so the UI retries instead of falling through to a guess.
#[cfg_attr(not(any(target_os = "android", target_os = "ios")), allow(dead_code))]
async fn resolve_phone_device_step<S, F, Fut>(
    store: &S,
    user: uuid::Uuid,
    resolve: F,
) -> TauriResult<DeviceStep>
where
    S: crate::account_state::KeyValueStore,
    F: FnOnce(Option<String>) -> Fut,
    Fut: std::future::Future<Output = TauriResult<DeviceStep>>,
{
    let candidate = crate::account_state::phone_device_candidate(store, user);
    let step = resolve(candidate.physical_device_id()).await?;
    crate::account_state::settle_phone_device_candidate(
        store,
        user,
        &candidate,
        session_device_for_step(&step).is_some(),
    );
    Ok(step)
}

/// Shown when the user picks a device of another platform as "my existing phone".
pub(crate) const PICK_OTHER_PLATFORM_MESSAGE: &str =
    "That device isn't this kind of phone. Pick a device of this platform, or set this phone up as new.";

/// Shown when the user picks a replaced device as "my existing phone".
pub(crate) const PICK_RETIRED_MESSAGE: &str =
    "That device was replaced, so it can't back up any more. Pick another device, or replace one with this phone.";

/// Checks the device the user picked as "This is my existing phone": it must
/// be of this platform and not replaced. (It is on this account: the lookup
/// is account-scoped.)
#[cfg_attr(not(any(target_os = "android", target_os = "ios")), allow(dead_code))]
pub(crate) fn check_existing_phone_pick(
    device: &GetLocalDeviceByPhysicalIdResponse,
    platform: &str,
) -> TauriResult<()> {
    if device.platform != platform {
        return Err(TauriError::user_facing(PICK_OTHER_PLATFORM_MESSAGE));
    }
    if device.retired_at.is_some() {
        return Err(TauriError::user_facing(PICK_RETIRED_MESSAGE));
    }
    Ok(())
}

// ── Auth commands ──────────────────────────────────────────────────

#[tauri::command]
#[tracing::instrument(skip(state, request), fields(email = %crate::logging::mask_email(&request.email)))]
pub async fn create_user(
    state: State<'_, AppState>,
    request: UserCreateRequest,
) -> TauriResult<UserCreateResponse> {
    tracing::info!("Received create_user command");
    Ok(cloudless_core::applications::user::application::create_user(&*state.env, request).await?)
}

/// "Forgot password": asks the server to email a reset link (MOB-DEV-1).
/// Goes through the app's API client and base URL like every other call, so
/// it works in the phone apps too (the WebView `fetch` it replaces did not).
/// Gives the same `Ok(())` whether or not the email has an account; only a
/// failed request is an error.
#[tauri::command]
#[tracing::instrument(skip(state, email), fields(email = %crate::logging::mask_email(&email)))]
pub async fn request_password_reset(state: State<'_, AppState>, email: String) -> TauriResult<()> {
    Ok(
        cloudless_core::applications::user::application::request_password_reset(&*state.env, email)
            .await?,
    )
}

#[tauri::command]
#[tracing::instrument(skip(state, app_handle, request), fields(email = %crate::logging::mask_email(&request.email)))]
pub async fn signup_and_login(
    state: State<'_, AppState>,
    app_handle: AppHandle,
    request: SignupAndLoginRequest,
) -> TauriResult<SignupAndLoginResponse> {
    tracing::info!("Signup and login");

    let create_req = UserCreateRequest {
        name: request.name,
        email: request.email.clone(),
        password: request.password.clone(),
    };
    let user_resp =
        cloudless_core::applications::user::application::create_user(&*state.env, create_req)
            .await?;

    // Only attempt login immediately if the account is already verified.
    // When email verification is required, the frontend navigates to the
    // verification screen; login happens after the code is confirmed.
    if user_resp.email_verified {
        let login_req = LoginRequest {
            email: request.email,
            password: request.password,
        };
        end_session(&state).await;
        clear_tray_account_state(&app_handle).await;
        let login_resp =
            cloudless_core::applications::user::application::login(&*state.env, login_req).await?;
        KeySlots::of(&state).set_account(login_resp.user_id).await;
    }

    Ok(SignupAndLoginResponse {
        user_id: user_resp.id,
        email_verified: user_resp.email_verified,
    })
}

#[tauri::command]
#[tracing::instrument(skip(state, app_handle, request), fields(email = %crate::logging::mask_email(&request.email)))]
pub async fn login(
    state: State<'_, AppState>,
    app_handle: AppHandle,
    request: LoginRequest,
) -> TauriResult<LoginResponse> {
    tracing::info!("Login attempt");
    // Every sign-in starts from a clean session (keys, device, scheduler,
    // recovery key, tokens), whatever the outcome.
    end_session(&state).await;
    clear_tray_account_state(&app_handle).await;
    let resp = cloudless_core::applications::user::application::login(&*state.env, request).await?;
    KeySlots::of(&state).set_account(resp.user_id).await;
    Ok(resp)
}

// ── Email verification commands ───────────────────────────────────

#[tauri::command]
#[tracing::instrument(skip(state, request), fields(email = %crate::logging::mask_email(&request.email)))]
pub async fn verify_email(
    state: State<'_, AppState>,
    request: VerifyEmailRequest,
) -> TauriResult<VerifyEmailResponse> {
    use cloudless_core::applications::user::env::UserEnv;
    use cloudless_core::ports::api::user_api_port::UserApiPort;
    tracing::info!("Verifying email");
    Ok(UserEnv::user_api(&*state.env).verify_email(request).await?)
}

#[tauri::command]
#[tracing::instrument(skip(state, request), fields(email = %crate::logging::mask_email(&request.email)))]
pub async fn resend_verification(
    state: State<'_, AppState>,
    request: ResendVerificationRequest,
) -> TauriResult<ResendVerificationResponse> {
    use cloudless_core::applications::user::env::UserEnv;
    use cloudless_core::ports::api::user_api_port::UserApiPort;
    tracing::info!("Resending verification email");
    Ok(UserEnv::user_api(&*state.env)
        .resend_verification(request)
        .await?)
}

// ── DEK management commands ────────────────────────────────────────

#[tauri::command]
#[tracing::instrument(skip(state, request))]
pub async fn setup_encryption(
    state: State<'_, AppState>,
    request: SetupEncryptionRequest,
) -> TauriResult<()> {
    tracing::info!("Setting up encryption (generating DEK)");
    let user = KeySlots::of(&state).current_user().await?;

    // Core refuses with Conflict if the account already has a password key, so a
    // second setup can never replace the key existing backups are encrypted with.
    let dek = cloudless_core::applications::user::application::setup_encryption(
        &*state.env,
        &request.password,
    )
    .await?;

    let derived_keys = DerivedKeys::derive(&dek)?;
    KeySlots::of(&state).cache(user, dek, derived_keys).await
}

/// Unlocks the encryption key with the password and caches the derived keys.
///
/// Does NOT start the auto-backup scheduler: at this point the current device is not
/// known yet (the cached device id is cleared on lock and empty at startup), and on
/// the desktop the device step may still be pending or the computer may turn out to
/// be a replaced, restore-only one. The scheduler is started by
/// [`auto_start_scheduler_if_enabled`] once the device has been resolved.
///
/// For the same reason it does not close backup jobs left 'running' by an earlier
/// app run: that is per device, so [`close_stale_backup_jobs`] runs where the device
/// is resolved.
#[tauri::command]
#[tracing::instrument(skip(state, request))]
pub async fn unlock_encryption(
    state: State<'_, AppState>,
    request: UnlockEncryptionRequest,
) -> TauriResult<()> {
    tracing::info!("Unlocking encryption (decrypting DEK)");
    let user = KeySlots::of(&state).current_user().await?;

    let dek = cloudless_core::applications::user::application::unlock_dek(
        &*state.env,
        &request.password,
        DekKeyType::Password,
    )
    .await?;

    // Derive purpose-specific keys from the DEK
    let derived_keys = DerivedKeys::derive(&dek)?;
    KeySlots::of(&state).cache(user, dek, derived_keys).await
}

/// Fails the backup jobs this device left 'running' when the app last closed or
/// crashed, once per device per app process.
///
/// Call it where the current device has just been resolved, BEFORE writing it to
/// `device_id_cache`: until then no backup (button, tray, scheduler) can start for
/// it in this process, so every running job of this device is a leftover. Only this
/// device's jobs are failed; another computer of the same account may be backing up
/// right now (FIX-1: this used to run at unlock, before the device was known, and
/// failed every device's running backups).
///
/// A failure is logged, never returned: it must not stop the device step or the
/// app. The leftover jobs then stay 'running' (the scheduler skips their configs)
/// until the next resolution retries. A server from before the fix answers 404.
pub(crate) async fn close_stale_backup_jobs(state: &AppState, device_id: uuid::Uuid) {
    use cloudless_core::applications::backup::stale_jobs::abandon_stale_backup_jobs_once;

    if let Err(e) = abandon_stale_backup_jobs_once(
        state.env.backup_job_api(),
        &state.backup_stale_jobs_cleanup,
        device_id,
    )
    .await
    {
        tracing::warn!(
            %device_id,
            "Couldn't close this device's backup jobs left running by an earlier app run: {}",
            e
        );
    }
}

/// Whether this is the Android or iOS app.
pub(crate) const ON_PHONE: bool = cfg!(any(target_os = "android", target_os = "ios"));

/// Whether the auto-backup scheduler may be started right now, before asking the
/// server about the account's capabilities.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SchedulerStartGate {
    /// Everything local is in place: go on to the capabilities check.
    CheckCapabilities,
    /// The phone apps never run the scheduler (MOB-DEV-1): background work
    /// there needs OS support the app doesn't have yet.
    NotOnPhones,
    /// Auto-backup is not turned on in this app's settings.
    AutoBackupOff,
    /// The encryption key is not unlocked (locked or signed out meanwhile).
    NotUnlocked,
    /// The current device is not known yet (e.g. the desktop device step is pending).
    DeviceNotResolved,
    /// This computer was replaced: it may restore but never back up.
    RestoreOnly,
}

/// Decides whether the scheduler may start. Pure so the rules can be unit-tested:
/// the scheduler needs an unlocked key AND a resolved, active device. Starting it
/// before the device is known used to fail (or, with a stale id, could back up as
/// the wrong device state), and a replaced computer must never run it. On a
/// phone (`on_phone`, see [`ON_PHONE`]) the answer is always "never", whatever
/// the saved setting says.
pub(crate) fn scheduler_start_gate(
    on_phone: bool,
    auto_backup_enabled: bool,
    unlocked: bool,
    device_resolved: bool,
    restore_only: bool,
) -> SchedulerStartGate {
    if on_phone {
        SchedulerStartGate::NotOnPhones
    } else if !auto_backup_enabled {
        SchedulerStartGate::AutoBackupOff
    } else if !unlocked {
        SchedulerStartGate::NotUnlocked
    } else if !device_resolved {
        SchedulerStartGate::DeviceNotResolved
    } else if restore_only {
        SchedulerStartGate::RestoreOnly
    } else {
        SchedulerStartGate::CheckCapabilities
    }
}

/// Auto-starts the scheduler after the current device has been resolved (desktop
/// device step, registering this device, replacing a computer, mobile resolution).
///
/// Starts only if auto-backup is locally enabled, the session is unlocked, the device
/// is known and active, and the account's capabilities allow scheduled backups. A
/// user whose capabilities no longer include scheduled backups must not silently keep
/// the scheduler running, so a definite "not allowed" turns the saved setting off; a failed check
/// keeps the setting but does not start. Never fails the calling command: problems
/// are logged, the device step itself already succeeded.
pub(crate) async fn auto_start_scheduler_if_enabled(state: &AppState, app_handle: &AppHandle) {
    use cloudless_core::ports::api::capabilities_api_port::CapabilitiesApiPort;

    let Ok(user) = KeySlots::of(state).current_user().await else {
        return;
    };
    let Some(settings) = load_auto_backup_settings(app_handle, user) else {
        return;
    };
    let dek = state.dek_cache.read().await.clone();
    let device_resolved = state.device_id_cache.read().await.is_some();
    let restore_only = state.restore_only.load(std::sync::atomic::Ordering::SeqCst);

    let gate = scheduler_start_gate(
        ON_PHONE,
        settings.enabled,
        dek.is_some(),
        device_resolved,
        restore_only,
    );
    let (SchedulerStartGate::CheckCapabilities, Some(dek)) = (gate, dek) else {
        tracing::debug!(?gate, "Auto-backup scheduler not started");
        return;
    };

    let caps = state
        .env
        .capabilities_api()
        .get_capabilities()
        .await
        .map(|c| c.capabilities);
    if let Err(e) = &caps {
        tracing::warn!(
            "Could not check capabilities after device resolution; keeping auto-backup setting: {}",
            e
        );
    }
    let allowed = caps.as_ref().map(|c| c.scheduled_backups).map_err(|_| ());

    match auto_backup_decision(allowed) {
        AutoBackupDecision::Start => {
            // `Start` only follows a successful capabilities check.
            let settings = match &caps {
                Ok(c) => {
                    let adjusted = settings_within_capabilities(&settings, c);
                    if adjusted.interval_minutes != settings.interval_minutes {
                        tracing::info!(
                            saved = settings.interval_minutes,
                            adjusted = adjusted.interval_minutes,
                            "Saved schedule is shorter than the account allows; running at the minimum interval"
                        );
                        if let Err(e) = save_auto_backup_settings(app_handle, user, &adjusted) {
                            tracing::warn!("Failed to save adjusted auto-backup interval: {}", e);
                        }
                    }
                    adjusted
                }
                Err(_) => settings,
            };
            if let Err(e) = start_scheduler_internal(state, app_handle, dek, &settings).await {
                tracing::warn!("Failed to auto-start backup scheduler: {}", e);
            }
        }
        AutoBackupDecision::Disable => {
            tracing::info!(
                "Scheduled backups not included in the account's capabilities; disabling saved setting"
            );
            turn_off_auto_backup_not_allowed(app_handle, user, false);
        }
        AutoBackupDecision::KeepWithoutStarting => {}
    }
}

/// What to do with a locally enabled auto-backup setting after unlock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AutoBackupDecision {
    /// The capabilities allow scheduled backups: start the scheduler.
    Start,
    /// The capabilities definitely do not allow it: turn the saved setting off.
    Disable,
    /// The capabilities could not be checked (offline, server error): keep the saved
    /// setting as it is, but do not start the scheduler this time.
    KeepWithoutStarting,
}

/// Decide what to do with an enabled auto-backup setting given the capabilities check.
///
/// Before this existed a failed check was treated as "not allowed" and silently turned
/// the user's setting off, so one offline unlock lost their choice. Only a definite
/// answer from the server may change the saved setting.
pub(crate) fn auto_backup_decision(allowed: Result<bool, ()>) -> AutoBackupDecision {
    match allowed {
        Ok(true) => AutoBackupDecision::Start,
        Ok(false) => AutoBackupDecision::Disable,
        Err(()) => AutoBackupDecision::KeepWithoutStarting,
    }
}

// ── Config commands ────────────────────────────────────────────────

#[tauri::command]
pub async fn register_local_device(
    state: State<'_, AppState>,
    request: CreateLocalDeviceRequest,
) -> TauriResult<CreateLocalDeviceResponse> {
    let response = cloudless_core::applications::config::application::register_local_device(
        &*state.env,
        request,
    )
    .await?;

    close_stale_backup_jobs(&state, response.id).await;
    *state.device_id_cache.write().await = Some(response.id);

    Ok(response)
}

#[tauri::command(rename_all = "snake_case")]
pub async fn get_local_device(
    state: State<'_, AppState>,
    physical_device_id: String,
) -> TauriResult<Option<GetLocalDeviceByPhysicalIdResponse>> {
    match cloudless_core::applications::config::application::get_local_device(
        &*state.env,
        physical_device_id,
    )
    .await
    {
        Ok(resp) => Ok(Some(resp)),
        Err(_) => Ok(None),
    }
}

#[tauri::command(rename_all = "snake_case")]
pub async fn get_or_create_device(
    state: State<'_, AppState>,
    app: tauri::AppHandle,
    display_name: String,
) -> TauriResult<GetOrCreateLocalDeviceResponse> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let physical_device_id = {
        let _ = &app;
        crate::machine_id::get().unwrap_or_default()
    };
    // A phone uses the id saved for this account, or a new one that is saved
    // only once the server has registered it.
    #[cfg(any(target_os = "android", target_os = "ios"))]
    let (phone_user, physical_device_id) = {
        let (user, stored) = phone_account_device_id(&state, &app).await?;
        (
            user,
            stored.unwrap_or_else(|| uuid::Uuid::now_v7().to_string()),
        )
    };

    let request = GetOrCreateLocalDeviceRequest {
        physical_device_id: physical_device_id.clone(),
        display_name: Some(display_name),
        platform: std::env::consts::OS.to_string(),
    };

    let response = cloudless_core::applications::config::application::get_or_create_local_device(
        &*state.env,
        request,
    )
    .await?;

    close_stale_backup_jobs(&state, response.id).await;
    *state.device_id_cache.write().await = Some(response.id);
    // `get_or_create` hands back a replaced (retired) device unchanged (DEV-1): that
    // machine may restore but not back up, so switch to restore-only.
    set_restore_only(&state, response.retired_at.is_some()).await;

    // On a phone, remember the id for this account now that the server has it.
    #[cfg(any(target_os = "android", target_os = "ios"))]
    persist_phone_device_id_after_success(&app, phone_user, &response.physical_device_id);

    // The device is now known (registered or found): auto-backup may start. The gate
    // refuses a retired device, which is restore-only.
    auto_start_scheduler_if_enabled(&state, &app).await;
    export_recovery_after_unlock(&state, &app).await;

    Ok(response)
}

#[tauri::command]
pub async fn register_remote_storage(
    state: State<'_, AppState>,
    request: CreateRemoteStorageRequest,
) -> TauriResult<CreateRemoteStorageResponse> {
    Ok(
        cloudless_core::applications::config::application::register_remote_storage(
            &*state.env,
            request,
        )
        .await?,
    )
}

/// Expand a leading `~` to the current user's home directory.
/// Paths that don't start with `~` are returned unchanged.
fn expand_tilde(path: &str) -> String {
    if path == "~" || path.starts_with("~/") || path.starts_with("~\\") {
        if let Some(home) = dirs::home_dir() {
            let rest = &path[1..];
            return format!("{}{}", home.display(), rest);
        }
    }
    path.to_string()
}

#[tauri::command]
pub async fn create_backup_config(
    state: State<'_, AppState>,
    request: CreateBackupConfigUiRequest,
) -> TauriResult<CreateBackupConfigResponse> {
    let derived_keys = state
        .derived_keys_cache
        .read()
        .await
        .clone()
        .ok_or_else(TauriError::not_unlocked)?;

    let source_directory = expand_tilde(&request.source_directory);
    let encrypted_request = encrypt_create_config_request(
        &source_directory,
        request.storage_id,
        request.display_name,
        request.local_device_id,
        request.cleanup_type,
        &request.exclusion_config,
        &derived_keys,
    )?;

    Ok(
        cloudless_core::applications::config::application::create_backup_config(
            &*state.env,
            encrypted_request,
        )
        .await?,
    )
}

/// The unlocked key and its derived keys, or "locked".
async fn unlocked_keys(state: &AppState) -> TauriResult<(Dek, DerivedKeys)> {
    let dek = state
        .dek_cache
        .read()
        .await
        .clone()
        .ok_or_else(TauriError::not_unlocked)?;
    let derived_keys = state
        .derived_keys_cache
        .read()
        .await
        .clone()
        .ok_or_else(TauriError::not_unlocked)?;
    Ok((dek, derived_keys))
}

/// Backup folders on this computer that can be read with the unlocked key.
///
/// Folders that can't be read are listed by [`list_unreadable_backup_configs`];
/// this list contains every readable folder.
#[tauri::command(rename_all = "snake_case")]
pub async fn list_backup_configs(
    state: State<'_, AppState>,
    physical_device_id: String,
) -> TauriResult<Vec<DecryptedBackupConfigWithRemoteStorage>> {
    let _timer = crate::logging::CommandTimer::start("list_backup_configs");
    let (dek, derived_keys) = unlocked_keys(&state).await?;

    let response = cloudless_core::applications::config::application::list_backup_configs(
        &*state.env,
        physical_device_id,
    )
    .await?;

    Ok(partition_backup_configs(response.list, &dek, &derived_keys).readable)
}

/// The account's backup folders (all devices) that can be read with the
/// unlocked key. Unreadable ones are listed by [`list_unreadable_backup_configs`].
#[tauri::command]
pub async fn list_all_backup_configs(
    state: State<'_, AppState>,
) -> TauriResult<Vec<DecryptedBackupConfigWithRemoteStorage>> {
    let _timer = crate::logging::CommandTimer::start("list_all_backup_configs");
    let (dek, derived_keys) = unlocked_keys(&state).await?;

    let response =
        cloudless_core::applications::config::application::list_all_backup_configs(&*state.env)
            .await?;

    Ok(partition_backup_configs(response.list, &dek, &derived_keys).readable)
}

/// The account's backup folders (all devices) whose settings or storage can't
/// be decrypted with the unlocked key.
///
/// Only their plain fields are returned (name, ids, storage type, on/off) so the
/// UI can show them as unreadable and let the user turn them off. They are never
/// backed up or scheduled (see the scheduler and `run_backup`).
#[tauri::command]
pub async fn list_unreadable_backup_configs(
    state: State<'_, AppState>,
) -> TauriResult<Vec<UnreadableBackupConfig>> {
    let (dek, derived_keys) = unlocked_keys(&state).await?;

    let response =
        cloudless_core::applications::config::application::list_all_backup_configs(&*state.env)
            .await?;

    Ok(partition_backup_configs(response.list, &dek, &derived_keys).unreadable)
}

#[tauri::command]
pub async fn toggle_backup_config(
    state: State<'_, AppState>,
    request: ToggleBackupConfigRequest,
) -> TauriResult<ToggleBackupConfigResponse> {
    Ok(
        cloudless_core::applications::config::application::toggle_backup_config(
            &*state.env,
            request,
        )
        .await?,
    )
}

#[tauri::command]
pub async fn rename_backup_config(
    state: State<'_, AppState>,
    request: RenameBackupConfigRequest,
) -> TauriResult<RenameBackupConfigResponse> {
    Ok(
        cloudless_core::applications::config::application::rename_backup_config(
            &*state.env,
            request,
        )
        .await?,
    )
}

#[tauri::command]
pub async fn update_cleanup_type(
    state: State<'_, AppState>,
    request: UpdateCleanupTypeRequest,
) -> TauriResult<UpdateCleanupTypeResponse> {
    Ok(
        cloudless_core::applications::config::application::update_cleanup_type(
            &*state.env,
            request,
        )
        .await?,
    )
}

#[tauri::command]
pub async fn preview_backup_exclusions(
    request: PreviewBackupExclusionsRequest,
) -> TauriResult<PreviewBackupExclusionsResponse> {
    Ok(
        cloudless_core::applications::backup::preview_exclusions::preview_backup_exclusions(
            request,
        )
        .await?,
    )
}

#[tauri::command(rename_all = "snake_case")]
pub async fn update_backup_exclusions(
    state: State<'_, AppState>,
    id: uuid::Uuid,
    exclusion_config: BackupExclusionConfig,
) -> TauriResult<UpdateExclusionConfigResponse> {
    let derived_keys = state
        .derived_keys_cache
        .read()
        .await
        .clone()
        .ok_or_else(TauriError::not_unlocked)?;

    let encrypted_request =
        cloudless_core::applications::backup::backup_config::encrypt_update_exclusion_config_request(
            id,
            &exclusion_config,
            &derived_keys,
        )?;

    Ok(
        cloudless_core::applications::config::application::update_exclusion_config(
            &*state.env,
            encrypted_request,
        )
        .await?,
    )
}

#[tauri::command]
pub async fn list_all_devices(state: State<'_, AppState>) -> TauriResult<ListAllDevicesResponse> {
    let _timer = crate::logging::CommandTimer::start("list_all_devices");
    Ok(cloudless_core::applications::config::application::list_all_devices(&*state.env).await?)
}

// ── Desktop device resolution and replacing a computer (DEV-1) ─────

/// This desktop's stable id (`machine_id::get`, i.e. `machine_uid`). Replacing a computer and the desktop
/// device step need it; mobile has no stable machine id, so it is refused there.
fn desktop_physical_device_id() -> TauriResult<String> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        match crate::machine_id::get() {
            Ok(id) if !id.trim().is_empty() => Ok(id),
            Ok(_) => Err(TauriError::from("machine_uid returned an empty id")),
            Err(e) => Err(TauriError::from(e.to_string())),
        }
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        Err(TauriError::user_facing(
            "Replacing a computer is only available in the desktop app.",
        ))
    }
}

/// What a device step means for this session: the device id to cache and whether
/// the session is restore-only. `None` = no device yet (the user must choose), so
/// the cached id and the restore-only flag are left alone.
pub(crate) fn session_device_for_step(step: &DeviceStep) -> Option<(uuid::Uuid, bool)> {
    match step {
        DeviceStep::Proceed { device } => Some((device.id, false)),
        DeviceStep::Retired { device, .. } => Some((device.id, true)),
        DeviceStep::RegisterNew
        | DeviceStep::ChooseNewOrReplace { .. }
        | DeviceStep::MustReplace { .. } => None,
    }
}

/// Switches restore-only mode on or off. Turning it on also stops a running
/// auto-backup scheduler, because every backup from a replaced computer is refused.
pub(crate) async fn set_restore_only(state: &AppState, restore_only: bool) {
    state
        .restore_only
        .store(restore_only, std::sync::atomic::Ordering::SeqCst);
    if restore_only {
        stop_scheduler_internal(state).await;
        tracing::info!("This computer was replaced: restore-only mode");
    }
}

/// Fails with the "this computer was replaced" message when the session is
/// restore-only, so no backup path (button, tray, scheduler) starts one.
pub(crate) fn ensure_can_back_up(restore_only: &std::sync::atomic::AtomicBool) -> TauriResult<()> {
    if restore_only.load(std::sync::atomic::Ordering::SeqCst) {
        return Err(TauriError::user_facing(RETIRED_DEVICE_MESSAGE));
    }
    Ok(())
}

/// Decides what the desktop app does with this machine after unlock (DEV-1, plan D):
/// carry on, register it, ask "new computer or replaces X", require a replace at the
/// device limit, or restore-only for a replaced machine.
///
/// Uses the device lookup, list-all and capabilities endpoints. A known, active machine needs
/// just the lookup, so existing users see no change. A lookup that fails for any
/// reason other than "not found" is an error, never "unknown machine": that would
/// offer to register a machine that is already registered.
///
/// Auto-backup starts here, and only for `Proceed`: while the step is pending
/// (register / choose / must replace) no device is known, and a `Retired` computer
/// is restore-only.
#[tauri::command]
pub async fn resolve_desktop_device(
    state: State<'_, AppState>,
    app_handle: AppHandle,
) -> TauriResult<DeviceStep> {
    let physical_device_id = desktop_physical_device_id()?;
    let step = cloudless_core::applications::config::application::resolve_device_step(
        &*state.env,
        state.env.capabilities_api(),
        Some(physical_device_id),
    )
    .await?;
    start_session_for_step(&state, &app_handle, &step).await;
    Ok(step)
}

/// Starts the session for a resolved device step (desktop and phone): closes
/// stale jobs, caches the device id, sets restore-only, then the scheduler gate
/// and the recovery export. A pending step (register / choose / must replace)
/// starts nothing. Restore-only is set before the scheduler gate, so a replaced
/// device never starts a backup.
async fn start_session_for_step(state: &AppState, app_handle: &AppHandle, step: &DeviceStep) {
    if let Some((device_id, restore_only)) = session_device_for_step(step) {
        close_stale_backup_jobs(state, device_id).await;
        *state.device_id_cache.write().await = Some(device_id);
        set_restore_only(state, restore_only).await;
        // Only reached with a resolved device; the gate also refuses restore-only.
        auto_start_scheduler_if_enabled(state, app_handle).await;
        export_recovery_after_unlock(state, app_handle).await;
    }
}

/// Replaces the computer `replaced_device_id` with this one (DEV-1). The server
/// retires the old device (its backups stay restorable) and registers this machine
/// in one transaction; retrying returns the same result. Also how a replaced
/// computer becomes "my computer" again: it replaces the computer that replaced it.
///
/// Errors are shown as the server words them: a cooldown or "already replaced"
/// Conflict, or "this server needs an update" from a server without the endpoint.
#[tauri::command(rename_all = "snake_case")]
pub async fn replace_device(
    state: State<'_, AppState>,
    app_handle: AppHandle,
    replaced_device_id: uuid::Uuid,
    display_name: String,
) -> TauriResult<ReplaceLocalDeviceResponse> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let physical_device_id = desktop_physical_device_id()?;
    // A phone replaces with the id saved for this account, or a new one that is
    // saved only once the server has done the replace (MOB-DEV-1).
    #[cfg(any(target_os = "android", target_os = "ios"))]
    let (phone_user, physical_device_id) = {
        let (user, stored) = phone_account_device_id(&state, &app_handle).await?;
        (
            user,
            stored.unwrap_or_else(|| uuid::Uuid::now_v7().to_string()),
        )
    };
    let display_name = Some(display_name.trim().to_string()).filter(|n| !n.is_empty());
    let response = cloudless_core::applications::config::application::replace_local_device(
        &*state.env,
        ReplaceLocalDeviceRequest {
            replaced_device_id,
            physical_device_id,
            display_name,
            platform: std::env::consts::OS.to_string(),
        },
    )
    .await?;

    #[cfg(any(target_os = "android", target_os = "ios"))]
    persist_phone_device_id_after_success(
        &app_handle,
        phone_user,
        &response.device.physical_device_id,
    );

    close_stale_backup_jobs(&state, response.device.id).await;
    *state.device_id_cache.write().await = Some(response.device.id);
    set_restore_only(&state, false).await;
    // This machine is now the active computer: auto-backup may start.
    auto_start_scheduler_if_enabled(&state, &app_handle).await;
    export_recovery_after_unlock(&state, &app_handle).await;
    Ok(response)
}

// ── Phone device resolution (MOB-DEV-1) ────────────────────────────

/// Shown when a phone-only device command is called from the desktop app.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
const PHONE_ONLY_MESSAGE: &str = "This is only available in the phone app.";

/// Decides what the phone app does with this phone after unlock: the same
/// [`DeviceStep`] the desktop app gets, from the same resolver.
///
/// Looks up the id saved for this account (or, once, the id an older build
/// saved: it becomes this account's only if the server knows it for this
/// account). A known active phone proceeds; a replaced one is restore-only,
/// set before the scheduler or the recovery export could start. Anything else
/// asks the user (new phone, replace a device, or "This is my existing phone");
/// nothing is registered or adopted here. A failed lookup is returned as an
/// error for the UI to retry.
#[tauri::command]
pub async fn resolve_mobile_device(
    state: State<'_, AppState>,
    app: tauri::AppHandle,
) -> TauriResult<DeviceStep> {
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        let user = KeySlots::of(&state).current_user().await?;
        let store = phone_device_store(&app)?;
        let env = &*state.env;
        let step = resolve_phone_device_step(&store, user, |physical_device_id| async move {
            Ok(
                cloudless_core::applications::config::application::resolve_device_step(
                    env,
                    env.capabilities_api(),
                    physical_device_id,
                )
                .await?,
            )
        })
        .await?;
        start_session_for_step(&state, &app, &step).await;
        Ok(step)
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        let _ = (state, app);
        Err(TauriError::user_facing(PHONE_ONLY_MESSAGE))
    }
}

/// "This is my existing phone": the user says this phone is the device with
/// `physical_device_id` (e.g. after reinstalling the app). An explicit choice
/// only; never made for the user.
///
/// The device is looked up on the server (account-scoped, so another account's
/// device is "not found"). It must be of this platform and not replaced. Its id
/// is then saved for this account, failing loudly if it can't be (otherwise the
/// next unlock would ask again), and the session starts as for any resolved
/// device. Returns the device.
#[tauri::command(rename_all = "snake_case")]
pub async fn confirm_mobile_device(
    state: State<'_, AppState>,
    app: tauri::AppHandle,
    physical_device_id: String,
) -> TauriResult<GetLocalDeviceByPhysicalIdResponse> {
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        let user = KeySlots::of(&state).current_user().await?;
        let device = cloudless_core::applications::config::application::get_local_device(
            &*state.env,
            physical_device_id,
        )
        .await?;
        check_existing_phone_pick(&device, std::env::consts::OS)?;
        let store = phone_device_store(&app)?;
        crate::account_state::save_phone_device_id(&store, user, &device.physical_device_id)?;
        start_session_for_step(
            &state,
            &app,
            &DeviceStep::Proceed {
                device: device.clone(),
            },
        )
        .await;
        Ok(device)
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        let _ = (state, app, physical_device_id);
        Err(TauriError::user_facing(PHONE_ONLY_MESSAGE))
    }
}

// ── Host info commands ─────────────────────────────────────────────

#[tauri::command]
pub async fn get_hostname() -> TauriResult<String> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        hostname::get()?
            .into_string()
            .map_err(|_| TauriError::from("hostname contains invalid UTF-8"))
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        Ok("mobile-device".to_string())
    }
}

#[tauri::command]
pub async fn get_machine_id(
    state: State<'_, AppState>,
    app: tauri::AppHandle,
) -> TauriResult<String> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        let _ = (state, app);
        crate::machine_id::get().map_err(|e| TauriError::from(e.to_string()))
    }
    // The id saved for the signed-in account; "" when none (or signed out).
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        match phone_account_device_id(&state, &app).await {
            Ok((_, id)) => Ok(id.unwrap_or_default()),
            Err(_) => Ok(String::new()),
        }
    }
}

/// The platform name for the frontend (`macos`, `android`, ...). E2E builds
/// may override it with `CLOUDLESS_E2E_PLATFORM`; see [`crate::platform`].
#[tauri::command]
pub async fn get_platform() -> TauriResult<String> {
    Ok(crate::platform::current())
}

/// The diagnostics report exactly as the app would send it: app facts, the
/// first 8 characters of the device id, failed backups among the most
/// recent jobs and the redacted INFO+ log tail (see [`crate::diagnostics`]).
/// The UI previews this text and would send the same text; nothing is sent
/// by this command. Parts that can't be read (job list offline, no log
/// file) are stated in the report instead of failing it.
#[tauri::command]
pub async fn build_diagnostics_report(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    request: api_types::diagnostics::BuildDiagnosticsReportRequest,
) -> TauriResult<api_types::diagnostics::DiagnosticsReportResponse> {
    use crate::diagnostics::{self, FailedJobs, LogSource, ReportFacts};
    let _timer = crate::logging::CommandTimer::start("build_diagnostics_report");

    let app_info = current_app_info(phone_device_info(&app).await);
    let jobs_request = ListBackupJobsRequest {
        page: 1,
        page_size: diagnostics::DIAGNOSTICS_JOBS_CHECKED,
    };
    let failed_jobs = match state.env.backup_job_api().list_jobs(jobs_request).await {
        Ok(response) => FailedJobs::Listed(diagnostics::failed_jobs_from(&response.jobs)),
        Err(e) => {
            tracing::warn!(error = %e, "Couldn't list backup jobs for the diagnostics report");
            FailedJobs::Unavailable
        }
    };

    // Full device ids to strip from the log: the one the UI knows and the
    // one this session resolved.
    let mut known_ids: Vec<String> = request
        .physical_device_id
        .iter()
        .filter(|id| !id.trim().is_empty())
        .cloned()
        .collect();
    if let Some(local) = *state.device_id_cache.read().await {
        known_ids.push(local.to_string());
    }

    let log = match diagnostics::log_dir(&app) {
        Some(dir) => tokio::task::spawn_blocking(move || diagnostics::read_log_source(&dir))
            .await
            .unwrap_or_else(|e| {
                tracing::warn!(error = %e, "Diagnostics log read task failed");
                LogSource::Unreadable
            }),
        None => LogSource::Unreadable,
    };

    let facts = ReportFacts {
        app: app_info,
        device_id: request.physical_device_id.clone(),
        failed_jobs,
    };
    Ok(diagnostics::build_report(&facts, &log, &known_ids))
}

/// Whether the previous run ended in a crash (a panic, see
/// [`crate::crash_marker`]). Answers `true` once, then the marker is gone.
/// Desktop never writes the marker, so it always answers `false`.
#[tauri::command]
pub async fn take_previous_crash(state: State<'_, AppState>) -> TauriResult<bool> {
    let dir = state.data_dir.clone();
    match tokio::task::spawn_blocking(move || crate::crash_marker::take_crash_marker(&dir)).await {
        Ok(Ok(crashed)) => Ok(crashed),
        Ok(Err(e)) => {
            tracing::warn!(error = %e, "Couldn't read the crash marker");
            Err(e.into())
        }
        Err(e) => {
            tracing::warn!(error = %e, "Crash marker task failed");
            Err(TauriError::Internal {
                message: "Couldn't check how the app last closed".to_string(),
            })
        }
    }
}

/// Version, build channel, platform, OS version and model for the phone
/// About screen. On phones the OS version and model come from the device
/// plugin; if it cannot answer they stay `None` and About says "unknown"
/// (the failure is logged). Desktop leaves both `None`.
#[tauri::command]
pub async fn get_app_info(
    app: tauri::AppHandle,
) -> TauriResult<api_types::app_info::AppInfoResponse> {
    Ok(current_app_info(phone_device_info(&app).await))
}

/// The [`get_app_info`] answer for this build and platform, given what the
/// device plugin reported.
fn current_app_info(
    device: Option<tauri_plugin_cloudless_device::DeviceInfo>,
) -> api_types::app_info::AppInfoResponse {
    app_info(crate::platform::current(), cfg!(debug_assertions), device)
}

/// The device plugin's model and OS version on phones, `None` elsewhere or
/// when the plugin fails (logged, never fatal: About still opens).
async fn phone_device_info(
    app: &tauri::AppHandle,
) -> Option<tauri_plugin_cloudless_device::DeviceInfo> {
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        use tauri::Manager;
        let device = app.state::<crate::device_actions::Device>().inner().clone();
        match tokio::task::spawn_blocking(move || device.device_info()).await {
            Ok(Ok(info)) => Some(info),
            Ok(Err(e)) => {
                tracing::warn!(error = %e, "Couldn't read the device model and OS version");
                None
            }
            Err(e) => {
                tracing::warn!(error = %e, "Device info task failed");
                None
            }
        }
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        let _ = app;
        None
    }
}

/// Builds the [`get_app_info`] answer from the platform name, whether this
/// is a debug build and what the device plugin reported. Separate from the
/// command so tests can drive every input.
fn app_info(
    platform: String,
    debug_assertions: bool,
    device: Option<tauri_plugin_cloudless_device::DeviceInfo>,
) -> api_types::app_info::AppInfoResponse {
    let device = device.unwrap_or_default();
    api_types::app_info::AppInfoResponse {
        version: env!("CARGO_PKG_VERSION").to_string(),
        channel: api_types::app_info::channel_for(debug_assertions).to_string(),
        platform,
        os_version: device.os_version,
        model: device.model,
    }
}

/// The network in use: `wifi`, `cellular`, `other` or `none`, read once on
/// phones through the device plugin. Desktop answers [`DESKTOP_NETWORK_TYPE`],
/// so the informational mobile-data warning never shows there. A plugin
/// failure is an error; the UI then starts without the warning.
#[tauri::command]
pub async fn get_network_type(app: tauri::AppHandle) -> TauriResult<String> {
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        use tauri::Manager;
        let device = app.state::<crate::device_actions::Device>().inner().clone();
        let kind = tokio::task::spawn_blocking(move || device.network_type())
            .await
            .map_err(|e| TauriError::from(e.to_string()))?
            .map_err(|e| TauriError::from(e.to_string()))?;
        Ok(kind.as_str().to_string())
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        let _ = app;
        Ok(DESKTOP_NETWORK_TYPE.as_str().to_string())
    }
}

/// What [`get_network_type`] answers on desktop: not a phone network.
#[cfg_attr(any(target_os = "android", target_os = "ios"), allow(dead_code))]
const DESKTOP_NETWORK_TYPE: tauri_plugin_cloudless_device::NetworkType =
    tauri_plugin_cloudless_device::NetworkType::Other;

#[tauri::command]
pub async fn list_remote_storages(
    state: State<'_, AppState>,
) -> TauriResult<ListRemoteStoragesResponse> {
    let _timer = crate::logging::CommandTimer::start("list_remote_storages");
    Ok(
        cloudless_core::applications::config::application::list_remote_storages(&*state.env)
            .await?,
    )
}

#[tauri::command]
#[tracing::instrument(skip(state, request), fields(storage_name = %request.storage_name))]
pub async fn add_remote_storage(
    state: State<'_, AppState>,
    request: AddRemoteStorageRequest,
) -> TauriResult<CreateRemoteStorageResponse> {
    let dek = state
        .dek_cache
        .read()
        .await
        .clone()
        .ok_or_else(TauriError::not_unlocked)?;

    let s3_creds = S3Credentials {
        access_key: request.s3_access_key,
        secret: request.s3_secret,
        region: request.s3_region,
        bucket: request.s3_bucket,
    };
    let config = RemoteStorageConfig::Aws(s3_creds);
    let config_json = serde_json::to_vec(&config)?;

    let encryptor = AesGcmEncryptor::new(&dek)?;
    let encrypted_config = encryptor.encrypt(&config_json)?;

    Ok(
        cloudless_core::applications::config::application::register_remote_storage(
            &*state.env,
            CreateRemoteStorageRequest {
                name: request.storage_name,
                storage_type: RemoteStorageType::Aws,
                config: encrypted_config.into(),
            },
        )
        .await?,
    )
}

// ── Storage setup (uses cached DEK) ───────────────────────────────
// todo: Break this into 2 separate steps, First Create a remote storage and then create backup config.
#[tauri::command]
#[tracing::instrument(skip(state, request), fields(storage_name = %request.storage_name))]
pub async fn complete_storage_setup(
    state: State<'_, AppState>,
    request: CompleteStorageSetupRequest,
) -> TauriResult<CompleteStorageSetupResponse> {
    tracing::info!("Starting storage setup: {}", request.storage_name);

    let dek = state
        .dek_cache
        .read()
        .await
        .clone()
        .ok_or_else(TauriError::not_unlocked)?;

    let s3_creds = S3Credentials {
        access_key: request.s3_access_key,
        secret: request.s3_secret,
        region: request.s3_region,
        bucket: request.s3_bucket,
    };
    let config = RemoteStorageConfig::Aws(s3_creds);
    let config_json = serde_json::to_vec(&config)?;

    let encryptor = AesGcmEncryptor::new(&dek)?;
    let encrypted_config = encryptor.encrypt(&config_json)?;

    let storage_response =
        cloudless_core::applications::config::application::register_remote_storage(
            &*state.env,
            CreateRemoteStorageRequest {
                name: request.storage_name,
                storage_type: RemoteStorageType::Aws,
                config: encrypted_config.into(),
            },
        )
        .await?;

    let derived_keys = state
        .derived_keys_cache
        .read()
        .await
        .clone()
        .ok_or_else(TauriError::not_unlocked)?;

    let source_directory = expand_tilde(&request.source_directory);
    let encrypted_config_request = encrypt_create_config_request(
        &source_directory,
        storage_response.id,
        "Default Backup".to_string(),
        request.local_device_id,
        Default::default(),
        &BackupExclusionConfig::default(),
        &derived_keys,
    )?;

    let config_response = cloudless_core::applications::config::application::create_backup_config(
        &*state.env,
        encrypted_config_request,
    )
    .await?;

    Ok(CompleteStorageSetupResponse {
        storage_id: storage_response.id,
        config_id: config_response.id,
    })
}

// ── S3 connection test ─────────────────────────────────────────────

#[tauri::command]
#[tracing::instrument(skip(request), fields(bucket = %request.s3_bucket, region = %request.s3_region))]
pub async fn test_s3_connection(
    request: TestS3ConnectionRequest,
) -> TauriResult<ConnectionProbeReport> {
    tracing::info!("Testing S3 connection");
    let creds = S3Credentials {
        access_key: request.s3_access_key,
        secret: request.s3_secret,
        region: request.s3_region,
        bucket: request.s3_bucket,
    };

    let storage = S3StorageAdaptor::new(creds).await?;
    // Write, read back and delete a small test object, reporting each step, so the
    // user learns before the first backup whether clean-up will be able to free space.
    let report = cloudless_core::services::storage_probe::probe_storage_connection(&storage).await;
    tracing::info!(
        write = report.write.passed(),
        read = report.read.passed(),
        delete = report.delete.passed(),
        "S3 connection probe finished"
    );
    Ok(report)
}

/// Reconnects an existing S3 storage with new access keys (e.g. after the old keys
/// were rotated or revoked).
///
/// 1. Fetches and decrypts the stored config; only the keys are replaced, bucket and
///    region stay as stored so the record can't be pointed at different data.
/// 2. Runs the write/read/delete connection test with the new keys.
/// 3. Saves (encrypted, via the server's reauth endpoint) only when the test shows
///    backups can run; otherwise returns the report with `saved: false` and the old
///    config is left untouched.
///
/// The request is skipped in tracing and the keys are never logged or returned.
#[tauri::command]
#[tracing::instrument(skip(state, request), fields(storage_id = %request.storage_id))]
pub async fn reconnect_s3_storage(
    state: State<'_, AppState>,
    request: ReconnectS3StorageRequest,
) -> TauriResult<ReconnectS3StorageResponse> {
    tracing::info!("Starting S3 storage reconnect");
    let dek = state
        .dek_cache
        .read()
        .await
        .clone()
        .ok_or_else(TauriError::not_unlocked)?;

    let storage_response = RestoreEnv::remote_storage_api(&*state.env)
        .get_by_id(GetRemoteStorageRequest {
            id: request.storage_id,
        })
        .await
        .map_err(|e| TauriError::from(format!("Failed to fetch storage: {}", e)))?;
    // Storage types added in a later version can't be opened or reconnected here.
    ensure_supported_storage_type(&storage_response.storage.storage_type)?;
    let encrypted_data: cloudless_core::model::base::EncryptedData = storage_response
        .storage
        .config
        .try_into()
        .map_err(|e| TauriError::from(format!("Failed to parse encrypted config: {}", e)))?;
    let encryptor = AesGcmEncryptor::new(&dek)?;
    let existing_config: RemoteStorageConfig =
        serde_json::from_slice(&encryptor.decrypt(&encrypted_data)?)?;

    let new_creds = cloudless_core::applications::config::application::rekey_s3_credentials(
        existing_config,
        &request.s3_access_key,
        &request.s3_secret,
    )?;

    // Test the new keys against the stored bucket before anything is saved.
    let storage = S3StorageAdaptor::new(new_creds.clone()).await?;
    let probe = cloudless_core::services::storage_probe::probe_storage_connection(&storage).await;
    if !probe.can_back_up() {
        tracing::warn!(
            write = probe.write.passed(),
            read = probe.read.passed(),
            "S3 reconnect: connection test failed, keeping the stored keys"
        );
        return Ok(ReconnectS3StorageResponse {
            saved: false,
            probe,
        });
    }

    let config_json = serde_json::to_vec(&RemoteStorageConfig::Aws(new_creds))?;
    let encrypted_config = encryptor.encrypt(&config_json)?;
    cloudless_core::applications::config::application::reconnect_remote_storage(
        &*state.env,
        ReauthRemoteStorageRequest {
            id: request.storage_id,
            config: encrypted_config.into(),
        },
    )
    .await?;

    tracing::info!(
        delete = probe.delete.passed(),
        "S3 reconnect: new keys tested and saved"
    );
    Ok(ReconnectS3StorageResponse { saved: true, probe })
}

// ── Local filesystem storage ──────────────────────────────────────

#[tauri::command(rename_all = "snake_case")]
#[tracing::instrument(skip(state, request), fields(storage_name = %request.storage_name, root_path = %request.root_path))]
pub async fn add_local_storage(
    state: State<'_, AppState>,
    request: AddLocalStorageRequest,
) -> TauriResult<CreateRemoteStorageResponse> {
    let dek = state
        .dek_cache
        .read()
        .await
        .clone()
        .ok_or_else(TauriError::not_unlocked)?;

    // Validate the path exists and is a directory
    let path = std::path::Path::new(&request.root_path);
    if !path.exists() {
        return Err(TauriError::from(format!(
            "Directory does not exist: {}",
            request.root_path
        )));
    }
    if !path.is_dir() {
        return Err(TauriError::from(format!(
            "Path is not a directory: {}",
            request.root_path
        )));
    }

    let config = RemoteStorageConfig::LocalFilesystem(LocalFilesystemConfig {
        root_path: request.root_path,
    });
    let config_json = serde_json::to_vec(&config)?;

    let encryptor = AesGcmEncryptor::new(&dek)?;
    let encrypted_config = encryptor.encrypt(&config_json)?;

    Ok(
        cloudless_core::applications::config::application::register_remote_storage(
            &*state.env,
            CreateRemoteStorageRequest {
                name: request.storage_name,
                storage_type: RemoteStorageType::LocalFilesystem,
                config: encrypted_config.into(),
            },
        )
        .await?,
    )
}

#[tauri::command(rename_all = "snake_case")]
#[tracing::instrument(skip(request), fields(root_path = %request.root_path))]
pub async fn test_local_connection(request: TestLocalConnectionRequest) -> TauriResult<bool> {
    tracing::info!("Testing local filesystem connection");

    let path = std::path::Path::new(&request.root_path);
    if !path.exists() {
        return Err(TauriError::from(format!(
            "Directory does not exist: {}",
            request.root_path
        )));
    }
    if !path.is_dir() {
        return Err(TauriError::from(format!(
            "Path is not a directory: {}",
            request.root_path
        )));
    }

    // Verify we can write to the directory by creating and removing a temp file
    let test_file = path.join(".cloudless-connection-test");
    tokio::fs::write(&test_file, b"test").await.map_err(|e| {
        TauriError::from(format!(
            "Directory is not writable: {} ({})",
            request.root_path, e
        ))
    })?;
    tokio::fs::remove_file(&test_file).await.ok();

    Ok(true)
}

// ── SFTP storage ─────────────────────────────────────────────────

fn build_sftp_auth_config(
    auth_method: &str,
    password: Option<String>,
    private_key_pem: Option<String>,
    private_key_passphrase: Option<String>,
) -> TauriResult<SftpAuthConfig> {
    match auth_method {
        "password" => {
            let password = password.filter(|p| !p.is_empty()).ok_or_else(|| {
                TauriError::user_facing("Password is required for SFTP password authentication.")
            })?;
            Ok(SftpAuthConfig::Password { password })
        }
        "private_key" | "private-key" | "key" => {
            let private_key_pem = private_key_pem
                .filter(|k| !k.trim().is_empty())
                .ok_or_else(|| {
                    TauriError::from(
                        "SSH private key is required for SFTP private key authentication.",
                    )
                })?;
            Ok(SftpAuthConfig::PrivateKey {
                private_key_pem,
                passphrase: private_key_passphrase.filter(|p| !p.is_empty()),
            })
        }
        _ => Err(TauriError::from(
            "Unsupported SFTP authentication method. Use password or private_key.",
        )),
    }
}

#[allow(
    clippy::too_many_arguments,
    reason = "existing signature; changing it is out of scope for a lint-only fix"
)]
fn build_sftp_credentials(
    host: String,
    port: u16,
    username: String,
    auth_method: String,
    password: Option<String>,
    private_key_pem: Option<String>,
    private_key_passphrase: Option<String>,
    remote_root_path: String,
    known_host_key: Option<String>,
) -> TauriResult<SftpCredentials> {
    Ok(SftpCredentials {
        host,
        port,
        username,
        auth: build_sftp_auth_config(
            &auth_method,
            password,
            private_key_pem,
            private_key_passphrase,
        )?,
        remote_root_path,
        host_key_policy: SftpHostKeyPolicy::Strict,
        known_host_key,
    })
}

#[tauri::command(rename_all = "snake_case")]
#[tracing::instrument(skip(request), fields(host = %request.host, port = request.port, username = %request.username))]
pub async fn test_sftp_connection(
    request: TestSftpConnectionRequest,
) -> TauriResult<TestSftpConnectionResponse> {
    tracing::info!("Testing SFTP connection");

    let creds = build_sftp_credentials(
        request.host,
        request.port,
        request.username,
        request.auth_method,
        request.password,
        request.private_key_pem,
        request.private_key_passphrase,
        request.remote_root_path,
        request.known_host_key,
    )?;
    let result = SftpStorageAdaptor::test_connection(creds).await?;

    Ok(TestSftpConnectionResponse {
        host_key_fingerprint: result.host_key_fingerprint,
        root_exists: result.root_exists,
        root_writable: result.root_writable,
    })
}

#[tauri::command(rename_all = "snake_case")]
#[tracing::instrument(skip(state, request), fields(storage_name = %request.storage_name, host = %request.host, port = request.port, username = %request.username))]
pub async fn add_sftp_storage(
    state: State<'_, AppState>,
    request: AddSftpStorageRequest,
) -> TauriResult<CreateRemoteStorageResponse> {
    let known_host_key = request
        .known_host_key
        .clone()
        .filter(|k| !k.trim().is_empty())
        .ok_or_else(|| {
            TauriError::user_facing(
                "Confirm the server fingerprint before saving this SFTP storage.",
            )
        })?;

    let dek = state
        .dek_cache
        .read()
        .await
        .clone()
        .ok_or_else(TauriError::not_unlocked)?;

    let config = RemoteStorageConfig::Sftp(build_sftp_credentials(
        request.host,
        request.port,
        request.username,
        request.auth_method,
        request.password,
        request.private_key_pem,
        request.private_key_passphrase,
        request.remote_root_path,
        Some(known_host_key),
    )?);
    let config_json = serde_json::to_vec(&config)?;

    let encryptor = AesGcmEncryptor::new(&dek)?;
    let encrypted_config = encryptor.encrypt(&config_json)?;

    Ok(
        cloudless_core::applications::config::application::register_remote_storage(
            &*state.env,
            CreateRemoteStorageRequest {
                name: request.storage_name,
                storage_type: RemoteStorageType::Sftp,
                config: encrypted_config.into(),
            },
        )
        .await?,
    )
}

// ── Browser OAuth flow control (UX-SETUP-05) ───────────────────────

/// Opens the running OAuth flow's authorization page in the browser again,
/// without starting a new flow (which would bind a second listener).
#[tauri::command(rename_all = "snake_case")]
pub async fn reopen_oauth_url(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> TauriResult<()> {
    let url = state
        .oauth
        .current_url()
        .ok_or_else(|| TauriError::user_facing(crate::oauth_flow::NO_OAUTH_FLOW_MESSAGE))?;
    use tauri_plugin_opener::OpenerExt;
    app.opener()
        .open_url(&url, None::<&str>)
        .map_err(|e| TauriError::from(format!("Failed to open browser: {}", e)))
}

/// Stops the running OAuth flow's wait for the browser. The pending
/// `add_*_storage` / `reauth_*` call then fails with "Connecting was cancelled."
/// Returns whether a flow was running.
#[tauri::command(rename_all = "snake_case")]
pub async fn cancel_oauth(state: State<'_, AppState>) -> TauriResult<bool> {
    let cancelled = state.oauth.cancel();
    tracing::info!(cancelled, "OAuth flow cancel requested");
    Ok(cancelled)
}

// ── Google Drive storage ───────────────────────────────────────────

/// Runs OAuth2 PKCE flow, encrypts credentials, and registers Google Drive storage.
#[tauri::command(rename_all = "snake_case")]
#[tracing::instrument(skip(state, app), fields(storage_name = %storage_name))]
pub async fn add_google_drive_storage(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    storage_name: String,
) -> TauriResult<CreateRemoteStorageResponse> {
    tracing::info!("Starting Google Drive storage setup: {}", storage_name);

    let client_id = std::env::var("GOOGLE_CLIENT_ID")
        .or_else(|_| {
            option_env!("GOOGLE_CLIENT_ID")
                .map(String::from)
                .ok_or(std::env::VarError::NotPresent)
        })
        .map_err(|_| {
            TauriError::from("GOOGLE_CLIENT_ID not configured. Set it as an environment variable or bake it in at build time.")
        })?;

    // 1. Run OAuth flow (opens browser, waits for callback)
    let client_secret = crate::google_auth::google_client_secret();
    let flow = state.oauth.begin();
    let creds = crate::google_auth::google_drive_oauth_flow(
        &app,
        &client_id,
        client_secret.as_deref(),
        &flow,
    )
    .await?;
    drop(flow);

    // 2. Get DEK for encryption
    let dek = state
        .dek_cache
        .read()
        .await
        .clone()
        .ok_or_else(TauriError::not_unlocked)?;

    // 3. Encrypt credentials (same pattern as S3)
    let config = RemoteStorageConfig::GoogleDrive(creds);
    let config_json = serde_json::to_vec(&config)?;
    let encryptor = AesGcmEncryptor::new(&dek)?;
    let encrypted_config = encryptor.encrypt(&config_json)?;

    // 4. Register via API
    Ok(
        cloudless_core::applications::config::application::register_remote_storage(
            &*state.env,
            CreateRemoteStorageRequest {
                name: storage_name,
                storage_type: RemoteStorageType::GoogleDrive,
                config: encrypted_config.into(),
            },
        )
        .await?,
    )
}

/// Reauthorizes a Google Drive remote storage whose token has expired.
///
/// 1. Fetches the existing storage config and decrypts it client-side.
/// 2. Runs a fresh OAuth2 PKCE flow (opens browser).
/// 3. Fetches Google userinfo to get the new account's identity.
/// 4. Compares `google_user_id` with the stored value (identity verification).
/// 5. On match: updates credentials (preserving `root_folder_id`), encrypts, and
///    calls server reauth endpoint to reset status to Active.
/// 6. On mismatch: returns an error — never sends to server.
#[tauri::command(rename_all = "snake_case")]
#[tracing::instrument(skip(state, app), fields(storage_id = %storage_id))]
pub async fn reauth_google_drive_storage(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    storage_id: uuid::Uuid,
) -> TauriResult<ReauthRemoteStorageResponse> {
    tracing::info!("Starting Google Drive reauth for storage: {}", storage_id);

    // 1. Fetch existing storage and decrypt config
    let dek = state
        .dek_cache
        .read()
        .await
        .clone()
        .ok_or_else(TauriError::not_unlocked)?;

    let storage_response = RestoreEnv::remote_storage_api(&*state.env)
        .get_by_id(GetRemoteStorageRequest { id: storage_id })
        .await
        .map_err(|e| TauriError::from(format!("Failed to fetch storage: {}", e)))?;

    // Storage types added in a later version can't be opened or reconnected here.
    ensure_supported_storage_type(&storage_response.storage.storage_type)?;
    let encrypted_data: cloudless_core::model::base::EncryptedData = storage_response
        .storage
        .config
        .try_into()
        .map_err(|e| TauriError::from(format!("Failed to parse encrypted config: {}", e)))?;
    let encryptor = AesGcmEncryptor::new(&dek)?;
    let decrypted_config = encryptor.decrypt(&encrypted_data)?;
    let existing_config: RemoteStorageConfig = serde_json::from_slice(&decrypted_config)?;

    let existing_gdrive = match existing_config {
        RemoteStorageConfig::GoogleDrive(creds) => creds,
        _ => {
            return Err(TauriError::from(
                "Storage is not Google Drive — cannot reauth",
            ));
        }
    };

    // 2. Run OAuth flow. Prefer the secret stored with the storage (matches its
    //    client_id); fall back to the build-time secret for older storages.
    let client_id = existing_gdrive.client_id.clone();
    let client_secret = existing_gdrive
        .client_secret
        .clone()
        .or_else(crate::google_auth::google_client_secret);
    let flow = state.oauth.begin();
    let new_creds = crate::google_auth::google_drive_oauth_flow(
        &app,
        &client_id,
        client_secret.as_deref(),
        &flow,
    )
    .await?;
    drop(flow);

    // 3. Client-side identity verification
    // Compare the new google_user_id with the stored one.
    // For storages created before identity capture, skip verification (first reauth
    // establishes the identity).
    if let Some(ref stored_user_id) = existing_gdrive.google_user_id {
        if let Some(ref new_user_id) = new_creds.google_user_id {
            if stored_user_id != new_user_id {
                let stored_email = existing_gdrive
                    .google_user_email
                    .as_deref()
                    .unwrap_or("unknown");
                let new_email = new_creds.google_user_email.as_deref().unwrap_or("unknown");
                return Err(TauriError::from(format!(
                    "Different Google account detected. Expected account: {} but got: {}. \
                     Please sign in with the same Google account to prevent data loss.",
                    stored_email, new_email
                )));
            }
        }
    }

    // 4. Build updated credentials — preserve root_folder_id from original config
    let updated_creds = GoogleDriveCredentials {
        client_id,
        client_secret,
        refresh_token: new_creds.refresh_token,
        root_folder_id: existing_gdrive.root_folder_id,
        google_user_id: new_creds.google_user_id.or(existing_gdrive.google_user_id),
        google_user_email: new_creds
            .google_user_email
            .or(existing_gdrive.google_user_email),
    };

    // 5. Encrypt and send to server
    let updated_config = RemoteStorageConfig::GoogleDrive(updated_creds);
    let config_json = serde_json::to_vec(&updated_config)?;
    let encrypted_config = encryptor.encrypt(&config_json)?;

    let response = RestoreEnv::remote_storage_api(&*state.env)
        .reauth(ReauthRemoteStorageRequest {
            id: storage_id,
            config: encrypted_config.into(),
        })
        .await
        .map_err(|e| TauriError::from(format!("Failed to reauth storage: {}", e)))?;

    tracing::info!("Google Drive storage reauth successful");
    Ok(response)
}

// ── Microsoft OneDrive storage ─────────────────────────────────────

/// Runs Microsoft OAuth2 PKCE, encrypts credentials, and registers OneDrive storage.
#[tauri::command(rename_all = "snake_case")]
#[tracing::instrument(skip(state, app), fields(storage_name = %storage_name))]
pub async fn add_onedrive_storage(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    storage_name: String,
) -> TauriResult<CreateRemoteStorageResponse> {
    tracing::info!(
        "Starting Microsoft OneDrive storage setup: {}",
        storage_name
    );

    let client_id = std::env::var("ONEDRIVE_CLIENT_ID")
        .or_else(|_| {
            option_env!("ONEDRIVE_CLIENT_ID")
                .map(String::from)
                .ok_or(std::env::VarError::NotPresent)
        })
        .map_err(|_| {
            TauriError::from(
                "ONEDRIVE_CLIENT_ID not configured. Set it as an environment variable.",
            )
        })?;
    let tenant = std::env::var("ONEDRIVE_TENANT")
        .or_else(|_| {
            option_env!("ONEDRIVE_TENANT")
                .map(String::from)
                .ok_or(std::env::VarError::NotPresent)
        })
        .unwrap_or_else(|_| "common".to_string());
    let redirect_uri = std::env::var("ONEDRIVE_REDIRECT_URI")
        .or_else(|_| {
            option_env!("ONEDRIVE_REDIRECT_URI")
                .map(String::from)
                .ok_or(std::env::VarError::NotPresent)
        })
        .unwrap_or_else(|_| "http://localhost:3000/api/storage/onedrive/callback".to_string());

    let flow = state.oauth.begin();
    let creds =
        crate::onedrive_auth::onedrive_oauth_flow(&app, &client_id, &tenant, &redirect_uri, &flow)
            .await?;
    drop(flow);

    let dek = state
        .dek_cache
        .read()
        .await
        .clone()
        .ok_or_else(TauriError::not_unlocked)?;

    let config = RemoteStorageConfig::OneDrive(creds);
    let config_json = serde_json::to_vec(&config)?;
    let encryptor = AesGcmEncryptor::new(&dek)?;
    let encrypted_config = encryptor.encrypt(&config_json)?;

    Ok(
        cloudless_core::applications::config::application::register_remote_storage(
            &*state.env,
            CreateRemoteStorageRequest {
                name: storage_name,
                storage_type: RemoteStorageType::OneDrive,
                config: encrypted_config.into(),
            },
        )
        .await?,
    )
}

/// Reauthorizes OneDrive storage and rejects login with a different account.
#[tauri::command(rename_all = "snake_case")]
#[tracing::instrument(skip(state, app), fields(storage_id = %storage_id))]
pub async fn reauth_onedrive_storage(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    storage_id: uuid::Uuid,
) -> TauriResult<ReauthRemoteStorageResponse> {
    tracing::info!(
        "Starting Microsoft OneDrive reauth for storage: {}",
        storage_id
    );

    let dek = state
        .dek_cache
        .read()
        .await
        .clone()
        .ok_or_else(TauriError::not_unlocked)?;

    let storage_response = RestoreEnv::remote_storage_api(&*state.env)
        .get_by_id(GetRemoteStorageRequest { id: storage_id })
        .await
        .map_err(|e| TauriError::from(format!("Failed to fetch storage: {}", e)))?;

    // Storage types added in a later version can't be opened or reconnected here.
    ensure_supported_storage_type(&storage_response.storage.storage_type)?;
    let encrypted_data: cloudless_core::model::base::EncryptedData = storage_response
        .storage
        .config
        .try_into()
        .map_err(|e| TauriError::from(format!("Failed to parse encrypted config: {}", e)))?;
    let encryptor = AesGcmEncryptor::new(&dek)?;
    let decrypted_config = encryptor.decrypt(&encrypted_data)?;
    let existing_config: RemoteStorageConfig = serde_json::from_slice(&decrypted_config)?;

    let existing_onedrive = match existing_config {
        RemoteStorageConfig::OneDrive(creds) => creds,
        _ => {
            return Err(TauriError::from(
                "Storage is not Microsoft OneDrive — cannot reauth",
            ));
        }
    };

    let redirect_uri = std::env::var("ONEDRIVE_REDIRECT_URI")
        .or_else(|_| {
            option_env!("ONEDRIVE_REDIRECT_URI")
                .map(String::from)
                .ok_or(std::env::VarError::NotPresent)
        })
        .unwrap_or_else(|_| "http://localhost:3000/api/storage/onedrive/callback".to_string());
    let flow = state.oauth.begin();
    let new_creds = crate::onedrive_auth::onedrive_oauth_flow(
        &app,
        &existing_onedrive.client_id,
        &existing_onedrive.tenant,
        &redirect_uri,
        &flow,
    )
    .await?;
    drop(flow);

    if let Some(ref stored_user_id) = existing_onedrive.microsoft_user_id {
        if let Some(ref new_user_id) = new_creds.microsoft_user_id {
            if stored_user_id != new_user_id {
                let stored_email = existing_onedrive
                    .microsoft_user_email
                    .as_deref()
                    .unwrap_or("unknown");
                let new_email = new_creds
                    .microsoft_user_email
                    .as_deref()
                    .unwrap_or("unknown");
                return Err(TauriError::from(format!(
                    "Different Microsoft account detected. Expected account: {} but got: {}. \
                     Please sign in with the same OneDrive account to prevent restore failures.",
                    stored_email, new_email
                )));
            }
        }
    }

    let updated_creds = OneDriveCredentials {
        client_id: existing_onedrive.client_id,
        tenant: existing_onedrive.tenant,
        refresh_token: new_creds.refresh_token,
        microsoft_user_id: new_creds
            .microsoft_user_id
            .or(existing_onedrive.microsoft_user_id),
        microsoft_user_email: new_creds
            .microsoft_user_email
            .or(existing_onedrive.microsoft_user_email),
    };

    let updated_config = RemoteStorageConfig::OneDrive(updated_creds);
    let config_json = serde_json::to_vec(&updated_config)?;
    let encrypted_config = encryptor.encrypt(&config_json)?;

    let response = RestoreEnv::remote_storage_api(&*state.env)
        .reauth(ReauthRemoteStorageRequest {
            id: storage_id,
            config: encrypted_config.into(),
        })
        .await
        .map_err(|e| TauriError::from(format!("Failed to reauth storage: {}", e)))?;

    tracing::info!("Microsoft OneDrive storage reauth successful");
    Ok(response)
}

// ── Dropbox storage (preview) ──────────────────────────────────────

/// Dropbox app key: runtime env `DROPBOX_APP_KEY`, else the value baked in at
/// build time (same pattern as `ONEDRIVE_CLIENT_ID`). Never stored in the repo.
fn dropbox_app_key() -> TauriResult<String> {
    std::env::var("DROPBOX_APP_KEY")
        .or_else(|_| {
            option_env!("DROPBOX_APP_KEY")
                .map(String::from)
                .ok_or(std::env::VarError::NotPresent)
        })
        .map_err(|_| {
            TauriError::from("DROPBOX_APP_KEY not configured. Set it as an environment variable.")
        })
}

/// Dropbox loopback redirect URI: `DROPBOX_REDIRECT_URI` (runtime, then build
/// time), else the default registered URI on port 3000.
fn dropbox_redirect_uri() -> String {
    std::env::var("DROPBOX_REDIRECT_URI")
        .or_else(|_| {
            option_env!("DROPBOX_REDIRECT_URI")
                .map(String::from)
                .ok_or(std::env::VarError::NotPresent)
        })
        .unwrap_or_else(|_| crate::dropbox_auth::DEFAULT_DROPBOX_REDIRECT_URI.to_string())
}

/// Rejects a reconnect with a different Dropbox account than the one the
/// storage was created with: the chunks live in the original account's app
/// folder, so switching accounts would make every restore fail.
fn ensure_same_dropbox_account(
    existing: &DropboxCredentials,
    new: &DropboxCredentials,
) -> TauriResult<()> {
    match (&existing.dropbox_account_id, &new.dropbox_account_id) {
        (Some(stored), Some(fresh)) if stored != fresh => {
            let stored_email = existing
                .dropbox_account_email
                .as_deref()
                .unwrap_or("unknown");
            let new_email = new.dropbox_account_email.as_deref().unwrap_or("unknown");
            Err(TauriError::from(format!(
                "Different Dropbox account detected. Expected account: {} but got: {}. \
                 Please sign in with the same Dropbox account to prevent restore failures.",
                stored_email, new_email
            )))
        }
        _ => Ok(()),
    }
}

/// Runs Dropbox OAuth2 PKCE, encrypts credentials, and registers Dropbox storage.
#[tauri::command(rename_all = "snake_case")]
#[tracing::instrument(skip(state, app), fields(storage_name = %storage_name))]
pub async fn add_dropbox_storage(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    storage_name: String,
) -> TauriResult<CreateRemoteStorageResponse> {
    tracing::info!("Starting Dropbox storage setup: {}", storage_name);

    let app_key = dropbox_app_key()?;
    let redirect_uri = dropbox_redirect_uri();

    let flow = state.oauth.begin();
    let creds =
        crate::dropbox_auth::dropbox_oauth_flow(&app, &app_key, &redirect_uri, &flow).await?;
    drop(flow);

    let dek = state
        .dek_cache
        .read()
        .await
        .clone()
        .ok_or_else(TauriError::not_unlocked)?;

    let config = RemoteStorageConfig::Dropbox(creds);
    let config_json = serde_json::to_vec(&config)?;
    let encryptor = AesGcmEncryptor::new(&dek)?;
    let encrypted_config = encryptor.encrypt(&config_json)?;

    Ok(
        cloudless_core::applications::config::application::register_remote_storage(
            &*state.env,
            CreateRemoteStorageRequest {
                name: storage_name,
                storage_type: RemoteStorageType::Dropbox,
                config: encrypted_config.into(),
            },
        )
        .await?,
    )
}

/// Reauthorizes Dropbox storage (after the app was unlinked or the refresh
/// token revoked) and rejects login with a different account.
#[tauri::command(rename_all = "snake_case")]
#[tracing::instrument(skip(state, app), fields(storage_id = %storage_id))]
pub async fn reauth_dropbox_storage(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    storage_id: uuid::Uuid,
) -> TauriResult<ReauthRemoteStorageResponse> {
    tracing::info!("Starting Dropbox reauth for storage: {}", storage_id);

    let dek = state
        .dek_cache
        .read()
        .await
        .clone()
        .ok_or_else(TauriError::not_unlocked)?;

    let storage_response = RestoreEnv::remote_storage_api(&*state.env)
        .get_by_id(GetRemoteStorageRequest { id: storage_id })
        .await
        .map_err(|e| TauriError::from(format!("Failed to fetch storage: {}", e)))?;

    // Storage types added in a later version can't be opened or reconnected here.
    ensure_supported_storage_type(&storage_response.storage.storage_type)?;
    let encrypted_data: cloudless_core::model::base::EncryptedData = storage_response
        .storage
        .config
        .try_into()
        .map_err(|e| TauriError::from(format!("Failed to parse encrypted config: {}", e)))?;
    let encryptor = AesGcmEncryptor::new(&dek)?;
    let decrypted_config = encryptor.decrypt(&encrypted_data)?;
    let existing_config: RemoteStorageConfig = serde_json::from_slice(&decrypted_config)?;

    let existing = match existing_config {
        RemoteStorageConfig::Dropbox(creds) => creds,
        _ => return Err(TauriError::from("Storage is not Dropbox — cannot reauth")),
    };

    let flow = state.oauth.begin();
    let new_creds = crate::dropbox_auth::dropbox_oauth_flow(
        &app,
        &existing.app_key,
        &dropbox_redirect_uri(),
        &flow,
    )
    .await?;
    drop(flow);

    ensure_same_dropbox_account(&existing, &new_creds)?;

    let updated_creds = DropboxCredentials {
        app_key: existing.app_key,
        refresh_token: new_creds.refresh_token,
        dropbox_account_id: new_creds.dropbox_account_id.or(existing.dropbox_account_id),
        dropbox_account_email: new_creds
            .dropbox_account_email
            .or(existing.dropbox_account_email),
    };

    let updated_config = RemoteStorageConfig::Dropbox(updated_creds);
    let config_json = serde_json::to_vec(&updated_config)?;
    let encrypted_config = encryptor.encrypt(&config_json)?;

    let response = RestoreEnv::remote_storage_api(&*state.env)
        .reauth(ReauthRemoteStorageRequest {
            id: storage_id,
            config: encrypted_config.into(),
        })
        .await
        .map_err(|e| TauriError::from(format!("Failed to reauth storage: {}", e)))?;

    tracing::info!("Dropbox storage reauth successful");
    Ok(response)
}

// ── File browsing ──────────────────────────────────────────────────

#[tauri::command(rename_all = "snake_case")]
pub async fn list_backed_up_files(
    state: State<'_, AppState>,
    backup_config_id: uuid::Uuid,
    cursor: Option<Vec<u8>>,
    limit: Option<i64>,
) -> TauriResult<ListBackedUpFilesResponse> {
    let _timer = crate::logging::CommandTimer::start("list_backed_up_files");
    let derived_keys = state
        .derived_keys_cache
        .read()
        .await
        .clone()
        .ok_or_else(TauriError::not_unlocked)?;

    let page_size = limit.unwrap_or(api_types::remote_file_version::DEFAULT_PAGE_SIZE);

    Ok(
        cloudless_core::applications::backup::browse::list_backed_up_files(
            &*state.env,
            backup_config_id,
            cursor,
            page_size,
            &derived_keys,
        )
        .await?,
    )
}

/// How many files of a backup folder are protected on this device (local index
/// rows with a backed-up version). Read-only, local, no server call; a count
/// only, never names. Shown on the Backups folder cards and used to explain
/// resumed runs in the report.
#[tauri::command(rename_all = "snake_case")]
pub async fn count_protected_files(
    state: State<'_, AppState>,
    backup_config_id: uuid::Uuid,
) -> TauriResult<u64> {
    let _timer = crate::logging::CommandTimer::start("count_protected_files");
    // Phones ask on every launch, before a backup has opened the index: that
    // "not open yet" answer is logged as not ready, not as a failure.
    let quiet = cfg!(any(target_os = "android", target_os = "ios"));
    cloudless_core::applications::backup::browse::count_protected_files(
        &*state.env,
        backup_config_id,
    )
    .await
    .map_err(|e| crate::error::index_read_error(e, quiet))
}

// ── Bin operations ─────────────────────────────────────────────────

#[tauri::command(rename_all = "snake_case")]
pub async fn move_version_to_bin(
    state: State<'_, AppState>,
    version_id: uuid::Uuid,
) -> TauriResult<()> {
    BackupEnv::remote_file_version_api(&*state.env)
        .move_to_bin(MoveVersionToBinRequest { version_id })
        .await?;
    Ok(())
}

#[tauri::command(rename_all = "snake_case")]
pub async fn move_all_versions_to_bin(
    state: State<'_, AppState>,
    backup_config_id: uuid::Uuid,
    name_blind_index: Vec<u8>,
) -> TauriResult<()> {
    BackupEnv::remote_file_version_api(&*state.env)
        .move_all_to_bin(MoveAllVersionsToBinRequest {
            backup_config_id,
            name_blind_index,
        })
        .await?;
    Ok(())
}

#[tauri::command(rename_all = "snake_case")]
pub async fn restore_version_from_bin(
    state: State<'_, AppState>,
    version_id: uuid::Uuid,
) -> TauriResult<()> {
    BackupEnv::remote_file_version_api(&*state.env)
        .restore_from_bin(RestoreVersionFromBinRequest { version_id })
        .await?;
    Ok(())
}

#[tauri::command(rename_all = "snake_case")]
pub async fn list_bin_versions(
    state: State<'_, AppState>,
    backup_config_id: uuid::Uuid,
) -> TauriResult<ListBinVersionsResponse> {
    let _timer = crate::logging::CommandTimer::start("list_bin_versions");
    let derived_keys = state
        .derived_keys_cache
        .read()
        .await
        .clone()
        .ok_or_else(TauriError::not_unlocked)?;

    Ok(
        cloudless_core::applications::backup::browse::list_bin_versions(
            &*state.env,
            backup_config_id,
            &derived_keys,
        )
        .await?,
    )
}

// ── Recovery ───────────────────────────────────────────────────────

#[tauri::command(rename_all = "snake_case")]
pub async fn rebuild_index(state: State<'_, AppState>, config_id: uuid::Uuid) -> TauriResult<u64> {
    let derived_keys = state
        .derived_keys_cache
        .read()
        .await
        .clone()
        .ok_or_else(TauriError::not_unlocked)?;

    let env = backup_env(&state).await?;
    let result = cloudless_core::applications::backup::recovery::rebuild_local_index(
        &env,
        config_id,
        &derived_keys,
    )
    .await?;

    Ok(result.files_recovered as u64)
}

// ── Backup (uses cached DEK) ───────────────────────────────────────

#[tauri::command]
#[tracing::instrument(skip(state, app_handle, request), fields(config_id = %request.config_id))]
pub async fn start_backup_command(
    state: State<'_, AppState>,
    app_handle: AppHandle,
    request: StartBackupRequest,
) -> TauriResult<()> {
    tracing::info!("Starting backup for config: {}", request.config_id);
    ensure_can_back_up(&state.restore_only)?;
    // Bound to the signed-in account's index before the keys are read: if the
    // session ends after this, the backup stops instead of using the next one's.
    let env_clone = backup_env(&state).await?;

    let dek = state
        .dek_cache
        .read()
        .await
        .clone()
        .ok_or_else(TauriError::not_unlocked)?;

    let derived_keys = state
        .derived_keys_cache
        .read()
        .await
        .clone()
        .ok_or_else(|| {
            TauriError::from("Derived keys not available. Please unlock encryption first.")
        })?;

    let device_id =
        state.device_id_cache.read().await.ok_or_else(|| {
            TauriError::from("Device not registered. Please complete setup first.")
        })?;

    // Captured now (same account and key as the backup) for the recovery export
    // that follows a backup which stored something.
    let export = crate::recovery_export::ExportContext::capture(&state).await;

    let cancel = CancellationToken::new();
    let guard = state
        .active_backups
        .register(request.config_id, cancel.clone());
    let mut rx = start_backup(
        env_clone,
        dek,
        derived_keys,
        device_id,
        request.config_id,
        cancel,
    );

    tokio::spawn(async move {
        // Held until the backup's event stream ends, so Cancel can reach it.
        let _guard = guard;
        let mut tracker =
            cloudless_core::applications::recovery_export::triggers::BackupExportTracker::new();
        while let Some(event) = rx.recv().await {
            tracker.observe(&event);
            if let Err(e) = app_handle.emit("backup-progress", &event) {
                tracing::error!("Failed to emit backup event: {}", e);
                break;
            }
        }
        if let Some(export) = export {
            export.spawn(tracker.changed_storages(), "manual backup");
        }
    });

    Ok(())
}

/// Cancels every running backup (manual, tray or scheduled). Returns whether one
/// was running. The backup stops at the next file or chunk boundary and its job is
/// recorded as failed with "Cancelled by user"; already-uploaded files stay backed up.
#[tauri::command]
pub async fn cancel_backup_command(state: State<'_, AppState>) -> TauriResult<bool> {
    let cancelled = state.active_backups.cancel_all();
    tracing::info!(cancelled, "Cancel backup requested");
    Ok(cancelled)
}

// ── Backup job queries ─────────────────────────────────────────────

#[tauri::command]
pub async fn list_backup_jobs(
    state: State<'_, AppState>,
    request: ListBackupJobsRequest,
) -> TauriResult<ListBackupJobsResponse> {
    let _timer = crate::logging::CommandTimer::start("list_backup_jobs");
    Ok(state.env.backup_job_api().list_jobs(request).await?)
}

#[tauri::command]
pub async fn get_backup_job_detail(
    state: State<'_, AppState>,
    request: GetBackupJobDetailRequest,
) -> TauriResult<DecryptedBackupJobDetailResponse> {
    let _timer = crate::logging::CommandTimer::start("get_backup_job_detail");
    let encrypted_response = state.env.backup_job_api().get_job_detail(request).await?;
    let derived_keys = state
        .derived_keys_cache
        .read()
        .await
        .clone()
        .ok_or_else(TauriError::not_unlocked)?;
    Ok(decrypt_backup_job_detail(
        encrypted_response,
        &derived_keys.metadata_key,
    )?)
}

#[tauri::command]
pub async fn get_latest_backup_job(
    state: State<'_, AppState>,
) -> TauriResult<GetLatestBackupJobResponse> {
    let _timer = crate::logging::CommandTimer::start("get_latest_backup_job");
    Ok(state.env.backup_job_api().get_latest_job().await?)
}

#[tauri::command]
pub async fn get_resumable_job_for_config(
    state: State<'_, AppState>,
    request: GetResumableBackupJobRequest,
) -> TauriResult<GetResumableBackupJobResponse> {
    Ok(state
        .env
        .backup_job_api()
        .get_resumable_job(request)
        .await?)
}

// ── Dashboard stats ────────────────────────────────────────────────

#[tauri::command]
pub async fn get_dashboard_stats(
    state: State<'_, AppState>,
) -> TauriResult<GetDashboardStatsResponse> {
    let _timer = crate::logging::CommandTimer::start("get_dashboard_stats");
    Ok(
        cloudless_core::applications::dashboard::application::get_dashboard_stats(&*state.env)
            .await?,
    )
}

// ── Capabilities ───────────────────────────────────────────────────

/// What the signed-in account may do, plus optional plan display data (label,
/// upgrade and manage URLs). The UI gates features on `capabilities` and never
/// names a plan or price itself: any plan wording comes from the server.
///
/// When the answer says scheduled backups are not allowed, the running scheduler
/// is stopped (a scheduled backup in progress finishes) and the saved
/// auto-backup setting is turned off, so the UI never shows a next backup time
/// for a schedule the account no longer has, even before the scheduler's own
/// check at the next cycle.
#[tauri::command]
pub async fn get_capabilities(
    state: State<'_, AppState>,
    app_handle: AppHandle,
) -> TauriResult<CapabilitiesResponse> {
    use cloudless_core::ports::api::capabilities_api_port::CapabilitiesApiPort;
    let resp = state.env.capabilities_api().get_capabilities().await?;
    if !resp.capabilities.scheduled_backups {
        on_scheduled_backups_not_allowed(&state, &app_handle).await;
    }
    Ok(resp)
}

/// The signed-in account's limits (devices, backup folders, scheduled backups,
/// schedule interval, version history days, replacement cooldown), read only.
///
/// Unlike [`get_capabilities`], this never stops the scheduler or changes the
/// saved auto-backup setting, so any screen (desktop or phone) can call it just
/// to show limits. It returns no plan display data (labels, upgrade URLs): a
/// screen that only reads limits has no reason to show plan wording.
#[tauri::command]
pub async fn get_plan_limits(state: State<'_, AppState>) -> TauriResult<Capabilities> {
    read_plan_limits(state.env.capabilities_api()).await
}

/// Fetches the account's limits through the capabilities port, with no other
/// effect. Takes only the port (not `AppState`), so it cannot reach the
/// scheduler or the auto-backup store; errors go through the usual
/// `ApiClientError` → [`TauriError`] mapping (network errors are flagged so the
/// UI says "check your connection").
pub(crate) async fn read_plan_limits<P>(api: &P) -> TauriResult<Capabilities>
where
    P: cloudless_core::ports::api::capabilities_api_port::CapabilitiesApiPort + ?Sized,
{
    Ok(api.get_capabilities().await?.capabilities)
}

/// Which server-provided plan page the UI wants to open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanPage {
    /// `plan.upgrade_url`: where the user can get more than they have now.
    Upgrade,
    /// `plan.manage_url`: where the user manages an existing plan.
    Manage,
}

/// Picks the requested plan URL from a capabilities response, accepting only
/// absolute http(s) URLs. Pure so it can be unit-tested.
///
/// The URL is re-read from the server instead of taken from the UI, so the
/// WebView can never make the app open an arbitrary link; anything that is not
/// http(s) (e.g. `file:` or a custom scheme) is refused.
pub(crate) fn plan_page_url(resp: &CapabilitiesResponse, page: PlanPage) -> Option<String> {
    let plan = resp.plan.as_ref()?;
    let url = match page {
        PlanPage::Upgrade => plan.upgrade_url.as_deref()?,
        PlanPage::Manage => plan.manage_url.as_deref()?,
    };
    let parsed = url::Url::parse(url).ok()?;
    matches!(parsed.scheme(), "https" | "http").then(|| parsed.to_string())
}

/// Opens the server-provided upgrade or manage page in the system browser.
/// Fails with a user-facing message when the server offered no such page
/// (self-hosted servers normally offer none).
#[tauri::command(rename_all = "snake_case")]
pub async fn open_plan_page(
    state: State<'_, AppState>,
    app: AppHandle,
    page: PlanPage,
) -> TauriResult<()> {
    use cloudless_core::ports::api::capabilities_api_port::CapabilitiesApiPort;
    use tauri_plugin_opener::OpenerExt;
    let resp = state.env.capabilities_api().get_capabilities().await?;
    let url = plan_page_url(&resp, page)
        .ok_or_else(|| TauriError::user_facing("This server doesn't offer a plan page."))?;
    app.opener()
        .open_url(&url, None::<&str>)
        .map_err(|e| TauriError::from(format!("Cannot open plan page: {}", e)))?;
    Ok(())
}

// ── Restore (uses cached DEK) ──────────────────────────────────────

#[tauri::command]
#[tracing::instrument(skip(state, app_handle, request), fields(config_id = %request.config_id))]
pub async fn start_restore_command(
    state: State<'_, AppState>,
    app_handle: AppHandle,
    request: StartRestoreRequest,
) -> TauriResult<()> {
    tracing::info!("Starting restore for config: {}", request.config_id);

    let dek = state
        .dek_cache
        .read()
        .await
        .clone()
        .ok_or_else(TauriError::not_unlocked)?;

    let file_selections: Vec<RestoreFileSelection> = request
        .file_selections
        .into_iter()
        .map(|s| RestoreFileSelection {
            version_id: s.version_id,
            file_path: s.file_path,
            size: s.size,
            version: s.version,
        })
        .collect();

    let device_id = require_device_id(&state).await?;
    let env_clone = (*state.env).clone();
    let cancel = CancellationToken::new();
    let guard = register_single_restore(&state.active_restores, request.config_id, &cancel)?;
    let rx = start_restore(
        env_clone,
        dek,
        device_id,
        request.config_id,
        file_selections,
        request.destination,
        request.overwrite_behavior,
        cancel,
    );
    forward_restore_events(
        app_handle,
        rx,
        guard,
        RestoreJobRef::LatestFor(request.config_id),
    );

    Ok(())
}

/// Cancels every running restore. Returns whether one was running. Files already
/// restored stay; the half-written file is removed; the job is recorded as
/// interrupted so the rest can be resumed later.
#[tauri::command]
pub async fn cancel_restore_command(state: State<'_, AppState>) -> TauriResult<bool> {
    let cancelled = state.active_restores.cancel_all();
    tracing::info!(cancelled, "Cancel restore requested");
    Ok(cancelled)
}

/// Shown when the user starts a restore (or resume) while another is running.
pub(crate) const RESTORE_ALREADY_RUNNING: &str =
    "A restore is already running. Wait for it to finish or cancel it first.";

/// Registers a restore as running, refusing with a Conflict if one already is
/// (UX-FILES-01). The UI also disables Restore while one runs; this is the
/// backstop for a double click or a second window.
fn register_single_restore(
    restores: &ActiveJobs,
    subject_id: uuid::Uuid,
    cancel: &CancellationToken,
) -> TauriResult<ActiveJobGuard> {
    restores
        .register_exclusive(subject_id, cancel.clone())
        .ok_or_else(|| {
            tracing::warn!(%subject_id, "Restore refused: another restore is running");
            TauriError::Conflict {
                message: RESTORE_ALREADY_RUNNING.to_string(),
            }
        })
}

/// The device this app runs as. Restores are recorded against it, so stale-job
/// cleanup and resume only touch restores that wrote to this machine.
async fn require_device_id(state: &State<'_, AppState>) -> TauriResult<uuid::Uuid> {
    state
        .device_id_cache
        .read()
        .await
        .ok_or_else(|| TauriError::from("Device not registered. Please complete setup first."))
}

/// Relays restore events to the UI as "restore-progress" until the restore ends.
/// Keeps `guard` alive until then so the restore stays cancellable while it runs.
/// On Android, once it ends having written at least one file (completed,
/// stopped or failed part way), the files of `job` in shared storage are
/// handed to the media scanner so Gallery lists them (best effort).
fn forward_restore_events(
    app_handle: AppHandle,
    mut rx: tokio::sync::mpsc::Receiver<RestoreResultType>,
    guard: ActiveJobGuard,
    job: RestoreJobRef,
) {
    tokio::spawn(async move {
        let _guard = guard;
        let mut wrote_files = false;
        while let Some(event) = rx.recv().await {
            if matches!(event, RestoreResultType::FileCompleted { .. }) {
                wrote_files = true;
            }
            match &event {
                cloudless_core::applications::restore::restore_job::RestoreResultType::Failed {
                    reason,
                    file_path,
                } => {
                    tracing::error!(?file_path, reason, "Restore failed");
                }
                cloudless_core::applications::restore::restore_job::RestoreResultType::Completed {
                    total_files,
                    total_bytes,
                    skipped_files,
                } => {
                    tracing::info!(total_files, total_bytes, skipped_files, "Restore completed");
                }
                _ => {}
            }
            if let Err(e) = app_handle.emit("restore-progress", &event) {
                tracing::error!("Failed to emit restore event: {}", e);
                break;
            }
        }
        #[cfg(target_os = "android")]
        if wrote_files {
            crate::restore_media_scan::scan_restored_media(&app_handle, job).await;
        }
        #[cfg(not(target_os = "android"))]
        let _ = (wrote_files, job);
    });
}

/// Returns this device's interrupted restore, if any, for the resume prompt.
///
/// The first call for each device in each app run also marks its leftover 'running' jobs as
/// interrupted (they can't be live: this process hasn't restored anything yet).
/// Returns `None` until the device is known, since jobs are matched by device.
#[tauri::command]
pub async fn check_interrupted_restore(
    state: State<'_, AppState>,
) -> TauriResult<Option<InterruptedRestoreSummary>> {
    let Some(device_id) = *state.device_id_cache.read().await else {
        return Ok(None);
    };
    // Exactly one caller per device per process gets `true`, even if called
    // concurrently. Per device, so another account signed in later in the same
    // process still gets its own cleanup.
    let abandon_stale = state.restore_stale_jobs_cleanup.claim(device_id);
    let result =
        find_interrupted_restore(state.env.restore_job_api(), device_id, abandon_stale).await;
    if result.is_err() && abandon_stale {
        // The cleanup didn't happen; let the next check try again.
        state.restore_stale_jobs_cleanup.release(device_id);
    }
    Ok(result?)
}

/// Resumes an interrupted restore job; progress streams as "restore-progress",
/// exactly like a new restore.
#[tauri::command(rename_all = "snake_case")]
#[tracing::instrument(skip(state, app_handle))]
pub async fn resume_restore_command(
    state: State<'_, AppState>,
    app_handle: AppHandle,
    job_id: uuid::Uuid,
) -> TauriResult<()> {
    let dek = state
        .dek_cache
        .read()
        .await
        .clone()
        .ok_or_else(TauriError::not_unlocked)?;
    let device_id = require_device_id(&state).await?;
    let cancel = CancellationToken::new();
    let guard = register_single_restore(&state.active_restores, job_id, &cancel)?;
    let rx = resume_restore((*state.env).clone(), dek, device_id, job_id, cancel);
    forward_restore_events(app_handle, rx, guard, RestoreJobRef::Job(job_id));
    Ok(())
}

/// Closes an interrupted restore the user chose not to resume.
#[tauri::command(rename_all = "snake_case")]
pub async fn discard_interrupted_restore_command(
    state: State<'_, AppState>,
    job_id: uuid::Uuid,
) -> TauriResult<()> {
    discard_interrupted_restore(state.env.restore_job_api(), job_id).await?;
    Ok(())
}

// ── Restore job queries ────────────────────────────────────────────

#[tauri::command]
pub async fn list_restore_jobs(
    state: State<'_, AppState>,
    request: ListRestoreJobsRequest,
) -> TauriResult<ListRestoreJobsResponse> {
    Ok(state.env.restore_job_api().list_jobs(request).await?)
}

#[tauri::command]
pub async fn get_restore_job_detail(
    state: State<'_, AppState>,
    request: GetRestoreJobDetailRequest,
) -> TauriResult<DecryptedRestoreJobDetailResponse> {
    let encrypted_response = state.env.restore_job_api().get_job_detail(request).await?;
    let derived_keys = state
        .derived_keys_cache
        .read()
        .await
        .clone()
        .ok_or_else(TauriError::not_unlocked)?;
    Ok(decrypt_restore_job_detail(
        encrypted_response,
        &derived_keys.metadata_key,
    )?)
}

#[tauri::command]
pub async fn get_latest_restore_job(
    state: State<'_, AppState>,
) -> TauriResult<GetLatestRestoreJobResponse> {
    Ok(state.env.restore_job_api().get_latest_job().await?)
}

#[tauri::command(rename_all = "snake_case")]
pub async fn pick_directory(app: tauri::AppHandle) -> TauriResult<Option<String>> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        use tauri_plugin_dialog::DialogExt;
        let (tx, rx) = tokio::sync::oneshot::channel();
        app.dialog().file().pick_folder(move |folder| {
            let _ = tx.send(folder.map(|f| f.to_string()));
        });
        let result = rx.await.map_err(|_| "Dialog cancelled")?;
        Ok(result)
    }

    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        use tauri::Manager;
        let picker = app.state::<tauri_plugin_folder_picker::FolderPicker<tauri::Wry>>();
        let picker = picker.inner().clone();
        let picked = tokio::task::spawn_blocking(move || picker.pick_folder())
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?;
        picked_folder_as_directory(picked)
    }
}

/// Maps a phone pick to the `pick_directory` answer (used by the restore
/// screen): a readable folder path, `None` on cancel, or an error the UI can
/// show. Never a `content://` string. Desktop keeps its dialog, so this is
/// only built for phones and tests.
#[cfg(any(target_os = "android", target_os = "ios", test))]
fn picked_folder_as_directory(
    picked: tauri_plugin_folder_picker::PickedFolder,
) -> TauriResult<Option<String>> {
    use tauri_plugin_folder_picker::{PickProblem, PickedFolder};
    match picked {
        PickedFolder::Picked(path) => Ok(Some(path)),
        PickedFolder::Cancelled => Ok(None),
        PickedFolder::Problem(PickProblem::Denied) => Err(TauriError::UserFacing {
            // proposed copy
            message:
                "Turn on All files access for CloudLess in the phone's Settings, then try again."
                    .to_string(),
        }),
        PickedFolder::Problem(_) => Err(TauriError::UserFacing {
            // proposed copy
            message: "This folder can't be used. Choose a folder on the phone's storage."
                .to_string(),
        }),
    }
}

/// Opens the phone's folder picker and reports what it ended with, for the
/// mobile Add folder and setup screens: a readable absolute folder path, a
/// cancel, or a typed problem (access denied, a cloud app's folder, not a
/// readable path). The picker is not opened while access is denied.
///
/// On desktop (UI previews) it uses the desktop dialog and the same path
/// check, so the answer has the same meaning.
#[tauri::command]
pub async fn pick_phone_folder(
    app: tauri::AppHandle,
) -> TauriResult<api_types::folder_access::PickPhoneFolderResponse> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let picked = {
        use tauri_plugin_dialog::DialogExt;
        let (tx, rx) = tokio::sync::oneshot::channel();
        app.dialog().file().pick_folder(move |folder| {
            let _ = tx.send(folder.map(|f| f.to_string()));
        });
        let chosen = rx.await.map_err(|_| "Dialog cancelled")?;
        match chosen {
            None => tauri_plugin_folder_picker::PickedFolder::Cancelled,
            Some(path) => tokio::task::spawn_blocking(move || {
                match tauri_plugin_folder_picker::validate_folder_path(&path) {
                    Ok(p) => tauri_plugin_folder_picker::PickedFolder::Picked(p),
                    Err(problem) => tauri_plugin_folder_picker::PickedFolder::Problem(problem),
                }
            })
            .await
            .map_err(|e| e.to_string())?,
        }
    };

    #[cfg(any(target_os = "android", target_os = "ios"))]
    let picked = {
        use tauri::Manager;
        let picker = app.state::<tauri_plugin_folder_picker::FolderPicker<tauri::Wry>>();
        let picker = picker.inner().clone();
        tokio::task::spawn_blocking(move || picker.pick_folder())
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?
    };

    Ok(pick_phone_folder_response(picked))
}

/// Converts the plugin's pick result into the shared response type. Kept
/// separate (and exhaustive) so a new plugin problem cannot be dropped
/// silently and the mapping is unit tested.
fn pick_phone_folder_response(
    picked: tauri_plugin_folder_picker::PickedFolder,
) -> api_types::folder_access::PickPhoneFolderResponse {
    use api_types::folder_access::{PickFolderProblem, PickPhoneFolderResponse};
    use tauri_plugin_folder_picker::{PickProblem, PickedFolder};
    let problem = |p: PickProblem| match p {
        PickProblem::Denied => PickFolderProblem::Denied,
        PickProblem::UnsupportedProvider => PickFolderProblem::UnsupportedProvider,
        PickProblem::NotAFilesystemPath => PickFolderProblem::NotAFilesystemPath,
        PickProblem::AccessNotKept => PickFolderProblem::AccessNotKept,
    };
    match picked {
        PickedFolder::Picked(path) => PickPhoneFolderResponse {
            path: Some(path),
            problem: None,
        },
        PickedFolder::Cancelled => PickPhoneFolderResponse::default(),
        PickedFolder::Problem(p) => PickPhoneFolderResponse {
            path: None,
            problem: Some(problem(p)),
        },
    }
}

/// Whether a saved folder can be listed right now: it exists, is a folder,
/// and `read_dir` works (the folder picker's own check). The phone asks this
/// before a backup starts, because the backup scan treats a missing or
/// unreadable source folder as "nothing to back up" (walkfix 3, fix H).
/// Read-only; used by the phone UI only.
#[tauri::command]
pub async fn check_folder_readable(
    request: api_types::folder_access::CheckFolderReadableRequest,
) -> TauriResult<api_types::folder_access::CheckFolderReadableResponse> {
    let path = request.path;
    let readable = tokio::task::spawn_blocking(move || folder_path_readable(&path))
        .await
        .map_err(|e| e.to_string())?;
    Ok(api_types::folder_access::CheckFolderReadableResponse { readable })
}

/// The check behind [`check_folder_readable`]; blocking (file system calls).
fn folder_path_readable(path: &str) -> bool {
    tauri_plugin_folder_picker::validate_folder_path(path).is_ok()
}

/// Whether the phone lets the app read the folders the user picks (Android
/// "All files access"). The Add folder screen asks this before it opens the
/// picker, so the picker is never shown while access is denied. Desktop and
/// iOS have no app-wide folder permission and always answer granted.
#[tauri::command]
pub async fn folder_access_status(
    app: tauri::AppHandle,
) -> TauriResult<api_types::folder_access::FolderAccessStatusResponse> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        let _ = app;
        Ok(desktop_folder_access_status())
    }

    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        use tauri::Manager;
        let picker = app.state::<tauri_plugin_folder_picker::FolderPicker<tauri::Wry>>();
        let picker = picker.inner().clone();
        let status = tokio::task::spawn_blocking(move || picker.folder_access_status())
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?;
        Ok(api_types::folder_access::FolderAccessStatusResponse {
            granted: status.granted,
        })
    }
}

/// The desktop answer of [`folder_access_status`]: desktop folder pickers
/// need no extra permission. Separate so the answer is unit tested.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn desktop_folder_access_status() -> api_types::folder_access::FolderAccessStatusResponse {
    api_types::folder_access::FolderAccessStatusResponse { granted: true }
}

/// Opens the system "All files access" page for CloudLess (Android). It
/// returns as soon as the page is shown; the UI checks
/// [`folder_access_status`] again when the app is visible again. Refused on
/// iOS and desktop, which have no such page.
#[tauri::command]
pub async fn open_folder_access_settings(app: tauri::AppHandle) -> TauriResult<()> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        let _ = app;
        Err(TauriError::Validation {
            message: "Folder access settings exist only on Android".to_string(),
        })
    }

    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        use tauri::Manager;
        let picker = app.state::<tauri_plugin_folder_picker::FolderPicker<tauri::Wry>>();
        let picker = picker.inner().clone();
        tokio::task::spawn_blocking(move || picker.open_folder_access_settings())
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?;
        Ok(())
    }
}

/// The phone's photo and video folders for the "Photos & videos" preset:
/// `DCIM`, `Pictures` and `Movies` on shared storage and `DCIM` on each SD
/// card, only those that exist, each with a capped file count and size.
/// Android only; iOS and desktop answer an empty list (the UI hides the
/// preset there). Read-only. Needs "All files access": without it the
/// folders cannot be listed and the answer is empty, so the UI checks
/// [`folder_access_status`] first.
#[tauri::command]
pub async fn list_photo_folders(
    app: tauri::AppHandle,
) -> TauriResult<Vec<tauri_plugin_folder_picker::MediaFolder>> {
    #[cfg(not(target_os = "android"))]
    {
        let _ = app;
        Ok(no_photo_folders())
    }

    #[cfg(target_os = "android")]
    {
        use tauri::Manager;
        let picker = app.state::<tauri_plugin_folder_picker::FolderPicker<tauri::Wry>>();
        let picker = picker.inner().clone();
        let folders = tokio::task::spawn_blocking(move || {
            let roots = picker.media_roots()?;
            Ok::<_, tauri_plugin_folder_picker::Error>(
                tauri_plugin_folder_picker::discover_media_folders(
                    &roots,
                    tauri_plugin_folder_picker::MEASURE_ENTRY_CAP,
                ),
            )
        })
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;
        tracing::info!(count = folders.len(), "listed photo folders");
        Ok(folders)
    }
}

/// The answer of [`list_photo_folders`] off Android: no preset folders.
/// Separate so the answer is unit tested.
#[cfg(not(target_os = "android"))]
fn no_photo_folders() -> Vec<tauri_plugin_folder_picker::MediaFolder> {
    Vec::new()
}

/// The photo-location permission (Android `ACCESS_MEDIA_LOCATION`) for the
/// "Photos & videos" preset: granted, not asked yet, denied, blocked, or not
/// applicable (below Android 10, iOS, desktop). Read-only; never asks.
#[tauri::command]
pub async fn media_location_status(
    app: tauri::AppHandle,
) -> TauriResult<tauri_plugin_folder_picker::MediaLocationStatus> {
    #[cfg(not(target_os = "android"))]
    {
        let _ = app;
        Ok(tauri_plugin_folder_picker::MediaLocationStatus::not_applicable())
    }

    #[cfg(target_os = "android")]
    {
        use tauri::Manager;
        let picker = app.state::<tauri_plugin_folder_picker::FolderPicker<tauri::Wry>>();
        let picker = picker.inner().clone();
        let status = tokio::task::spawn_blocking(move || picker.media_location_status())
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?;
        Ok(status)
    }
}

/// Asks for the photo-location permission once (the system dialog) and
/// returns the new status. A refusal is a normal answer: the backup goes on
/// without photo locations. Off Android it answers "not applicable" without
/// asking anything.
#[tauri::command]
pub async fn request_media_location(
    app: tauri::AppHandle,
) -> TauriResult<tauri_plugin_folder_picker::MediaLocationStatus> {
    #[cfg(not(target_os = "android"))]
    {
        let _ = app;
        Ok(tauri_plugin_folder_picker::MediaLocationStatus::not_applicable())
    }

    #[cfg(target_os = "android")]
    {
        use tauri::Manager;
        let picker = app.state::<tauri_plugin_folder_picker::FolderPicker<tauri::Wry>>();
        let picker = picker.inner().clone();
        let status = tokio::task::spawn_blocking(move || picker.request_media_location())
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?;
        tracing::info!(state = ?status.state, sdk = ?status.sdk, "photo location permission asked");
        Ok(status)
    }
}

/// Opens CloudLess's page in the system Settings (Android App info), where
/// the photo-location permission can be changed. The UI checks
/// [`media_location_status`] again when the app is visible again. Refused on
/// iOS and desktop.
#[tauri::command]
pub async fn open_app_settings(app: tauri::AppHandle) -> TauriResult<()> {
    #[cfg(not(target_os = "android"))]
    {
        let _ = app;
        Err(TauriError::Validation {
            message: "App settings can be opened only on Android".to_string(),
        })
    }

    #[cfg(target_os = "android")]
    {
        use tauri::Manager;
        let picker = app.state::<tauri_plugin_folder_picker::FolderPicker<tauri::Wry>>();
        let picker = picker.inner().clone();
        tokio::task::spawn_blocking(move || picker.open_app_settings())
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?;
        Ok(())
    }
}

/// Resolve a well-known directory label ("Home", "Desktop", "Documents", "Pictures",
/// "Downloads") to its absolute path without opening any OS file picker dialog.
#[tauri::command(rename_all = "snake_case")]
pub async fn resolve_standard_dir(app: tauri::AppHandle, dir: String) -> TauriResult<String> {
    use tauri::Manager;
    let path_resolver = app.path();
    let path = match dir.as_str() {
        "Home" => path_resolver.home_dir(),
        // desktop_dir() doesn't exist on Android's PathResolver — guard it out.
        // On iOS it compiles but returns Err at runtime, which the UI handles gracefully.
        #[cfg(not(target_os = "android"))]
        "Desktop" => path_resolver.desktop_dir(),
        #[cfg(target_os = "android")]
        "Desktop" => {
            return Err(TauriError::from(
                "Desktop directory is not available on Android".to_string(),
            ));
        }
        "Documents" => path_resolver.document_dir(),
        "Pictures" => path_resolver.picture_dir(),
        "Downloads" => path_resolver.download_dir(),
        other => return Err(format!("Unknown directory: {other}").into()),
    }
    .map_err(|e| TauriError::from(e.to_string()))?;
    path.to_str()
        .map(|s| s.to_string())
        .ok_or_else(|| TauriError::from("Path contains invalid UTF-8".to_string()))
}

/// The folder a phone restores to by default: `Download/CloudLess` on Android,
/// `Documents/CloudLess` (shown in the Files app) on iOS. Errors on desktop,
/// which has its own restore destinations. See `restore_dir` for why the
/// Android path is built from the storage root.
#[tauri::command(rename_all = "snake_case")]
pub async fn default_restore_dir(app: tauri::AppHandle) -> TauriResult<String> {
    use tauri::Manager;
    let resolver = app.path();
    let path = crate::restore_dir::default_restore_dir_for(
        &crate::platform::current(),
        resolver.home_dir().ok(),
        resolver.document_dir().ok(),
    )
    .map_err(TauriError::from)?;
    path.to_str()
        .map(|s| s.to_string())
        .ok_or_else(|| TauriError::from("Path contains invalid UTF-8".to_string()))
}

#[tauri::command(rename_all = "snake_case")]
pub async fn open_path_in_explorer(app: tauri::AppHandle, path: String) -> TauriResult<()> {
    use tauri_plugin_opener::OpenerExt;
    let p = std::path::Path::new(&path);
    let dir = if p.is_file() {
        p.parent().unwrap_or(p).to_string_lossy().to_string()
    } else {
        path
    };
    app.opener()
        .reveal_item_in_dir(&dir)
        .map_err(|e| TauriError::from(format!("Cannot open folder: {}", e)))?;
    Ok(())
}

/// Opens a local file in the app the OS picks. Phones go through the device
/// plugin (FileProvider + `ACTION_VIEW` on Android, Quick Look on iOS) after
/// the path is checked; desktop uses the opener plugin as before.
#[tauri::command(rename_all = "snake_case")]
pub async fn open_file(app: tauri::AppHandle, path: String) -> TauriResult<()> {
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        open_local_file_on_phone(&app, &path).await
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        use tauri_plugin_opener::OpenerExt;
        app.opener()
            .open_path(&path, None::<&str>)
            .map_err(|e| TauriError::from(format!("Cannot open file: {}", e)))?;
        Ok(())
    }
}

/// Checks a phone file path and opens it through the device plugin.
#[cfg(any(target_os = "android", target_os = "ios"))]
async fn open_local_file_on_phone(app: &tauri::AppHandle, path: &str) -> TauriResult<()> {
    let path = crate::device_actions::checked_file(path)?;
    crate::device_actions::run(app, move |device| device.open_file(path)).await
}

/// Opens the share sheet for a restored file (phones only): Android
/// `ACTION_SEND` with a read grant, iOS `UIActivityViewController`.
#[tauri::command(rename_all = "snake_case")]
pub async fn share_file(app: tauri::AppHandle, path: String) -> TauriResult<()> {
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        let path = crate::device_actions::checked_file(&path)?;
        crate::device_actions::run(&app, move |device| device.share_file(path)).await
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        let _ = (app, path);
        Err(TauriError::user_facing(PHONE_ONLY_MESSAGE))
    }
}

/// Opens the share sheet for plain text (phones only). Used for the recovery
/// key's "Save to Files / share": the text goes to the sheet and is never
/// written to a file by the app.
#[tauri::command(rename_all = "snake_case")]
pub async fn share_text(app: tauri::AppHandle, text: String) -> TauriResult<()> {
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        let text = crate::device_actions::checked_share_text(&text)?;
        crate::device_actions::run(&app, move |device| device.share_text(text)).await
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        let _ = (app, text);
        Err(TauriError::user_facing(PHONE_ONLY_MESSAGE))
    }
}

/// Turns the privacy screen on or off while the recovery key is visible:
/// Android `FLAG_SECURE`, iOS an opaque cover in the app switcher. A no-op on
/// desktop, which has no such screen (the desktop preview still works).
#[tauri::command(rename_all = "snake_case")]
pub async fn set_privacy_screen(app: tauri::AppHandle, enabled: bool) -> TauriResult<()> {
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        use tauri::Manager;
        let device = app.state::<crate::device_actions::Device>().inner().clone();
        tokio::task::spawn_blocking(move || device.set_privacy_screen(enabled))
            .await
            .map_err(|e| TauriError::from(e.to_string()))?
            .map_err(|e| TauriError::from(e.to_string()))
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        let _ = (app, enabled);
        Ok(())
    }
}

/// Keeps the phone screen on while a backup started from Back up now runs
/// (Android `FLAG_KEEP_SCREEN_ON`, iOS idle timer off). The UI turns it off
/// on finish, cancel, error and Lock. A no-op on desktop.
#[tauri::command(rename_all = "snake_case")]
pub async fn set_keep_awake(app: tauri::AppHandle, enabled: bool) -> TauriResult<()> {
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        use tauri::Manager;
        let device = app.state::<crate::device_actions::Device>().inner().clone();
        tokio::task::spawn_blocking(move || device.set_keep_awake(enabled))
            .await
            .map_err(|e| TauriError::from(e.to_string()))?
            .map_err(|e| TauriError::from(e.to_string()))
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        let _ = (app, enabled);
        Ok(())
    }
}

/// Copies the recovery key as sensitive (phones only) and clears it after
/// a delay; returns that delay in seconds for the "Clears in 60 s" note.
/// Android marks the clip sensitive on 13+; iOS keeps it local-only with an
/// expiry. Desktop refuses: it keeps the web clipboard copy.
#[tauri::command(rename_all = "snake_case")]
pub async fn copy_sensitive_text(app: tauri::AppHandle, text: String) -> TauriResult<u64> {
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        let text = crate::device_actions::checked_share_text(&text)?;
        crate::sensitive_clipboard::copy_and_schedule_clear(&app, text).await
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        let _ = (app, text);
        Err(TauriError::user_facing(PHONE_ONLY_MESSAGE))
    }
}

/// Shows the phone's default restore folder in the system files app:
/// "Show in Downloads" on Android, "Open in Files" on iOS. Takes no path
/// from the webview: the folder is always [`default_restore_dir`].
#[tauri::command(rename_all = "snake_case")]
pub async fn show_restore_folder(app: tauri::AppHandle) -> TauriResult<()> {
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        let dir = default_restore_dir(app.clone()).await?;
        crate::device_actions::run(&app, move |device| device.show_folder(dir)).await
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        let _ = app;
        Err(TauriError::user_facing(PHONE_ONLY_MESSAGE))
    }
}

/// Opens a restored file from the actual restore destination recorded in the
/// restore report, resolving configured-storage object keys to provider URLs.
#[tauri::command(rename_all = "snake_case")]
pub async fn open_restored_file(
    state: State<'_, AppState>,
    app: tauri::AppHandle,
    destination_type: String,
    destination_storage_id: Option<uuid::Uuid>,
    destination_path: String,
) -> TauriResult<()> {
    use tauri_plugin_opener::OpenerExt;

    if destination_type != "configured_storage" {
        // Phones open local files through the device plugin.
        #[cfg(any(target_os = "android", target_os = "ios"))]
        return open_local_file_on_phone(&app, &destination_path).await;
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        {
            app.opener()
                .open_path(&destination_path, None::<&str>)
                .map_err(|e| TauriError::from(format!("Cannot open restored file: {}", e)))?;
            return Ok(());
        }
    }

    let storage_id = destination_storage_id.ok_or_else(|| {
        TauriError::from("Restore report is missing the destination storage id".to_string())
    })?;
    let dek = state
        .dek_cache
        .read()
        .await
        .clone()
        .ok_or_else(TauriError::not_unlocked)?;
    let storage_response = RestoreEnv::remote_storage_api(&*state.env)
        .get_by_id(GetRemoteStorageRequest { id: storage_id })
        .await
        .map_err(|e| TauriError::from(format!("Failed to fetch storage: {}", e)))?;
    // Storage types added in a later version can't be opened or reconnected here.
    ensure_supported_storage_type(&storage_response.storage.storage_type)?;
    let encrypted_data: cloudless_core::model::base::EncryptedData = storage_response
        .storage
        .config
        .try_into()
        .map_err(|e| TauriError::from(format!("Failed to parse encrypted config: {}", e)))?;
    let encryptor = AesGcmEncryptor::new(&dek)?;
    let decrypted_config = encryptor.decrypt(&encrypted_data)?;
    let storage_config: RemoteStorageConfig = serde_json::from_slice(&decrypted_config)?;
    let key = ObjectKey::new(destination_path.clone());

    let open_url = match storage_config {
        RemoteStorageConfig::GoogleDrive(creds) => {
            let storage =
                GoogleDriveStorageAdaptor::new_for_restored_files(creds, storage_id).await?;
            Some(storage.web_url_for_restored_file(&key).await?)
        }
        RemoteStorageConfig::OneDrive(creds) => {
            let storage = OneDriveStorageAdaptor::new_for_restored_files(creds, storage_id).await?;
            Some(storage.web_url_for_restored_file(&key).await?)
        }
        RemoteStorageConfig::LocalFilesystem(config) => {
            let local_path = std::path::Path::new(&config.root_path).join(destination_path);
            app.opener()
                .open_path(local_path.to_string_lossy().as_ref(), None::<&str>)
                .map_err(|e| TauriError::from(format!("Cannot open restored file: {}", e)))?;
            None
        }
        // Dropbox: the app folder name (`Apps/<app name>`) is not known to the
        // API, so there is no reliable web link yet.
        RemoteStorageConfig::Aws(_)
        | RemoteStorageConfig::Sftp(_)
        | RemoteStorageConfig::Dropbox(_) => {
            return Err(TauriError::from(
                "Opening restored files is not supported for this storage provider yet."
                    .to_string(),
            ));
        }
    };

    if let Some(url) = open_url {
        app.opener()
            .open_url(&url, None::<&str>)
            .map_err(|e| TauriError::from(format!("Cannot open restored file: {}", e)))?;
    }
    Ok(())
}

// ── Auto-backup scheduler ─────────────────────────────────────────

/// The signed-in account's auto-backup schedule, if saved (see
/// [`crate::account_state::load_auto_backup`]).
fn load_auto_backup_settings(app: &AppHandle, user: uuid::Uuid) -> Option<AutoBackupSettings> {
    match PluginKeyValueStore::open(app, AUTO_BACKUP_STORE) {
        Ok(store) => load_auto_backup(&store, user),
        Err(e) => {
            tracing::warn!("Couldn't open the auto-backup store: {e}");
            None
        }
    }
}

/// Saves the signed-in account's auto-backup schedule.
fn save_auto_backup_settings(
    app: &AppHandle,
    user: uuid::Uuid,
    settings: &AutoBackupSettings,
) -> TauriResult<()> {
    let store = PluginKeyValueStore::open(app, AUTO_BACKUP_STORE)?;
    save_auto_backup(&store, user, settings)
}

/// Resolves the physical device ID for the current platform. On a phone it is
/// the id saved for the signed-in account.
async fn resolve_physical_device_id(state: &AppState, app: &AppHandle) -> TauriResult<String> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        let _ = (state, app);
        crate::machine_id::get().map_err(|e| TauriError::from(e.to_string()))
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        phone_account_device_id(state, app).await?.1.ok_or_else(|| {
            TauriError::user_facing("Device ID not found. Please register your device first.")
        })
    }
}

/// Shown when automatic backups are turned on in the phone app.
pub(crate) const NO_SCHEDULER_ON_PHONES_MESSAGE: &str =
    "Automatic backups aren't available on phones yet.";

/// Refuses to start the scheduler on a phone (`on_phone`), with a message the
/// user can read. Every start goes through [`start_scheduler_internal`], so
/// this covers the auto-start and "turn on automatic backups" alike.
pub(crate) fn ensure_scheduler_allowed_here(on_phone: bool) -> TauriResult<()> {
    if on_phone {
        return Err(TauriError::user_facing(NO_SCHEDULER_ON_PHONES_MESSAGE));
    }
    Ok(())
}

/// Internal helper to start the scheduler. Used by both `enable_auto_backup`
/// and the auto-start logic in `unlock_encryption`.
pub(crate) async fn start_scheduler_internal(
    state: &AppState,
    app_handle: &AppHandle,
    dek: Dek,
    settings: &AutoBackupSettings,
) -> TauriResult<()> {
    // Stop any existing scheduler first
    stop_scheduler_internal(state).await;
    // Phones never run the scheduler (MOB-DEV-1), also when asked directly.
    ensure_scheduler_allowed_here(ON_PHONE)?;
    // A replaced computer can't back up: don't start a loop that would only fail.
    ensure_can_back_up(&state.restore_only)?;

    let physical_device_id = resolve_physical_device_id(state, app_handle).await?;
    // Every cycle uses the index of the account signed in now; after lock,
    // sign-out or sign-in the loop's index calls fail until it is stopped.
    let env_clone = backup_env(state).await?;

    let interval = std::time::Duration::from_secs(settings.interval_minutes * 60);
    let config = SchedulerConfig {
        interval,
        enabled: true,
    };

    let (config_tx, config_rx) = tokio::sync::watch::channel(config);
    let (event_tx, mut event_rx) = tokio::sync::mpsc::channel::<SchedulerEvent>(32);
    let cancel = tokio_util::sync::CancellationToken::new();

    let cancel_clone = cancel.clone();

    let derived_keys = state
        .derived_keys_cache
        .read()
        .await
        .clone()
        .ok_or_else(|| TauriError::from("Derived keys not available for scheduler."))?;

    let device_id = state
        .device_id_cache
        .read()
        .await
        .ok_or_else(|| TauriError::from("Device not registered for scheduler."))?;

    // The schedule belongs to this account; if the account loses scheduled
    // backups, this account's saved setting is the one turned off.
    let user = KeySlots::of(state).current_user().await?;
    let scheduler_id = uuid::Uuid::now_v7();
    let stop = tokio_util::sync::CancellationToken::new();
    let stop_clone = stop.clone();
    let handle_slot = state.scheduler_handle.clone();
    let app_for_exit = app_handle.clone();

    let active_backups = state.active_backups.clone();
    // Storages a cycle stored new data in are exported to the recovery index.
    let export_hook = match crate::recovery_export::ExportContext::capture(state).await {
        Some(ctx) => ctx.backup_cycle_hook(),
        None => cloudless_core::applications::recovery_export::triggers::no_backup_cycle_hook(),
    };
    let join_handle = tokio::spawn(async move {
        let exit = scheduler::run_scheduler_loop(
            env_clone,
            dek,
            derived_keys,
            device_id,
            physical_device_id,
            config_rx,
            event_tx,
            cancel_clone,
            stop_clone,
            active_backups,
            export_hook,
        )
        .await;
        if exit == SchedulerExit::ScheduledBackupsNotAllowed {
            // The loop already ended (no backup was running: it checks between
            // cycles). Forget its handle without awaiting it: it is this task.
            release_scheduler_handle(&handle_slot, scheduler_id).await;
            turn_off_auto_backup_not_allowed(&app_for_exit, user, true);
        }
    });

    // Forward scheduler events to the frontend
    let app_clone = app_handle.clone();
    tokio::spawn(async move {
        while let Some(event) = event_rx.recv().await {
            if let Err(e) = app_clone.emit("scheduler-event", &event) {
                tracing::error!("Failed to emit scheduler event: {}", e);
                break;
            }
        }
    });

    *state.scheduler_handle.write().await = Some(SchedulerHandle {
        id: scheduler_id,
        config_tx,
        cancel,
        stop,
        join_handle,
    });

    tracing::info!(
        "Auto-backup scheduler started (interval: {} min)",
        settings.interval_minutes
    );
    Ok(())
}

/// Removes the scheduler handle from `slot` if it is still the one with `id`,
/// without awaiting it. Used by a scheduler task that ended on its own: awaiting
/// its own handle would never finish, and a handle a later start put in the slot
/// must stay. Returns whether the handle was removed.
pub(crate) async fn release_scheduler_handle(
    slot: &RwLock<Option<SchedulerHandle>>,
    id: uuid::Uuid,
) -> bool {
    let mut slot = slot.write().await;
    if slot.as_ref().is_some_and(|h| h.id == id) {
        slot.take();
        true
    } else {
        false
    }
}

/// Stops the scheduler in `slot` gently: a scheduled backup in progress is left
/// to finish (it is not cancelled) and no further backup starts; the loop then
/// ends on its own. Does not wait for it, since that backup may take long.
/// Lock and Sign out still cancel such a backup through the active-backup list.
/// Returns whether a scheduler was running.
pub(crate) async fn stop_scheduler_gently(slot: &RwLock<Option<SchedulerHandle>>) -> bool {
    let Some(h) = slot.write().await.take() else {
        return false;
    };
    h.stop.cancel();
    // Dropping the join handle detaches the task; it ends after the current backup.
    tracing::info!("Auto-backup scheduler stopping after the current backup, if any");
    true
}

/// The app learned (from a capabilities answer) that scheduled backups are not
/// allowed for the signed-in account: stop the scheduler without cancelling a
/// backup in progress and turn the saved setting off.
async fn on_scheduled_backups_not_allowed(state: &AppState, app_handle: &AppHandle) {
    let stopped = stop_scheduler_gently(&state.scheduler_handle).await;
    let Ok(user) = KeySlots::of(state).current_user().await else {
        return;
    };
    turn_off_auto_backup_not_allowed(app_handle, user, stopped);
}

/// Turns `user`'s saved auto-backup off (scheduled backups are not allowed) and,
/// if anything changed (`scheduler_stopped` or the setting was on), tells the UI
/// with `StateChanged { enabled: false }` so it drops the "Next backup in ..." line.
/// Failures are logged: the scheduler is already stopped either way.
fn turn_off_auto_backup_not_allowed(app: &AppHandle, user: uuid::Uuid, scheduler_stopped: bool) {
    let turned_off = PluginKeyValueStore::open(app, AUTO_BACKUP_STORE)
        .and_then(|store| turn_off_auto_backup(&store, user));
    let interval_minutes = match turned_off {
        Ok(Some(saved)) => {
            tracing::info!(
                "Scheduled backups are not allowed; turned the saved auto-backup setting off"
            );
            Some(saved.interval_minutes)
        }
        Ok(None) => None,
        Err(e) => {
            tracing::warn!("Couldn't turn the saved auto-backup setting off: {e}");
            None
        }
    };
    if !scheduler_stopped && interval_minutes.is_none() {
        return;
    }
    let event = SchedulerEvent::StateChanged {
        enabled: false,
        interval_secs: interval_minutes.unwrap_or(60).saturating_mul(60),
    };
    if let Err(e) = app.emit("scheduler-event", &event) {
        tracing::error!("Failed to emit scheduler event: {}", e);
    }
}

async fn stop_scheduler_internal(state: &AppState) {
    let handle = state.scheduler_handle.write().await.take();
    if let Some(h) = handle {
        h.cancel.cancel();
        if let Err(e) = h.join_handle.await {
            tracing::error!("Auto-backup scheduler task ended abnormally: {e}");
        }
        tracing::info!("Auto-backup scheduler stopped");
    }
}

// ── Lock and sign out ──────────────────────────────────────────────

/// The in-memory secrets and running work an unlocked session holds. Borrowed from
/// [`AppState`] so the forgetting logic can be unit-tested without a full app.
pub(crate) struct UnlockedSession<'a> {
    pub dek_cache: &'a RwLock<Option<Dek>>,
    pub derived_keys_cache: &'a RwLock<Option<DerivedKeys>>,
    pub dek_owner: &'a RwLock<Option<uuid::Uuid>>,
    pub device_id_cache: &'a RwLock<Option<uuid::Uuid>>,
    pub restore_only: &'a std::sync::atomic::AtomicBool,
    pub pending_recovery: &'a tokio::sync::Mutex<Option<PendingRecoveryKey>>,
    pub active_backups: &'a ActiveJobs,
    pub active_restores: &'a ActiveJobs,
}

impl<'a> UnlockedSession<'a> {
    /// Borrows the session parts of the app state.
    fn of(state: &'a AppState) -> Self {
        Self {
            dek_cache: &state.dek_cache,
            derived_keys_cache: &state.derived_keys_cache,
            dek_owner: &state.dek_owner,
            device_id_cache: &state.device_id_cache,
            restore_only: &state.restore_only,
            pending_recovery: &state.pending_recovery,
            active_backups: &state.active_backups,
            active_restores: &state.active_restores,
        }
    }

    /// Cancels running backups and restores, then drops the encryption key, the keys
    /// derived from it, the cached device id, restore-only mode and any unconfirmed recovery key from
    /// memory. Nothing on disk or on the server is touched: the stored encryption key
    /// and recovery key stay, so unlocking again works.
    async fn forget(&self) {
        let backups = self.active_backups.cancel_all();
        let restores = self.active_restores.cancel_all();
        *self.dek_cache.write().await = None;
        *self.derived_keys_cache.write().await = None;
        *self.dek_owner.write().await = None;
        *self.device_id_cache.write().await = None;
        // The next unlock decides restore-only afresh (possibly as another user).
        self.restore_only
            .store(false, std::sync::atomic::Ordering::SeqCst);
        *self.pending_recovery.lock().await = None;
        tracing::info!(
            cancelled_backups = backups,
            cancelled_restores = restores,
            "Session secrets cleared"
        );
    }
}

/// Locks the app: stops the scheduler, cancels running jobs and forgets the
/// encryption keys. The user stays signed in and unlocks with their encryption
/// password (or biometrics) to continue.
#[tauri::command]
pub async fn lock_app(state: State<'_, AppState>, app_handle: AppHandle) -> TauriResult<()> {
    stop_scheduler_internal(&state).await;
    UnlockedSession::of(&state).forget().await;
    close_account_index(&state).await;
    clear_tray_account_state(&app_handle).await;
    tracing::info!("App locked");
    Ok(())
}

/// Signs out: everything `lock_app` does, plus clearing the API access and refresh
/// tokens so no further request is made as this user, and then asking the server
/// to revoke the refresh token.
///
/// The revocation is best effort and runs in the background after the local
/// sign-out has finished: being offline, a server error or an older server without
/// the logout route never delays or blocks signing out or clearing the keys.
#[tauri::command]
pub async fn sign_out(state: State<'_, AppState>, app_handle: AppHandle) -> TauriResult<()> {
    end_session(&state).await;
    clear_tray_account_state(&app_handle).await;
    tracing::info!("Signed out");
    Ok(())
}

/// Ends whatever session this process holds: clears the signed-in account
/// first (keys are cached only for the signed-in account), stops the scheduler,
/// forgets keys and running work, closes the account's local index, clears the tokens and revokes the refresh
/// token in the background. Used by sign-out and before every sign-in, so each
/// sign-in starts from a clean session.
pub(crate) async fn end_session(state: &AppState) {
    KeySlots::of(state).clear_account().await;
    stop_scheduler_internal(state).await;
    UnlockedSession::of(state).forget().await;
    // After the scheduler stopped and jobs were cancelled; waits for index
    // operations in flight.
    close_account_index(state).await;
    let tokens = state.env.take_tokens().await;

    if let Some(tokens) = tokens {
        let env = state.env.clone();
        tauri::async_runtime::spawn(async move {
            cloudless_core::applications::user::application::revoke_session(
                &*env,
                &tokens.refresh_token,
            )
            .await;
        });
    }
}

/// The refusal shown when scheduled backups are not in the account's
/// capabilities: a plan-free sentence plus the server's upgrade URL, if any.
pub(crate) fn scheduled_backups_not_included(resp: &CapabilitiesResponse) -> TauriError {
    TauriError::LimitReached {
        limit: LimitKind::ScheduledBackups,
        message: LimitKind::ScheduledBackups.default_message(None),
        upgrade_url: resp.upgrade_url().map(str::to_string),
    }
}

/// The refusal for a schedule shorter than the account's minimum interval, or
/// `None` when `interval_minutes` is allowed. Plan-free wording plus the
/// server's upgrade URL, if any.
pub(crate) fn schedule_interval_refusal(
    resp: &CapabilitiesResponse,
    interval_minutes: u64,
) -> Option<TauriError> {
    let caps = &resp.capabilities;
    if caps.allows_schedule_interval_minutes(interval_minutes) {
        return None;
    }
    Some(TauriError::LimitReached {
        limit: LimitKind::ScheduleInterval,
        message: LimitKind::ScheduleInterval.default_message(caps.min_schedule_interval_secs),
        upgrade_url: resp.upgrade_url().map(str::to_string),
    })
}

/// The saved settings adjusted to the account's capabilities: a schedule
/// shorter than the minimum interval is raised to the minimum, so a schedule
/// saved before the limit applied keeps running, just less often.
pub(crate) fn settings_within_capabilities(
    settings: &AutoBackupSettings,
    caps: &Capabilities,
) -> AutoBackupSettings {
    AutoBackupSettings {
        enabled: settings.enabled,
        interval_minutes: caps.clamp_schedule_interval_minutes(settings.interval_minutes),
    }
}

#[tauri::command(rename_all = "snake_case")]
pub async fn enable_auto_backup(
    state: State<'_, AppState>,
    app_handle: AppHandle,
    interval_minutes: u64,
) -> TauriResult<()> {
    use cloudless_core::ports::api::capabilities_api_port::CapabilitiesApiPort;
    // Refused on phones before anything is saved, so the setting isn't turned on.
    ensure_scheduler_allowed_here(ON_PHONE)?;
    let resp = state.env.capabilities_api().get_capabilities().await?;
    if !resp.capabilities.scheduled_backups {
        // Also reached when the user changes the interval of a running schedule.
        on_scheduled_backups_not_allowed(&state, &app_handle).await;
        return Err(scheduled_backups_not_included(&resp));
    }
    if let Some(refusal) = schedule_interval_refusal(&resp, interval_minutes) {
        return Err(refusal);
    }

    let dek = state
        .dek_cache
        .read()
        .await
        .clone()
        .ok_or_else(TauriError::not_unlocked)?;

    let settings = AutoBackupSettings {
        enabled: true,
        interval_minutes,
    };

    let user = KeySlots::of(&state).current_user().await?;
    save_auto_backup_settings(&app_handle, user, &settings)?;
    start_scheduler_internal(&state, &app_handle, dek, &settings).await?;
    Ok(())
}

#[tauri::command]
pub async fn disable_auto_backup(
    state: State<'_, AppState>,
    app_handle: AppHandle,
) -> TauriResult<()> {
    stop_scheduler_internal(&state).await;

    let user = KeySlots::of(&state).current_user().await?;
    let settings = AutoBackupSettings {
        enabled: false,
        interval_minutes: 60, // preserve a default
    };
    save_auto_backup_settings(&app_handle, user, &settings)?;
    Ok(())
}

#[tauri::command]
pub async fn get_auto_backup_settings(
    state: State<'_, AppState>,
    app_handle: AppHandle,
) -> TauriResult<AutoBackupSettings> {
    let user = KeySlots::of(&state).current_user().await?;
    Ok(
        load_auto_backup_settings(&app_handle, user).unwrap_or(AutoBackupSettings {
            enabled: false,
            interval_minutes: 60,
        }),
    )
}

// ── Policy acceptance ─────────────────────────────────────────────

#[tauri::command]
pub async fn get_pending_policies(
    state: State<'_, AppState>,
) -> TauriResult<GetPendingPoliciesResponse> {
    let response = state.env.policy_api().get_pending_policies().await?;
    Ok(response)
}

#[tauri::command]
pub async fn accept_policy(
    state: State<'_, AppState>,
    request: AcceptPolicyRequest,
) -> TauriResult<AcceptPolicyResponse> {
    let response = state.env.policy_api().accept_policy(request).await?;
    Ok(response)
}

#[tauri::command]
pub async fn skip_policy(
    state: State<'_, AppState>,
    request: SkipPolicyRequest,
) -> TauriResult<SkipPolicyResponse> {
    let response = state.env.policy_api().skip_policy(request).await?;
    Ok(response)
}

// ── Recovery key commands ─────────────────────────────────────────

/// Generate a recovery key and keep it in memory only.
///
/// Returns the display string for the UI to show. Nothing is stored on the server:
/// the account's current recovery key (if any) stays valid until
/// [`confirm_recovery_key`] succeeds. Calling this again replaces the pending key.
#[tauri::command]
#[tracing::instrument(skip(state, request))]
pub async fn begin_recovery_key(
    state: State<'_, AppState>,
    request: api_types::encryption::BeginRecoveryKeyRequest,
) -> TauriResult<api_types::encryption::BeginRecoveryKeyResponse> {
    KeySlots::of(&state).owned_dek().await?;
    let secret = cloudless_core::applications::user::application::new_recovery_secret()?;
    let recovery_key = secret.to_display_string();
    *state.pending_recovery.lock().await = Some(PendingRecoveryKey {
        secret,
        mode: request.mode,
    });
    tracing::info!(mode = ?request.mode, "Recovery key generated, awaiting confirmation");
    Ok(api_types::encryption::BeginRecoveryKeyResponse { recovery_key })
}

/// Store the pending recovery key once the user has typed it back correctly.
///
/// A wrong value, or no pending key, returns a validation error and stores nothing.
/// The pending key is kept after a failure (so the user can correct a typo or retry
/// after a network error) and cleared only after a successful store.
#[tauri::command]
#[tracing::instrument(skip(state, app_handle, request))]
pub async fn confirm_recovery_key(
    state: State<'_, AppState>,
    app_handle: AppHandle,
    request: api_types::encryption::ConfirmRecoveryKeyRequest,
) -> TauriResult<()> {
    use cloudless_core::applications::user::application::store_recovery_key;

    let mut pending = state.pending_recovery.lock().await;
    let entry = check_pending_recovery(pending.as_ref(), &request.recovery_key)?;

    // Only the signed-in account's own key may be stored as its recovery key.
    let (_, dek) = KeySlots::of(&state).owned_dek().await?;

    // On any error below, `pending` is left as it was: nothing new was stored and
    // the user can retry. It is cleared only after the store succeeded.
    store_recovery_key(&*state.env, &dek, &entry.secret, store_mode_for(entry.mode)).await?;

    let mode = entry.mode;
    *pending = None;
    tracing::info!(mode = ?mode, "Recovery key confirmed and stored");
    drop(pending);
    // The keyfile in storage must now be the new key's: re-export in the background.
    spawn_device_export(&state, &app_handle, "recovery key confirmed").await;
    Ok(())
}

/// Check the retyped key against the pending one, before anything is stored.
///
/// No pending key, or a key that does not match, is a `Validation` error. Kept
/// separate from the Tauri command so it can be unit-tested without app state.
fn check_pending_recovery<'a>(
    pending: Option<&'a PendingRecoveryKey>,
    typed: &str,
) -> TauriResult<&'a PendingRecoveryKey> {
    let entry = pending.ok_or_else(|| TauriError::Validation {
        message: "No recovery key is waiting to be confirmed. Start again.".to_string(),
    })?;
    cloudless_core::applications::user::application::confirm_recovery_secret(&entry.secret, typed)?;
    Ok(entry)
}

/// Drop the pending recovery key without storing it. The account's existing
/// recovery key, if any, is unaffected.
#[tauri::command]
#[tracing::instrument(skip(state))]
pub async fn cancel_recovery_key(state: State<'_, AppState>) -> TauriResult<()> {
    *state.pending_recovery.lock().await = None;
    Ok(())
}

/// Map the UI's recovery-key mode onto core's store mode.
fn store_mode_for(
    mode: api_types::encryption::RecoveryKeyMode,
) -> cloudless_core::applications::user::application::RecoveryKeyStoreMode {
    use api_types::encryption::RecoveryKeyMode;
    use cloudless_core::applications::user::application::RecoveryKeyStoreMode;
    match mode {
        RecoveryKeyMode::Create => RecoveryKeyStoreMode::CreateOnly,
        RecoveryKeyMode::Replace => RecoveryKeyStoreMode::Replace,
    }
}

#[tauri::command]
#[tracing::instrument(skip(state))]
pub async fn has_recovery_key(state: State<'_, AppState>) -> TauriResult<bool> {
    use cloudless_core::ports::api::encrypted_dek_api_port::EncryptedDekApiPort;

    let result = state
        .env
        .encrypted_dek_api()
        .get(api_types::encrypted_dek::GetEncryptedDekRequest {
            key_type: DekKeyType::Recovery,
        })
        .await;

    match result {
        Ok(_) => Ok(true),
        Err(cloudless_core::ports::api::ApiClientError::Api(
            api_types::error::ApiError::NotFound { .. },
        )) => Ok(false),
        Err(e) => Err(e.into()),
    }
}

#[tauri::command]
#[tracing::instrument(skip(state, request))]
pub async fn unlock_with_recovery_key(
    state: State<'_, AppState>,
    request: UnlockWithRecoveryKeyRequest,
) -> TauriResult<()> {
    tracing::info!("Attempting DEK unlock via recovery key");
    let user = KeySlots::of(&state).current_user().await?;

    let dek = cloudless_core::applications::user::application::unlock_with_recovery_key(
        &*state.env,
        &request.recovery_key,
    )
    .await?;

    let derived_keys = DerivedKeys::derive(&dek)?;
    KeySlots::of(&state).cache(user, dek, derived_keys).await?;

    tracing::info!("DEK unlocked via recovery key");
    Ok(())
}

#[tauri::command]
#[tracing::instrument(skip(state, request))]
pub async fn change_password_after_recovery(
    state: State<'_, AppState>,
    request: ChangePasswordAfterRecoveryRequest,
) -> TauriResult<()> {
    // Only the signed-in account's own key may be stored under its new password.
    let (_, dek) = KeySlots::of(&state).owned_dek().await?;

    cloudless_core::applications::user::application::change_password(
        &*state.env,
        &dek,
        &request.new_password,
    )
    .await?;

    tracing::info!("Password changed after recovery");
    Ok(())
}

#[tauri::command]
#[tracing::instrument(skip(state, request))]
pub async fn change_encryption_password(
    state: State<'_, AppState>,
    request: ChangeEncryptionPasswordRequest,
) -> TauriResult<()> {
    // Verify current password by attempting to unlock. A stored key this
    // version cannot read keeps its "update the app" message; every other
    // failure is reported as a wrong password.
    let dek = cloudless_core::applications::user::application::unlock_dek(
        &*state.env,
        &request.current_password,
        DekKeyType::Password,
    )
    .await
    .map_err(|e| {
        if cloudless_core::domain::kdf_settings::is_unsupported_key_settings(&e) {
            TauriError::from(e)
        } else {
            TauriError::user_facing("Current password is incorrect.")
        }
    })?;

    // Re-encrypt DEK with new password
    cloudless_core::applications::user::application::change_password(
        &*state.env,
        &dek,
        &request.new_password,
    )
    .await?;

    tracing::info!("Encryption password changed");
    Ok(())
}

// ── Biometric unlock commands ─────────────────────────────────────
//
// An enrolment belongs to one account on one server in this app; see
// `crate::biometric`. These commands only work out the owner (app identifier,
// API server, signed-in account) and pass the plugin adapters in.

/// Reason shown in the OS biometric prompt.
const BIOMETRIC_PROMPT_REASON: &str = "Unlock your CloudLess encryption";

/// Shown when biometric unlock gave a key that none of the account's records
/// accept. The enrolment has been removed.
const BIOMETRIC_KEY_MISMATCH_MESSAGE: &str = "Biometric unlock couldn't confirm this key belongs to your account, so it has been turned off. Unlock with your encryption password, then turn it on again in Settings.";

/// Shown when the account's records couldn't be fetched to check the key.
const BIOMETRIC_CHECK_FAILED_MESSAGE: &str = "Biometric unlock couldn't check your key with the server. Try again, or unlock with your encryption password.";

/// The owner of a biometric enrolment for `user` in this app on this server.
fn biometric_owner(
    app_handle: &AppHandle,
    state: &AppState,
    user: uuid::Uuid,
) -> crate::biometric::BiometricOwner {
    crate::biometric::BiometricOwner {
        app_identifier: app_handle.config().identifier.clone(),
        server: state.api_server.clone(),
        user_id: user,
    }
}

/// Maps a biometric error to the message the user sees, logging the detail.
fn biometric_error(e: crate::biometric::BiometricError) -> TauriError {
    use crate::biometric::BiometricError;
    match &e {
        BiometricError::NotEnrolled | BiometricError::Prompt(_) => {
            tracing::info!(detail = ?e.detail(), "Biometric unlock not completed");
        }
        BiometricError::Unusable(_) | BiometricError::Storage(_) => {
            tracing::warn!(detail = ?e.detail(), "Biometric operation failed");
        }
    }
    TauriError::user_facing(e.to_string())
}

/// Opens the biometric store, as a user-facing error on failure.
fn open_biometric_store(
    app_handle: &AppHandle,
) -> TauriResult<crate::biometric::PluginStore<tauri::Wry>> {
    crate::biometric::PluginStore::open(app_handle)
        .map_err(|e| biometric_error(crate::biometric::BiometricError::Storage(e)))
}

/// Check whether biometric hardware is available and enrolled on this device.
///
/// On a platform the biometry plugin doesn't support (Linux) this reports "not
/// available" rather than an error; see [`crate::biometric::status_response`].
#[tauri::command]
#[tracing::instrument(skip(app_handle))]
pub async fn is_biometric_available(app_handle: AppHandle) -> TauriResult<BiometricStatusResponse> {
    use tauri_plugin_biometry::BiometryExt;

    crate::biometric::status_response(
        app_handle.biometry().status(),
        crate::biometric::PLATFORM_HAS_BIOMETRY,
    )
}

/// Whether the signed-in account has biometric unlock set up in this app on
/// this server. False when nobody is signed in. Never shows a prompt. Also
/// removes an enrolment from before enrolments were tied to an account.
#[tauri::command]
#[tracing::instrument(skip(state, app_handle))]
pub async fn is_biometric_enabled(
    state: State<'_, AppState>,
    app_handle: AppHandle,
) -> TauriResult<bool> {
    let Some(user) = *state.signed_in_user.read().await else {
        return Ok(false);
    };
    let Ok(store) = crate::biometric::PluginStore::open(&app_handle) else {
        return Ok(false);
    };
    let owner = biometric_owner(&app_handle, &state, user);
    Ok(crate::biometric::is_enrolled(
        &crate::biometric::PluginVault(&app_handle),
        &store,
        &owner,
    ))
}

/// Turns on biometric unlock for the signed-in account, using its unlocked key.
///
/// Uses the key in memory only when it was unlocked for the signed-in account.
/// Replaces an earlier enrolment of the same account; other accounts'
/// enrolments are untouched.
#[tauri::command]
#[tracing::instrument(skip(state, app_handle))]
pub async fn enable_biometric_unlock(
    state: State<'_, AppState>,
    app_handle: AppHandle,
) -> TauriResult<()> {
    let (user, dek) = KeySlots::of(&state).owned_dek().await?;
    let store = open_biometric_store(&app_handle)?;
    let owner = biometric_owner(&app_handle, &state, user);
    crate::biometric::enrol(
        &crate::biometric::PluginVault(&app_handle),
        &store,
        &owner,
        &dek,
    )
    .map_err(biometric_error)?;
    tracing::info!("Biometric unlock enabled");
    Ok(())
}

/// Unlocks with biometrics for the signed-in account.
///
/// Refuses before any prompt when nobody is signed in or the account has no
/// enrolment. After the prompt, the key must decrypt with the owner bound in,
/// and then pass [`check_key_against_account`]: if the account has encrypted
/// records and none of them decrypt, the key is not cached and the enrolment is
/// removed. If the records can't be fetched, the key is not cached and the
/// enrolment is kept. Otherwise the key is cached for the signed-in account.
///
/// [`check_key_against_account`]: cloudless_core::applications::config::key_check::check_key_against_account
#[tauri::command]
#[tracing::instrument(skip(state, app_handle))]
pub async fn biometric_unlock(
    state: State<'_, AppState>,
    app_handle: AppHandle,
) -> TauriResult<()> {
    use cloudless_core::applications::config::key_check::{check_key_against_account, KeyCheck};

    let slots = KeySlots::of(&state);
    let user = slots.current_user().await?;
    let owner = biometric_owner(&app_handle, &state, user);
    let vault = crate::biometric::PluginVault(&app_handle);
    let store = open_biometric_store(&app_handle)?;

    let dek = crate::biometric::unlock(&vault, &store, &owner, BIOMETRIC_PROMPT_REASON)
        .map_err(biometric_error)?;
    let derived_keys = DerivedKeys::derive(&dek)?;

    match check_key_against_account(&*state.env, &dek, &derived_keys).await {
        Ok(KeyCheck::Matches) | Ok(KeyCheck::NoRecords) => {}
        Ok(KeyCheck::DoesNotMatch) => {
            crate::biometric::disable(&vault, &store, &owner);
            tracing::warn!("Biometric key refused: it doesn't decrypt the account's records");
            return Err(TauriError::user_facing(BIOMETRIC_KEY_MISMATCH_MESSAGE));
        }
        Err(e) => {
            tracing::warn!("Biometric key not checked, refusing: {e}");
            return Err(TauriError::user_facing(BIOMETRIC_CHECK_FAILED_MESSAGE));
        }
    }

    slots.cache(user, dek, derived_keys).await?;
    tracing::info!("DEK unlocked via biometric authentication");
    Ok(())
}

/// Turns off biometric unlock for the signed-in account: removes its keychain
/// entry and its record. Other accounts' enrolments are untouched.
#[tauri::command]
#[tracing::instrument(skip(state, app_handle))]
pub async fn disable_biometric_unlock(
    state: State<'_, AppState>,
    app_handle: AppHandle,
) -> TauriResult<()> {
    let user = KeySlots::of(&state).current_user().await?;
    let store = open_biometric_store(&app_handle)?;
    let owner = biometric_owner(&app_handle, &state, user);
    crate::biometric::disable(&crate::biometric::PluginVault(&app_handle), &store, &owner);
    tracing::info!("Biometric unlock disabled");
    Ok(())
}

// ── Garbage Collection commands ────────────────────────────────────

#[tauri::command]
#[tracing::instrument(skip(state, app_handle))]
pub async fn run_garbage_collection(
    state: State<'_, AppState>,
    app_handle: AppHandle,
) -> TauriResult<cloudless_core::applications::gc::application::GcSummary> {
    let dek = state
        .dek_cache
        .read()
        .await
        .clone()
        .ok_or_else(TauriError::not_unlocked)?;

    let result = cloudless_core::applications::gc::application::run_gc(&*state.env, &dek).await;
    // GC may have deleted versions (whether or not it finished): refresh the
    // recovery index in the background. Never changes GC's result.
    spawn_device_export(&state, &app_handle, "garbage collection").await;
    Ok(result?)
}

#[tauri::command(rename_all = "snake_case")]
pub async fn list_gc_runs(
    state: State<'_, AppState>,
    limit: Option<i32>,
) -> TauriResult<api_types::gc::ListGcRunsResponse> {
    Ok(cloudless_core::applications::gc::application::list_gc_runs(
        &*state.env,
        api_types::gc::ListGcRunsRequest { limit },
    )
    .await?)
}

#[tauri::command(rename_all = "snake_case")]
pub async fn get_gc_run_detail(
    state: State<'_, AppState>,
    gc_run_id: uuid::Uuid,
) -> TauriResult<api_types::gc::GcRunDetailResponse> {
    Ok(
        cloudless_core::applications::gc::application::get_gc_run_detail(
            &*state.env,
            api_types::gc::GetGcRunDetailRequest { gc_run_id },
        )
        .await?,
    )
}

#[tauri::command]
pub async fn get_retention_settings(
    state: State<'_, AppState>,
) -> TauriResult<api_types::gc::GetRetentionSettingsResponse> {
    Ok(cloudless_core::applications::gc::application::get_retention_settings(&*state.env).await?)
}

#[tauri::command(rename_all = "snake_case")]
pub async fn update_retention_settings(
    state: State<'_, AppState>,
    bin_retention_days: i32,
) -> TauriResult<()> {
    Ok(
        cloudless_core::applications::gc::application::update_retention_settings(
            &*state.env,
            api_types::gc::UpdateRetentionSettingsRequest { bin_retention_days },
        )
        .await?,
    )
}

// ── Recovery export ───────────────────────────────────────────────

/// Spawns a recovery export of every storage this device backs up to (after
/// GC, after a new recovery key). Returns at once and never fails: without an
/// unlocked key or a device id there is nothing to export.
async fn spawn_device_export(state: &AppState, app_handle: &AppHandle, reason: &'static str) {
    let Some(ctx) = crate::recovery_export::ExportContext::capture(state).await else {
        return;
    };
    match resolve_physical_device_id(state, app_handle).await {
        Ok(physical_device_id) => ctx.spawn_for_device(
            physical_device_id,
            reason,
            crate::recovery_export::all_storages,
        ),
        Err(e) => tracing::warn!(reason, "Recovery export skipped: no device id: {e}"),
    }
}

/// After the device is resolved on unlock, exports this device's storages
/// that have no successful export yet, in the background.
async fn export_recovery_after_unlock(state: &AppState, app_handle: &AppHandle) {
    let physical_device_id = resolve_physical_device_id(state, app_handle).await;
    crate::recovery_export::export_missing_after_unlock(state, physical_device_id).await;
}

/// This device's storages, for the status and the explicit export.
async fn recovery_export_device_storages(
    state: &AppState,
    app_handle: &AppHandle,
) -> TauriResult<Vec<uuid::Uuid>> {
    let physical_device_id = resolve_physical_device_id(state, app_handle).await?;
    Ok(crate::recovery_export::device_storages(&state.env, physical_device_id).await?)
}

/// The recovery export setting and, per storage of this device (plus any
/// with recorded state), the last export's status. Shown in Settings > Security.
#[tauri::command]
#[tracing::instrument(skip(state, app_handle))]
pub async fn get_recovery_export_status(
    state: State<'_, AppState>,
    app_handle: AppHandle,
) -> TauriResult<api_types::recovery_export::RecoveryExportStatusResponse> {
    let user = KeySlots::of(&state).current_user().await?;
    let storages = recovery_export_device_storages(&state, &app_handle).await?;
    let env = crate::recovery_export::DesktopRecoveryExportEnv::of(&state);
    Ok(
        cloudless_core::applications::recovery_export::application::export_status(
            &env, user, &storages,
        )
        .await?,
    )
}

/// Turns the account's recovery export on or off on the server. Turning it on
/// exports this device's storages in the background.
#[tauri::command]
#[tracing::instrument(skip(state, app_handle))]
pub async fn set_recovery_export_enabled(
    state: State<'_, AppState>,
    app_handle: AppHandle,
    enabled: bool,
) -> TauriResult<()> {
    let env = crate::recovery_export::DesktopRecoveryExportEnv::of(&state);
    cloudless_core::applications::recovery_export::application::set_export_enabled(&env, enabled)
        .await?;
    if enabled {
        spawn_device_export(&state, &app_handle, "export turned on").await;
    }
    Ok(())
}

/// Exports the recovery index now, for one storage or (no id) every storage of
/// this device, and waits for the outcome. A storage that is exporting already
/// reports `already_running` and gets one more run when the current one ends.
#[tauri::command(rename_all = "snake_case")]
#[tracing::instrument(skip(state, app_handle))]
pub async fn export_recovery_index_now(
    state: State<'_, AppState>,
    app_handle: AppHandle,
    storage_id: Option<uuid::Uuid>,
) -> TauriResult<Vec<(uuid::Uuid, String)>> {
    let (user, dek) = KeySlots::of(&state).owned_dek().await?;
    let storages = match storage_id {
        Some(id) => vec![id],
        None => recovery_export_device_storages(&state, &app_handle).await?,
    };
    let env = crate::recovery_export::DesktopRecoveryExportEnv::of(&state);
    let outcomes = cloudless_core::applications::recovery_export::application::export_storages(
        &env, &dek, user, &storages,
    )
    .await;
    Ok(outcomes
        .into_iter()
        .map(|(id, outcome)| (id, recovery_export_outcome_label(&outcome)))
        .collect())
}

/// Short, stable label of an export outcome for the UI.
fn recovery_export_outcome_label(
    outcome: &cloudless_core::applications::recovery_export::application::ExportOutcome,
) -> String {
    use cloudless_core::applications::recovery_export::application::ExportOutcome;
    match outcome {
        ExportOutcome::Written { status, .. } => match status {
            api_types::recovery_export::RecoveryExportStatus::NeedsRecoveryKey => {
                "needs_recovery_key".to_string()
            }
            _ => "written".to_string(),
        },
        ExportOutcome::Skipped => "unchanged".to_string(),
        ExportOutcome::Disabled => "disabled".to_string(),
        ExportOutcome::NotSupported => "not_supported".to_string(),
        ExportOutcome::Failed { message } => format!("failed: {message}"),
        ExportOutcome::AlreadyRunning => "already_running".to_string(),
        ExportOutcome::AccountChanged => "account_changed".to_string(),
    }
}

/// Deletes the recovery index, keyfile and HOW-TO from one storage (best
/// effort: reports what was removed and what could not be) and forgets its
/// export state. Backup chunks are never touched.
#[tauri::command(rename_all = "snake_case")]
#[tracing::instrument(skip(state))]
pub async fn remove_recovery_data(
    state: State<'_, AppState>,
    storage_id: uuid::Uuid,
) -> TauriResult<api_types::recovery_export::RemoveRecoveryDataResponse> {
    let (user, dek) = KeySlots::of(&state).owned_dek().await?;
    let env = crate::recovery_export::DesktopRecoveryExportEnv::of(&state);
    Ok(
        cloudless_core::applications::recovery_export::application::remove_recovery_data(
            &env, &dek, user, storage_id,
        )
        .await?,
    )
}

/// Whether the signed-in account has seen the one-time "Recovery without
/// CloudLess" notice (or the setup step that explains it) on this computer.
/// A local, per-account flag; the server is not asked.
#[tauri::command]
#[tracing::instrument(skip(state))]
pub async fn get_recovery_notice_seen(state: State<'_, AppState>) -> TauriResult<bool> {
    let user = KeySlots::of(&state).current_user().await?;
    let data_dir = state.data_dir.clone();
    tokio::task::spawn_blocking(move || crate::recovery_notice::has_seen_notice(&data_dir, user))
        .await
        .map_err(|e| TauriError::from(format!("Couldn't read the recovery notice flag: {e}")))
}

/// Records that the signed-in account has seen the recovery notice on this
/// computer (`via`: `setup` for the setup wizard, `notice` for the notice
/// shown after an upgrade), so it is not shown again.
#[tauri::command]
#[tracing::instrument(skip(state))]
pub async fn mark_recovery_notice_seen(
    state: State<'_, AppState>,
    via: crate::recovery_notice::NoticeSeenVia,
) -> TauriResult<()> {
    let user = KeySlots::of(&state).current_user().await?;
    crate::recovery_notice::mark_notice_seen(&state.data_dir, user, via)
        .await
        .map_err(|e| TauriError::from(format!("Couldn't save the recovery notice flag: {e}")))
}

// ── Updater commands ──────────────────────────────────────────────────────────

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct UpdateInfo {
    pub version: String,
    pub current_version: String,
    pub body: Option<String>,
}

/// Check whether a newer version is available from the updater endpoint.
/// Returns `Some(UpdateInfo)` if an update is available, `None` if already current.
/// No-op stub on mobile (updater is desktop-only).
#[tauri::command]
pub async fn check_for_updates(app: AppHandle) -> TauriResult<Option<UpdateInfo>> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        use tauri_plugin_updater::UpdaterExt;
        let updater = app.updater().map_err(|e| TauriError::Internal {
            message: e.to_string(),
        })?;
        match updater.check().await {
            Ok(Some(update)) => Ok(Some(UpdateInfo {
                version: update.version.clone(),
                current_version: update.current_version.clone(),
                body: update.body.clone(),
            })),
            Ok(None) => Ok(None),
            Err(e) => Err(TauriError::Internal {
                message: e.to_string(),
            }),
        }
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        // The handle is injected by Tauri on every platform; the cfg lives
        // in the body because `#[tauri::command]` ignores a `#[cfg]` on an
        // argument and fails to compile for phone targets.
        let _ = app;
        Ok(None)
    }
}

/// Whether `install_update` has to restart the app itself after a successful
/// install.
///
/// - macOS / Linux: the updater replaces the app on disk and returns; the old
///   process keeps running until it is restarted, so we restart it.
/// - Windows: the updater starts the installer (passive mode, which relaunches
///   the app when it finishes) and exits the process itself, so it never
///   returns to us. Restarting here as well could start a second copy while
///   the installer is still running, so we don't.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) const fn restart_after_install() -> bool {
    !cfg!(target_os = "windows")
}

/// Download and install the latest update, then restart the app so the new
/// version runs.
///
/// - macOS / Linux: restarts through `AppHandle::restart` after the install
///   succeeds; the command never returns in that case.
/// - Windows: the updater exits the app and the passive installer relaunches
///   it (see [`restart_after_install`]).
/// - Returns `Ok(())` without restarting when no update is available, or if
///   the install returned without a restart; the UI then asks the user to
///   quit and reopen CloudLess.
/// - No-op stub on mobile.
#[tauri::command]
pub async fn install_update(app: AppHandle) -> TauriResult<()> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        use tauri_plugin_updater::UpdaterExt;
        let updater = app.updater().map_err(|e| TauriError::Internal {
            message: e.to_string(),
        })?;
        if let Some(update) = updater.check().await.map_err(|e| TauriError::Internal {
            message: e.to_string(),
        })? {
            update
                .download_and_install(|_, _| {}, || {})
                .await
                .map_err(|e| TauriError::Internal {
                    message: e.to_string(),
                })?;
            if restart_after_install() {
                tracing::info!(
                    version = %update.version,
                    "Update installed; restarting to run the new version"
                );
                app.restart();
            }
        }
        Ok(())
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        // See `check_for_updates`: the argument is kept on every platform.
        let _ = app;
        Ok(())
    }
}

// ── Tray config menu ──────────────────────────────────────────────

/// Builds the full tray menu.
///
/// Order:
///   [disabled status line + separator]  — only when `last_backup_label` is Some
///   [config items + separator]          — only when configs is non-empty
///   Backup Now  |  Open CloudLess
///   [separator]
///   [✓] Start at Login
///   [separator]
///   Quit
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) fn build_tray_menu(
    app: &AppHandle,
    configs: &[crate::models::TrayConfigItem],
    last_backup_label: Option<&str>,
    start_at_login: bool,
) -> tauri::Result<tauri::menu::Menu<tauri::Wry>> {
    use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};

    let mut items: Vec<Box<dyn tauri::menu::IsMenuItem<tauri::Wry>>> = Vec::new();

    // Status line (disabled, non-clickable)
    if let Some(label) = last_backup_label {
        items.push(Box::new(MenuItem::with_id(
            app,
            "status",
            label,
            false, // disabled
            None::<&str>,
        )?));
        items.push(Box::new(PredefinedMenuItem::separator(app)?));
    }

    // Per-config navigation items
    for c in configs {
        items.push(Box::new(MenuItem::with_id(
            app,
            c.id.to_string(),
            &c.name,
            true,
            None::<&str>,
        )?));
    }
    if !configs.is_empty() {
        items.push(Box::new(PredefinedMenuItem::separator(app)?));
    }

    items.push(Box::new(MenuItem::with_id(
        app,
        "backup-now",
        "Backup Now",
        true,
        None::<&str>,
    )?));
    items.push(Box::new(MenuItem::with_id(
        app,
        "open",
        "Open CloudLess",
        true,
        None::<&str>,
    )?));
    items.push(Box::new(PredefinedMenuItem::separator(app)?));
    items.push(Box::new(CheckMenuItem::with_id(
        app,
        "toggle-start-at-login",
        "Start at Login",
        true,
        start_at_login,
        None::<&str>,
    )?));
    items.push(Box::new(PredefinedMenuItem::separator(app)?));
    items.push(Box::new(MenuItem::with_id(
        app,
        "quit",
        "Quit",
        true,
        None::<&str>,
    )?));

    let refs: Vec<&dyn tauri::menu::IsMenuItem<tauri::Wry>> =
        items.iter().map(|i| i.as_ref()).collect();
    Menu::with_items(app, &refs)
}

/// Removes the previous account's backup config names and last-backup line from
/// the tray (lock, sign-out, sign-in). The UI sets them again after unlock.
/// No-op on mobile.
pub(crate) async fn clear_tray_account_state(app: &AppHandle) {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        use tauri::Manager;
        let tray_state = app.state::<crate::models::TrayState>();
        tray_state.configs.write().await.clear();
        *tray_state.last_backup_label.write().await = None;
        if let Err(e) = rebuild_tray_menu(app).await {
            tracing::warn!("Couldn't refresh the tray menu: {e}");
        }
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    let _ = app;
}

/// Reads all tray state (configs, last_backup_label, autostart) and rebuilds + applies the menu.
/// Called after any state change that affects the tray.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) async fn rebuild_tray_menu(app: &AppHandle) -> TauriResult<()> {
    use tauri::Manager;
    use tauri_plugin_autostart::ManagerExt;

    let tray_state = app.state::<crate::models::TrayState>();
    let configs = tray_state.configs.read().await.clone();
    let label = tray_state.last_backup_label.read().await.clone();
    let start_at_login = app.autolaunch().is_enabled().unwrap_or(false);

    let menu = build_tray_menu(app, &configs, label.as_deref(), start_at_login)
        .map_err(|e| TauriError::from(e.to_string()))?;

    let icon_guard = tray_state.icon.read().await;
    if let Some(icon) = icon_guard.as_ref() {
        icon.set_menu(Some(menu))
            .map_err(|e| TauriError::from(e.to_string()))?;
    }
    Ok(())
}

/// Updates the tray menu with the current backup config list.
/// Called by the frontend after unlock (and after config changes).
/// No-op on mobile.
#[tauri::command]
pub async fn set_tray_configs(
    app_handle: AppHandle,
    configs: Vec<crate::models::TrayConfigItem>,
) -> TauriResult<()> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        use tauri::Manager;
        let tray_state = app_handle.state::<crate::models::TrayState>();
        *tray_state.configs.write().await = configs;
        rebuild_tray_menu(&app_handle).await?;
    }
    // Phones have no tray: the list is accepted and dropped.
    #[cfg(any(target_os = "android", target_os = "ios"))]
    let _ = configs;
    let _ = app_handle;
    Ok(())
}

/// Updates the "Last backup" status line in the tray and rebuilds the menu.
/// Called by the frontend after a backup completes. No-op on mobile.
#[tauri::command]
pub async fn set_tray_status(app_handle: AppHandle, label: String) -> TauriResult<()> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        use tauri::Manager;
        let tray_state = app_handle.state::<crate::models::TrayState>();
        *tray_state.last_backup_label.write().await = Some(label);
        rebuild_tray_menu(&app_handle).await?;
    }
    // On mobile label is unused; on desktop it was moved into TrayState above.
    let _ = app_handle;
    #[cfg(any(target_os = "android", target_os = "ios"))]
    let _ = label;
    Ok(())
}

// ── Start at login ────────────────────────────────────────────────

#[tauri::command]
pub async fn enable_start_at_login(app_handle: AppHandle) -> TauriResult<()> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        use tauri_plugin_autostart::ManagerExt;
        app_handle
            .autolaunch()
            .enable()
            .map_err(|e| TauriError::from(format!("Failed to enable start at login: {e}")))?;
    }
    let _ = app_handle;
    Ok(())
}

#[tauri::command]
pub async fn disable_start_at_login(app_handle: AppHandle) -> TauriResult<()> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        use tauri_plugin_autostart::ManagerExt;
        app_handle
            .autolaunch()
            .disable()
            .map_err(|e| TauriError::from(format!("Failed to disable start at login: {e}")))?;
    }
    let _ = app_handle;
    Ok(())
}

#[tauri::command]
pub async fn is_start_at_login_enabled(app_handle: AppHandle) -> TauriResult<bool> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        use tauri_plugin_autostart::ManagerExt;
        return app_handle
            .autolaunch()
            .is_enabled()
            .map_err(|e| TauriError::from(format!("Failed to check start at login: {e}")));
    }
    #[allow(unreachable_code)]
    {
        let _ = app_handle;
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The About facts carry this crate's version, the given platform and the
    /// channel for the build kind; OS version and model stay unknown when the
    /// device plugin reported nothing (desktop, or a failed plugin call).
    #[test]
    fn app_info_reports_version_platform_and_channel() {
        let release = app_info("android".to_string(), false, None);
        assert_eq!(release.version, env!("CARGO_PKG_VERSION"));
        assert_eq!(release.platform, "android");
        assert_eq!(release.channel, api_types::app_info::CHANNEL_RELEASE);
        // Nothing reported by the plugin: both stay unknown.
        assert_eq!(release.os_version, None);
        assert_eq!(release.model, None);

        let debug = app_info("macos".to_string(), true, None);
        assert_eq!(debug.channel, api_types::app_info::CHANNEL_DEVELOPMENT);
        assert_eq!(debug.platform, "macos");
    }

    /// What the device plugin reports goes into About unchanged (it is
    /// already cleaned by the plugin).
    #[test]
    fn app_info_carries_the_reported_model_and_os() {
        let info = app_info(
            "ios".to_string(),
            false,
            Some(tauri_plugin_cloudless_device::DeviceInfo {
                model: Some("iPhone".into()),
                os_version: Some("iOS 18.2".into()),
            }),
        );
        assert_eq!(info.model.as_deref(), Some("iPhone"));
        assert_eq!(info.os_version.as_deref(), Some("iOS 18.2"));
    }

    /// The command answers with the same platform `get_platform` reports.
    #[test]
    fn get_app_info_uses_the_reported_platform() {
        let info = current_app_info(None);
        assert_eq!(info.platform, crate::platform::current());
    }

    /// Desktop answers `other`, which the UI treats as "no mobile-data
    /// warning".
    #[test]
    fn desktop_network_type_is_other() {
        assert_eq!(DESKTOP_NETWORK_TYPE.as_str(), "other");
    }

    /// Desktop pickers need no permission: the status is granted, so the
    /// phone preview on a desktop window never blocks Add folder.
    #[test]
    fn desktop_folder_access_is_granted() {
        assert!(desktop_folder_access_status().granted);
    }

    /// Off Android the Photos & videos preset has no folders to offer, so
    /// the command answers an empty list instead of failing.
    #[cfg(not(target_os = "android"))]
    #[test]
    fn photo_folders_are_empty_off_android() {
        assert!(no_photo_folders().is_empty());
    }

    /// Off Android there is no photo-location permission: the status
    /// commands answer "not applicable", so the UI never asks or warns.
    #[test]
    fn media_location_is_not_applicable_off_android() {
        let status = tauri_plugin_folder_picker::MediaLocationStatus::not_applicable();
        assert_eq!(
            status.state,
            tauri_plugin_folder_picker::MediaLocationState::NotApplicable
        );
        assert_eq!(status.sdk, None);
    }

    /// Fix H: an existing folder is readable; a missing one, a file, a
    /// relative path and a URI are not, so the phone refuses to start.
    #[test]
    fn folder_path_readable_checks_existence_and_listing() {
        let dir = std::env::temp_dir().join(format!("cl-readable-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let file = dir.join("a.txt");
        std::fs::write(&file, b"x").expect("temp file");
        let dir_s = dir.to_string_lossy().to_string();
        assert!(folder_path_readable(&dir_s));
        assert!(!folder_path_readable(&file.to_string_lossy()));
        assert!(!folder_path_readable(
            &dir.join("missing").to_string_lossy()
        ));
        assert!(!folder_path_readable("relative/dir"));
        assert!(!folder_path_readable("content://x/tree/y"));
        std::fs::remove_dir_all(&dir).expect("cleanup");
    }

    /// Every plugin pick outcome maps to the matching shared response:
    /// a path, a cancel (`{}`), or the same problem code.
    #[test]
    fn phone_pick_maps_to_the_shared_response() {
        use api_types::folder_access::PickFolderProblem;
        use tauri_plugin_folder_picker::{PickProblem, PickedFolder};
        let picked = pick_phone_folder_response(PickedFolder::Picked("/p".into()));
        assert_eq!(picked.path.as_deref(), Some("/p"));
        assert_eq!(picked.problem, None);
        assert_eq!(
            pick_phone_folder_response(PickedFolder::Cancelled),
            Default::default()
        );
        for (from, to) in [
            (PickProblem::Denied, PickFolderProblem::Denied),
            (
                PickProblem::UnsupportedProvider,
                PickFolderProblem::UnsupportedProvider,
            ),
            (
                PickProblem::NotAFilesystemPath,
                PickFolderProblem::NotAFilesystemPath,
            ),
            (PickProblem::AccessNotKept, PickFolderProblem::AccessNotKept),
        ] {
            let r = pick_phone_folder_response(PickedFolder::Problem(from));
            assert_eq!((r.path, r.problem), (None, Some(to)));
        }
    }

    /// The restore screen's `pick_directory` gets a path, `None` on cancel,
    /// and a user-facing error (never a URI) for an unusable pick.
    #[test]
    fn phone_pick_as_directory_never_returns_a_problem_as_a_path() {
        use tauri_plugin_folder_picker::{PickProblem, PickedFolder};
        assert_eq!(
            picked_folder_as_directory(PickedFolder::Picked("/p".into())).ok(),
            Some(Some("/p".to_string()))
        );
        assert_eq!(
            picked_folder_as_directory(PickedFolder::Cancelled).ok(),
            Some(None)
        );
        for p in [
            PickProblem::Denied,
            PickProblem::UnsupportedProvider,
            PickProblem::NotAFilesystemPath,
            PickProblem::AccessNotKept,
        ] {
            assert!(matches!(
                picked_folder_as_directory(PickedFolder::Problem(p)),
                Err(TauriError::UserFacing { .. })
            ));
        }
    }

    /// Dropbox credentials for the account-check tests (fake token).
    fn dropbox_creds(account: Option<&str>, email: Option<&str>) -> DropboxCredentials {
        DropboxCredentials {
            app_key: "key".into(),
            refresh_token: "fake".into(),
            dropbox_account_id: account.map(String::from),
            dropbox_account_email: email.map(String::from),
        }
    }

    /// Reconnecting Dropbox with another account is refused (its app folder
    /// does not hold this storage's chunks); the message names both emails.
    #[test]
    fn dropbox_reauth_rejects_different_account() {
        let stored = dropbox_creds(Some("dbid:a"), Some("a@example.com"));
        let other = dropbox_creds(Some("dbid:b"), Some("b@example.com"));
        let err = ensure_same_dropbox_account(&stored, &other).expect_err("different");
        let msg = err.to_string();
        assert!(
            msg.contains("a@example.com") && msg.contains("b@example.com"),
            "{msg}"
        );
    }

    /// Same account, or an id missing on either side (older config), passes.
    #[test]
    fn dropbox_reauth_accepts_same_or_unknown_account() {
        let stored = dropbox_creds(Some("dbid:a"), None);
        assert!(ensure_same_dropbox_account(&stored, &dropbox_creds(Some("dbid:a"), None)).is_ok());
        assert!(ensure_same_dropbox_account(&dropbox_creds(None, None), &stored).is_ok());
        assert!(ensure_same_dropbox_account(&stored, &dropbox_creds(None, None)).is_ok());
    }

    /// A scheduler handle with `id` whose task just waits, plus its two tokens so
    /// a test can see which one was fired.
    fn test_scheduler_handle(
        id: uuid::Uuid,
    ) -> (
        SchedulerHandle,
        tokio_util::sync::CancellationToken,
        tokio_util::sync::CancellationToken,
    ) {
        let (config_tx, _config_rx) = tokio::sync::watch::channel(SchedulerConfig {
            interval: std::time::Duration::from_secs(3600),
            enabled: true,
        });
        let cancel = tokio_util::sync::CancellationToken::new();
        let stop = tokio_util::sync::CancellationToken::new();
        let waiting = stop.clone();
        let join_handle = tokio::spawn(async move { waiting.cancelled().await });
        let handle = SchedulerHandle {
            id,
            config_tx,
            cancel: cancel.clone(),
            stop: stop.clone(),
            join_handle,
        };
        (handle, cancel, stop)
    }

    /// Learning that scheduled backups are not allowed stops the scheduler
    /// gently: the gentle `stop` fires but the hard `cancel` (which would cancel
    /// a scheduled backup in progress) does not. The handle is removed, so the
    /// scheduler counts as stopped. With no scheduler, nothing happens.
    #[tokio::test]
    async fn gentle_stop_never_cancels_a_running_backup() {
        let slot = RwLock::new(None);
        assert!(!stop_scheduler_gently(&slot).await, "no scheduler running");

        let (handle, cancel, stop) = test_scheduler_handle(uuid::Uuid::now_v7());
        *slot.write().await = Some(handle);
        assert!(stop_scheduler_gently(&slot).await);
        assert!(
            stop.is_cancelled(),
            "the loop is asked to stop after the current backup"
        );
        assert!(
            !cancel.is_cancelled(),
            "a scheduled backup in progress must not be cancelled"
        );
        assert!(slot.read().await.is_none());
    }

    /// A scheduler that stopped itself (capability lost) removes only its own
    /// handle: if the user started a new scheduler meanwhile, that one stays.
    #[tokio::test]
    async fn release_scheduler_handle_only_removes_its_own() {
        let (mine, other) = (uuid::Uuid::now_v7(), uuid::Uuid::now_v7());
        let slot = RwLock::new(None);
        assert!(!release_scheduler_handle(&slot, mine).await, "empty slot");

        let (handle, cancel, stop) = test_scheduler_handle(other);
        *slot.write().await = Some(handle);
        assert!(!release_scheduler_handle(&slot, mine).await);
        assert!(slot.read().await.is_some(), "the newer scheduler stays");

        assert!(release_scheduler_handle(&slot, other).await);
        assert!(slot.read().await.is_none());
        // Releasing never fires either token: the loop already ended on its own.
        assert!(!cancel.is_cancelled() && !stop.is_cancelled());
        stop.cancel();
    }

    /// After a successful update install the app restarts itself on macOS and
    /// Linux, where the updater returns and the old process keeps running.
    /// On Windows the updater exits the app and the passive installer
    /// relaunches it, so a second restart from us must not happen.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[test]
    fn restart_after_install_only_where_the_updater_does_not_relaunch() {
        if cfg!(target_os = "windows") {
            assert!(!restart_after_install());
        } else {
            assert!(restart_after_install());
        }
    }

    /// A capabilities response with the given plan URLs (no label).
    fn caps_with_plan(upgrade: Option<&str>, manage: Option<&str>) -> CapabilitiesResponse {
        CapabilitiesResponse {
            capabilities: Capabilities::unlimited(),
            plan: Some(api_types::capabilities::PlanDisplay {
                label: None,
                upgrade_url: upgrade.map(str::to_string),
                manage_url: manage.map(str::to_string),
            }),
        }
    }

    /// The plan page URL comes from the server response, and only http(s) is
    /// ever opened: a `file:` or custom-scheme URL is refused.
    #[test]
    fn plan_page_url_accepts_only_http_urls_from_the_server() {
        let resp = caps_with_plan(Some("https://example.com/up"), Some("file:///etc/passwd"));
        assert_eq!(
            plan_page_url(&resp, PlanPage::Upgrade).as_deref(),
            Some("https://example.com/up")
        );
        assert_eq!(plan_page_url(&resp, PlanPage::Manage), None);

        let resp = caps_with_plan(Some("javascript:alert(1)"), Some("not a url"));
        assert_eq!(plan_page_url(&resp, PlanPage::Upgrade), None);
        assert_eq!(plan_page_url(&resp, PlanPage::Manage), None);
    }

    /// Self-hosted servers send no plan at all: there is nothing to open.
    #[test]
    fn plan_page_url_is_none_without_plan() {
        let resp = CapabilitiesResponse {
            capabilities: api_types::capabilities::Capabilities::unlimited(),
            plan: None,
        };
        assert_eq!(plan_page_url(&resp, PlanPage::Upgrade), None);
        assert_eq!(plan_page_url(&resp, PlanPage::Manage), None);
    }

    /// A response whose capabilities only set a minimum schedule interval.
    fn caps_with_min_interval(secs: Option<u32>) -> CapabilitiesResponse {
        CapabilitiesResponse {
            capabilities: Capabilities {
                min_schedule_interval_secs: secs,
                ..Capabilities::unlimited()
            },
            plan: None,
        }
    }

    /// With a daily minimum, an hourly schedule is refused with the
    /// schedule_interval limit and plan-free wording; daily is accepted.
    #[test]
    fn schedule_interval_refusal_enforces_minimum() {
        let resp = caps_with_min_interval(Some(24 * 3600));
        match schedule_interval_refusal(&resp, 60) {
            Some(TauriError::LimitReached {
                limit,
                message,
                upgrade_url,
            }) => {
                assert_eq!(limit, LimitKind::ScheduleInterval);
                assert_eq!(
                    message,
                    "Your plan runs scheduled backups at most every day."
                );
                // Self-hosted style response: no upgrade page to offer.
                assert_eq!(upgrade_url, None);
            }
            other => panic!("expected LimitReached, got {other:?}"),
        }
        assert!(schedule_interval_refusal(&resp, 24 * 60).is_none());
    }

    /// Without a minimum (self-hosted default) every interval is accepted.
    #[test]
    fn schedule_interval_refusal_allows_any_interval_without_minimum() {
        assert!(schedule_interval_refusal(&caps_with_min_interval(None), 15).is_none());
    }

    /// A saved schedule shorter than the minimum is raised to it at scheduler
    /// start; a long enough one, and the enabled flag, are left alone.
    #[test]
    fn settings_within_capabilities_raises_short_interval() {
        let caps = caps_with_min_interval(Some(7 * 24 * 3600)).capabilities;
        let saved = AutoBackupSettings {
            enabled: true,
            interval_minutes: 15,
        };
        let adjusted = settings_within_capabilities(&saved, &caps);
        assert!(adjusted.enabled);
        assert_eq!(adjusted.interval_minutes, 7 * 24 * 60);

        let long = AutoBackupSettings {
            enabled: true,
            interval_minutes: 14 * 24 * 60,
        };
        assert_eq!(
            settings_within_capabilities(&long, &caps).interval_minutes,
            14 * 24 * 60
        );
    }

    /// Enabling auto-backup without the capability is a LimitReached refusal
    /// with plan-free wording and the server's upgrade URL (if any).
    #[test]
    fn scheduled_backups_refusal_is_plan_free_and_carries_server_url() {
        let err =
            scheduled_backups_not_included(&caps_with_plan(Some("https://example.com/up"), None));
        match err {
            TauriError::LimitReached {
                limit,
                message,
                upgrade_url,
            } => {
                assert_eq!(limit, LimitKind::ScheduledBackups);
                assert_eq!(upgrade_url.as_deref(), Some("https://example.com/up"));
                let lower = message.to_lowercase();
                for word in ["$", "€", "£", "price"] {
                    assert!(!lower.contains(word), "{message} mentions {word}");
                }
            }
            other => panic!("expected LimitReached, got {other:?}"),
        }
    }

    /// Capabilities include scheduled backups: start the scheduler.
    #[test]
    fn auto_backup_starts_when_capabilities_allow_it() {
        assert_eq!(auto_backup_decision(Ok(true)), AutoBackupDecision::Start);
    }

    /// Capabilities definitely exclude scheduled backups (e.g. after a plan change): the saved
    /// setting is turned off so the scheduler does not keep running.
    #[test]
    fn auto_backup_disabled_when_capabilities_forbid_it() {
        assert_eq!(auto_backup_decision(Ok(false)), AutoBackupDecision::Disable);
    }

    /// The check failed (offline, server error). We must not guess: keep the user's
    /// saved setting and simply skip starting the scheduler this time.
    #[test]
    fn auto_backup_setting_kept_when_check_fails() {
        assert_eq!(
            auto_backup_decision(Err(())),
            AutoBackupDecision::KeepWithoutStarting
        );
    }

    // ── Scheduler start gate (the scheduler starts only after the device is known) ──
    //
    // Background: `unlock_encryption` used to start the scheduler straight after
    // decrypting the key, before the device step had run. The device id is cleared on
    // lock and empty at startup, so the start failed, and on a replaced computer a
    // run could slip in before restore-only mode was known. The start now happens
    // after device resolution and goes through `scheduler_start_gate`.

    /// Normal device after unlock + device step: go on to the capabilities check.
    #[test]
    fn scheduler_gate_passes_for_unlocked_resolved_active_device() {
        assert_eq!(
            scheduler_start_gate(false, true, true, true, false),
            SchedulerStartGate::CheckCapabilities
        );
    }

    /// Straight after unlock (or while the desktop device step is pending) no device
    /// is cached yet: never start.
    #[test]
    fn scheduler_gate_refuses_while_device_step_pending() {
        assert_eq!(
            scheduler_start_gate(false, true, true, false, false),
            SchedulerStartGate::DeviceNotResolved
        );
    }

    /// A replaced computer is restore-only: never start, even with auto-backup on.
    #[test]
    fn scheduler_gate_refuses_restore_only_computer() {
        assert_eq!(
            scheduler_start_gate(false, true, true, true, true),
            SchedulerStartGate::RestoreOnly
        );
    }

    /// Locked or signed out in the meantime: no key, no scheduler.
    #[test]
    fn scheduler_gate_refuses_when_not_unlocked() {
        assert_eq!(
            scheduler_start_gate(false, true, false, true, false),
            SchedulerStartGate::NotUnlocked
        );
    }

    /// Auto-backup turned off in settings wins over everything else, so the
    /// capabilities are not even checked.
    #[test]
    fn scheduler_gate_refuses_when_auto_backup_off() {
        for unlocked in [false, true] {
            for resolved in [false, true] {
                for restore_only in [false, true] {
                    assert_eq!(
                        scheduler_start_gate(false, false, unlocked, resolved, restore_only),
                        SchedulerStartGate::AutoBackupOff
                    );
                }
            }
        }
    }

    /// Exhaustive: only one combination of the five inputs may lead to a start,
    /// and it is never on a phone.
    #[test]
    fn scheduler_gate_has_exactly_one_passing_combination() {
        let mut passing = Vec::new();
        for on_phone in [false, true] {
            for enabled in [false, true] {
                for unlocked in [false, true] {
                    for resolved in [false, true] {
                        for restore_only in [false, true] {
                            if scheduler_start_gate(
                                on_phone,
                                enabled,
                                unlocked,
                                resolved,
                                restore_only,
                            ) == SchedulerStartGate::CheckCapabilities
                            {
                                passing.push((on_phone, enabled, unlocked, resolved, restore_only));
                            }
                        }
                    }
                }
            }
        }
        assert_eq!(passing, vec![(false, true, true, true, false)]);
    }

    /// MOB-DEV-1: on a phone the gate says "never", whatever the saved
    /// setting, the key, the device or restore-only say. Even with auto-backup
    /// switched on and everything in place, nothing starts.
    #[test]
    fn scheduler_gate_is_never_on_phones() {
        for enabled in [false, true] {
            for unlocked in [false, true] {
                for resolved in [false, true] {
                    for restore_only in [false, true] {
                        assert_eq!(
                            scheduler_start_gate(true, enabled, unlocked, resolved, restore_only),
                            SchedulerStartGate::NotOnPhones
                        );
                    }
                }
            }
        }
    }

    /// The direct start path (turning automatic backups on, or any other caller
    /// of `start_scheduler_internal`) refuses on a phone with a readable
    /// message, and is a no-op check on the desktop.
    #[test]
    fn scheduler_start_is_refused_on_phones_with_a_message() {
        assert!(ensure_scheduler_allowed_here(false).is_ok());
        let err = ensure_scheduler_allowed_here(true).expect_err("refused on a phone");
        assert!(err.to_string().contains(NO_SCHEDULER_ON_PHONES_MESSAGE));
    }

    /// This test binary runs on the desktop host, where `ON_PHONE` must be off:
    /// the desktop gate keeps its old behaviour.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[test]
    fn host_build_is_not_a_phone() {
        const { assert!(!ON_PHONE) };
    }

    /// The device step decides the gate's inputs: only `Proceed` gives a resolved,
    /// active device; `Retired` resolves the device but is restore-only; the pending
    /// steps leave the device unresolved, so the scheduler cannot start.
    #[test]
    fn device_steps_map_to_the_scheduler_gate() {
        let gate_for = |step: &DeviceStep| match session_device_for_step(step) {
            Some((_, restore_only)) => scheduler_start_gate(false, true, true, true, restore_only),
            None => scheduler_start_gate(false, true, true, false, false),
        };
        assert_eq!(
            gate_for(&DeviceStep::Proceed {
                device: device_row(false),
            }),
            SchedulerStartGate::CheckCapabilities
        );
        assert_eq!(
            gate_for(&DeviceStep::Retired {
                device: device_row(true),
                replaced_by: None,
            }),
            SchedulerStartGate::RestoreOnly
        );
        for pending in [
            DeviceStep::RegisterNew,
            DeviceStep::ChooseNewOrReplace {
                replaceable: vec![],
            },
            DeviceStep::MustReplace {
                replaceable: vec![],
            },
        ] {
            assert_eq!(gate_for(&pending), SchedulerStartGate::DeviceNotResolved);
        }
    }

    use api_types::encryption::RecoveryKeyMode;

    /// D8: after Lock / Sign out the DEK, derived keys, device id and any pending
    /// recovery key are gone from memory, and running backups and restores have
    /// been told to stop.
    #[tokio::test]
    async fn forgetting_session_clears_caches_and_cancels_jobs() {
        let dek = Dek::generate().expect("dek");
        let derived = DerivedKeys::derive(&dek).expect("derived keys");
        let dek_cache = RwLock::new(Some(dek));
        let derived_keys_cache = RwLock::new(Some(derived));
        let device_id_cache = RwLock::new(Some(uuid::Uuid::now_v7()));
        // A replaced computer's session: restore-only must not leak into the next one.
        let restore_only = std::sync::atomic::AtomicBool::new(true);
        let pending_recovery = tokio::sync::Mutex::new(Some(pending(RecoveryKeyMode::Create)));
        let active_backups = ActiveJobs::new();
        let active_restores = ActiveJobs::new();
        let backup_token = CancellationToken::new();
        let restore_token = CancellationToken::new();
        let _b = active_backups.register(uuid::Uuid::now_v7(), backup_token.clone());
        let _r = active_restores.register(uuid::Uuid::now_v7(), restore_token.clone());

        let dek_owner = RwLock::new(Some(uuid::Uuid::now_v7()));
        UnlockedSession {
            dek_cache: &dek_cache,
            derived_keys_cache: &derived_keys_cache,
            dek_owner: &dek_owner,
            device_id_cache: &device_id_cache,
            restore_only: &restore_only,
            pending_recovery: &pending_recovery,
            active_backups: &active_backups,
            active_restores: &active_restores,
        }
        .forget()
        .await;

        assert!(dek_cache.read().await.is_none(), "DEK must be dropped");
        assert!(derived_keys_cache.read().await.is_none());
        assert!(
            dek_owner.read().await.is_none(),
            "key owner cleared with the key"
        );
        assert!(device_id_cache.read().await.is_none());
        assert!(
            !restore_only.load(std::sync::atomic::Ordering::SeqCst),
            "restore-only mode is cleared on Lock / Sign out"
        );
        assert!(pending_recovery.lock().await.is_none());
        assert!(backup_token.is_cancelled(), "running backup told to stop");
        assert!(restore_token.is_cancelled(), "running restore told to stop");
    }

    /// UX-FILES-01: starting a second restore while one runs is refused with a
    /// Conflict carrying a plain message, instead of two restores racing on the
    /// same destination files. The first restore stays registered (cancellable).
    #[test]
    fn second_restore_is_refused_while_one_runs() {
        let restores = ActiveJobs::new();
        let first_cancel = CancellationToken::new();
        let _first = register_single_restore(&restores, uuid::Uuid::now_v7(), &first_cancel)
            .expect("first restore starts");

        let second =
            register_single_restore(&restores, uuid::Uuid::now_v7(), &CancellationToken::new());
        match second {
            Err(TauriError::Conflict { message }) => {
                assert_eq!(message, RESTORE_ALREADY_RUNNING)
            }
            other => panic!("expected Conflict, got {other:?}"),
        }
        assert_eq!(
            restores.subject_ids().len(),
            1,
            "only the first is registered"
        );
        assert!(
            !first_cancel.is_cancelled(),
            "the running restore is untouched"
        );
    }

    /// A pending key as `begin_recovery_key` would create it.
    fn pending(mode: RecoveryKeyMode) -> PendingRecoveryKey {
        PendingRecoveryKey {
            secret: cloudless_core::applications::user::application::new_recovery_secret()
                .expect("secret"),
            mode,
        }
    }

    /// Confirming when nothing is pending (app restarted, or cancelled) is a
    /// validation error, so the command never reaches the store call.
    #[test]
    fn confirm_without_pending_key_is_validation_error() {
        let result = check_pending_recovery(None, "CLRK-AAAA");
        assert!(matches!(result, Err(TauriError::Validation { .. })));
    }

    /// A wrong retyped key is a validation error: the command stops before storing.
    #[test]
    fn confirm_with_wrong_key_is_validation_error() {
        let entry = pending(RecoveryKeyMode::Create);
        let other = pending(RecoveryKeyMode::Create);
        let result = check_pending_recovery(Some(&entry), &other.secret.to_display_string());
        assert!(matches!(result, Err(TauriError::Validation { .. })));
    }

    /// The right key passes and hands back the pending entry (with its mode) to be
    /// stored.
    #[test]
    fn confirm_with_right_key_returns_entry() {
        let entry = pending(RecoveryKeyMode::Replace);
        let typed = entry.secret.to_display_string();
        let result = check_pending_recovery(Some(&entry), &typed);
        assert!(matches!(result, Ok(e) if e.mode == RecoveryKeyMode::Replace));
    }

    /// UI recovery-key modes map onto the matching core store modes. Create must map
    /// to CreateOnly so it can never overwrite an existing key.
    #[test]
    fn recovery_store_mode_mapping() {
        use api_types::encryption::RecoveryKeyMode;
        use cloudless_core::applications::user::application::RecoveryKeyStoreMode;
        assert_eq!(
            store_mode_for(RecoveryKeyMode::Create),
            RecoveryKeyStoreMode::CreateOnly
        );
        assert_eq!(
            store_mode_for(RecoveryKeyMode::Replace),
            RecoveryKeyStoreMode::Replace
        );
    }

    /// Builds a device row for this machine, retired or not, for the DEV-1 tests.
    /// Built from JSON because this crate has no direct `chrono` dependency.
    fn device_row(retired: bool) -> GetLocalDeviceByPhysicalIdResponse {
        let when = "2026-12-01T10:00:00Z";
        serde_json::from_value(serde_json::json!({
            "id": uuid::Uuid::now_v7(),
            "physical_device_id": "uid",
            "display_name": "Old",
            "platform": "macos",
            "created_at": when,
            "retired_at": retired.then_some(when),
            "replaced_by_device_id": retired.then(uuid::Uuid::now_v7),
        }))
        .expect("valid device JSON")
    }

    /// DEV-1: an active machine is cached and can back up; a replaced one is cached
    /// (so its own backups can be browsed and restored) but restore-only; the
    /// "choose" steps leave the session alone until the user decides.
    #[test]
    fn session_device_for_each_device_step() {
        let active = device_row(false);
        assert_eq!(
            session_device_for_step(&DeviceStep::Proceed {
                device: active.clone()
            }),
            Some((active.id, false))
        );
        let retired = device_row(true);
        assert_eq!(
            session_device_for_step(&DeviceStep::Retired {
                device: retired.clone(),
                replaced_by: None
            }),
            Some((retired.id, true))
        );
        assert_eq!(session_device_for_step(&DeviceStep::RegisterNew), None);
        assert_eq!(
            session_device_for_step(&DeviceStep::MustReplace {
                replaceable: vec![]
            }),
            None
        );
        assert_eq!(
            session_device_for_step(&DeviceStep::ChooseNewOrReplace {
                replaceable: vec![]
            }),
            None
        );
    }

    /// DEV-1: in restore-only mode every backup path is refused with the same
    /// "this computer was replaced" text the server uses, shown to the user as-is.
    #[test]
    fn restore_only_refuses_backups_with_the_replaced_message() {
        let flag = std::sync::atomic::AtomicBool::new(false);
        assert!(ensure_can_back_up(&flag).is_ok());
        flag.store(true, std::sync::atomic::Ordering::SeqCst);
        match ensure_can_back_up(&flag) {
            Err(TauriError::UserFacing { message }) => {
                assert_eq!(message, RETIRED_DEVICE_MESSAGE)
            }
            other => panic!("expected a user-facing refusal, got {other:?}"),
        }
    }

    // ── get_plan_limits (read-only limits for desktop and phones) ──────────

    /// A capabilities port that answers with a fixed result and counts calls.
    /// The crate has no `async_trait` dependency, so the trait method is
    /// written out the way the macro expands it (a boxed `Send` future).
    struct FixedCapabilities {
        answer: fn() -> cloudless_core::ports::api::ApiResult<CapabilitiesResponse>,
        calls: std::sync::atomic::AtomicUsize,
    }

    impl cloudless_core::ports::api::capabilities_api_port::CapabilitiesApiPort for FixedCapabilities {
        fn get_capabilities<'a, 'b>(
            &'a self,
        ) -> std::pin::Pin<
            Box<
                dyn std::future::Future<
                        Output = cloudless_core::ports::api::ApiResult<CapabilitiesResponse>,
                    > + Send
                    + 'b,
            >,
        >
        where
            'a: 'b,
            Self: 'b,
        {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let answer = (self.answer)();
            Box::pin(async move { answer })
        }
    }

    /// Account with every limit set and scheduled backups NOT allowed: the
    /// case where `get_capabilities` would stop the scheduler.
    fn limited_response() -> cloudless_core::ports::api::ApiResult<CapabilitiesResponse> {
        Ok(CapabilitiesResponse {
            capabilities: Capabilities {
                max_devices: Some(1),
                max_backup_configs: Some(2),
                scheduled_backups: false,
                min_schedule_interval_secs: Some(86_400),
                history_days: Some(7),
                replace_cooldown_days: Some(30),
            },
            plan: Some(api_types::capabilities::PlanDisplay {
                label: Some("Basic".into()),
                upgrade_url: Some("https://example.com/upgrade".into()),
                manage_url: None,
            }),
        })
    }

    /// The limits come back unchanged from one call to the capabilities port,
    /// even when scheduled backups are not allowed. Plan display data is not
    /// part of the answer.
    #[tokio::test]
    async fn plan_limits_returns_the_capabilities_from_one_port_call() {
        let api = FixedCapabilities {
            answer: limited_response,
            calls: Default::default(),
        };
        let limits = read_plan_limits(&api).await.expect("limits");
        let expected = limited_response().expect("fixture").capabilities;
        assert_eq!(limits, expected);
        assert_eq!(api.calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    /// Reading limits never touches the scheduler: with scheduled backups not
    /// allowed, a running scheduler's handle stays in place and neither of its
    /// tokens fires (whereas `get_capabilities` would stop it gently).
    #[tokio::test]
    async fn plan_limits_leaves_a_running_scheduler_alone() {
        let slot = RwLock::new(None);
        let (handle, cancel, stop) = test_scheduler_handle(uuid::Uuid::now_v7());
        *slot.write().await = Some(handle);

        let api = FixedCapabilities {
            answer: limited_response,
            calls: Default::default(),
        };
        let limits = read_plan_limits(&api).await.expect("limits");
        assert!(!limits.scheduled_backups);

        assert!(slot.read().await.is_some(), "scheduler handle still there");
        assert!(!stop.is_cancelled(), "scheduler not asked to stop");
        assert!(!cancel.is_cancelled(), "scheduler not cancelled");
        // Let the test scheduler task end.
        let taken = slot.write().await.take();
        if let Some(h) = taken {
            h.stop.cancel();
        }
    }

    /// The command body only calls `read_plan_limits`: it takes no
    /// `AppHandle` (needed to change the auto-backup store or emit scheduler
    /// events) and never names the scheduler. Guards against someone later
    /// copying the side effect of `get_capabilities` into it.
    #[test]
    fn plan_limits_command_has_no_scheduler_side_effect() {
        let src = include_str!("commands.rs");
        let start = src
            .find("pub async fn get_plan_limits(")
            .expect("get_plan_limits exists");
        let body = &src[start..];
        let end = body.find("\n}\n").expect("end of get_plan_limits");
        let body = &body[..end];
        for forbidden in [
            "AppHandle",
            "scheduler",
            "auto_backup",
            "on_scheduled_backups",
        ] {
            assert!(
                !body.contains(forbidden),
                "get_plan_limits must stay read-only, found `{forbidden}`"
            );
        }
        assert!(body.contains("read_plan_limits("));
    }

    /// Errors keep the usual user-facing mapping: an expired session is
    /// "unauthorized" and an unreachable server is flagged as a network
    /// error, so the UI shows its standard texts instead of raw details.
    #[tokio::test]
    async fn plan_limits_errors_are_mapped_for_the_ui() {
        let unauthorized = FixedCapabilities {
            answer: || {
                Err(cloudless_core::ports::api::ApiClientError::Api(
                    api_types::error::ApiError::Unauthorized,
                ))
            },
            calls: Default::default(),
        };
        match read_plan_limits(&unauthorized).await {
            Err(TauriError::Unauthorized { .. }) => {}
            other => panic!("expected unauthorized, got {other:?}"),
        }

        let offline = FixedCapabilities {
            answer: || {
                // A request that fails before any I/O still yields a
                // `reqwest::Error`, which is how transport failures arrive.
                let err = match reqwest::Client::new().get("not a url").build() {
                    Err(e) => e,
                    Ok(_) => unreachable!("an invalid URL never builds"),
                };
                Err(cloudless_core::ports::api::ApiClientError::Transport(err))
            },
            calls: Default::default(),
        };
        let err = read_plan_limits(&offline).await.expect_err("offline");
        let wire = serde_json::to_value(&err).expect("serialise");
        assert_eq!(wire["network"], serde_json::json!(true), "{wire}");
    }

    // ── Phone device resolution (MOB-DEV-1) ───────────────────
    //
    // `resolve_phone_device_step` is the phone's store handling around the core
    // resolver (`resolve_device_step`, tested in cloudless_core). The resolver is
    // scripted here, so these tests check what is looked up and what is saved.

    use crate::account_state::test_support::FakeStore;
    use crate::account_state::{save_phone_device_id, stored_phone_device_id, KeyValueStore};

    /// A device row of `platform`, active or replaced.
    fn phone_row(platform: &str, retired: bool) -> GetLocalDeviceByPhysicalIdResponse {
        let mut device = device_row(retired);
        device.platform = platform.to_string();
        device.physical_device_id = "phone-id".to_string();
        device
    }

    /// A failed lookup (network or server) is returned as the error: no step,
    /// so nothing can be registered or adopted, and the store is not touched.
    #[tokio::test]
    async fn phone_lookup_error_is_returned_and_store_is_unchanged() {
        let store = FakeStore::default();
        let user = uuid::Uuid::now_v7();
        store.set("physical_device_id", serde_json::json!("legacy-id"));

        let result = resolve_phone_device_step(&store, user, |id| async move {
            assert_eq!(id.as_deref(), Some("legacy-id"));
            Err::<DeviceStep, _>(TauriError::from("network down"))
        })
        .await;

        assert!(result.is_err());
        assert_eq!(stored_phone_device_id(&store, user), None);
        assert_eq!(
            store.get("physical_device_id"),
            Some(serde_json::json!("legacy-id"))
        );
    }

    /// Nothing saved for this account: the resolver is asked with no id, so it
    /// can only return a step that asks the user, and nothing is saved.
    #[tokio::test]
    async fn phone_without_saved_id_asks_the_user_and_saves_nothing() {
        let store = FakeStore::default();
        let user = uuid::Uuid::now_v7();
        // Another account's id must not be looked up for this one.
        save_phone_device_id(&store, uuid::Uuid::now_v7(), "someone-else").expect("save");

        let step = resolve_phone_device_step(&store, user, |id| async move {
            assert_eq!(id, None, "no id for this account: nothing to look up");
            Ok(DeviceStep::RegisterNew)
        })
        .await
        .expect("step");

        assert_eq!(step, DeviceStep::RegisterNew);
        assert_eq!(stored_phone_device_id(&store, user), None);
    }

    /// The account's own saved id is the one looked up; a known active phone
    /// proceeds and the store stays as it was.
    #[tokio::test]
    async fn phone_with_saved_id_looks_it_up() {
        let store = FakeStore::default();
        let user = uuid::Uuid::now_v7();
        save_phone_device_id(&store, user, "phone-id").expect("save");
        let device = phone_row("android", false);

        let step = resolve_phone_device_step(&store, user, |id| {
            let device = device.clone();
            async move {
                assert_eq!(id.as_deref(), Some("phone-id"));
                Ok(DeviceStep::Proceed { device })
            }
        })
        .await
        .expect("step");

        assert!(matches!(step, DeviceStep::Proceed { .. }));
        assert_eq!(
            stored_phone_device_id(&store, user).as_deref(),
            Some("phone-id")
        );
    }

    /// A legacy id the server knows for this account, even replaced, becomes the
    /// account's id. The step is `Retired`, which the session maps to
    /// restore-only before the scheduler gate or the recovery export run.
    #[tokio::test]
    async fn phone_legacy_id_known_and_retired_is_adopted_and_restore_only() {
        let store = FakeStore::default();
        let user = uuid::Uuid::now_v7();
        store.set("physical_device_id", serde_json::json!("phone-id"));
        let device = phone_row("ios", true);

        let step = resolve_phone_device_step(&store, user, |_| {
            let device = device.clone();
            async move {
                Ok(DeviceStep::Retired {
                    device,
                    replaced_by: None,
                })
            }
        })
        .await
        .expect("step");

        assert_eq!(
            stored_phone_device_id(&store, user).as_deref(),
            Some("phone-id")
        );
        assert_eq!(store.get("physical_device_id"), None);
        assert_eq!(
            session_device_for_step(&step).map(|(_, restore_only)| restore_only),
            Some(true)
        );
    }

    /// A legacy id the server doesn't know for this account is not adopted and
    /// stays where it was (it may belong to another account on this phone).
    #[tokio::test]
    async fn phone_legacy_id_unknown_to_this_account_is_not_adopted() {
        let store = FakeStore::default();
        let user = uuid::Uuid::now_v7();
        store.set("physical_device_id", serde_json::json!("legacy-id"));

        let step =
            resolve_phone_device_step(&store, user, |_| async move { Ok(DeviceStep::RegisterNew) })
                .await
                .expect("step");

        assert_eq!(step, DeviceStep::RegisterNew);
        assert_eq!(stored_phone_device_id(&store, user), None);
        assert_eq!(
            store.get("physical_device_id"),
            Some(serde_json::json!("legacy-id"))
        );
    }

    /// "This is my existing phone" accepts an active device of this platform
    /// only: another platform and a replaced device get a readable refusal.
    #[test]
    fn existing_phone_pick_checks_platform_and_retired() {
        assert!(check_existing_phone_pick(&phone_row("android", false), "android").is_ok());

        let other = check_existing_phone_pick(&phone_row("macos", false), "android")
            .expect_err("another platform");
        assert!(other.to_string().contains(PICK_OTHER_PLATFORM_MESSAGE));

        let retired = check_existing_phone_pick(&phone_row("android", true), "android")
            .expect_err("replaced device");
        assert!(retired.to_string().contains(PICK_RETIRED_MESSAGE));
    }
}
