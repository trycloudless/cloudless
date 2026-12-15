//! Writes the backup fixture that the release workflow runs every built
//! `cloudless-recover` artifact against (`scripts/verify-recovery-cli-artifact.sh`).
//!
//! The test is `#[ignore]`d: it only does something useful when
//! `CLOUDLESS_FIXTURE_OUT` names an empty (or missing) folder to write into:
//!
//! ```text
//! CLOUDLESS_FIXTURE_OUT=/tmp/fixture \
//!   cargo test -p recovery_cli --test artifact_fixture -- --ignored --nocapture
//! ```
//!
//! The folder it writes:
//!
//! - `store/`: a storage folder made by the REAL export writer over
//!   `LocalFsStorageAdaptor` (see `tests/common/mod.rs`), with a file over
//!   4 MiB, names with spaces and non-ASCII characters, two versions of one
//!   file, a file only in the bin, a Windows device and the v0.7.0 golden chunk.
//! - `key.txt`: the recovery key (as a note around the key, like a user's file).
//! - `wrong-key.txt`: a valid key that does not open this backup.
//! - `expected.sha256`: `sha256sum` lines for a default `restore`.
//! - `expected-all.sha256`: the same for `restore --all-versions --include-bin`.
//! - `chunk-to-delete.txt`: path (relative to the fixture folder) of one
//!   chunk of the latest version of the large file; deleting it must make
//!   `verify` and `restore` exit 1.
//!
//! File contents are deterministic, so the expected hashes are the same on
//! every run. Chunk objects and the index are not byte-identical between runs
//! (encryption uses fresh nonces and the ids are UUIDv7), which is fine: the
//! artifacts are judged by what they restore.
//!
//! Before writing the expected lists, the test restores the fixture with the
//! binary under test (cargo's, or `$CLOUDLESS_RECOVER_BIN`) and checks every
//! hash, so a broken fixture fails here and not in the release workflow.

mod common;

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

use api_types::{chunk::ChunkStorageMeta, recovery_export::RecoveryExportVersionState};
use cloudless_core::domain::recovery_key::RecoverySecret;
use sha2::{Digest, Sha256};

use common::*;

/// Environment variable naming the folder the fixture is written into.
const OUT_ENV: &str = "CLOUDLESS_FIXTURE_OUT";

/// Chunk size for the large file: 1 MiB, close to what the app uses, so the
/// file spans several chunk objects without thousands of tiny ones.
const LARGE_CHUNK: usize = 1024 * 1024;

/// Size of the large file: just over 4 MiB, so it ends in a partial chunk.
const LARGE_SIZE: usize = 4 * 1024 * 1024 + 123_457;

/// Deterministic, incompressible-looking bytes (xorshift64*), so every chunk
/// of the large file is different and none dedupes with another.
fn pseudo_random(seed: u64, n: usize) -> Vec<u8> {
    let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut out = Vec::with_capacity(n + 8);
    while out.len() < n {
        state ^= state >> 12;
        state ^= state << 25;
        state ^= state >> 27;
        out.extend_from_slice(&state.wrapping_mul(0x2545_F491_4F6C_DD1D).to_le_bytes());
    }
    out.truncate(n);
    out
}

/// Lowercase hex SHA-256 of `bytes`.
fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// `sha256sum`-style lines (`<hash>  <path>`), sorted by path bytes.
fn sha256_lines(files: &BTreeMap<String, Vec<u8>>) -> String {
    files
        .iter()
        .map(|(path, bytes)| format!("{}  {path}\n", sha256_hex(bytes)))
        .collect()
}

/// Copies the flat-or-nested folder `from` to `to` (regular files and
/// folders only; the fixture holds nothing else).
fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).expect("create copy target");
    for entry in fs::read_dir(from).expect("read_dir") {
        let entry = entry.expect("entry");
        let target = to.join(entry.file_name());
        let kind = entry.file_type().expect("file type");
        if kind.is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), &target).expect("copy file");
        }
    }
}

/// Checks that every file listed in `expected` was restored below `out` with
/// the same bytes, and that nothing else was written.
fn assert_restored(out: &Path, expected: &BTreeMap<String, Vec<u8>>) {
    let found = files_below(out);
    let wanted: Vec<String> = expected.keys().cloned().collect();
    assert_eq!(found, wanted, "restored file set differs");
    for (path, bytes) in expected {
        let restored = fs::read(out.join(path)).expect("restored file");
        assert!(restored == *bytes, "{path} differs after restore");
    }
}

/// The fixture content, as `(device, original path, version, bytes, state,
/// chunk size)`. Kept as data so the expected lists are derived from the same
/// table the backup is built from.
struct Entry {
    device: usize,
    path: &'static str,
    version: u32,
    bytes: Vec<u8>,
    state: RecoveryExportVersionState,
    chunk_size: usize,
}

/// Every file version in the fixture.
fn entries() -> Vec<Entry> {
    use RecoveryExportVersionState::{Active, Bin};
    let entry = |device, path, version, bytes, state, chunk_size| Entry {
        device,
        path,
        version,
        bytes,
        state,
        chunk_size,
    };
    vec![
        // Over 4 MiB, a name with a space, several 1 MiB chunks.
        entry(
            LAPTOP,
            "/home/me/Documents/big file.bin",
            1,
            pseudo_random(1, LARGE_SIZE),
            Active,
            LARGE_CHUNK,
        ),
        // Non-ASCII characters and spaces in folder and file name.
        entry(
            LAPTOP,
            "/home/me/Documents/Résumé 2025/naïve café ✓.txt",
            1,
            "Grüße aus Köln, ünïcödé ✓ — 日本語のテキスト\n"
                .repeat(80)
                .into_bytes(),
            Active,
            CHUNK,
        ),
        // Two versions of one file; restore takes v2, --all-versions adds v1.
        entry(
            LAPTOP,
            "/home/me/Documents/notes/plan.txt",
            1,
            b"plan, first draft\n".repeat(150),
            Active,
            CHUNK,
        ),
        entry(
            LAPTOP,
            "/home/me/Documents/notes/plan.txt",
            2,
            b"plan, second draft with more lines\n".repeat(170),
            Active,
            CHUNK,
        ),
        // Binary content over several small chunks.
        entry(
            LAPTOP,
            "/home/me/Documents/sub/data.bin",
            1,
            content(7, 4321),
            Active,
            CHUNK,
        ),
        // Only in the CloudLess bin: restored only with --include-bin.
        entry(
            LAPTOP,
            "/home/me/Documents/trash/old.txt",
            1,
            b"deleted, still in the bin\n".repeat(40),
            Bin,
            CHUNK,
        ),
        // A Windows device with a space in the name.
        entry(
            WORK_PC,
            r"C:\Users\me\Docs\report final.pdf",
            1,
            content(4, 1800),
            Active,
            CHUNK,
        ),
    ]
}

/// Where each version lands below `--out` for a default restore (`None`
/// when the default restore skips it), and for `--all-versions --include-bin`.
fn restored_paths(e: &Entry) -> (Option<String>, String) {
    let (device, root) = if e.device == LAPTOP {
        ("Laptop/Documents", "/home/me/Documents/")
    } else {
        ("Work PC/Docs", r"C:\Users\me\Docs\")
    };
    let relative = e
        .path
        .strip_prefix(root)
        .expect("fixture paths are inside their folder")
        .replace('\\', "/");
    let latest = format!("{device}/{relative}");
    // Older versions get " (vN)" before the extension.
    let older = |name: &str| match name.rsplit_once('.') {
        Some((stem, ext)) => format!("{device}/{stem} (v{}).{ext}", e.version),
        None => format!("{device}/{name} (v{})", e.version),
    };
    let is_old_plan = e.path.ends_with("plan.txt") && e.version == 1;
    let default = match (e.state, is_old_plan) {
        (RecoveryExportVersionState::Active, false) => Some(latest.clone()),
        _ => None,
    };
    let all = if is_old_plan {
        older(&relative)
    } else {
        latest
    };
    (default, all)
}

/// Writes the fixture into `$CLOUDLESS_FIXTURE_OUT` and checks it restores.
#[test]
#[ignore = "writes the release-artifact fixture; needs CLOUDLESS_FIXTURE_OUT"]
fn write_artifact_fixture() {
    let target = PathBuf::from(
        std::env::var_os(OUT_ENV).unwrap_or_else(|| panic!("set {OUT_ENV} to an empty folder")),
    );
    if target.exists() {
        let mut entries = fs::read_dir(&target).expect("read target");
        assert!(entries.next().is_none(), "{OUT_ENV} must be empty");
    }

    // Build the backup with the real export writer.
    let mut f = Fixture::new();
    let mut default_files = BTreeMap::new();
    let mut all_files = BTreeMap::new();
    let mut large_chunks = Vec::new();
    for e in entries() {
        let (default, all) = restored_paths(&e);
        if let Some(path) = default {
            default_files.insert(path, e.bytes.clone());
        }
        all_files.insert(all, e.bytes.clone());
        f.add_with_chunk_size(e.device, e.path, e.version, &e.bytes, e.state, e.chunk_size);
        if e.bytes.len() == LARGE_SIZE {
            large_chunks = f.versions.last().expect("just added").chunks.clone();
        }
    }
    f.add_legacy(LAPTOP, "/home/me/Documents/legacy.txt");
    default_files.insert("Laptop/Documents/legacy.txt".into(), v070_plaintext());
    all_files.insert("Laptop/Documents/legacy.txt".into(), v070_plaintext());
    f.export(at(1_765_000_000));
    assert!(large_chunks.len() >= 5, "the large file spans 5 chunks");

    // Check the fixture with the binary under test before handing it out.
    let store = f.store().display().to_string();
    let out = f.out().display().to_string();
    assert_code(&f.run(&["verify", "--from", &store]), 0);
    assert_code(&f.run(&["restore", "--from", &store, "--out", &out]), 0);
    assert_restored(&f.out(), &default_files);
    let out_all = f.dir.path().join("out-all");
    let out_all_text = out_all.display().to_string();
    assert_code(
        &f.run(&[
            "restore",
            "--from",
            &store,
            "--out",
            &out_all_text,
            "--all-versions",
            "--include-bin",
        ]),
        0,
    );
    assert_restored(&out_all, &all_files);

    // Hand it out.
    fs::create_dir_all(&target).expect("create target");
    copy_dir(&f.store(), &target.join("store"));
    fs::copy(f.key_file(), target.join("key.txt")).expect("key file");
    let wrong = RecoverySecret::generate()
        .expect("secret")
        .to_display_string();
    fs::write(target.join("wrong-key.txt"), format!("{wrong}\n")).expect("wrong key");
    fs::write(target.join("expected.sha256"), sha256_lines(&default_files)).expect("expected");
    fs::write(target.join("expected-all.sha256"), sha256_lines(&all_files)).expect("all");
    // A middle chunk of the large file: no other file shares it.
    let ChunkStorageMeta::ObjectStore(meta) = &large_chunks[2].storage_meta;
    let chunk = format!("store/{}/{}", f.user, meta.hash);
    assert!(target.join(&chunk).is_file(), "chunk to delete exists");
    fs::write(target.join("chunk-to-delete.txt"), format!("{chunk}\n")).expect("chunk name");
    println!("fixture written to {}", target.display());
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The generator is deterministic (same seed, same bytes), seeds differ,
    /// and it returns exactly the requested length, also for odd lengths.
    #[test]
    fn pseudo_random_is_deterministic_and_exact() {
        assert_eq!(pseudo_random(1, 1000), pseudo_random(1, 1000));
        assert_ne!(pseudo_random(1, 64), pseudo_random(2, 64));
        assert_eq!(pseudo_random(3, 13).len(), 13);
    }

    /// Lines follow `sha256sum` (hash, two spaces, path) in path order, so
    /// `sha256sum -c` style tools and the verify script can read them.
    #[test]
    fn sha256_lines_match_the_sha256sum_format() {
        let mut files = BTreeMap::new();
        files.insert("b dir/x".to_string(), b"abc".to_vec());
        files.insert("a".to_string(), Vec::new());
        assert_eq!(
            sha256_lines(&files),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855  a\n\
             ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad  b dir/x\n"
        );
    }

    /// Default restore skips the bin file and the older version; the
    /// all-versions restore names the older version `plan (v1).txt`, and
    /// Windows paths become forward-slash paths below the folder.
    #[test]
    fn restored_paths_follow_the_restore_naming() {
        let by_path = |path: &str, version: u32| {
            entries()
                .into_iter()
                .find(|e| e.path == path && e.version == version)
                .map(|e| restored_paths(&e))
                .expect("entry exists")
        };
        assert_eq!(
            by_path("/home/me/Documents/notes/plan.txt", 1),
            (None, "Laptop/Documents/notes/plan (v1).txt".to_string())
        );
        assert_eq!(
            by_path("/home/me/Documents/notes/plan.txt", 2).0.as_deref(),
            Some("Laptop/Documents/notes/plan.txt")
        );
        assert_eq!(by_path("/home/me/Documents/trash/old.txt", 1).0, None);
        assert_eq!(
            by_path(r"C:\Users\me\Docs\report final.pdf", 1)
                .0
                .as_deref(),
            Some("Work PC/Docs/report final.pdf")
        );
    }
}
