//! The "Photos & videos" card on the Backups tab and its sheet (Android).
//!
//! The card opens a sheet listing the phone's camera, pictures and movies
//! folders that exist (`list_photo_folders`), each with its item count and
//! size and ticked by default, plus the storage choice of Add folder.
//! "Back up these folders" creates one ordinary backup folder per ticked
//! folder, with the preset's default exclusions. The plan's folder limit is
//! said before saving and the server's limit answer stops the run; the sheet
//! then says which folders were not added. Without "All files access" the
//! shared access sheet is shown first. On iOS the card is replaced by one
//! sentence; desktop shows neither. The card hides once every folder it
//! would offer is already backed up, or when the phone has none of them. The rules live in
//! [`crate::mobile::photos_preset`].

use api_types::backup_config::CreateBackupConfigUiRequest;
use api_types::phone_media::MediaFolder;
use api_types::remote_storage::RemoteStorageSummary;
use leptos::prelude::*;
use shared_ui::dialog::SheetSnap;
use uuid::Uuid;
use wasm_bindgen_futures::spawn_local;

use crate::components::common::{TauriClientError, tauri_invoke_no_args};
use crate::components::main_layout::backup_config_actions::create_backup_config_typed;
use crate::components::plan_limits::use_plan_limits;
use crate::mobile::backups_store::BackupsStore;
use crate::mobile::copy::{
    ADD_FOLDER_NO_STORAGE, ADD_FOLDER_STORAGE_LABEL, LeafMode, PHOTOS_ALREADY_ADDED,
    PHOTOS_CARD_ACTION, PHOTOS_CARD_BODY, PHOTOS_DONE, PHOTOS_EXCLUSIONS_NOTE,
    PHOTOS_FOLDERS_LABEL, PHOTOS_IOS_NOTE, PHOTOS_LIST_ERROR, PHOTOS_LOCATION_REASON,
    PHOTOS_NONE_FOUND, PHOTOS_NONE_SELECTED, PHOTOS_SHEET_LEAD, PHOTOS_SUBMIT, PHOTOS_SUBMIT_BUSY,
    PHOTOS_TITLE, for_phone, photo_folder_size_text, photos_outcome_lines, photos_room_note,
};
use crate::mobile::files_store::FilesStore;
use crate::mobile::flow::FlowError;
use crate::mobile::folder_access::{FolderAccess, folder_access_status, pick_gate};
use crate::mobile::folder_access_sheet::{AccessSheet, FolderAccessSheet};
use crate::mobile::media_location::{MediaLocationUi, request_media_location};
use crate::mobile::media_location_watch::MediaLocationWatch;
use crate::mobile::path_label::PathLabel;
use crate::mobile::photos_preset::{
    CreateFailure, PhotoChoice, PresetCheck, PresetOutcome, initially_selected, kind_label,
    photo_choices, photo_exclusions, photos_card_shown, preset_display_name, record_create_result,
    room_for_folders, split_by_room,
};
use crate::mobile::screens::add_folder::{StorageChoice, load_storage_choices};
use crate::mobile::screens::backups::this_phone_folders;
use crate::mobile::shell::PhoneSheet;
use crate::state::{LoadState, SessionInfo, SessionSignal};

/// What the Backups tab shows for the preset on `platform`: the card on
/// Android, the "coming later" sentence on iOS, nothing elsewhere (desktop,
/// and a phone preview in a desktop window).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PhotosEntry {
    /// The "Photos & videos" card.
    Card,
    /// [`PHOTOS_IOS_NOTE`].
    IosNote,
    /// Nothing.
    Hidden,
}

/// Picks [`PhotosEntry`] from the session's platform name.
pub(crate) fn photos_entry(platform: &str) -> PhotosEntry {
    match platform {
        "android" => PhotosEntry::Card,
        "ios" => PhotosEntry::IosNote,
        _ => PhotosEntry::Hidden,
    }
}

/// Maps a create failure to the preset's rule: the plan's folder limit
/// stops the run; anything else is shown in phone wording.
fn create_failure(e: TauriClientError) -> CreateFailure {
    match e {
        TauriClientError::LimitReached { .. } => CreateFailure::LimitReached,
        other => CreateFailure::Other(for_phone(other.user_message())),
    }
}

/// The preset card (Android) or the iOS sentence, with the sheet.
#[component]
pub fn PhotosEntryPoint() -> impl IntoView {
    let Some((session, _)) = use_context::<SessionSignal>() else {
        leptos::logging::error!("PhotosEntryPoint: context missing");
        return ().into_any();
    };
    match photos_entry(&session.with_untracked(|s| s.device_platform.clone())) {
        PhotosEntry::Card => view! { <PhotosCard /> }.into_any(),
        PhotosEntry::IosNote => view! {
            <p class="mob-hint" data-testid="mobile-photos-ios-note">{PHOTOS_IOS_NOTE}</p>
        }
        .into_any(),
        PhotosEntry::Hidden => ().into_any(),
    }
}

/// Checks which folders the preset would offer: lists them when "All
/// files access" is on, else records that it is off. A failed listing is
/// logged and kept as [`PresetCheck::Failed`] (the card stays).
async fn check_preset_folders() -> PresetCheck {
    match folder_access_status(false).await {
        FolderAccess::Allowed => {
            match tauri_invoke_no_args::<Vec<MediaFolder>>("list_photo_folders").await {
                Ok(found) => PresetCheck::Found(found),
                Err(e) => {
                    leptos::logging::warn!("list_photo_folders failed: {}", e.user_message());
                    PresetCheck::Failed
                }
            }
        }
        FolderAccess::NotAsked | FolderAccess::Denied => PresetCheck::AccessOff,
    }
}

/// This phone's saved folder paths (empty until the folders load). Tracks
/// the folders and the session when read inside a reactive scope.
fn this_phone_paths(store: FilesStore, session: ReadSignal<SessionInfo>) -> Vec<String> {
    let me = session.with(|s| s.physical_device_id.clone());
    store.configs.with(|c| {
        c.ready()
            .map(|configs| {
                this_phone_folders(configs, &me)
                    .into_iter()
                    .map(|c| c.source_directory)
                    .collect()
            })
            .unwrap_or_default()
    })
}

/// The Android card: checks folder access, then opens [`PhotosSheet`].
/// Hidden while it has nothing to offer ([`photos_card_shown`]); the sheet
/// is kept mounted outside that rule, so a result it shows stays. The
/// photo location notice is the folder list's, not the card's.
#[component]
fn PhotosCard() -> impl IntoView {
    let (Some(store), Some((session, _))) =
        (FilesStore::from_context(), use_context::<SessionSignal>())
    else {
        leptos::logging::error!("PhotosCard: context missing");
        return ().into_any();
    };
    let check = RwSignal::new(PresetCheck::Pending);
    let run_check = move || {
        spawn_local(async move {
            let found = check_preset_folders().await;
            let _ = check.try_set(found);
        })
    };
    run_check();
    // Reactive on the saved folders, so adding the last offered folder
    // (here or through Add folder) hides the card.
    let shown = move || check.with(|c| photos_card_shown(c, &this_phone_paths(store, session)));
    let open = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    // Back from the system screen with access on: go on to the sheet.
    let access = AccessSheet::new(Some(Callback::new(move |()| open.set(true))));
    // Closing the sheet: list again if access was off when the card was
    // checked (it is on now that the sheet was shown).
    let on_close = Callback::new(move |()| {
        open.set(false);
        if check.with_untracked(|c| *c == PresetCheck::AccessOff) {
            run_check();
        }
    });

    let on_tap = move |_| {
        error.set(None);
        spawn_local(async move {
            match folder_access_status(false).await {
                FolderAccess::Allowed => {
                    let _ = open.try_set(true);
                }
                other => access.show(pick_gate(other)),
            }
        });
    };

    view! {
        {move || shown().then(|| view! {
            <button
                type="button"
                class="mob-card mob-card-button"
                data-testid="mobile-photos-card"
                on:click=on_tap
            >
                <span class="mob-row-text">
                    <span class="mob-card-title">{PHOTOS_TITLE}</span>
                    <span class="mob-row-detail">{PHOTOS_CARD_BODY}</span>
                </span>
                <span class="mob-card-action">{PHOTOS_CARD_ACTION}</span>
            </button>
        })}
        {move || error.get().map(|m| view! { <FlowError message=m /> })}
        {move || open.get().then(|| view! { <PhotosSheet on_close=on_close /> })}
        <FolderAccessSheet sheet=access on_error=Callback::new(move |m: String| error.set(Some(m))) />
    }
    .into_any()
}

/// The sheet: found folders with ticks, the storage, the limit note, and
/// "Back up these folders". Mounted only while open.
#[component]
fn PhotosSheet(
    /// Unmounts the sheet.
    on_close: Callback<()>,
) -> impl IntoView {
    let (Some(store), Some(backups), Some((session, set_session))) = (
        FilesStore::from_context(),
        BackupsStore::from_context(),
        use_context::<SessionSignal>(),
    ) else {
        leptos::logging::error!("PhotosSheet: context missing");
        return ().into_any();
    };
    let limits = use_plan_limits();
    let location = MediaLocationWatch::from_context();
    // Whether the photo location permission is asked on "Back up these
    // folders" (once, never asked before; the folders are photo folders).
    let ask_location = move || location.is_some_and(|w| w.ui() == MediaLocationUi::AskOnSubmit);

    let choices = RwSignal::new(LoadState::<Vec<PhotoChoice>>::Loading);
    let selected = RwSignal::new(Vec::<String>::new());
    let storages = RwSignal::new(LoadState::<Vec<RemoteStorageSummary>>::Loading);
    let storage = RwSignal::new(None::<Uuid>);
    let saving = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let outcome = RwSignal::new(None::<PresetOutcome>);

    // This phone's saved folder paths, so a folder is not offered twice.
    let existing_paths = move || untrack(|| this_phone_paths(store, session));

    let load_folders = move || {
        choices.set(LoadState::Loading);
        spawn_local(async move {
            let result = tauri_invoke_no_args::<Vec<MediaFolder>>("list_photo_folders")
                .await
                .map(|found| photo_choices(found, &existing_paths()))
                .map_err(|e| format!("{PHOTOS_LIST_ERROR} {}", for_phone(e.user_message())));
            let state = LoadState::from_result(result);
            if let Some(list) = state.ready() {
                let _ = selected.try_set(initially_selected(list));
            }
            let _ = choices.try_set(state);
        });
    };
    load_folders();
    let load_storages =
        move || load_storage_choices(storages, storage, session.with_untracked(|s| s.storage_id));
    load_storages();

    // The ticked folders, in list order, as (path, display name).
    let chosen = move || {
        choices.with(|c| {
            c.ready()
                .map(|list| {
                    selected.with(|sel| {
                        list.iter()
                            .filter(|c| !c.already_added && sel.contains(&c.folder.path))
                            .map(|c| (c.folder.path.clone(), preset_display_name(&c.folder)))
                            .collect::<Vec<_>>()
                    })
                })
                .unwrap_or_default()
        })
    };
    // How many more folders the plan allows (the server counts the whole
    // account's folders, unreadable ones too). None = no known limit.
    let room = move || {
        let count = store.configs.with(|c| c.ready().map(Vec::len).unwrap_or(0))
            + backups
                .unreadable
                .with(|u| u.ready().map(Vec::len).unwrap_or(0));
        limits.with(|l| room_for_folders(l.as_ref(), count))
    };
    let room_note = move || {
        let room = room()?;
        let (_, left_out) = split_by_room(chosen(), Some(room));
        (!left_out.is_empty()).then(|| {
            let names: Vec<String> = left_out.into_iter().map(|(_, n)| n).collect();
            photos_room_note(room, &names)
        })
    };

    let on_save = move |_| {
        if saving.get_untracked() {
            return;
        }
        let picked = chosen();
        if picked.is_empty() {
            error.set(Some(PHOTOS_NONE_SELECTED.to_string()));
            return;
        }
        let (Some(storage_id), Some(local_device_id)) = (
            storage.get_untracked(),
            session.with_untracked(|s| s.local_device_id),
        ) else {
            error.set(Some(ADD_FOLDER_NO_STORAGE.to_string()));
            return;
        };
        let (fits, over) = split_by_room(picked, room());
        let ask_first = untrack(ask_location);
        error.set(None);
        saving.set(true);
        spawn_local(async move {
            // After "All files access" (checked before the sheet opened):
            // the photo location question, once. Any answer, or a failed
            // request, goes on to the backup.
            if ask_first {
                let answer = request_media_location().await;
                if let (Some(watch), Some(_)) = (location, answer) {
                    watch.set(answer);
                }
            }
            let mut result = PresetOutcome::default();
            let mut go_on = true;
            for (path, name) in fits {
                if !go_on {
                    result.over_limit.push(name);
                    continue;
                }
                let req = CreateBackupConfigUiRequest {
                    storage_id,
                    display_name: name.clone(),
                    local_device_id,
                    source_directory: path.clone(),
                    cleanup_type: Default::default(),
                    exclusion_config: photo_exclusions(),
                };
                let created = create_backup_config_typed(req)
                    .await
                    .map_err(create_failure);
                if let Ok(id) = &created {
                    // The first folder of a phone becomes its session folder,
                    // as Add folder does.
                    let id = *id;
                    let _ = set_session.try_update(|s| {
                        if s.config_id.is_none() {
                            s.config_id = Some(id);
                            s.source_directory = Some(path.clone());
                            s.storage_configured = true;
                        }
                    });
                }
                go_on = record_create_result(&mut result, name, created);
            }
            result.over_limit.extend(over.into_iter().map(|(_, n)| n));
            if !result.added.is_empty() {
                store.load_configs();
            }
            let _ = saving.try_set(false);
            if result.all_added() {
                on_close.run(());
            } else {
                let _ = outcome.try_set(Some(result));
            }
        });
    };

    let folder_rows = move || {
        match choices.get() {
        LoadState::Loading => view! {
            <div class="mob-skeleton-card" aria-busy="true" data-testid="mobile-photos-loading">
                <span class="mob-skeleton-line"></span>
                <span class="mob-skeleton-line mob-skeleton-short"></span>
            </div>
        }
        .into_any(),
        LoadState::Failed(message) => view! {
            <FlowError message=message on_retry=Callback::new(move |()| load_folders()) />
        }
        .into_any(),
        LoadState::Ready(list) if list.is_empty() => {
            view! { <p class="mob-hint" data-testid="mobile-photos-none">{PHOTOS_NONE_FOUND}</p> }
                .into_any()
        }
        LoadState::Ready(list) => view! {
            <div class="mob-list" role="group" aria-label=PHOTOS_FOLDERS_LABEL>
                {list.into_iter().map(|c| view! { <PhotoRow choice=c selected=selected /> }).collect_view()}
            </div>
            <p class="mob-hint">{PHOTOS_EXCLUSIONS_NOTE}</p>
        }
        .into_any(),
    }
    };

    let body = move || {
        match outcome.get() {
        Some(done) => view! {
            <div class="mob-sheet-stack" data-testid="mobile-photos-outcome" role="status">
                {photos_outcome_lines(&done.added, &done.over_limit, &done.failed)
                    .into_iter()
                    .map(|line| view! { <p class="mob-flow-lead">{line}</p> })
                    .collect_view()}
            </div>
        }
        .into_any(),
        None => view! {
            <div class="mob-sheet-stack" data-testid="mobile-photos-sheet">
                <p class="mob-flow-lead">{PHOTOS_SHEET_LEAD}</p>
                {folder_rows}
                <p class="mob-label" id="photos-storage-head">{ADD_FOLDER_STORAGE_LABEL}</p>
                <StorageChoice
                    storages=storages
                    storage=storage
                    on_retry=Callback::new(move |()| load_storages())
                    labelledby="photos-storage-head"
                    testid="mobile-photos-storage"
                />
                {move || room_note().map(|note| view! {
                    <p class="mob-status mob-status-warning" role="status" data-testid="mobile-photos-room">{note}</p>
                })}
            </div>
        }
        .into_any(),
    }
    };

    // Pinned under the scrolling body, so the action shows at any sheet
    // height and folder count (as Copy path in the path sheet): the
    // location sentence, a save error and "Back up these folders"; Done
    // once the sheet shows what happened.
    let footer = move || {
        match outcome.with(Option::is_some) {
        true => view! {
            <button
                type="button"
                class="mob-btn mob-btn-primary"
                data-testid="mobile-photos-done"
                on:click=move |_| on_close.run(())
            >
                {PHOTOS_DONE}
            </button>
        }
        .into_any(),
        false => view! {
            {move || error.get().map(|m| view! { <FlowError message=m /> })}
            {move || ask_location().then(|| view! {
                <p class="mob-hint" data-testid="mobile-photos-location-reason">{PHOTOS_LOCATION_REASON}</p>
            })}
            <button
                type="button"
                class="mob-btn mob-btn-primary"
                data-testid="mobile-photos-submit"
                disabled=move || saving.get() || choices.with(|c| c.ready().is_none())
                on:click=on_save
            >
                {move || if saving.get() { PHOTOS_SUBMIT_BUSY } else { PHOTOS_SUBMIT }}
            </button>
        }
        .into_any(),
    }
    };

    // Opens expanded: at half height a 360x640 screen leaves about 130 px
    // above the footer, too little to see the folders before saving.
    view! {
        <PhoneSheet
            title=PHOTOS_TITLE
            on_close=on_close
            initial_snap=SheetSnap::Full
            footer=move || view! { {footer} }
        >
            {body}
        </PhoneSheet>
    }
    .into_any()
}

/// One found folder: a tick button with its label and size, and the path
/// line under it (a sibling button that opens the full path). A folder this
/// phone already backs up is shown without a tick.
#[component]
fn PhotoRow(
    /// The folder and whether it is already backed up.
    choice: PhotoChoice,
    /// Ticked folder paths.
    selected: RwSignal<Vec<String>>,
) -> impl IntoView {
    let path = choice.folder.path.clone();
    let label = kind_label(choice.folder.kind);
    let size = choice.folder.size;
    let detail = if choice.already_added {
        PHOTOS_ALREADY_ADDED.to_string()
    } else {
        photo_folder_size_text(size.files, size.bytes, size.capped)
    };
    let name = preset_display_name(&choice.folder);
    let checked = {
        let path = path.clone();
        move || selected.with(|s| s.contains(&path))
    };
    let toggle = {
        let path = path.clone();
        move |_| {
            selected.update(|s| {
                if let Some(i) = s.iter().position(|p| *p == path) {
                    s.remove(i);
                } else {
                    s.push(path.clone());
                }
            })
        }
    };
    let main = if choice.already_added {
        view! {
            <span class="mob-row-main">
                <span class="mob-row-text">
                    <span class="mob-row-label">{label}</span>
                    <span class="mob-row-detail">{detail}</span>
                </span>
            </span>
        }
        .into_any()
    } else {
        let checked_attr = checked.clone();
        view! {
            <button
                type="button"
                class="mob-row-main"
                role="checkbox"
                aria-checked=move || checked_attr().to_string()
                data-testid="mobile-photos-folder"
                on:click=toggle
            >
                <span class="mob-check-box" aria-hidden="true">
                    {move || if checked() { "\u{2713}" } else { "" }}
                </span>
                <span class="mob-row-text">
                    <span class="mob-row-label">{label}</span>
                    <span class="mob-row-detail">{detail}</span>
                </span>
            </button>
        }
        .into_any()
    };
    view! {
        <div class="mob-row mob-row-tall" data-testid="mobile-photos-row">
            <div class="mob-row-stack">
                {main}
                <PathLabel path=path name=name leaf=LeafMode::Omit />
            </div>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The card is Android only; iOS gets the one sentence; desktop (and a
    /// phone preview in a desktop window) gets nothing.
    #[test]
    fn entry_depends_on_the_platform() {
        assert_eq!(photos_entry("android"), PhotosEntry::Card);
        assert_eq!(photos_entry("ios"), PhotosEntry::IosNote);
        for desktop in ["macos", "windows", "linux", ""] {
            assert_eq!(photos_entry(desktop), PhotosEntry::Hidden, "{desktop}");
        }
    }

    /// The server's limit answer stops the run; other errors keep their
    /// message (in phone wording) and the run goes on.
    #[test]
    fn create_failures_map_to_the_preset_rule() {
        // The server's limit answer, as the Tauri side sends it.
        use serde::Deserialize;
        let limit = TauriClientError::deserialize(serde::de::value::MapDeserializer::<
            _,
            serde::de::value::Error,
        >::new(
            [
                ("code", "limit_reached"),
                ("message", "Your plan allows 3 backup folders."),
            ]
            .into_iter(),
        ))
        .expect("decodes");
        assert_eq!(create_failure(limit), CreateFailure::LimitReached);
        // Any other error keeps the phone wording of its message (here the
        // fixed "can't reach" line a network error shows on the phone).
        let other = TauriClientError::Network {
            message: "No connection".into(),
        };
        let expected = for_phone(other.user_message());
        assert_eq!(create_failure(other), CreateFailure::Other(expected));
    }

    /// The card is an offer, not a problem: it uses the neutral card style,
    /// D1: "Back up these folders", the location sentence and a save error
    /// sit in the sheet's pinned footer, not in the scrolling body, so the
    /// button is on screen at the default height with any number of
    /// folders; the body keeps the folder list and the storage choice.
    #[test]
    fn submit_is_pinned_under_the_folder_list() {
        let src = include_str!("photos_card.rs");
        let sheet = &src[src.find("fn PhotosSheet(").unwrap_or(0)..];
        let sheet = &sheet[..sheet.find("fn PhotoRow(").unwrap_or(sheet.len())];
        let foot = sheet.find("let footer = move ||").expect("a footer");
        let body = sheet.find("let body = move ||").expect("a body");
        let footer = &sheet[foot..];
        let body_src = &sheet[body..foot];
        for testid in [
            "mobile-photos-submit",
            "mobile-photos-location-reason",
            "mobile-photos-done",
        ] {
            assert!(footer.contains(testid), "{testid} is in the footer");
            assert!(!body_src.contains(testid), "{testid} is not in the body");
        }
        assert!(
            footer.contains("<FlowError message=m />"),
            "save errors show by the button"
        );
        assert!(body_src.contains("{folder_rows}") && body_src.contains("<StorageChoice"));
        assert!(
            sheet.contains("footer=move ||"),
            "the footer is passed to the sheet"
        );
        assert!(sheet.contains("initial_snap=SheetSnap::Full"));
    }

    /// never the amber banner kept for warnings (unreadable folders).
    #[test]
    fn card_uses_the_neutral_style() {
        let src = include_str!("photos_card.rs");
        let banner = ["mob-", "banner"].concat();
        assert!(!src.contains(&banner), "no amber banner classes");
        assert!(src.contains(r#"class="mob-card mob-card-button""#));
        let css = include_str!("../../../input-mobile.css");
        let start = css.find(".mob-card-button {").expect("neutral card rule");
        let rule = &css[start..start + css[start..].find('}').expect("rule ends")];
        assert!(!rule.contains("warning"), "no warning colours: {rule}");
    }

    /// Source guard: the phone preset reads limits through the read-only
    /// cache (never `get_capabilities`, which can stop the scheduler) and
    /// never links to an upgrade page (lint rule 12 covers the words).
    #[test]
    fn reads_limits_without_side_effects() {
        let src = include_str!("photos_card.rs");
        let get_caps = ["(\"get_", "capabilities\")"].concat();
        assert!(!src.contains(&get_caps));
        assert!(src.contains("use_plan_limits()"));
    }
}
