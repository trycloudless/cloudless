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
//! The command's reply types are the shared
//! `api_types::phone_media::{MediaFolder, MediaFolderKind, MediaFolderSize}`,
//! the same definitions the plugin builds.

use api_types::backup_config::{BackupExclusionConfig, BackupExclusionEntry};
use api_types::capabilities::Capabilities;
use api_types::phone_media::{MediaFolder, MediaFolderKind};

use crate::mobile::copy::{
    PHOTOS_KIND_CAMERA, PHOTOS_KIND_MOVIES, PHOTOS_KIND_PICTURES, PHOTOS_KIND_SD_CARD_CAMERA,
};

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

/// The name of a preset folder: "Camera", "Pictures", "Movies", "SD card
/// camera". The sheet's row title and the name a new preset folder is saved
/// with, so the sheet and the Backups row say the same word. The path line
/// under it already says where the folder is.
pub fn kind_label(kind: MediaFolderKind) -> &'static str {
    match kind {
        MediaFolderKind::Camera => PHOTOS_KIND_CAMERA,
        MediaFolderKind::Pictures => PHOTOS_KIND_PICTURES,
        MediaFolderKind::Movies => PHOTOS_KIND_MOVIES,
        MediaFolderKind::SdCardCamera => PHOTOS_KIND_SD_CARD_CAMERA,
    }
}

/// The name a NEW preset folder is saved with: its [`kind_label`] ("Camera"
/// for DCIM, "SD card camera" for an SD card's DCIM, so the two are never
/// both "DCIM"). Folders saved earlier keep their stored names; nothing is
/// renamed.
pub fn preset_display_name(folder: &MediaFolder) -> String {
    kind_label(folder.kind).to_string()
}

/// Which preset folder a saved folder's path is, if any, from the path
/// alone: `/storage/emulated/<user>/DCIM|Pictures|Movies`, or
/// `/storage/<volume id>/DCIM` for an SD card. Used to tell whether this
/// phone backs up a photo folder (the photo location notice), so a folder
/// added through Add folder counts too.
pub fn preset_kind_for_path(path: &str) -> Option<MediaFolderKind> {
    let rest = path.trim_end_matches('/').strip_prefix("/storage/")?;
    let parts: Vec<&str> = rest.split('/').collect();
    match parts.as_slice() {
        ["emulated", user, leaf]
            if !user.is_empty() && user.bytes().all(|b| b.is_ascii_digit()) =>
        {
            match *leaf {
                "DCIM" => Some(MediaFolderKind::Camera),
                "Pictures" => Some(MediaFolderKind::Pictures),
                "Movies" => Some(MediaFolderKind::Movies),
                _ => None,
            }
        }
        [volume, "DCIM"] if !matches!(*volume, "" | "emulated" | "self") => {
            Some(MediaFolderKind::SdCardCamera)
        }
        _ => None,
    }
}

/// One row of the sheet: a found folder and whether this phone already
/// backs it up (then it is shown but cannot be chosen again).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhotoChoice {
    /// The folder found.
    pub folder: MediaFolder,
    /// A folder of this phone already has exactly this path.
    pub already_added: bool,
}

/// The sheet's rows: every found folder, in the command's order, marked
/// when one of `existing_paths` (this phone's saved folders) is the same
/// folder. Only the same path counts; a saved subfolder (`DCIM/Camera`)
/// does not hide its parent.
pub fn photo_choices(found: Vec<MediaFolder>, existing_paths: &[String]) -> Vec<PhotoChoice> {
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

/// What the card knows about the folders the preset would offer, checked
/// when the Backups tab shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PresetCheck {
    /// Not checked yet.
    Pending,
    /// "All files access" is off, so the folders can't be listed yet.
    AccessOff,
    /// Listing the folders failed (logged); the sheet shows the error.
    Failed,
    /// The folders the preset would offer.
    Found(Vec<MediaFolder>),
}

/// Whether the "Photos & videos" card is shown, given the check and this
/// phone's saved folder paths.
///
/// Hidden when it has nothing to offer: every found folder is already a
/// backup folder of this phone (the same rule as the sheet's "Already
/// backed up"), or the phone has none of the folders. Shown when the
/// folders can't be known (access off, or the listing failed), since only
/// the sheet can then explain; hidden until the first check answers, so it
/// does not appear and vanish.
pub fn photos_card_shown(check: &PresetCheck, existing_paths: &[String]) -> bool {
    match check {
        PresetCheck::Pending => false,
        PresetCheck::AccessOff | PresetCheck::Failed => true,
        PresetCheck::Found(found) => photo_choices(found.clone(), existing_paths)
            .iter()
            .any(|c| !c.already_added),
    }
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
    use api_types::phone_media::MediaFolderSize;

    /// A found folder of `kind` at `path` with `files` files.
    fn found(kind: MediaFolderKind, path: &str, files: u64) -> MediaFolder {
        MediaFolder {
            kind,
            path: path.into(),
            size: MediaFolderSize {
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

    /// The command's reply decodes in the UI build: the same shape
    /// `api_types::phone_media` pins (`media_folder_wire_form`), for every
    /// kind, and an unknown kind is refused.
    #[test]
    fn decodes_the_command_reply() {
        use serde::Deserialize;
        let decode = |v: V| MediaFolder::deserialize(v).expect("decodes");
        assert_eq!(
            decode(wire("camera", "/storage/emulated/0/DCIM", 3, false)),
            with_size(
                found(MediaFolderKind::Camera, "/storage/emulated/0/DCIM", 0),
                3,
                42,
                false
            )
        );
        assert_eq!(
            decode(wire("pictures", "/p", 0, false)).kind,
            MediaFolderKind::Pictures
        );
        let movies = decode(wire("movies", "/m", 20_000, true));
        assert_eq!(movies.kind, MediaFolderKind::Movies);
        assert!(movies.size.capped);
        assert_eq!(
            decode(wire("sd_card_camera", "/storage/1A2B-3C4D/DCIM", 1, false)).kind,
            MediaFolderKind::SdCardCamera
        );
        assert!(MediaFolder::deserialize(wire("selfies", "/x", 1, false)).is_err());
    }

    /// The same folder with another size (test helper; `MediaFolder` lives
    /// in api_types, so this is a free function).
    fn with_size(mut folder: MediaFolder, files: u64, bytes: u64, capped: bool) -> MediaFolder {
        folder.size = MediaFolderSize {
            files,
            bytes,
            capped,
        };
        folder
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
        assert_eq!(kind_label(MediaFolderKind::Camera), "Camera");
        assert_eq!(kind_label(MediaFolderKind::Pictures), "Pictures");
        assert_eq!(kind_label(MediaFolderKind::Movies), "Movies");
        assert_eq!(kind_label(MediaFolderKind::SdCardCamera), "SD card camera");
    }

    /// New preset folders are saved with the same friendly name the sheet
    /// shows ("Camera", not "DCIM"); an SD card's camera folder is "SD card
    /// camera", so two folders are never both "Camera".
    #[test]
    fn display_names_are_the_sheet_labels() {
        let camera = found(MediaFolderKind::Camera, "/storage/emulated/0/DCIM", 1);
        let sd = found(MediaFolderKind::SdCardCamera, "/storage/1A2B-3C4D/DCIM", 1);
        let pictures = found(MediaFolderKind::Pictures, "/storage/emulated/0/Pictures", 1);
        let movies = found(MediaFolderKind::Movies, "/storage/emulated/0/Movies", 1);
        for folder in [&camera, &sd, &pictures, &movies] {
            assert_eq!(preset_display_name(folder), kind_label(folder.kind));
        }
        assert_eq!(preset_display_name(&camera), "Camera");
        assert_eq!(preset_display_name(&sd), "SD card camera");
        assert_eq!(preset_display_name(&pictures), "Pictures");
        assert_eq!(preset_display_name(&movies), "Movies");
    }

    /// Preset paths are recognised from the path alone, including another
    /// Android user's storage and an SD card; anything deeper or elsewhere
    /// is not a preset folder.
    #[test]
    fn preset_kind_comes_from_the_path() {
        use MediaFolderKind::*;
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

    /// A folder this phone already backs up (same path, trailing slash or
    /// not) is marked and not ticked; a saved subfolder does not count.
    #[test]
    fn already_added_folders_are_marked_and_unticked() {
        let choices = photo_choices(
            vec![
                found(MediaFolderKind::Camera, "/storage/emulated/0/DCIM", 5),
                found(MediaFolderKind::Pictures, "/storage/emulated/0/Pictures", 5),
                found(MediaFolderKind::Movies, "/storage/emulated/0/Movies", 5),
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

    /// The card hides once every folder the preset would offer is a backup
    /// folder of this phone, and when the phone has none of the folders;
    /// with one folder still to add it stays.
    #[test]
    fn card_hides_when_nothing_is_left_to_offer() {
        let found = vec![
            found(MediaFolderKind::Camera, "/storage/emulated/0/DCIM", 5),
            found(MediaFolderKind::Pictures, "/storage/emulated/0/Pictures", 5),
        ];
        let check = PresetCheck::Found(found);
        let paths = |p: &[&str]| p.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(photos_card_shown(&check, &[]), "nothing added yet");
        assert!(
            photos_card_shown(&check, &paths(&["/storage/emulated/0/DCIM"])),
            "Pictures is still on offer"
        );
        assert!(
            !photos_card_shown(
                &check,
                &paths(&["/storage/emulated/0/DCIM/", "/storage/emulated/0/Pictures"])
            ),
            "every offered folder is backed up (trailing slash or not)"
        );
        assert!(
            photos_card_shown(
                &check,
                &paths(&[
                    "/storage/emulated/0/DCIM/Camera",
                    "/storage/emulated/0/Pictures"
                ])
            ),
            "a saved subfolder does not count as the folder"
        );
        assert!(
            !photos_card_shown(&PresetCheck::Found(vec![]), &[]),
            "the phone has none of the folders"
        );
    }

    /// When the folders can't be known the card stays, so the sheet can
    /// explain (access off) or show the error with Retry (listing failed);
    /// before the first answer it is not shown, so it never flashes.
    #[test]
    fn card_stays_when_the_folders_are_unknown() {
        let added = vec!["/storage/emulated/0/DCIM".to_string()];
        assert!(photos_card_shown(&PresetCheck::AccessOff, &added));
        assert!(photos_card_shown(&PresetCheck::Failed, &added));
        assert!(!photos_card_shown(&PresetCheck::Pending, &[]));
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
        let outcome = run(&["Camera", "Pictures"], vec![Ok(()), Ok(())]);
        assert_eq!(outcome.added, ["Camera", "Pictures"]);
        assert!(outcome.all_added());
    }

    /// The server's limit answer stops the run: that folder and every one
    /// after it are listed as not added, and nothing more is attempted.
    #[test]
    fn limit_answer_stops_and_lists_the_rest() {
        let outcome = run(
            &["Camera", "Pictures", "Movies"],
            vec![Ok(()), Err(CreateFailure::LimitReached)],
        );
        assert_eq!(outcome.added, ["Camera"]);
        assert_eq!(outcome.over_limit, ["Pictures", "Movies"]);
        assert!(outcome.failed.is_empty());
        assert!(!outcome.all_added());
    }

    /// Another failure is recorded with its reason and the next folder is
    /// still tried.
    #[test]
    fn other_failures_do_not_stop_the_run() {
        let outcome = run(
            &["Camera", "Pictures"],
            vec![Err(CreateFailure::Other("Offline".into())), Ok(())],
        );
        assert_eq!(
            outcome.failed,
            [("Camera".to_string(), "Offline".to_string())]
        );
        assert_eq!(outcome.added, ["Pictures"]);
        assert!(!outcome.all_added());
    }
}
