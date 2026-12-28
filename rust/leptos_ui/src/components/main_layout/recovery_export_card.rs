//! Settings › Security card "Recovery without CloudLess": the account setting,
//! and per storage of this computer the export status, "Update now", "Create
//! recovery key" and "Remove recovery data from storage".
//!
//! The status is read when the card mounts (the tab opens), once after every
//! action, and on "Refresh". There is no polling. Every decision (badge,
//! buttons, messages) comes from [`crate::components::recovery_export_copy`].

use std::collections::{HashMap, HashSet};

use api_types::encryption::RecoveryKeyMode;
use api_types::recovery_export::{
    RecoveryExportStatusResponse, RecoveryExportStorageStatus, RemoveRecoveryDataResponse,
};
use api_types::remote_storage::ListRemoteStoragesResponse;
use leptos::prelude::*;
use serde::Serialize;
use shared_ui::dialog::Modal;
use shared_ui::display::{ErrorAlert, LoadError};
use uuid::Uuid;
use wasm_bindgen_futures::spawn_local;

use crate::components::common::{
    format_local_datetime, format_relative_time, tauri_invoke_no_args, tauri_invoke_with_args,
};
use crate::components::recovery_export_copy::{
    BadgeTone, FEATURE_TITLE, WHAT_IS_WRITTEN, WHEN_IT_STARTS, can_update_now,
    export_result_message, last_updated_prefix, remove_confirm_body, remove_result_message,
    result_blocks_update, skipped_versions_warning, status_view, storage_display_name,
};
use crate::components::recovery_export_widgets::{RecoveryExportSwitch, RecoveryGuideModal};
use crate::state::SessionSignal;

use super::settings_view::{RecoveryKeyModal, record_rk_verified};

/// Text shown instead of the card's controls on a server without the setting.
pub const NOT_SUPPORTED_TEXT: &str = "This server does not support recovery without CloudLess yet.";

/// Arguments of `set_recovery_export_enabled`.
#[derive(Serialize)]
struct SetEnabledArgs {
    enabled: bool,
}

/// Arguments of `export_recovery_index_now` and `remove_recovery_data`.
#[derive(Serialize)]
struct StorageArgs {
    storage_id: Uuid,
}

/// What the card shows: the status plus storage names from the storage list.
#[derive(Clone, PartialEq)]
enum CardState {
    Loading,
    /// Loading failed: shown with Retry, never as an empty list.
    Failed(String),
    Loaded {
        status: RecoveryExportStatusResponse,
        names: HashMap<Uuid, String>,
    },
}

/// A storage the user asked to remove recovery data from.
#[derive(Clone, PartialEq)]
struct RemoveTarget {
    storage_id: Uuid,
    name: String,
}

/// A plain result line under one storage (update or removal).
#[derive(Clone, PartialEq)]
struct RowResult {
    tone: BadgeTone,
    text: String,
    /// `(object, error)` pairs from a failed removal, behind "Details".
    details: Vec<(String, String)>,
    /// "Update now" stays disabled until the next manual refresh (an update was
    /// already running and is queued to run once more).
    blocks_update: bool,
}

/// Reads the recovery export status (`get_recovery_export_status`). `Err` is
/// the message to show with Retry. Shared by this card and the phone Security
/// screen.
pub(crate) async fn load_recovery_export_status() -> Result<RecoveryExportStatusResponse, String> {
    tauri_invoke_no_args::<RecoveryExportStatusResponse>("get_recovery_export_status")
        .await
        .map_err(|e| format!("Couldn't load the recovery status. {}", e.user_message()))
}

/// Saves the account setting (`set_recovery_export_enabled`). `Err` is the
/// message to show; the caller re-reads the status either way, so a switch
/// only ever shows the saved value. Shared with the phone Security screen.
pub(crate) async fn save_recovery_export_enabled(enabled: bool) -> Result<(), String> {
    tauri_invoke_with_args::<_, ()>("set_recovery_export_enabled", &SetEnabledArgs { enabled })
        .await
        .map_err(|e| format!("Couldn't change the setting. {}", e.user_message()))
}

/// Loads the status and the storage list. Both must succeed: without the list
/// a row could only show an id, which the card never does.
async fn load_card_state() -> CardState {
    let status = match load_recovery_export_status().await {
        Ok(s) => s,
        Err(message) => return CardState::Failed(message),
    };
    match tauri_invoke_no_args::<ListRemoteStoragesResponse>("list_remote_storages").await {
        Ok(list) => CardState::Loaded {
            status,
            names: list.list.into_iter().map(|s| (s.id, s.name)).collect(),
        },
        Err(err) => CardState::Failed(format!(
            "Couldn't load your storage list. {}",
            err.user_message()
        )),
    }
}

/// The card. `rk_saved_tick` is shared with the encryption section: the card
/// bumps it after it saves a recovery key and re-reads its status when it
/// changes.
#[component]
pub fn RecoveryExportCard(rk_saved_tick: RwSignal<u32>) -> impl IntoView {
    let session = use_context::<SessionSignal>().map(|(session, _)| session);
    let state = RwSignal::new(CardState::Loading);
    // A refresh is running (the list stays visible meanwhile).
    let refreshing = RwSignal::new(false);
    let toggle_busy = RwSignal::new(false);
    let toggle_error = RwSignal::new(Option::<String>::None);
    // Storages with an "Update now" running from this card.
    let running = RwSignal::new(HashSet::<Uuid>::new());
    // The last action result per storage.
    let results = RwSignal::new(HashMap::<Uuid, RowResult>::new());
    let remove_target = RwSignal::new(Option::<RemoveTarget>::None);
    let remove_busy = RwSignal::new(false);
    let remove_error = RwSignal::new(Option::<String>::None);
    let create_key_open = RwSignal::new(false);
    let key_saved_note = RwSignal::new(false);
    let guide_open = RwSignal::new(false);

    // Re-read the status (first load shows "Loading", later ones keep the list).
    let refresh = move || {
        if !matches!(state.get_untracked(), CardState::Loaded { .. }) {
            state.set(CardState::Loading);
        }
        refreshing.set(true);
        spawn_local(async move {
            let next = load_card_state().await;
            let _ = state.try_set(next);
            let _ = refreshing.try_set(false);
        });
    };
    refresh();
    // A key saved in the encryption section (or here): read the status again.
    Effect::new(move |prev: Option<u32>| {
        let tick = rk_saved_tick.get();
        if prev.is_some_and(|p| p != tick) {
            refresh();
        }
        tick
    });

    // Save the account setting; the switch follows the saved value only.
    let set_enabled = move |enabled: bool| {
        toggle_busy.set(true);
        toggle_error.set(None);
        spawn_local(async move {
            if let Err(message) = save_recovery_export_enabled(enabled).await {
                let _ = toggle_error.try_set(Some(message));
            }
            let _ = toggle_busy.try_set(false);
            refresh();
        });
    };

    // "Update now" for one storage: shows the command's result as plain text.
    let update_now = move |storage_id: Uuid| {
        running.update(|r| {
            r.insert(storage_id);
        });
        results.update(|r| {
            r.remove(&storage_id);
        });
        spawn_local(async move {
            let res = tauri_invoke_with_args::<_, Vec<(Uuid, String)>>(
                "export_recovery_index_now",
                &StorageArgs { storage_id },
            )
            .await;
            let row = match res {
                Ok(outcomes) => {
                    let label = outcomes
                        .into_iter()
                        .find(|(id, _)| *id == storage_id)
                        .map(|(_, label)| label)
                        .unwrap_or_else(|| "missing".to_string());
                    let (tone, text) = export_result_message(&label);
                    RowResult {
                        tone,
                        text,
                        details: vec![],
                        blocks_update: result_blocks_update(&label),
                    }
                }
                Err(e) => RowResult {
                    tone: BadgeTone::Error,
                    text: format!("Update failed. {}", e.user_message()),
                    details: vec![],
                    blocks_update: false,
                },
            };
            let _ = results.try_update(|r| {
                r.insert(storage_id, row);
            });
            let _ = running.try_update(|r| {
                r.remove(&storage_id);
            });
            refresh();
        });
    };

    // Remove one storage's recovery files, first turning the setting off when
    // asked ("Turn off and remove"). If turning off fails, nothing is removed.
    let remove = move |target: RemoveTarget, turn_off_first: bool| {
        remove_busy.set(true);
        remove_error.set(None);
        spawn_local(async move {
            if turn_off_first {
                let off = tauri_invoke_with_args::<_, ()>(
                    "set_recovery_export_enabled",
                    &SetEnabledArgs { enabled: false },
                )
                .await;
                if let Err(e) = off {
                    let _ = remove_error.try_set(Some(format!(
                        "Couldn't turn off recovery without CloudLess, so nothing was removed. {}",
                        e.user_message()
                    )));
                    let _ = remove_busy.try_set(false);
                    return;
                }
            }
            let res = tauri_invoke_with_args::<_, RemoveRecoveryDataResponse>(
                "remove_recovery_data",
                &StorageArgs {
                    storage_id: target.storage_id,
                },
            )
            .await;
            match res {
                Ok(resp) => {
                    let (tone, text) = remove_result_message(&target.name, &resp);
                    let _ = results.try_update(|r| {
                        r.insert(
                            target.storage_id,
                            RowResult {
                                tone,
                                text,
                                details: resp.failed.clone(),
                                blocks_update: false,
                            },
                        );
                    });
                    let _ = remove_target.try_set(None);
                    refresh();
                }
                Err(e) => {
                    // Keep the dialog open with the error so the user can retry.
                    let _ = remove_error.try_set(Some(format!(
                        "Couldn't remove the recovery files. {}",
                        e.user_message()
                    )));
                    if turn_off_first {
                        refresh();
                    }
                }
            }
            let _ = remove_busy.try_set(false);
        });
    };

    let close_remove = Callback::new(move |_: ()| {
        if !remove_busy.get_untracked() {
            remove_target.set(None);
            remove_error.set(None);
        }
    });

    let key_saved = Callback::new(move |_: ()| {
        create_key_open.set(false);
        record_rk_verified(session.and_then(|s| s.get_untracked().user_id));
        key_saved_note.set(true);
        // Refreshes this card (Effect above) and the encryption section.
        rk_saved_tick.update(|t| *t = t.wrapping_add(1));
    });

    let enabled = Signal::derive(move || match state.get() {
        CardState::Loaded { status, .. } => status.enabled,
        _ => false,
    });

    view! {
        <div
            class="glass bg-elevation-1 border border-elevation-1-border shadow-elevation-1 rounded-2xl p-6"
            data-testid="recovery-export-card"
        >
            <div class="flex items-start justify-between gap-4 mb-4">
                <div>
                    <h3 id="recovery-export-title" class="text-lg font-semibold">{FEATURE_TITLE}</h3>
                    <p class="text-sm text-text-secondary mt-1">{WHAT_IS_WRITTEN}</p>
                    <p class="text-sm text-text-secondary mt-1">{WHEN_IT_STARTS}</p>
                    <button
                        type="button"
                        class="mt-1 text-sm text-primary hover:underline"
                        on:click=move |_| guide_open.set(true)
                    >
                        "Learn more"
                    </button>
                </div>
                {move || match state.get() {
                    CardState::Loaded { status, .. } if status.setting_supported => view! {
                        <RecoveryExportSwitch
                            on=enabled
                            busy=toggle_busy
                            label_id="recovery-export-title"
                            on_toggle=Callback::new(set_enabled)
                        />
                    }.into_any(),
                    _ => ().into_any(),
                }}
            </div>

            {move || toggle_error.get().map(|m| view! { <ErrorAlert message=m class="mb-3" /> })}
            {move || key_saved_note.get().then(|| view! {
                <p class="text-sm text-text-secondary mb-3" role="status">
                    "Your recovery key was saved. CloudLess is updating your storage now. Refresh in a moment to see the new status."
                </p>
            })}

            <div class="border-t border-elevation-1-border pt-4">
                {move || match state.get() {
                    CardState::Loading => view! {
                        <p class="text-sm text-text-secondary" role="status">"Loading\u{2026}"</p>
                    }.into_any(),
                    CardState::Failed(message) => view! {
                        <LoadError message=message on_retry=Callback::new(move |_| refresh()) />
                    }.into_any(),
                    CardState::Loaded { status, .. } if !status.setting_supported => view! {
                        <p class="text-sm text-text-secondary" data-testid="recovery-export-unsupported">
                            {NOT_SUPPORTED_TEXT}
                        </p>
                    }.into_any(),
                    CardState::Loaded { status, names } => {
                        let enabled_now = status.enabled;
                        let rows = status.storages.clone();
                        view! {
                            <div class="space-y-3">
                                {if rows.is_empty() {
                                    view! {
                                        <p class="text-sm text-text-secondary">
                                            "This computer does not back up to any storage yet. Each storage it uses will be listed here."
                                        </p>
                                    }.into_any()
                                } else {
                                    rows.into_iter().map(|row| {
                                        let name = storage_display_name(names.get(&row.storage_id).map(String::as_str));
                                        view! {
                                            <StorageRow
                                                row=row
                                                name=name
                                                enabled=enabled_now
                                                running=running
                                                results=results
                                                on_update=Callback::new(update_now)
                                                on_create_key=Callback::new(move |_| create_key_open.set(true))
                                                on_remove=Callback::new(move |t: RemoveTarget| {
                                                    remove_error.set(None);
                                                    remove_target.set(Some(t));
                                                })
                                            />
                                        }
                                    }).collect_view().into_any()
                                }}
                                <div class="flex justify-end">
                                    <button
                                        type="button"
                                        class="px-3 py-1.5 rounded-lg text-sm border border-border text-text-secondary hover:bg-bg transition-all disabled:opacity-50"
                                        disabled=move || refreshing.get()
                                        on:click=move |_| {
                                            // A manual refresh lifts the "already running" block.
                                            results.update(|r| r.retain(|_, v| !v.blocks_update));
                                            refresh();
                                        }
                                    >
                                        {move || if refreshing.get() { "Refreshing\u{2026}" } else { "Refresh" }}
                                    </button>
                                </div>
                            </div>
                        }.into_any()
                    }
                }}
            </div>

            {move || remove_target.get().map(|target| {
                // Read once when the dialog opens: the body and buttons match the
                // setting at that moment.
                let setting_on = enabled.get_untracked();
                let body = remove_confirm_body(&target.name, setting_on);
                let t_only = target.clone();
                let t_off = target;
                view! {
                    <Modal on_close=close_remove title="Remove recovery data from storage?" max_width="max-w-md">
                        <div class="text-sm text-text-secondary space-y-2" data-testid="recovery-remove-body">
                            {body.into_iter().map(|p| view! { <p>{p}</p> }).collect_view()}
                        </div>
                        {move || remove_error.get().map(|m| view! { <ErrorAlert message=m class="mt-3" /> })}
                        <div class="flex flex-col gap-2 pt-5">
                            {setting_on.then(|| view! {
                                <button
                                    type="button"
                                    class="w-full btn-gradient text-white py-2.5 rounded-xl font-medium text-sm disabled:opacity-50"
                                    disabled=move || remove_busy.get()
                                    on:click=move |_| remove(t_off.clone(), true)
                                >
                                    "Turn off and remove"
                                </button>
                            })}
                            <button
                                type="button"
                                class="w-full py-2.5 rounded-xl text-sm font-medium bg-error text-white hover:opacity-90 transition-all disabled:opacity-50"
                                disabled=move || remove_busy.get()
                                on:click=move |_| remove(t_only.clone(), false)
                            >
                                {if setting_on { "Remove only" } else { "Remove" }}
                            </button>
                            <button
                                type="button"
                                class="w-full py-2.5 rounded-xl text-sm font-medium border border-border text-text-secondary hover:bg-bg transition-all disabled:opacity-50"
                                disabled=move || remove_busy.get()
                                on:click=move |_| close_remove.run(())
                            >
                                "Cancel"
                            </button>
                        </div>
                    </Modal>
                }
            })}

            {move || create_key_open.get().then(|| view! {
                <RecoveryKeyModal
                    mode=RecoveryKeyMode::Create
                    on_close=Callback::new(move |_| create_key_open.set(false))
                    on_saved=key_saved
                />
            })}

            {move || guide_open.get().then(|| view! {
                <RecoveryGuideModal on_close=Callback::new(move |_| guide_open.set(false)) />
            })}
        </div>
    }
}

/// One storage: name, badge, last update, warnings, the last error behind
/// "Details", the last action result and the buttons.
#[component]
fn StorageRow(
    row: RecoveryExportStorageStatus,
    name: String,
    enabled: bool,
    running: RwSignal<HashSet<Uuid>>,
    results: RwSignal<HashMap<Uuid, RowResult>>,
    on_update: Callback<Uuid>,
    on_create_key: Callback<()>,
    on_remove: Callback<RemoveTarget>,
) -> impl IntoView {
    let id = row.storage_id;
    let view_model = status_view(row.status);
    let is_running = move || running.with(|r| r.contains(&id));
    let update_blocked =
        move || is_running() || results.with(|r| r.get(&id).is_some_and(|res| res.blocks_update));
    let last_updated = match row.last_success_at {
        Some(at) => view! {
            <span title=format_local_datetime(&at)>
                {format!("{} {}", last_updated_prefix(true), format_relative_time(&at))}
            </span>
        }
        .into_any(),
        None => view! { <span>{last_updated_prefix(false)}</span> }.into_any(),
    };
    let skipped = skipped_versions_warning(row.skipped_versions);
    let last_error = row.last_error.clone();
    let remove_target = RemoveTarget {
        storage_id: id,
        name: name.clone(),
    };

    view! {
        <div class="rounded-xl border border-border p-4 space-y-2" data-testid="recovery-export-row">
            <div class="flex flex-wrap items-center justify-between gap-2">
                <span class="text-sm font-medium break-all">{name.clone()}</span>
                <span
                    class=format!("px-2 py-0.5 rounded-full text-xs font-medium {}", view_model.tone.badge_class())
                    data-testid="recovery-export-badge"
                >
                    {view_model.label}
                </span>
            </div>
            <p class="text-sm text-text-secondary">{view_model.explanation}</p>
            <p class="text-xs text-text-secondary">{last_updated}</p>
            {skipped.map(|w| view! { <p class="text-sm text-warning">{w}</p> })}
            {last_error.map(|e| view! {
                <details class="text-xs text-text-secondary">
                    <summary class="cursor-pointer">"Details"</summary>
                    <p class="mt-1 break-words">{e}</p>
                </details>
            })}
            {move || results.with(|r| r.get(&id).cloned()).map(|res| {
                let details = res.details.clone();
                view! {
                    <div role="status">
                        <p class=format!("text-sm {}", res.tone.text_class())>{res.text}</p>
                        {(!details.is_empty()).then(|| view! {
                            <details class="text-xs text-text-secondary">
                                <summary class="cursor-pointer">"Details"</summary>
                                <ul class="mt-1 space-y-1">
                                    {details.into_iter().map(|(object, reason)| view! {
                                        <li class="break-words">
                                            <span class="font-mono">{object}</span>
                                            ": "
                                            <span>{reason}</span>
                                        </li>
                                    }).collect_view()}
                                </ul>
                            </details>
                        })}
                    </div>
                }
            })}
            <div class="flex flex-wrap gap-2 pt-1">
                <button
                    type="button"
                    class="px-3 py-1.5 rounded-lg text-sm border border-border text-text-secondary hover:bg-bg transition-all disabled:opacity-50"
                    disabled=move || !can_update_now(enabled, update_blocked())
                    on:click=move |_| on_update.run(id)
                >
                    {move || if is_running() { "Updating\u{2026}" } else { "Update now" }}
                </button>
                {view_model.offer_create_key.then(|| view! {
                    <button
                        type="button"
                        class="px-3 py-1.5 rounded-lg text-sm btn-gradient text-white"
                        on:click=move |_| on_create_key.run(())
                    >
                        "Create recovery key"
                    </button>
                })}
                <button
                    type="button"
                    class="px-3 py-1.5 rounded-lg text-sm border border-error-border text-error hover:bg-error-tint transition-all disabled:opacity-50"
                    disabled=is_running
                    on:click=move |_| on_remove.run(remove_target.clone())
                >
                    "Remove recovery data from storage"
                </button>
            </div>
        </div>
    }
}
