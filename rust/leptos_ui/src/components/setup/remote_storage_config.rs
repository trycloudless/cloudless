use crate::components::common::tauri_invoke;
use crate::components::common::tauri_invoke_no_args;
use crate::components::storage::connection_probe::ConnectionProbeResult;
use crate::components::storage::error_message::storage_error_message;
use crate::components::storage::google_drive_consent::{
    ConnectFailure, GoogleDriveConsentHint, PermissionNeededNotice, PermissionRetry,
    connect_failure,
};
use crate::components::storage::oauth_waiting::OAuthWaitingView;
use crate::components::storage::sftp_storage_form::{
    CreateRemoteStorageResponse as SftpCreateRemoteStorageResponse, SftpStorageForm,
};
use crate::state::*;
use api_types::remote_storage::ConnectionProbeReport;
use leptos::prelude::*;
use serde::{Deserialize, Serialize};
use shared_ui::display::ErrorAlert;
use uuid::Uuid;
use wasm_bindgen::JsCast;
use wasm_bindgen::closure::Closure;
use wasm_bindgen_futures::spawn_local;

#[derive(Debug, Clone, Serialize)]
struct AddRemoteStorageRequest {
    pub storage_name: String,
    pub s3_access_key: String,
    pub s3_secret: String,
    pub s3_region: String,
    pub s3_bucket: String,
}

#[derive(Debug, Clone, Serialize)]
struct AddLocalStorageRequest {
    pub storage_name: String,
    pub root_path: String,
}

#[derive(Debug, Clone, Serialize)]
struct TestLocalConnectionRequest {
    pub root_path: String,
}

#[derive(Debug, Clone, Deserialize)]
struct CreateRemoteStorageResponse {
    pub id: Uuid,
}

#[derive(Debug, Clone, Serialize)]
struct TestS3ConnectionRequest {
    pub s3_access_key: String,
    pub s3_secret: String,
    pub s3_region: String,
    pub s3_bucket: String,
}

/// Storage providers offered in setup: (key, button label).
const PROVIDERS: &[(&str, &str)] = &[
    ("s3", "Amazon S3"),
    ("gdrive", "Google Drive"),
    ("onedrive", "OneDrive"),
    ("dropbox", "Dropbox (preview)"),
    ("sftp", "SFTP Server"),
    ("local", "External Folder"),
];

/// Tauri command that connects Google Drive; only its "permission not granted"
/// answer gets the retry notice (ONB-1).
const ADD_GOOGLE_DRIVE_COMMAND: &str = "add_google_drive_storage";

/// Who the user signs in with in the browser, and what is connected, for the
/// providers that use a browser OAuth flow; `None` for the others.
fn oauth_provider_names(provider: &str) -> Option<(&'static str, &'static str)> {
    match provider {
        "gdrive" => Some(("Google", "Google Drive")),
        "onedrive" => Some(("Microsoft", "OneDrive")),
        "dropbox" => Some(("Dropbox", "Dropbox")),
        _ => None,
    }
}

/// Name shown in "Connected: ..." for a storage created in this step: the
/// name the user typed, or the provider's name when it was left empty.
pub(crate) fn connected_storage_label(typed_name: &str, provider_label: &str) -> String {
    let name = typed_name.trim();
    if name.is_empty() {
        provider_label.to_string()
    } else {
        name.to_string()
    }
}

/// Text of the "already connected" view when the user returns to this step.
pub(crate) fn connected_storage_text(name: Option<&str>) -> String {
    format!("Connected: {}", name.unwrap_or("your storage"))
}

/// Records the storage created in this step in the session, so Back → Continue
/// reuses it instead of creating a second one (UX-SETUP-04).
pub(crate) fn record_connected_storage(
    set_session: WriteSignal<SessionInfo>,
    id: Uuid,
    label: String,
) {
    set_session.update(|s| {
        s.storage_id = Some(id);
        s.storage_display_name = Some(label);
        // SETUP-01: the dashboard's "not set up" banner reads this.
        s.storage_configured = true;
    });
}

/// Region the S3 form starts with.
pub(crate) const DEFAULT_S3_REGION: &str = "us-east-1";

/// Provider name shown for an S3 storage left unnamed.
pub(crate) const S3_PROVIDER_LABEL: &str = "Amazon S3";

/// What the S3 form collects. The secret only passes through to the Tauri
/// command, which stores it encrypted; it is never logged.
#[derive(Clone)]
pub(crate) struct S3Fields {
    pub storage_name: String,
    pub access_key: String,
    pub secret: String,
    pub region: String,
    pub bucket: String,
}

/// Runs the write/read/delete test against the bucket (UX-SETUP-03). `Err` is
/// the message to show when the test couldn't run at all.
pub(crate) async fn probe_s3(fields: &S3Fields) -> Result<ConnectionProbeReport, String> {
    let req = TestS3ConnectionRequest {
        s3_access_key: fields.access_key.clone(),
        s3_secret: fields.secret.clone(),
        s3_region: fields.region.clone(),
        s3_bucket: fields.bucket.clone(),
    };
    tauri_invoke::<_, ConnectionProbeReport>("test_s3_connection", "request", req)
        .await
        .map_err(|e| storage_error_message(&e))
}

/// Saves the S3 storage and records it in the session as this setup's storage
/// (see [`record_connected_storage`]). `Err` is the message to show. Shared by
/// the desktop step and the phone storage screen.
pub(crate) async fn add_s3_storage(
    fields: S3Fields,
    set_session: WriteSignal<SessionInfo>,
) -> Result<(), String> {
    let label = connected_storage_label(&fields.storage_name, S3_PROVIDER_LABEL);
    let id = save_s3_storage(fields).await?;
    record_connected_storage(set_session, id, label);
    Ok(())
}

/// Saves a new S3 storage (`add_remote_storage`) and returns its id, without
/// recording it as this setup's storage. `Err` is the message to show. Used
/// by [`add_s3_storage`] and by the phone Settings → Storage screen, which
/// adds storage outside setup.
pub(crate) async fn save_s3_storage(fields: S3Fields) -> Result<Uuid, String> {
    let req = AddRemoteStorageRequest {
        storage_name: fields.storage_name,
        s3_access_key: fields.access_key,
        s3_secret: fields.secret,
        s3_region: fields.region,
        s3_bucket: fields.bucket,
    };
    tauri_invoke::<_, CreateRemoteStorageResponse>("add_remote_storage", "request", req)
        .await
        .map(|resp| resp.id)
        .map_err(|e| e.ui_message("Couldn't save this storage"))
}

#[component]
pub fn RemoteStorageConfig() -> impl IntoView {
    let (_, set_phase) = use_context::<PhaseSignal>().unwrap();
    let (session, set_session) = use_context::<SessionSignal>().unwrap();
    let is_unlocked = use_context::<IsUnlockedSignal>().unwrap();

    // Provider selector: "s3", "gdrive", "onedrive", "sftp", or "local"
    let (provider, set_provider) = signal("s3".to_string());

    // S3 fields
    let (storage_name, set_storage_name) = signal(String::new());
    let (access_key, set_access_key) = signal(String::new());
    let (secret, set_secret) = signal(String::new());
    let (region, set_region) = signal(DEFAULT_S3_REGION.to_string());
    let (bucket, set_bucket) = signal(String::new());
    let (show_secret, set_show_secret) = signal(false);

    // Google Drive fields
    let (gdrive_name, set_gdrive_name) = signal(String::new());
    // Browser OAuth handoff state (Google Drive and OneDrive, UX-SETUP-05).
    let (oauth_awaiting, set_oauth_awaiting) = signal(false);
    let (oauth_timed_out, set_oauth_timed_out) = signal(false);
    // Bumped on every start and on cancel; a result from an older attempt is
    // ignored, so a cancelled flow's late "cancelled" error never shows.
    let oauth_attempt = RwSignal::new(0u32);
    // Set when Google answered without the Drive permission (ONB-1): shows the
    // retry notice instead of the red error, with the name to try again with.
    let gdrive_permission = RwSignal::new(Option::<PermissionRetry<String>>::None);

    // "Use different storage" on the connected view shows the provider forms.
    let use_different = RwSignal::new(false);
    let show_connected = move || !use_different.get() && session.with(|s| s.storage_id.is_some());

    // Microsoft OneDrive fields
    let (onedrive_name, set_onedrive_name) = signal(String::new());

    // Dropbox fields (preview)
    let (dropbox_name, set_dropbox_name) = signal(String::new());

    // Local filesystem fields
    let (local_name, set_local_name) = signal(String::new());
    let (local_path, set_local_path) = signal(String::new());

    // Shared state
    let (error, set_error) = signal(Option::<String>::None);
    let (loading, set_loading) = signal(false);
    let (test_status, set_test_status) = signal(Option::<Result<String, String>>::None);
    // Step-by-step result of the S3 write/read/delete test (UX-SETUP-03).
    let (s3_probe, set_s3_probe) = signal(Option::<Result<ConnectionProbeReport, String>>::None);
    let (testing, set_testing) = signal(false);

    let test_s3_connection = move |_: leptos::ev::MouseEvent| {
        set_testing.set(true);
        set_s3_probe.set(None);

        let fields = S3Fields {
            storage_name: String::new(),
            access_key: access_key.get_untracked(),
            secret: secret.get_untracked(),
            region: region.get_untracked(),
            bucket: bucket.get_untracked(),
        };
        spawn_local(async move {
            let _ = set_s3_probe.try_set(Some(probe_s3(&fields).await));
            let _ = set_testing.try_set(false);
        });
    };

    let test_local_connection = move |_: leptos::ev::MouseEvent| {
        set_testing.set(true);
        set_test_status.set(None);

        spawn_local(async move {
            let req = TestLocalConnectionRequest {
                root_path: local_path.get_untracked(),
            };

            match tauri_invoke::<_, bool>("test_local_connection", "request", req).await {
                Ok(_) => {
                    let _ = set_test_status.try_set(Some(Ok("local".to_string())));
                }
                Err(e) => {
                    let _ = set_test_status.try_set(Some(Err(storage_error_message(&e))));
                }
            }
            let _ = set_testing.try_set(false);
        });
    };

    let browse_local_path = move |_: leptos::ev::MouseEvent| {
        spawn_local(async move {
            match tauri_invoke::<_, Option<String>>("pick_directory", "", ()).await {
                Ok(Some(path)) => set_local_path.set(path),
                Ok(None) => {}
                Err(e) => {
                    let _ =
                        set_error.try_set(Some(e.ui_message("Couldn't open the folder picker")));
                }
            }
        });
    };

    let on_submit_s3 = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        set_loading.set(true);
        set_error.set(None);

        let fields = S3Fields {
            storage_name: storage_name.get_untracked(),
            access_key: access_key.get_untracked(),
            secret: secret.get_untracked(),
            region: region.get_untracked(),
            bucket: bucket.get_untracked(),
        };
        spawn_local(async move {
            match add_s3_storage(fields, set_session).await {
                Ok(()) => set_phase.set(AppPhase::Setup(SetupStep::BackupConfig)),
                Err(message) => {
                    let _ = set_error.try_set(Some(message));
                    let _ = set_loading.try_set(false);
                }
            }
        });
    };

    // Starts the waiting view for a new browser attempt and returns its number.
    // After 10s with no answer the view switches to "still waiting".
    let begin_oauth_wait = move || -> u32 {
        set_loading.set(true);
        set_error.set(None);
        gdrive_permission.set(None);
        set_oauth_awaiting.set(true);
        set_oauth_timed_out.set(false);
        oauth_attempt.update(|n| *n = n.wrapping_add(1));
        let attempt = oauth_attempt.get_untracked();
        if let Some(window) = web_sys::window() {
            let cb = Closure::once(move || {
                if oauth_attempt.try_get_untracked() == Some(attempt)
                    && oauth_awaiting.try_get_untracked().unwrap_or(false)
                {
                    let _ = set_oauth_timed_out.try_set(true);
                }
            });
            if let Err(e) = window.set_timeout_with_callback_and_timeout_and_arguments_0(
                cb.as_ref().unchecked_ref(),
                10_000,
            ) {
                leptos::logging::warn!("Couldn't schedule the still-waiting notice: {e:?}");
            }
            cb.forget();
        }
        attempt
    };

    // Runs one browser OAuth connect command (`add_google_drive_storage` /
    // `add_onedrive_storage`) and finishes the step when it succeeds.
    let run_oauth_connect = move |command: &'static str,
                                  name: String,
                                  fallback: &'static str,
                                  context: &'static str| {
        let attempt = begin_oauth_wait();
        spawn_local(async move {
            let result = tauri_invoke::<_, CreateRemoteStorageResponse>(
                command,
                "storage_name",
                name.clone(),
            )
            .await;
            // Cancelled or replaced by a newer attempt: that one owns the view.
            if oauth_attempt.try_get_untracked() != Some(attempt) {
                return;
            }
            match result {
                Ok(resp) => {
                    record_connected_storage(
                        set_session,
                        resp.id,
                        connected_storage_label(&name, fallback),
                    );
                    let _ = set_oauth_awaiting.try_set(false);
                    set_phase.set(AppPhase::Setup(SetupStep::BackupConfig));
                    return;
                }
                // Drive box left unticked: calm notice with "Try again" (same name).
                Err(e) if command == ADD_GOOGLE_DRIVE_COMMAND => {
                    match connect_failure(&e, context, name) {
                        ConnectFailure::PermissionNeeded(retry) => {
                            let _ = gdrive_permission.try_set(Some(retry));
                        }
                        ConnectFailure::Alert(text) => {
                            let _ = set_error.try_set(Some(text));
                        }
                    }
                }
                Err(e) => {
                    let _ = set_error.try_set(Some(e.ui_message(context)));
                }
            }
            let _ = set_oauth_awaiting.try_set(false);
            let _ = set_loading.try_set(false);
        });
    };

    let on_submit_gdrive = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        run_oauth_connect(
            ADD_GOOGLE_DRIVE_COMMAND,
            gdrive_name.get_untracked(),
            "Google Drive",
            "Couldn't connect Google Drive",
        );
    };

    // "Try again" on the permission notice: restarts the Google flow right away
    // with the name of the failed attempt. `loading` is the one-attempt guard:
    // begin_oauth_wait sets it before anything else, so a second click is ignored.
    let retry_gdrive = Callback::new(move |_: ()| {
        if loading.get_untracked() {
            return;
        }
        if let Some(retry) = gdrive_permission.get_untracked() {
            run_oauth_connect(
                ADD_GOOGLE_DRIVE_COMMAND,
                retry.input,
                "Google Drive",
                "Couldn't connect Google Drive",
            );
        }
    });
    let dismiss_gdrive_permission = Callback::new(move |_: ()| gdrive_permission.set(None));

    let on_submit_onedrive = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        run_oauth_connect(
            "add_onedrive_storage",
            onedrive_name.get_untracked(),
            "OneDrive",
            "Couldn't connect OneDrive",
        );
    };

    let on_submit_dropbox = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        run_oauth_connect(
            "add_dropbox_storage",
            dropbox_name.get_untracked(),
            "Dropbox",
            "Couldn't connect Dropbox",
        );
    };

    // Reopens the same authorization page; the running flow keeps waiting.
    let reopen_oauth = Callback::new(move |_: ()| {
        let _ = set_oauth_timed_out.try_set(false);
        set_error.set(None);
        spawn_local(async move {
            if let Err(e) = tauri_invoke_no_args::<()>("reopen_oauth_url").await {
                let _ = set_error.try_set(Some(e.ui_message("Couldn't open the browser")));
            }
        });
    });

    // Stops waiting and returns to the provider form. The backend wait is
    // cancelled too, so its listener doesn't linger for 5 minutes.
    let cancel_oauth = Callback::new(move |_: ()| {
        oauth_attempt.update(|n| *n = n.wrapping_add(1));
        gdrive_permission.set(None);
        let _ = set_oauth_awaiting.try_set(false);
        let _ = set_oauth_timed_out.try_set(false);
        set_loading.set(false);
        set_error.set(None);
        spawn_local(async move {
            if let Err(e) = tauri_invoke_no_args::<bool>("cancel_oauth").await {
                show_error_toast(e.ui_message("Couldn't stop waiting for the browser"));
            }
        });
    });

    let on_submit_local = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        set_loading.set(true);
        set_error.set(None);

        spawn_local(async move {
            let req = AddLocalStorageRequest {
                storage_name: local_name.get_untracked(),
                root_path: local_path.get_untracked(),
            };

            match tauri_invoke::<_, CreateRemoteStorageResponse>(
                "add_local_storage",
                "request",
                req,
            )
            .await
            {
                Ok(resp) => {
                    record_connected_storage(
                        set_session,
                        resp.id,
                        connected_storage_label(&local_name.get_untracked(), "External folder"),
                    );
                    set_phase.set(AppPhase::Setup(SetupStep::BackupConfig));
                    return;
                }
                Err(e) => {
                    let _ = set_error.try_set(Some(e.ui_message("Couldn't save this storage")));
                }
            }
            let _ = set_loading.try_set(false);
        });
    };

    let input_class = "w-full bg-input border border-border rounded-xl px-4 py-3 text-text-primary focus:outline-none focus:border-primary focus-visible:ring-2 focus-visible:ring-primary transition-all";
    let label_class = "block text-sm font-medium text-text-secondary mb-1";
    let helper_class = "text-xs text-text-secondary mt-1 mb-3";

    let active_class = "py-2.5 px-2 rounded-xl bg-primary-tint text-primary-light font-medium text-sm border border-primary-glow transition-all";
    let inactive_class = "py-2.5 px-2 rounded-xl text-text-secondary text-sm border border-border hover:border-primary-glow transition-all";

    let on_skip = move |_: leptos::ev::MouseEvent| {
        is_unlocked.set(true);
        set_phase.set(AppPhase::Main(MainView::Dashboard));
    };

    let continue_with_connected = move |_: leptos::ev::MouseEvent| {
        set_phase.set(AppPhase::Setup(SetupStep::BackupConfig));
    };

    view! {
        <div>
            <h2 class="text-2xl md:text-3xl font-display font-bold gradient-text mb-2">"Choose backup storage"</h2>
            <p class="text-text-secondary mb-6 text-sm md:text-base">"Pick where encrypted backups will be stored"</p>

            // Coming back to this step after connecting: reuse that storage
            // instead of creating a second one (UX-SETUP-04).
            {move || show_connected().then(|| view! {
                <div class="mb-6 rounded-xl border border-border bg-input px-4 py-4" data-testid="connected-storage">
                    <p class="text-sm font-medium text-text-primary">
                        {move || session.with(|s| connected_storage_text(s.storage_display_name.as_deref()))}
                    </p>
                    <div class="flex flex-col sm:flex-row gap-2 mt-4">
                        <button
                            type="button"
                            class="flex-1 btn-gradient text-white py-2.5 rounded-xl font-semibold"
                            on:click=continue_with_connected
                        >
                            "Continue"
                        </button>
                        <button
                            type="button"
                            class="flex-1 py-2.5 rounded-xl text-sm font-medium border border-border text-text-secondary hover:bg-bg transition-all"
                            on:click=move |_| use_different.set(true)
                        >
                            "Use different storage"
                        </button>
                    </div>
                </div>
            })}

            <div class:hidden=show_connected>
            // Provider selector: one choice out of five (A11Y-04 / A11Y-06).
            <div class="mb-6">
                <p class=label_class id="storage-provider-label">"Storage provider"</p>
                <div class="grid grid-cols-3 sm:grid-cols-5 gap-2 mt-2" role="radiogroup" aria-labelledby="storage-provider-label">
                    {PROVIDERS.iter().map(|&(key, label)| view! {
                        <button
                            type="button"
                            role="radio"
                            aria-checked=move || (provider.get() == key).to_string()
                            class=move || if provider.get() == key { active_class } else { inactive_class }
                            disabled=move || oauth_awaiting.get()
                            on:click=move |_| { set_provider.set(key.to_string()); set_error.set(None); gdrive_permission.set(None); set_test_status.set(None); set_s3_probe.set(None); }
                        >
                            {label}
                        </button>
                    }).collect_view()}
                </div>
            </div>

            // ── AWS S3 form ───────────────────────────────────────────
            {move || (provider.get() == "s3").then(|| view! {
                <form on:submit=on_submit_s3>
                    <div class="mb-4">
                        <label class=label_class for="s3-storage-name">"Storage Name"</label>
                        <input type="text" id="s3-storage-name" aria-label="S3 Storage Name" class=input_class placeholder="My Backup Storage"
                            on:input=move |ev| set_storage_name.set(event_target_value(&ev)) required />
                    </div>

                    <div class="grid grid-cols-1 md:grid-cols-2 gap-4 mb-4">
                        <div>
                            <label class=label_class for="s3-access-key">"Access Key"</label>
                            <input type="text" id="s3-access-key" aria-label="S3 Access Key" class=input_class placeholder="AKIA..."
                                on:input=move |ev| set_access_key.set(event_target_value(&ev)) required />
                            <p class=helper_class>"Used only to authenticate writes to your bucket."</p>
                        </div>
                        <div>
                            <label class=label_class for="s3-secret-key">"Secret Key"</label>
                            <div class="relative">
                                <input
                                    type=move || if show_secret.get() { "text" } else { "password" }
                                    id="s3-secret-key" aria-label="S3 Secret Key" class=input_class placeholder="••••••••"
                                    on:input=move |ev| set_secret.set(event_target_value(&ev)) required />
                                <button
                                    type="button"
                                    aria-label=move || if show_secret.get() { "Hide secret key" } else { "Show secret key" }
                                    class="absolute right-3 top-1/2 -translate-y-1/2 text-text-secondary hover:text-text-primary transition-colors"
                                    aria-pressed=move || show_secret.get().to_string()
                                    on:click=move |_| set_show_secret.set(!show_secret.get_untracked())
                                >
                                    {move || if show_secret.get() {
                                        view! {
                                            <svg class="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                                                <path d="M17.94 17.94A10.07 10.07 0 0112 20c-7 0-11-8-11-8a18.45 18.45 0 015.06-5.94M9.9 4.24A9.12 9.12 0 0112 4c7 0 11 8 11 8a18.5 18.5 0 01-2.16 3.19m-6.72-1.07a3 3 0 11-4.24-4.24"/>
                                                <line x1="1" y1="1" x2="23" y2="23"/>
                                            </svg>
                                        }.into_any()
                                    } else {
                                        view! {
                                            <svg class="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                                                <path d="M1 12s4-8 11-8 11 8 11 8-4 8-11 8-11-8-11-8z"/>
                                                <circle cx="12" cy="12" r="3"/>
                                            </svg>
                                        }.into_any()
                                    }}
                                </button>
                            </div>
                            <p class=helper_class>"Stored encrypted on this device."</p>
                        </div>
                    </div>

                    <div class="grid grid-cols-1 md:grid-cols-2 gap-4 mb-4">
                        <div>
                            <label class=label_class for="s3-region">"Region"</label>
                            <input type="text" id="s3-region" aria-label="S3 Region" class=input_class
                                prop:value=move || region.try_get().unwrap_or_default()
                                on:input=move |ev| set_region.set(event_target_value(&ev)) required />
                            <p class=helper_class>"Must match the bucket's region."</p>
                        </div>
                        <div>
                            <label class=label_class for="s3-bucket">"Bucket"</label>
                            <input type="text" id="s3-bucket" aria-label="S3 Bucket" class=input_class placeholder="my-backup-bucket"
                                on:input=move |ev| set_bucket.set(event_target_value(&ev)) required />
                            <p class=helper_class>"CloudLess will only write inside this bucket."</p>
                        </div>
                    </div>

                    <p class="text-xs text-text-secondary mb-4">
                        "CloudLess only uses the bucket you configure here."
                    </p>

                    // Test Connection
                    <div class="mb-4">
                        <button
                            type="button"
                            class="text-sm font-medium text-accent hover:text-accent-light transition-colors disabled:opacity-50 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent"
                            on:click=test_s3_connection
                            disabled=move || testing.try_get().unwrap_or(false)
                        >
                            {move || if testing.try_get().unwrap_or(false) { "Testing..." } else { "Test Connection" }}
                        </button>
                        {move || testing.try_get().unwrap_or(false).then(|| view! {
                            <p class="mt-2 text-xs text-text-secondary" role="status">"Testing the connection..."</p>
                        })}
                        {move || s3_probe.try_get().flatten().map(|r| match r {
                            Ok(report) => view! { <ConnectionProbeResult report=report /> }.into_any(),
                            Err(e) => view! {
                                <ErrorAlert message=e class="mt-2 mb-0" />
                            }.into_any(),
                        })}
                    </div>

                    {move || error.try_get().flatten().map(|e| view! {
                        <ErrorAlert message=e />
                    })}

                    <button
                        type="submit"
                        class="w-full btn-gradient text-white py-3 rounded-xl font-semibold text-lg shadow-lg shadow-primary-tint hover:shadow-xl hover:shadow-primary-glow hover:-translate-y-0.5 active:translate-y-0 transition-all disabled:opacity-50 disabled:cursor-not-allowed disabled:transform-none"
                        disabled=move || loading.try_get().unwrap_or(false)
                    >
                        {move || if loading.try_get().unwrap_or(false) { "Saving..." } else { "Continue" }}
                    </button>
                </form>
            })}

            // ── Google Drive form / OAuth handoff overlay ────────────
            // Waiting for the browser (Google Drive or OneDrive).
            {move || oauth_awaiting.get().then(|| oauth_provider_names(&provider.get())).flatten().map(|(company, service)| view! {
                <OAuthWaitingView
                    company=company
                    service=service
                    timed_out=oauth_timed_out
                    error=error
                    on_reopen=reopen_oauth
                    on_cancel=cancel_oauth
                />
            })}

            {move || (provider.get() == "gdrive" && !oauth_awaiting.get()).then(|| {
                    // Normal Google Drive form
                    view! {
                        <form on:submit=on_submit_gdrive>
                            <div class="mb-4">
                                <label class=label_class for="gdrive-storage-name">"Storage Name"</label>
                                // prop:value keeps the typed name after the browser
                                // round trip re-mounts this form (no retyping).
                                <input type="text" id="gdrive-storage-name" aria-label="Google Drive Storage Name" class=input_class placeholder="My Google Drive"
                                    prop:value=move || gdrive_name.try_get().unwrap_or_default()
                                    on:input=move |ev| set_gdrive_name.set(event_target_value(&ev)) required />
                            </div>

                            <GoogleDriveConsentHint button="Connect" class="text-text-secondary text-sm mb-5" />

                            {move || gdrive_permission.try_get().flatten().map(|retry| view! {
                                <div class="mb-4">
                                    <PermissionNeededNotice
                                        message=retry.message
                                        busy=loading
                                        on_retry=retry_gdrive
                                        on_dismiss=dismiss_gdrive_permission
                                    />
                                </div>
                            })}

                            {move || error.try_get().flatten().map(|e| view! {
                                <ErrorAlert message=e />
                            })}

                            <button
                                type="submit"
                                class="w-full btn-gradient text-white py-3 rounded-xl font-semibold text-lg shadow-lg shadow-primary-tint hover:shadow-xl hover:shadow-primary-glow hover:-translate-y-0.5 active:translate-y-0 transition-all disabled:opacity-50 disabled:cursor-not-allowed disabled:transform-none"
                                disabled=move || loading.try_get().unwrap_or(false)
                            >
                                "Connect Google Drive"
                            </button>
                        </form>
                    }.into_any()
            })}

            // ── Microsoft OneDrive form ─────────────────────────────
            {move || (provider.get() == "onedrive" && !oauth_awaiting.get()).then(|| view! {
                <form on:submit=on_submit_onedrive>
                    <div class="mb-4">
                        <label class=label_class for="onedrive-storage-name">"Storage Name"</label>
                        <input type="text" id="onedrive-storage-name" aria-label="OneDrive Storage Name" class=input_class placeholder="My OneDrive"
                            on:input=move |ev| set_onedrive_name.set(event_target_value(&ev)) required />
                    </div>

                    <p class="text-text-secondary text-sm mb-5">
                        "Clicking Connect will open Microsoft's consent screen in your browser. "
                        "CloudLess only requests access to its own OneDrive app folder."
                    </p>

                    {move || error.try_get().flatten().map(|e| view! {
                        <ErrorAlert message=e />
                    })}

                    <button
                        type="submit"
                        class="w-full btn-gradient text-white py-3 rounded-xl font-semibold text-lg shadow-lg shadow-primary-tint hover:shadow-xl hover:shadow-primary-glow hover:-translate-y-0.5 active:translate-y-0 transition-all disabled:opacity-50 disabled:cursor-not-allowed disabled:transform-none"
                        disabled=move || loading.try_get().unwrap_or(false)
                    >
                        {move || if loading.try_get().unwrap_or(false) { "Connecting..." } else { "Connect OneDrive" }}
                    </button>
                </form>
            })}

            // ── Dropbox form (preview) ─────────────────────────────
            {move || (provider.get() == "dropbox" && !oauth_awaiting.get()).then(|| view! {
                <form on:submit=on_submit_dropbox>
                    <div class="mb-4">
                        <label class=label_class for="dropbox-storage-name">"Storage Name"</label>
                        <input type="text" id="dropbox-storage-name" aria-label="Dropbox Storage Name" class=input_class placeholder="My Dropbox"
                            on:input=move |ev| set_dropbox_name.set(event_target_value(&ev)) required />
                    </div>

                    <p class="text-text-secondary text-sm mb-2">
                        "Clicking Connect will open Dropbox's consent screen in your browser. "
                        "CloudLess only requests access to its own app folder in your Dropbox Apps folder."
                    </p>
                    <p class="text-text-secondary text-sm mb-5">
                        "Dropbox support is a preview."
                    </p>

                    {move || error.try_get().flatten().map(|e| view! {
                        <ErrorAlert message=e />
                    })}

                    <button
                        type="submit"
                        class="w-full btn-gradient text-white py-3 rounded-xl font-semibold text-lg shadow-lg shadow-primary-tint hover:shadow-xl hover:shadow-primary-glow hover:-translate-y-0.5 active:translate-y-0 transition-all disabled:opacity-50 disabled:cursor-not-allowed disabled:transform-none"
                        disabled=move || loading.try_get().unwrap_or(false)
                    >
                        {move || if loading.try_get().unwrap_or(false) { "Connecting..." } else { "Connect Dropbox" }}
                    </button>
                </form>
            })}

            // ── SFTP form ────────────────────────────────────────────
            {move || (provider.get() == "sftp").then(|| view! {
                <SftpStorageForm
                    id_prefix="sftp"
                    submit_label="Continue"
                    loading_label="Saving..."
                    on_success=Callback::new(move |resp: SftpCreateRemoteStorageResponse| {
                        record_connected_storage(set_session, resp.id, "SFTP server".to_string());
                        set_phase.set(AppPhase::Setup(SetupStep::BackupConfig));
                    })
                />
            })}

            // ── Local Filesystem form ─────────────────────────────────
            {move || (provider.get() == "local").then(|| view! {
                <form on:submit=on_submit_local>
                    <div class="mb-4">
                        <label class=label_class for="local-storage-name">"Storage Name"</label>
                        <input type="text" id="local-storage-name" aria-label="Local Storage Name" class=input_class placeholder="My USB Drive"
                            on:input=move |ev| set_local_name.set(event_target_value(&ev)) required />
                    </div>

                    <div class="mb-4">
                        <label class=label_class for="local-root-path">"Storage Directory"</label>
                        <div class="flex gap-2">
                            <input type="text" id="local-root-path" aria-label="Local Storage Path" class=input_class placeholder="/Volumes/Backup"
                                prop:value=move || local_path.try_get().unwrap_or_default()
                                on:input=move |ev| set_local_path.set(event_target_value(&ev)) required />
                            <button
                                type="button"
                                class="flex-shrink-0 px-4 py-3 bg-primary-tint border border-primary-glow rounded-xl text-primary-light font-medium text-sm hover:bg-primary-tint/80 transition-all"
                                on:click=browse_local_path
                            >
                                "Browse"
                            </button>
                        </div>
                    </div>

                    <p class="text-text-secondary text-sm mb-4">
                        "Choose a folder on an external drive, NAS mount, or separate disk. "
                        "Using the same disk as your source files provides no protection against hardware failure."
                    </p>
                    <p class="text-xs text-text-secondary mb-4">
                        "CloudLess only writes inside the folder you configure here."
                    </p>

                    // Test Connection
                    <div class="mb-4">
                        <button
                            type="button"
                            class="text-sm font-medium text-accent hover:text-accent-light transition-colors disabled:opacity-50 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent"
                            on:click=test_local_connection
                            disabled=move || testing.try_get().unwrap_or(false)
                        >
                            {move || if testing.try_get().unwrap_or(false) { "Testing..." } else { "Test Connection" }}
                        </button>
                        {move || test_status.try_get().flatten().map(|r| match r {
                            Ok(_) => view! {
                                <div class="mt-2 space-y-1" role="status">
                                    <p class="text-xs text-success">"✓ Connection verified"</p>
                                    <p class="text-xs text-success">"✓ Path accessible"</p>
                                    <p class="text-xs text-success">"✓ Write access confirmed"</p>
                                </div>
                            }.into_any(),
                            Err(e) => view! {
                                <ErrorAlert message=e class="mt-2 mb-0" />
                            }.into_any(),
                        })}
                    </div>

                    {move || error.try_get().flatten().map(|e| view! {
                        <ErrorAlert message=e />
                    })}

                    <button
                        type="submit"
                        class="w-full btn-gradient text-white py-3 rounded-xl font-semibold text-lg shadow-lg shadow-primary-tint hover:shadow-xl hover:shadow-primary-glow hover:-translate-y-0.5 active:translate-y-0 transition-all disabled:opacity-50 disabled:cursor-not-allowed disabled:transform-none"
                        disabled=move || loading.try_get().unwrap_or(false)
                    >
                        {move || if loading.try_get().unwrap_or(false) { "Saving..." } else { "Continue" }}
                    </button>
                </form>
            })}

            </div>

            <div class="mt-4 text-center">
                <button
                    type="button"
                    class="text-sm text-text-secondary hover:text-text-primary transition-colors"
                    on:click=on_skip
                >
                    "Skip for now"
                </button>
            </div>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// "Connected: ..." uses the typed name, or the provider when none was typed
    /// (SFTP and an empty field), so the user can recognise what they connected.
    #[test]
    fn connected_label_prefers_typed_name() {
        assert_eq!(
            connected_storage_label("  Home NAS ", "SFTP server"),
            "Home NAS"
        );
        assert_eq!(connected_storage_label("   ", "Amazon S3"), "Amazon S3");
        assert_eq!(
            connected_storage_text(Some("Home NAS")),
            "Connected: Home NAS"
        );
        assert_eq!(connected_storage_text(None), "Connected: your storage");
    }

    /// Only Google Drive, OneDrive and Dropbox use the browser waiting view.
    #[test]
    fn only_browser_providers_wait_for_oauth() {
        assert_eq!(
            oauth_provider_names("gdrive"),
            Some(("Google", "Google Drive"))
        );
        assert_eq!(
            oauth_provider_names("onedrive"),
            Some(("Microsoft", "OneDrive"))
        );
        assert_eq!(
            oauth_provider_names("dropbox"),
            Some(("Dropbox", "Dropbox"))
        );
        // Dropbox is offered in setup and labelled as a preview.
        assert!(PROVIDERS.contains(&("dropbox", "Dropbox (preview)")));
        assert_eq!(oauth_provider_names("s3"), None);
        assert_eq!(oauth_provider_names("sftp"), None);
        // Every provider in the selector has a unique key.
        let mut keys: Vec<&str> = PROVIDERS.iter().map(|(k, _)| *k).collect();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), PROVIDERS.len());
    }
}
