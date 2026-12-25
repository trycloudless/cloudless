//! The restore sheet (wireframe 18): destination, "If file exists", then a
//! confirm step, and the restore starts.
//!
//! The destinations are the phone's ([`restore_model`]): the CloudLess
//! folder from `default_restore_dir`, Original location on Android for this
//! phone's own folders (turned off, with a reason, while the backed-up folder
//! can't be reached: `check_folder_readable`), or a picked folder. The start request, the conflict
//! policy keys and the "already running" rule are the desktop dialog's
//! (`restore_modal`), so both apps start a restore the same way.

use leptos::prelude::*;
use uuid::Uuid;
use wasm_bindgen_futures::spawn_local;

use crate::components::common::tauri_invoke_no_args;
use crate::components::main_layout::file_browser_model::format_size;
use crate::components::main_layout::restore_modal::{
    RESTORE_RUNNING_NOTE, RestoreSelection, can_start_restore, overwrite_behavior_for,
    request_start_restore, restore_started_progress,
};
use crate::mobile::copy::{
    RESTORE_BACK, RESTORE_CONFIRM, RESTORE_CONFIRM_BUSY, RESTORE_CONFIRM_HEAD,
    RESTORE_DECRYPT_NOTE, RESTORE_DESTINATION_HEAD, RESTORE_IF_EXISTS_HEAD,
    RESTORE_ORIGINAL_UNREACHABLE, RESTORE_OVERWRITE_WARNING, RESTORE_REVIEW, RESTORE_ROW_FILES,
    RESTORE_ROW_SIZE, RESTORE_SHEET_TITLE,
};
use crate::mobile::flow::FlowError;
use crate::mobile::folder_readable::{FolderReadable, check_folder_readable};
use crate::mobile::nav::Route;
use crate::mobile::restore_model::{
    DEFAULT_OVERWRITE_CHOICE, DestinationChoice, OVERWRITE_CHOICES, PhonePlatform,
    destination_choices, destination_row_text, destination_summary, file_count, original_reachable,
    restore_destination, selection_bytes, selection_summary,
};
use crate::mobile::shell::{MobileNav, PhoneSheet};
use crate::state::{LoadState, RestoreProgressSignal, SessionSignal};

/// Index of the Overwrite choice in [`OVERWRITE_CHOICES`], which shows the
/// warning.
const OVERWRITE_INDEX: usize = 0;

/// The phone's CloudLess folder as the destination code needs it: the path,
/// or the reason it isn't known (still loading, or the command failed).
fn default_dir_result(state: &LoadState<String>) -> Result<String, String> {
    match state {
        LoadState::Ready(dir) => Ok(dir.clone()),
        LoadState::Failed(reason) => Err(reason.clone()),
        // proposed copy
        LoadState::Loading => Err("Still finding the CloudLess folder. Try again.".to_string()),
    }
}

/// Restore `selections` of backup `config_id`. `is_current_device` says
/// whether the backup is this phone's own folder (Original location), and
/// `source_directory` is that backed-up folder, checked before Original
/// location can be used. Starting the restore closes the sheet and opens the
/// progress screen (19).
#[component]
pub fn RestoreSheet(
    config_id: Uuid,
    selections: Vec<RestoreSelection>,
    is_current_device: bool,
    source_directory: String,
    on_close: Callback<()>,
) -> impl IntoView {
    let (Some((restore_progress, set_restore_progress)), Some((session, _)), Some(nav)) = (
        use_context::<RestoreProgressSignal>(),
        use_context::<SessionSignal>(),
        use_context::<MobileNav>(),
    ) else {
        leptos::logging::error!("RestoreSheet: context missing");
        return ().into_any();
    };
    let platform = PhonePlatform::from_name(&session.with_untracked(|s| s.device_platform.clone()));
    let choices = destination_choices(platform, is_current_device);

    let default_dir: RwSignal<LoadState<String>> = RwSignal::new(LoadState::Loading);
    let load_default_dir = move || {
        default_dir.set(LoadState::Loading);
        spawn_local(async move {
            let result = tauri_invoke_no_args::<String>("default_restore_dir")
                .await
                .map_err(|e| e.user_message().to_string());
            let _ = default_dir.try_set(LoadState::from_result(result));
        });
    };
    load_default_dir();

    let choice = RwSignal::new(DestinationChoice::CloudLessFolder);
    // Original location writes each file back to its backed-up path, so it
    // is offered only while that folder is still there. Unknown until the
    // check answers (and when it fails), which does not block.
    let original = RwSignal::new(FolderReadable::Unknown);
    if choices.contains(&DestinationChoice::OriginalLocation) {
        spawn_local(async move {
            let readable = check_folder_readable(&source_directory).await;
            let _ = original.try_set(readable);
            // A row picked before the answer came back falls back to the
            // default folder rather than staying on a folder that is gone.
            if !original_reachable(readable)
                && choice.try_get_untracked() == Some(DestinationChoice::OriginalLocation)
            {
                let _ = choice.try_set(DestinationChoice::CloudLessFolder);
            }
        });
    }
    let chosen = RwSignal::new(None::<String>);
    let picker_error = RwSignal::new(None::<String>);
    let overwrite = RwSignal::new(DEFAULT_OVERWRITE_CHOICE);
    let confirming = RwSignal::new(false);
    let submitting = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);

    let summary = selection_summary(&selections);
    let count = file_count(selections.len());
    let size = format_size(selection_bytes(&selections));
    let total_files = selections.len();
    let selections = StoredValue::new(selections);

    let running = move || restore_progress.with(|rp| rp.is_running);

    // The folder picker: a cancelled pick keeps the previous folder.
    let pick_folder = move || {
        choice.set(DestinationChoice::ChosenFolder);
        picker_error.set(None);
        spawn_local(async move {
            match tauri_invoke_no_args::<Option<String>>("pick_directory").await {
                Ok(Some(path)) => {
                    let _ = chosen.try_set(Some(path));
                }
                Ok(None) => {}
                Err(e) => {
                    let _ = picker_error.try_set(Some(format!(
                        "Couldn't open the folder picker. {}",
                        e.user_message()
                    )));
                }
            }
        });
    };

    let destination = move || {
        restore_destination(
            choice.get_untracked(),
            platform,
            is_current_device,
            &default_dir.with_untracked(default_dir_result),
            chosen.with_untracked(|c| c.clone()).as_deref(),
            original.get_untracked(),
        )
    };

    let review = move |_| {
        error.set(None);
        match destination() {
            Ok(_) => confirming.set(true),
            Err(e) => error.set(Some(e.message())),
        }
    };

    let start = move |_| {
        if !restore_progress.with_untracked(|rp| can_start_restore(rp, submitting.get_untracked()))
        {
            return;
        }
        let dest = match destination() {
            Ok(dest) => dest,
            Err(e) => {
                error.set(Some(e.message()));
                confirming.set(false);
                return;
            }
        };
        let behavior = overwrite_behavior_for(OVERWRITE_CHOICES[overwrite.get_untracked()].1);
        let picked = selections.get_value();
        submitting.set(true);
        error.set(None);
        spawn_local(async move {
            match request_start_restore(config_id, &picked, dest, behavior).await {
                Ok(()) => {
                    set_restore_progress.set(restore_started_progress(total_files));
                    on_close.run(());
                    nav.push(Route::RestoreProgress);
                }
                Err(e) => {
                    let _ = error.try_set(Some(format!(
                        "Couldn't start the restore. {}",
                        e.user_message()
                    )));
                }
            }
            let _ = submitting.try_set(false);
        });
    };

    let destination_rows = choices
        .into_iter()
        .map(|c| {
            let text = move || destination_row_text(c, platform, chosen.get().as_deref());
            // Only the Original location row can be off: its folder is gone.
            let off = move || {
                c == DestinationChoice::OriginalLocation && !original_reachable(original.get())
            };
            let detail = move || {
                if off() {
                    RESTORE_ORIGINAL_UNREACHABLE.to_string()
                } else {
                    text().1
                }
            };
            view! {
                <button
                    type="button"
                    role="radio"
                    class="mob-card mob-choice"
                    data-testid="mobile-restore-destination"
                    disabled=off
                    aria-checked=move || (choice.get() == c).to_string()
                    on:click=move |_| {
                        if c == DestinationChoice::ChosenFolder {
                            pick_folder();
                        } else {
                            choice.set(c);
                        }
                    }
                >
                    <span class="mob-card-title">{move || text().0}</span>
                    <span class="mob-hint">{detail}</span>
                </button>
            }
        })
        .collect_view();

    let edit_step = view! {
        <div class="mob-sheet-stack" data-testid="mobile-restore-sheet">
            <p class="mob-hint">{summary}</p>
            {move || running().then(|| view! { <p class="mob-status" role="status">{RESTORE_RUNNING_NOTE}</p> })}
            <p class="mob-list-head" id="mobile-restore-destination-head">{RESTORE_DESTINATION_HEAD}</p>
            <div class="mob-list" role="radiogroup" aria-labelledby="mobile-restore-destination-head">
                {destination_rows}
            </div>
            {move || default_dir.with(|d| d.error().map(str::to_string)).filter(|_| choice.get() == DestinationChoice::CloudLessFolder).map(|reason| view! {
                <FlowError message=reason on_retry=Callback::new(move |()| load_default_dir()) />
            })}
            {move || picker_error.get().map(|e| view! { <FlowError message=e /> })}
            <p class="mob-list-head" id="mobile-restore-exists-head">{RESTORE_IF_EXISTS_HEAD}</p>
            <div class="mob-seg" role="radiogroup" aria-labelledby="mobile-restore-exists-head">
                {OVERWRITE_CHOICES
                    .iter()
                    .enumerate()
                    .map(|(i, (short, _, _))| view! {
                        <button
                            type="button"
                            role="radio"
                            class="mob-seg-item"
                            aria-checked=move || (overwrite.get() == i).to_string()
                            on:click=move |_| overwrite.set(i)
                        >
                            {*short}
                        </button>
                    })
                    .collect_view()}
            </div>
            {move || (overwrite.get() == OVERWRITE_INDEX).then(|| view! {
                <p class="mob-status mob-status-warning" role="status">{RESTORE_OVERWRITE_WARNING}</p>
            })}
            {move || error.get().map(|e| view! { <FlowError message=e /> })}
            <button
                type="button"
                class="mob-btn mob-btn-primary"
                data-testid="mobile-restore-review"
                disabled=running
                on:click=review
            >
                {RESTORE_REVIEW}
            </button>
        </div>
    }
    .into_any();

    let confirm_step = move || {
        let dest = destination_summary(
            choice.get_untracked(),
            platform,
            chosen.get_untracked().as_deref(),
        );
        let policy = OVERWRITE_CHOICES[overwrite.get_untracked()].2;
        let count = count.clone();
        let size = size.clone();
        view! {
            <div class="mob-sheet-stack" data-testid="mobile-restore-confirm">
                <p class="mob-card-title">{RESTORE_CONFIRM_HEAD}</p>
                <dl class="mob-summary">
                    <div><dt>{RESTORE_ROW_FILES}</dt><dd>{count}</dd></div>
                    <div><dt>{RESTORE_ROW_SIZE}</dt><dd>{size}</dd></div>
                    <div><dt>{RESTORE_DESTINATION_HEAD}</dt><dd>{dest}</dd></div>
                    <div><dt>{RESTORE_IF_EXISTS_HEAD}</dt><dd>{policy}</dd></div>
                </dl>
                {(overwrite.get_untracked() == OVERWRITE_INDEX).then(|| view! {
                    <p class="mob-status mob-status-warning" role="status">{RESTORE_OVERWRITE_WARNING}</p>
                })}
                <p class="mob-hint">{RESTORE_DECRYPT_NOTE}</p>
                {move || running().then(|| view! { <p class="mob-status" role="status">{RESTORE_RUNNING_NOTE}</p> })}
                {move || error.get().map(|e| view! { <FlowError message=e /> })}
                <button
                    type="button"
                    class="mob-btn mob-btn-primary"
                    data-testid="mobile-restore-start"
                    disabled=move || submitting.get() || running()
                    on:click=start
                >
                    {move || if submitting.get() { RESTORE_CONFIRM_BUSY } else { RESTORE_CONFIRM }}
                </button>
                <button
                    type="button"
                    class="mob-btn mob-btn-secondary"
                    disabled=move || submitting.get()
                    on:click=move |_| confirming.set(false)
                >
                    {RESTORE_BACK}
                </button>
            </div>
        }
    };

    view! {
        <PhoneSheet title=RESTORE_SHEET_TITLE on_close=on_close>
            // The edit step stays mounted under the confirm step, so Back
            // returns to the same choices.
            <div hidden=move || confirming.get()>
                {edit_step}
            </div>
            {move || confirming.get().then(&confirm_step)}
        </PhoneSheet>
    }
    .into_any()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The CloudLess folder is only sent once it is known; loading and a
    /// failed lookup are reasons, never a path.
    #[test]
    fn default_dir_needs_a_resolved_folder() {
        assert_eq!(
            default_dir_result(&LoadState::Ready("/d/CloudLess".into())),
            Ok("/d/CloudLess".to_string())
        );
        assert_eq!(
            default_dir_result(&LoadState::Failed("no folder".into())),
            Err("no folder".to_string())
        );
        assert!(default_dir_result(&LoadState::Loading).is_err());
    }

    /// The warning index really is the Overwrite choice.
    #[test]
    fn overwrite_index_is_overwrite() {
        assert_eq!(OVERWRITE_CHOICES[OVERWRITE_INDEX].1, "overwrite");
    }
}
