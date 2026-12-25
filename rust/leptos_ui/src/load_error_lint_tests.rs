//! Lint tests for UX-SAFE-05: the main load sites must surface a failed load
//! (with Retry) instead of silently showing an empty state.
//!
//! Each case names a file and the `let <closure> = move` that does the load. The
//! closure body (up to its closing `};` at the same indent) must not use
//! `if let Ok(` and must store the failure (`LoadState` or a `load_error` signal).

/// (file label, file source, marker that starts the load closure)
const LOAD_SITES: &[(&str, &str, &str)] = &[
    (
        "files_view.rs configs",
        include_str!("components/main_layout/files_view.rs"),
        "let load_configs = move",
    ),
    (
        "files_view.rs files and bin",
        include_str!("components/main_layout/files_view.rs"),
        "let on_select_config = Callback::new",
    ),
    (
        "backup_view.rs configs",
        include_str!("components/main_layout/backup_view.rs"),
        "let load_configs = move",
    ),
    (
        "dashboard.rs latest job",
        include_str!("components/main_layout/dashboard.rs"),
        "let load_latest_backup = move",
    ),
    (
        "dashboard.rs latest restore",
        include_str!("components/main_layout/dashboard.rs"),
        "let load_restore = move",
    ),
    (
        "settings_view.rs configs and storages",
        include_str!("components/main_layout/settings_view.rs"),
        "let load_section = move",
    ),
    (
        "settings_view/storage.rs storage refresh",
        include_str!("components/main_layout/settings_view/storage.rs"),
        "let refresh_storages = move",
    ),
    (
        "mobile home.rs status",
        include_str!("mobile/screens/home.rs"),
        "let load_status = move",
    ),
    (
        "mobile home.rs open backup jobs",
        include_str!("mobile/screens/home.rs"),
        "let load_resumable = move",
    ),
    (
        "mobile home.rs stats",
        include_str!("mobile/screens/home.rs"),
        "let load_stats = move",
    ),
    (
        "mobile home.rs activity",
        include_str!("mobile/screens/home.rs"),
        "let load_activity = move",
    ),
    (
        "mobile home.rs interrupted restore",
        include_str!("mobile/screens/home.rs"),
        "let check_restore = move",
    ),
    (
        "mobile files_store.rs folder list",
        include_str!("mobile/files_store.rs"),
        "let load_configs = move",
    ),
    (
        "mobile files_store.rs folder files",
        include_str!("mobile/files_store.rs"),
        "let open_folder = move",
    ),
    (
        "mobile files_store.rs bin",
        include_str!("mobile/files_store.rs"),
        "let load_bin = move",
    ),
    (
        "mobile backups_store.rs unreadable folders",
        include_str!("mobile/backups_store.rs"),
        "let load_unreadable = move",
    ),
    (
        // The storage list is loaded by the shared `load_storage_choices`
        // (Add folder and the Photos & videos sheet).
        "mobile add_folder.rs storages",
        include_str!("mobile/screens/add_folder.rs"),
        "storages.set(LoadState::Loading);",
    ),
    (
        "mobile photos_card.rs photo folders",
        include_str!("mobile/screens/photos_card.rs"),
        "let load_folders = move",
    ),
    (
        "mobile restore.rs default restore folder",
        include_str!("mobile/screens/restore.rs"),
        "let load_default_dir = move",
    ),
    (
        "mobile restore_progress.rs restored files",
        include_str!("mobile/screens/restore_progress.rs"),
        "let load_restored = move",
    ),
    (
        "mobile interrupted_restore.rs check",
        include_str!("mobile/screens/interrupted_restore.rs"),
        "let load_interrupted = move",
    ),
    (
        "mobile run.rs resumable backup",
        include_str!("mobile/screens/run.rs"),
        "let load_resumable = move",
    ),
    (
        "mobile reports.rs report list",
        include_str!("mobile/screens/reports.rs"),
        "let load_jobs = move",
    ),
    (
        "mobile reports.rs backup report",
        include_str!("mobile/screens/reports.rs"),
        "let load_report = move",
    ),
];

/// Return the closure that starts at `marker`, up to the first line that closes it
/// at the marker's indent (`};` or `});`). Panics if the marker is missing, so a
/// rename can't make the lint pass silently.
fn closure_body<'a>(label: &str, src: &'a str, marker: &str) -> &'a str {
    let start = src
        .find(marker)
        .unwrap_or_else(|| panic!("{label}: marker `{marker}` not found"));
    let line_start = src[..start].rfind('\n').map_or(0, |i| i + 1);
    let indent = &src[line_start..start];
    let rest = &src[start..];
    let end = [format!("\n{indent}}};"), format!("\n{indent}}});")]
        .iter()
        .filter_map(|close| rest.find(close.as_str()))
        .min()
        .unwrap_or_else(|| panic!("{label}: end of `{marker}` not found"));
    &rest[..end]
}

/// Every listed load site keeps its error instead of dropping it.
#[test]
fn load_sites_surface_errors() {
    for (label, src, marker) in LOAD_SITES {
        let body = closure_body(label, src, marker);
        assert!(
            !body.contains("if let Ok("),
            "{label}: `if let Ok(` drops the error; store it so the UI can show it"
        );
        assert!(
            body.contains("LoadState") || body.contains("load_error"),
            "{label}: the failure must be stored (LoadState or a load_error signal)"
        );
    }
}

/// The dashboard's status bar and stats row also keep their errors.
#[test]
fn dashboard_status_and_stats_surface_errors() {
    let src = include_str!("components/main_layout/dashboard.rs");
    for component in [
        "fn ProtectionStatusBar(",
        "fn StatsRow(",
        "fn QuickActionsWidget(",
    ] {
        let start = src
            .find(component)
            .unwrap_or_else(|| panic!("{component} not found"));
        let body = closure_body(component, &src[start..], "let load = move");
        assert!(
            !body.contains("if let Ok("),
            "{component}: `if let Ok(` drops the error"
        );
        assert!(
            body.contains("LoadState") || body.contains("load_error"),
            "{component}: the failure must be stored"
        );
    }
}
