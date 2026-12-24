//! "Update keys" form for an existing S3 storage (Settings → Storage).
//!
//! The user enters a new access key and secret; the desktop app tests them
//! against the stored bucket and saves them only if backups can run. Bucket and
//! region are not editable here on purpose: reconnecting must never point the
//! storage record at different data.

use api_types::remote_storage::{ReconnectS3StorageRequest, ReconnectS3StorageResponse};
use leptos::prelude::*;
use shared_ui::display::{ErrorAlert, SuccessAlert};
use uuid::Uuid;
use wasm_bindgen_futures::spawn_local;

use crate::components::common::tauri_invoke;
use crate::components::storage::connection_probe::ConnectionProbeResult;
use crate::components::storage::error_message::storage_error_message;

/// Shown when the new keys passed the test and were saved.
pub const RECONNECT_SAVED_MESSAGE: &str =
    "New keys saved. Backups and restores will use them from now on.";

/// Shown when the new keys failed the test; the old keys are kept.
pub const RECONNECT_NOT_SAVED_MESSAGE: &str =
    "The new keys didn't pass the connection test, so nothing was changed.";

/// Whether the form may be submitted: both keys present (after trimming) and no
/// request already running.
pub fn can_submit_reconnect(access_key: &str, secret: &str, busy: bool) -> bool {
    !busy && !access_key.trim().is_empty() && !secret.trim().is_empty()
}

/// Summary line for a reconnect result: the text and whether it is a success.
pub fn reconnect_outcome(response: &ReconnectS3StorageResponse) -> (&'static str, bool) {
    if response.saved {
        (RECONNECT_SAVED_MESSAGE, true)
    } else {
        (RECONNECT_NOT_SAVED_MESSAGE, false)
    }
}

/// Tests the new keys against the storage's bucket and saves them only if
/// backups can run (`reconnect_s3_storage`); bucket and region never change.
/// `Err` is the message to show when the command itself failed. Shared by
/// this form and the phone Settings → Storage screen.
pub async fn reconnect_s3_keys(
    storage_id: Uuid,
    access_key: String,
    secret: String,
) -> Result<ReconnectS3StorageResponse, String> {
    let req = ReconnectS3StorageRequest {
        storage_id,
        s3_access_key: access_key,
        s3_secret: secret,
    };
    tauri_invoke::<_, ReconnectS3StorageResponse>("reconnect_s3_storage", "request", req)
        .await
        .map_err(|e| storage_error_message(&e))
}

/// Collapsible form that replaces an S3 storage's access keys after testing them.
/// The bucket is not shown (the storage config stays encrypted until the desktop
/// side decrypts it) and can't be changed. `on_saved` runs after a successful
/// save so the caller can refresh its storage list.
#[component]
pub fn S3ReconnectForm(storage_id: Uuid, on_saved: Callback<()>) -> impl IntoView {
    let (open, set_open) = signal(false);
    let (access_key, set_access_key) = signal(String::new());
    let (secret, set_secret) = signal(String::new());
    let (busy, set_busy) = signal(false);
    let (result, set_result) = signal(Option::<Result<ReconnectS3StorageResponse, String>>::None);

    let input_class = "w-full bg-input border border-border rounded-xl px-4 py-2 text-text-primary text-sm focus:outline-none focus:border-primary focus-visible:ring-2 focus-visible:ring-primary transition-all";
    let label_class = "block text-xs font-medium text-text-secondary mb-1";
    let key_id = format!("s3-reconnect-key-{storage_id}");
    let secret_id = format!("s3-reconnect-secret-{storage_id}");

    let on_submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        if !can_submit_reconnect(
            &access_key.get_untracked(),
            &secret.get_untracked(),
            busy.get_untracked(),
        ) {
            return;
        }
        set_busy.set(true);
        set_result.set(None);
        spawn_local(async move {
            match reconnect_s3_keys(
                storage_id,
                access_key.get_untracked(),
                secret.get_untracked(),
            )
            .await
            {
                Ok(resp) => {
                    if resp.saved {
                        // Don't keep the keys in memory once they are stored encrypted.
                        let _ = set_access_key.try_set(String::new());
                        let _ = set_secret.try_set(String::new());
                        on_saved.run(());
                    }
                    let _ = set_result.try_set(Some(Ok(resp)));
                }
                Err(message) => {
                    let _ = set_result.try_set(Some(Err(message)));
                }
            }
            let _ = set_busy.try_set(false);
        });
    };

    view! {
        <div class="pl-11 space-y-2" data-testid="s3-reconnect">
            {move || (!open.get()).then(|| view! {
                <button
                    type="button"
                    class="text-sm font-medium text-primary-light hover:text-primary bg-primary-tint px-4 py-1.5 rounded-lg transition-colors"
                    data-testid="s3-reconnect-open"
                    on:click=move |_| {
                        set_result.set(None);
                        set_open.set(true);
                    }
                >
                    "Update access keys"
                </button>
            })}
            {
                let key_id = key_id.clone();
                let secret_id = secret_id.clone();
                move || open.get().then(|| view! {
                    <form on:submit=on_submit class="space-y-2">
                        <p class="text-xs text-text-secondary">
                            "The new keys must have access to this storage's bucket. Bucket and region can't be changed here."
                        </p>
                        <div class="grid grid-cols-1 md:grid-cols-2 gap-2">
                            <div>
                                <label class=label_class for=key_id.clone()>"New access key"</label>
                                <input type="text" id=key_id.clone() class=input_class placeholder="AKIA..."
                                    autocomplete="off"
                                    prop:value=move || access_key.get()
                                    on:input=move |ev| set_access_key.set(event_target_value(&ev)) />
                            </div>
                            <div>
                                <label class=label_class for=secret_id.clone()>"New secret key"</label>
                                <input type="password" id=secret_id.clone() class=input_class placeholder="secret"
                                    autocomplete="off"
                                    prop:value=move || secret.get()
                                    on:input=move |ev| set_secret.set(event_target_value(&ev)) />
                            </div>
                        </div>
                        <div class="flex gap-2">
                            <button
                                type="submit"
                                class="text-sm font-medium text-primary-light hover:text-primary bg-primary-tint px-4 py-1.5 rounded-lg transition-colors disabled:opacity-50"
                                data-testid="s3-reconnect-submit"
                                disabled=move || !can_submit_reconnect(&access_key.get(), &secret.get(), busy.get())
                            >
                                {move || if busy.get() { "Testing..." } else { "Test and save" }}
                            </button>
                            <button
                                type="button"
                                class="text-sm text-text-secondary hover:text-text-primary px-3 py-1.5"
                                disabled=move || busy.get()
                                on:click=move |_| {
                                    set_access_key.set(String::new());
                                    set_secret.set(String::new());
                                    set_open.set(false);
                                }
                            >
                                "Cancel"
                            </button>
                        </div>
                    </form>
                })
            }
            {move || result.get().map(|r| match r {
                Ok(resp) => {
                    let (message, ok) = reconnect_outcome(&resp);
                    view! {
                        <div>
                            {if ok {
                                view! { <SuccessAlert message=message.to_string() class="mb-0" /> }.into_any()
                            } else {
                                view! { <ErrorAlert message=message.to_string() class="mb-0" /> }.into_any()
                            }}
                            <ConnectionProbeResult report=resp.probe />
                        </div>
                    }.into_any()
                }
                Err(e) => view! { <ErrorAlert message=e class="mb-0" /> }.into_any(),
            })}
        </div>
    }
}

#[cfg(test)]
mod tests {
    use api_types::remote_storage::{ConnectionProbeReport, ConnectionProbeStep};

    use super::*;

    /// A probe report where every step passed.
    fn passing_probe() -> ConnectionProbeReport {
        ConnectionProbeReport {
            write: ConnectionProbeStep::Passed,
            read: ConnectionProbeStep::Passed,
            delete: ConnectionProbeStep::Passed,
        }
    }

    /// Submit needs both keys and no request in flight; whitespace doesn't count.
    #[test]
    fn submit_requires_both_keys_and_idle() {
        assert!(can_submit_reconnect("AKIA", "secret", false));
        assert!(!can_submit_reconnect("AKIA", "secret", true));
        assert!(!can_submit_reconnect("  ", "secret", false));
        assert!(!can_submit_reconnect("AKIA", "", false));
    }

    /// Saved keys read as success; a failed test says nothing was changed, so the
    /// user knows the old keys are still in use.
    #[test]
    fn outcome_text_matches_saved_flag() {
        let saved = ReconnectS3StorageResponse {
            saved: true,
            probe: passing_probe(),
        };
        assert_eq!(reconnect_outcome(&saved), (RECONNECT_SAVED_MESSAGE, true));

        let not_saved = ReconnectS3StorageResponse {
            saved: false,
            probe: ConnectionProbeReport {
                write: ConnectionProbeStep::Failed {
                    message: "Access denied".into(),
                },
                read: ConnectionProbeStep::NotRun,
                delete: ConnectionProbeStep::NotRun,
            },
        };
        let (text, ok) = reconnect_outcome(&not_saved);
        assert!(!ok);
        assert!(text.contains("nothing was changed"));
    }
}
