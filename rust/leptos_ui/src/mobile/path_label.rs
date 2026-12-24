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
use wasm_bindgen_futures::spawn_local;

use crate::components::recovery_key_flow::copy_text_to_clipboard;
use crate::mobile::copy::{
    FOLDER_NONE, LOCATION_SEPARATOR, PATH_COPIED, PATH_COPY, PATH_COPY_FAILED, PATH_FILE_LABEL,
    PATH_FOLDER_LABEL, PATH_LOCATION_LABEL, PATH_SHEET_TITLE, PATH_SHOW_FULL, PATH_STORED_LABEL,
    friendly_location, session_platform, short_location_text,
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

/// The texts for `stored`: `name` when given and not blank, else the last
/// part of the friendly location ("On My iPhone" for that folder itself,
/// "Camera" for `…/DCIM/Camera`), and for a path no rule maps the last part
/// of the path (the whole path when it has no parts).
pub fn path_details(stored: &str, name: Option<&str>, platform: PhonePlatform) -> PathDetails {
    let friendly = friendly_location(stored, platform);
    let name = name
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| {
            let last = if friendly != stored {
                friendly
                    .rsplit(LOCATION_SEPARATOR)
                    .next()
                    .unwrap_or(&friendly)
            } else {
                let trimmed = file_name(stored.trim_end_matches(['/', '\\']));
                trimmed.rsplit('\\').next().unwrap_or(trimmed)
            };
            if last.is_empty() { stored } else { last }.to_string()
        });
    PathDetails {
        name,
        short: short_location_text(stored, platform),
        friendly,
        stored: stored.to_string(),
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
) -> impl IntoView {
    let platform = platform.unwrap_or_else(session_platform);
    let details = StoredValue::new(path_details(&path, name.as_deref(), platform));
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
            <PhoneSheet title=PATH_SHEET_TITLE on_close=close>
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
        let name = path_details(&path, None, platform).name;
        view! {
            <div class="mob-card" data-testid=testid>
                <p class="mob-card-title mob-truncate">{name}</p>
                <PathLabel path=path platform=platform />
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
        );
        assert_eq!(d.name, "Scans from the office, 2024");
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
        );
        // A picked "On My iPhone" itself is named by its friendly root.
        let root = "/private/var/mobile/Containers/Shared/AppGroup/0F6B/File Provider Storage";
        assert_eq!(
            path_details(root, None, PhonePlatform::Ios).name,
            "On My iPhone"
        );
        assert_eq!(windows.name, "Pictures");
        assert_eq!(path_details("/", None, PhonePlatform::Other).name, "/");
    }

    /// The name label follows the kind; folders are the default.
    #[test]
    fn name_label_follows_the_kind() {
        assert_eq!(PathKind::default(), PathKind::Folder);
        assert_eq!(name_label(PathKind::Folder), PATH_FOLDER_LABEL);
        assert_eq!(name_label(PathKind::File), PATH_FILE_LABEL);
    }
}
