//! The "Photos & videos" preset on the Backups tab (Android): the rules
//! behind the card and its sheet, kept free of the DOM so they are unit
//! tested on the host.
//!
//! The app's `list_photo_folders` command finds the phone's camera, pictures
//! and movies folders (rules in the folder picker plugin). Here they become
//! the sheet's choices, and the chosen ones become ordinary backup folders:
//! one config per folder, on the storage the user picks, each with the
//! preset's default exclusions ([`photo_exclusions`]). The plan's folder
//! limit is checked before anything is created ([`split_by_room`]), and the
//! server's own limit answer stops the run ([`record_create_result`]), so
//! the user is told exactly which folders were not added.
//!
//! The command's reply types are mirrored here
//! (`tauri_plugin_folder_picker::MediaFolder`): `api_types` is not changed
//! in this iteration, and the wire-form tests on both sides keep the two in
//! step.

use api_types::backup_config::{BackupExclusionConfig, BackupExclusionEntry};
use api_types::capabilities::Capabilities;
use serde::Deserialize;

use crate::mobile::copy::{
    PHOTOS_KIND_CAMERA, PHOTOS_KIND_MOVIES, PHOTOS_KIND_PICTURES, PHOTOS_KIND_SD_CARD_CAMERA,
};
use crate::mobile::screens::add_folder::suggested_name;

/// The preset's default exclusions (photos backup design, 3.2): thumbnail
/// caches, Android's trashed and pending media (`.trashed-*`, `.pending-*`),
/// app caches and temporary files. `.nomedia` marker files are kept.
pub const PHOTO_EXCLUSION_GLOBS: [&str; 6] = [
    "**/.thumbnails/**",
    "**/.trashed-*",
    "**/.pending-*",
    "**/.cache/**",
    "**/cache/**",
    "**/*.tmp",
];

/// [`PHOTO_EXCLUSION_GLOBS`] as the exclusions a preset folder is created
/// with. Plain globs, not a preset: a new preset variant would be an
/// `api_types` change, and older apps could not read it.
pub fn photo_exclusions() -> BackupExclusionConfig {
    BackupExclusionConfig {
        entries: PHOTO_EXCLUSION_GLOBS
            .iter()
            .map(|g| BackupExclusionEntry::Glob((*g).to_string()))
            .collect(),
    }
}

/// Which preset folder this is (mirror of the plugin's `MediaFolderKind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PhotoFolderKind {
    /// `<primary>/DCIM`.
    Camera,
    /// `<primary>/Pictures`.
    Pictures,
    /// `<primary>/Movies`.
    Movies,
    /// `DCIM` on an SD card or USB drive.
    SdCardCamera,
}

/// What a capped walk of the folder found (mirror of `FolderSize`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
pub struct PhotoFolderSize {
    /// Files counted.
    pub files: u64,
    /// Their total size in bytes.
    pub bytes: u64,
    /// The walk stopped early, so both numbers are lower bounds.
    pub capped: bool,
}

/// One folder found by `list_photo_folders` (mirror of `MediaFolder`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PhotoFolder {
    /// Which preset folder this is.
    pub kind: PhotoFolderKind,
    /// Absolute path.
    pub path: String,
    /// Files and bytes found.
    pub size: PhotoFolderSize,
}

/// The short label of a preset folder: "Camera", "Pictures", "Movies",
/// "SD card camera". The sheet's row title and the folder row's subtitle.
pub fn kind_label(kind: PhotoFolderKind) -> &'static str {
    match kind {
        PhotoFolderKind::Camera => PHOTOS_KIND_CAMERA,
        PhotoFolderKind::Pictures => PHOTOS_KIND_PICTURES,
        PhotoFolderKind::Movies => PHOTOS_KIND_MOVIES,
        PhotoFolderKind::SdCardCamera => PHOTOS_KIND_SD_CARD_CAMERA,
    }
}

/// The name a preset folder is saved with: its own folder name, as Add
/// folder suggests ("DCIM", "Pictures", "Movies"), except an SD card's
/// camera folder, which says where it is ("DCIM (SD card)") so it is not
/// mistaken for the phone's own DCIM.
pub fn preset_display_name(folder: &PhotoFolder) -> String {
    match folder.kind {
        PhotoFolderKind::SdCardCamera => format!("{} (SD card)", suggested_name(&folder.path)),
        _ => suggested_name(&folder.path),
    }
}

/// Which preset folder a saved folder's path is, if any, from the path
/// alone: `/storage/emulated/<user>/DCIM|Pictures|Movies`, or
/// `/storage/<volume id>/DCIM` for an SD card. Used for the folder row's
/// subtitle, so a folder added through Add folder gets it too.
pub fn preset_kind_for_path(path: &str) -> Option<PhotoFolderKind> {
    let rest = path.trim_end_matches('/').strip_prefix("/storage/")?;
    let parts: Vec<&str> = rest.split('/').collect();
    match parts.as_slice() {
        ["emulated", user, leaf]
            if !user.is_empty() && user.bytes().all(|b| b.is_ascii_digit()) =>
        {
            match *leaf {
                "DCIM" => Some(PhotoFolderKind::Camera),
                "Pictures" => Some(PhotoFolderKind::Pictures),
                "Movies" => Some(PhotoFolderKind::Movies),
                _ => None,
            }
        }
        [volume, "DCIM"] if !matches!(*volume, "" | "emulated" | "self") => {
            Some(PhotoFolderKind::SdCardCamera)
        }
        _ => None,
    }
}

/// The subtitle of a folder row: the preset label for a preset folder,
/// left out when it would only repeat the folder's name ("Pictures" named
/// "Pictures"), so the row never says the same word twice.
pub fn row_preset_label(path: &str, display_name: &str) -> Option<&'static str> {
    let label = kind_label(preset_kind_for_path(path)?);
    (!label.eq_ignore_ascii_case(display_name.trim())).then_some(label)
}

/// One row of the sheet: a found folder and whether this phone already
/// backs it up (then it is shown but cannot be chosen again).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhotoChoice {
    /// The folder found.
    pub folder: PhotoFolder,
    /// A folder of this phone already has exactly this path.
    pub already_added: bool,
}

/// The sheet's rows: every found folder, in the command's order, marked
/// when one of `existing_paths` (this phone's saved folders) is the same
/// folder. Only the same path counts; a saved subfolder (`DCIM/Camera`)
/// does not hide its parent.
pub fn photo_choices(found: Vec<PhotoFolder>, existing_paths: &[String]) -> Vec<PhotoChoice> {
    let same = |a: &str, b: &str| a.trim_end_matches('/') == b.trim_end_matches('/');
    found
        .into_iter()
        .map(|folder| {
            let already_added = existing_paths.iter().any(|p| same(p, &folder.path));
            PhotoChoice {
                folder,
                already_added,
            }
        })
        .collect()
}

/// The paths ticked when the sheet opens: every folder not already added.
pub fn initially_selected(choices: &[PhotoChoice]) -> Vec<String> {
    choices
        .iter()
        .filter(|c| !c.already_added)
        .map(|c| c.folder.path.clone())
        .collect()
}

/// How many more folders the plan allows, given the account's folder
/// count (the server counts every folder of the account, unreadable ones
/// too). `None` when there is no limit or it is not known (loading or the
/// load failed): never treated as "full", because the server still
/// enforces the limit and its answer is handled.
pub fn room_for_folders(caps: Option<&Capabilities>, folder_count: usize) -> Option<usize> {
    let max = caps?.max_backup_configs?;
    let max = usize::try_from(max).unwrap_or(usize::MAX);
    Some(max.saturating_sub(folder_count))
}

/// Splits the chosen folders into the ones that fit the plan, in order, and
/// the ones that do not. With no known limit all fit.
pub fn split_by_room<T>(mut chosen: Vec<T>, room: Option<usize>) -> (Vec<T>, Vec<T>) {
    match room {
        Some(room) if room < chosen.len() => {
            let rest = chosen.split_off(room);
            (chosen, rest)
        }
        _ => (chosen, Vec::new()),
    }
}

/// Why creating one folder failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CreateFailure {
    /// The server says the plan's folder limit is reached.
    LimitReached,
    /// Anything else, with the reason to show.
    Other(String),
}

/// What happened to the chosen folders, by display name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PresetOutcome {
    /// Created.
    pub added: Vec<String>,
    /// Not created because of the plan's folder limit.
    pub over_limit: Vec<String>,
    /// Not created for another reason: (name, reason).
    pub failed: Vec<(String, String)>,
}

impl PresetOutcome {
    /// True when every chosen folder was created, so the sheet can close.
    pub fn all_added(&self) -> bool {
        self.over_limit.is_empty() && self.failed.is_empty()
    }
}

/// Records the result of creating `name` and says whether to go on with the
/// next folder. A limit answer stops the run: the folders after it would be
/// refused too, so the caller marks them over the limit without asking.
/// Other failures are recorded and the next folder is still tried.
pub fn record_create_result<T>(
    outcome: &mut PresetOutcome,
    name: String,
    result: Result<T, CreateFailure>,
) -> bool {
    match result {
        Ok(_) => {
            outcome.added.push(name);
            true
        }
        Err(CreateFailure::LimitReached) => {
            outcome.over_limit.push(name);
            false
        }
        Err(CreateFailure::Other(reason)) => {
            outcome.failed.push((name, reason));
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A found folder of `kind` at `path` with `files` files.
    fn found(kind: PhotoFolderKind, path: &str, files: u64) -> PhotoFolder {
        PhotoFolder {
            kind,
            path: path.into(),
            size: PhotoFolderSize {
                files,
                bytes: files * 1000,
                capped: false,
            },
        }
    }

    /// Limits with `max` folders (None = unlimited).
    fn caps(max: Option<u32>) -> Capabilities {
        Capabilities {
            max_devices: None,
            max_backup_configs: max,
            scheduled_backups: true,
            min_schedule_interval_secs: None,
            history_days: None,
            replace_cooldown_days: None,
        }
    }

    /// A tiny JSON-like value for wire-form tests: this crate has no JSON
    /// library (and adds none), so replies are decoded through serde's
    /// in-memory deserializers instead.
    enum V {
        S(&'static str),
        U(u64),
        B(bool),
        M(Vec<(&'static str, V)>),
    }

    impl<'de> serde::de::IntoDeserializer<'de, serde::de::value::Error> for V {
        type Deserializer = Self;
        fn into_deserializer(self) -> Self {
            self
        }
    }

    impl<'de> serde::Deserializer<'de> for V {
        type Error = serde::de::value::Error;
        fn deserialize_any<W: serde::de::Visitor<'de>>(
            self,
            v: W,
        ) -> Result<W::Value, Self::Error> {
            match self {
                V::S(s) => v.visit_str(s),
                V::U(n) => v.visit_u64(n),
                V::B(b) => v.visit_bool(b),
                V::M(m) => v.visit_map(serde::de::value::MapDeserializer::new(m.into_iter())),
            }
        }
        fn deserialize_enum<W: serde::de::Visitor<'de>>(
            self,
            _name: &'static str,
            _variants: &'static [&'static str],
            v: W,
        ) -> Result<W::Value, Self::Error> {
            match self {
                V::S(s) => v.visit_enum(serde::de::IntoDeserializer::into_deserializer(s)),
                other => other.deserialize_any(v),
            }
        }
        serde::forward_to_deserialize_any! {
            bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
            bytes byte_buf option unit unit_struct newtype_struct seq tuple
            tuple_struct map struct identifier ignored_any
        }
    }

    /// The reply for one folder, in the plugin's wire form.
    fn wire(kind: &'static str, path: &'static str, files: u64, capped: bool) -> V {
        V::M(vec![
            ("kind", V::S(kind)),
            ("path", V::S(path)),
            (
                "size",
                V::M(vec![
                    ("files", V::U(files)),
                    ("bytes", V::U(42)),
                    ("capped", V::B(capped)),
                ]),
            ),
        ])
    }

    /// The command's reply decodes: the same shape the plugin's wire-form
    /// test pins (`media_folder_wire_form`), for every kind.
    #[test]
    fn decodes_the_command_reply() {
        use serde::Deserialize;
        let decode = |v: V| PhotoFolder::deserialize(v).expect("decodes");
        assert_eq!(
            decode(wire("camera", "/storage/emulated/0/DCIM", 3, false)),
            found(PhotoFolderKind::Camera, "/storage/emulated/0/DCIM", 0).with_size(3, 42, false)
        );
        assert_eq!(
            decode(wire("pictures", "/p", 0, false)).kind,
            PhotoFolderKind::Pictures
        );
        let movies = decode(wire("movies", "/m", 20_000, true));
        assert_eq!(movies.kind, PhotoFolderKind::Movies);
        assert!(movies.size.capped);
        assert_eq!(
            decode(wire("sd_card_camera", "/storage/1A2B-3C4D/DCIM", 1, false)).kind,
            PhotoFolderKind::SdCardCamera
        );
        assert!(PhotoFolder::deserialize(wire("selfies", "/x", 1, false)).is_err());
    }

    impl PhotoFolder {
        /// The same folder with another size (test helper).
        fn with_size(mut self, files: u64, bytes: u64, capped: bool) -> Self {
            self.size = PhotoFolderSize {
                files,
                bytes,
                capped,
            };
            self
        }
    }

    /// The preset's exclusions are exactly the design's six globs, as plain
    /// glob entries, and nothing excludes `.nomedia` files.
    #[test]
    fn exclusions_are_the_design_globs() {
        let config = photo_exclusions();
        let globs: Vec<&str> = config
            .entries
            .iter()
            .map(|e| match e {
                BackupExclusionEntry::Glob(g) => g.as_str(),
                other => panic!("not a glob: {other:?}"),
            })
            .collect();
        assert_eq!(
            globs,
            [
                "**/.thumbnails/**",
                "**/.trashed-*",
                "**/.pending-*",
                "**/.cache/**",
                "**/cache/**",
                "**/*.tmp",
            ]
        );
        assert!(globs.iter().all(|g| !g.contains("nomedia")));
    }

    /// Each kind has its short label.
    #[test]
    fn kinds_have_short_labels() {
        assert_eq!(kind_label(PhotoFolderKind::Camera), "Camera");
        assert_eq!(kind_label(PhotoFolderKind::Pictures), "Pictures");
        assert_eq!(kind_label(PhotoFolderKind::Movies), "Movies");
        assert_eq!(kind_label(PhotoFolderKind::SdCardCamera), "SD card camera");
    }

    /// Saved names are the folder's own name; an SD card's DCIM says so,
    /// so two folders are never both just "DCIM".
    #[test]
    fn display_names_follow_the_folder_name() {
        let camera = found(PhotoFolderKind::Camera, "/storage/emulated/0/DCIM", 1);
        let sd = found(PhotoFolderKind::SdCardCamera, "/storage/1A2B-3C4D/DCIM", 1);
        let movies = found(PhotoFolderKind::Movies, "/storage/emulated/0/Movies", 1);
        assert_eq!(preset_display_name(&camera), "DCIM");
        assert_eq!(preset_display_name(&sd), "DCIM (SD card)");
        assert_eq!(preset_display_name(&movies), "Movies");
    }

    /// Preset paths are recognised from the path alone, including another
    /// Android user's storage and an SD card; anything deeper or elsewhere
    /// is not a preset folder.
    #[test]
    fn preset_kind_comes_from_the_path() {
        use PhotoFolderKind::*;
        for (path, want) in [
            ("/storage/emulated/0/DCIM", Some(Camera)),
            ("/storage/emulated/0/DCIM/", Some(Camera)),
            ("/storage/emulated/10/Pictures", Some(Pictures)),
            ("/storage/emulated/0/Movies", Some(Movies)),
            ("/storage/1A2B-3C4D/DCIM", Some(SdCardCamera)),
            ("/storage/emulated/0/DCIM/Camera", None),
            ("/storage/emulated/0/Documents", None),
            ("/storage/emulated/x/DCIM", None),
            ("/storage/emulated/DCIM", None),
            ("/storage/self/DCIM", None),
            ("/storage/1A2B-3C4D/Pictures", None),
            ("/sdcard/DCIM", None),
            ("", None),
        ] {
            assert_eq!(preset_kind_for_path(path), want, "{path}");
        }
    }

    /// The row subtitle names the preset but never repeats the folder name.
    #[test]
    fn row_label_skips_the_folder_name() {
        assert_eq!(
            row_preset_label("/storage/emulated/0/DCIM", "DCIM"),
            Some("Camera")
        );
        assert_eq!(
            row_preset_label("/storage/emulated/0/Pictures", "Pictures"),
            None
        );
        assert_eq!(
            row_preset_label("/storage/emulated/0/Movies", "movies "),
            None,
            "case and spaces do not matter"
        );
        assert_eq!(
            row_preset_label("/storage/emulated/0/Movies", "Videos"),
            Some("Movies")
        );
        assert_eq!(
            row_preset_label("/storage/1A2B-3C4D/DCIM", "DCIM (SD card)"),
            Some("SD card camera")
        );
        assert_eq!(
            row_preset_label("/storage/emulated/0/Documents", "Docs"),
            None
        );
    }

    /// A folder this phone already backs up (same path, trailing slash or
    /// not) is marked and not ticked; a saved subfolder does not count.
    #[test]
    fn already_added_folders_are_marked_and_unticked() {
        let choices = photo_choices(
            vec![
                found(PhotoFolderKind::Camera, "/storage/emulated/0/DCIM", 5),
                found(PhotoFolderKind::Pictures, "/storage/emulated/0/Pictures", 5),
                found(PhotoFolderKind::Movies, "/storage/emulated/0/Movies", 5),
            ],
            &[
                "/storage/emulated/0/Pictures/".to_string(),
                "/storage/emulated/0/DCIM/Camera".to_string(),
            ],
        );
        let marks: Vec<bool> = choices.iter().map(|c| c.already_added).collect();
        assert_eq!(marks, [false, true, false]);
        assert_eq!(
            initially_selected(&choices),
            ["/storage/emulated/0/DCIM", "/storage/emulated/0/Movies"]
        );
    }

    /// Room is the plan's maximum minus the account's folders, never below
    /// zero; unknown or unlimited plans give no limit.
    #[test]
    fn room_comes_from_the_plan_limit() {
        assert_eq!(room_for_folders(None, 2), None, "limits not loaded");
        assert_eq!(room_for_folders(Some(&caps(None)), 50), None, "unlimited");
        assert_eq!(room_for_folders(Some(&caps(Some(3))), 1), Some(2));
        assert_eq!(room_for_folders(Some(&caps(Some(3))), 3), Some(0));
        assert_eq!(room_for_folders(Some(&caps(Some(3))), 7), Some(0));
    }

    /// The folders that fit are the first ones, in order; the rest are
    /// listed as not added. No known limit means all fit.
    #[test]
    fn chosen_folders_split_by_room() {
        let chosen = vec!["Camera", "Pictures", "Movies"];
        assert_eq!(
            split_by_room(chosen.clone(), Some(1)),
            (vec!["Camera"], vec!["Pictures", "Movies"])
        );
        assert_eq!(
            split_by_room(chosen.clone(), Some(0)),
            (vec![], chosen.clone())
        );
        assert_eq!(
            split_by_room(chosen.clone(), Some(3)),
            (chosen.clone(), vec![])
        );
        assert_eq!(split_by_room(chosen.clone(), None), (chosen, vec![]));
    }

    /// Runs the create loop the sheet runs, with canned server answers, so
    /// the stop-on-limit rule is tested end to end without a server.
    fn run(names: &[&str], answers: Vec<Result<(), CreateFailure>>) -> PresetOutcome {
        let mut outcome = PresetOutcome::default();
        let mut answers = answers.into_iter();
        let mut go_on = true;
        for name in names {
            if !go_on {
                outcome.over_limit.push((*name).to_string());
                continue;
            }
            let answer = answers.next().expect("an answer per attempted folder");
            go_on = record_create_result(&mut outcome, (*name).to_string(), answer);
        }
        assert!(answers.next().is_none(), "no folder was skipped by mistake");
        outcome
    }

    /// All created: the sheet may close.
    #[test]
    fn all_created_is_complete() {
        let outcome = run(&["DCIM", "Pictures"], vec![Ok(()), Ok(())]);
        assert_eq!(outcome.added, ["DCIM", "Pictures"]);
        assert!(outcome.all_added());
    }

    /// The server's limit answer stops the run: that folder and every one
    /// after it are listed as not added, and nothing more is attempted.
    #[test]
    fn limit_answer_stops_and_lists_the_rest() {
        let outcome = run(
            &["DCIM", "Pictures", "Movies"],
            vec![Ok(()), Err(CreateFailure::LimitReached)],
        );
        assert_eq!(outcome.added, ["DCIM"]);
        assert_eq!(outcome.over_limit, ["Pictures", "Movies"]);
        assert!(outcome.failed.is_empty());
        assert!(!outcome.all_added());
    }

    /// Another failure is recorded with its reason and the next folder is
    /// still tried.
    #[test]
    fn other_failures_do_not_stop_the_run() {
        let outcome = run(
            &["DCIM", "Pictures"],
            vec![Err(CreateFailure::Other("Offline".into())), Ok(())],
        );
        assert_eq!(
            outcome.failed,
            [("DCIM".to_string(), "Offline".to_string())]
        );
        assert_eq!(outcome.added, ["Pictures"]);
        assert!(!outcome.all_added());
    }
}
