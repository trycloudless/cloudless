//! Settings → Storage: the account's storage list with add, test, reconnect
//! and key-rotation actions. Moved out of `settings_view.rs` unchanged so the
//! phone Storage screen can share its logic.

use super::*;

// ── Storage Section ────────────────────────────────────────────────

#[component]
pub(super) fn StorageSection() -> impl IntoView {
    let (storages, set_storages) = signal(Vec::<RemoteStorageSummary>::new());
    let (loading, set_loading) = signal(true);
    let (show_form, set_show_form) = signal(false);
    let (form_error, set_form_error) = signal(Option::<String>::None);
    let (form_loading, set_form_loading) = signal(false);
    let (test_status, set_test_status) = signal(Option::<Result<String, String>>::None);
    // Step-by-step result of the S3 write/read/delete test (UX-SETUP-03). Kept
    // apart from `test_status`, which the local-folder test still uses.
    let (s3_probe, set_s3_probe) = signal(Option::<Result<ConnectionProbeReport, String>>::None);
    let (testing, set_testing) = signal(false);

    let (provider, set_provider) = signal("s3".to_string());

    // S3 form fields
    let (storage_name, set_storage_name) = signal(String::new());
    let (access_key, set_access_key) = signal(String::new());
    let (secret, set_secret) = signal(String::new());
    let (region, set_region) = signal("us-east-1".to_string());
    let (bucket, set_bucket) = signal(String::new());

    // Google Drive form fields
    let (gdrive_name, set_gdrive_name) = signal(String::new());
    // Google answered without the Drive permission (ONB-1): retry notice with
    // the name of that attempt, instead of the red form error.
    let gdrive_permission = RwSignal::new(Option::<PermissionRetry<String>>::None);
    let (onedrive_name, set_onedrive_name) = signal(String::new());
    let (dropbox_name, set_dropbox_name) = signal(String::new());

    // Local filesystem form fields
    let (local_name, set_local_name) = signal(String::new());
    let (local_path, set_local_path) = signal(String::new());

    // Why the storage list failed to load; shown with Retry instead of "No remote
    // storages registered yet".
    let (load_error, set_load_error) = signal(Option::<String>::None);

    let refresh_storages = move || {
        spawn_local(async move {
            let _ = set_loading.try_set(true);
            match tauri_invoke_no_args::<ListRemoteStoragesResponse>("list_remote_storages").await {
                Ok(resp) => {
                    let _ = set_storages.try_set(resp.list);
                    let _ = set_load_error.try_set(None);
                }
                Err(e) => {
                    leptos::logging::warn!("Settings: failed to load storages: {}", e);
                    let _ = set_load_error.try_set(Some(format!(
                        "Couldn't load your storage locations. {}",
                        e.user_message()
                    )));
                }
            }
            let _ = set_loading.try_set(false);
        });
    };

    refresh_storages();

    let on_add_s3 = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        set_form_loading.set(true);
        set_form_error.set(None);

        spawn_local(async move {
            let req = AddRemoteStorageRequest {
                storage_name: storage_name.get_untracked(),
                s3_access_key: access_key.get_untracked(),
                s3_secret: secret.get_untracked(),
                s3_region: region.get_untracked(),
                s3_bucket: bucket.get_untracked(),
            };

            match tauri_invoke::<_, CreateRemoteStorageResponse>(
                "add_remote_storage",
                "request",
                req,
            )
            .await
            {
                Ok(_) => {
                    let _ = set_show_form.try_set(false);
                    let _ = set_storage_name.try_set(String::new());
                    let _ = set_access_key.try_set(String::new());
                    let _ = set_secret.try_set(String::new());
                    let _ = set_region.try_set("us-east-1".to_string());
                    let _ = set_bucket.try_set(String::new());
                    // Shows LoadError with Retry if the refresh fails (UX-FAIL-01).
                    refresh_storages();
                }
                Err(e) => {
                    let _ = set_form_error.try_set(Some(e.user_message().to_string()));
                }
            }
            let _ = set_form_loading.try_set(false);
        });
    };

    // Runs one Google Drive connect with `name`. `form_loading` is the
    // one-attempt guard: set before the command starts, cleared when it ends, so
    // a double click (on Connect or Try again) can't start a second flow.
    let start_gdrive_add = move |name: String| {
        if form_loading.get_untracked() {
            return;
        }
        set_form_loading.set(true);
        set_form_error.set(None);
        gdrive_permission.set(None);

        spawn_local(async move {
            match tauri_invoke::<_, CreateRemoteStorageResponse>(
                "add_google_drive_storage",
                "storage_name",
                name.clone(),
            )
            .await
            {
                Ok(_) => {
                    let _ = set_show_form.try_set(false);
                    let _ = set_gdrive_name.try_set(String::new());
                    // Shows LoadError with Retry if the refresh fails (UX-FAIL-01).
                    refresh_storages();
                }
                Err(e) => match connect_failure(&e, "", name) {
                    ConnectFailure::PermissionNeeded(retry) => {
                        let _ = gdrive_permission.try_set(Some(retry));
                    }
                    ConnectFailure::Alert(text) => {
                        let _ = set_form_error.try_set(Some(text));
                    }
                },
            }
            let _ = set_form_loading.try_set(false);
        });
    };

    let on_add_gdrive = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        start_gdrive_add(gdrive_name.get_untracked());
    };

    // "Try again" on the permission notice: same name, no form reset.
    let retry_gdrive = Callback::new(move |_: ()| {
        if let Some(retry) = gdrive_permission.get_untracked() {
            start_gdrive_add(retry.input);
        }
    });
    let dismiss_gdrive_permission = Callback::new(move |_: ()| gdrive_permission.set(None));

    // Connects a browser-OAuth storage (OneDrive, Dropbox) through its Tauri
    // command and clears that form's name field on success.
    let start_oauth_add =
        move |command: &'static str, name: String, clear_name: WriteSignal<String>| {
            set_form_loading.set(true);
            set_form_error.set(None);

            spawn_local(async move {
                match tauri_invoke::<_, CreateRemoteStorageResponse>(command, "storage_name", name)
                    .await
                {
                    Ok(_) => {
                        let _ = set_show_form.try_set(false);
                        let _ = clear_name.try_set(String::new());
                        // Shows LoadError with Retry if the refresh fails (UX-FAIL-01).
                        refresh_storages();
                    }
                    Err(e) => {
                        let _ = set_form_error.try_set(Some(e.user_message().to_string()));
                    }
                }
                let _ = set_form_loading.try_set(false);
            });
        };

    let on_add_onedrive = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        start_oauth_add(
            "add_onedrive_storage",
            onedrive_name.get_untracked(),
            set_onedrive_name,
        );
    };

    let on_add_dropbox = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        start_oauth_add(
            "add_dropbox_storage",
            dropbox_name.get_untracked(),
            set_dropbox_name,
        );
    };

    let browse_local_path = move |_| {
        spawn_local(async move {
            match tauri_invoke_no_args::<Option<String>>("pick_directory").await {
                Ok(Some(path)) => {
                    let _ = set_local_path.try_set(path);
                }
                // The user closed the picker without choosing.
                Ok(None) => {}
                Err(e) => {
                    let _ = set_form_error.try_set(Some(format!(
                        "Couldn't open the folder picker. {}",
                        e.user_message()
                    )));
                }
            }
        });
    };

    let test_s3_connection = move |_: leptos::ev::MouseEvent| {
        set_testing.set(true);
        set_s3_probe.set(None);

        spawn_local(async move {
            let req = TestS3ConnectionRequest {
                s3_access_key: access_key.get_untracked(),
                s3_secret: secret.get_untracked(),
                s3_region: region.get_untracked(),
                s3_bucket: bucket.get_untracked(),
            };

            match tauri_invoke::<_, ConnectionProbeReport>("test_s3_connection", "request", req)
                .await
            {
                Ok(report) => {
                    let _ = set_s3_probe.try_set(Some(Ok(report)));
                }
                Err(e) => {
                    let _ = set_s3_probe.try_set(Some(Err(
                        crate::components::storage::error_message::storage_error_message(&e),
                    )));
                }
            }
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
                    let _ = set_test_status.try_set(Some(Err(
                        crate::components::storage::error_message::storage_error_message(&e),
                    )));
                }
            }
            let _ = set_testing.try_set(false);
        });
    };

    let on_submit_local = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        set_form_loading.set(true);
        set_form_error.set(None);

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
                Ok(_) => {
                    let _ = set_show_form.try_set(false);
                    let _ = set_local_name.try_set(String::new());
                    let _ = set_local_path.try_set(String::new());
                    // Shows LoadError with Retry if the refresh fails (UX-FAIL-01).
                    refresh_storages();
                }
                Err(e) => {
                    let _ = set_form_error.try_set(Some(e.user_message().to_string()));
                }
            }
            let _ = set_form_loading.try_set(false);
        });
    };

    let input_class = "w-full bg-input border border-border rounded-xl px-4 py-2.5 text-text-primary text-sm focus:outline-none focus:border-primary focus-visible:ring-2 focus-visible:ring-primary transition-all";
    let label_class = "block text-sm font-medium text-text-secondary mb-1.5";

    view! {
        <div class="glass bg-elevation-2 border border-elevation-2-border shadow-elevation-2 rounded-2xl p-6">
            <div class="flex items-center justify-between mb-4">
                <div class="flex items-center gap-3">
                    <div class="w-10 h-10 rounded-xl bg-primary-tint flex items-center justify-center">
                        <svg class="w-5 h-5 text-primary" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                            <ellipse cx="12" cy="5" rx="9" ry="3"/>
                            <path d="M3 5v14c0 1.66 4.03 3 9 3s9-1.34 9-3V5"/>
                            <path d="M3 12c0 1.66 4.03 3 9 3s9-1.34 9-3"/>
                        </svg>
                    </div>
                    <h3 class="text-lg font-semibold">"Remote Storages"</h3>
                </div>
                <button
                    class="text-sm font-medium text-primary-light hover:text-primary transition-colors"
                    on:click=move |_| {
                        set_show_form.update(|v| *v = !*v);
                        gdrive_permission.set(None);
                    }
                >
                    {move || if show_form.get() { "Cancel" } else { "+ Add Storage" }}
                </button>
            </div>

            // Add storage form
            {move || show_form.get().then(|| {
                let current_provider = provider.get();
                view! {
                    <div class="mb-6 p-4 bg-bg/50 border border-border rounded-xl space-y-3">
                        // Provider selector
                        <div>
                            <label class=label_class>"Choose backup storage"</label>
                            <p class="text-xs text-text-secondary mb-2">"Pick where encrypted backups will be stored."</p>
                            <div class="flex gap-2">
                                <button
                                    type="button"
                                    class=move || if provider.get() == "s3" {
                                        "flex-1 py-2 px-3 rounded-lg bg-primary-tint text-primary-light font-medium text-sm border border-primary-glow transition-all"
                                    } else {
                                        "flex-1 py-2 px-3 rounded-lg text-text-secondary text-sm border border-border hover:border-primary-glow transition-all"
                                    }
                                    on:click=move |_| {
                                        set_provider.set("s3".to_string());
                                        set_form_error.set(None);
                                        gdrive_permission.set(None);
                                        set_test_status.set(None);
                                        set_s3_probe.set(None);
                                    }
                                >
                                    "Amazon S3"
                                </button>
                                <button
                                    type="button"
                                    class=move || if provider.get() == "gdrive" {
                                        "flex-1 py-2 px-3 rounded-lg bg-primary-tint text-primary-light font-medium text-sm border border-primary-glow transition-all"
                                    } else {
                                        "flex-1 py-2 px-3 rounded-lg text-text-secondary text-sm border border-border hover:border-primary-glow transition-all"
                                    }
                                    on:click=move |_| {
                                        set_provider.set("gdrive".to_string());
                                        set_form_error.set(None);
                                        gdrive_permission.set(None);
                                        set_test_status.set(None);
                                    }
                                >
                                    "Google Drive"
                                </button>
                                <button
                                    type="button"
                                    class=move || if provider.get() == "onedrive" {
                                        "flex-1 py-2 px-3 rounded-lg bg-primary-tint text-primary-light font-medium text-sm border border-primary-glow transition-all"
                                    } else {
                                        "flex-1 py-2 px-3 rounded-lg text-text-secondary text-sm border border-border hover:border-primary-glow transition-all"
                                    }
                                    on:click=move |_| {
                                        set_provider.set("onedrive".to_string());
                                        set_form_error.set(None);
                                        gdrive_permission.set(None);
                                        set_test_status.set(None);
                                    }
                                >
                                    "OneDrive"
                                </button>
                                <button
                                    type="button"
                                    class=move || if provider.get() == "dropbox" {
                                        "flex-1 py-2 px-3 rounded-lg bg-primary-tint text-primary-light font-medium text-sm border border-primary-glow transition-all"
                                    } else {
                                        "flex-1 py-2 px-3 rounded-lg text-text-secondary text-sm border border-border hover:border-primary-glow transition-all"
                                    }
                                    on:click=move |_| {
                                        set_provider.set("dropbox".to_string());
                                        set_form_error.set(None);
                                        gdrive_permission.set(None);
                                        set_test_status.set(None);
                                    }
                                >
                                    "Dropbox (preview)"
                                </button>
                                <button
                                    type="button"
                                    class=move || if provider.get() == "sftp" {
                                        "flex-1 py-2 px-3 rounded-lg bg-primary-tint text-primary-light font-medium text-sm border border-primary-glow transition-all"
                                    } else {
                                        "flex-1 py-2 px-3 rounded-lg text-text-secondary text-sm border border-border hover:border-primary-glow transition-all"
                                    }
                                    on:click=move |_| {
                                        set_provider.set("sftp".to_string());
                                        set_form_error.set(None);
                                        gdrive_permission.set(None);
                                        set_test_status.set(None);
                                    }
                                >
                                    "SFTP Server"
                                </button>
                                <button
                                    type="button"
                                    class=move || if provider.get() == "local" {
                                        "flex-1 py-2 px-3 rounded-lg bg-primary-tint text-primary-light font-medium text-sm border border-primary-glow transition-all"
                                    } else {
                                        "flex-1 py-2 px-3 rounded-lg text-text-secondary text-sm border border-border hover:border-primary-glow transition-all"
                                    }
                                    on:click=move |_| {
                                        set_provider.set("local".to_string());
                                        set_form_error.set(None);
                                        gdrive_permission.set(None);
                                        set_test_status.set(None);
                                    }
                                >
                                    "External Folder"
                                </button>
                            </div>
                        </div>

                        // S3 form
                        {(current_provider == "s3").then(|| view! {
                            <form on:submit=on_add_s3 class="space-y-3">
                                <div>
                                    <label class=label_class for="settings-s3-name">"Storage Name"</label>
                                    <input type="text" id="settings-s3-name" class=input_class placeholder="My S3 Bucket"
                                        prop:value=move || storage_name.get()
                                        on:input=move |ev| set_storage_name.set(event_target_value(&ev)) required />
                                </div>
                                <div class="grid grid-cols-1 md:grid-cols-2 gap-3">
                                    <div>
                                        <label class=label_class for="settings-s3-access-key">"Access Key"</label>
                                        <input type="text" id="settings-s3-access-key" class=input_class placeholder="AKIA..."
                                            prop:value=move || access_key.get()
                                            on:input=move |ev| set_access_key.set(event_target_value(&ev)) required />
                                        <p class="text-xs text-text-secondary mt-1">"Used only to authenticate writes to your bucket."</p>
                                    </div>
                                    <div>
                                        <label class=label_class for="settings-s3-secret">"Secret Key"</label>
                                        <input type="password" id="settings-s3-secret" class=input_class placeholder="secret"
                                            prop:value=move || secret.get()
                                            on:input=move |ev| set_secret.set(event_target_value(&ev)) required />
                                        <p class="text-xs text-text-secondary mt-1">"Stored encrypted on this device."</p>
                                    </div>
                                </div>
                                <div class="grid grid-cols-1 md:grid-cols-2 gap-3">
                                    <div>
                                        <label class=label_class for="settings-s3-region">"Region"</label>
                                        <input type="text" id="settings-s3-region" class=input_class
                                            prop:value=move || region.try_get().unwrap_or_default()
                                            on:input=move |ev| set_region.set(event_target_value(&ev)) required />
                                        <p class="text-xs text-text-secondary mt-1">"Must match the bucket's region."</p>
                                    </div>
                                    <div>
                                        <label class=label_class for="settings-s3-bucket">"Bucket"</label>
                                        <input type="text" id="settings-s3-bucket" class=input_class placeholder="my-bucket"
                                            prop:value=move || bucket.get()
                                            on:input=move |ev| set_bucket.set(event_target_value(&ev)) required />
                                        <p class="text-xs text-text-secondary mt-1">"CloudLess will only write inside this bucket."</p>
                                    </div>
                                </div>

                                <div>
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
                                            <div class="mt-2"><ErrorAlert message=e class="mb-0" /></div>
                                        }.into_any(),
                                    })}
                                </div>

                                {move || form_error.try_get().flatten().map(|e| view! {
                                    <ErrorAlert message=e class="mb-0" />
                                })}

                                <button type="submit"
                                    class="btn-gradient text-white px-6 py-2 rounded-xl font-medium text-sm shadow-lg shadow-primary-tint disabled:opacity-50"
                                    disabled=move || form_loading.try_get().unwrap_or(false)
                                >
                                    {move || if form_loading.try_get().unwrap_or(false) { "Adding..." } else { "Add Storage" }}
                                </button>
                            </form>
                        })}

                        // Google Drive form
                        {(current_provider == "gdrive").then(|| view! {
                            <form on:submit=on_add_gdrive class="space-y-3">
                                <div>
                                    <label class=label_class for="settings-gdrive-name">"Storage Name"</label>
                                    <input type="text" id="settings-gdrive-name" class=input_class placeholder="My Google Drive"
                                        prop:value=move || gdrive_name.try_get().unwrap_or_default()
                                        on:input=move |ev| set_gdrive_name.set(event_target_value(&ev)) required />
                                </div>

                                <GoogleDriveConsentHint button="Connect" />

                                {move || gdrive_permission.try_get().flatten().map(|retry| view! {
                                    <PermissionNeededNotice
                                        message=retry.message
                                        busy=form_loading
                                        on_retry=retry_gdrive
                                        on_dismiss=dismiss_gdrive_permission
                                    />
                                })}

                                {move || form_error.try_get().flatten().map(|e| view! {
                                    <ErrorAlert message=e class="mb-0" />
                                })}

                                <button type="submit"
                                    class="btn-gradient text-white px-6 py-2 rounded-xl font-medium text-sm shadow-lg shadow-primary-tint disabled:opacity-50"
                                    disabled=move || form_loading.try_get().unwrap_or(false)
                                >
                                    {move || if form_loading.try_get().unwrap_or(false) { "Connecting..." } else { "Connect Google Drive" }}
                                </button>
                            </form>
                        })}

                        // Microsoft OneDrive form
                        {(current_provider == "onedrive").then(|| view! {
                            <form on:submit=on_add_onedrive class="space-y-3">
                                <div>
                                    <label class=label_class for="settings-onedrive-name">"Storage Name"</label>
                                    <input type="text" id="settings-onedrive-name" class=input_class placeholder="My OneDrive"
                                        on:input=move |ev| set_onedrive_name.set(event_target_value(&ev)) required />
                                </div>

                                <p class="text-xs text-text-secondary">
                                    "Clicking Connect will open Microsoft's consent screen in your browser. "
                                    "CloudLess will only request access to its own OneDrive app folder."
                                </p>

                                {move || form_error.try_get().flatten().map(|e| view! {
                                    <ErrorAlert message=e class="mb-0" />
                                })}

                                <button type="submit"
                                    class="btn-gradient text-white px-6 py-2 rounded-xl font-medium text-sm shadow-lg shadow-primary-tint disabled:opacity-50"
                                    disabled=move || form_loading.try_get().unwrap_or(false)
                                >
                                    {move || if form_loading.try_get().unwrap_or(false) { "Connecting..." } else { "Connect OneDrive" }}
                                </button>
                            </form>
                        })}

                        // Dropbox form (preview)
                        {(current_provider == "dropbox").then(|| view! {
                            <form on:submit=on_add_dropbox class="space-y-3">
                                <div>
                                    <label class=label_class for="settings-dropbox-name">"Storage Name"</label>
                                    <input type="text" id="settings-dropbox-name" class=input_class placeholder="My Dropbox"
                                        on:input=move |ev| set_dropbox_name.set(event_target_value(&ev)) required />
                                </div>

                                <p class="text-xs text-text-secondary">
                                    "Clicking Connect will open Dropbox's consent screen in your browser. "
                                    "CloudLess will only request access to its own app folder in your Dropbox Apps folder. "
                                    "Dropbox support is a preview."
                                </p>

                                {move || form_error.try_get().flatten().map(|e| view! {
                                    <ErrorAlert message=e class="mb-0" />
                                })}

                                <button type="submit"
                                    class="btn-gradient text-white px-6 py-2 rounded-xl font-medium text-sm shadow-lg shadow-primary-tint disabled:opacity-50"
                                    disabled=move || form_loading.try_get().unwrap_or(false)
                                >
                                    {move || if form_loading.try_get().unwrap_or(false) { "Connecting..." } else { "Connect Dropbox" }}
                                </button>
                            </form>
                        })}

                        // SFTP form
                        {(current_provider == "sftp").then(|| view! {
                            <SftpStorageForm
                                id_prefix="settings-sftp"
                                submit_label="Add Storage"
                                loading_label="Adding..."
                                on_success=Callback::new(move |_resp: SftpCreateRemoteStorageResponse| {
                                    let _ = set_show_form.try_set(false);
                                    // Shows LoadError with Retry if the refresh fails (UX-FAIL-01).
                                    refresh_storages();
                                })
                            />
                        })}

                        // Local filesystem form
                        {(current_provider == "local").then(|| view! {
                            <form on:submit=on_submit_local class="space-y-3">
                                <div>
                                    <label class=label_class for="settings-local-storage-name">"Storage Name"</label>
                                    <input type="text" id="settings-local-storage-name" class=input_class placeholder="My Local Backup"
                                        prop:value=move || local_name.get()
                                        on:input=move |ev| set_local_name.set(event_target_value(&ev)) required />
                                </div>
                                <div>
                                    <label class=label_class for="settings-local-root-path">"Storage Directory"</label>
                                    <div class="flex gap-2">
                                        <input type="text" id="settings-local-root-path" class=input_class placeholder="/mnt/external/backups"
                                            prop:value=move || local_path.get()
                                            on:input=move |ev| set_local_path.set(event_target_value(&ev)) required />
                                        <button
                                            type="button"
                                            class="flex-shrink-0 px-3 py-2 bg-primary-tint border border-primary-glow rounded-xl text-primary text-sm font-medium hover:bg-primary-tint transition-all"
                                            on:click=browse_local_path
                                        >
                                            "Browse"
                                        </button>
                                    </div>
                                    <p class="text-xs text-text-secondary mt-1">"Choose a folder on an external drive, NAS mount, or separate disk."</p>
                                </div>

                                <p class="text-xs text-warning">
                                    "Warning: Backing up to the same disk as your source files does not protect against disk failure. "
                                    "Use an external or network-attached drive for best results."
                                </p>

                                {move || form_error.try_get().flatten().map(|e| view! {
                                    <ErrorAlert message=e class="mb-0" />
                                })}

                                <div>
                                    <button
                                        type="button"
                                        class="text-sm font-medium text-accent hover:text-accent-light transition-colors disabled:opacity-50 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent"
                                        on:click=test_local_connection
                                        disabled=move || testing.try_get().unwrap_or(false)
                                    >
                                        {move || if testing.try_get().unwrap_or(false) { "Testing..." } else { "Test Connection" }}
                                    </button>
                                    {move || testing.try_get().unwrap_or(false).then(|| view! {
                                        <p class="mt-2 text-xs text-text-secondary" role="status">"Testing the connection..."</p>
                                    })}
                                    {move || test_status.try_get().flatten().map(|r| match r {
                                        Ok(_) => view! {
                                            <div class="mt-2 space-y-1" role="status">
                                                <p class="text-xs text-accent">"✓ Connection verified"</p>
                                                <p class="text-xs text-accent">"✓ Path accessible"</p>
                                                <p class="text-xs text-accent">"✓ Write access confirmed"</p>
                                            </div>
                                        }.into_any(),
                                        Err(e) => view! {
                                            <div class="mt-2"><ErrorAlert message=e class="mb-0" /></div>
                                        }.into_any(),
                                    })}
                                </div>

                                <div class="flex gap-2">
                                    <button type="submit"
                                        class="btn-gradient text-white px-6 py-2 rounded-xl font-medium text-sm shadow-lg shadow-primary-tint disabled:opacity-50"
                                        disabled=move || form_loading.try_get().unwrap_or(false)
                                    >
                                        {move || if form_loading.try_get().unwrap_or(false) { "Adding..." } else { "Add Storage" }}
                                    </button>
                                </div>
                            </form>
                        })}
                    </div>
                }
            })}

            // Storage list
            {move || {
                if loading.get() {
                    view! { <p class="text-text-secondary text-sm" role="status">"Loading..."</p> }.into_any()
                } else if let Some(message) = load_error.get() {
                    view! {
                        <LoadError message=message on_retry=Callback::new(move |_| refresh_storages()) />
                    }.into_any()
                } else {
                    let list = storages.get();
                    if list.is_empty() {
                        view! { <p class="text-text-secondary text-sm">"No remote storages registered yet."</p> }.into_any()
                    } else {
                        view! {
                            <div class="space-y-2">
                                {list.into_iter().map(|s| {
                                    let icon = storage_type_icon(&s.storage_type);
                                    let created = format_local_date(&s.created_at);
                                    let created_full = format_local_datetime_sec(&s.created_at);
                                    let is_expired = s.status == RemoteStorageStatus::AuthTokenExpired;
                                    let is_google_drive = matches!(s.storage_type, RemoteStorageType::GoogleDrive);
                                    let reauth_target = oauth_reauth_target(&s.storage_type);
                                    let is_oauth_storage = reauth_target.is_some();
                                    let is_s3 = matches!(s.storage_type, RemoteStorageType::Aws);
                                    // Set for a type added in a later version: shown, read-only.
                                    let unsupported_note = unsupported_storage_note(&s.storage_type);
                                    let storage_id = s.id;

                                    // Border and icon styling changes for expired storages
                                    let card_class = if is_expired {
                                        "flex flex-col gap-2 py-3 px-4 bg-error-tint/20 border border-error-border rounded-xl"
                                    } else {
                                        "flex flex-col gap-2 py-3 px-4 bg-bg/30 border border-border rounded-xl"
                                    };
                                    let icon_bg = if is_expired {
                                        "w-8 h-8 rounded-lg bg-error-tint flex items-center justify-center flex-shrink-0 text-error"
                                    } else {
                                        "w-8 h-8 rounded-lg bg-primary-tint flex items-center justify-center flex-shrink-0 text-primary"
                                    };

                                    view! {
                                        <div class=card_class>
                                            <div class="flex items-center justify-between">
                                                <div class="flex items-center gap-3 min-w-0">
                                                    <div class=icon_bg
                                                        inner_html=icon
                                                    ></div>
                                                    <div class="min-w-0">
                                                        <div class="flex items-center gap-2">
                                                            <span class="font-medium text-sm" data-testid="storage-row-name">{s.name.clone()}</span>
                                                            {is_expired.then(|| view! {
                                                                <span class="text-xs font-medium text-error bg-error-tint px-2 py-0.5 rounded-full">"Auth Expired"</span>
                                                            })}
                                                        </div>
                                                        <div class="flex items-center gap-1.5 text-xs text-text-secondary">
                                                            <span>{format!("{} \u{00b7} {}", s.storage_type, masked_uuid(&s.id))}</span>
                                                            {let full_id = s.id.to_string(); view! {
                                                                <button
                                                                    class="text-text-secondary/60 hover:text-text-primary transition-colors"
                                                                    title="Copy full storage ID"
                                                                    aria-label="Copy full storage ID"
                                                                    on:click=move |_| copy_to_clipboard(&full_id)
                                                                >
                                                                    <svg class="w-3 h-3" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2"><rect x="9" y="9" width="13" height="13" rx="2" ry="2"/><path d="M5 15H4a2 2 0 01-2-2V4a2 2 0 012-2h9a2 2 0 012 2v1"/></svg>
                                                                </button>
                                                            }}
                                                        </div>
                                                    </div>
                                                </div>
                                                <div class="text-right flex-shrink-0 ml-3">
                                                    <div class="text-xs text-text-secondary">"Added"</div>
                                                    <div class="text-xs font-medium" title=created_full data-testid="storage-created-date">{created}</div>
                                                </div>
                                            </div>

                                            {unsupported_note.map(|note| view! {
                                                <p class="pl-11 text-xs text-text-secondary" data-testid="storage-unsupported-note">{note}</p>
                                            })}

                                            // Expired storage: reconnect button + help text
                                            {(is_expired && is_oauth_storage).then(|| {
                                                let (reauth_loading, set_reauth_loading) = signal(false);
                                                let (reauth_error, set_reauth_error) = signal(Option::<String>::None);
                                                // Google answered without the Drive permission (ONB-1).
                                                let reauth_permission = RwSignal::new(Option::<PermissionRetry<Uuid>>::None);
                                                let (command_name, provider_label) = reauth_target
                                                    .unwrap_or(("reauth_google_drive_storage", "Google Drive"));

                                                // Runs one Reconnect for `id`. `reauth_loading` is the
                                                // one-attempt guard (set first, cleared at the end), so a
                                                // double click can't start a second flow.
                                                let start_reauth = move |id: Uuid| {
                                                    if reauth_loading.get_untracked() {
                                                        return;
                                                    }
                                                    set_reauth_loading.set(true);
                                                    set_reauth_error.set(None);
                                                    reauth_permission.set(None);
                                                    spawn_local(async move {
                                                        match tauri_invoke::<_, ReauthRemoteStorageResponse>(
                                                            command_name,
                                                            "storage_id",
                                                            id.to_string(),
                                                        ).await {
                                                            Ok(_) => {
                                                                // Refresh the storage list to show updated status
                                                                match tauri_invoke_no_args::<ListRemoteStoragesResponse>("list_remote_storages").await {
                                                                    Ok(resp) => {
                                                                        let _ = set_storages.try_set(resp.list);
                                                                    }
                                                                    Err(e) => report_refresh_failure("your storage locations", &e),
                                                                }
                                                            }
                                                            Err(e) => match connect_failure(&e, "", id) {
                                                                ConnectFailure::PermissionNeeded(retry) => {
                                                                    let _ = reauth_permission.try_set(Some(retry));
                                                                }
                                                                ConnectFailure::Alert(text) => {
                                                                    let _ = set_reauth_error.try_set(Some(text));
                                                                }
                                                            },
                                                        }
                                                        let _ = set_reauth_loading.try_set(false);
                                                    });
                                                };
                                                let retry_reauth = Callback::new(move |_: ()| {
                                                    if let Some(retry) = reauth_permission.get_untracked() {
                                                        start_reauth(retry.input);
                                                    }
                                                });
                                                let dismiss_reauth_permission =
                                                    Callback::new(move |_: ()| reauth_permission.set(None));

                                                view! {
                                                    <div class="pl-11 space-y-2">
                                                        <p class="text-xs text-warning">
                                                            {format!("Your {} authorization has expired. Please reconnect using the same account to prevent restore failures.", provider_label)}
                                                        </p>

                                                        {is_google_drive.then(|| view! {
                                                            <GoogleDriveConsentHint button="Reconnect" />
                                                        })}

                                                        {move || reauth_permission.get().map(|retry| view! {
                                                            <PermissionNeededNotice
                                                                message=retry.message
                                                                busy=reauth_loading
                                                                on_retry=retry_reauth
                                                                on_dismiss=dismiss_reauth_permission
                                                            />
                                                        })}

                                                        {move || reauth_error.get().map(|e| view! {
                                                            <ErrorAlert message=e class="mb-0" />
                                                        })}

                                                        <button
                                                            class="text-sm font-medium text-primary-light hover:text-primary bg-primary-tint px-4 py-1.5 rounded-lg transition-colors disabled:opacity-50"
                                                            disabled=move || reauth_loading.get()
                                                            on:click=move |_| start_reauth(storage_id)
                                                        >
                                                            {move || if reauth_loading.get() { "Reconnecting...".to_string() } else { format!("Reconnect {}", provider_label) }}
                                                        </button>
                                                    </div>
                                                }
                                            })}

                                            // S3: replace the access keys (tested before saving; bucket
                                            // and region stay fixed). Offered whenever, since S3 keys can
                                            // be rotated or revoked without the storage being flagged.
                                            {is_s3.then(|| view! {
                                                <S3ReconnectForm
                                                    storage_id=storage_id
                                                    on_saved=Callback::new(move |_| {
                                                        spawn_local(async move {
                                                            match tauri_invoke_no_args::<ListRemoteStoragesResponse>("list_remote_storages").await {
                                                                Ok(resp) => {
                                                                    let _ = set_storages.try_set(resp.list);
                                                                }
                                                                Err(e) => report_refresh_failure("your storage locations", &e),
                                                            }
                                                        });
                                                    })
                                                />
                                            })}
                                        </div>
                                    }
                                }).collect_view()}
                            </div>
                        }.into_any()
                    }
                }
            }}
        </div>
    }
}
