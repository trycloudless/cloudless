//! End-to-end tests of the `cloudless-recover` binary.
//!
//! The backup folder is built the way a real one is: chunks sealed with the
//! real chunk codec (format v2), one golden chunk written by the released app
//! v0.7.0, and the recovery index written by the real export writer
//! (`export_storage`) through `LocalFsStorageAdaptor`. Only the server is
//! faked (it hands the writer its pages and the recovery-wrapped key).
//!
//! Reminder for future readers: the tool must never write outside `--out`,
//! never overwrite, and must say so (exit 1) when anything failed. Most tests
//! check one of those promises.

mod common;

use std::fs;

use api_types::{chunk::ChunkStorageMeta, recovery_export::RecoveryExportVersionState};
use cloudless_core::domain::{recovery_index::root_name, recovery_key::RecoverySecret};

use common::*;

/// The common fixture: two text files with two versions and a binary file on
/// the laptop, a Windows file on the work PC, and the v0.7.0 golden file.
fn standard_fixture() -> Fixture {
    let mut f = Fixture::new();
    f.add(
        LAPTOP,
        "/home/me/Documents/a.txt",
        1,
        &content(1, 2500),
        RecoveryExportVersionState::Active,
    );
    f.add(
        LAPTOP,
        "/home/me/Documents/a.txt",
        2,
        &content(2, 3100),
        RecoveryExportVersionState::Active,
    );
    f.add(
        LAPTOP,
        "/home/me/Documents/sub/b.bin",
        1,
        &content(3, 4321),
        RecoveryExportVersionState::Active,
    );
    f.add(
        WORK_PC,
        r"C:\Users\me\Docs\report.pdf",
        1,
        &content(4, 1800),
        RecoveryExportVersionState::Active,
    );
    f.add_legacy(LAPTOP, "/home/me/Documents/legacy.txt");
    f.export(at(1_765_000_000));
    f
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

/// list shows devices, folders and the latest version of each file; verify
/// finds every chunk intact; restore writes byte-identical files (v2 chunks
/// and the v0.7.0 legacy chunk) and names what is not restored.
#[test]
fn list_verify_and_restore_round_trip() {
    let f = standard_fixture();
    let store = f.store().display().to_string();

    let list = f.run(&["list", "--from", &store]);
    assert_code(&list, 0);
    let text = stdout(&list);
    for expected in [
        "Device: Laptop (macos)",
        "Device: Work PC (windows)",
        "Folder: Documents",
        "a.txt  v2",
        "sub/b.bin",
        "report.pdf",
        "legacy.txt",
        "2025-12-06 05:46:40 UTC",
    ] {
        assert!(text.contains(expected), "list lacks {expected:?}:\n{text}");
    }
    assert!(
        !text.contains("a.txt (v1)"),
        "older versions only with --all-versions"
    );

    let verify = f.run(&["verify", "--from", &store]);
    assert_code(&verify, 0);
    assert!(
        stdout(&verify).contains("0 missing, 0 corrupt"),
        "{}",
        stdout(&verify)
    );
    assert!(!f.out().exists(), "verify writes nothing");

    let out = f.out().display().to_string();
    let restore = f.run(&["restore", "--from", &store, "--out", &out]);
    assert_code(&restore, 0);
    assert_eq!(
        fs::read(f.restored("Laptop", "Documents", "a.txt")).expect("a"),
        content(2, 3100)
    );
    assert_eq!(
        fs::read(f.restored("Laptop", "Documents", "sub/b.bin")).expect("b"),
        content(3, 4321)
    );
    assert_eq!(
        fs::read(f.restored("Work PC", "Docs", "report.pdf")).expect("pdf"),
        content(4, 1800)
    );
    assert_eq!(
        fs::read(f.restored("Laptop", "Documents", "legacy.txt")).expect("legacy"),
        v070_plaintext()
    );
    let text = stdout(&restore);
    assert!(text.contains("Restored 4 file(s)"), "{text}");
    assert!(text.contains("Not restored: file permissions"), "{text}");
    assert_eq!(files_below(&f.out()).len(), 4, "no temp files are left");

    // A second restore into the same folder never overwrites: ` (1)` names.
    fs::write(
        f.restored("Laptop", "Documents", "a.txt"),
        b"edited by the user",
    )
    .expect("edit");
    let again = f.run(&["restore", "--from", &store, "--out", &out]);
    assert_code(&again, 0);
    assert_eq!(
        fs::read(f.restored("Laptop", "Documents", "a.txt")).expect("a"),
        b"edited by the user"
    );
    assert_eq!(
        fs::read(f.restored("Laptop", "Documents", "a (1).txt")).expect("a (1)"),
        content(2, 3100)
    );
}

/// --match restores only paths containing the text, ignoring case.
#[test]
fn match_filters_by_original_path() {
    let f = standard_fixture();
    let out = f.out().display().to_string();
    let restore = f.run(&[
        "restore",
        "--from",
        &f.store().display().to_string(),
        "--out",
        &out,
        "--match",
        "SUB/B",
    ]);
    assert_code(&restore, 0);
    assert_eq!(files_below(&f.out()), ["Laptop/Documents/sub/b.bin"]);
}

/// A wrong key exits 2 with a clear message and is never echoed.
#[test]
fn wrong_key_exits_two_without_echoing_it() {
    let f = standard_fixture();
    let wrong = RecoverySecret::generate()
        .expect("secret")
        .to_display_string();
    let wrong_file = f.dir.path().join("wrong.txt");
    fs::write(&wrong_file, &wrong).expect("write");
    let output = run_tool(&[
        "list".into(),
        "--from".into(),
        f.store().display().to_string(),
        "--key-file".into(),
        wrong_file.display().to_string(),
    ]);
    assert_code(&output, 2);
    assert!(
        stderr(&output).contains("does not open this backup"),
        "{}",
        stderr(&output)
    );
    let all = format!("{}{}", stdout(&output), stderr(&output));
    assert!(
        !all.contains(&wrong) && !all.contains(KEY),
        "the key is never printed"
    );
}

/// A deleted chunk fails its file (exit 1) without a fallback to an older
/// version; every other file is still restored and verify counts it missing.
#[test]
fn deleted_chunk_fails_only_its_file() {
    let f = standard_fixture();
    let store = f.store().display().to_string();
    let b_chunk = f.versions[2].chunks[1].clone();
    let ChunkStorageMeta::ObjectStore(meta) = &b_chunk.storage_meta;
    fs::remove_file(f.user_dir().join(&meta.hash)).expect("delete chunk");

    let verify = f.run(&["verify", "--from", &store]);
    assert_code(&verify, 1);
    assert!(stdout(&verify).contains("1 missing"), "{}", stdout(&verify));

    let out = f.out().display().to_string();
    let restore = f.run(&["restore", "--from", &store, "--out", &out]);
    assert_code(&restore, 1);
    let text = stdout(&restore);
    assert!(
        text.contains("FAIL Laptop/Documents/sub/b.bin: 1 chunk(s) missing"),
        "{text}"
    );
    assert!(
        text.contains("Restored 3 file(s)") && text.contains("failed 1"),
        "{text}"
    );
    assert!(!f.restored("Laptop", "Documents", "sub/b.bin").exists());
    assert_eq!(
        fs::read(f.restored("Laptop", "Documents", "a.txt")).expect("a"),
        content(2, 3100)
    );
}

/// A truncated newest root: the older slot is used, and the skip is reported.
#[test]
fn truncated_newest_slot_falls_back_to_the_older_one() {
    let mut f = standard_fixture();
    f.add(
        LAPTOP,
        "/home/me/Documents/new.txt",
        1,
        b"only in the newer index",
        RecoveryExportVersionState::Active,
    );
    let newest = f.export(at(1_766_000_000));
    let root = f.user_dir().join(root_name(f.storage, newest));
    let bytes = fs::read(&root).expect("root");
    fs::write(&root, &bytes[..bytes.len() / 2]).expect("truncate");

    let list = f.run(&["list", "--from", &f.store().display().to_string()]);
    assert_code(&list, 0);
    let text = stdout(&list);
    assert!(text.contains(&format!("skipped slot {newest}")), "{text}");
    assert!(
        text.contains("index from 2025-12-06 05:46:40 UTC"),
        "older index used:\n{text}"
    );
    assert!(!text.contains("new.txt"), "{text}");
}

/// Hostile names are contained: `..` fails, absolute names land under the
/// folder, Windows paths are stripped of their source folder, and a link
/// planted in --out is never followed.
#[test]
fn malicious_paths_stay_inside_out() {
    let mut f = Fixture::new();
    f.add(
        LAPTOP,
        "/home/me/Documents/../../../tmp/evil.txt",
        1,
        b"evil",
        RecoveryExportVersionState::Active,
    );
    f.add(
        LAPTOP,
        "/etc/passwd-copy",
        1,
        b"absolute",
        RecoveryExportVersionState::Active,
    );
    f.add(
        LAPTOP,
        "/home/me/Documents/CON.txt",
        1,
        b"reserved",
        RecoveryExportVersionState::Active,
    );
    f.add(
        WORK_PC,
        r"C:\Users\me\Docs\sub\w.txt",
        1,
        b"windows",
        RecoveryExportVersionState::Active,
    );
    f.add(
        WORK_PC,
        r"c:\users\ME\docs\Case.txt",
        1,
        b"case",
        RecoveryExportVersionState::Active,
    );
    f.export(at(1_765_000_000));

    // A link where the Work PC folder will go, pointing outside --out.
    let outside = f.dir.path().join("outside");
    fs::create_dir_all(&outside).expect("outside");
    fs::create_dir_all(f.out()).expect("out");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, f.out().join("Work PC")).expect("symlink");

    let out = f.out().display().to_string();
    let restore = f.run(&[
        "restore",
        "--from",
        &f.store().display().to_string(),
        "--out",
        &out,
    ]);
    assert_code(&restore, 1);
    let text = stdout(&restore);
    assert!(text.contains("FAIL") && text.contains("evil.txt"), "{text}");
    assert_eq!(
        fs::read(f.restored("Laptop", "Documents", "etc/passwd-copy")).expect("abs"),
        b"absolute"
    );
    // Reserved Windows names are only renamed where they are reserved.
    let reserved = if cfg!(windows) { "_CON.txt" } else { "CON.txt" };
    assert_eq!(
        fs::read(f.restored("Laptop", "Documents", reserved)).expect("reserved"),
        b"reserved"
    );
    assert!(
        files_below(&outside).is_empty(),
        "nothing written through the link"
    );
    assert!(!f.dir.path().join("tmp/evil.txt").exists());

    // Without the link the Windows files restore relative to their folder.
    fs::remove_file(f.out().join("Work PC")).expect("unlink");
    let restore = f.run(&[
        "restore",
        "--from",
        &f.store().display().to_string(),
        "--out",
        &out,
    ]);
    assert_code(&restore, 1);
    assert_eq!(
        fs::read(f.restored("Work PC", "Docs", "sub/w.txt")).expect("w"),
        b"windows"
    );
    assert_eq!(
        fs::read(f.restored("Work PC", "Docs", "Case.txt")).expect("case"),
        b"case"
    );
}

/// A download split over two folders (one nested) restores fully.
#[test]
fn split_download_folders_are_combined() {
    let f = standard_fixture();
    let second = f.dir.path().join("part2/deeper/user (1)");
    fs::create_dir_all(&second).expect("second");
    // Every other chunk (in name order) goes to the second, nested folder.
    let mut chunks: Vec<String> = fs::read_dir(f.user_dir())
        .expect("read")
        .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
        .filter(|name| name.len() == 64)
        .collect();
    chunks.sort();
    assert!(chunks.len() > 4, "the fixture has several chunks");
    for name in chunks.iter().step_by(2) {
        fs::rename(f.user_dir().join(name), second.join(name)).expect("move");
    }
    let out = f.out().display().to_string();
    let restore = f.run(&[
        "restore",
        "--from",
        &f.store().display().to_string(),
        &f.dir.path().join("part2").display().to_string(),
        "--out",
        &out,
    ]);
    assert_code(&restore, 0);
    assert_eq!(
        fs::read(f.restored("Laptop", "Documents", "sub/b.bin")).expect("b"),
        content(3, 4321)
    );
}

/// A damaged chunk with a good `name (1)` copy (a re-download) is restored
/// from the good copy; verify agrees.
#[test]
fn duplicate_chunk_copy_is_used_when_the_first_is_damaged() {
    let f = standard_fixture();
    let ChunkStorageMeta::ObjectStore(meta) = &f.versions[1].chunks[0].storage_meta;
    let original = f.user_dir().join(&meta.hash);
    fs::rename(&original, f.user_dir().join(format!("{} (1)", meta.hash))).expect("rename");
    fs::write(&original, b"CLv2 damaged download").expect("damage");

    let store = f.store().display().to_string();
    assert_code(&f.run(&["verify", "--from", &store]), 0);
    let out = f.out().display().to_string();
    assert_code(&f.run(&["restore", "--from", &store, "--out", &out]), 0);
    assert_eq!(
        fs::read(f.restored("Laptop", "Documents", "a.txt")).expect("a"),
        content(2, 3100)
    );
}

/// --all-versions also restores older versions as `name (vN).ext`.
#[test]
fn all_versions_restores_older_versions_with_a_suffix() {
    let f = standard_fixture();
    let out = f.out().display().to_string();
    let restore = f.run(&[
        "restore",
        "--from",
        &f.store().display().to_string(),
        "--out",
        &out,
        "--all-versions",
    ]);
    assert_code(&restore, 0);
    assert_eq!(
        fs::read(f.restored("Laptop", "Documents", "a.txt")).expect("a"),
        content(2, 3100)
    );
    assert_eq!(
        fs::read(f.restored("Laptop", "Documents", "a (v1).txt")).expect("a v1"),
        content(1, 2500)
    );
}

/// A file only in the bin is skipped by default and restored with
/// --include-bin; a file whose newest version is in the bin restores its
/// newest active version by default.
#[test]
fn include_bin_adds_files_in_the_bin() {
    let mut f = Fixture::new();
    f.add(
        LAPTOP,
        "/home/me/Documents/gone.txt",
        1,
        b"deleted file",
        RecoveryExportVersionState::Bin,
    );
    f.add(
        LAPTOP,
        "/home/me/Documents/kept.txt",
        1,
        b"active one",
        RecoveryExportVersionState::Active,
    );
    f.add(
        LAPTOP,
        "/home/me/Documents/kept.txt",
        2,
        b"binned one",
        RecoveryExportVersionState::Bin,
    );
    f.export(at(1_765_000_000));
    let store = f.store().display().to_string();
    let out = f.out().display().to_string();

    let restore = f.run(&["restore", "--from", &store, "--out", &out]);
    assert_code(&restore, 0);
    assert!(
        stdout(&restore).contains("skipped 1"),
        "{}",
        stdout(&restore)
    );
    assert!(!f.restored("Laptop", "Documents", "gone.txt").exists());
    assert_eq!(
        fs::read(f.restored("Laptop", "Documents", "kept.txt")).expect("kept"),
        b"active one"
    );

    let out2 = f.dir.path().join("out2");
    let restore = f.run(&[
        "restore",
        "--from",
        &store,
        "--out",
        &out2.display().to_string(),
        "--include-bin",
    ]);
    assert_code(&restore, 0);
    assert_eq!(
        fs::read(out2.join("Laptop/Documents/gone.txt")).expect("gone"),
        b"deleted file"
    );
}

/// An empty --from folder: nothing to open, exit 2.
#[test]
fn empty_folder_exits_two() {
    let f = Fixture::new();
    fs::remove_dir_all(f.store()).expect("clear");
    fs::create_dir_all(f.store()).expect("empty");
    let output = f.run(&["list", "--from", &f.store().display().to_string()]);
    assert_code(&output, 2);
    assert!(
        stderr(&output).contains("no CloudLess recovery data"),
        "{}",
        stderr(&output)
    );
}
