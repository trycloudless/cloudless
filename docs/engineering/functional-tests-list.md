# Functional Test Cases

> Last updated: 2026-12-29 (DROP-LOCPERM photo location permission removed: All files access reads are not redacted (Samsung, Android 17), so `ACCESS_MEDIA_LOCATION`, its prompt and the "Photo locations may not be backed up" notice are gone. Added `no_photo_location_prompt_or_notice` in `leptos_ui/src/mobile/copy.rs`; `submit_is_pinned_under_the_folder_list` in `mobile/screens/photos_card.rs` no longer expects the location sentence. Removed with their code: `asks_once_on_android_10_and_newer`, `nothing_without_the_permission`, `unknown_status_asks_nothing`, `notice_shows_while_not_granted_with_preset_folders`, `notice_depends_on_the_platform`, `photo_folders_are_found_by_path`, `decodes_the_native_answer` (`mobile/media_location.rs`), `notice_is_shown_once_by_the_folder_list`, `backups_tab_provides_the_watch` (`mobile/media_location_watch.rs`), `photo_location_copy_is_the_agreed_wording` (`mobile/copy.rs`), the five state-rule tests of `tauri-plugin-folder-picker/src/media_location.rs`, `media_location_is_not_applicable_off_android` (`tauri/src/commands.rs`), `media_location_state_wire_names` and `media_location_status_wire_form` (`api_types/src/phone_media.rs`); manual T-A-GPS replaced by its recorded result in `mobile-ui.md` §9; no new e2e test)
> Last updated: 2026-12-25 (FIX1 Android Photos & videos fixes: tab bar hidden while typing on Android in `leptos_ui/src/mobile/viewport.rs` (`baseline_keeps_the_tallest_height_per_width`, `android_hides_the_tab_bar_while_typing`, `other_platforms_never_hide_the_tab_bar`, `css_hides_the_tab_bar_on_the_attribute`); `card_uses_the_neutral_style`, `submit_is_pinned_under_the_folder_list` in `mobile/screens/photos_card.rs`; `display_names_are_the_sheet_labels` (replaces `display_names_follow_the_folder_name`), `card_hides_when_nothing_is_left_to_offer`, `card_stays_when_the_folders_are_unknown` in `mobile/photos_preset.rs`; the one photo location notice in `mobile/media_location.rs` (`notice_shows_while_not_granted_with_preset_folders`, `notice_depends_on_the_platform`, `unknown_status_asks_nothing`) and `notice_is_shown_once_by_the_folder_list` in `mobile/media_location_watch.rs`; `run_now_keeps_its_size_beside_long_names` in `mobile/screens/backups.rs`; removed `row_label_skips_the_folder_name`, `refusal_warns_only_with_photo_folders`, `unknown_status_shows_nothing`, `warning_row_is_not_duplicated`; no new e2e test)
> Last updated: 2026-12-25 (Q4 shared phone media types: the photo location state/status, the media folder reply and the media scan request/reply now live in `api_types/src/phone_media.rs`, with pinned-JSON serde round-trip tests for every type (incl. the scan reply default and saturating sum); the batch-sum check (`replies_add_up`) moved into `media_scan_wire_forms` there, out of `tauri-plugin-cloudless-device/src/media_scan.rs`; the plugin and `leptos_ui` decode tests now use the shared types; no new e2e test)
> Last updated: 2026-12-24 (A2/A3 Android photo locations and restore: permission state wire form in `tauri-plugin-folder-picker/src/media_location.rs`; `media_location_is_not_applicable_off_android` in `tauri/src/commands.rs`; the ask/warn rule in `leptos_ui/src/mobile/media_location.rs` and its watch in `mobile/media_location_watch.rs`; the shared-storage path filter and batching in `tauri-plugin-cloudless-device/src/media_scan.rs`; restored-path selection in `tauri/src/restore_media_scan.rs`; Original location reachability and the gallery-sentence rule in `mobile/restore_model.rs`; copy tests in `mobile/copy.rs`; device checks T-A-GPS and T-A-PATH are manual, in `mobile-ui.md` §9; no new e2e test)
> Last updated: 2026-12-24 (A1 Android Photos & videos preset: folder discovery and capped measuring in `tauri-plugin-folder-picker/src/media_folders.rs` (12 tests, incl. the wire form); `photo_folders_are_empty_off_android` in `tauri/src/commands.rs`; preset rules in `leptos_ui/src/mobile/photos_preset.rs` (exclusion globs, labels, already-added folders, plan room, outcome, reply decoding); card platform rule and create-failure mapping in `mobile/screens/photos_card.rs`; shared access sheet guard in `mobile/folder_access_sheet.rs`; copy, size line and plural/list helpers in `mobile/copy.rs`; the photo folder load site added to `load_error_lint_tests.rs`; no new e2e test)
> Last updated: 2026-12-25 (RESTORE-MTIME: restored files keep the modified time recorded at backup: seven writer tests in `local_fs_restore_file_writer.rs` (original time set, access time untouched, no time keeps the restore time, Overwrite, a refused time never fails the write, a failed write cleans up, a pre-1980 time on unix) and six restore job tests in `restore_job.rs` (the pure version filter, and through the restore loop: new file, Overwrite, Keep both copy, Skip if exists untouched, failed lookup still restores); no new e2e test)
> Last updated: 2026-12-23 (MOB-UI adopt: the phone versions sheet shows the shared history limit note through the read-only `get_plan_limits` loader; `history_note_comes_from_the_read_only_plan_limits` in `mobile/screens/versions.rs` replaces the old phone-only `history_note_has_no_upgrade_wording` seam test)
> Last updated: 2026-12-23 (SCAN-1: a missing or unreadable source folder fails the scan without touching the index (`filesystem_scan.rs`, four new tests, `test_scan_nonexistent_directory` now expects an error) and a backup run of it ends `Failed` with a plain-words reason, not "up to date" (`backup_job.rs`, five `start_backup` tests on mocks and a local-filesystem storage); no new e2e test)
> Last updated: 2026-12-23 (MOB-H: read-only `get_plan_limits` Tauri command tests in `commands.rs` (limits from one port call, no scheduler or auto-backup side effect, errors mapped for the UI); version history note in `shared_ui/src/history_note.rs` (text, singular day, zero days, no note when unlimited, no sales wording) and the per-session limits cache in `leptos_ui/src/components/plan_limits.rs`; no new e2e test)
> Last updated: 2026-12-21 (COMPAT-1: unknown storage types: `api_types` `remote_storage.rs` (known types round-trip byte for byte, `FutureCloud` loads as `Unknown` in a storage list and entity, `FromStr` stays strict, create requests refuse to serialize or accept `Unknown`); the real HTTP adapters against a fixed-JSON local server (`test_json_server.rs`): `list_with_unknown_storage_type_loads`, `device_folder_list_with_unknown_storage_type_loads`, `all_folders_list_with_unknown_storage_type_loads`; `storage_factory.rs` guard and `open_backup_storage` refusing an unknown type before decrypting; `partition_sets_aside_folders_on_unknown_storage_types` in `backup_config.rs`; UI label, icon and note helpers in `common.rs` and the unreadable-folder text in `unreadable_folders.rs`; no new e2e test)
> Last updated: 2026-12-19 (Admin routes: `require_super_admin` in `core/user/application.rs` (four tests) and route access tests in `web/routes/mod.rs` (401 without token, 403 for a regular user, allowed for a super admin on every admin-only route, including `GET /api/policy/version/{id}`; public and per-user routes unchanged))
> Last updated: 2026-12-17 (DBX: Dropbox storage (preview): `dropbox_storage_adaptor_tests.rs` runs the adaptor against an in-process fake Dropbox (`fake_dropbox.rs`) with a zero-delay retry policy: roundtrip and paging, 401 refresh once, revoked refresh token as `AuthTokenExpired`, 429 `Retry-After`, 503, dropped connections, case-insensitive paths, odd and long names; Tauri `dropbox_auth.rs` and shared `oauth_flow.rs` helpers; UI provider and reconnect mapping; `api_types` Dropbox variant)
> Last updated: 2026-12-17 (S3-010 reconnect: S3 `InvalidAccessKeyId` / `SignatureDoesNotMatch` on a storage-bound `S3StorageAdaptor` are `AuthTokenExpired` (storage marked for reconnect), `AccessDenied` and other 403 codes stay `Internal`; a body-less HEAD 403 is classified by a one-byte ranged GET; a mid-file `AuthTokenExpired` now stops the backup job. New tests: `fake_s3_denial.rs` stub, five credential tests in `s3_storage_adaptor.rs` (replacing `denied_credentials_fail_every_storage_call_loudly`), four S3 job tests in `backup_job.rs`; `s3_regressions.rs` fakes return the new error)
> Last updated: 2026-12-17 (S3-010, v0.10.0 S3 regression slice: deterministic credential-denial -> reconnect -> resume -> byte-identical restore and two-devices-one-bucket tests on the `backup_file` fakes (`backup_file/tests/s3_regressions.rs`); the real `S3StorageAdaptor` against a local 403 stub (`denied_credentials_fail_every_storage_call_loudly`); `FakeVersionServer` now keys files by `(backup_config_id, name_blind_index)` like the server; new "S3 regression audit (v0.10.0)" section lists what is proven locally and what still needs a live run)
> Last updated: 2026-12-17 (OneDrive recovery regressions: `onedrive_storage_adaptor.rs` drives the real adaptor against the local fake (`fake_google_drive.rs` now also answers Graph app-folder calls and plays back scripted 429/503/403/401 replies and dropped connections) for 429/503/drop recovery, giving up after the policy's attempts, one refresh per 401, revoked refresh token without backoff, no refresh loop on a second 401, transient token-endpoint failure, `AuthTokenExpired` vs Network at build, missing objects and 403; the adaptor takes its retry policy as a field so tests use zero delays (`retry_with_policy_uses_the_given_policy`); `onedrive_auth.rs` callback denial, missing code/state, code decoding and a token response without a refresh token).
> Last updated: 2026-12-15 (CLI-FIX: `how_to_text_is_static_instructions` also checks that HOW-TO-RECOVER.txt links the docs page `docs/recovery-without-cloudless.md` on a line of its own instead of the bare Releases page).
> Last updated: 2026-12-15 (LOG-2: the test log capture (`core/src/test_log_capture.rs`) uses one process-wide router dispatcher instead of a per-test `set_default`, so `backup_file_logs_no_info_line_and_chunk_lines_only_at_trace` and `one_backed_up_file_writes_exactly_one_info_line_with_timings` no longer lose the span or TRACE lines at random; new unit tests in `test_log_capture.rs` cover a callsite first hit on an uncaptured thread, per-thread isolation, guard drop and nesting, and recorded fields)
> Last updated: 2026-12-15 (UI-TABS-1: the Backup page has one tab row `Backups | Backup reports | Restore reports` (tablist/tab/tabpanel, `aria-selected`) instead of "Backups | Reports" plus a second "Backup reports | Restore reports" row; the status chips show only on the two report tabs, each list keeps its own chip state; an interrupted restore's "View report" opens Restore reports (`backup_view.rs`, `interrupted_restore_banner.rs`, `sidebar.rs` tests; e2e `restore.e2e.ts` one-tab-row and 960 px checks, `backup-reports.e2e.ts` deep links to Backup reports; `backup.e2e.ts`, `backup-progress-views.e2e.ts` use `openBackupTab`)
> Last updated: 2026-12-15 (CLI-REL B: release workflow `release-recovery-cli.yml` for `cloudless-recover`: `scripts/test-recovery-cli-release-guard.sh` self-tests the release guard against fixture tags in a temporary git repository with a fake `gh` (bad names, lightweight tag, version mismatch, commit not on main, tag not at the run commit, existing release, missing/failed/running CI, API error fails closed), the release mode (a tag push is always a dry run; only a manual run with `dry_run=false` creates the draft), the release-file check (exactly three archives and SHA256SUMS, hashes match) and the release-notes renderer; it runs in the workflow's `self-test` job on pull requests and before every release run).
> Last updated: 2026-12-15 (HIST-1, POLISH-1, REP-2 and the e2e log path: a folder card says "N files protected" from the local index (`count_backed_up` in `sqlite_local_index.rs`, `count_protected_files` in `browse.rs`); a run that handled only part of the folder says why ("This run backed up 1 new or changed file. 3 other files were already backed up and unchanged."), a stopped run says how far it got, and the Files cell has a tooltip (`report_history.rs` tests; e2e `backup-reports.e2e.ts`); the live card shows "About 3 min left · 1.2 MB/s" once 20 s and 5 files have passed, updated at most every 5 s, never NaN, negative or Infinity (`backup_eta.rs`, `backup_progress_card.rs` tests; e2e `backup-progress-views.e2e.ts`, `etaProblems` in `progress-views.ts`); the report's file table sorts by File, Original size, Stored and Status from its headers, with `aria-sort` (`report_file_sort.rs` tests; e2e `backup-reports.e2e.ts`); the Dashboard says "Your last backup was cancelled. Run it again to finish the rest." in a neutral style when the only failed latest backup was a cancel (`dashboard.rs` tests; e2e `backup-reports.e2e.ts`); Files version rows, Dashboard recent jobs and Settings cleanup runs use the compact date, storage Added the short date, all with seconds in the tooltip (e2e `files.e2e.ts`, `settings.e2e.ts`, `backup-reports.e2e.ts`); expanded Files version rows no longer start at opacity 0, so they show while the window is hidden (`expand_in_animation_never_hides_the_row`; the Files expand test now waits for a displayed version date); a report open when its run ends keeps the run's final live numbers until the refetched row is no longer "running", instead of showing "Running, 0 of 0, 0 B" for a moment (`report_keeps_live_numbers_until_the_row_stops_running` in `backup_view.rs`; e2e `backup-progress-views.e2e.ts`); e2e and dev builds log under `CLOUDLESS_DATA_DIR/logs` (`logging.rs`, `account_state.rs` tests, `app-log.test.ts`)).
> Last updated: 2026-12-15 (CLI-REL A: release artifacts of `cloudless-recover`: the ignored test `artifact_fixture.rs` writes a fixture with the real export writer (a file over 4 MiB, unicode and spaces, two versions, a bin file, the v0.7.0 chunk) and checks it restores; `scripts/verify-recovery-cli-artifact.sh` runs each built archive against it (list, verify, restore by SHA-256, wrong key exit 2, deleted chunk exit 1, --help) in `recovery-cli-build.yml`, on the runners and in debian and alpine containers, with its own self-test `scripts/test-verify-recovery-cli-artifact.sh`; the CLI tests can target a built binary with `CLOUDLESS_RECOVER_BIN`). Previously 2026-12-15 (REP-1: backup reports in plain words: a cancelled backup shows a neutral "Cancelled" pill and "You stopped this backup. Files already uploaded are kept. The next run continues from where it stopped." with no Technical details, found by one detail request per visible failed row, cached for the session (it stays under the Failed filter); the Saved cell is "-" for stopped and failed rows and a bare percentage ("11.4%", "0%") for finished ones, never "See report"; no Job column in either Reports list (the id is in Advanced details); "Finished" replaces "Completed" on the detail, with one compact date format and seconds in the tooltip; the running report shows the progress bar and Cancel and refreshes its table one second after the live count changes; an identical copy reads "Already stored" and the "Reused" column reads "1 of 1 parts"; "1 system file hidden" with "Show system files" / "Hide system files"; a successful restore says "Finished 12 min ago" and leaves the Dashboard once Files showed it or after 30 minutes; a running folder card shows only Running and one "View report" link, and Run Now explains "Another backup is running" (unit tests in `backup_view.rs`, `state.rs`, `dashboard.rs`; e2e `backup-reports.e2e.ts` in the default suite, new checks in `backup.e2e.ts` and `restore.e2e.ts`, helpers `e2e/helpers/report-wording.ts` with `report-wording.test.ts`). Previously 2026-12-15 (PROG-1: live backup progress: the live card (Dashboard and Backup > Backups, `backup_progress_card.rs`) names the running backup and shows "X of N files done", a bar by source bytes processed, "A of B processed" and "C stored" with one explanation of stored; stored never goes down while a file uploads (reducer replays in `state.rs` `backup_progress_tests`, text builders, `running_backup_label`); the running Reports row shows "done / total", the live Stored and "Calculating..." then "In progress" for Saved (`report_row_cells` tests in `backup_view.rs`); `backup-progress-views.e2e.ts` is now in the default suite, `stored-never-decreases` passes, and new invariants `bar-never-decreases` and `card-names-backup`). Previously 2026-12-14 (LOG-1: the desktop log keeps 5 older files of up to 5 MB (`rust/tauri/src/logging.rs` tests); one backed-up file writes one INFO line with timings and the chunk lines are TRACE (`one_backed_up_file_writes_exactly_one_info_line_with_timings`, `backup_file_logs_no_info_line_and_chunk_lines_only_at_trace`, test log capture in `rust/core/src/test_log_capture.rs`); emails in log lines are masked (`log_redaction.rs` tests); millisecond timing helpers (`timing.rs` tests)). Previously 2026-12-14 (REC-6: "Recovery without CloudLess" UI: Settings › Security card status table (only `ready` is green, `None` included), result labels, already-running block, skipped versions, remove confirmation copy and results, storage name fallback, notice visibility, copy rules (`recovery_export_copy.rs`), relative time boundaries (`common.rs`), switch classes, notice `via` wire names; per-account "notice seen" flag with atomic write, per-account isolation, stale temp and corrupt files, concurrent saves (`tauri/src/recovery_notice.rs`); Settings e2e checks the card, its switch, a named storage row with a known badge, the remove dialog (Cancel) and the guide at both window sizes, not run locally). Previously 2026-12-14 (E2E-VID-1: opt-in spec `backup-progress-views.e2e.ts` samples the dashboard widget, the Backup > Reports list and the newest report during one long backup and checks that the three views agree (totals, completed within total, completed and stored never going down, a rate bound, view load time, agreement at the end), writing a JSON and markdown table to `e2e/_results_/`; opt-in frame recorder `E2E_RECORD=1` (`e2e/helpers/recorder.ts`) stitches WebDriver screenshots into an MP4; `E2E_SPEC` runs chosen specs; the app's stdout now goes to `e2e/_logs/app-stdout.log` instead of an unread pipe that froze the app once full; unit tests `recorder.test.ts`, `spec-select.test.ts`, `progress-views.test.ts`). Previously 2026-12-14 (REC-5: delete-the-server-database recovery E2E `recover_after_server_database_is_dropped` (real api_server in-process on its own database, real backups, exports after each backup and after GC, then the database is dropped and `cloudless-recover` alone lists, verifies and restores; wrong key, corrupted newest slot, a GC-deleted version, a deleted chunk, a legacy-format chunk) in `rust/recovery_cli/tests/recover_without_server.rs`, run in the CI integration job; measurements `measure_export_paging_at_scale` and `measure_recovery_index_scale` (`recovery_scale.rs`)). Previously 2026-12-14 (REC-4: offline recovery tool `cloudless-recover` (`rust/recovery_cli`): integration tests run the real binary against a storage folder written by the real recovery export (list, verify and restore round trip, `--match`, wrong key exits 2 without echoing it, a deleted chunk fails only its file, a truncated newest slot falls back to the older one, unsafe names and a symlink in `--out` stay inside `--out`, split download folders, a damaged duplicate chunk copy, `--all-versions`, `--include-bin`, an empty folder exits 2) in `rust/recovery_cli/tests/recover.rs`; unit tests for key input, discovery, slot choice, paths and naming, the read-only storage, the catalog, exit codes and output; `validate_relative_restore_path` moved to `core/domain/restore_path.rs` with its tests). Previously 2026-12-14 (REC-3 follow-up: the recovery export stops when the signed-in account changes: a switch or sign-out before the first page, after paging, before the first part put, between the last part and the root, or between the root and the keyfile ends the export with `AccountChanged`, no write after the switch, no keyfile and no state recorded; `export_storages` does not start later storages; removal stops deleting; a queued trigger for the old account does not start (`core/applications/recovery_export/tests.rs`, `tauri/src/recovery_export.rs`)). Previously 2026-12-14 (UI-FILES-1: Files Bin view footer shows the Bin's own count and nothing when the Bin is empty, not the main list's count; Load More hidden in the Bin view (`footer_*` tests in `main_layout/files_view.rs`)). Previously 2026-12-14 (REC-3: app-side recovery export writer, triggers and state, no UI: writer tests against a scripted server and in-memory storage (`core/applications/recovery_export/tests.rs`: write order, unchanged skip, slot rotation, failed root or part, disabled, no recovery key, old server, inconsistent pages, single-flight, state recording, skipped sum), a round trip and removal through `LocalFsStorageAdaptor` in a temp folder decoded with the recovery key alone, state transitions and single-flight (`state.rs`), trigger helpers (`triggers.rs`), the HTTP adapter's empty-404 rule, the per-account JSON state file (`adapters/json_file_recovery_export_state.rs`), the desktop trigger pickers (`tauri/src/recovery_export.rs`) and the status types' JSON. Previously 2026-12-14 (REC-2 follow-up: recovery export byte fields are standard padded base64 through the shared `api_types::base64_bytes` helper, also used by the index body (`base64_bytes.rs` tests; `byte_fields_are_base64_strings_not_number_arrays` and `invalid_base64_in_a_page_is_refused` in `api_types/src/recovery_export.rs`; `server_export_page_maps_onto_the_index_body` in the recovery index tests). REC-2: recovery export endpoint and setting: unit tests for the page limits (`core/ports/recovery_export.rs`), the page assembly and skip rules (`core/recovery_export/application.rs`) and the API types (`api_types/src/recovery_export.rs`); ignored database tests in `infra/psql/pg_recovery_export_repo.rs` for ownership, the status filter, version and chunk-ref paging, unreadable storage_meta, stale uploads, retired devices and the setting). Previously 2026-12-11 (GDRV-1: nightly Google Drive backup and restore against a real test account (`e2e_gdrive_restore.rs`, `nightly-google-drive.yml`): two backups of a mixed file set, both versions restored and compared by SHA-256, dedup checked by events and by the Drive object count, then a new computer restores the latest; per-run Drive folder deleted even on failure, older `cloudless-ci-*` folders swept; unit tests for the credential, folder-name, sweep and test-data rules; e2e helpers shared through `rust/core/tests/common/mod.rs`; Python unit tests for the authorisation script (`scripts/test_gdrive_ci_authorize.py`)). Previously 2026-12-10 (FMT-1: `dropped_receiver_never_marks_the_version_complete` made deterministic (gated storage, waits for the backup task to end instead of sleeping). FMT-1 stage 5: Google Drive and OneDrive chunk uploads and downloads get a size-aware deadline (60 s plus the payload at 32 KiB/s) instead of the 60-second metadata timeout (`transfer_deadline.rs` tests, including a full incompressible chunk object within the bound; Drive and OneDrive request deadline tests; SFTP per-packet timeout test). FMT-1 stage 4: chunks are exactly 4 MiB except the last, whatever the read sizes (`fixed_size_chunker.rs` tests, shared short-read test reader); a version left part-way with other chunk boundaries moves to a new version, at most once per run, and is marked complete only when its server chunk list is exactly the produced chunks (new backup_file and backup_job tests); existing 2 MiB legacy and v2 chunks restore and are recognised as already restored (new restore_file and already_restored tests); `slot_holding_different_data_still_fails_the_chunk` removed (that case now moves to a new version). FMT-1: chunk object format v2 with a keyed chunk id and authenticated header, reading older chunks by the row-first read rule (`chunk_format_v2.rs`, `chunk_codec.rs`, new backup_file, already_restored and restore_file tests); key-derivation settings stored with the password-wrapped key in PHC form, bare salt still unlocks, unknown forms ask to update the app (`kdf_settings.rs`, kek and user application tests); golden fixtures for the formats written before v2; data written by desktop v0.7.0 unlocks and restores (`released_app_compat.rs`)). Previously 2026-12-09 (REL-10: lookups by an unknown id answer 404 instead of 500 (backup config get/toggle/rename, backup and restore job detail, remote storage get, blog/email template/policy updates), another user's id fails the same way (`e2e_unknown_or_foreign_ids_are_not_found`, `require_row` unit tests); `user/me` for an account that no longer exists answers 401 (`get_me` unit tests)). Previously 2026-12-09 (REL-8: two accounts taking turns on one computer keep their own local index, folders and files (`e2e_account_switch_keeps_local_state_per_account`, `account-switch.e2e.ts`); a local index put back from an older copy catches up with the server: a new version on top of the server's latest, no 409 loop, unreadable files not marked as backed up (`e2e_index_behind_server_catches_up_without_409_loop`); replacing a computer in the desktop UI: computer B signs in, replaces A at the one-computer limit and restores A's file (`replace-computer-a.e2e.ts`, `replace-computer-b.e2e.ts`, e2e-only machine id override `CLOUDLESS_E2E_MACHINE_ID` with `machine_id` unit tests; B fails at once with the error text when unlock or the device step shows an error)). Previously 2026-12-09 (REL-9: looking up a computer by a machine id that is not registered answers 404 NotFound instead of 500, so the desktop app reaches the register / choose / replace step (`e2e_unknown_device_lookup_is_not_found`, local device repo `missing_device_is_not_found` / `existing_device_is_returned`, `not_found_maps_to_404_with_body`)). Previously 2026-12-09 (REL-4: conflict responses carry `code` and `latest_version`, compatible both ways (api_types conflict body tests, server conflict mapping tests, backup_file old/new server tests, version_conflict tests); shared local index renamed after the account split (account_local_index rename tests); pinned Argon2id settings (kek tests); webview capability narrowed (capabilities_lint tests); restart after update install (`restart_after_install_only_where_the_updater_does_not_relaunch`)). Previously 2026-12-08 (VIS-1 follow-up: every shared `Modal`/`ConfirmDialog` is mounted on `<body>` through a portal, so a dialog opened inside a `.glass` card (blur makes it the containing block of fixed elements) is positioned against the window; Settings e2e checks the Run cleanup? dialog at both sizes; the layout check tests each size at the largest the screen allows, never sends an invalid window size, works when the WebDriver reports a 0x0 window rect, and restores the window it found; new e2e helper unit tests `e2e/helpers/window-fit.test.ts` (`npm run test:unit`); new shared_ui `modal_backdrop_is_rendered_through_a_portal`, `backdrop_class_covers_the_window`). Previously 2026-12-08 (VIS-1: the setup wizard stepper fits its card; new e2e layout check `e2e/helpers/layout.ts` (`assertLayoutFits`) runs at the default and minimum window size on the setup wizard, login, unlock, main views, settings tabs and dialogs; new leptos_ui `step_list_has_one_column_per_step`, `labels_wrap_and_connector_adds_no_width`, `step_state_follows_current_index`). Previously 2026-12-07 (BOUND-1 stage 2: payment code left the public repo: subscription, checkout, webhook and checkout-policy tests removed with their code; the schedule picker and scheduler start honour `min_schedule_interval_secs` (api_types `schedule_interval_*`, leptos_ui `schedule_options_follow_min_interval`, Tauri `schedule_interval_refusal_*` and `settings_within_capabilities_raises_short_interval`); Settings e2e checks no plan row; BOUND-1: plans replaced by capabilities: `GET /api/account/capabilities`, `LIMITS_MODE=unlimited|fixed` with `LIMIT_*`, refusals are 409 `limit_reached` naming the limit, allowed value, a plan-free message and an optional upgrade URL (`e2e_capability_limits_enforcement`, `e2e_replace_device_with_limits_restore`, new `e2e_capability_limits_hold_under_concurrency`, capabilities api_types/config/provider/error unit tests, limit-reached Tauri and UI tests); the version history cutoff now also applies to the backed-up files list; subscription tier tests, checkout modal and checkout policy UI removed; Settings e2e checks no plan row and the generic scheduled-backups note; SEC-1: sign-out revokes the session on the server, only that session, safe to repeat, best effort from the app (`e2e_logout_revokes_only_this_session`, auth `logout` and `revoke_session` tests); SEC-1: first-time encryption setup and a first recovery key are saved create-only, so two concurrent setups keep one key (`e2e_encryption_key_create_only`, `e2e_concurrent_setup_encryption_keeps_one_key`, create-only unit tests); SEC-1: server config Debug output redacts secrets (config Debug tests); FIX-1: restore job writes check the ids they reference: a restore job only for the caller's own backup config, a restore job file only for the caller's own file version, otherwise NotFound; the owner can still restore an older version of a single file, and another of the user's devices can restore a device's backups (`e2e_restore_job_writes_check_ownership`, `e2e_concurrent_devices_restore_other_device_backup`); FIX-1: backup job writes check ownership: creating a job, adding or completing a job file, completing a job and logging cleanup files are NotFound for another user's job or config and still work for the owner, including retried completions (`e2e_backup_job_writes_check_ownership`, `require_affected` now shared in `infra/psql/mod.rs`); FIX-1: closing backup jobs an earlier app run left 'running' is per device: only the resolved device's own jobs, only for a device the user owns, once per device per app process (`e2e_concurrent_devices_stale_backup_cleanup_is_per_device`, stale-job cleanup unit tests, `require_owned_device`, api_types request tests); Settings e2e reads the Original data and Storage used values from their own rows instead of matching page text; Scheduler start after device resolution: auto-backup no longer starts in `unlock_encryption` but after the device step (`Proceed`), registering this device, replacing a computer or mobile resolution, never while the step is pending or on a restore-only computer (scheduler start-gate tests); Email log opt-in: `EMAIL_PROVIDER=log` never logs recipient addresses and logs bodies only with `EMAIL_LOG_BODY` on, recipient redacted (log email adapter tests); SMALL-1: S3 reconnect with new keys tested before saving (`rekey_s3_credentials`, `reconnect_remote_storage`, redacted request Debug, reconnect form); SMALL-1: a resumed "Keep both" restore recognises a file already written before the drop by its size and per-chunk SHA-256 and records it as skipped instead of writing a `name (n)` duplicate (`already_restored` tests, Keep-both resume tests, network-drop Phase 6); SMALL-1: GC closes the run even when a storage can't be fetched, decrypted or opened, then reports that storage as an error; local-folder delete of an already-missing object succeeds only while the storage folder and the object's folder are present; DEV-1 run 2: desktop device step ("New computer?" / "Replace a computer", replace dialog, replaced-computer screen), restore-only mode, device cards and replaced-folder labels in Files and Settings, `DeviceStep` and restore-only Tauri tests; DEV-1 run 1: replacing a computer: `e2e_replace_device_with_limits_restore`, device and folder limits now 409 Conflict with a message instead of 403, `decide_device_step` table, replace HTTP adapter error mapping, replace application and api_types tests; DEP-1: SFTP backup pipeline now also restores and compares every file; SFTP adaptor tests for OpenSSH host-key fingerprints and private key formats; UX-2 GC fix: a GC run with nothing to collect, or whose storage deletes all fail, is still confirmed and ends completed; a failed confirm is an error; restore-resume integration test counts skipped files; run 5: compact dates in job tables, update banner in the page flow, add-folder buttons open the Backups wizard, no unwrap/expect in leptos_ui, CloudLess spelling lint, plain job report errors with technical details, Name required only after touch, restore file count hidden until known; run 4: friendly error text with user-facing Tauri errors, Bin confirmation with Undo and retention note, cleanup confirmation and retention warning, wizard Back/Continue reusing the connected storage and Sign out, one OAuth wait at a time with timeout and cancel, labelled inputs and search fields, `aria-current` navigation, Settings tabs, switch and progress bar roles, visible focus rings, plan name in the checkout modal, skipped files reported apart from restored and one restore at a time, factual security summary; run 3: accessible dialogs on shared `Modal` with a11y-modals e2e, disable/bin/discard/sign-out confirmations, Lock and Sign out clear the session, cancel backup and restore, resumable restore failures, Keep both by default, first-backup choice after setup, storage probe steps, forgot-password errors, plan check errors, UX lints and token contrast; run 2: policy gate and checkout modal fail loudly, load errors with Retry instead of empty states, honest dashboard protection status, backup outcome panel, cleanup days 1-3650 with confirmation, latest restorable version, incomplete versions cannot be restored; run 1: recovery key in the setup wizard, Settings Create/Replace, encryption setup guard, 12-character password rule, Tauri command argument lint, auto-backup decision tests)
> Last updated: 2026-12-15 (ONB-1: Google Drive consent: before Connect (setup wizard, Settings) and Reconnect the app says to leave the Drive box ticked on Google's screen, with one shared text and no "drive.file scope" jargon (`storage/google_drive_consent.rs` tests); a token without the Drive scope is a typed "permission not granted" error, sent as `internal` + `user_facing` + `reason: "permission_not_granted"` so older UI builds still show the message (`error.rs`, `google_auth.rs` tests, including empty and identity-only scope lists); the UI shows a calm notice with "Try again" that restarts the flow with the same storage name or the same Reconnect, other errors keep the red alert (`common.rs`, `google_drive_consent.rs` tests); real Google consent is a manual check, not automated). Previously 2026-12-15 (REP-1: backup reports in plain words: a cancelled backup shows a neutral "Cancelled" pill and "You stopped this backup. Files already uploaded are kept. The next run continues from where it stopped." with no Technical details, found by one detail request per visible failed row, cached for the session (it stays under the Failed filter); the Saved cell is "-" for stopped and failed rows and a bare percentage ("11.4%", "0%") for finished ones, never "See report"; no Job column in either Reports list (the id is in Advanced details); "Finished" replaces "Completed" on the detail, with one compact date format and seconds in the tooltip; the running report shows the progress bar and Cancel and refreshes its table one second after the live count changes; an identical copy reads "Already stored" and the "Reused" column reads "1 of 1 parts"; "1 system file hidden" with "Show system files" / "Hide system files"; a successful restore says "Finished 12 min ago" and leaves the Dashboard once Files showed it or after 30 minutes; a running folder card shows only Running and one "View report" link, and Run Now explains "Another backup is running" (unit tests in `backup_view.rs`, `state.rs`, `dashboard.rs`; e2e `backup-reports.e2e.ts` in the default suite, new checks in `backup.e2e.ts` and `restore.e2e.ts`, helpers `e2e/helpers/report-wording.ts` with `report-wording.test.ts`). Previously 2026-12-15 (PROG-1: live backup progress: the live card (Dashboard and Backup > Backups, `backup_progress_card.rs`) names the running backup and shows "X of N files done", a bar by source bytes processed, "A of B processed" and "C stored" with one explanation of stored; stored never goes down while a file uploads (reducer replays in `state.rs` `backup_progress_tests`, text builders, `running_backup_label`); the running Reports row shows "done / total", the live Stored and "Calculating..." then "In progress" for Saved (`report_row_cells` tests in `backup_view.rs`); `backup-progress-views.e2e.ts` is now in the default suite, `stored-never-decreases` passes, and new invariants `bar-never-decreases` and `card-names-backup`). Previously 2026-12-14 (LOG-1: the desktop log keeps 5 older files of up to 5 MB (`rust/tauri/src/logging.rs` tests); one backed-up file writes one INFO line with timings and the chunk lines are TRACE (`one_backed_up_file_writes_exactly_one_info_line_with_timings`, `backup_file_logs_no_info_line_and_chunk_lines_only_at_trace`, test log capture in `rust/core/src/test_log_capture.rs`); emails in log lines are masked (`log_redaction.rs` tests); millisecond timing helpers (`timing.rs` tests)). Previously 2026-12-14 (REC-6: "Recovery without CloudLess" UI: Settings › Security card status table (only `ready` is green, `None` included), result labels, already-running block, skipped versions, remove confirmation copy and results, storage name fallback, notice visibility, copy rules (`recovery_export_copy.rs`), relative time boundaries (`common.rs`), switch classes, notice `via` wire names; per-account "notice seen" flag with atomic write, per-account isolation, stale temp and corrupt files, concurrent saves (`tauri/src/recovery_notice.rs`); Settings e2e checks the card, its switch, a named storage row with a known badge, the remove dialog (Cancel) and the guide at both window sizes, not run locally). Previously 2026-12-14 (E2E-VID-1: opt-in spec `backup-progress-views.e2e.ts` samples the dashboard widget, the Backup > Reports list and the newest report during one long backup and checks that the three views agree (totals, completed within total, completed and stored never going down, a rate bound, view load time, agreement at the end), writing a JSON and markdown table to `e2e/_results_/`; opt-in frame recorder `E2E_RECORD=1` (`e2e/helpers/recorder.ts`) stitches WebDriver screenshots into an MP4; `E2E_SPEC` runs chosen specs; the app's stdout now goes to `e2e/_logs/app-stdout.log` instead of an unread pipe that froze the app once full; unit tests `recorder.test.ts`, `spec-select.test.ts`, `progress-views.test.ts`). Previously 2026-12-14 (REC-5: delete-the-server-database recovery E2E `recover_after_server_database_is_dropped` (real api_server in-process on its own database, real backups, exports after each backup and after GC, then the database is dropped and `cloudless-recover` alone lists, verifies and restores; wrong key, corrupted newest slot, a GC-deleted version, a deleted chunk, a legacy-format chunk) in `rust/recovery_cli/tests/recover_without_server.rs`, run in the CI integration job; measurements `measure_export_paging_at_scale` and `measure_recovery_index_scale` (`recovery_scale.rs`)). Previously 2026-12-14 (REC-4: offline recovery tool `cloudless-recover` (`rust/recovery_cli`): integration tests run the real binary against a storage folder written by the real recovery export (list, verify and restore round trip, `--match`, wrong key exits 2 without echoing it, a deleted chunk fails only its file, a truncated newest slot falls back to the older one, unsafe names and a symlink in `--out` stay inside `--out`, split download folders, a damaged duplicate chunk copy, `--all-versions`, `--include-bin`, an empty folder exits 2) in `rust/recovery_cli/tests/recover.rs`; unit tests for key input, discovery, slot choice, paths and naming, the read-only storage, the catalog, exit codes and output; `validate_relative_restore_path` moved to `core/domain/restore_path.rs` with its tests). Previously 2026-12-14 (REC-3 follow-up: the recovery export stops when the signed-in account changes: a switch or sign-out before the first page, after paging, before the first part put, between the last part and the root, or between the root and the keyfile ends the export with `AccountChanged`, no write after the switch, no keyfile and no state recorded; `export_storages` does not start later storages; removal stops deleting; a queued trigger for the old account does not start (`core/applications/recovery_export/tests.rs`, `tauri/src/recovery_export.rs`)). Previously 2026-12-14 (UI-FILES-1: Files Bin view footer shows the Bin's own count and nothing when the Bin is empty, not the main list's count; Load More hidden in the Bin view (`footer_*` tests in `main_layout/files_view.rs`)). Previously 2026-12-14 (REC-3: app-side recovery export writer, triggers and state, no UI: writer tests against a scripted server and in-memory storage (`core/applications/recovery_export/tests.rs`: write order, unchanged skip, slot rotation, failed root or part, disabled, no recovery key, old server, inconsistent pages, single-flight, state recording, skipped sum), a round trip and removal through `LocalFsStorageAdaptor` in a temp folder decoded with the recovery key alone, state transitions and single-flight (`state.rs`), trigger helpers (`triggers.rs`), the HTTP adapter's empty-404 rule, the per-account JSON state file (`adapters/json_file_recovery_export_state.rs`), the desktop trigger pickers (`tauri/src/recovery_export.rs`) and the status types' JSON. Previously 2026-12-14 (REC-2 follow-up: recovery export byte fields are standard padded base64 through the shared `api_types::base64_bytes` helper, also used by the index body (`base64_bytes.rs` tests; `byte_fields_are_base64_strings_not_number_arrays` and `invalid_base64_in_a_page_is_refused` in `api_types/src/recovery_export.rs`; `server_export_page_maps_onto_the_index_body` in the recovery index tests). REC-2: recovery export endpoint and setting: unit tests for the page limits (`core/ports/recovery_export.rs`), the page assembly and skip rules (`core/recovery_export/application.rs`) and the API types (`api_types/src/recovery_export.rs`); ignored database tests in `infra/psql/pg_recovery_export_repo.rs` for ownership, the status filter, version and chunk-ref paging, unreadable storage_meta, stale uploads, retired devices and the setting). Previously 2026-12-11 (GDRV-1: nightly Google Drive backup and restore against a real test account (`e2e_gdrive_restore.rs`, `nightly-google-drive.yml`): two backups of a mixed file set, both versions restored and compared by SHA-256, dedup checked by events and by the Drive object count, then a new computer restores the latest; per-run Drive folder deleted even on failure, older `cloudless-ci-*` folders swept; unit tests for the credential, folder-name, sweep and test-data rules; e2e helpers shared through `rust/core/tests/common/mod.rs`; Python unit tests for the authorisation script (`scripts/test_gdrive_ci_authorize.py`)). Previously 2026-12-10 (FMT-1: `dropped_receiver_never_marks_the_version_complete` made deterministic (gated storage, waits for the backup task to end instead of sleeping). FMT-1 stage 5: Google Drive and OneDrive chunk uploads and downloads get a size-aware deadline (60 s plus the payload at 32 KiB/s) instead of the 60-second metadata timeout (`transfer_deadline.rs` tests, including a full incompressible chunk object within the bound; Drive and OneDrive request deadline tests; SFTP per-packet timeout test). FMT-1 stage 4: chunks are exactly 4 MiB except the last, whatever the read sizes (`fixed_size_chunker.rs` tests, shared short-read test reader); a version left part-way with other chunk boundaries moves to a new version, at most once per run, and is marked complete only when its server chunk list is exactly the produced chunks (new backup_file and backup_job tests); existing 2 MiB legacy and v2 chunks restore and are recognised as already restored (new restore_file and already_restored tests); `slot_holding_different_data_still_fails_the_chunk` removed (that case now moves to a new version). FMT-1: chunk object format v2 with a keyed chunk id and authenticated header, reading older chunks by the row-first read rule (`chunk_format_v2.rs`, `chunk_codec.rs`, new backup_file, already_restored and restore_file tests); key-derivation settings stored with the password-wrapped key in PHC form, bare salt still unlocks, unknown forms ask to update the app (`kdf_settings.rs`, kek and user application tests); golden fixtures for the formats written before v2; data written by desktop v0.7.0 unlocks and restores (`released_app_compat.rs`)). Previously 2026-12-09 (REL-10: lookups by an unknown id answer 404 instead of 500 (backup config get/toggle/rename, backup and restore job detail, remote storage get, blog/email template/policy updates), another user's id fails the same way (`e2e_unknown_or_foreign_ids_are_not_found`, `require_row` unit tests); `user/me` for an account that no longer exists answers 401 (`get_me` unit tests)). Previously 2026-12-09 (REL-8: two accounts taking turns on one computer keep their own local index, folders and files (`e2e_account_switch_keeps_local_state_per_account`, `account-switch.e2e.ts`); a local index put back from an older copy catches up with the server: a new version on top of the server's latest, no 409 loop, unreadable files not marked as backed up (`e2e_index_behind_server_catches_up_without_409_loop`); replacing a computer in the desktop UI: computer B signs in, replaces A at the one-computer limit and restores A's file (`replace-computer-a.e2e.ts`, `replace-computer-b.e2e.ts`, e2e-only machine id override `CLOUDLESS_E2E_MACHINE_ID` with `machine_id` unit tests; B fails at once with the error text when unlock or the device step shows an error)). Previously 2026-12-09 (REL-9: looking up a computer by a machine id that is not registered answers 404 NotFound instead of 500, so the desktop app reaches the register / choose / replace step (`e2e_unknown_device_lookup_is_not_found`, local device repo `missing_device_is_not_found` / `existing_device_is_returned`, `not_found_maps_to_404_with_body`)). Previously 2026-12-09 (REL-4: conflict responses carry `code` and `latest_version`, compatible both ways (api_types conflict body tests, server conflict mapping tests, backup_file old/new server tests, version_conflict tests); shared local index renamed after the account split (account_local_index rename tests); pinned Argon2id settings (kek tests); webview capability narrowed (capabilities_lint tests); restart after update install (`restart_after_install_only_where_the_updater_does_not_relaunch`)). Previously 2026-12-08 (VIS-1 follow-up: every shared `Modal`/`ConfirmDialog` is mounted on `<body>` through a portal, so a dialog opened inside a `.glass` card (blur makes it the containing block of fixed elements) is positioned against the window; Settings e2e checks the Run cleanup? dialog at both sizes; the layout check tests each size at the largest the screen allows, never sends an invalid window size, works when the WebDriver reports a 0x0 window rect, and restores the window it found; new e2e helper unit tests `e2e/helpers/window-fit.test.ts` (`npm run test:unit`); new shared_ui `modal_backdrop_is_rendered_through_a_portal`, `backdrop_class_covers_the_window`). Previously 2026-12-08 (VIS-1: the setup wizard stepper fits its card; new e2e layout check `e2e/helpers/layout.ts` (`assertLayoutFits`) runs at the default and minimum window size on the setup wizard, login, unlock, main views, settings tabs and dialogs; new leptos_ui `step_list_has_one_column_per_step`, `labels_wrap_and_connector_adds_no_width`, `step_state_follows_current_index`). Previously 2026-12-07 (BOUND-1 stage 2: payment code left the public repo: subscription, checkout, webhook and checkout-policy tests removed with their code; the schedule picker and scheduler start honour `min_schedule_interval_secs` (api_types `schedule_interval_*`, leptos_ui `schedule_options_follow_min_interval`, Tauri `schedule_interval_refusal_*` and `settings_within_capabilities_raises_short_interval`); Settings e2e checks no plan row; BOUND-1: plans replaced by capabilities: `GET /api/account/capabilities`, `LIMITS_MODE=unlimited|fixed` with `LIMIT_*`, refusals are 409 `limit_reached` naming the limit, allowed value, a plan-free message and an optional upgrade URL (`e2e_capability_limits_enforcement`, `e2e_replace_device_with_limits_restore`, new `e2e_capability_limits_hold_under_concurrency`, capabilities api_types/config/provider/error unit tests, limit-reached Tauri and UI tests); the version history cutoff now also applies to the backed-up files list; subscription tier tests, checkout modal and checkout policy UI removed; Settings e2e checks no plan row and the generic scheduled-backups note; SEC-1: sign-out revokes the session on the server, only that session, safe to repeat, best effort from the app (`e2e_logout_revokes_only_this_session`, auth `logout` and `revoke_session` tests); SEC-1: first-time encryption setup and a first recovery key are saved create-only, so two concurrent setups keep one key (`e2e_encryption_key_create_only`, `e2e_concurrent_setup_encryption_keeps_one_key`, create-only unit tests); SEC-1: server config Debug output redacts secrets (config Debug tests); FIX-1: restore job writes check the ids they reference: a restore job only for the caller's own backup config, a restore job file only for the caller's own file version, otherwise NotFound; the owner can still restore an older version of a single file, and another of the user's devices can restore a device's backups (`e2e_restore_job_writes_check_ownership`, `e2e_concurrent_devices_restore_other_device_backup`); FIX-1: backup job writes check ownership: creating a job, adding or completing a job file, completing a job and logging cleanup files are NotFound for another user's job or config and still work for the owner, including retried completions (`e2e_backup_job_writes_check_ownership`, `require_affected` now shared in `infra/psql/mod.rs`); FIX-1: closing backup jobs an earlier app run left 'running' is per device: only the resolved device's own jobs, only for a device the user owns, once per device per app process (`e2e_concurrent_devices_stale_backup_cleanup_is_per_device`, stale-job cleanup unit tests, `require_owned_device`, api_types request tests); Settings e2e reads the Original data and Storage used values from their own rows instead of matching page text; Scheduler start after device resolution: auto-backup no longer starts in `unlock_encryption` but after the device step (`Proceed`), registering this device, replacing a computer or mobile resolution, never while the step is pending or on a restore-only computer (scheduler start-gate tests); Email log opt-in: `EMAIL_PROVIDER=log` never logs recipient addresses and logs bodies only with `EMAIL_LOG_BODY` on, recipient redacted (log email adapter tests); SMALL-1: S3 reconnect with new keys tested before saving (`rekey_s3_credentials`, `reconnect_remote_storage`, redacted request Debug, reconnect form); SMALL-1: a resumed "Keep both" restore recognises a file already written before the drop by its size and per-chunk SHA-256 and records it as skipped instead of writing a `name (n)` duplicate (`already_restored` tests, Keep-both resume tests, network-drop Phase 6); SMALL-1: GC closes the run even when a storage can't be fetched, decrypted or opened, then reports that storage as an error; local-folder delete of an already-missing object succeeds only while the storage folder and the object's folder are present; DEV-1 run 2: desktop device step ("New computer?" / "Replace a computer", replace dialog, replaced-computer screen), restore-only mode, device cards and replaced-folder labels in Files and Settings, `DeviceStep` and restore-only Tauri tests; DEV-1 run 1: replacing a computer: `e2e_replace_device_with_limits_restore`, device and folder limits now 409 Conflict with a message instead of 403, `decide_device_step` table, replace HTTP adapter error mapping, replace application and api_types tests; DEP-1: SFTP backup pipeline now also restores and compares every file; SFTP adaptor tests for OpenSSH host-key fingerprints and private key formats; UX-2 GC fix: a GC run with nothing to collect, or whose storage deletes all fail, is still confirmed and ends completed; a failed confirm is an error; restore-resume integration test counts skipped files; run 5: compact dates in job tables, update banner in the page flow, add-folder buttons open the Backups wizard, no unwrap/expect in leptos_ui, CloudLess spelling lint, plain job report errors with technical details, Name required only after touch, restore file count hidden until known; run 4: friendly error text with user-facing Tauri errors, Bin confirmation with Undo and retention note, cleanup confirmation and retention warning, wizard Back/Continue reusing the connected storage and Sign out, one OAuth wait at a time with timeout and cancel, labelled inputs and search fields, `aria-current` navigation, Settings tabs, switch and progress bar roles, visible focus rings, plan name in the checkout modal, skipped files reported apart from restored and one restore at a time, factual security summary; run 3: accessible dialogs on shared `Modal` with a11y-modals e2e, disable/bin/discard/sign-out confirmations, Lock and Sign out clear the session, cancel backup and restore, resumable restore failures, Keep both by default, first-backup choice after setup, storage probe steps, forgot-password errors, plan check errors, UX lints and token contrast; run 2: policy gate and checkout modal fail loudly, load errors with Retry instead of empty states, honest dashboard protection status, backup outcome panel, cleanup days 1-3650 with confirmation, latest restorable version, incomplete versions cannot be restored; run 1: recovery key in the setup wizard, Settings Create/Replace, encryption setup guard, 12-character password rule, Tauri command argument lint, auto-backup decision tests)
> All test suites listed by layer and file. Update this file whenever tests are added or removed.

---

## Supported Feature Coverage Matrix

This section maps supported product features to the tests that currently protect them. Use it as the first check when deciding whether a feature is ready, whether a refactor is covered, or where new regression tests should be added.

| Supported feature | Coverage status | Primary coverage |
|---|---:|---|
| Account signup and login | Covered | `login.e2e.ts`, `signup.e2e.ts`, `signup-wizard.e2e.ts`, `rust/core/src/applications/user/application.rs` |
| Email verification flow | Partial | Tauri commands and API application exist; signup E2E relies on test auto-verification |
| Policy consent and policy skipping | Covered | `rust/api_server/src/core/policy/application.rs` (create, update, list, version CRUD, pending, accept, skip), `rust/api_server/src/infra/psql/pg_policy_repo.rs`; no UI E2E |
| Encryption password setup and unlock | Covered | `signup.e2e.ts`, `signup-wizard.e2e.ts`, `navigation.e2e.ts`, user application tests |
| Recovery key creation and recovery unlock | Covered (create/confirm); recovery unlock still Partial | Wizard E2E creates and confirms the key by retyping (stored only after confirmation); Settings E2E covers Replace confirmation, mismatch rejection and cancel; core `store_recovery_key`/`confirm_recovery_secret` and Tauri pending-key tests; recovery unlock covered by core tests only |
| Encryption password change | Partial | Settings E2E opens dialog; user application tests cover password rotation behavior |
| Device registration and device limits | Covered | signup wizard E2E, local storage wizard E2E, `e2e_capability_limits_enforcement`, `e2e_capability_limits_hold_under_concurrency`, local device unit tests |
| Replacing a computer (retire old device, restore on the new one) | Covered (core, server, Tauri and desktop UI); the replaced-computer screen and restore-only mode in the UI by unit tests only | `e2e_replace_device_with_limits_restore`, `e2e_unknown_device_lookup_is_not_found`, `replace-computer-a.e2e.ts` + `replace-computer-b.e2e.ts`, `decide_device_step` unit tests, replace application and HTTP adapter unit tests, Tauri `session_device_for_each_device_step` / `restore_only_refuses_backups_with_the_replaced_message`, leptos_ui device card, device step, backup card action and session tests |
| Switching accounts on one computer (per-account local index, folders and files) | Covered; the per-account auto-backup schedule by Tauri unit tests only (the e2e server has scheduled backups off) | `e2e_account_switch_keeps_local_state_per_account`, `account-switch.e2e.ts`, `account_local_index.rs` unit tests, Tauri `account_state.rs` schedule tests (`schedules_are_per_account`, `legacy_schedule_goes_to_first_account_only`) |
| Mobile device resolution and confirmation | Not covered | Tauri commands exist; no automated tests listed |
| Remote storage registration | Covered | signup wizard E2E, config application tests |
| AWS S3 storage | Covered | full Rust backup and restore integration flow uses S3 when configured; S3 connection is exposed through Tauri |
| AWS S3 reconnect (new access keys) | Partial | core `rekey_s3_credentials` / `reconnect_remote_storage` unit tests (bucket and region kept, blank and non-S3 rejected), redacted request Debug, leptos_ui reconnect form tests; denied keys -> reconnect -> resume -> byte-identical restore on fakes (`s3_regressions.rs`) the real adaptor's 403 classification against a local stub (rejected keys mark the storage for reconnect, `AccessDenied` does not) and through the real backup job loop (`backup_job.rs`); the probe-then-save Tauri command and a live AWS 403 are not automated (see "S3 regression audit (v0.10.0)") |
| Two devices sharing one S3 bucket (separate version histories, shared chunks) | Partial | `two_devices_sharing_a_bucket_keep_separate_version_histories_and_restore_own_bytes` (client on fakes keyed like the server), `e2e_concurrent_backup_jobs_share_storage_then_restore_both` and `e2e_concurrent_devices_restore_other_device_backup` (live server, local filesystem storage); no run on real S3 with two devices |
| Local filesystem storage | Covered | `local-storage-wizard.e2e.ts`, local filesystem adapter tests |
| Google Drive storage and reauth | Partial | Nightly `e2e_gdrive_restore.rs` (`nightly-google-drive.yml`) backs up, restores and restores on a new computer through the real Drive adaptor with a stored refresh token; the desktop OAuth sign-in and reauth flow are covered by `google_auth.rs` unit tests only |
| Microsoft OneDrive storage and reauth | Partial | `onedrive_storage_adaptor.rs` tests run the real adaptor against a local fake (token refresh on 401, revoked refresh token, 429/503/dropped-connection retry, give-up after max attempts, missing objects); `onedrive_auth.rs` unit tests cover the callback and token response parsing; no run against a real Microsoft account and no desktop OAuth E2E |
| Backup config creation | Covered | signup wizard E2E, config application tests, API backup config limit tests |
| Backup config rename | Covered | `backup-config-management.e2e.ts` |
| Backup config enable and disable | Covered | `backup-config-management.e2e.ts`, config application tests |
| Backup cleanup policy editing | Covered | `backup-config-management.e2e.ts`, config application tests |
| Manual backup from dashboard | Covered | `backup.e2e.ts`, local storage wizard E2E |
| Backup page run action | Covered | `backup.e2e.ts` |
| Incremental backup and deduplication | Covered | `e2e_full_backup_and_restore_flow`, `test_backup_resumption`, file backup unit tests |
| Chunk object format v2 (keyed chunk id, authenticated header) and reading older chunks | Covered (core unit tests); against a live server and S3 by the Rust integration flow in CI | `chunk_format_v2.rs`, `chunk_codec.rs`, `backup_file.rs` and `restore_file.rs` unit tests, `released_app_compat.rs`, `e2e_full_backup_and_restore_flow` |
| Key-derivation settings stored with the password-wrapped key (PHC form; bare salt still unlocks) | Covered (core unit tests) | `kdf_settings.rs`, `kek.rs` known-answer tests, user application golden tests, `released_app_compat.rs` |
| Backup resumption and resumable job lookup | Partial | `test_backup_resumption` verifies changed-file behavior; resumable job APIs exist |
| Lookups by an unknown or another user's id answer 404, not 500 (backup config get/toggle/rename, backup and restore job detail, remote storage get) | Covered (server, through the core HTTP adapters) | `e2e_unknown_or_foreign_ids_are_not_found`, `require_row` unit tests; blog, email template and policy updates by unit test of `require_row` only |
| Backup job writes refused for another user's job or config | Covered | `e2e_backup_job_writes_check_ownership`, `require_affected` unit tests |
| Restore job writes refused for another user's backup config or file version | Covered | `e2e_restore_job_writes_check_ownership`, `e2e_concurrent_devices_restore_other_device_backup`, `e2e_replace_device_with_limits_restore` |
| Closing backup jobs left running by an earlier app run (per device) | Covered (core and server); the Tauri call sites are not covered by an automated test | `e2e_concurrent_devices_stale_backup_cleanup_is_per_device`, stale-job cleanup unit tests, `require_owned_device` unit tests |
| Backup reports and job details | Covered | `backup.e2e.ts`, backup job API application functions |
| Display-friendly backup status labels | Covered | `backup.e2e.ts`, `rust/api_types/src/backup_job.rs` |
| System file filtering | Covered | backup E2E, files E2E, restore report E2E, `rust/api_types/src/file_filter.rs` |
| File browser and backed-up file list | Covered | `files.e2e.ts`, backup browse unit tests |
| File search | Covered | `files.e2e.ts` |
| File version expansion | Covered | `files.e2e.ts`, `restore.e2e.ts` |
| Bulk file selection | Covered | `files.e2e.ts` |
| Move backed-up versions to bin | Covered | `files.e2e.ts`; API/core functions exist for single and bulk move |
| Restore version from bin | Partial | API/core functions exist; no UI E2E listed |
| Bin listing | Partial | API/core functions exist; UI E2E only validates Bin tab presence in file view |
| Single file restore | Covered | `restore.e2e.ts`, `e2e_full_backup_and_restore_flow`, restore file unit tests |
| Folder restore | Covered | `e2e_full_backup_and_restore_flow` |
| Restore to original path | Covered | restore job unit tests, Rust integration flow |
| Restore to downloads folder | Covered | restore modal E2E validates option; restore job unit tests validate path resolution |
| Restore to custom path | Covered | restore modal E2E validates option; restore job unit tests validate path resolution |
| Restore reports and restore job detail | Covered | `restore.e2e.ts`, backup restore-report E2E, restore job API functions |
| Offline recovery without CloudLess (`cloudless-recover`) | Covered against a local folder written by the real export; a real Google Drive / OneDrive web download and a clean machine are manual | `rust/recovery_cli/tests/recover.rs`, `rust/recovery_cli/tests/recover_without_server.rs` (real server, database dropped before recovery), `rust/recovery_cli/src` unit tests, release archives verified by `recovery-cli-build.yml` (`artifact_fixture.rs` + `scripts/verify-recovery-cli-artifact.sh`), guide in `docs/recovery-cli.md` |
| Recovery without CloudLess setting and status UI (Settings › Security card, one-time notice, setup line) | Unit tests for every decision; WebDriver checks of the card are in `settings.e2e.ts` (CI); a run against real Google Drive / OneDrive / S3 storage is manual | leptos_ui `recovery_export_copy` tests, Tauri `recovery_notice` tests, `settings.e2e.ts` Security Tab |
| Local index rebuild from server | Covered | `e2e_full_backup_and_restore_flow`, backup recovery unit tests |
| Local index older than the server (put back from an earlier copy) | Covered | `e2e_index_behind_server_catches_up_without_409_loop`, backup_file version-conflict unit tests |
| Dropbox storage (preview) | Unit tests against a fake Dropbox server only; no live Dropbox test yet | `dropbox_storage_adaptor_tests.rs`, `dropbox_auth.rs`, `oauth_flow.rs` |
| Dashboard stats | Covered | `dashboard.e2e.ts`, Rust integration stats validation, dashboard application tests |
| Storage usage and non-zero metrics | Covered | `settings.e2e.ts`, dashboard application tests |
| Auto-backup settings UI | Partial | Settings E2E validates presence; Tauri commands exist for enable, disable, and read |
| Backup scheduler events | Partial | Scheduler unit tests cover defaults and event serialization; Tauri start-gate tests cover when auto-backup may start after unlock (device resolved, not restore-only). No functional test drives auto-start at unlock |
| Retention settings | Covered | `settings.e2e.ts`, GC application functions |
| Garbage collection | Covered | `settings.e2e.ts`, Rust integration GC phase, `e2e_gc_with_nothing_to_collect_marks_run_completed`, GC application unit tests (including storage fetch, decrypt and setup failures; unit tests only, because orphans can't be made to expire inside an integration run), cleanup unit tests |
| Capabilities display (no plan row unless the server sends one; generic limit notes) | Covered | `settings.e2e.ts` (also checks no plan row is shown), capabilities api_types tests, leptos_ui `plan_gate_tests` and limit-reached error tests, Tauri `plan_page_url` tests |
| Version history limit note (versions list says when `history_days` limits it; nothing when unlimited or not loaded; read-only `get_plan_limits`) | Partial (unit only) | shared_ui `history_note` tests, leptos_ui `plan_limits` tests and the phone versions sheet test, Tauri `plan_limits_*` tests; no e2e (the e2e server runs without `LIMIT_HISTORY_DAYS`) |
| Schedule picker honours the minimum schedule interval | Covered (unit) | api_types `schedule_interval_*` tests, leptos_ui `schedule_options_follow_min_interval`, Tauri `schedule_interval_refusal_*` and `settings_within_capabilities_raises_short_interval` |
| Capability limits (devices, folders, replace cooldown, history cutoff) | Covered | `e2e_capability_limits_enforcement`, `e2e_capability_limits_hold_under_concurrency`, `e2e_replace_device_with_limits_restore`, API local device, backup config and remote file version unit tests, config and capability provider unit tests |
| Theme preferences | Partial | Settings E2E validates UI presence |
| Lock, unlock, and sign out navigation | Covered | `navigation.e2e.ts` |
| Sign out revokes the session on the server | Covered (core and server); the background call from the Tauri `sign_out` command is not covered by an automated test | `e2e_logout_revokes_only_this_session`, server `logout` unit tests, core `revoke_session` and `logout_error` unit tests |
| First-time encryption setup cannot overwrite an existing key | Covered (core and server) | `e2e_encryption_key_create_only` (two concurrent creates: one wins, one 409), `e2e_concurrent_setup_encryption_keeps_one_key`, server `create` unit tests, core `create_key_once` and `create_error` unit tests |
| Folder picker and open file/path commands | Not covered | Tauri commands exist; no automated tests listed |
| Biometric unlock | Not covered | Tauri commands exist; no automated tests listed |
| Desktop update check and install | Not covered | Tauri commands exist; no automated tests listed |
| Public website home, download, and auth pages | Partial | Website pages exist; no automated website route E2E listed in this document |
| Blog publishing and blog rendering | Partial | Website blog pages and blog API exist; markdown renderer has unit tests |
| Legal policy pages and admin policy management | Partial | Policy API tests exist; no public website E2E listed |
| Email template admin | Partial | Admin-only access covered by `rust/api_server/src/web/routes/mod.rs` route access tests; CRUD behaviour and website admin pages have no automated tests |
| Media upload for blog images | Partial | Admin-only access covered by `rust/api_server/src/web/routes/mod.rs` route access tests; upload behaviour and the website handler have no automated tests |
| Markdown sanitization | Covered | `rust/website/src/markdown.rs` |
| Desktop layout fits its cards and dialogs (no content outside a card or dialog, no horizontal page overflow) at the default 1280x800 and minimum 960x600 window | Covered (screens the e2e suite visits) | `assertLayoutFits` in `e2e/helpers/layout.ts`, called from the login, signup-wizard, local-storage-wizard, dashboard, backup, files, restore, settings, a11y-modals and navigation specs; leptos_ui setup stepper class tests |

---

## E2E Tests: WebDriver/Mocha (`e2e/specs/`)

**Layout check (`e2e/helpers/layout.ts`, VIS-1).** `assertLayoutFits(screen)` resizes the app window to the default and the minimum size from `rust/tauri/tauri.conf.json` (1280x800 and 960x600 CSS pixels) and fails, listing each fault with its element and size, when: the page scrolls horizontally; a dialog leaves the window; a card or dialog that clips its content has content wider than itself; or a visible element or text sticks out of its card or dialog. A card is an element marked `data-layout-container`, a dialog, or a rounded box with a border or background of at least 160x80. Content inside scroll or truncate areas and fixed-position elements are skipped. Each size is tested at the largest viewport up to it that the screen allows (`e2e/helpers/window-fit.ts`): a smaller screen is logged and named in the failure message instead of failing the run, a window that stays larger than asked fails, and a size reached twice is checked once. The window is put back to the size it had before the call, even when the check fails. Calls are listed per spec below as "Layout:".

### Login Flow (`login.e2e.ts`)
- **should display the login form by default**: verifies email, password, submit fields render; name field absent
- **should show error for invalid credentials**: verifies error message appears on bad login
- **should successfully login with valid credentials**: signs up, sets the encryption password, completes the recovery key step, logs in, lands on Unlock Encryption screen
- **should toggle from login to signup**: toggle button switches heading and reveals name field
- Layout: Login (empty), Login with an error, Unlock Encryption (after login, before typing) and Create account are checked with `assertLayoutFits`

### Signup Flow (`signup.e2e.ts`)
- **should display the signup form when toggled**: all signup fields render after toggle
- **should toggle from signup to login**: reverse toggle hides name field
- **should successfully sign up and reach encryption setup**: full signup routes to Set Encryption Password
- **should not show 'Name is required' until the name field is touched**: the empty-name error is hidden on load and appears after the field is focused and left empty

### Signup Wizard (`signup-wizard.e2e.ts`)
- **should complete the entire signup wizard end to end**: 6-step flow: account creation → encryption setup → recovery key (shown, both acknowledgements ticked, confirmed by retyping, stored only after confirmation) → device registration → storage configuration → backup setup → first-backup choice ("Start first backup now" is offered; the spec picks "Later"); lands on Dashboard
- Layout (inside the wizard test): Create account, each setup step (1/5 encryption password, 2/5 recovery key, 3/5 device, 4/5 storage with the default provider and with External Folder, 5/5 backup folder, 5/5 first-backup choice) and the Dashboard after setup are checked with `assertLayoutFits`; this catches the setup stepper spilling out of its card

### Local Filesystem Storage Wizard (`local-storage-wizard.e2e.ts`)
- **should complete the full signup wizard with local storage**: same 6-step flow (including the recovery key step) using Local Filesystem storage instead of S3
- **should show the local storage in the dashboard**: verifies dashboard loads Quick Actions and Start Backup after local storage onboarding
- **should start and complete a backup to local storage**: triggers the quick backup button and waits for Running/Completed/uploaded state
- **should show local filesystem storage type in Settings**: navigates to Settings > Storage and verifies E2E Local Storage / Local Filesystem appears
- **Back and Continue reuse the connected storage** (inside the full wizard test): on Configure Backup, Back returns to Storage showing "Connected: E2E Local Storage"; Continue returns to Configure Backup; Settings > Storage later lists exactly one "E2E Local Storage"
- Layout (inside the full wizard test): the storage step showing the connected storage and the backup folder step with Back are checked with `assertLayoutFits`

### Dashboard (`dashboard.e2e.ts`)
- **should display the dashboard subtitle**: subtitle text "Your backup status at a glance" present
- **should show dashboard stat cards**: Files Protected, Storage Used, Active Configs cards present
- **should show the quick actions section**: Quick Actions and Start Backup present
- **should show the local device widget**: "This Device" widget present
- **lays out within its cards at the default and minimum window size (VIS-1)**: `assertLayoutFits` on the Dashboard

### Backup (`backup.e2e.ts`)

#### Start Backup from Dashboard
- **should start a backup from the dashboard quick action**: triggers backup, confirms Running/Starting/Completed appears
- **should complete the backup with all test files**: waits for Completed status within 60s

#### Backup Page
- **should show the backup config card**: Default Backup config + storage type visible
- **should show the Run Now button on the backup config card**: `data-testid="backup-run-now"` present
- **should show the Backup reports tab with the completed backup job**: `openBackupTab("Backup reports")` (waits for `aria-selected="true"`), then a `backup-report-row` and the completed job appear
- **should show correct file count in the backup report**: HTML contains expected TEST_FILE_COUNT
- **should display job status as display-friendly label, not a raw backend token**: "Completed" shown; "in_progress" / "completed_with_errors" absent
- **should label backup sizes with dedup context, not a bare arrow**: dedup-context label (stored/saved/uploaded) present
- **should not show raw dedup jargon in reports list**: "Dedup ratio" / "after dedup" absent from visible text
- **shows a value in the Saved cell, never link text, and no Job column (REP-1)**: every Saved cell is "-" or a bare percentage such as "11.4%" or "0%"; no "See report"; no "Job" column header
- **should open a backup job detail and hide system files by default**: .DS_Store / Thumbs.db absent; "Show system files" toggle present
- **should show correct column headers in the backup job file table**: "Original size", "Storage saved", "Reused" and "Chunks reused" visible; "Dedup ratio" absent
- **says Finished with one compact date format, seconds in the tooltip (REP-1)**: no "Completed" label; Started and Finished read like "Dec 15, 03:04 PM" with a seconds date in the `title`
- **should show status filter pills above the file table**: All, Completed, Failed pills present
- **should show correct default KPIs in job detail (not raw dedup jargon)**: Total files, Files completed, Uploaded visible; "Dedup ratio" absent
- **should show progress label with file count caption during active backup**: when a backup is running, the live card shows "X of N files done", "A of B processed" and "C stored"
- **lays out the backup page at the default and minimum window size (VIS-1)**: `assertLayoutFits` on the backup folders, Reports and a backup job detail

#### Restore Reports (within backup.e2e.ts)
- (before) opens the Restore reports tab and waits for its rows or its empty state "No restore jobs found."
- **should hide system files by default in restore job detail**: .DS_Store / Thumbs.db absent; "Show system files" toggle present

### Backup Reports in Plain Words (`backup-reports.e2e.ts`, own app session, REP-1)

In the default suite, in its own app session and account with External Folder storage. To run it alone: `E2E_SPEC=backup-reports ./run-functional-test.sh functional`. Wording checks are in `e2e/helpers/report-wording.ts`, unit-tested in `report-wording.test.ts`.

- **lists a finished backup with a bare Saved value and no Job column**: first backup of three files; the newest row's Saved cell is a bare percentage, no "See report", no Job header; the Files cell has the tooltip "Files this run handled. Files already backed up and unchanged are skipped." and the folder card says "3 files protected" (HIST-1)
- **reports an identical copy as Already stored, with Finished and one date format**: a second backup adds an identical copy of a file; its row reads "Already stored" with the tooltip "An identical copy was already in your backup, so nothing new was uploaded"; the Reused cells read "N of M parts" or "-"; Started and Finished are compact with seconds in the tooltip; the folder card says "4 files protected" and the report says "This run backed up 1 new or changed file. 3 other files were already backed up and unchanged." (HIST-1)
- **sorts the report's file table from its headers (POLISH-1)**: on the first report, File starts ascending (`aria-sort="ascending"`, names A-Z); a click gives descending (Z-A, ▼); the header is a focusable native `type="button"` (keyboard reach; synthetic Enter is not checked because the embedded WebDriver doesn't trigger a button's built-in activation) and a second click gives ascending again
- **cancels a running backup from its report and calls it Cancelled**: a third backup of 60 × 1 MiB files; the folder card shows Running without Active or "See Backup reports", "View report" opens the running report on the selected Backup reports tab (UI-TABS-1) with the progress bar and Finished "In progress"; Cancel gives a neutral "Cancelled" pill, the plain stopped sentence, "Stopped after N files. The next run continues with the rest." (HIST-1) and no Technical details; the Reports list's newest row reads Cancelled with Saved "-"; the Dashboard shows "Your last backup was cancelled. Run it again to finish the rest." without error or warning colours and without "Your latest backup failed", its "View report" opens the Backup page on the selected Backup reports tab (UI-TABS-1), and its recent jobs show compact dates with seconds in the tooltip (REP-2)

### Backup Progress Views (`backup-progress-views.e2e.ts`, own app session)

In the default suite, in its own app session. To run it alone: `E2E_SPEC=backup-progress-views ./run-functional-test.sh functional`.
It backs up 284 files (about 210 MB) to External Folder storage: 200 small text files, 80 random 1 MiB files and 4 compressible 32 MiB logs. On a debug build this takes about 48 s. Set `E2E_PROGRESS_SCALE` to change the size.
While the backup runs, it cycles Dashboard, Backup (the Backups tab's live card name), the Reports list and the running report detail, and reads each view's numbers. Afterwards it reads all three again.
The live card reads "X of N files done", a bar by source bytes processed, "A of B processed" and "C stored"; the running Reports row reads "done / total" in Files, the live Stored and "Calculating..." or "In progress" in Saved.
The samples go to `e2e/_results_/backup-progress-views-<run>.json` and `.md`: one row per sample, with a PASS/FAIL table of the invariants. Rows involved in a violation are marked `!`.
Sample parsing and the invariant checks are in `e2e/helpers/progress-views.ts`, unit-tested in `progress-views.test.ts`.

- **samples all three views while one long backup runs**: needs at least 3 running dashboard samples and 2 live report-detail samples, so a backup that is too fast fails instead of passing on no data
- **invariant: totals-agree**: total files is the same in every view and equals the number of files written
- **invariant: completed-within-total**: files completed plus files failed never exceeds total files, in every sample
- **invariant: completed-never-decreases**: files completed never goes down between samples (dashboard and detail, which show it, in time order)
- **invariant: stored-never-decreases**: stored bytes never go down between samples (all three views in time order, final samples included). Before PROG-1 the dashboard counted a file's plain bytes while it uploaded and this failed; it now passes
- **invariant: bar-never-decreases**: the live card's overall bar (`aria-valuenow`) never goes down between dashboard samples
- **invariant: card-names-backup**: every running dashboard sample and every Backup > Backups card reading shows `Backing up "Default Backup" from the <folder> folder`; at least one Backups card reading is required. A freshly opened card may show "Backup in progress" for up to 3 s while it loads the name
- **invariant: completed-rate-bounded**: between two adjacent samples, completed rises (or falls) by at most `ceil(Δt / 5 ms) + 2`. Files are backed up one after another, and each costs at least one localhost API call and a Postgres write: about 13-20 ms for an 8 KiB file on a debug build, so 5 ms is a safe floor. The 2 covers a file that finishes while a view is read. A bound based on the run's average rate was tried first, and dropped because small files finished at 6.8x the average. The report prints the fastest ms per file it saw
- **invariant: total-size-constant**: the "of B processed" total and "Original size" always show the size of the written files
- **invariant: final-views-agree**: after the backup the dashboard says all N files were backed up; the list (Files, Stored, status) and the detail (Total files, Files completed, Files failed = 0, Stored, status Completed) match it and each other
- **invariant: views-load**: each time a view is opened, it shows its numbers within 20 s, also while the backup runs. A view that does not is recorded with how long it waited, and sampling goes on. The report lists the slowest load per view
- **time left: hidden at the start, never NaN, Infinity or negative (POLISH-1)**: the live card's time-left line (`backup-progress-eta`) is absent in readings taken in the first 20 s of the run, and every reading it shows is "About ... left" (or "Less than a minute left" / "More than 24 hours left") with a "· X/s" rate, never NaN, Infinity, a minus sign or "undefined" (`etaProblems` in `progress-views.ts`)

### Video Recording of E2E Runs (`E2E_RECORD`, `e2e/helpers/recorder.ts`)

Off by default and costs nothing when off. With `E2E_RECORD=1`, `wdio.conf.ts` starts a `FrameRecorder` before each test and stops it after.
The recorder takes a WebDriver screenshot about every 500 ms (`E2E_RECORD_INTERVAL_MS`), one at a time. These are pixels of the app's web view from the embedded WebDriver plugin, not a screen capture, so no Screen Recording permission is needed.
Frames are stitched into `e2e/_results_/<test>-<run>.mp4`: H.264, at most 1280 px wide, `-crf 30`, each frame held for its real time.
`<test>-<run>.recording.json` holds the frame count, the reached frames per second and the PNG size range. A blank frame shows up as a tiny PNG.
The video is for seeing what a person would have seen while a test ran, for example the progress views changing during a backup. Attach it to a bug report or PR.

- ffmpeg comes from `$FFMPEG`, then `/opt/homebrew/bin/ffmpeg`, `/usr/local/bin/ffmpeg` or `PATH`. If it is missing, the run logs a clear error.
- `E2E_RECORD_KEEP_FRAMES=1` keeps the PNGs in `e2e/_results_/frames/<test>-<run>/`.
- To encode kept frames again: `cd e2e && npx ts-node helpers/recorder.ts _results_/frames/<test>-<run> [out.mp4]`. It reads `frames.json` in that folder.
- `E2E_SPEC=name[,name]` runs only the specs whose file name contains a name. A matched spec group runs whole. This is also how opt-in specs run.
- Unit tests: `recorder.test.ts` (switch, concat timing, stats, ffmpeg arguments) and `spec-select.test.ts`. Run them with `cd e2e && npm run test:unit`.

### Files (`files.e2e.ts`)

#### Files
- **should display the Files page subtitle**: "Browse and restore protected files" present
- **should show the backup config for selection**: "Default Backup" config card present
- **should show file list after selecting a config**: file list loads after clicking config card
- **should have view mode toggle buttons**: list view toggle button present
- **should show backed up test files**: "test-file-1" present in file list after re-navigation
- **should expand a file row to show version details**: clicking a file row shows a version row whose `file-version-date` is displayed (not just present in the DOM)
- **shows file and version dates in the compact style with seconds in the tooltip (REP-2)**: every shown `file-latest-date` and `file-version-date` reads like "Dec 14, 07:48 PM" with "2026-12-14 07:48:12 PM" in its tooltip
- **should show Restore button on version row**: Restore button exists on version row
- **lays out the file list with an expanded row at the default and minimum window size (VIS-1)**: `assertLayoutFits` on the file list with an expanded version row
- **asks before moving a single version to the Bin, and Cancel keeps it**: the version Bin button opens a confirmation naming the version and the retention days; Cancel closes it and the version is still listed
- **states the Bin retention in the Bin view**: the Bin view says how many days items are kept before permanent deletion
  (also checks the Bin view layout with `assertLayoutFits`)

#### Files: Bulk Selection
- **should show bulk action bar after checking a file**: bar appears with "1 selected" after checkbox click
- **should update count when a second file is checked**: bar updates to "2 selected"
- **should open the restore modal with selected files when Restore is clicked**: Restore Files modal appears
- **should retain selection after closing the restore modal without confirming**: bar still visible after cancel
- **should clear selection when Clear is clicked**: bar disappears after Clear
- **should select all loaded files when the header checkbox is clicked**: all visible checkboxes become checked
- **should not show system artifacts (.DS_Store, Thumbs.db) in the file list**: artifact filenames absent from body
- **should move selected files to bin when Move to Bin is clicked**: Move to Bin opens a confirmation dialog; after confirming, the bulk action bar disappears
- Layout: the Restore Files dialog for selected files and the bulk action bar are checked with `assertLayoutFits`

#### Files: Search
- **should filter file list by search query**: typing in "Search files..." input narrows list to matching file; non-matching files absent
- **should clear search and restore the full file list**: clicking clear button resets query; original file set returns

### Restore (`restore.e2e.ts`)

#### Restore a file from Files page
- **should select config and show backed up files**: "test-file-1" visible after selecting config
- **should expand a file to show version details**: version (v1 / Verified) shown
- **should click Restore on a file version and open the modal**: Restore Files modal opens
- **should show destination options in the restore modal**: Original location / Downloads folder / Custom path options present
  (also checks the Restore Files dialog for one version with `assertLayoutFits`)
- **should default to Keep both when the restore modal opens**: the "Keep both" conflict option is selected by default (restores never overwrite unless chosen)
- **should proceed to review and confirm restore**: navigates to Confirm Restore; modal closes on success
- **says how long ago the restore finished (REP-1)**: the Files restore banner reads "Finished just now" or "Finished N minutes ago"
- **does not keep the successful restore card on the Dashboard once Files showed it (REP-1)**: after Files showed the finished restore, the Dashboard has no restore card

#### Restore Reports
- **should show the restore job on the Restore reports tab**: `openBackupTab("Restore reports")`, then a `restore-report-row` (the restore above finished, so an empty list fails)
- **has one tab row: Backups, Backup reports, Restore reports, chips only on reports (UI-TABS-1)**: exactly one `role="tablist"` with the three tabs in that order; Backups shows the folder card and no chip row; Backup reports shows backup rows and one chip row; after picking "Completed" there, Restore reports shows restore rows (no backup rows) and its own chip row on "All"; the tab panel's `aria-labelledby` names the Restore reports tab
- **fits the three tabs on one line at the minimum window width (UI-TABS-1)**: at the minimum window size from tauri.conf.json (960 px wide) the tab row does not scroll sideways, the tabs sit on one line with equal heights and no clipped label; then `assertLayoutFits` on the Restore reports tab

### Settings (`settings.e2e.ts`)

#### Backups Tab
- **should display auto-backup settings**: "automatic" / "Auto" text present
- **should explain that scheduled backups are not included, without a plan name**: with `LIMIT_SCHEDULED_BACKUPS=false` the switch row shows the generic limit note (`auto-backup-limit-note`), no plan name and no Upgrade button
- **should display backup config section**: "Default Backup" / "cloudless-e2e-backup" present
- **lays out the Backups tab at the default and minimum window size**: `assertLayoutFits` on Settings > Backups

#### Storage Tab
- **should display the current device**: "This Device" or "device" text present
- **should display the storage we configured**: E2E Test Storage / Local Filesystem / AWS present
- **shows when a storage was added as a date, with the full time in the tooltip (REP-2)**: `storage-created-date` reads `YYYY-MM-DD` with the date and time with seconds in its tooltip
- **lays out the Storage tab at the default and minimum window size**: `assertLayoutFits` on Settings > Storage

#### Security Tab
- **should display encryption info section**: "AES-256-GCM" / "Encryption" text present
- **should show non-zero byte metrics when files have been backed up**: the value cells next to the Original data and Storage used labels each parse as a byte size above 0 (a missing row, "--" or "0 B" fails; other page text, such as a hostname ending in "0B", cannot match)
- **should mask device IDs (not show full UUIDs in primary view)**: masked format (…) used for device IDs
- **should offer Replace (not Show) for the wizard-created recovery key**: Replace Recovery Key shown; Create and Show absent
- **should display the Change Password button**: change password button rendered
- **should ask before replacing the recovery key, and cancel keeps it**: Replace opens an `aria-modal` confirmation; Cancel closes it and Replace is still offered
- **should show a new key but store nothing until it is retyped**: new `CLRK-` key shown with Download; Continue disabled until both acknowledgements are ticked; a wrong retyped key is rejected inline; Escape closes the dialog and the old key is kept
- **should open and close change password dialog**: dialog shows Current/New Password fields; closes cleanly
- Layout: the Replace recovery key? dialog (before Cancel) and the Change password dialog (before any typing) are checked with `assertLayoutFits`

#### Retention Tab
- **should display retention settings**: "Retention" / "days" text present
- **should display garbage collection section**: "Garbage Collection" / "Run Garbage Collection" present
- **should run garbage collection**: GC completes showing deleted/freed/completed/No expired
- **should not show plain 'Loading...' text in GC History after load**: "Loading..." absent after async load; Completed/Failed/empty-state present
- **dates cleanup runs in the compact style with seconds in the tooltip (REP-2)**: every `cleanup-run-date` in GC History reads like "Dec 14, 07:48 PM" with the full date and seconds in its tooltip; with no runs the empty state must show
- **should ask before running cleanup, and Cancel runs nothing**: Run Garbage Collection opens a confirmation that says Bin items older than N days are deleted permanently; Cancel closes it and no new GC run appears
  (also checks the Run cleanup? dialog with `assertLayoutFits` at both sizes; it opens from the `.glass` Garbage Collection card, which used to trap the dialog at 960x600)
- **lays out the Retention tab at the default and minimum window size**: `assertLayoutFits` on Settings > Retention

#### Security Tab (continued)
- **shows the Recovery without CloudLess card, on by default for a new account**: the card and its switch exist, the switch is on, and the upgrade notice is not shown (the account went through setup)
- **lists each storage by name with a known status badge**: a row names the storage (no bare id) and its badge is one of the known labels
- **explains removal before deleting anything, and Cancel keeps the files**: the confirmation says backups are not touched and to turn the setting off first, offers "Turn off and remove", fits at both window sizes, and Cancel closes it
- **opens the Learn more guide in the app**: the guide opens in a dialog, fits at both window sizes and closes
- **should display the Account section**: "Account" heading present in Security tab
- **should not show a plan row when the server sends no plan**: no plan name, no Upgrade or Manage plan button (the e2e server sends no plan display)
- **lays out the Security tab at the default and minimum window size**: `assertLayoutFits` on Settings > Security

#### Preferences Tab
- **should display theme options**: "Theme" / "Dark" / "Light" text present
- **lays out the Preferences tab at the default and minimum window size**: `assertLayoutFits` on Settings > Preferences

### Backup Config Management (`backup-config-management.e2e.ts`)
- **should rename a backup config**: clicks config name, enters new name, saves, verifies new name appears
- **should ask before disabling, and do nothing on Cancel**: Disable opens the "Disable this backup?" dialog; Cancel closes it and the config stays enabled
- **should disable after confirming, then re-enable**: "Disable backup" in the dialog shows the "Disabled" badge; Enable (no confirmation) turns it back on
- **should update the cleanup policy on a backup config**: opens Edit inline form, checks "Delete after" checkbox, enters 7 days, saves, accepts the "Confirm cleanup" dialog when it appears (turning cleanup on or shortening it), verifies persisted
- **should open the add-folder wizard on the Backups tab from Files**: with the config disabled and Settings left on Security, "Add Folder to Protect" on Files opens Settings on the Backups tab with the add-folder wizard shown

### Accessible Dialogs (`a11y-modals.e2e.ts`)
Runs after Backup Config Management in the same session; uses the "Disable this backup?" dialog and cancels it, so no data changes.
- **opens with role=dialog, a name, and focus inside**: opening by keyboard gives exactly one `role="dialog"` named by its title, with focus inside
- **keeps focus inside the dialog on Tab and Shift+Tab**: focus never leaves the dialog
- **closes on Escape, changes nothing, and returns focus to the opener**: Escape cancels, the config stays enabled and focus goes back to the Disable button
- Layout: the "Disable this backup?" dialog is checked with `assertLayoutFits`

### Navigation (`navigation.e2e.ts`)
- **should navigate to Files**: Files heading appears after sidebar click
- **should navigate to Backup**: Backup heading appears
- **should navigate to Settings**: Settings heading appears
- **should navigate back to Dashboard**: Dashboard heading appears
- **lays out Settings at the default and minimum window size (VIS-1)**: `assertLayoutFits` on Settings
- **should mark the current view in the sidebar with aria-current**: for Files, Backup, Settings and Dashboard, exactly one item in `nav[aria-label="Main"]` has `aria-current="page"` and it is the open view
- **should lock the app and show unlock encryption screen**: Lock button triggers Unlock Encryption heading
- **should unlock with encryption password and return to main app**: enters password, waits for sidebar to appear (previously SKIPPED; fixed by fetching hostname before `get_or_create_device`)
- **should sign out and return to login page**: clicks Sign Out, waits for login heading
- Layout: Unlock Encryption after Lock (before typing) and the Sign out? dialog (before confirming) are checked with `assertLayoutFits`

### Switching Accounts (`account-switch.e2e.ts`, own app session)
- One app and data dir, two accounts, each with its own External Folder storage in a temp dir. A backs up `/tmp/cloudless-e2e-backup`; B backs up a temp folder holding `switch-b-only.txt`. Backups are confirmed by the file showing up in Files, not by progress text.
- **account A signs up and backs up its folder**: full setup wizard, backup from the Dashboard, `test-file-1.txt` listed in Files
- **A signs out and account B signs up and backs up its own folder**: sign out (confirmed), full setup wizard as B on the same computer, backup, `switch-b-only.txt` listed
- **B sees only B's folder and files**: Files shows exactly one folder card, B's; no A folder or file text; Settings > Backups lists B's folder and not A's; the auto-backup section is shown (the limit note, since the e2e server has scheduled backups off)
- **switching back to A shows A's folder and files, not B's**: sign out, log in and unlock as A, the app opens without a device step, A's file is listed, exactly one card (A's), Settings > Backups without B's folder
- **switching to B again still shows B's folder and file**
- Not covered: setting a schedule per account (the switch is replaced by the limit note on the e2e server); see the Tauri `account_state.rs` schedule tests

### Replacing a Computer (`replace-computer-a.e2e.ts`, `replace-computer-b.e2e.ts`, one app session each)
- Two apps in a row, each with its own data dir and its own machine id: `wdio.conf.ts` sets `CLOUDLESS_E2E_MACHINE_ID` to `e2e-replace-<run>-a` / `-b` for these two workers. The variable is read only by builds with the `e2e` feature (`rust/tauri/src/machine_id.rs`); other builds always use the real machine id. Computer A hands the account to computer B through a JSON file in the temp dir named after the run (`E2E_RUN_ID`).
- Computer A (**signs up, backs up a folder and hands the account to computer B**): setup wizard with External Folder storage and a temp folder holding `replace-a-only.txt`, backup from the Dashboard, the file listed in Files, handoff written
- Computer B (the e2e server allows one computer per account):
  - **asks which computer this one replaces after sign-in**: log in and unlock; the "Replace a computer" step shows, without "Set up as a new computer", with exactly one device card (A). If the unlock screen shows an error instead (for example "Couldn't check this computer", which an unknown machine id caused before the server answered 404 for it), the test fails at once with that text (`waitForAfterUnlock` in `e2e/helpers/account.ts`) instead of waiting two minutes
  - **replaces computer A and opens the app**: "This computer replaces it", confirm in the dialog, the main app opens; an error shown on the step or in the dialog (for example the replace cooldown) fails the test at once with its text
  - **lists computer A's folder and file in Files**
  - **restores A's file to a new folder with the same bytes**: Files > file row > version Restore > Custom path (a new temp folder) > Review & Restore > Confirm & Restore; the restored file's content equals A's file, read from disk
- B removes both specs' temp folders and the handoff file at the end. B fails with a clear message if A did not write the handoff.
- Not covered here: A's "This computer was replaced" screen and restore-only mode (unit tests only)

---

## Integration Tests: Rust (`rust/core/tests/`)

### Full Backup & Restore Flow (`e2e_backup_restore.rs`)
- **e2e_full_backup_and_restore_flow**: 14-phase end-to-end pipeline:
  - Phase 1: user signup, login, DEK setup
  - Phase 2: device & S3 storage registration
  - Phase 3: backup config creation with 5 test files
  - Phase 4: initial backup (small text, binary, large binary, empty files)
  - Phase 5: timestamp-only change (deduplication: no re-upload)
  - Phase 6: content modification backup (new chunks uploaded)
  - Phase 6b: mixed backup (new files + unchanged existing)
  - Phase 7: file deletion + replacement
  - Phase 8: single file restore (to original location)
  - Phase 9: folder restore (all files in config)
  - Phase 10: restore original version (before content modification)
  - Phase 10b: restore newly added files
  - Phase 11: dashboard stats validation (counts, bytes match expectations)
  - Phase 13: GC pipeline (set 0-day retention → move report.pdf to bin → run GC → assert ≥1 version + ≥1 chunk deleted + positive bytes freed)
  - Phase 14: index rebuild (clear SQLite index → rebuild from server → assert file count matches browse → run backup to confirm index is usable)
  - Phase 12: cleanup (test data removed)

### Backup Incremental / Resumption (`e2e_backup_restore.rs`)
- **test_backup_resumption**: standalone test with its own user/device/storage/config:
  - 3 small text files backed up (initial run, all 3 FileCompleted)
  - file-a and file-b modified; file-c unchanged
  - second backup run: verifies file-a and file-b in FileCompleted events; file-c chunks are deduplicated (ChunkUploaded deduplicated=true)
  - browse confirms file-a and file-b at version ≥2; file-c still at version 1

### Large-File Streaming (`e2e_backup_restore.rs`, nightly: `nightly-large-file.yml`)
- **e2e_large_file_backup_restore_streams_within_memory_budget** (`#[ignore]`, run with `--ignored --release`):
  - 1 GiB + 123 bytes of random (incompressible) data, so the last 4 MiB chunk is partial; local-filesystem storage
  - backup then restore to a custom path; server-recorded size equals the source size
  - restored file matches length and SHA-256 (both sides hashed by streaming, never loaded into memory)
  - no `.cloudless.tmp` file left after restore
  - process peak RSS under 512 MiB, proving backup and restore both stream (a buffering pipeline needs at least 1 GiB)
  - size and budget tunable with `CLOUDLESS_LARGE_FILE_MIB` and `CLOUDLESS_LARGE_FILE_RSS_BUDGET_MIB`

### Google Drive Backup and Restore (`e2e_gdrive_restore.rs`, nightly: `nightly-google-drive.yml`)
See `docs/engineering/google-drive-nightly-test.md`. Needs `GDRIVE_TEST_CLIENT_ID`, `GDRIVE_TEST_CLIENT_SECRET`, `GDRIVE_TEST_REFRESH_TOKEN` and an API server with `LIMITS_MODE=unlimited`; fails with a clear message when a variable is missing.
- **e2e_gdrive_backup_restore_and_new_computer** (`#[ignore]`):
  - creates a per-run Drive folder `cloudless-ci-<run id>-<attempt>` (or a UUID) as the storage root; first sweeps `cloudless-ci-*` folders older than 7 days; never deletes a folder without that prefix
  - computer A signs up a throwaway account, registers Google Drive storage and backs up about 19 MiB: small, unicode and odd-named files, a hidden file, an empty file, exactly 4 MiB, 4 MiB + 1, about 10 MiB, and two identical 1 MiB + 7 files
  - first backup: every file completes; one identical copy uploads its chunk, the other is deduplicated; Drive holds exactly one object per distinct chunk
  - three files changed (one in its last chunk only) and one added; second backup completes only those four; the big file's first two chunks are deduplicated, only the last is uploaded; the Drive object count equals the distinct chunks of both versions
  - restores version 1 and the latest into empty folders: no failures, no missing chunks, every SHA-256 matches its version
  - computer B (fresh local data) signs in, unlocks with the password, finds the same backup config on Google Drive and restores the latest; every SHA-256 matches
  - the run folder is deleted afterwards, also when the scenario fails
- unit tests in the same file: credentials read from env with every missing variable named and `Debug` redacted; run folder names always prefixed and sanitised; only prefixed names count as run folders; only run folders older than 7 days are swept; distinct chunk counting; the second backup changes only the listed files and the whole run uploads under 25 MiB of distinct data

### Network-Drop Recovery (`e2e_backup_restore.rs`)

A restore that loses the network now ends `Interrupted` (resumable) instead of failing.
- **e2e_network_drop_backup_rerun_and_restore_resume**: all API traffic goes through an in-process `CuttableProxy` that drops every open connection and refuses new ones on demand; storage is the local filesystem; 4 random files of 5 MiB + 17 bytes (two chunks each)
  - backup with the network cut after the first `FileCompleted`: a failure is reported and not every file completes
  - backup re-run after the network returns: no failures; each of the 4 files exists exactly once at version 1 (an interrupted run leaves no extra versions)
  - restore with the network cut after the first `FileCompleted`: `Failed` reported, no `Completed`; every file on disk is complete and byte-for-byte correct; no `.cloudless.tmp` left
  - resume after the network returns:
    - `find_interrupted_restore` (abandoning stale jobs) finds the job marked `interrupted`, and its pending count equals 4 minus the files recorded before the drop
    - `resume_restore` reports no failures; in `Completed`, restored plus skipped equals the pending files, and skipped equals the files already on disk but not recorded before the drop (one `FileSkipped` event each, all for files that were present)
    - all files match byte for byte and no `.cloudless.tmp` file is left
    - the same job ends up `completed`, and no interrupted job remains
    - a second `resume_restore` of the same job fails with `Failed` (conflict)
  - a restore re-run with `SkipIfExists` skips all 4 files, and the contents still match
  - a "Keep both" restore into a fresh folder, network cut after the first `FileCompleted`, then resumed: no failures; skipped equals the files on disk but not recorded before the drop; the folder holds exactly 4 files (no `name (n)` duplicates) with the original contents

### Garbage Collection Run State (`e2e_backup_restore.rs`)
- **e2e_gc_with_nothing_to_collect_marks_run_completed**: no storage needed; a fresh user runs GC with nothing to collect: `run_gc` succeeds with 0 versions and 0 chunks, and the server's GC history shows that run as `Completed` with a completion time (it used to stay `Running`)

### Device Lookup by Machine Id (`e2e_backup_restore.rs`)
- **e2e_unknown_device_lookup_is_not_found**: no storage needed; an account with one registered computer looks up a machine id that was never registered and gets `AppError::NotFound` (HTTP 404, not 500); looking up the registered machine id still returns that device

### Token Expiry (`e2e_backup_restore.rs`)
- **e2e_token_expiry_backup_and_restore_span_refreshes** (`#[ignore]`; CI starts a second API server with `JWT_ACCESS_TTL_SECS=5` on port 9098 and runs it with `--ignored`): API traffic goes through a `RefreshCountingProxy` that adds 60 ms per client→server read and counts `POST /auth/refresh` requests on the wire; storage is the local filesystem; 6 random files of 5 MiB + 17 bytes
  - backup, with a second task polling `list_backed_up_files` like the dashboard: no failures in either; at least 2 token refreshes during the backup (regression check for concurrent refreshes with single-use refresh tokens)
  - restore with Overwrite: no failures, `Completed`, at least 2 refreshes, byte-identical files, no `.cloudless.tmp`
  - idle 7 s (past the 5 s token lifetime), then restore again: no failures, byte-identical files
- **count_occurrences_counts_whole_matches**: the proxy's refresh counter matches whole request lines only

### Concurrent Jobs (`e2e_backup_restore.rs`)
- **e2e_concurrent_backup_jobs_share_storage_then_restore_both** (`#[ignore]`; needs two backup configs for one user, which the main server's `LIMITS_MODE=fixed` limits forbid, so CI starts a third API server with `LIMITS_MODE=unlimited` on port 9097 and runs it with `--ignored`, URL from `CONCURRENT_API_BASE_URL`): one device, two backup configs (two folders) on one local-filesystem storage. Both folders hold the same 6 two-chunk files (same bytes, same relative path), so the two jobs upload identical chunks to the same storage at the same moment. Each folder also has its own `notes.txt` (same path, different content) and 3 files only it has
  - both configs back up at the same time: no failures, `Completed` for each; each config lists exactly its own files, all at version 1 (configs are never merged)
  - both configs restore at the same time, each to its own folder: no failures, byte-identical files including the shared ones and each `notes.txt`, no `.cloudless.tmp`
  - the shared files change in both folders and both back up at the same time again, then both restore: only the changed files are backed up, and every file restores to its new content
  - Regression check: without the per-chunk lock this failed every run, because restoring a shared file gave "Encryption failed"

- **e2e_concurrent_devices_stale_backup_cleanup_is_per_device** (`#[ignore]`; two backup configs for one user, so it runs on the `LIMITS_MODE=unlimited` server with the other `e2e_concurrent` tests): one user, devices A and B, one config and one 'running' backup job each
  - A's cleanup fails exactly A's job, with the "interrupted when the app closed" message; B's job stays running and is still B's resumable job
  - A second cleanup of A in the same process sends nothing
  - B's cleanup then fails B's job
  - Asking about another user's device is NotFound, and that user's running job is untouched
  - Regression check: with the endpoint on the old user-wide query, A's cleanup closed 2 jobs (A's and B's) and the test failed

- **e2e_concurrent_devices_restore_other_device_backup** (`#[ignore]`; two active devices for one user, so it runs on the `LIMITS_MODE=unlimited` server with the other `e2e_concurrent` tests): device A backs up 5 test files to local storage, then device B, still active, restores A's folder; integrity scan finds 0 missing chunks and every file matches byte for byte

### Backup Job Ownership (`e2e_backup_restore.rs`)
- **e2e_backup_job_writes_check_ownership**: two users with one device and one backup config each (runs on the default `LIMITS_MODE=fixed` server). The owner starts a job and adds a file; the other user then tries every backup job write on those ids
  - creating a job on the owner's config, adding a file to the owner's job, completing the owner's job file, completing the owner's job and logging cleanup files are each 404 NotFound
  - nothing changed: the other user has no job, the owner's job is still running with one file, still 'uploading' with 0 bytes uploaded
  - the owner's own writes succeed, and repeating a file or job completion succeeds too (clients retry completions)
  - completing an id that exists nowhere is NotFound for the owner as well
  - cleanup totals are not readable through the API, so cleanup logging checks the refusal only

### Unknown or Foreign Ids Are NotFound (`e2e_backup_restore.rs`)
- **e2e_unknown_or_foreign_ids_are_not_found**: two users with one device, one local-folder storage and one backup config each (runs on the default `LIMITS_MODE=fixed` server); the owner starts one backup job
  - a random id is 404 NotFound (not 500) for backup config get, toggle-active and rename, backup job detail, restore job detail and remote storage get
  - the owner's backup config (get, toggle-active, rename), backup job detail and remote storage, asked for by the other user, are the same 404 NotFound
  - the refused toggle and rename changed nothing: the owner's config keeps its name and active flag
  - the owner still reads its own config, job and storage

### Sign-out Revocation (`e2e_backup_restore.rs`)
- **e2e_logout_revokes_only_this_session**: one user signed in on two computers (two `AppEnv`s); no storage needed
  - computer A signs out the way the Tauri `sign_out` command does (`take_tokens`, then `revoke_session`): `Revoked`, and A holds no tokens
  - A's old refresh token is refused by `POST /auth/refresh` (401)
  - computer B's refresh token still works
  - repeating A's sign-out, and signing out with a token the server never issued, both succeed (204)

### Create-only Encryption Key (`e2e_backup_restore.rs`)
- **e2e_encryption_key_create_only**: one user signed in on two computers; no storage needed
  - both computers call `POST /api/encrypted_dek/create` at the same moment: exactly one succeeds, the other gets 409 Conflict
  - only the winner's password unlocks, and it gives the winner's key
  - a later `setup_encryption` from the other computer is Conflict and the key is unchanged
  - the older `POST /api/encrypted_dek/store` (password change) still replaces the key
- **e2e_concurrent_setup_encryption_keeps_one_key**: two computers run first-time `setup_encryption` at the same moment; one succeeds, the other gets Conflict, and the winner's password unlocks the stored key

### Restore Job Ownership (`e2e_backup_restore.rs`)
- **e2e_restore_job_writes_check_ownership**: two users with one device and one backup config each (runs on the default `LIMITS_MODE=fixed` server). The owner backs up `a.txt` twice, so it has versions 1 and 2
  - the other user creating a restore job on the owner's config is 404 NotFound, and the other user still has no restore job
  - the other user adding the owner's file version to its own restore job is 404 NotFound, and that job still has no file
  - the owner creates a restore job and adds version 1 (an older version)
  - the owner restores only `a.txt` at version 1: the restore completes with one file holding version 1's bytes
  - Regression check: against a server built from the previous commit, both refusals were accepted and the test failed
  - Restoring a replaced (retired) computer's backups stays covered by `e2e_replace_device_with_limits_restore`; resuming an interrupted restore by `e2e_network_drop_backup_rerun_and_restore_resume`

### SFTP Storage (`e2e_backup_restore.rs`, `sftp_storage_adaptor.rs`)
CI starts an `atmoz/sftp` container on 127.0.0.1:2223 (ed25519 client key) and sets `CLOUDLESS_SFTP_TEST_*`; without that env the tests skip.
- **sftp_backup_config_pipeline** (`e2e_backup_restore.rs`): pins the server host key through `test_connection`, registers SFTP storage with password auth, backs up 5 test files (all `FileCompleted`, version 1), then restores every file to a new folder: integrity scan finds 0 missing chunks and each file matches the source byte for byte
- `sftp_storage_adaptor.rs` (`#[ignore]`, CI runs it with `--ignored`):
  - **password_auth_put_get_exists_list_delete** / **private_key_auth_put_get_exists_list_delete**: storage round trip with each auth method
  - **host_key_mismatch_fails_closed**: a wrong pinned host key is refused
  - **host_key_fingerprint_matches_openssh**: the fingerprint we store equals one of the `ssh-keygen -lf` fingerprints in `CLOUDLESS_SFTP_TEST_HOST_KEY_FINGERPRINTS` (skipped when unset, as in CI)
  - **private_key_formats_authenticate**: every private key in `CLOUDLESS_SFTP_TEST_KEY_DIR` authenticates (files ending `_enc` use `CLOUDLESS_SFTP_TEST_KEY_DIR_PASSPHRASE`); checked locally with ed25519, encrypted ed25519, ECDSA P-256/P-384, and RSA in OpenSSH, PEM (PKCS#1) and PKCS#8 formats (skipped when unset, as in CI)

### Capability Limits (`e2e_backup_restore.rs`, server with `LIMITS_MODE=fixed`, `LIMIT_MAX_DEVICES=1`, `LIMIT_MAX_BACKUP_CONFIGS=1`)
- **e2e_capability_limits_enforcement**: validates the configured limits end to end:
  - registering the first device succeeds
  - registering a second distinct device returns `LimitReached` (HTTP 409, code `limit_reached`) for `max_devices`, with a message that names computers and no plan
  - re-registering the same physical device succeeds and bypasses the limit
  - creating the first backup config succeeds
  - creating a second backup config returns `LimitReached` for `max_backup_configs`
- **e2e_capability_limits_hold_under_concurrency**: the limits hold when requests race (count and insert run in one transaction behind a per-user advisory lock):
  - 6 different computers register for one user at the same moment: exactly one is created, every other one gets `LimitReached(max_devices)`, none a 500
  - 6 folders are created on that computer at the same moment: exactly one is created, every other one gets `LimitReached(max_backup_configs)`

### Replacing a Computer (`e2e_backup_restore.rs`)
- **e2e_replace_device_with_limits_restore**: no S3 needed (local filesystem storage); one user limited to one computer and one folder, on two machines (two `AppEnv`s, each with its own local index):
  - Old registers and backs up 5 files
  - New's `get_or_create` is refused with `LimitReached(max_devices)`
  - New replaces Old; replaying the same replace returns the same device and `replaced_at` with `was_created = false`; a further replace inside the 30-day cooldown is refused with `LimitReached(replace_cooldown)` and a plan-free message
  - `list_all` still lists Old, retired, `replaced_by_device_id` = New, with a `last_backup_at`
  - New restores Old's folder: 0 missing chunks, every file byte-for-byte
  - Old is refused every write with Conflict / 409 and the "This computer was replaced" message: a backup run (job create), a new folder, re-enabling its paused folder, a direct file-version create
  - New creates and backs up its own folder (Old's no longer counts towards the 1-folder limit)
  - Old's files are all still listed, and GC deletes 0 versions and 0 chunks

### Two Accounts on One Computer (`e2e_backup_restore.rs`)
- **e2e_account_switch_keeps_local_state_per_account**: no S3 needed (local filesystem storage); one data dir and one shared `AccountLocalIndex` slot, as in the desktop app; two `AppEnv`s (one per account's tokens) on that slot; both accounts register the same machine id and get separate devices:
  - A's first sign-in creates `accounts/<A>/local_index.db` (`Created { rows: 0 }`); A backs up 5 files, all at version 1 in A's index
  - switching to B closes A's index: a handle bound to A's session fails with the "session ended" error, and a backup started with it fails before any upload
  - B gets its own empty index (none of A's rows), backs up 2 files (one named like A's `root.txt`, other bytes); no shared `local_index.db` is created
  - switching back to A opens A's index as it was (`Existing`, same rows and versions, no B rows); a new backup finds 0 candidates and uploads nothing
  - B's index file on disk holds only B's 2 rows
  - The auto-backup schedule is per account in the Tauri crate, not `cloudless_core`; covered by the Tauri `account_state.rs` unit tests

### Local Index Behind the Server (`e2e_backup_restore.rs`)
- **e2e_index_behind_server_catches_up_without_409_loop**: no S3 needed (local filesystem storage); one account, one folder:
  - backs up `edited.txt` and `untouched.txt` (v1), copies the closed index file, edits `edited.txt` and adds `added-later.txt`, backs up again (server: `edited.txt` v1-v2, `added-later.txt` v1)
  - puts the old index copy back (it says `edited.txt` v1 and has no `added-later.txt`), edits `edited.txt` again and adds `unreadable.txt` with mode 000, backs up:
    - the job does not fail; `edited.txt` is sent once (base v1), the server's 409 makes the client adopt v2 and it is stored as v3, in the index and on the server (v1, v2 kept, exactly one new version)
    - `added-later.txt` is stored as v2; `untouched.txt` is not sent
    - `unreadable.txt` is the only `FileFailed`; its index row keeps `last_backed_up_version` and `synced_at` empty, so it is not treated as backed up
  - after `unreadable.txt` is made readable, the next backup sends only it and records the server's latest version for it
  - a last backup sends nothing and adds no versions
  - The `unreadable.txt` steps are skipped when a mode-000 file can still be read (running as root) or off Unix

## Integration Tests: Rust (`rust/recovery_cli/tests/`)

### Offline recovery tool (`recover.rs`, run `cargo test -p recovery_cli`)

Each test writes a storage folder with the real `export_storage` (a scripted server, `LocalFsStorageAdaptor` in a temp folder, the v0.7.0 fixture account key), two devices (Laptop on macOS, Work PC on Windows), v2 chunks and one legacy chunk, then runs the `cloudless-recover` binary with the key in a key file and no terminal.

- **list_verify_and_restore_round_trip**: `list` shows devices > folders > files; `verify` reports every chunk ok and exits 0; `restore` writes `<out>/<device>/<folder>/<path>` with the original bytes, prints the summary and the not-restored line; a second restore into the same `--out` writes `a (1).txt` and overwrites nothing
- **match_filters_by_original_path**: `--match` restores only files whose original path contains the text, ignoring case
- **wrong_key_exits_two_without_echoing_it**: a valid key of another account exits 2 and neither stdout nor stderr contains it
- **deleted_chunk_fails_only_its_file**: with one chunk removed, `verify` counts it missing and exits 1; `restore` fails that file only, restores the rest and exits 1; no older version is used instead
- **truncated_newest_slot_falls_back_to_the_older_one**: a truncated newest root is reported as a skipped slot with its reason and the older slot's index time is printed
- **malicious_paths_stay_inside_out**: names with `..` fail and are listed, absolute names become relative under the folder, a symlink planted in `--out` is not followed, nothing is written outside `--out`; reserved Windows names are changed only on Windows
- **split_download_folders_are_combined**: chunks spread over two `--from` folders, one nested and named `user (1)`, restore completely
- **duplicate_chunk_copy_is_used_when_the_first_is_damaged**: a damaged copy of a chunk is skipped for an intact `(1)` copy
- **all_versions_restores_older_versions_with_a_suffix**: `--all-versions` adds `name (vN).ext` copies with each version's bytes
- **include_bin_adds_files_in_the_bin**: a file only in the bin is skipped and counted by default and restored with `--include-bin`
- **empty_folder_exits_two**: a folder without recovery data exits 2 with the "no CloudLess recovery data" message

The fixture helpers live in `tests/common/mod.rs` (shared with `artifact_fixture.rs`). Set `CLOUDLESS_RECOVER_BIN` to run these tests against an already built binary (for example an unpacked release archive) instead of the one cargo builds.

### Release artifact fixture (`artifact_fixture.rs`, `#[ignore]`, needs `CLOUDLESS_FIXTURE_OUT`; workflow `recovery-cli-build.yml`)

- **write_artifact_fixture**: writes `store/` with the real `export_storage` over `LocalFsStorageAdaptor` (two devices; a 4 MiB + 123,457 byte file in 1 MiB chunks, `Résumé 2025/naïve café ✓.txt`, `notes/plan.txt` in two versions, a binary file, a file only in the bin, a Windows file with a space, the v0.7.0 legacy chunk), `key.txt`, `wrong-key.txt`, `expected.sha256` (default restore), `expected-all.sha256` (`--all-versions --include-bin`) and `chunk-to-delete.txt`; before writing them it runs `verify` and both restores with the binary under test and compares every file
- **pseudo_random_is_deterministic_and_exact**, **sha256_lines_match_the_sha256sum_format**, **restored_paths_follow_the_restore_naming**: the helpers that build the expected lists
- `scripts/verify-recovery-cli-artifact.sh <binary> <fixture>` (POSIX sh, no network) runs against each built archive: `--help`, `--version`, a usage error (exit 2), `list` (both devices), `verify` (exit 0, nothing missing), `restore` and `restore --all-versions --include-bin` compared by SHA-256 with no extra files, a wrong key (exit 2, key not printed), and a deleted chunk (`verify` and `restore` exit 1). The workflow runs it for Linux x86_64 on the runner and in `debian:stable-slim` and `alpine:latest` (read-only mount, no network), Linux aarch64 on the Arm runner, and the macOS universal binary plus each slice (x86_64 through Rosetta 2 when the runner has it)
- `scripts/test-verify-recovery-cli-artifact.sh`: self-test with a fake binary; a correct binary passes, and accepting a wrong key, restoring other bytes, an extra file or ignoring a deleted chunk fail; bad arguments exit 2

### Recovery after the server database is gone (`recover_without_server.rs`, `#[ignore]`, needs `DATABASE_URL`; CI integration job)

The test creates its own database (`cl_rec_e2e_*`) next to the one in `DATABASE_URL`, runs the real migrations, and serves the real `api_server` router in-process on a free port. The real client core signs up, stores a recovery key, registers two computers (Laptop/macOS with "Documents", Work PC/Windows with "Projects") on one local-folder storage, backs up, and runs the real `export_storage` after each backup and after GC. Then it stops the server, drops the database and proves it is gone (not in `pg_database`, connections fail, the port is closed), and runs the `cloudless-recover` binary with `--key-file` only.

- **recover_after_server_database_is_dropped**: file set: empty, small text, 10 KB binary, a 5 MiB multi-chunk file, a five-level nested path, unicode and spaces in names, a file changed between backups (2 versions), one file in the bin, one file in the bin past retention (deleted by GC), and one file switched to a legacy-format chunk (raw-DEK AES-GCM, nonce in the row, plain SHA-256 id) by SQL with the pre-v2 primitives. Checks:
  - `verify` exits 0 with nothing missing or corrupt.
  - `list` shows both devices, folders and files, and uses the index written after GC: 11 versions by default, 13 with `--all-versions --include-bin`, never the GC-deleted version.
  - `restore` is byte-identical by SHA-256 for every latest version.
  - `--all-versions` adds `changing (v1).txt`, and the bin file is restored only with `--include-bin`.
  - A wrong recovery key exits 2 with "does not open this backup".
  - With the newest root corrupted, the older slot is used, the skip is reported, and that older index still lists the version GC deleted later.
  - With one chunk of the big file deleted, `verify` and `restore` exit 1, only that file fails, and every other file is restored.
- **measure_export_paging_at_scale** (measurement, only with `RECOVERY_PAGING_VERSIONS`): seeds N versions × 3 chunks with SQL and times every `POST /api/recovery_export/page`, printing the version-scan plan.

### Recovery index scale (`recovery_scale.rs`, `#[ignore]`, measurement)

- **measure_recovery_index_scale**: a synthetic index of `RECOVERY_SCALE_N` versions (default 1000, ~3 chunks each, real encrypted names); prints the JSON body size, encoded size and part count, encode, decode and assemble times, peak memory, and the `cloudless-recover list` time and peak memory. It fails only if the round trip fails. Results are in `docs/recovery-format.md` ("Size and time").

---

## Unit Tests: Rust

### Adapters

#### SQLite Local Index (`rust/core/src/adapters/sqlite_local_index.rs`)
- **upsert_and_get_by_path**: insert then retrieve by path returns correct entry
- **get_by_path_not_found**: missing path returns None/error
- **upsert_updates_existing**: second upsert overwrites first entry
- **list_all_returns_sorted**: list returns entries sorted consistently
- **list_by_prefix_filters_correctly**: prefix filter excludes unrelated paths
- **remove_missing_deletes_absent_files**: missing-from-scan paths get removed
- **remove_missing_with_empty_existing_removes_all**: full removal when scan is empty
- **mark_backed_up_updates_fields**: synced_at and chunk info updated after backup
- **mark_backed_up_nonexistent_returns_error**: error returned for unknown entry
- **clear_all_removes_everything**: all entries gone after clear
- **upsert_preserves_backup_state_on_re_scan**: rescan does not reset synced_at
- **different_configs_are_isolated**: entries in config A not visible in config B
- **find_cleanup_candidates_returns_old_synced_files**: files synced > threshold returned
- **find_cleanup_candidates_excludes_not_yet_synced**: unsynced files excluded
- **find_cleanup_candidates_excludes_recently_synced**: recently synced files excluded
- **find_cleanup_candidates_scoped_to_config**: candidates scoped to given config_id

#### Per-Account Local Index: Shared Index Rename (`rust/core/src/adapters/account_local_index.rs`)
- **shared_index_is_split_then_renamed**: the first account to sign in gets exactly its own rows from the shared index of older builds; only then is the shared file renamed to `local_index.db.migrated-<date>`, byte for byte unchanged; a second sign-in lists and copies nothing
- **second_account_after_rename_starts_empty**: an account signing in after the rename gets an empty index without a config listing, and the renamed file is neither read into it nor changed (its backups then go through the version-conflict retry)
- **rename_never_overwrites_an_earlier_one**: if today's name is taken, a numbered name is used and the earlier file is kept
- **rename_moves_empty_wal_and_shm_along**: an empty `-wal` and the `-shm` file move with it; nothing is left under the old name and nothing is deleted
- **rename_is_skipped_while_a_journal_or_non_empty_wal_exists**: a `-journal` file or a `-wal` file with data leaves the shared index where it is
- **rename_without_shared_index_does_nothing**: nothing happens on a new install
- **existing_account_index_also_retires_the_shared_index**: a sign-in with an existing account index also renames a shared index left beside it
- **listing_failure_creates_nothing_and_retry_copies / unreadable_shared_index_fails / rows_still_in_shared_wal_are_copied** (extended): a failed copy, an unreadable file, or a shared index still open elsewhere is not renamed

#### S3 Storage (`rust/core/src/adapters/s3_storage_adaptor.rs`)
- **custom_http_client_speaks_tls**: the bundled-roots rustls client still builds and sends a TLS ClientHello to a local listener
- **only_key_rejection_codes_are_credential_rejections**: only `InvalidAccessKeyId` and `SignatureDoesNotMatch` count as rejected keys; `AccessDenied`, `AllAccessDisabled`, `ExpiredToken`, `InvalidToken`, `TokenRefreshRequired`, `RequestTimeTooSkewed`, `AccountProblem`, `Forbidden`, wrong case, empty and missing codes do not
- **rejected_keys_on_a_bound_adaptor_are_auth_token_expired_for_that_storage**: the real SDK against a local plain-HTTP 403 stub (`adapters/fake_s3_denial.rs`); for both key-rejection codes `put`, `get`, `exists`, `list` and `delete` fail with `AuthTokenExpired` carrying the bound storage id; `exists` sends HEAD (403, no body) then a one-byte ranged GET that reads the code; one request per call otherwise, all to the configured bucket
- **rejected_keys_on_an_unbound_adaptor_are_permission_denied**: without a storage id (connection probe, server media storage) the same 403 is `PermissionDenied` naming the code, never the access key
- **access_denied_on_a_bound_adaptor_stays_internal_and_is_not_a_reconnect**: a policy `AccessDenied` stays `Internal` ("unexpected s3 error") on every call, `exists` included (its ranged GET also says `AccessDenied`, so the HEAD error is kept)
- **ambiguous_403_codes_stay_internal**: `ExpiredToken`, `RequestTimeTooSkewed` and `AllAccessDisabled` stay `Internal` on a bound adaptor

#### S3 Regressions on the Backup Fakes (`rust/core/src/applications/backup/backup_file/tests/s3_regressions.rs`)
A fake S3 account (buckets plus the access keys "IAM" accepts) gives each client the real storage-bound adaptor's rejected-keys error (`AuthTokenExpired` for the storage) once its key is not accepted.
- **s3_keys_revoked_mid_backup_then_reconnect_resumes_and_restores_byte_identical**: a three-chunk file; the key is revoked right after the first chunk upload
  - run 1 ends with `AuthTokenExpired` for the storage, no `Completed`; version 1 exists but is never marked complete; exactly one object in the bucket
  - reconnect through the real `rekey_s3_credentials` (keys trimmed, bucket and region kept)
  - run 2 replays the same version (id and number 1, no version 2), uploads both missing chunks, no chunk twice, marks the version `UploadCompleted` then `VerifiedOnRemoteStorage`
  - pinned known cost: the chunk registered before the denial is rewritten once on resume, because the replayed registration says `existed_in_db: false` (see "S3 regression audit (v0.10.0)")
  - restore with the revoked keys fails with the same error; restore with the new keys is byte-identical
- **s3_keys_denied_from_the_start_upload_nothing_then_reconnect_completes**: wrong keys from the start: the run fails, nothing is uploaded, the version stays incomplete; after reconnect the same version completes and restores
- **two_devices_sharing_a_bucket_keep_separate_version_histories_and_restore_own_bytes**: laptop and desktop of one user, one bucket and storage, same path (same blind index)
  - both start at version 1 with no base version (no 409, nothing adopted from the other device); the laptop's version 2 leaves the desktop at 1
  - each version restores its own device's bytes
  - the desktop saving the laptop's version-1 bytes is a new desktop version 2 that shares the chunk row and object (no new upload) and leaves the laptop's history at 2
  - every object is a chunk under `{user_id}/`; three distinct contents, three objects
- **same_request_from_two_devices_never_replays_the_other_devices_version**: the file-version idempotency key includes the backup config, so the same path and base on two devices never share a replayed response

#### Local Filesystem Storage (`rust/core/src/adapters/local_fs_storage_adaptor.rs`)
- **test_put_and_get**: round-trip write/read
- **test_exists_true_false**: exists returns true/false correctly
- **test_delete**: delete removes file, exists returns false
- **delete_of_already_missing_object_succeeds**: deleting an object that is already gone (its folder still there) succeeds, so delete is idempotent
- **delete_when_storage_root_is_gone_fails**: with the storage folder gone (drive unplugged), deleting a missing object is a `NotFound` failure, not "already deleted"
- **delete_when_object_folder_is_missing_fails**: an empty root without the object's folder (unmounted mount point) is a failure too
- **delete_of_directory_fails**: a real delete error (a directory at the key) is still an error
- **test_get_nonexistent_returns_error**: error on missing key
- **test_put_creates_parent_dirs**: deeply nested key creates directories
- **test_list_with_prefix**: prefix filter on object listing
- **test_new_nonexistent_dir_returns_error**: error if root dir does not exist
- **test_large_data_roundtrip**: large buffer round-trips without corruption

#### Local Filesystem Restore Writer (`rust/core/src/adapters/local_fs_restore_file_writer.rs`)
- **temp_path_appends_suffix**: temp path is `<dest>.cloudless.tmp`, keeping multi-part extensions
- **verify_length_exact_match_only**: commit allowed only when bytes written equal the expected length
- **writes_chunks_in_order_and_removes_temp**: chunks concatenated in order, parent dirs created, temp file renamed away
- **writes_empty_file**: zero chunks with expected length 0 produce an empty file
- **producer_error_aborts_and_cleans_up**: an error item mid-stream is returned unchanged; no destination file, no temp file
- **truncated_stream_is_rejected**: a stream that ends early is a length-mismatch error, never a short file
- **failure_keeps_existing_file**: a failed write leaves an existing destination file untouched
- **success_replaces_existing_file**: a successful write fully replaces a longer existing file
- **sets_original_modified_time**: with a modified time given, the committed file carries it (within filesystem resolution), not the restore time
- **leaves_access_time_alone**: only the modified time is set; the access time stays at the time of the write
- **no_modified_time_keeps_restore_time**: without a time (old backups, failed lookup) the file gets the restore time, as before
- **overwrite_sets_original_modified_time**: replacing an existing file gives the new file the original time
- **failure_to_set_time_does_not_fail_the_write**: a filesystem that refuses the time still gets the full file (with the restore time) and no temp file
- **failed_write_with_modified_time_cleans_up**: a failed write with a time given leaves no destination and no temp file
- **sets_modified_time_before_1980** (unix): a 1975 modified time is kept

#### HTTP API Auth (`rust/core/src/adapters/api/http_api_with_auth.rs`)
Run against a small fake HTTP server on a local port. Like the real API, it rotates refresh tokens: each works once, and a reused one gets 401.
- **refresh_still_needed_only_for_unchanged_token**: a refresh runs only while the stored refresh token is the one the caller saw
- **concurrent_requests_share_one_proactive_refresh**: 10 concurrent requests with an access token about to expire cause exactly one refresh, and all succeed
- **concurrent_401s_share_one_refresh_and_retry**: 10 concurrent requests rejected with 401 share one refresh, and all succeed on retry
- **revoked_refresh_token_fails_loudly**: a refresh token the server rejects surfaces as `Unauthorized` (the user must sign in again), never a silent success

- **clear_tokens_clears_every_shared_clone**: Sign out clears the tokens in every clone of the HTTP client
- **take_tokens_returns_the_pair_and_signs_every_clone_out**: sign-out takes the token pair to revoke it; afterwards no clone holds tokens and a second take is empty

#### HTTP User API (`rust/core/src/adapters/api/http_user_api.rs`)
- **empty_404_from_old_server_means_logout_unsupported**: a server without `/auth/logout` (v0.3.1 and older) answers an empty 404, mapped to `NotFound { resource: LOGOUT_ROUTE_RESOURCE }`
- **json_error_body_is_passed_through**: a JSON error body from the logout route is returned unchanged
- **non_json_non_404_is_an_error**: a proxy error page is an error, never success or "route missing"

#### HTTP Encrypted DEK API (`rust/core/src/adapters/api/http_encrypted_dek_api.rs`)
- **empty_404_from_old_server_means_create_unsupported**: a server without `/api/encrypted_dek/create` (v0.3.1 and older) answers an empty 404, mapped to `NotFound { resource: CREATE_DEK_ROUTE_RESOURCE }`
- **conflict_body_is_passed_through**: the server's 409 "already set up" stays a Conflict
- **non_json_non_404_is_not_treated_as_missing_route**: a proxy error page is an error, never "route missing"

#### HTTP Local Device API (`rust/core/src/adapters/api/http_local_device_api.rs`)
- **empty_404_from_old_server_means_replace_unsupported**: an empty 404 (a server without `/api/local_device/replace`) becomes a Validation error saying the server needs updating
- **json_not_found_is_passed_through**: a JSON `NotFound { resource: "device" }` stays NotFound
- **json_conflict_keeps_its_message**: a 409 keeps its message for the UI
- **non_json_502_is_not_reported_as_unsupported**: a non-404 failure without a JSON body is not mistaken for an old server

#### Transient Retry (`rust/core/src/adapters/transient_retry.rs`)
- **backoff_doubles_then_caps**: delay doubles per retry and is capped at `max_delay`
- **backoff_applies_and_clamps_jitter**: full jitter scales the delay; out-of-range jitter clamped
- **first_try_success_does_not_sleep**: success on the first attempt never sleeps
- **transient_errors_are_retried_until_success**: transient errors retried with growing delays until success
- **non_transient_error_fails_immediately**: non-transient errors fail on the first attempt
- **gives_up_after_max_attempts**: returns the last error after exactly `max_attempts` tries
- **retry_with_policy_uses_the_given_policy**: the production wiring honours a caller-chosen policy (adapter tests pass zero delays, same attempt count)
- **cloud_drive_policy_total_wait_is_bounded**: production policy worst-case total wait stays at or under ~16 s

#### Dropbox Storage Adaptor (`rust/core/src/adapters/dropbox_storage_adaptor_tests.rs`, fake server `fake_dropbox.rs`)
All fake-backed tests use a zero-delay retry policy, so they never sleep.
- **chunk_keys_map_to_cloudless_paths / recovery_object_keys_are_valid_dropbox_keys / restored_paths_are_validated / user_folder_from_prefix**: object keys map to `/cloudless/...` paths inside the App folder; recovery-index and restored-file keys are accepted; keys with `..`, empty or absolute parts are refused
- **header_safe_json_escapes_non_ascii**: the `Dropbox-API-Arg` header is pure ASCII (non-ASCII escaped as `\uXXXX`, surrogate pairs too)
- **content_hash_matches_block_definition**: `content_hash` is SHA-256 over the SHA-256 of each 4 MiB block (empty input, one block, block boundary)
- **token_failures_are_classified / api_failures_are_classified / summaries_are_sanitized**: 400/401 from the token endpoint is a revoked token, 429/5xx are transient; 409 `error_summary` values map to not found, malformed path or write conflict; summaries are trimmed and stripped of control characters
- **wait_before_retry_honours_and_caps_retry_after**: a `Retry-After` hint replaces the backoff delay and is capped at `MAX_RETRY_AFTER`
- **backend_errors_map_to_app_errors**: not found, revoked token (`AuthTokenExpired`), network and other errors map to the right `AppError`
- **roundtrip_upload_download_exists_list_delete**: put, get, exists, list across several `list_folder/continue` pages, delete
- **list_of_missing_folder_is_empty / missing_object_is_not_found_without_retry**: a missing folder lists as empty; a missing object is `NotFound` after one call
- **restored_files_layout_roundtrip**: the restored-files layout writes and reads under its own root
- **expired_access_token_refreshes_once_then_succeeds / second_401_does_not_loop**: a 401 refreshes the access token once and retries; a second 401 fails instead of looping
- **revoked_refresh_token_mid_job_is_auth_token_expired_without_retry / revoked_refresh_token_at_build_is_auth_token_expired**: a refused refresh token becomes `AuthTokenExpired` (reconnect card) with no retries
- **rate_limit_honours_retry_after / long_retry_after_is_capped**: 429 with `Retry-After: 3` waits 3 s (recorded, not slept); a huge value is capped
- **write_contention_is_retried / service_unavailable_is_retried_then_reported / dropped_connection_is_retried**: `too_many_write_operations`, 503 and dropped connections are retried; an exhausted 503 is reported without the HTML body
- **case_insensitive_paths_collide / odd_characters_roundtrip / long_names_are_handled**: Dropbox paths are case-insensitive; spaces, quotes, emoji and non-Latin names round-trip; a component over 255 characters fails with a clear error
- **invalid_keys_fail_before_any_request**: bad keys are refused with no HTTP call
- **token_endpoint_outage_is_retried_then_reported / unreachable_token_endpoint_fails_build_with_network_error**: token endpoint 5xx is retried, then reported; an unreachable endpoint is a network error
- **upload_request_shape**: `files/upload` sends `mode=overwrite`, the escaped path and the `content_hash` in an ASCII `Dropbox-API-Arg` header, with the size-aware transfer deadline

- **google_drive_is_transient_classifies_errors** (`google_drive_storage_adaptor.rs`): only 429/5xx and network errors are retried
- **onedrive_is_transient_classifies_errors** (`onedrive_storage_adaptor.rs`): only 429/5xx and network errors are retried

#### OneDrive Adaptor Against the Local Fake (`rust/core/src/adapters/onedrive_storage_adaptor.rs`, fake in `fake_google_drive.rs`)
- **access_token_is_reused_and_refreshed_once_per_401**: one token request when built, the token is reused while fresh, two concurrent 401s refresh once
- **put_and_get_recover_from_rate_limit_outage_and_dropped_connection**: a 429 and a 503 on upload and a dropped connection on download are retried; the chunk round-trips and no token refresh happens
- **persistent_service_unavailable_fails_after_max_attempts**: a lasting 503 stops after exactly the policy's attempts with the short "temporarily unavailable" message (no HTML)
- **graph_401_mid_job_refreshes_once_and_succeeds**: tokens revoked mid-job: one refresh, the same request succeeds
- **revoked_refresh_token_after_401_fails_without_backoff**: a 401 whose refresh gets `invalid_grant` is PermissionDenied after one refresh attempt, with no backoff retries
- **second_401_after_refresh_is_returned_not_looped**: a 401 for the refreshed token too is PermissionDenied after one refresh and one retry
- **transient_token_refresh_failure_is_retried**: a 500 from the token endpoint before a request is retried and the upload goes through
- **build_with_revoked_refresh_token_is_auth_token_expired / build_during_token_endpoint_outage_is_network_not_reauth**: building with a revoked refresh token is `AuthTokenExpired` for that storage; a token-endpoint outage is a Network error, not a reconnect prompt
- **missing_object_is_reported_without_retry / delete_removes_uploaded_object**: a missing chunk is NotFound on download, `false` from exists, success for delete, all in one request; delete really removes the object
- **forbidden_is_not_retried_and_keeps_detail**: a 403 is one attempt and an Internal error with the status and Graph's detail

#### Transfer Deadlines (`rust/core/src/adapters/transfer_deadline.rs`)
- **empty_payload_gets_the_base_allowance / deadline_adds_one_second_per_min_rate_bytes_rounded_up**: deadline = 60 s + bytes / 32 KiB/s, rounded up to whole seconds
- **deadline_is_monotonic_and_saturates**: larger payloads never get less time; huge sizes do not overflow
- **len_wrapper_matches_u64_function**: the in-memory length helper agrees with the byte-count one
- **largest_object_fits_at_32_kib_per_second**: the largest chunk object, with 10% framing overhead, fits a 32 KiB/s link with 30 s to spare; the deadline stays under 200 s
- **download_deadline_never_drops_below_the_max_object_deadline**: unknown or small reported sizes use the largest-object deadline; only a larger reported size gets more
- **incompressible_full_chunk_object_fits_the_bound**: a 4 MiB random chunk, zstd-compressed and sealed as v2, is within `MAX_CHUNK_OBJECT_LEN`
- **media_update_request_has_size_aware_deadline / multipart_create_request_has_size_aware_deadline** (`google_drive_storage_adaptor.rs`): Drive PATCH and multipart POST carry the size-aware deadline, not the 60-second one
- **download_request_deadline_uses_reported_size_with_floor / file_resource_parses_string_size** (`google_drive_storage_adaptor.rs`): Drive downloads use the reported `size` (a JSON string) with the largest-object deadline as the floor
- **upload_request_has_size_aware_deadline / download_request_uses_max_object_deadline** (`onedrive_storage_adaptor.rs`): OneDrive PUT gets the size-aware deadline, GET the largest-object deadline
- **one_sftp_packet_at_min_rate_fits_the_request_timeout** (`sftp_storage_adaptor.rs`): SFTP times out per request (at most one 256 KiB packet), which takes 8 s of the 60 s at 32 KiB/s, so SFTP needs no size-aware deadline

#### Byte Stream Model (`rust/core/src/model/storage.rs`)
- **test_byte_stream_from_bytes**: ByteStream wraps &[u8]
- **test_byte_stream_from_vec**: ByteStream wraps Vec<u8>
- **test_byte_stream_from_string**: ByteStream wraps String

#### Log Redaction and Timing (`rust/core/src/model/log_redaction.rs`, `rust/core/src/model/timing.rs`)
- **mask_email_keeps_first_char_and_domain / mask_email_handles_multibyte_first_char**: an email in a log line keeps only the first character of the local part and the domain (`r***@example.com`), also when that character is multi-byte
- **mask_email_masks_malformed_values / mask_email_hides_the_local_part**: a value with no `@` prints as `***`, an empty local part as `***@domain`, and the rest of the local part never appears
- **duration_millis_truncates_to_whole_milliseconds / duration_millis_saturates / default_timings_are_zero**: the `elapsed_ms`-style fields are whole milliseconds, never overflow, and per-file timings start at zero

### Application Layer

#### Config Application (`rust/core/src/applications/config/application.rs`)
- **test_register_local_device_success / failure**: device registration happy/sad path
- **test_register_remote_storage_success / failure**: storage registration happy/sad path
- **test_create_backup_config_success / failure**: config creation happy/sad path
- **test_get_local_device_success / failure**: device fetch happy/sad path
- **test_get_or_create_local_device_success / failure**: idempotent device creation
- **test_list_remote_storages_success / failure**: list storages happy/sad path
- **test_list_backup_configs_success / failure**: list configs for device
- **test_list_all_backup_configs_success / failure**: list all configs across devices
- **test_list_devices_by_platform_success / failure**: platform-filtered device list
- **test_list_all_devices_success / failure**: all devices for user
- **test_toggle_backup_config_success / failure**: enable/disable config
- **test_replace_local_device_success**: replace returns the new device and the replaced device id
- **test_replace_local_device_conflict_is_typed**: a server 409 (e.g. cooldown) reaches the UI as `AppError::Conflict` with its message
- **decide_known_active_machine_proceeds**: this machine's active device: carry on
- **decide_known_retired_machine_is_retired**: this machine was replaced: restore only, with who replaced it and when
- **decide_unknown_machine_on_empty_account_registers**: no devices yet: register
- **decide_unknown_machine_with_room_offers_choice**: room for another device: choose "new computer" or "replaces X"
- **decide_unknown_machine_when_full_must_replace**: plan full: must replace to back up
- **decide_ignores_retired_devices**: retired devices neither count towards the limit nor are offered for replacement
- **decide_unlimited_plan_never_forces_replace**: unlimited (self-hosted) never forces a replace
- **decide_retired_machine_without_known_successor**: a replaced machine whose replacement is not in the list is still Retired, with no successor named
- **test_validate_cleanup_days_bounds**: delete-after days must be 1 to 3650
- **test_validate_cleanup_type_no_cleanup_is_always_ok**: NoCleanup needs no days check
- **test_create_backup_config_rejects_invalid_cleanup_days_before_api**: an out-of-range value is rejected before the server is called
- **test_update_cleanup_type_validates_days**: editing the policy uses the same rule
- **rekey_s3_keeps_bucket_and_region**: reconnecting S3 swaps only the keys; bucket and region come from the stored config
- **rekey_s3_trims_pasted_keys / rekey_s3_rejects_blank_keys**: pasted whitespace is trimmed; blank keys are rejected before any test runs
- **rekey_s3_rejects_non_s3_storage**: S3 keys can't replace the config of a non-S3 storage
- **reconnect_remote_storage_calls_reauth / reconnect_remote_storage_surfaces_server_error**: saving goes through the reauth endpoint and a server failure is an error, never "saved"

#### User Application (`rust/core/src/applications/user/application.rs`)
- **test_create_user_success / failure**: user creation happy/sad path
- **test_login_success / failure**: login happy/sad path
- **test_create_user_returns_valid_uuid**: returned ID is valid UUID
- **test_login_returns_tokens**: login response includes access + refresh tokens
- **test_login_returns_user_info**: login response includes user metadata
- **revoke_session_reports_revoked_and_sends_the_token**: sign-out sends the taken refresh token to the server and reports `Revoked`
- **revoke_session_against_old_server_is_unsupported**: a server without the logout route is `Unsupported`, not an error
- **revoke_session_offline_is_failed_not_an_error**: offline or any other error is reported as `Failed`, never returned as an error that could stop sign-out
- **revoke_session_gives_up_on_a_hanging_server**: a server that never answers cannot hold sign-out up; the call gives up after its time limit
- **test_update_dek_success / failure**: DEK storage happy/sad path
- **test_new_recovery_secret_stores_nothing**: generating a recovery secret makes no API call
- **test_confirm_recovery_secret_exact_match / normalises_formatting**: the retyped key matches with or without dashes, spaces or case differences
- **test_confirm_recovery_secret_rejects_other_key / rejects_malformed_input**: a different or malformed key is a validation error
- **test_constant_time_eq**: the comparison helper is correct for equal, different and different-length inputs
- **test_store_recovery_key_create_only_when_none_exists**: CreateOnly stores when the account has no recovery key
- **test_store_recovery_key_create_only_conflicts_and_keeps_old_key**: CreateOnly with an existing key returns Conflict and does not store
- **test_store_recovery_key_create_only_propagates_check_error**: a failed existence check is returned and nothing is stored
- **test_store_recovery_key_replace_swaps_key**: Replace stores the new key; the old key stops working only then
- **test_store_recovery_key_api_failure**: a failed store is returned as an error
- **test_setup_encryption_stores_new_dek_when_none_exists**: setup stores a DEK when no password key exists
- **test_setup_encryption_conflicts_when_key_exists**: setup with an existing password key returns Conflict and keeps the original key
- **test_setup_encryption_propagates_check_error**: a failed existence check is returned and nothing is stored
- **test_setup_encryption_rejects_short_password**: setup rejects an 11-character password
- **setup_encryption_uses_create_not_upsert**: first-time setup saves through the create-only route, never the replacing store
- **setup_encryption_loses_the_race_without_overwriting**: when another computer saved its key after our check, setup returns the "already set up" Conflict and the other key still unlocks
- **setup_encryption_on_old_server_falls_back_to_store**: against a server without the create route, setup falls back to check-then-store and works
- **create_key_once_on_old_server_refuses_existing_key**: the old-server fallback still refuses when a key exists and does not store
- **create_key_once_other_errors_do_not_fall_back**: any other create failure is returned and never falls back to the store
- **recovery_create_only_uses_create_and_replace_uses_store**: a first recovery key is saved create-only; Replace keeps using the store
- **test_change_password_rejects_short_password_and_keeps_old**: change password rejects 11 characters and the old password still unlocks
- **test_unlock_with_recovery_key_success**: correct phrase decrypts DEK
- **test_unlock_with_recovery_key_invalid_format**: malformed phrase rejected
- **test_unlock_with_recovery_key_wrong_key**: wrong phrase fails decryption
- **test_change_password_success**: password change happy path
- **test_full_recovery_flow**: recover account using recovery key phrase
- **test_recovery_preserves_dek**: DEK unchanged after recovery
- **test_key_rotation_preserves_dek**: DEK unchanged after recovery key rotation
- **test_existing_data_accessible_after_password_change**: DEK usable after password change
- **test_existing_data_accessible_after_recovery_key_rotation**: DEK usable after key rotation
- **test_change_encryption_password_wrong_current**: wrong current password rejected
- **test_password_rotation_invalidates_old_password**: old password fails after rotation
- **test_recovery_then_password_change_invalidates_old_password**: password invalid after recovery change
- **test_password_and_recovery_key_rotation_together**: concurrent rotation succeeds
- **legacy_wrapped_dek_bare_salt_golden_unlocks**: a golden password-wrapped key with a bare salt unlocks
- **phc_wrapped_dek_golden_unlocks**: a golden password-wrapped key with a PHC-form salt unlocks
- **unlocking_a_legacy_row_does_not_rewrap_it**: unlocking a bare-salt row writes nothing
- **unknown_salt_form_asks_to_update_the_app**: a salt form this version cannot parse fails with the "update the app" message
- **new_wraps_are_stored_in_phc_form_and_unlock**: setup, password change and key update write the PHC form and unlock; recovery-key rows are unchanged

#### Dashboard Application (`rust/core/src/applications/dashboard/application.rs`)
- **test_get_dashboard_stats_success / failure**: stats fetch happy/sad path
- **test_get_dashboard_stats_returns_correct_byte_counts**: byte totals match backed-up data

#### GC Application (`rust/core/src/applications/gc/application.rs`)
- **no_orphans_still_confirms_with_empty_list_to_close_the_run**: nothing to delete from storage, but GC still confirms once with an empty list so the server closes the run
- **no_orphans_confirm_failure_is_an_error_that_keeps_the_summary**: if that confirm fails, GC returns an error (not a success) naming the run id, the versions deleted and the chunks removed
- **confirm_failure_keeps_the_error_kind**: a 401 on confirm is still `PermissionDenied`
- **all_storage_deletes_failing_still_confirms_with_empty_list**: orphans whose storage delete fails (a directory sits at each key) are left out, and the run is still confirmed
- **only_successfully_deleted_chunks_are_confirmed**: with one delete succeeding and one failing, only the deleted chunk is confirmed and the summary shows the server's counts
- **confirm_failure_after_deletes_reports_chunks_removed**: a failed confirm after storage deletes reports how many chunks were removed
- **already_missing_object_on_local_storage_counts_as_deleted**: on local-folder storage, an orphan whose object is already gone is confirmed as deleted
- **missing_storage_root_closes_run_and_fails_loudly**: the local storage folder is gone: nothing is confirmed as deleted, the run is still closed with an empty confirm, and `run_gc` returns `NotFound` naming the run and the storage (it used to return early and leave the run Running)
- **undecryptable_storage_config_closes_run_and_fails**: a storage config encrypted with another key: the run is closed and an error is returned
- **unfetchable_storage_does_not_block_other_storages**: one storage can't be fetched from the server; the other storage's chunks are still deleted and confirmed, and the error names the failed storage and its chunk count
- **every_failed_storage_is_listed**: two failed storages appear in one error
- **prepend_error_context_keeps_variant_and_adds_context**: the error context helper keeps the variant and source

### Backup Module

#### Backup Config Encryption (`rust/core/src/applications/backup/backup_config.rs`)
- **encrypt_create_config_request_round_trip**: encrypt then decrypt returns original request
- **decrypt_backup_config_round_trip**: decrypt encrypted blob returns plaintext config
- **decrypt_with_wrong_key_fails**: wrong metadata_key fails decryption

#### Backup Scheduler (`rust/core/src/applications/backup/scheduler.rs`)
- **scheduler_config_defaults**: default interval and enabled state are correct
- **scheduler_event_serialization**: SchedulerEvent serialises/deserialises correctly

#### Backup Cleanup (`rust/core/src/applications/backup/cleanup.rs`)
- **no_cleanup_returns_zero**: NoCleanup policy deletes nothing
- **empty_candidates_skips_log_call**: no log API call when no candidates
- **deletes_file_and_logs_to_server**: file deleted from disk; deletion logged
- **server_log_failure_does_not_abort_cleanup**: partial failure does not stop cleanup
- **nonexistent_file_is_not_counted_as_freed**: a file already gone frees no bytes in the report
- **file_changed_after_indexing_is_kept**: a file whose size changed since it was backed up is not deleted
- **file_with_same_size_but_different_mtime_is_kept**: a same-size file with a new modified time is not deleted
- **bytes_freed_counts_only_files_actually_removed**: freed bytes count only files really deleted
- **stored_zero_days_behaves_as_one_day**: a stored 0 (from before the minimum) waits 1 day
- **effective_cleanup_days_maps_zero_to_one**: the 0 to 1 mapping

#### Index Recovery (`rust/core/src/applications/backup/recovery.rs`)
- **test_recovery_empty_remote**: empty remote state produces empty index
- **test_recovery_populates_index**: remote versions are written to local index
- **test_recovery_keeps_latest_version**: only the newest version per file is kept

#### File Backup (`rust/core/src/applications/backup/backup_file.rs`)
- The fake file-version server (`FakeVersionServer`) identifies a file by `(backup_config_id, name_blind_index)`, like the real server; single-device tests use one fixed config id (`FAKE_DEFAULT_CONFIG`)
- **test_backup_small_file_single_chunk**: file ≤ 4 MiB produces one chunk
- **test_backup_large_file_multiple_chunks**: file > 4 MiB is split into multiple chunks
- **test_backup_deduplicates_existing_chunks**: matching S3 hash skips upload
- **test_backup_reuploads_stale_s3_chunk**: S3 miss forces re-upload despite matching local hash
- **test_backup_empty_file**: empty file creates version with zero chunks
- **test_backup_nonexistent_file_returns_error**: missing file returns error
- **test_file_version_created_with_correct_metadata**: version record has correct size, mtime
- **test_chunk_entries_have_correct_metadata**: chunk records have correct hash and index
- **old_server_conflict_falls_back_to_listing_versions**: a version conflict without `code`/`latest_version` (older server) is classified by its message and the latest version is read from the version lists
- **new_server_base_mismatch_adopts_reported_version_without_listing / new_server_reused_key_adopts_reported_version_without_listing**: a conflict with `code` and `latest_version` is retried on that version without listing versions
- **new_server_reported_version_counts_versions_no_endpoint_lists**: a reported latest version is used even when no list endpoint shows it
- **new_server_retired_device_conflict_is_not_retried**: a conflict with another message and no code is not retried
- **backup_file_logs_no_info_line_and_chunk_lines_only_at_trace**: backing up a file writes no INFO-or-above line from core (the job writes the one per-file line), the `backup_file` span is DEBUG, the per-chunk lines are TRACE only, and no line contains the file name
- **legacy_chunk_object_key_golden / legacy_chunk_idempotency_key_golden**: the object key (`{user_id}/{hex(sha256)}`) and idempotency key of chunks written before format v2 stay byte-identical (golden values)
- **one_chunk_id_names_object_row_idempotency_key_and_restore**: a new chunk's keyed id is the object name, the row's `hash`, part of the idempotency key, and what restore verifies; the row has no nonce
- **stale_object_is_rewritten_as_v2_before_the_row_is_patched**: an object present in storage but not in the DB is rewritten as a complete v2 object before the row is registered
- **same_plaintext_already_stored_as_legacy_is_written_as_v2_alongside**: content already stored under its SHA-256 id is uploaded again under its keyed id; the legacy object is untouched
- **two_writers_of_the_same_chunk_both_stay_restorable**: two writers that both miss the existence check each write a whole object under the same keyed id and the result restores
- **resumed_version_with_legacy_chunks_keeps_them_and_writes_the_rest_as_v2**: resuming a version started by an older app keeps its registered legacy chunks and writes the remaining ones as v2
- **legacy_2mib_partial_version_resumes_into_new_version_and_restores / v2_2mib_partial_version_resumes_into_new_version_and_restores**: a version left part-way with two 2 MiB chunks (legacy, or v2 written before chunks became 4 MiB) is resumed with 4 MiB chunking: the file moves to the next version, completes with chunks of 4 MiB, 4 MiB and the rest, restores byte for byte, the old version is left as it was and never marked complete, and a second run replays both versions without creating more
- **legacy_2mib_partial_then_edit_completes_on_a_fresh_version**: the same after the file was edited in between: the new content completes on a fresh version and restores byte for byte
- **moving_to_a_new_version_happens_at_most_once_per_run**: when the new version also holds other data, the run stops with an error after one move instead of retrying, and marks nothing complete
- **version_with_an_extra_registered_chunk_is_not_marked_complete**: a version whose server chunk list is not exactly the produced chunks (an extra slot) moves to a new version rather than being marked complete
- **dropped_receiver_never_marks_the_version_complete**: a caller that stops listening part-way leaves the version not complete; deterministic: the storage holds the next chunk upload until the receiver is dropped and the test waits for the backup task to end, then checks that only the in-flight chunk was still uploaded and registered
- **adopt_registered_slot_reads_the_version_once**: adopting registered slots reads the version's chunk list once

#### Version Conflicts (`rust/core/src/applications/backup/version_conflict.rs`)
- **code_takes_precedence_over_the_message**: a conflict `code` decides the kind; an unknown code is not treated as a version conflict; without a code the exact message is matched
- **reported_latest_version_only_for_version_conflicts**: `latest_version` is read only from the two version conflicts

#### Chunk Locks (`rust/core/src/applications/backup/chunk_lock.rs`)
- **same_chunk_same_storage_is_exclusive**: 8 tasks locking the same chunk on the same storage take turns; at most one is ever inside
- **different_chunk_or_storage_does_not_block**: a different chunk, or the same chunk key on another storage, gets its lock while the first is held
- **waiter_gets_lock_after_release**: a second caller waits while the chunk is locked and gets the lock once it is released
- **released_locks_are_freed**: released locks are dropped from the map, so a long backup does not grow it without bound

#### Backup Candidates (`rust/core/src/applications/backup/backup_candidates.rs`)
- **test_no_candidates_when_all_backed_up**: no files returned when all hashes match S3
- **test_new_files_are_candidates**: new files (no S3 record) are backup candidates
- **test_modified_files_are_candidates**: changed hash makes file a candidate
- **test_prefix_filtering**: prefix filter limits candidates to matching paths

#### File Browser (`rust/core/src/applications/backup/browse.rs`)
- **test_list_backed_up_files_success**: returns non-empty list for config with backed-up files
- **test_list_backed_up_files_failure**: API error propagated correctly
- **test_list_backed_up_files_contains_versions**: each file entry includes at least one version

#### Filesystem Scan (`rust/core/src/applications/backup/filesystem_scan.rs`)
- **test_scan_empty_directory**: empty dir produces empty scan result
- **test_scan_new_files**: new files appear in scan result
- **test_scan_unchanged_files**: unchanged files (same mtime/size) not in new_files
- **test_scan_removes_deleted_files**: files deleted from disk are removed from index
- **test_scan_nonexistent_directory**: a missing source dir is a `NotFound` error, not an empty scan
- **test_scan_missing_root_fails_and_keeps_index**: a root that disappeared (deleted folder, unplugged drive) fails with a plain-words "Source folder can't be read" error and the index rows from the earlier scan are kept
- **test_scan_root_that_is_a_file_fails**: a root that is a file, not a folder, fails and writes nothing to the index
- **test_scan_unreadable_root_fails_and_keeps_index** (unix): a `chmod 000` root fails with `PermissionDenied` and the index is untouched
- **test_scan_unreadable_subfolder_is_recorded_not_fatal** (unix): a locked sub-folder in a readable root is recorded in `errors` and the scan still succeeds

#### Unreadable Source Folder in a Backup Run (`rust/core/src/applications/backup/backup_job.rs`)
- **backup_of_missing_folder_fails_and_keeps_index**: `start_backup` of a missing folder ends `Failed` with the plain-words reason (no "Not found:" prefix), never `Completed`, creates no job, and keeps the folder's index rows
- **backup_of_folder_with_nothing_readable_fails** (unix): a folder whose only content is a locked sub-folder ends `Failed`, not "up to date"
- **backup_of_empty_folder_still_completes_up_to_date**: a readable empty folder still ends `Completed` with zero files
- **backup_of_readable_folder_with_files_is_unchanged**: a readable folder with a file is backed up and ends `Completed`
- **failure_reason_is_plain_only_for_source_folder_errors**: only source-folder errors drop the error-kind prefix; other failures keep their full text

#### Active Jobs (`rust/core/src/applications/active_jobs.rs`)
- **cancel_all_signals_registered_tokens_once / cancel_all_on_empty_registry_returns_false**: cancel reaches every running job once
- **dropping_guard_unregisters_only_its_job**: a finished job leaves the registry without touching others
- **register_exclusive_refuses_while_a_job_runs**: a second exclusive registration is refused while the first job runs, and allowed once it ends

#### Stale Backup Job Cleanup (`rust/core/src/applications/backup/stale_jobs.rs`)
- **sends_the_resolved_device_and_returns_the_count**: the request names only the resolved device
- **runs_only_once_per_device_per_process**: a second resolution of the same device (Lock, then unlock) sends nothing, so a live backup is never failed
- **another_device_gets_its_own_cleanup**: another device id in the same process still gets its cleanup
- **failure_is_reported_and_retried_next_time**: a failed call (old server, network) reaches the caller and is retried at the next resolution
- **claim_is_exclusive_per_device**: concurrent resolutions of one device send one request

#### Backup Cancel (`rust/core/src/applications/backup/backup_job.rs`)
- **backup_cancelled_after_first_file_ends_failed_with_cancelled_message**: cancelling after the first file stops the job and records it as cancelled
- **job_records_the_new_version_when_the_file_moves_to_one**: when a file moves to a new version during the run, the local index records the new version and the job file counts only that version's chunks
- **file_stream_ending_without_completed_is_a_failed_file**: a file whose backup stream ends without the final `Completed` event (for example a panicked task) is recorded as failed with a clear message and is not marked backed up in the local index
- **one_backed_up_file_writes_exactly_one_info_line_with_timings**: a backup job of one file through the local-folder storage writes exactly one INFO-or-above line (`File backed up` with version, size, chunk counts, uploaded bytes and the per-step timings), no DEBUG-or-above line starting with `Chunk`, and no line with the file name

#### S3 Credential Rejection in the Backup Job (`rust/core/src/applications/backup/backup_job.rs`)
The real job loop (`run_backup_job_with_storage`) with real `S3StorageAdaptor`s bound to the storage id, against the local 403 stub (`fake_s3_denial.rs`), followed by `start_backup`'s failure handling (`mark_storage_for_reconnect`).
- **s3_keys_rejected_mid_job_fail_the_job_and_mark_the_storage_for_reconnect**: file 1 uploads, then `InvalidAccessKeyId`: file 2 fails, the job stops with `AuthTokenExpired` for the storage (files 3-4 never start), the storage gets exactly one `update_status(AuthTokenExpired)`, file 1 stays backed up in the local index
- **s3_signature_mismatch_from_the_start_marks_the_storage_for_reconnect**: `SignatureDoesNotMatch` on the first request: one failed job file, job error `AuthTokenExpired`, storage marked
- **s3_access_denied_fails_the_files_but_never_marks_the_storage**: a policy `AccessDenied` after file 1: every later file fails with "unexpected s3 error", the job ends `completed_with_errors`, and `update_status` is never called
- **mark_storage_for_reconnect_only_marks_auth_token_expired**: `Internal`, `PermissionDenied` and `Network` leave the storage status alone; `AuthTokenExpired` marks exactly that storage

#### Storage Probe (`rust/core/src/services/storage_probe.rs`, `rust/api_types/src/remote_storage.rs`)
- **all_steps_pass_and_object_is_removed**: the connection test writes, reads back and deletes a test object
- **read_mismatch_fails_read_and_still_deletes / write_failure_skips_read_and_delete**: each failing step is reported, and cleanup still runs where possible
- **delete_failure_still_allows_backups_with_safe_message**: a failed delete is a warning, not a failure
- **probe_keys_are_unique_and_prefixed / probe_report_rules**: test object keys and report rules
- **reconnect_s3_request_debug_redacts_keys**: the S3 reconnect request never prints its keys in Debug output

### Restore Module

#### Restore Job (`rust/core/src/applications/restore/restore_job.rs`)
- **test_resolve_base_destination_original_path**: OriginalPath destination returns source dir
- **test_resolve_base_destination_download_folder**: DownloadFolder destination returns ~/Downloads
- **test_resolve_base_destination_custom_path**: CustomPath returns provided path
- **test_resolve_file_destination_original_path**: file restored to original absolute path
- **test_resolve_file_destination_custom_path_preserves_relative**: relative path maintained under custom root
- **test_resolve_file_destination_download_folder_relative**: file placed under ~/Downloads preserving relative path
- **test_resolve_file_destination_overwrite_returns_same_path**: Overwrite mode returns destination unchanged
- **test_resolve_file_destination_skip_if_exists_returns_same_path**: Skip mode returns destination unchanged
- **test_resolve_file_destination_keep_both_no_conflict**: no conflict → path unchanged
- **test_resolve_file_destination_file_outside_source**: file path outside source dir handled correctly
- **test_restore_file_selection_construction**: RestoreFileSelection built with correct fields
- **test_skip_existing_local_file_only_for_skip_if_exists_and_existing**: a local restore with SkipIfExists skips only when the destination already exists
- **test_skip_existing_local_file_never_for_overwrite_or_keep_both**: Overwrite and KeepBoth never skip, whether or not the destination exists
- **version_chunks_cover_size_requires_exact_sum**: a version's chunks must add up exactly to its size
- **size_mismatch_fails_file_without_touching_destination**: an incomplete version fails with "Backup of this version is incomplete" and writes nothing
- **restore_cancelled_after_first_file_is_interrupted_and_resumable**: cancelling after the first file ends the job Interrupted with the cancel message; the other files stay resumable and no temp files are left
- **storage_error_on_second_file_interrupts_job_for_resume**: a storage read error interrupts the job (resumable) instead of failing it
- **integrity_failure_fails_job**: a chunk with the wrong hash fails the job loudly
- **restore_failure_classification**: integrity and validation errors are not resumable; network, expired login and internal errors are
- **matching_size_restores_file**: a complete version still restores
- **skipped_files_are_reported_separately_from_restored_files**: with Skip if exists, files already at the destination are reported as `skipped_files`, not counted in `total_files`, and are left untouched
- **keep_both_resume_skips_file_already_written**: resuming a "Keep both" restore where `photo.txt` was written but never recorded records it as skipped (with that path) and writes no `photo (1).txt`
- **keep_both_resume_finds_copy_next_to_user_file**: the user's own `photo.txt` and the earlier run's `photo (1).txt` are both there; resume records `photo (1).txt` as skipped, writes no `photo (2).txt`, and leaves the user's file untouched
- **keep_both_resume_with_different_content_keeps_both**: a same-sized file with different bytes is not proof; resume writes `photo (1).txt` and leaves the existing file untouched
- **keep_both_fresh_restore_still_keeps_both**: a fresh (not resumed) Keep-both restore still writes `photo (1).txt` next to an identical file
- **modified_times_for_keeps_only_selected_versions**: the time lookup keeps only the selected versions, each with its recorded `local_file_updated_at`; a selected version that is not listed gets no time
- **restored_file_keeps_original_modified_time**: through the restore loop, a restored file gets the modified time the server listing recorded for its version, not an unrelated version's
- **overwrite_keeps_original_modified_time**: Overwrite replaces the user's file and the replacement carries the original time
- **keep_both_copy_keeps_original_modified_time**: the Keep-both copy `photo (1).txt` carries the original time; the user's `photo.txt` keeps its bytes and time
- **skip_if_exists_leaves_existing_modified_time**: Skip if exists writes nothing and leaves the existing file's time alone
- **failed_time_lookup_still_restores_with_restore_time**: when the version listing fails, the file is still restored completely, with the restore time

#### Already-Restored Check (`rust/core/src/applications/restore/already_restored.rs`)
- **reader_matches_exact_content**: content matching every chunk's size and SHA-256 is proof
- **reader_rejects_changed_short_or_long_content**: one changed byte, a short read or trailing bytes are not proof
- **local_candidate_names**: Keep-both names are `stem (n).ext`, and `stem (n)` without an extension
- **local_copy_found_at_original_name**: a matching file at the desired path is found
- **local_copy_found_at_keep_both_name_next_to_user_file**: a matching `name (1)` next to a different user file is found
- **local_no_copy_when_contents_differ**: different bytes of the same size are not found
- **local_no_copy_when_destination_empty**: nothing at the destination finds nothing
- **local_symlink_is_not_a_restored_copy** (unix): a symlink to matching content is not treated as a restored file
- **remote_copy_found_at_keep_both_key**: on configured storage, a matching object at `name (1)` is found
- **remote_no_copy_when_contents_differ**: on configured storage, a different object is not found
- **reader_matches_v2_chunk_ids / reader_matches_mixed_legacy_and_v2_chunk_ids**: content is matched against keyed chunk ids, and against a mix of SHA-256 and keyed ids in one version
- **reader_rejects_v2_ids_from_another_key**: keyed ids made under another DEK are not proof
- **remote_copy_found_for_v2_chunk_ids**: on configured storage, a matching object is found for a version with keyed ids
- **reader_check_ignores_read_sizes_and_chunk_size**: with reads of 1 byte, 2 MiB, 64 KiB + 1 or a mix, the check gives the same answer, for 2 MiB legacy chunks and 4 MiB v2 chunks alike

#### Restore Resume (`rust/core/src/applications/restore/resume.rs`)
- **destination_round_trips_every_variant**: every destination stored on a job maps back to the same `RestoreDestination`
- **destination_rejects_incomplete_or_unknown_metadata**: an unknown type or missing path/storage id fails instead of guessing a location
- **overwrite_behavior_parses_stored_strings_only**: the three stored overwrite strings parse; anything else is an error
- **resume_plan_decrypts_paths_and_keeps_ids**: the plan decrypts file paths and carries job-file ids, sizes and versions through unchanged
- **resume_plan_fails_with_wrong_key**: a path that does not decrypt fails the whole plan (never restore under a garbled name)
- **resume_plan_rejects_negative_version**: a negative stored version is rejected rather than wrapped
- **summary_counts_pending_files_and_bytes**: the interrupted-restore summary counts pending files and bytes

#### Interrupted Restore (`rust/core/src/applications/restore/interrupted.rs`)
- **first_check_abandons_stale_jobs_then_looks_up**: on the first check of the process, stale `running` jobs are marked interrupted before the lookup
- **later_checks_do_not_abandon**: later checks never abandon jobs (a restore may be live)
- **discard_marks_job_failed_with_reason**: discarding closes the job as `failed` with a reason shown in history

#### Restore File (`rust/core/src/applications/restore/restore_file.rs`)
- **test_restore_file_single_chunk_success**: single-chunk file restored correctly
- **test_restore_file_multi_chunk_success**: multi-chunk file assembled in order
- **test_restore_file_storage_error**: storage download error propagated
- **test_restore_file_hash_mismatch**: chunk integrity failure detected and reported
- **test_restore_chunk_meta_construction**: chunk metadata struct built correctly
- **test_expected_file_len_sums_sizes**: expected file length is the sum of plaintext chunk sizes (0 for an empty file)
- **test_expected_file_len_rejects_negative_size**: a negative chunk size fails loudly instead of being guessed
- **test_restore_file_streams_many_chunks_and_cleans_temp**: 20-chunk file streamed to disk byte for byte, no temp file left
- **test_restore_file_mid_file_failure_removes_temp**: failure on a later chunk removes the temp file and writes no destination
- **test_restore_file_failure_keeps_existing_destination**: a failed restore over an existing file leaves it untouched
- **test_restore_file_success_replaces_existing_destination**: a successful restore fully replaces an existing file
- **legacy_chunk_object_golden_restores**: a golden legacy chunk object (raw DEK, nonce in the row) restores byte for byte
- **legacy_2mib_chunks_restore_byte_identical**: a file stored as legacy 2 MiB chunks restores byte for byte (restore takes chunk sizes from the server)
- **v2_2mib_and_mixed_size_chunks_restore_byte_identical**: a file stored as v2 2 MiB chunks, and one mixing a legacy 2 MiB chunk with v2 4 MiB chunks, restore byte for byte

### Domain: Cryptography

#### Metadata Crypto (`rust/core/src/domain/metadata_crypto.rs`)
- **round_trip_encrypt_decrypt**: encrypt then decrypt returns original plaintext
- **blind_index_is_deterministic**: same path + key always produces same index
- **different_paths_produce_different_blind_indexes**: distinct paths produce distinct indexes
- **different_keys_produce_different_blind_indexes**: different keys produce distinct indexes
- **nonce_uniqueness_across_encryptions**: repeated encryption uses unique nonces
- **blind_index_is_32_bytes**: output is exactly 32 bytes
- **decrypt_with_wrong_key_fails**: wrong key fails decryption
- **legacy_blind_index_golden**: the blind index of a fixed path under a fixed DEK stays byte-identical (golden value)

#### Key-Encryption Key (`rust/core/src/domain/kek.rs`)
- **derive_matches_known_answer**: a fixed password and salt give a fixed key (checked against an independent Argon2id implementation)
- **pinned_settings_equal_the_crate_default_used_so_far**: the pinned Argon2id settings (m=19456 KiB, t=2, p=1, v0x13, 32 bytes) give the same key as the crate default used before
- **derive_uses_the_salt_text_not_the_decoded_bytes**: the salt input is the stored salt string, not its decoded bytes
- **phc_v1_derives_the_legacy_known_answer**: a PHC-form salt with v1 settings derives the same key as the bare salt (the salt input is unchanged)
- **legacy_bare_salt_derives_the_known_answer**: a bare salt derives the known answer with the v1 settings
- **phc_settings_are_used_for_derivation**: settings read from the PHC string (m=32768, t=1, p=2) are used; known answer from an independent Argon2id implementation

#### Key-Derivation Settings (`rust/core/src/domain/kdf_settings.rs`)
- **bare_salt_is_legacy_with_v1_settings**: a salt without `$` is the legacy form with m=19456, t=2, p=1
- **phc_v1_parses_to_the_same_salt_and_settings**: `$argon2id$v=19$m=19456,t=2,p=1$<salt>` parses to the same salt text and v1 settings
- **phc_reads_other_settings_inside_the_bounds / bounds_are_inclusive**: other settings inside m 19456..1048576 KiB, t 1..10, p 1..4 are read; both ends are accepted
- **settings_outside_the_bounds_are_refused**: settings outside the bounds fail with the "update the app" message
- **unknown_forms_are_refused**: other algorithms, versions, parameter orders, non-canonical numbers, extra fields or trailing parts fail with the "update the app" message
- **invalid_bare_salt_is_refused**: a bare salt that is not a valid salt fails
- **generated_salt_is_written_as_phc_v1_and_round_trips**: new salts are written in PHC form with v1 settings and parse back
- **other_errors_are_not_unsupported_settings**: only the unsupported-settings error is classified as needing an app update

#### Chunk Object Format v2 (`rust/core/src/domain/chunk_format_v2.rs`)
- **chunk_id_golden / header_encode_golden / seal_golden / open_golden**: keyed chunk id, header bytes and sealed object for fixed inputs stay byte-identical (golden values)
- **header_parse_round_trip / sha256_id_scheme_round_trip**: headers round-trip; objects with the SHA-256 id scheme open
- **seal_uses_fresh_random_nonce**: each seal uses a new nonce
- **every_header_byte_is_protected / every_ciphertext_and_tag_byte_is_protected / swapping_id_scheme_fails_authentication**: changing any header, ciphertext or tag byte fails
- **wrong_chunk_id_fails_authentication / wrong_key_fails_authentication**: an object cannot be opened under another chunk id or key
- **truncated_objects_fail / appended_bytes_fail_authentication**: short or extended objects fail
- **unknown_versions_are_rejected_with_update_hint / other_errors_do_not_ask_for_an_update**: unknown format, algorithm, id scheme, flags or key version ask for an app update; other failures do not
- **legacy_object_is_not_v2 / legacy_bytes_starting_with_magic_do_not_open_as_v2**: legacy objects are not taken for v2, even when they start with `CLv2`
- **verify_chunk_id_rejects_mismatch**: plaintext not matching the chunk id is refused
- **chunk_id_key_is_separate_from_index_key / chunk_id_depends_on_the_dek**: the chunk id key is domain-separated and depends on the DEK
- **errors_convert_to_integrity / debug_hides_keys**: format errors are integrity errors; Debug output hides keys

#### Chunk Read Rule (`rust/core/src/domain/chunk_codec.rs`)
- **rule1_\***: a row without a nonce reads v2 only: a legacy object, wrong id, short id, wrong key or plaintext not matching the id fails; a newer v2 object asks for an update; the SHA-256 id scheme reads
- **rule2_\***: a row with a nonce and an object starting with `CLv2` tries v2 first (stale nonce reads as v2), falls back to legacy for a legacy ciphertext that starts with the magic, reports both errors when both fail, and asks for an update for a newer v2 object
- **rule3_\***: a row with a nonce and no magic reads legacy only; wrong nonce, bad nonce length, hash mismatch or a keyed id fail
- **plaintext_matches_either_id_scheme / errors_convert_to_integrity / debug_hides_keys**: id check for both schemes; error mapping; Debug hides keys

#### Legacy Encryptor and Chunker Goldens (`rust/core/src/adapters/aes_gcm_encryptor.rs`, `fixed_size_chunker.rs`)
- **legacy_chunk_object_golden_bytes / legacy_chunk_object_golden_decrypts**: a legacy chunk object for fixed inputs stays byte-identical and decrypts
- **encrypt_uses_fresh_random_nonce**: each encryption uses a new nonce
- **legacy_chunk_hash_golden**: the chunker's SHA-256 chunk hash for fixed content stays the same

#### Fixed-Size Chunker (`rust/core/src/adapters/fixed_size_chunker.rs`, `rust/core/src/test_fixtures/short_reads.rs`)
- **read_full_fills_buffer_across_short_reads**: the read loop fills the buffer across short reads and stops at end of file
- **chunk_ids_do_not_depend_on_read_sizes**: for files of 0, 1, 4 MiB - 1, 4 MiB, 4 MiB + 1 bytes and several chunks, reads of 4 MiB, 2 MiB, mixed sizes and 1 byte give the same chunk sizes and ids
- **chunk_counts_at_boundaries**: chunk counts and sizes at the 4 MiB boundaries; only the last chunk is shorter
- **real_file_chunks_are_full_size**: a real file on disk (where one tokio read returns at most 2 MiB) is split into full 4 MiB chunks
- **empty_file_and_zero_chunk_size**: an empty file gives no chunks; a chunk size of 0 is an error, not an endless loop
- **reads_follow_the_pattern_and_return_all_bytes**: the short-read test reader returns the read sizes it is given and every byte once

#### Released App Compatibility (`rust/core/src/applications/released_app_compat.rs`, fixtures in `rust/core/src/test_fixtures/v070/`)
- **v070_fixtures_have_the_released_shape**: the fixtures produced by desktop v0.7.0 have a bare salt and a row with a nonce and SHA-256 id
- **v070_key_unlocks_and_its_chunk_restores**: the v0.7.0 wrapped key unlocks without being rewritten, and its chunk restores byte for byte
- **v070_key_refuses_a_wrong_password**: a wrong password fails to unlock it

#### Derived Keys (`rust/core/src/domain/derived_keys.rs`)
- **derive_is_deterministic**: same DEK always produces same derived keys
- **derived_keys_are_independent**: metadata_key ≠ file_path_key ≠ file_content_key
- **derived_keys_are_32_bytes**: each derived key is exactly 32 bytes
- **different_deks_produce_different_keys**: distinct DEKs produce distinct derived keys

#### DEK (`rust/core/src/domain/dek.rs`)
- **test_encrypt_decrypt_dek_with_raw_key_round_trip**: AES-GCM round-trip with raw key
- **test_wrong_raw_key_fails_decrypt**: wrong key fails DEK decryption
- **test_raw_key_encrypt_produces_different_ciphertext**: repeated encryption differs (random nonce)

#### Recovery Key (`rust/core/src/domain/recovery_key.rs`)
- **generate_produces_32_bytes**: generated key is 32 random bytes
- **display_string_round_trip**: encode then decode returns original key
- **display_string_has_clrk_prefix**: human-readable form starts with "clrk"
- **invalid_checksum_rejected**: tampered phrase rejected
- **invalid_prefix_rejected**: wrong prefix rejected
- **invalid_base32_rejected**: non-base32 characters rejected
- **too_short_rejected**: truncated phrase rejected
- **derive_is_deterministic**: same input always produces same derived material
- **different_rs_different_rk**: different recovery secret → different recovery key
- **encrypt_decrypt_dek_round_trip**: DEK encrypted with recovery key decrypts correctly
- **wrong_rk_fails_decrypt**: wrong recovery key fails DEK decryption
- **recovery_key_is_32_bytes**: generated key is 32 bytes

#### Recovery Index: Server Export Mapping (`rust/core/src/domain/recovery_index/tests.rs`)
- **server_export_page_maps_onto_the_index_body**: an exported device, config and chunk parse as the index body types unchanged, and an exported version does once its inline chunks become `chunk_refs`; byte fields keep the same base64 text both ways

#### Recovery Export Writer (`rust/core/src/applications/recovery_export/tests.rs`)
- **first_export_writes_in_order_and_records_ready**: parts, then the root, then the keyfile, then HOW-TO, into slot 0; Ready with the snapshot time; decodes with the recovery key alone
- **unchanged_content_is_skipped_without_storage_calls**: same content with a new snapshot time and skipped count is Skipped without opening the storage
- **changed_keyfile_is_not_skipped**: a new recovery key rewrites even when the index content is the same
- **four_exports_rotate_slots**: four changing exports write slots 0, 1, 2, then 0 again
- **failed_root_put_keeps_old_slots**: a failed root put leaves the other two slots byte-for-byte unchanged; OutOfDate with the error
- **failure_on_part_n_writes_no_root**: with small parts, a failure on part 001 stops before any root is written
- **disabled_setting_makes_no_calls**: setting off is Disabled with no page call and no storage open
- **no_recovery_key_writes_index_without_keyfile**: no recovery row writes the index, no keyfile, status NeedsRecoveryKey
- **missing_route_is_not_supported**: an old server (empty 404) counts as on and is recorded NotSupported without touching storage
- **inconsistent_pages_restart_once_then_fail / inconsistent_pages_recover_on_restart**: a version referencing an unknown config or device restarts paging once, then fails without writing
- **paging_keeps_first_time_and_sums_skipped**: the first page's time is kept, chunks are listed once, skipped counts are summed
- **repeated_cursor_fails**: a repeated cursor fails instead of looping
- **server_error_is_recorded / storage_open_failure_is_recorded**: failures are recorded, not raised
- **slot_read_error_writes_nothing**: an error reading the slot roots (not "missing") aborts the export
- **invalid_root_is_overwritten_first**: a damaged root's slot is overwritten before the oldest valid one
- **keyfile_failure_after_root_forces_rewrite**: a keyfile failure after the root is OutOfDate and the next export rewrites
- **unsaved_state_reports_failure**: a state that cannot be saved turns the outcome into Failed
- **concurrent_export_runs_once_more_instead_of_twice**: a second call during an export is AlreadyRunning and causes exactly one rerun
- **export_storages_records_each_storage**: several storages export one after the other, each with its own record
- **setting_round_trip_and_old_server / status_lists_device_and_recorded_storages**: setting read and write, old server reported as on and unsupported; status lists device and recorded storages once each
- **build_body_deduplicates_chunks / body_hash_ignores_time_and_skipped / unchanged_needs_written_index_and_both_hashes / status_rows_union_sorted**: pure helpers
- **how_to_text_is_static_instructions**: the HOW-TO text is static ASCII naming the recovery tool and its commands, links the recovery docs page on a line of its own (not the bare Releases page), with no placeholders or personal data
- **export_errors_map_to_app_errors**: typed export errors map to the matching `AppError` (Busy and AccountChanged are Conflict)
- **round_trip_through_local_folder**: an index written through `LocalFsStorageAdaptor` decodes with the recovery key alone and equals the server's data, with 4 MiB and with 240-byte parts
- **remove_deletes_exactly_what_the_writer_created**: removal deletes all slots, parts, keyfile and HOW-TO, leaves chunk objects, and clears the state record
- **remove_finds_parts_past_a_gap / remove_refuses_while_export_runs**: removal finds parts past a missing one through the root's part count, and refuses while an export runs
- **switch_before_first_page_stops_without_server_or_storage_calls**: another account signing in before the first page ends the export with `AccountChanged`: no page, no storage open, no write, no state for either account
- **sign_out_after_paging_stops_before_opening_the_storage / switch_before_first_part_put_writes_nothing**: a sign-out after paging stops before the storage is opened; a switch after the storage was opened stops before the first part put
- **switch_between_last_part_and_root_skips_the_root / switch_between_root_and_keyfile_skips_keyfile_and_how_to**: a switch mid-write stops before the next put: no root after the last part, no keyfile or HOW-TO after the root, nothing recorded
- **queued_export_does_not_start_for_a_signed_out_account**: an export for an account no longer signed in makes no server or storage call
- **export_storages_stops_after_a_switch**: after a switch, later storages are not started and report `AccountChanged`; only the storage finished before it is recorded, in the old account's state
- **remove_stops_deleting_after_a_switch / remove_does_not_start_for_a_signed_out_account**: removal stops at the first delete after a switch, fails with Conflict and keeps the record; for a signed-out account it never opens the storage

#### Recovery Export State and Triggers (`rust/core/src/applications/recovery_export/state.rs`, `triggers.rs`, `rust/core/src/model/recovery_export.rs`)
- **busy_flight_requests_one_rerun / flights_are_per_account_and_storage / exclusive_flight_does_not_request_rerun**: single-flight per account and storage
- **written_record_status_depends_on_keyfile / failure_status_depends_on_earlier_success / partial_write_forces_a_rewrite / disabled_and_not_supported_keep_success_fields**: status transitions
- **tracker_marks_storages_that_stored_files / tracker_counts_cleanup_with_deleted_files / tracker_ignores_events_before_config_loaded**: only backups that stored or binned files trigger an export
- **device_storages_are_unique_and_sorted / storages_without_export_skips_exported_ones**: which storages each trigger exports
- **record_tolerates_unknown_and_missing_fields / default_state_is_current_version_and_empty**: state file compatibility

#### Recovery Export HTTP Adapter (`rust/core/src/adapters/api/http_recovery_export_api.rs`)
- **empty_404_means_route_missing**: an empty 404 is "route missing" (old server)
- **json_404_for_unknown_storage_is_not_route_missing / non_json_non_404_is_not_route_missing**: other errors stay errors

#### Recovery Export State File (`rust/core/src/adapters/json_file_recovery_export_state.rs`)
- **missing_file_loads_empty / save_then_load_round_trips_without_temp_file / save_replaces_previous_state**: per-account file at `accounts/<user id>/recovery-export.json`, written through a temp file and rename
- **stale_temp_file_is_ignored**: a temp file left by a crash does not affect the state
- **accounts_are_isolated**: two accounts never see each other's state
- **corrupt_or_other_version_file_is_ignored**: a corrupt or other-version file loads as empty (logged) and the next save fixes it

### Services

#### File Service (`rust/core/src/services/file_service.rs`)
- **test_process_chunks_logic**: chunk ordering and ID assignment are correct

### API Server

#### Auth Application (`rust/api_server/src/core/auth/application.rs`)
- **logout_revokes_only_the_presented_session**: sign-out revokes only the presented refresh token; the same user's other session and another user's session stay valid
- **refresh_fails_after_logout**: a signed-out refresh token can no longer be exchanged for new tokens
- **logout_is_safe_to_repeat_and_ignores_unknown_tokens**: repeating sign-out, an unknown token and an empty token all succeed and change nothing

#### Server Config (`rust/api_server/src/config.rs`)
- **debug_redacts_every_secret**: `AppServerConfig` Debug output (plain and pretty) contains no database URL, JWT secret, Resend API key or AWS key, while ordinary settings stay visible
- **debug_shows_whether_optional_secrets_are_set**: an unset optional secret shows as `None`, a set one as `Some("<redacted>")`

#### Encrypted DEK Application (`rust/api_server/src/core/encrypted_dek/application.rs`)
- **create_refuses_when_a_key_exists_and_keeps_it**: create on an account that already has that key type is Conflict and the stored key is unchanged
- **create_is_per_user_and_key_type**: create succeeds for another key type or another user
- **store_still_replaces**: the older store keeps replacing an existing key

#### Backup Config API Application (`rust/api_server/src/core/backup_config/application.rs`)
- **test_create_config_under_limit**: user can create a config below the `max_backup_configs` capability
- **test_create_config_at_limit_is_limit_reached**: at the limit the repo refuses and the call returns `LimitReached(max_backup_configs)` with the allowed value
- **test_create_config_unlimited**: no limit is passed to the repo when the capability is unlimited

#### Local Device API Application (`rust/api_server/src/core/local_device/application.rs`)
- **test_create_device_under_limit**: user can create a device below the `max_devices` capability
- **test_create_device_at_limit_is_limit_reached**: at the limit the call returns `LimitReached(max_devices)`
- **test_create_device_unlimited_passes_no_limit**: unlimited capabilities pass no limit to the repo
- **test_get_or_create_existing_device_bypasses_limit**: idempotent device lookup does not consume another device slot
- **test_get_or_create_new_device_under_limit**: get-or-create can create a new device below limit
- **test_get_or_create_new_device_at_limit_is_limit_reached**: get-or-create refuses a new device at the limit with `LimitReached(max_devices)`
- **test_get_or_create_unlimited**: unlimited capabilities allow additional devices
- **test_get_or_create_returns_retired_device_unchanged**: a retired machine gets its device back with the retirement fields, so the app can switch to restore-only
- **test_replace_succeeds_at_device_limit**: replacing works even when the device limit is reached
- **test_replace_passes_cooldown_window_from_capability**: the repo gets the `replace_cooldown_days` window
- **test_replace_unlimited_has_no_cooldown**: no cooldown when the capability is unset
- **test_replace_cooldown_is_independent_of_device_limit**: the cooldown applies even without a device limit
- **test_replace_inside_cooldown_is_limit_reached_with_next_date**: a replace inside the cooldown is `LimitReached(replace_cooldown)` naming the date it is allowed again
- **test_replace_device_of_another_user_is_not_found**: another user's device is NotFound
- **test_replace_without_physical_device_id_is_rejected_before_repo**: an empty machine id is a validation error and never reaches the repo

#### Backup Job Repository (`rust/api_server/src/infra/psql/pg_backup_job_repo.rs`)
- **require_owned_device_ok_for_own_device**: cleanup goes ahead for a device the user owns
- **require_owned_device_not_found_otherwise**: a device that doesn't exist or belongs to another user is NotFound

#### Local Device Repository (`rust/api_server/src/infra/psql/pg_local_device_repo.rs`)
- **missing_device_is_not_found**: a by-machine-id lookup with no row is NotFound (HTTP 404), not a database error
- **existing_device_is_returned**: a found row maps to the device response field by field

#### Row Checks (`rust/api_server/src/infra/psql/mod.rs`, used by the PostgreSQL repositories)
- **require_affected_ok_when_a_row_matched**: a write that matched a row succeeds
- **require_affected_not_found_when_nothing_matched**: a write that matched nothing (unknown id, or another user's job) is NotFound, never a silent success
- **require_row_returns_the_row_when_present**: a lookup that found its row hands it back unchanged
- **require_row_not_found_when_absent**: a lookup that found nothing (unknown id, or another user's id) is NotFound naming the resource, never a database error (500)

#### User Application (`rust/api_server/src/core/user/application.rs`)
- **get_me_returns_the_existing_user**: an existing user gets their profile
- **get_me_for_a_deleted_user_is_an_authentication_error**: a token for an account that no longer exists is an authentication failure (401), not NotFound or 500
- **get_me_passes_other_errors_through**: other failures are returned unchanged, never turned into 401
- **require_super_admin_allows_a_super_admin**: a `SUPER_ADMIN` user passes the admin check
- **require_super_admin_forbids_a_regular_user**: a regular signed-in user is Forbidden (403)
- **require_super_admin_for_a_deleted_user_is_an_authentication_error**: a token for an account that no longer exists is 401, as in `get_me`
- **require_super_admin_passes_lookup_errors_through**: if the role cannot be read the error is returned and the call is not allowed

#### Route Access (`rust/api_server/src/web/routes/mod.rs`, real router, unreachable database, fake role lookup)
- **admin_routes_without_token_are_unauthorized**: every admin-only route (blog writes, `/api/blog/slug/{slug}`, `/api/blog/all`, media upload, email templates, policy management including `GET /api/policy/version/{id}`, `/api/user/create`, `/api/user/list`) answers 401 without a token
- **non_admin_is_forbidden_on_admin_routes**: a regular signed-in user gets 403 on every admin-only route
- **admin_is_allowed_on_admin_routes**: a super admin gets past authentication and the role check on every admin-only route (and the route exists with that method)
- **public_routes_need_no_token**: published blog list and post, public policy page, media files and `/health` need no token
- **regular_user_routes_stay_open_to_regular_users**: `/api/user/me`, the policy pending/accept/skip routes and dashboard stats still work for a regular user and still need a token

#### Policy Repository (`rust/api_server/src/infra/psql/pg_policy_repo.rs`)
- **skip_blocked_when_max_skips_zero**: cannot skip when max_skips is 0
- **skip_blocked_when_exhausted**: skip blocked after exhausting skip budget
- **skip_allowed_when_remaining**: skip succeeds while budget remains

#### Policy Application (`rust/api_server/src/core/policy/application.rs`)
- **test_create_policy_success / failure**: policy creation happy/sad path
- **test_update_policy_success / failure**: policy update happy/sad path
- **test_list_policies_success / failure**: list all policies
- **test_create_version_success / failure**: policy version creation
- **test_update_version_success / failure**: policy version update
- **test_publish_version_success / failure**: publish makes version active
- **test_list_versions_success / failure**: list policy versions
- **test_get_version_success / failure**: fetch specific version
- **test_get_pending_policies_success / failure**: get user's pending policy list
- **test_accept_policy_success / failure**: record user acceptance
- **test_skip_policy_success / failure**: record skip with budget check

#### API Server Config (`rust/api_server/src/config.rs`)
- **test_defaults_are_applied**: default config values correct when env vars absent
- **test_email_provider_defaults_to_log**: email provider defaults to `log`, no Resend key, and `EMAIL_LOG_BODY` absent (body logging off)
- **limits_default_to_unlimited**: without `LIMITS_MODE` every account is unlimited
- **fixed_mode_uses_limit_settings / fixed_mode_without_limits_is_unlimited**: `LIMITS_MODE=fixed` uses the `LIMIT_*` values; unset values mean no limit
- **unknown_limits_mode_is_rejected / limits_without_fixed_mode_are_rejected**: an unknown mode, or `LIMIT_*` without fixed mode, stops start-up

#### Log Email Adapter (`rust/api_server/src/infra/ses/mod.rs`, `EMAIL_PROVIDER=log`)
- **body_logging_is_off_by_default**: unset, empty or blank `EMAIL_LOG_BODY` means bodies are not logged
- **explicit_on_values_enable_body_logging**: `1`, `true`, `yes`, `on` (any case, trimmed) turn body logging on
- **unrecognised_values_mean_off**: `false`, `0`, typos like `ture` and anything else leave it off
- **default_adapter_logs_no_body_and_no_address**: with the setting off only the redacted subject and body length are logged; the recipient address appears nowhere
- **opted_in_adapter_logs_redacted_body_with_working_link**: with the setting on the body is logged with the reset link intact and the recipient removed in plain, other-case and URL-encoded (`%40`, `%2B`/`%2b`) forms
- **html_escaped_address_is_redacted**: the Tera-escaped form of an address (`&#x27;`, `&#x2F;`) is redacted too
- **empty_address_leaves_text_unchanged / redaction_keeps_non_ascii_text_intact**: edge cases of the redaction

#### Password Reset Application (`rust/api_server/src/core/password_reset/application.rs`)
- **default_template_renders_variables**: built-in default reset email (used when no `password_reset` template exists) renders `user_name` and `reset_link`
- **custom_template_renders_variables**: admin-authored templates render the same variables
- **invalid_template_is_an_error**: invalid Tera syntax returns an error instead of sending a broken email

#### Remote File Version API Application (`rust/api_server/src/core/remote_file_version/application.rs`)
- **test_list_all_versions_with_history_limit_passes_cutoff**: with `history_days` set, the version list gets the cutoff timestamp
- **test_list_all_versions_unlimited_passes_none**: no `history_days` means no cutoff
- **test_list_backed_up_files_applies_history_cutoff**: the backed-up files list applies the same cutoff (each file's newest version stays visible)
- **history_cutoff_follows_capability**: the cutoff is `now - history_days`, or none

#### Conflict Responses (`rust/api_server/src/web/web_app_error.rs`)
- **coded_conflict_maps_to_409_with_code_and_latest_version**: a coded conflict is HTTP 409 with the shared message, `code` and `latest_version`
- **coded_conflict_without_latest_version_omits_it**: `latest_version` is left out when unknown
- **plain_conflict_body_is_unchanged**: other conflicts keep the old body (no new fields)
- **not_found_maps_to_404_with_body**: NotFound is HTTP 404 with the `{"type":"NotFound","data":{"resource":...}}` body, which parses back into `ApiError::NotFound`

#### Capabilities (`rust/api_server/src/core/capabilities/application.rs`, `infra/capabilities/mod.rs`, `web/web_app_error.rs`)
- **get_capabilities_returns_provider_values**: the endpoint returns exactly what the provider resolved
- **limit_reached_carries_allowed_and_upgrade_url**: a refusal carries the limit, allowed value, message and the provider's upgrade URL
- **unlimited_resolves_unlimited / fixed_resolves_configured_values / configured_delegates**: each provider resolves the right capabilities
- **limit_reached_maps_to_409_with_body**: `LimitReached` is HTTP 409 with code `limit_reached` and the limit fields in the body

#### Recovery Export Page Limits (`rust/api_server/src/core/ports/recovery_export.rs`)
- **takes_everything_when_it_fits**: versions under both limits all go on the page
- **closes_at_the_version_limit**: a page holds at most 500 versions
- **closes_at_the_chunk_ref_limit_without_splitting**: the version that would pass 5000 chunk refs moves to the next page; the limit is inclusive
- **huge_version_gets_its_own_page**: a version over the chunk-ref limit is taken alone, never split or dropped
- **empty_versions_count_only_against_the_version_limit**: versions with no chunks only count toward the 500
- **zero_version_limit_selects_nothing**: a zero version limit selects no versions

#### Recovery Export Application (`rust/api_server/src/core/recovery_export/application.rs`)
- **exports_versions_with_inline_chunks**: versions come out with their chunks in index order and storage_meta parsed
- **forwards_user_storage_cursor_and_limits**: the caller's user id, storage, cursor and the 500 / 5000 limits reach the repository
- **storage_not_found_passes_through**: an unknown or foreign storage stays NotFound (404)
- **unreadable_storage_meta_is_counted_not_exported**: a version with a chunk whose storage_meta does not parse is skipped and counted, never exported with an empty key
- **incomplete_chunk_lists_are_counted_not_exported**: missing chunk rows or a gap in chunk indexes skip and count the version
- **negative_numbers_are_counted_not_exported**: negative sizes or versions skip and count the version
- **first_page_extras_and_stale_count_pass_through**: devices, configs and the stuck-uploading count appear in the page
- **next_cursor_is_the_last_selected_version_even_if_skipped**: paging moves past a skipped version
- **more_without_progress_is_an_error**: "more pages" with no version selected is an internal error, not an endless loop
- **settings_read_and_write_the_callers_flag**: get and update use the caller's own setting

#### Recovery Export Repository (`rust/api_server/src/infra/psql/pg_recovery_export_repo.rs`, ignored, run with `DATABASE_URL=<throwaway migrated db> cargo test -p api_server --lib pg_recovery_export_repo -- --ignored`)
- **foreign_or_unknown_storage_is_not_found_and_exports_are_isolated**: another user's storage and an unknown id are 404 "storage not found"; the owner gets only their own versions, config and device
- **status_filter_and_bin_state**: UploadCompleted, VerifiedOnRemoteStorage and Restored are `active`, MovedToBin is `bin`; Uploading, UploadFailed, VerifiedOnRemoteStorageFailed and Deleted are left out
- **pages_close_at_500_versions_and_extras_are_first_page_only**: 1203 versions page as 500 / 500 / 203, ascending, none lost or repeated; devices and configs only on page 1
- **pages_close_at_5000_chunk_refs_without_splitting_a_version**: 2500 + 2500 fill a page exactly; 2000 × 3 pages as 2 + 1; storage_meta comes back verbatim
- **huge_version_gets_a_page_of_its_own**: a 6000-chunk version sits alone between its neighbours with every chunk
- **unreadable_meta_and_stale_uploading_are_counted_not_exported**: an unreadable storage_meta and a 25-hour-old Uploading version are counted in skipped_versions; a 1-hour-old upload is not; later pages do not count the stale upload again
- **retired_devices_are_included**: a replaced device and its config are still listed with the new ones
- **settings_default_on_and_update_only_the_caller**: the setting defaults to on, turns off and on, does not touch other users, and is NotFound for an unknown account

### Tauri

#### Dropbox Connect (`rust/tauri/src/dropbox_auth.rs`, shared helpers `rust/tauri/src/oauth_flow.rs`, `commands.rs`)
- **authorization_url_contains_required_parameters**: the authorize URL asks for `token_access_type=offline`, PKCE S256, the scopes and the loopback redirect, and never a client secret
- **cancelled_consent_is_reported / missing_code_or_state_is_rejected / callback_with_error_is_denied / callback_without_code_or_state_is_rejected**: a refused consent or a callback without code or matching state ends the flow with a clear error
- **redirect_uri_validation / loopback_redirect_uri_validation**: the redirect must be http loopback with the expected path and a fixed port
- **token_and_account_responses_parse / error_messages_are_report_safe**: token and account responses parse; error text never carries tokens or raw bodies
- **pkce_challenge_matches_rfc_example / urlencode_roundtrip**: the PKCE challenge matches the RFC 7636 example; URL encoding round-trips
- **dropbox_reauth_rejects_different_account / dropbox_reauth_accepts_same_or_unknown_account**: Reconnect refuses a different Dropbox account

#### Recovery Notice Seen Flag (`rust/tauri/src/recovery_notice.rs`)
- **missing_flag_is_not_seen / corrupt_flag_counts_as_not_seen**: no file or an unreadable one means "not seen"
- **flag_is_per_account**: marking one account leaves another account on the same computer unseen
- **save_is_atomic_and_leaves_no_temp_file / stale_temp_file_is_ignored_and_replaced**: the flag is written through a temp file and rename; a leftover temp file neither counts as seen nor blocks the save
- **concurrent_saves_do_not_collide**: parallel saves for one account end with one valid file
- **via_accepts_the_ui_wire_names**: `"setup"` and `"notice"` from the UI parse

#### Recovery Export Wiring (`rust/tauri/src/recovery_export.rs`)
- **pickers_choose_the_right_storages**: after unlock only storages without a successful export are exported; after GC or on request every storage of the device is
- **queued_trigger_does_not_run_for_a_signed_out_account**: a trigger captured for account A does not start after B signs in or after sign-out, and the writer returns `AccountChanged` for every storage without writing a state file

#### Commands (`rust/tauri/src/commands.rs`)
- **auto_backup_starts_when_capabilities_allow_it**: unlock starts auto-backup when `scheduled_backups` is allowed
- **auto_backup_disabled_when_capabilities_forbid_it**: auto-backup is turned off when `scheduled_backups` is not allowed
- **plan_page_url_accepts_only_http_urls_from_the_server / plan_page_url_is_none_without_plan**: the Upgrade / Manage plan buttons open only http(s) URLs the server sent, and nothing without a plan block
- **plan_limits_returns_the_capabilities_from_one_port_call / plan_limits_leaves_a_running_scheduler_alone / plan_limits_command_has_no_scheduler_side_effect**: `get_plan_limits` returns the account's limits from one capabilities call (no plan display data) and, even when scheduled backups are not allowed, never stops the scheduler or touches the auto-backup setting (unlike `get_capabilities`)
- **plan_limits_errors_are_mapped_for_the_ui**: a `get_plan_limits` failure keeps the usual mapping (expired session is `unauthorized`, an unreachable server is flagged `network`)
- **scheduled_backups_refusal_is_plan_free_and_carries_server_url**: turning on auto-backup without the capability is `limit_reached` with a plan-free message and the server's upgrade URL
- **schedule_interval_refusal_enforces_minimum / schedule_interval_refusal_allows_any_interval_without_minimum**: turning on auto-backup with an interval shorter than `min_schedule_interval_secs` is `limit_reached(schedule_interval)`; no minimum allows any interval
- **settings_within_capabilities_raises_short_interval**: at app start a saved interval below the minimum is raised to the minimum before the scheduler starts
- **auto_backup_setting_kept_when_check_fails**: a failed capabilities check keeps the setting and does not start auto-backup
- **scheduler_gate_passes_for_unlocked_resolved_active_device**: auto-backup starts (after the capabilities check) only once the key is unlocked and the current device is resolved and active
- **scheduler_gate_refuses_while_device_step_pending**: straight after unlock, or while the desktop device step is pending, no device is known and the scheduler does not start (it used to be started from `unlock_encryption`)
- **scheduler_gate_refuses_restore_only_computer**: a replaced (restore-only) computer never starts the scheduler
- **scheduler_gate_refuses_when_not_unlocked / scheduler_gate_refuses_when_auto_backup_off**: no key or auto-backup off means no start, and capabilities are not checked
- **scheduler_gate_has_exactly_one_passing_combination**: exhaustive check over all inputs
- **device_steps_map_to_the_scheduler_gate**: only the `Proceed` device step can start auto-backup; `Retired` is restore-only; `RegisterNew`, `ChooseNewOrReplace` and `MustReplace` leave the device unresolved
- **confirm_without_pending_key_is_validation_error**: confirming with no pending recovery key is a validation error
- **confirm_with_wrong_key_is_validation_error**: a wrong retyped key is a validation error (nothing is stored)
- **confirm_with_right_key_returns_entry**: the right key returns the pending entry to store
- **recovery_store_mode_mapping**: UI Create/Replace map to core CreateOnly/Replace
- **forgetting_session_clears_caches_and_cancels_jobs**: Lock and Sign out cancel running backups and restores and clear the cached key, derived keys, device id and pending recovery key
- **second_restore_is_refused_while_one_runs**: starting a restore while one runs returns Conflict with a plain message and leaves the running restore alone
- **session_device_for_each_device_step**: `resolve_desktop_device` caches the device id for Proceed (backups allowed) and Retired (restore-only), and nothing for the steps that still need a choice
- **restore_only_refuses_backups_with_the_replaced_message**: in restore-only mode every backup path is refused with the "This computer was replaced" message

- **restart_after_install_only_where_the_updater_does_not_relaunch**: after an update is installed the app restarts itself on macOS and Linux; on Windows the installer relaunches it, so it does not

#### Desktop Log Settings (`rust/tauri/src/logging.rs`)
- **worst_case_log_disk_use_stays_under_30_mib**: the largest file size times (rotated files kept + the active file) stays under 30 MiB
- **rotation_keeps_history_and_is_not_keep_one / max_file_size_is_megabytes_not_the_plugin_default**: rotation keeps 5 older files instead of deleting the old log, and the file size is megabytes, not the plugin's 40 KB default
- **slow_command_threshold_is_strictly_above_one_second**: a command taking exactly 1000 ms is logged at DEBUG; only longer ones get the WARN `Slow command` line

#### Machine Id (`rust/tauri/src/machine_id.rs`)
- **unset_variable_is_no_override / blank_variable_is_no_override**: without `CLOUDLESS_E2E_MACHINE_ID`, or with a blank value, the real machine id is used
- **value_is_trimmed_and_used**: a set value is used without surrounding whitespace (the override itself applies only to builds with the `e2e` feature)
- **non_e2e_build_returns_the_real_machine_id**: in builds without the `e2e` feature `get()` returns exactly `machine_uid::get()`

#### Webview Capability (`rust/tauri/src/capabilities_lint.rs`)
- **default_capability_grants_only_what_the_webview_uses**: the capability for the `main` window grants exactly `core:default`, `opener:allow-open-url` and `opener:allow-default-urls`
- **ui_code_calls_no_plugin_commands**: `leptos_ui` and `shared_ui` invoke no `plugin:` commands
- **ui_code_binds_only_to_allowed_tauri_namespaces / tauri_namespaces_reads_binding_paths**: the UI binds only to `window.__TAURI__.core` and `.event`

#### Tauri Errors (`rust/tauri/src/error.rs`)
- **classic_codes_serialise_unchanged / new_kinds_are_internal_with_a_flag**: existing error codes are unchanged; user-facing and network errors are sent as `internal` with a flag so older UI builds still parse them
- **app_errors_map_to_network_or_internal / not_unlocked_is_user_facing**: core errors map to the right kind; "not unlocked" is shown as written
- **limit_reached_serialises_kind_and_optional_url / app_limit_reached_maps_to_tauri_limit_reached**: a limit refusal reaches the UI as code `limit_reached` with the limit, message and upgrade URL (only when sent)
- **permission_not_granted_is_user_facing_with_a_reason / other_variants_have_no_reason_key** (ONB-1): "permission not granted" is sent as `internal` + `user_facing` + `reason: "permission_not_granted"`, so an older UI shows the curated message as-is; no other error carries `reason`

#### OAuth Flow (`rust/tauri/src/oauth_flow.rs`)
- **accept_loop_times_out / accept_loop_stops_on_cancel / accept_loop_returns_the_connection**: the browser sign-in wait ends on timeout, on Cancel, or when the callback arrives
- **new_flow_replaces_and_cancels_the_old_one / cancel_stops_the_running_flow**: only one sign-in wait runs at a time

#### Command Argument Lint (`rust/tauri/src/command_args_lint.rs`)
- **all_commands_with_multi_word_args_use_snake_case**: every command with a multi-word argument has `rename_all = "snake_case"`
- **flags_multi_word_arg_without_rename / accepts_multi_word_arg_with_rename**: the scanner flags and accepts the right commands
- **ignores_single_word_and_injected_args**: single-word and Tauri-injected arguments need no rename
- **split_signature_respects_generics**: commas inside generic types do not split parameters

#### Google Drive OAuth (`rust/tauri/src/google_auth.rs`)
- **token_form_omits_secret_when_absent**: token exchange is PKCE-only when no client secret is configured
- **token_form_includes_secret_when_present**: configured client secret is sent (Google requires it for Desktop app clients)
- **drive_scope_present_is_not_missing**: sign-in with all requested scopes passes the Drive scope check
- **drive_scope_unticked_is_missing**: unticking the Drive box on Google's consent screen is detected and shown as a clear error
- **drive_scope_requires_exact_match**: a similar-looking scope does not count as `drive.file`
- **drive_scope_absent_field_is_not_missing**: a token response with no `scope` field is not blocked
- **drive_scope_only_openid_email_is_missing / drive_scope_among_others_is_not_missing / drive_scope_empty_is_missing** (ONB-1): only `openid email` or an empty list is refused; the Drive scope anywhere in the list passes
- **missing_drive_scope_is_permission_not_granted / present_or_absent_drive_scope_passes / not_granted_text_is_plain** (ONB-1): the unticked box becomes the typed "permission not granted" error with the retry text (no jargon) for both add and Reconnect

#### Microsoft OneDrive OAuth (`rust/tauri/src/onedrive_auth.rs`)
- **authorization_url_contains_required_parameters**: the consent URL uses the tenant, PKCE and the app-folder scope, with no client secret
- **callback_parser_rejects_state_mismatch / callback_parser_returns_authorization_code**: the state must match; a good redirect yields the code
- **callback_parser_reports_provider_denial**: `error=access_denied` (consent cancelled) stops the flow with a denial message
- **callback_parser_rejects_missing_code_or_state**: a redirect without a code, a state or any query is refused before a token request
- **callback_parser_decodes_authorization_code**: a percent-encoded code is decoded before the token exchange
- **loopback_redirect_uri_supports_explicit_port / loopback_redirect_uri_supports_ephemeral_port**: the redirect URI must be http loopback on the callback path; with no port an OS-assigned one is used
- **microsoft_userinfo_parses_oidc_claims**: the OIDC UserInfo `sub` and email are read
- **token_response_without_refresh_token_parses_as_none**: a token response without `refresh_token` parses to `None`, which the flow turns into a clear error

### Desktop UI (Leptos)

#### Recovery Without CloudLess (`components/recovery_export_copy.rs`, `recovery_export_widgets.rs`, `recovery_export_notice.rs`)
- **status_table / only_ready_claims_protection**: every status and `None` map to a badge, colour and key action; only `ready` is green or says the storage can be restored
- **update_button_enabled_only_when_on_and_idle / already_running_blocks_update**: "Update now" needs the setting on and nothing running; an `already_running` result keeps it disabled until a manual refresh
- **export_result_labels**: each `export_recovery_index_now` label has plain text; only `written` is a success; failures keep their message; unknown labels are not shown as OK
- **skipped_versions_wording / last_updated_prefix_for_never_and_some / storage_name_fallback**: warning only above 0 with singular/plural; "Never updated"; a storage is never shown by id
- **remove_confirm_copy / remove_result_copy**: the confirmation says only recovery files go, backups stay, recovery stops working, Drive/OneDrive may keep old versions, and (only while on) to turn it off first; results give counts and say backups were not touched
- **notice_visibility_rules**: shown only for an unlocked account that has not seen it, with the setting supported and on
- **copy_has_no_promises**: no "guarantee"/"unbreakable"/"cannot see", brand spelled CloudLess, the setup line is two sentences
- **switch_classes_differ_and_keep_focus_ring / via_wire_names_match_the_desktop_app**

#### Relative Time (`components/common.rs`)
- **relative_time_label_boundaries**: "just now", minutes, "1 hour ago", "yesterday", days, and no label from 7 days (absolute date instead)

#### Tauri Client Errors (`rust/leptos_ui/src/components/common.rs`)
- **conflict_code_parses_to_conflict_variant**: `{"code":"conflict"}` parses to `TauriClientError::Conflict`
- **conflict_user_message_is_the_server_message**: Conflict shows the server's message
- **existing_codes_still_parse**: the other error codes still parse
- **user_facing_flag_shows_message / network_flag_shows_connection_text / plain_internal_is_generic / unknown_code_is_rejected**: user-facing errors show their message, network errors the connection text, other internal errors a generic text
- **ui_message_joins_context_and_detail**: errors read "Couldn't X. reason"
- **limit_reached_parses_with_message_and_url / limit_reached_without_url_offers_no_link**: `limit_reached` shows the server's message and offers an upgrade link only when a URL came with it
- **permission_not_granted_reason_parses / unknown_or_missing_reason_stays_user_facing / reason_without_user_facing_is_internal** (ONB-1): `reason: "permission_not_granted"` with `user_facing` becomes `PermissionNotGranted` (message shown as-is); an unknown or missing reason stays a plain user-facing message; a reason without `user_facing` stays generic

#### Google Drive Consent (`rust/leptos_ui/src/components/storage/google_drive_consent.rs`, ONB-1)
- **consent_text_names_the_box_without_jargon / reconnect_text_differs_only_in_the_button_name**: the hint before Connect and Reconnect says to leave the Drive box ticked and why, keeps "only files it creates", has no "scope"/"drive.file", and is the same text in the wizard, Settings and Reconnect
- **permission_not_granted_becomes_the_retry_notice / other_errors_stay_red_alerts**: "permission not granted" shows the calm notice with "Try again"; every other error keeps the red alert with today's text
- **retry_keeps_the_same_storage_name**: "Try again" reuses the storage name of the failed attempt exactly

#### Plan Gates (`main_layout/settings_view.rs`, `plan_gate_tests`)
- **unknown_capabilities_never_block**: capabilities that failed to load never block a feature
- **config_limit_follows_max_backup_configs / unlimited_capabilities_always_allow**: Add folder is blocked only at `max_backup_configs`
- **limit_note_defaults_name_no_plan**: the default limit notes name no plan or price

#### Storage Errors and OAuth Wait (`storage/error_message.rs`, `storage/oauth_waiting.rs`, `setup/remote_storage_config.rs`)
- **known_failures_map_to_fixed_text / unknown_internal_error_hides_raw_text**: storage errors are explained in plain words, never raw
- **waiting_text_names_company_and_service / only_browser_providers_wait_for_oauth / connected_label_prefers_typed_name**: the sign-in wait names the provider; a connected storage shows its name

#### Recovery Key Flow (`rust/leptos_ui/src/components/recovery_key_flow.rs`)
- **ack_complete_requires_all_three**: confirm stays disabled until both acknowledgements are ticked and a key is typed
- **typed_key_present_ignores_whitespace_only**: whitespace alone does not count as a typed key

#### Setup Wizard and Unlock (`setup_wizard.rs`, `encryption_setup.rs`, `auth/unlock_form.rs`, `settings_view.rs`)
- **steps_and_indices_agree**: the wizard shows 5 steps with the recovery key straight after the encryption password
- **only_conflict_routes_to_unlock**: an "already set up" Conflict from encryption setup routes to unlock; other errors stay on the form
- **min_len_label_matches_shared_rule**: the length checklist label names the shared minimum
- **recovery_check_outcome_never_guesses**: after unlock, no key shows the create screen, a failed check shows Retry, never a guess
- **change_password_after_recovery_uses_shared_rule**: the post-recovery password form uses the 12-character rule
- **action_follows_status_and_never_guesses**: Settings offers Create or Replace from the recovery key status, and nothing while the check is pending or failed
- **back_only_from_storage_and_backup / back_hidden_after_folder_saved / step_position_text_is_one_based**: Back is offered only on Storage and Backup; the stepper reads "Step X of Y"
- **step_list_has_one_column_per_step / labels_wrap_and_connector_adds_no_width / step_state_follows_current_index** (VIS-1): the stepper is a grid with one column per step, so it never grows wider than its card; labels wrap instead of forcing width, connectors are absolutely positioned and add no width; each step is done, active or upcoming from the current index
- **missing_step_prompt_offers_a_button** (`setup/backup_config.rs`): a missing earlier step is offered as a button, not text
- **no_recovery_key_warning_wording** (`auth/unlock_form.rs`): users without a recovery key are told a forgotten password means losing access to backups

#### Policy Gates (`auth/policy_acceptance.rs`)
- **empty_list_proceeds_to_the_right_phase**: with nothing to accept, the login gate continues to the next phase
- **pending_policies_are_reviewed**: pending policies are shown; a failed load shows the error with Retry and never skips the gate

#### Load Errors (`state.rs`, `auth/unlock_form.rs`, `load_error_lint_tests.rs`)
- **failed_load_is_not_empty / ready_empty_list_is_empty / loading_is_neither_empty_nor_failed**: `LoadState` keeps "couldn't load" apart from "nothing here"
- **configs_load_error_names_reason_and_retry**: a failed config load after unlock names the reason and offers Retry
- **load_sites_surface_errors**: Files, Backups, Dashboard and Settings load sites have no `if let Ok(` and use `LoadState` or a load error
- **dashboard_status_and_stats_surface_errors**: the same for the protection status bar, stats row and quick actions

#### Dashboard Protection Status (`main_layout/dashboard.rs`)
- **no_config_on_this_device_is_not_set_up**: no folder on this device shows "not set up"
- **config_without_success_is_never_backed_up**: a folder with no successful backup is not shown as protected
- **failure_after_success_needs_attention**: a newer failure turns the bar amber with "Last successful backup"
- **completed_with_errors_needs_attention**: completed with errors needs attention
- **other_devices_jobs_are_ignored**: other devices' folders and jobs do not count
- **success_on_one_folder_does_not_hide_failure_on_another**: one healthy folder never hides another's failure
- **newer_success_is_healthy_and_running_wins**: a newer success is healthy; a running job shows as running

#### Live Backup Progress (`state.rs` `backup_progress_tests`, `main_layout/backup_progress_card.rs`, `main_layout/backup_view.rs`)
Each reducer test replays engine events and checks after every event that stored and the bar never go down and that the bar and saved stay within 0-100%.
- **multi_chunk_file_with_a_deduplicated_chunk**: stored grows by each chunk's stored size (0 for a reused chunk); processed follows the plain bytes
- **file_completing_smaller_than_its_in_flight_sum_does_not_drop**: a file whose final stored figure is below what its chunks reported keeps the higher figure
- **failed_file_keeps_stored_and_bar**: a failed file's stored bytes stay counted (as the server's job total does) and its size counts as processed; "1 of 2 files done, 1 failed"
- **file_restarted_into_a_new_version**: chunk 0 again starts the file's stored figure over without lowering the total
- **two_files_back_to_back / saved_never_goes_negative / config_loaded_resets_the_live_numbers**: totals carry across files; "Storage saved" uses completed files only and never goes below 0; a new run starts from zero
- **texts_while_totals_are_unknown / texts_with_known_totals / single_file_and_empty_files**: "Counting files...", "X of N files done" (singular for 1), "A of B processed" capped at the total, "C stored"
- **running_backup_label_variants**: `Backing up "Name" from the folder folder`, the name alone when it equals the folder, the folder alone, or "Backup in progress"
- **names_the_running_config / falls_back_when_the_config_is_not_loaded** (`backup_progress_card.rs`): the card names the config being backed up, or the generic line until the config list loads
- **running_row_shows_live_cells / running_row_of_another_backup_uses_server_numbers / finished_row_is_unchanged** (`backup_view.rs`): the running Reports row shows "done / total", the live stored figure and "Calculating..." then "In progress"; a running row of another backup uses the server's numbers; finished rows are as before
- **report_keeps_live_numbers_until_the_row_stops_running** (`backup_view.rs`): the report detail reads the live counters while its run goes on, and after the run ended while the report was open until the refetched row is no longer "running" (the row still has 0 files and 0 B until then); a stale running row the app did not see end, another folder's run and a finished row use the row's own numbers

#### Time Left on the Live Card (`backup_eta.rs`, `main_layout/backup_progress_card.rs`, POLISH-1)
Pure estimator fed with replayed samples (time in ms, bytes processed, files done); an exponential moving average of the byte rate with a 20 s time constant.
- **steady_rate_gives_a_steady_estimate**: a constant rate gives a stable "about N min left" and the right "X MB/s"
- **hidden_at_the_start_of_the_job / hidden_at_the_end_of_the_job**: nothing before 20 s and 5 files, nothing once all bytes are processed
- **big_file_in_the_middle_keeps_the_estimate / a_stall_grows_the_estimate_and_never_goes_wild**: one large file or a stall moves the estimate smoothly, never NaN, negative or Infinity, capped at "more than 24 hours left"
- **updates_at_most_every_five_seconds / a_new_run_starts_over / time_going_backwards_is_ignored**: throttled text, reset when bytes go down, no change on a clock step back
- **time_left_rounding / rate_label_formats**: under a minute, minutes, 15-minute steps from 1 to 3 hours, whole hours to 24, then "more than 24 hours"; binary units for the rate
- **eta_sample_counts_failed_files_as_done / eta_line_reads_as_a_sentence** (`backup_progress_card.rs`): failed files count as done; "About 3 min left · 1.2 MB/s"

#### Report File Table Sorting (`main_layout/report_file_sort.rs`, POLISH-1)
- **natural_order_with_mixed_case_and_numbers / name_sort_uses_the_basename_then_the_path**: "file2" before "file10", case-insensitive, then the path breaks ties
- **sizes_sort_numerically / status_order_puts_failures_first / ties_are_stable**: sizes by value; failed, in progress, skipped, completed; equal keys keep their order
- **activity_order_shows_in_progress_then_newest / default_order_and_header_toggles / aria_sort_and_arrow**: a running report defaults to activity order, a finished one to name; a second click flips the direction, names and status start ascending and sizes descending; `aria-sort` and ▲/▼ follow the order

#### Resumed and Stopped Runs (`main_layout/report_history.rs`, `sqlite_local_index.rs`, `backup/browse.rs`, HIST-1)
- **protected_label_hides_zero_and_unknown**: "N files protected" only for a known count above 0
- **resumed_run_names_the_skipped_files / resumed_run_singular_forms / first_run_has_no_sentence / zero_file_run_says_nothing_changed**: the newest finished run of a folder that handled fewer files than are protected says how many were unchanged
- **unknown_protected_count_has_no_sentence / inconsistent_count_has_no_sentence / older_run_has_no_sentence / running_and_failed_runs_have_no_sentence / newest_job_is_per_config_and_unknown_off_page**: no sentence when the numbers can't support it
- **cancelled_run_says_where_it_stopped**: "Stopped after N files. The next run continues with the rest." or "Stopped before any file was backed up. The next run starts again."
- **count_backed_up_counts_only_backed_up_rows_of_the_config / test_count_protected_files_reads_local_index**: the count comes from the local index rows of that folder only

#### Dashboard After a Cancel (`main_layout/dashboard.rs`, REP-2)
- **sole_failed_latest_job_only_for_a_single_failure**: the cancel check applies only when exactly one folder's latest job failed, nothing runs and no latest job completed with errors
- **attention_headline_after_a_cancel**: a known cancel gives the neutral "Your last backup was cancelled. Run it again to finish the rest."; a real failure, or a lookup still pending, keeps "Your latest backup failed"

#### Backup Outcome Panel (`main_layout/backup_outcome_panel.rs`)
- **completed_with_errors_is_visible_and_amber**: "Completed with errors" stays on screen in amber with the failed count
- **cleanup_after_completion_keeps_outcome**: the cleanup event does not hide the outcome
- **failure_is_red_and_flags_expired_login**: a failure is red; an expired storage login offers "Reconnect storage"
- **running_up_to_date_and_hidden**: running and up-to-date states, and counters reset on a new run

#### Cleanup Policy Settings (`main_layout/settings_view.rs`)
- **parse_cleanup_days_rejects_bad_input**: blank, text, 0 and values over 3650 are inline errors, never a silent 30
- **confirmation_only_when_files_go_sooner**: turning cleanup on or lowering the days asks for confirmation; turning it off or raising it does not
- **confirm_body_names_folder_and_days**: the confirmation names the folder and the delay
- **stored_zero_label_asks_for_update**: a stored 0 reads "Minimum is 1 day; please update"

#### Interrupted Restore Banner (`rust/leptos_ui/src/components/main_layout/interrupted_restore_banner.rs`)
- **message_lists_files_and_size**: the banner names the number of pending files (plural) and their formatted size
- **message_uses_singular_for_one_file**: one pending file reads "1 file", not "1 files"
- **ended_resumable_only_for_cancelled_or_interrupted_and_not_running**: the banner offers Resume and View report only for a cancelled or interrupted restore that is not running
- **discard_message_names_pending_files_and_what_is_kept / discard_message_uses_singular_for_one_file**: the Discard confirmation names the pending files and says restored files are kept

#### Restore Defaults and Outcome (`main_layout/restore_modal.rs`, `main_layout/files_view.rs`, `state.rs`)
- **current_device_defaults_to_original_location_and_keep_both / other_device_defaults_to_downloads_and_keep_both / default_policy_is_never_overwrite**: restores default to Keep both, never Overwrite
- **restore_outcomes_follow_engine_events**: the restore outcome is a typed value from engine events, not parsed from the phase text
- **restore_label_running_shows_phase_and_counts / restore_label_succeeded_reports_total / restore_label_cancelled_says_resumable / restore_label_interrupted_and_failed_show_reason / restore_label_idle_is_none**: the Files restore status line for each outcome
- **restore_card_follows_outcome / phase_text_is_ignored** (`dashboard.rs`): the dashboard restore card follows the typed outcome

#### Plan Limits Cache (`components/plan_limits.rs`)
- **limits_are_loaded_once_per_account**: limits are loaded once per account and app session (not again when cached or in flight; another account loads its own)
- **limits_are_read_without_the_scheduler_side_effect**: the UI reads limits only through `get_plan_limits`, never `get_capabilities`, and the files view shows the history note through this hook
- **history_note_comes_from_the_read_only_plan_limits** (`mobile/screens/versions.rs`): the phone versions sheet shows the same note, read through `use_history_days()`, and never invokes `get_capabilities`

#### Files Bulk Bin (`main_layout/files_view.rs`)
- **bulk_bin_confirm_message_names_count_and_recovery**: the Move to Bin confirmation names the count and says files can be restored from the Bin
- **bulk_result_all_moved_reports_count / bulk_result_partial_reports_moved_of_total_and_failed / bulk_result_none_moved_reports_all_failed / bulk_result_clamps_moved_to_total**: the result names how many moved and how many failed
- **bin_confirm_message_names_version_and_days / bin_retention_note_states_days**: the single-version Bin confirmation and the Bin view state the retention days
- **footer_in_empty_bin_shows_nothing / footer_in_bin_shows_bin_count / footer_in_list_and_folder_shows_list_count**: the Files footer shows the Bin's own count ("N files in the Bin") in the Bin view and nothing when the Bin is empty, never the main list's count; List and Folder views keep the list's count
- **checkbox_label_names_the_item**: file and folder checkboxes are named "Select <name>"
- **expand_in_animation_never_hides_the_row**: the `expandIn` keyframes in `tailwind.config.js` only scale, never touch opacity, so an expanded version row is visible even while WebKit pauses animations in a hidden or covered window

#### Restore Counts and Gate (`state.rs`, `main_layout/files_view.rs`, `main_layout/restore_modal.rs`)
- **skipped_files_are_not_counted_as_restored / restore_label_reports_skipped_separately**: skipped files are shown apart from restored files
- **restore_cannot_start_while_one_is_running**: the restore dialog can't start a restore while one runs

#### Security Summary (`main_layout/security_summary.rs`)
- **missing_recovery_key_says_not_created / recovery_row_reflects_the_check**: the recovery key row says Saved, Not created (with a warning) or Couldn't check
- **device_row_shows_locked_or_unlocked / key_storage_row_is_accurate**: the lock row follows the real state; the key row says the server stores the key only in encrypted form

#### Settings and Navigation (`main_layout/settings_view.rs`, `main_layout/sidebar.rs`)
- **reauth_command_matches_provider** (`settings_view.rs`): the reconnect card calls `reauth_google_drive_storage`, `reauth_onedrive_storage` or `reauth_dropbox_storage` by storage type, and none for S3, SFTP or local
- **only_browser_providers_wait_for_oauth** (`setup/remote_storage_config.rs`): Dropbox waits for the browser sign-in like Google Drive and OneDrive, and is listed as "Dropbox (preview)"
- **lowering_retention_warns / gc_confirm_names_days_and_permanence / retention_options_match_server_bounds**: lowering retention warns; the cleanup confirmation names the days and says deletion is permanent
- **tab_ids_are_derived_from_the_tab_key**: each Settings tab and the panel are linked by id
- **exactly_one_nav_item_is_current**: one sidebar item is current; Backup reports count as Backup

#### Cancel Backup and Session (`state.rs`, `main_layout/backup_outcome_panel.rs`, `main_layout/sidebar.rs`)
- **cancelled_backup_has_cancelled_outcome / cancelled_backup_is_not_shown_as_failure**: a cancelled backup is shown as cancelled, not failed
- **signed_out_session_keeps_device_fields**: signing out clears the account but keeps this device's fields
- **push_toast_assigns_unique_ids**: each toast gets its own id
- **running_backup_or_restore_is_shown_first / restore_outcome_drives_action_needed / signed_out_and_failed_backup**: the sidebar status follows running jobs and outcomes

#### Auth and Setup (`auth/email_verification.rs`, `auth/forgot_password_form.rs`, `setup/encryption_setup.rs`)
- **verified_and_signed_in_continues / verified_but_sign_in_failed_goes_to_login_with_notice**: a verified email whose automatic sign-in fails goes to Login with a notice, not a dead end
- **accepted_request_shows_neutral_success / failed_request_shows_error**: forgot password shows the neutral message on success and an error when the request fails (the server answers the same for every email, so this reveals nothing)
- **character_classes_are_only_recommended**: character classes are listed as "Recommended", never required

#### Storage Probe and SFTP (`storage/connection_probe.rs`, `storage/sftp_storage_form.rs`)
- **step_labels_and_tones / delete_warning_mentions_clean_up**: write, read and delete steps are shown with their result; a failed delete warns that a test file may need cleaning up
- **known_errors_are_mapped / unknown_error_uses_fallback_not_raw_text**: SFTP errors are explained in plain words

#### S3 Reconnect Form (`storage/s3_reconnect_form.rs`)
- **submit_requires_both_keys_and_idle**: "Test and save" needs both keys and no request in flight
- **outcome_text_matches_saved_flag**: saved keys read as success; a failed test says nothing was changed

#### Dashboard Paging (`main_layout/dashboard.rs`)
- **resolved_within_first_page_is_healthy / folder_needing_second_page_is_resolved_after_it**: older pages are loaded until every active folder is resolved
- **unresolved_after_bound_is_unknown / complete_history_without_job_is_never_backed_up**: still unresolved after the page bound shows Unknown, never a guess
- **not_set_up_ignores_history_completeness / cancelled_jobs_do_not_resolve_and_only_active_device_configs_count**: edge cases

#### UX Lints (`rust/leptos_ui/src/ux_lint_tests.rs`)
- **fixed_inset_0_only_in_dialog**: overlays are only built by shared `Modal`
- **no_discarded_invoke_results / no_empty_err_arms / no_dropped_invoke_errors_in_match_or_if_let**: Tauri command errors are never dropped silently
- **no_clickable_tr_or_h4**: clickable rows and headings use buttons
- **no_raw_error_text_in_ui / raw_error_matcher**: error signals never get raw `e.to_string()` or `format!("{}", e)` text
- **every_input_has_a_label / input_label_matcher**: every visible input has an `aria-label`, an `id` used by a `for`, or a wrapping label
- **no_faint_focus_ring**: inputs use the visible focus ring
- **no_unwrap_in_auth_forms**: auth forms have no `unwrap()`
- **no_raw_palette_classes / error_box_class_only_in_display**: colours come from theme tokens; error boxes use the shared alert
- **no_unwrap_or_expect_outside_use_context / disallowed_panics_allows_only_use_context**: leptos_ui production code has no `.unwrap()` or `.expect(` except on `use_context::<T>()`
- **brand_is_spelled_cloudless_with_capital_l / wrong_brand_case_finds_only_the_word**: leptos_ui, shared_ui and the Tauri commands spell the brand "CloudLess"
- **scanner_finds_both_crates / strip_comments_keeps_strings_and_lines / blank_test_modules_only_blanks_test_mods / palette_matcher_follows_the_regex / clickable_tag_matcher / invoke_matchers**: the scanner itself

#### Add Folder Navigation and Report Errors (`state.rs`, `components/common.rs`, `main_layout/backup_view.rs`)
- **add_folder_nav_selects_backups_tab_and_requests_the_wizard / go_to_add_folder_without_context_still_opens_settings**: every "Add folder to protect" button lands on Settings > Backups with the wizard requested; without the context it still opens Settings
- **file_count_hidden_until_the_total_is_known**: the restore panel shows no "0 of 0 files" before the total is known
- **compact_label_is_short_in_both_clock_styles**: job tables show a short date in 12- and 24-hour styles
- **report_error_summary_is_plain_and_matches_status**: job reports lead with a plain sentence for the status; the raw message is under Technical details

#### Replace a Computer (`components/device_card.rs`, `setup/device_registration.rs`, `main_layout/backup_view.rs`, `main_layout/main_layout.rs`, `state.rs`)
- **device_name_falls_back_to_platform**: a device without a name shows "Unnamed {platform} computer"
- **replaced_and_last_backup_texts**: device cards show "Replaced on {date}" and "Last backup {date}" or "No backups yet"
- **folder_labels_name_the_other_computer**: Files labels a replaced computer's folder "{name} (replaced)"; this computer's and unknown devices' folders get no label
- **replace_confirmation_texts**: the dialog asks "Replace {old} with this computer?" and says the old folders are paused, backups kept and one replacement per 30 days on capped plans
- **retired_headline_variants**: the replaced-computer screen names the replacement and date when known
- **folder_device_is_found_by_id**: a folder's device is looked up by its device id
- **files_view_keeps_replaced_computers_paused_folders**: Files still lists a replaced computer's paused folders (and all folders when the device list failed to load) so they stay restorable
- **replace_step_intro_matches_the_choice**: with room on the plan the step offers a new computer; at the limit it only offers replacing
- **take_back_note_says_folders_stay_paused**: "Make this my computer again" warns that the folders stay paused
- **backup_card_action_for_each_case**: Settings › Backups offers "Run Now" only on this computer with the folder on and the computer not replaced; a replaced computer's folder says "Computer replaced — restore only"
- **restore_only_hint_points_at_devices**: the restore-only banner points at Settings › Storage › Devices
- **use_device_sets_device_and_restore_only_and_closes_step / signed_out_session_keeps_device_fields**: choosing a device sets the session's device and restore-only flag and closes the device step; Sign out clears restore-only and the step

#### Signup Name Error (`rust/shared_ui/src/forms.rs`)
- **name_error_only_after_the_field_is_touched**: "Name is required" appears only after the name field was touched

#### Policy Markdown Renderer (`rust/leptos_ui/src/markdown.rs`)
- **renders_headings_paragraphs_and_lists**: policy markdown renders headings, paragraphs (soft-wrapped lines joined) and lists
- **raw_html_is_escaped_not_rendered**: raw HTML such as `<script>` or `<img onerror>` is shown as text, never rendered
- **web_links_open_externally**: http(s) links keep an escaped href and open outside the app window (`target="_blank"`, `rel="noopener noreferrer"`)
- **mailto_links_are_allowed**: `mailto:` links are kept
- **unsafe_and_relative_links_lose_their_href**: `javascript:`, `data:` and relative links are rendered without an href
- **link_href_cannot_break_out_of_attribute**: quotes in a link target cannot inject attributes
- **images_keep_only_alt_text**: images are not loaded; only their alt text is shown

### API Types

#### Dropbox Storage Type (`rust/api_types/src/remote_storage.rs`)
- **dropbox_storage_type_display_parse_and_db_string / dropbox_storage_config_json_round_trip**: the `Dropbox` type and config round-trip through strings and JSON
- **dropbox_credentials_debug_redacts_refresh_token**: `Debug` output never shows the refresh token

#### Base64 Bytes Helper (`rust/api_types/src/base64_bytes.rs`)
- **writes_standard_padded_base64_and_reads_it_back**: bytes become standard-alphabet, padded base64 and read back unchanged; empty bytes are ""
- **rejects_invalid_base64_with_a_clear_error**: bad characters, the URL-safe alphabet and wrong padding are refused with a clear message that does not echo the input
- **rejects_a_number_array**: the old JSON number-array shape is refused

#### Recovery Export Types (`rust/api_types/src/recovery_export.rs`)
- **page_request_cursor_is_optional**: a first-page request needs no cursor
- **version_state_is_lowercase**: version state is `active` / `bin` on the wire
- **page_response_round_trips**: a full page survives JSON serialisation unchanged
- **byte_fields_are_base64_strings_not_number_arrays**: hashes, nonces, encrypted names and source folders are standard padded base64 strings; the page JSON has no number arrays
- **invalid_base64_in_a_page_is_refused**: a byte field with invalid base64, or still a number array, fails to parse with the shared helper's error
- **last_page_has_no_next_cursor**: the last page omits `next_cursor`
- **settings_shape**: the settings request and response are `{"enabled": bool}`
- **status_types_round_trip**: the desktop status types use snake_case statuses and keep every field through JSON

#### Encryption Password Rule (`rust/api_types/src/encryption.rs`)
- **empty_password_is_rejected / eleven_chars_is_rejected / twelve_chars_is_accepted**: 12-character minimum
- **counts_characters_not_bytes / twelve_emoji_is_accepted**: characters are counted, not bytes
- **surrounding_spaces_count**: spaces are not trimmed
- **error_message_names_the_minimum**: the message names the minimum
- **recovery_key_mode_serialises_as_snake_case**: recovery key mode JSON is `create` / `replace`

#### File Filter (`rust/api_types/src/file_filter.rs`)
- **hides_macos_artifacts**: .DS_Store, .localized, etc. filtered
- **hides_windows_artifacts**: Thumbs.db, desktop.ini, etc. filtered
- **hides_vcs_directories**: .git, .svn, .hg filtered
- **hides_build_and_tool_directories**: node_modules, target, .cache, etc. filtered
- **hides_compiled_bytecode_extensions**: .pyc, .class, etc. filtered
- **allows_user_files**: user documents pass the filter
- **case_insensitive**: filter is case-insensitive for extensions
- **handles_backslash_paths**: Windows-style paths handled
- **file_type_group_documents**: documents group returns correct extensions
- **file_type_group_images**: images group correct
- **file_type_group_videos**: videos group correct
- **file_type_group_audio**: audio group correct
- **file_type_group_archives**: archives group correct
- **file_type_group_unknown_returns_all**: unknown group returns all files
- **file_type_group_uses_last_extension**: double extensions resolved correctly

#### Capabilities and Limit Errors (`rust/api_types/src/capabilities.rs`, `error.rs`)
- **unlimited_has_no_caps / allows_another_respects_caps**: `None` means no limit; the device and folder checks follow the caps
- **optional_fields_default_when_missing / response_without_plan_parses / upgrade_url_reads_plan_block**: the wire format tolerates missing optional fields and a missing plan block
- **limit_kind_wire_names / default_messages_are_plan_free**: snake_case limit names (unknown names parse as `Unknown`); default messages name no plan or price
- **limit_reached_wire_shape / limit_reached_parses_with_only_limit / limit_reached_display_prefers_server_message**: the `limit_reached` error body round-trips and shows the server's message
- **schedule_interval_without_minimum_allows_anything / schedule_interval_respects_weekly_minimum / clamped_interval_is_always_allowed**: `allows_schedule_interval_minutes` and `clamp_schedule_interval_minutes` follow `min_schedule_interval_secs`

#### Conflict Error Body (`rust/api_types/src/error.rs`)
- **conflict_messages_are_unchanged**: the shared conflict messages keep their exact text
- **conflict_without_extras_keeps_the_old_wire_shape**: a conflict without `code`/`latest_version` serialises exactly as before
- **conflict_with_code_and_latest_version_wire_shape**: the new fields' wire names and values
- **conflict_from_an_old_server_parses_without_extras**: a body from an older server parses with both fields empty
- **conflict_from_a_new_server_parses_in_an_old_client**: a body with the new fields parses in the previous `ApiError` shape
- **unknown_conflict_code_parses_as_unknown**: a code this client does not know parses as `Unknown`

#### Backup Cleanup Days (`rust/api_types/src/backup_config.rs`)
- **validate_cleanup_days_accepts_bounds_and_rejects_outside**: 1 and 3650 pass; 0 and 3651 fail
- **cleanup_days_error_message_is_user_facing**: the error reads "Delete-after days must be between 1 and 3650"
- **cleanup_type_validate_only_checks_days_when_enabled**: NoCleanup always passes

#### Local Device Types (`rust/api_types/src/local_device.rs`, `security_event.rs`)
- **device_json_from_older_server_defaults_retirement_fields_to_none**: a device from an older server parses with no retirement fields
- **get_or_create_json_from_older_server_parses**: an older get-or-create response still parses
- **replace_request_round_trips**: the replace request serializes and parses back unchanged
- **device_step_round_trips_with_type_tag**: every `DeviceStep` variant serializes with its `type` tag and parses back unchanged (Tauri → UI)
- **event_type_strings_round_trip** (`security_event.rs`): every security event type, including `replace_device`, round-trips through its string

#### Restorable Versions (`rust/api_types/src/remote_file_version.rs`)
- **newest_first_input_returns_highest_version**: the latest version is picked by number, not list order
- **incomplete_newer_version_is_skipped**: a newer version still uploading is skipped for an older complete one
- **uploading_only_returns_none**: no complete version means nothing to restore
- **restorable_statuses**: only uploaded, verified and restored versions can be restored

#### Backup Job Status (`rust/api_types/src/backup_job.rs`)
- **job_status_display_labels**: raw backend tokens map to display-friendly labels
- **file_status_display_labels**: raw file status tokens map to display-friendly labels
- **file_status_skipped_has_a_label**: a skipped restore file reads "Skipped"
- **version_status_labels_are_plain_text** (`remote_file_version.rs`): version statuses have plain labels
- **abandon_stale_request_requires_device_id**: the per-device cleanup request cannot be sent or parsed without a device id
- **abandon_stale_for_device_path_differs_from_the_old_path**: the per-device cleanup has its own path, so an old server answers 404 instead of failing every device's jobs

### Shared UI

#### Token Contrast (`rust/shared_ui/src/token_contrast_tests.rs`)
- **text_tokens_meet_wcag_aa**: text colour tokens meet WCAG AA on their backgrounds in both themes
- **light_theme_uses_d11_values / known_exceptions_are_still_needed**: the light theme values, and listed exceptions are still needed
- **contrast_formula_reference_points / parse_and_composite_colours**: the contrast maths

#### Forms and Toasts (`rust/shared_ui/src/forms.rs`, `rust/shared_ui/src/display.rs`)
- **aria_invalid_only_when_invalid / aria_describedby_only_when_invalid / signup_error_ids_are_distinct**: fields point at their error only when invalid
- **password_toggle_label_names_the_next_action**: the show/hide password button is named by what it will do
- **toast_roles_follow_tone**: error toasts are alerts, others are status
- **progress_value_is_clamped**: `ProgressBar` values are kept within 0-100 (NaN is 0)
- **reset_scope_note_wording**: the password reset form says what a reset does and doesn't recover
- **input_focus_ring_is_visible** (`styles.rs`): `INPUT_CLASS` uses the visible focus ring
- **toast_action_equality_and_run**: a toast's Undo action runs its callback

#### Version History Note (`rust/shared_ui/src/history_note.rs`)
- **no_note_when_history_is_unlimited**: no `history_days` limit means no note
- **note_names_the_days_and_says_older_versions_are_kept / one_day_is_singular**: "Your plan shows the last 7 days of versions. Older versions are kept." and "the last 1 day"
- **zero_days_says_only_the_newest_version_is_shown**: a 0-day limit says only each file's newest version is shown
- **note_has_no_upgrade_or_purchase_wording**: for any limit the note contains none of upgrade, plan page, buy, purchase, price, subscribe

#### Dialog (`rust/shared_ui/src/dialog.rs`)
- **tab_on_last_wraps_to_first / shift_tab_on_first_wraps_to_last**: Tab stays inside an open dialog
- **middle_elements_use_browser_default / single_element_keeps_focus / no_focusable_elements**: focus-trap edge cases
- **focus_outside_is_pulled_in**: focus outside the dialog is moved into it
- **focusable_selector_covers_dialog_controls**: the focus selector includes enabled buttons, inputs and textareas, links and tabbable elements
- **title_ids_are_unique**: each dialog gets its own `aria-labelledby` id
- **modal_backdrop_is_rendered_through_a_portal**: `Modal` mounts its backdrop through `<Portal>` (on `<body>`), so a `.glass` or transformed ancestor cannot trap the fixed overlay
- **backdrop_class_covers_the_window**: the backdrop is `fixed inset-0` above the page

#### E2E helper unit tests (`e2e/helpers/window-fit.test.ts`, `npm run test:unit`)
Fake windows for the layout check's window sizing (`fitViewport`); no app or browser needed.
- **a normal desktop window reaches both sizes exactly / already at the target**: one request per size, none when already there
- **macOS-like small screen**: a screen that caps the window at 1280x645 is tested at 1280x645 and flagged; 960x600 is still reached exactly
- **Linux/Xvfb: a 0x0 window rect never produces a negative request / unknown rect with window chrome**: the WebDriver's 0x0 rect falls back to the viewport, then the previous request
- **2x display / a nonsense devicePixelRatio is read as 1**: requests are physical pixels
- **a window manager that rounds sizes**: corrected by a follow-up request, or accepted just below the target
- **a screen smaller than the app's minimum**: tested at what fits and flagged
- **a window that will not shrink / held above the target by its own minimum size / an empty viewport**: fail instead of checking at the wrong size
- **invalid targets are rejected before anything is sent / rectIsUsable / nextRequest never goes below 1**: no zero, negative or fractional size is ever requested

### Website

#### Markdown Renderer (`rust/website/src/markdown.rs`)
- **test_basic_markdown**: headings, bold, italic render correctly
- **test_image_preserved**: `<img>` tags pass through unchanged
- **test_inline_html_img**: inline HTML images preserved
- **test_script_stripped**: `<script>` tags stripped for security
- **test_table_support**: markdown tables rendered as HTML

### Offline recovery tool (`rust/recovery_cli/src/`)

- **args.rs**: the command definition is valid, `--from` takes several folders, `restore` requires `--out`, the key is not accepted as an argument
- **key.rs**: a bare key with a newline, case, BOM and surrounding words, a key wrapped after a dash, a typo is invalid and not echoed, files without a key are refused, a missing key file is an input error
- **discovery.rs**: `(1)` download suffixes are stripped, object names are classified, split and nested folders are found, overlapping `--from` folders are scanned once, symlinks are not followed, depth is bounded, a missing `--from` is fatal, an empty folder is empty, the account's own folder is preferred
- **index.rs**: the newest valid slot is used; a corrupt root or a missing part falls back to the older slot; no usable slot is reported; another account's body is refused; a wrong key and an unreadable keyfile are reported; the keyfile the key opens is used
- **paths.rs**: the source folder is stripped by components, Windows paths and drive letters, absolute names become relative, traversal is refused, names are sanitised, unique device and folder names, suffixes before the extension, no overwrite, case-insensitive collisions, version suffix, no writing through symlinks or a dangling link, unsafe relative paths refused by the planner
- **storage.rs**: writes are refused, reads by object name, `check_chunk` tries each candidate, a chunk of another key is corrupt
- **catalog.rs**: the default pick is the latest active version, bin-only files need `--include-bin`, `--all-versions` adds older versions, the catalog decrypts names
- **commands/**: times are UTC, version suffix format, selection flags, prompt errors are key input errors, `--match` is a case-insensitive substring, paths shown relative to `--out`, the not-restored line, verify totals
- **error.rs / exit.rs / output.rs**: key errors are fixed strings, folder errors name the folder, exit codes 0/1/2, plain output has no escape codes, byte formatting

### Restore path validation (`rust/core/src/domain/restore_path.rs`)
- **accepts_plain_relative_paths / rejects_empty_and_absolute_paths / rejects_unsafe_segments**: shared by the restore job and the recovery tool

## Script Tests

### Recovery CLI release scripts (`scripts/test-recovery-cli-release-guard.sh`, run `bash scripts/test-recovery-cli-release-guard.sh`; job `self-test` of `release-recovery-cli.yml`)
No network and no real GitHub: a throw-away git repository with fixture tags and a fake `gh` that answers from environment variables.
- **Guard allows**: an annotated `recovery-cli-v1.2.3` tag on `main` with Cargo.toml version 1.2.3, green CI and no release passes and writes `version`, `commit`, `prerelease=false`; a `-rc.1` tag passes with `prerelease=true`
- **Guard refuses bad names**: no `v`, two-part versions, `v1.2.3`, a trailing `-`, junk suffixes, a trailing space and `+build` metadata
- **Guard refuses the tag**: a lightweight tag, a tag whose Cargo.toml version differs, a commit not on main, a missing tag, a tag not at the run's commit
- **Guard refuses a release state**: an existing draft or published release (in `check` and `release-absent`), no CI run on the commit, a failed Functional Tests run, CI still running, an API error (fails closed); usage errors exit 2
- **Release mode** (`release-mode <event> <dry_run>`): only `workflow_dispatch` with exactly `false` creates the draft; a tag push (also with `false`), a manual run with `true`, an empty input or `False`, and a pull request are dry runs; a missing argument exits 2
- **Release files** (`scripts/check-recovery-cli-release-files.sh`): exactly the three archives of the version and SHA256SUMS pass; another version, an extra file, a changed archive, SHA256SUMS missing a line and a missing archive fail
- **Release notes** (`scripts/render-recovery-cli-release-notes.sh`): the rendered notes list each archive, hold the checksums, the build-from-source command for the tag, the "not signed or notarised" note, the quarantine command and `gh attestation verify`, and keep no placeholder; a tag/version mismatch, an archive of another version, a malformed SHA256SUMS line and an unknown placeholder are refused

### Google Drive CI Authorisation (`scripts/test_gdrive_ci_authorize.py`, run `python3 scripts/test_gdrive_ci_authorize.py`)
No network, browser or `gh`: only the pure parts of `scripts/gdrive-ci-authorize.py`.
- **ParseEnvText**: reads only `GOOGLE_CLIENT_ID` and `GOOGLE_CLIENT_SECRET` (with `export`, quotes, comments, inline comments; last assignment wins); `$(...)` and `$VAR` stay literal, nothing is executed
- **ReadClientCredentials**: a blank or missing key fails naming the key, never the value; an unreadable file is a clean error
- **EmailCheck**: only the expected, verified email is accepted (case-insensitive); another account, an unverified email or a missing email is refused
- **ScopeCheck**: `drive.file` must be a whole granted scope; unticked, missing or a look-alike scope is refused
- **Pkce**: the S256 challenge is the unpadded base64url SHA-256 (FIPS 180-2 `abc` vector), 43 characters
- **AuthUrl**: the consent URL carries the desktop app's exact scope (checked against `google_auth.rs`), offline access, `consent select_account`, state, PKCE and the login hint
- **Callback**: a wrong or missing state is refused before anything else; Google errors and a missing code are reported
- **BranchPolicy**: the `drive-test` environment ends with only the `main` branch policy
- **LocalEnvFile**: values are shell-quoted and round-trip; the file is mode 0600 even when it existed with wider permissions, and a missing parent folder is created private

---

## S3 Regression Audit (v0.10.0)

What exists, what the v0.10.0 slice added, and what still needs a live run. "Locally" means `cargo test -p cloudless_core --lib` with no network, account or server.

| Scenario | Proven locally | Proven elsewhere | Not proven yet |
|---|---|---|---|
| Real S3 backup and restore | the adaptor's TLS client builds (`custom_http_client_speaks_tls`) | `e2e_full_backup_and_restore_flow` against a live server and the `TEST_S3_*` bucket (CI) | - |
| Credential denial (revoked, wrong or under-privileged keys) | the real SDK and `map_s3_error` classify a 403: `InvalidAccessKeyId` / `SignatureDoesNotMatch` are `AuthTokenExpired` for the bound storage (`PermissionDenied` when unbound), `AccessDenied` and ambiguous codes stay `Internal`; every call fails, `exists` included (HEAD then ranged GET) (`s3_storage_adaptor.rs` credential tests); the backup job stops on rejected keys and marks the storage for reconnect, but not on `AccessDenied` (`backup_job.rs` S3 job tests); the backup never marks the version complete; restore with denied keys errors (`s3_regressions.rs`) | - | a real AWS 403 (exact codes of a live key deleted or deactivated in IAM; a stub cannot prove it); restore marking is covered by the existing `flag_expired_storage` path, not an S3 end-to-end restore test |
| Reconnect with new keys | `rekey_s3_credentials` keeps bucket and region; the new client reads the chunks uploaded before the denial; `reconnect_remote_storage` goes through reauth (config unit tests); reconnect form (leptos_ui) | - | the Tauri `reconnect_s3_storage` probe-then-save against real S3, and the Settings flow in WebDriver |
| Resume after denial and byte-identical restore | same version replayed, missing chunks uploaded, completed, restore byte-identical (`s3_keys_revoked_mid_backup_then_reconnect_resumes_and_restores_byte_identical`) | network-drop resume on the live server with local storage (`e2e_network_drop_backup_rerun_and_restore_resume`) | a whole backup job (`run_backup_job`) denied mid-run and resumed against real S3 |
| Two devices, one bucket | separate histories for the same path, own bytes on restore, shared chunk row and object (`two_devices_sharing_a_bucket_keep_separate_version_histories_and_restore_own_bytes`, client against a fake keyed like the server) | `e2e_concurrent_backup_jobs_share_storage_then_restore_both`, `e2e_concurrent_devices_restore_other_device_backup` (live server, local filesystem storage, `--ignored` on the unlimited server) | the same with two devices on real S3, and the PostgreSQL per-config version rule run directly (the fake models it) |

Findings from the audit:
- **S3 denial was not flagged for reconnect (fixed in S3-010 reconnect).** Before, every 403 became `AppError::Internal`. Now rejected keys (`InvalidAccessKeyId`, `SignatureDoesNotMatch`) on a storage-bound adaptor are `AuthTokenExpired`: the backup job stops and marks the storage, and Settings shows the red card with the existing S3 reconnect form. `AccessDenied` (bucket, IAM or KMS policy with valid keys) and ambiguous codes (`ExpiredToken`, `InvalidToken`, `RequestTimeTooSkewed`, missing code) deliberately stay `Internal`, since new keys would not fix them.
- **Resume rewrites already-registered chunks once.** On resume, a chunk uploaded and registered by the interrupted run is found in storage, its registration is replayed, and the replayed response says `existed_in_db: false` (the row was new then). The client reads that as "object without a row" and uploads it again and patches the row. This is correct (the same plaintext, a valid v2 object) but costs one extra upload per chunk registered before the interruption. Fixing it changes the chunk API's replay response or the dedup rule, so it needs a decision.

Exact remaining validation (manual or a future gated test, never with production keys):
1. With a throwaway IAM user on the test bucket: start a backup of a multi-chunk folder, delete the user's access key mid-run; expect the job to fail, the in-flight file not marked backed up, and the storage card in Settings to turn red (status `AuthTokenExpired`). Separately, remove the user's `s3:PutObject` permission instead; expect file failures but no red card.
2. In Settings, reconnect S3 with a new key for the same bucket; expect the connection test to pass and the storage to return to Active.
3. Run the backup again; expect it to complete with no new version numbers for files that were in flight, then restore to a new folder and compare SHA-256 of every file.
4. With two machines signed in to one account and the same bucket, back up the same relative path with different contents on each; expect version 1 on both in Files, each machine restoring its own content, and an identical file on both stored once (bucket object count).

## Remaining Coverage Gaps

The following flows have no automated test coverage. Candidates for a future sprint:

- **Replaced computer in the desktop UI**: the replaced-computer screen ("This computer was replaced") and restore-only mode have unit tests only; the replace step and dialog are covered by `replace-computer-b.e2e.ts`
- **Multi-device dedup on real S3**: proven on fakes and on the live server with local filesystem storage; see "S3 regression audit (v0.10.0)" for the remaining live run
- **Interrupted-restore banner UI**: the Resume/Discard banner is covered only by its message unit tests; no WebDriver E2E clicks it
- **Network drop inside one chunk download**: the network-drop E2E uses local storage, so a drop mid-chunk is covered only by the restore-writer unit tests
- **Google Drive OAuth flow**: the desktop browser sign-in needs a person; the nightly test starts from a stored refresh token. The "permission needed" notice and its Try again (ONB-1) are covered by unit tests only: there is no e2e hook to inject a failed command result, so it is a manual check (untick the Drive box, see the notice, Try again, tick it, the storage appears)
- **Storage reauth**: Google Drive token refresh + identity verification flow
- **Password reset via email**: requires email delivery; server auto-verifies in test environment
- **Policy acceptance UI**: API policy consent is covered by unit tests; the signup `PolicyAcceptance` screen is not covered by UI E2E
- **Email verification UI**: API commands exist, but test signup uses auto-verification
- **Biometric unlock**: Tauri commands exist, but no automated biometric availability, enable, unlock, or disable tests are listed
- **Desktop updater**: update check and install commands are not covered
- **Folder picker and open path commands**: desktop shell commands are not covered
- **Blog, media, email template, and website admin flows**: public rendering and admin CRUD pages are not covered by E2E
- **Legal page public rendering**: policy repository and application are covered, but public legal routes are not covered by E2E
