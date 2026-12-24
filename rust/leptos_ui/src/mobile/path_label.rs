//! The phone's one way to show a folder or file path (Fix Q).
//!
//! Full sandbox and document-tree paths are too long for a phone row. A
//! [`PathLabel`] shows the short location ([`short_location_text`]: the
//! friendly root and the last two folder parts) as an underlined button.
//! Tapping it opens a [`PhoneSheet`] with the name, the full friendly
//! location and the path exactly as saved, which the user can select or
//! copy. Every phone screen that shows a folder or file path uses it, so
//! the rows look and behave the same everywhere.

use leptos::prelude::*;
use shared_ui::dialog::SheetSnap;
use wasm_bindgen_futures::spawn_local;

use crate::components::recovery_key_flow::copy_text_to_clipboard;
use crate::mobile::copy::{
    FOLDER_NONE, LOCATION_SEPARATOR, LeafMode, PATH_COPIED, PATH_COPY, PATH_COPY_FAILED,
    PATH_FILE_LABEL, PATH_FOLDER_LABEL, PATH_LOCATION_LABEL, PATH_SHEET_TITLE, PATH_SHOW_FULL,
    PATH_STORED_LABEL, friendly_location, session_platform, short_location_text,
};
use crate::mobile::files_model::file_name;
use crate::mobile::restore_model::PhonePlatform;
use crate::mobile::shell::PhoneSheet;

/// Whether the path names a folder or a file: only the sheet's label for
/// the name changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PathKind {
    /// A backed-up folder (the default).
    #[default]
    Folder,
    /// A single file, such as a restored file.
    File,
}

/// Everything a [`PathLabel`] and its sheet show, worked out once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathDetails {
    /// The folder's display name, or the file's name.
    pub name: String,
    /// The tappable second line: [`short_location_text`].
    pub short: String,
    /// The whole friendly location ([`friendly_location`]).
    pub friendly: String,
    /// The path exactly as saved, for reading and copying.
    pub stored: String,
}

/// The texts for `stored`: `name` when given and not blank, else the leaf
/// name ([`leaf_name`]).
///
/// `leaf` is what the caller asks for the short line. [`LeafMode::Omit`] is
/// only honoured when the name really is the leaf's name (compared without
/// case or surrounding spaces): a folder renamed "Holiday" whose folder is
/// ".../2024/Goa" keeps "Goa" on its line, since the title doesn't show it.
pub fn path_details(
    stored: &str,
    name: Option<&str>,
    platform: PhonePlatform,
    leaf: LeafMode,
) -> PathDetails {
    let friendly = friendly_location(stored, platform);
    let leaf_text = leaf_name(stored, &friendly);
    let name = name
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map_or_else(|| leaf_text.clone(), str::to_string);
    let leaf = match leaf {
        LeafMode::Omit if name.to_lowercase() == leaf_text.trim().to_lowercase() => LeafMode::Omit,
        _ => LeafMode::Keep,
    };
    PathDetails {
        name,
        short: short_location_text(stored, platform, leaf),
        friendly,
        stored: stored.to_string(),
    }
}

/// The name of the path's last part: the last part of the friendly
/// location when a rule maps the path ("On My iPhone" for that folder
/// itself, "Camera" for `…/DCIM/Camera`), else the last part of the path
/// (split on '/' and '\\'), else the whole stored path.
fn leaf_name(stored: &str, friendly: &str) -> String {
    let last = if friendly != stored {
        friendly
            .rsplit(LOCATION_SEPARATOR)
            .next()
            .unwrap_or(friendly)
    } else {
        let trimmed = file_name(stored.trim_end_matches(['/', '\\']));
        trimmed.rsplit('\\').next().unwrap_or(trimmed)
    };
    if last.is_empty() { stored } else { last }.to_string()
}

/// Characters of sheet text that fit on one line at the narrowest phone
/// width the app supports (360 CSS px less the sheet's 16 px sides), kept
/// low so a long path rounds up to more lines, not fewer.
const SHEET_LINE_CHARS: usize = 38;

/// Lines of name, location and saved path that fit at half height on a
/// 360x640 screen, under their three labels and above the pinned Copy path
/// button (Fix T).
const HALF_SHEET_TEXT_LINES: usize = 4;

/// Where the path sheet opens (Fix T): at half height when its texts fit
/// there, else expanded. Copy path is pinned under the scrolling body
/// either way, so this only saves a scroll; a wrong guess never hides it.
pub fn path_sheet_snap(details: &PathDetails) -> SheetSnap {
    let lines: usize = [&details.name, &details.friendly, &details.stored]
        .iter()
        .map(|text| text.chars().count().div_ceil(SHEET_LINE_CHARS).max(1))
        .sum();
    if lines > HALF_SHEET_TEXT_LINES {
        SheetSnap::Full
    } else {
        SheetSnap::Half
    }
}

/// What the last Copy path tap did, while the sheet is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyResult {
    /// Not copied yet in this opening of the sheet.
    NotCopied,
    /// The clipboard took the path.
    Copied,
    /// The clipboard refused; the user can select the text instead.
    Failed,
}

/// The sheet of one [`PathLabel`]: closed, or open with the last copy
/// result. Kept as plain data so the host tests can drive it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PathSheet {
    /// Only the short line shows.
    #[default]
    Closed,
    /// The sheet shows; each opening starts with nothing copied.
    Open(CopyResult),
}

impl PathSheet {
    /// A tap on the short line.
    pub fn open(self) -> Self {
        PathSheet::Open(CopyResult::NotCopied)
    }

    /// Close button, drag, backdrop, Escape or back.
    pub fn close(self) -> Self {
        PathSheet::Closed
    }

    /// A copy finished with `ok`. A copy that finishes after the sheet
    /// closed changes nothing (the sheet stays closed).
    pub fn copied(self, ok: bool) -> Self {
        match self {
            PathSheet::Closed => PathSheet::Closed,
            PathSheet::Open(_) if ok => PathSheet::Open(CopyResult::Copied),
            PathSheet::Open(_) => PathSheet::Open(CopyResult::Failed),
        }
    }

    /// Whether the sheet shows.
    pub fn is_open(self) -> bool {
        matches!(self, PathSheet::Open(_))
    }

    /// The note under Copy path, if any.
    pub fn copy_note(self) -> Option<&'static str> {
        match self {
            PathSheet::Open(CopyResult::Copied) => Some(PATH_COPIED),
            PathSheet::Open(CopyResult::Failed) => Some(PATH_COPY_FAILED),
            _ => None,
        }
    }
}

/// The sheet's label over the name.
pub fn name_label(kind: PathKind) -> &'static str {
    match kind {
        PathKind::Folder => PATH_FOLDER_LABEL,
        PathKind::File => PATH_FILE_LABEL,
    }
}

/// A folder or file path on a phone screen: the short location as a
/// 44 px tall underlined button ("Show full path"), and the sheet with the
/// whole path it opens.
#[component]
pub fn PathLabel(
    /// The path exactly as saved (never shown changed in the sheet).
    #[prop(into)]
    path: String,
    /// The folder's display name; the last part of the path when not given.
    #[prop(optional, into)]
    name: Option<String>,
    /// Folder (default) or file.
    #[prop(optional)]
    kind: PathKind,
    /// Whose naming rules apply; this phone's when not given. The Files tab
    /// passes the owning device's platform.
    #[prop(optional)]
    platform: Option<PhonePlatform>,
    /// `data-testid` of the button.
    #[prop(optional)]
    testid: Option<&'static str>,
    /// [`LeafMode::Omit`] where the title right above shows the folder's
    /// name (Fix S), so the line shows only where it sits. Keep (default)
    /// elsewhere. See [`path_details`] for when Omit is not honoured.
    #[prop(optional)]
    leaf: LeafMode,
) -> impl IntoView {
    let platform = platform.unwrap_or_else(session_platform);
    let details = StoredValue::new(path_details(&path, name.as_deref(), platform, leaf));
    let sheet = RwSignal::new(PathSheet::Closed);
    let close = Callback::new(move |()| sheet.update(|s| *s = s.close()));
    let copy = move |_| {
        let text = details.with_value(|d| d.stored.clone());
        spawn_local(async move {
            // A path is not a secret: copied through the web clipboard and
            // never cleared. The phone's 60 s clipboard clear
            // (`copy_sensitive_text`) is for the recovery key only.
            let ok = copy_text_to_clipboard(&text).await;
            if !ok {
                leptos::logging::warn!("Copy path: the clipboard refused the write");
            }
            let _ = sheet.try_update(|s| *s = s.copied(ok));
        });
    };

    view! {
        <button
            type="button"
            class="mob-path-label"
            aria-label=PATH_SHOW_FULL
            aria-haspopup="dialog"
            data-testid=testid.unwrap_or("mobile-path-label")
            on:click=move |_| sheet.update(|s| *s = s.open())
        >
            <span class="mob-path-label-text">{details.with_value(|d| d.short.clone())}</span>
        </button>
        {move || sheet.get().is_open().then(|| view! {
            // The details scroll in the sheet's body; Copy path and its note
            // sit in the pinned footer, so they show at the default height
            // however long the path is (Fix T).
            <PhoneSheet
                title=PATH_SHEET_TITLE
                on_close=close
                initial_snap=details.with_value(path_sheet_snap)
                footer=move || view! {
                    <button
                        type="button"
                        class="mob-btn mob-btn-secondary"
                        data-testid="mobile-path-copy"
                        on:click=copy
                    >
                        {PATH_COPY}
                    </button>
                    {move || sheet.get().copy_note().map(|note| view! {
                        <p class="mob-hint" role="status">{note}</p>
                    })}
                }
            >
                <div class="mob-sheet-stack mob-path-sheet" data-testid="mobile-path-sheet">
                    <div>
                        <p class="mob-label">{name_label(kind)}</p>
                        <p class="mob-wrap">{details.with_value(|d| d.name.clone())}</p>
                    </div>
                    <div>
                        <p class="mob-label">{PATH_LOCATION_LABEL}</p>
                        <p class="mob-wrap">{details.with_value(|d| d.friendly.clone())}</p>
                    </div>
                    <div>
                        <p class="mob-label">{PATH_STORED_LABEL}</p>
                        <p class="mob-path-stored" data-testid="mobile-path-stored">
                            {details.with_value(|d| d.stored.clone())}
                        </p>
                    </div>
                </div>
            </PhoneSheet>
        })}
    }
}

/// The folder field of Setup's folder step and Add folder: "No folder
/// selected", or the chosen folder's name on one line with its
/// [`PathLabel`] under it.
#[component]
pub fn ChosenFolder(
    /// The picked folder's path as saved; empty before a pick.
    #[prop(into)]
    path: Signal<String>,
    /// Whose naming rules apply; this phone's when not given.
    #[prop(optional)]
    platform: Option<PhonePlatform>,
    /// `data-testid` of the field.
    testid: &'static str,
) -> impl IntoView {
    let platform = platform.unwrap_or_else(session_platform);
    move || {
        let path = path.get();
        if path.is_empty() {
            return view! { <p class="mob-card mob-card-title" data-testid=testid>{FOLDER_NONE}</p> }
                .into_any();
        }
        let name = path_details(&path, None, platform, LeafMode::Keep).name;
        view! {
            <div class="mob-card" data-testid=testid>
                <p class="mob-card-title mob-truncate">{name}</p>
                // The title is the folder's own name: the line shows its parents.
                <PathLabel path=path platform=platform leaf=LeafMode::Omit />
            </div>
        }
        .into_any()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The sheet starts closed, opens on a tap with nothing copied, and
    /// closes again; reopening forgets the last copy note.
    #[test]
    fn sheet_opens_and_closes() {
        let sheet = PathSheet::default();
        assert_eq!(sheet, PathSheet::Closed);
        assert!(!sheet.is_open());
        assert_eq!(sheet.copy_note(), None);

        let open = sheet.open();
        assert_eq!(open, PathSheet::Open(CopyResult::NotCopied));
        assert!(open.is_open());
        assert_eq!(open.copy_note(), None);

        let copied = open.copied(true);
        assert_eq!(copied.copy_note(), Some(PATH_COPIED));
        let closed = copied.close();
        assert!(!closed.is_open());
        assert_eq!(
            closed.open().copy_note(),
            None,
            "a new opening has no old note"
        );
    }

    /// A refused copy says so and points at selecting the text; a copy that
    /// finishes after the sheet closed does not reopen it.
    #[test]
    fn copy_results() {
        let failed = PathSheet::Closed.open().copied(false);
        assert_eq!(failed, PathSheet::Open(CopyResult::Failed));
        assert_eq!(failed.copy_note(), Some(PATH_COPY_FAILED));
        assert_eq!(failed.copied(true).copy_note(), Some(PATH_COPIED));
        assert_eq!(PathSheet::Closed.copied(true), PathSheet::Closed);
    }

    /// The sheet shows the name in full, the whole friendly location and
    /// the stored path unchanged; the row shows the short form.
    #[test]
    fn details_of_an_iphone_folder() {
        let stored = "/private/var/mobile/Containers/Shared/AppGroup/0F6B/File Provider Storage/Work/Scans/2024/";
        let d = path_details(
            stored,
            Some("Scans from the office, 2024"),
            PhonePlatform::Ios,
            LeafMode::Omit,
        );
        assert_eq!(d.name, "Scans from the office, 2024");
        // Omit asked, but the title isn't "2024": the leaf stays on the line.
        assert_eq!(
            d.short,
            "On My iPhone \u{203a} \u{2026} \u{203a} Scans \u{203a} 2024"
        );
        assert_eq!(
            d.friendly,
            "On My iPhone \u{203a} Work \u{203a} Scans \u{203a} 2024"
        );
        assert_eq!(d.stored, stored, "the saved path is shown exactly as saved");
    }

    /// Without a name (a restored file) the sheet names the last part of
    /// the path, for '/' and '\' paths; a blank name counts as none.
    #[test]
    fn details_name_falls_back_to_the_last_part() {
        let file = path_details(
            "/storage/emulated/0/Download/CloudLess/a.pdf",
            None,
            PhonePlatform::Android,
            LeafMode::Keep,
        );
        assert_eq!(file.name, "a.pdf");
        assert_eq!(
            file.short,
            "Internal storage \u{203a} \u{2026} \u{203a} CloudLess \u{203a} a.pdf"
        );
        let windows = path_details(
            "C:\\Users\\me\\Pictures\\",
            Some("  "),
            PhonePlatform::Other,
            LeafMode::Keep,
        );
        // A picked "On My iPhone" itself is named by its friendly root.
        let root = "/private/var/mobile/Containers/Shared/AppGroup/0F6B/File Provider Storage";
        assert_eq!(
            path_details(root, None, PhonePlatform::Ios, LeafMode::Keep).name,
            "On My iPhone"
        );
        assert_eq!(windows.name, "Pictures");
        assert_eq!(
            path_details("/", None, PhonePlatform::Other, LeafMode::Keep).name,
            "/"
        );
    }

    /// Fix S: under a title that is the folder's own name (any case, extra
    /// spaces) the line leaves the name out and shows the two parents;
    /// with no name given the title is the leaf, so Omit applies too. Keep
    /// is unchanged.
    #[test]
    fn omit_drops_the_leaf_only_when_the_title_shows_it() {
        let stored = "/private/var/mobile/Containers/Shared/AppGroup/0F6B/File Provider Storage/Pictures/Family Photos/2024/Goa Trip";
        let parents = "On My iPhone \u{203a} \u{2026} \u{203a} Family Photos \u{203a} 2024";
        let with_leaf = "On My iPhone \u{203a} \u{2026} \u{203a} 2024 \u{203a} Goa Trip";
        let short =
            |name: Option<&str>, leaf| path_details(stored, name, PhonePlatform::Ios, leaf).short;
        assert_eq!(short(Some("Goa Trip"), LeafMode::Omit), parents);
        assert_eq!(short(Some(" goa trip "), LeafMode::Omit), parents);
        assert_eq!(short(None, LeafMode::Omit), parents);
        assert_eq!(short(Some("Holiday"), LeafMode::Omit), with_leaf);
        assert_eq!(short(Some("Goa Trip"), LeafMode::Keep), with_leaf);
        assert_eq!(LeafMode::default(), LeafMode::Keep);
    }

    /// Fix T: a short Android folder opens the sheet at half height; the
    /// long iOS sandbox path (about 190 characters, five lines at 360 px)
    /// opens it expanded. Copy path is pinned either way.
    #[test]
    fn long_paths_open_the_sheet_expanded() {
        let android = path_details(
            "/storage/emulated/0/DCIM/Camera",
            Some("Camera"),
            PhonePlatform::Android,
            LeafMode::Omit,
        );
        assert_eq!(path_sheet_snap(&android), SheetSnap::Half);

        let ios = "/private/var/mobile/Containers/Shared/AppGroup/0F6B6A54-7D2E-4C1B-9E44-3A5F0C2B8D71/File Provider Storage/Pictures/Family Photos/2024/Goa Trip Holiday Pictures Extra Long Folder Name";
        assert!(ios.len() >= 180, "the case is the long sandbox path");
        let long = path_details(ios, None, PhonePlatform::Ios, LeafMode::Omit);
        assert_eq!(path_sheet_snap(&long), SheetSnap::Full);

        // At the limit stays half: 1 + 1 + 2 lines = 4 fit; one more
        // line of path (1 + 1 + 3 = 5) opens it expanded.
        let at_limit = PathDetails {
            name: "a".into(),
            friendly: "b".into(),
            stored: "c".repeat(SHEET_LINE_CHARS + 1),
            short: String::new(),
        };
        assert_eq!(path_sheet_snap(&at_limit), SheetSnap::Half);
        let over = PathDetails {
            stored: "c".repeat(2 * SHEET_LINE_CHARS + 1),
            ..at_limit
        };
        assert_eq!(path_sheet_snap(&over), SheetSnap::Full);
    }

    /// The name label follows the kind; folders are the default.
    #[test]
    fn name_label_follows_the_kind() {
        assert_eq!(PathKind::default(), PathKind::Folder);
        assert_eq!(name_label(PathKind::Folder), PATH_FOLDER_LABEL);
        assert_eq!(name_label(PathKind::File), PATH_FILE_LABEL);
    }
}
