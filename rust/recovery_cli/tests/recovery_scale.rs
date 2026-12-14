//! Scale check of the recovery index (a measurement, not a gate).
//!
//! Builds a synthetic index body of `RECOVERY_SCALE_N` file versions (default
//! 1000) shaped like a real account (two devices, two folders, ~3 distinct
//! chunks per version, file names encrypted with the real metadata key so they
//! have realistic lengths), then measures:
//!
//! - encoded size and number of part objects;
//! - `encode`, `decode_root` + `decode_part` (all parts) and `assemble` times;
//! - peak memory of this process (getrusage);
//! - wall time and peak memory of the real `cloudless-recover list` over the
//!   written objects.
//!
//! The objects live in a temp folder that is removed at the end. Run one N per
//! process so the peak-memory figure belongs to that N:
//!
//! ```text
//! RECOVERY_SCALE_N=100000 cargo test --release -p recovery_cli \
//!   --test recovery_scale -- --ignored --nocapture
//! ```
//!
//! It only fails when the round trip itself fails (wrong count, CLI error).

use std::{
    fs,
    process::{Command, Stdio},
    time::Instant,
};

use api_types::chunk::{ChunkObjectStoreMeta, ChunkStorageMeta};
use chrono::{TimeZone, Utc};
use cloudless_core::domain::{
    dek::Dek,
    derived_keys::DerivedKeys,
    metadata_crypto::encrypt_bytes,
    recovery_index::{
        IndexChunk, IndexConfig, IndexDevice, IndexVersion, KEYFILE_NAME, RecoveryIndexBody,
        RecoveryIndexKeys, RecoveryKeyfile, Slot, VersionState, assemble, decode_part, decode_root,
        encode,
    },
    recovery_key::{RecoveryKey, RecoverySecret},
};
use sha2::{Digest, Sha256};
use uuid::Uuid;

/// Distinct chunks per version (a ~12 MB file at 4 MiB chunks).
const CHUNKS_PER_VERSION: usize = 3;

/// Peak resident set size of `who` in MiB. getrusage reports bytes on macOS
/// and KiB on Linux.
fn peak_rss_mib(who: libc::c_int) -> f64 {
    // SAFETY: getrusage only writes into the zeroed struct we pass.
    let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
    // SAFETY: valid pointer to a live rusage struct.
    let rc = unsafe { libc::getrusage(who, &mut usage) };
    assert_eq!(rc, 0, "getrusage");
    let raw = usage.ru_maxrss as f64;
    if cfg!(target_os = "macos") {
        raw / (1024.0 * 1024.0)
    } else {
        raw / 1024.0
    }
}

/// A plausible absolute path for file `i`: a few folder levels and a name of
/// typical length (about 60 characters, so ~76 bytes once encrypted).
fn synthetic_path(i: usize) -> String {
    format!(
        "/Users/someone/Documents/projects/area-{:02}/topic-{:03}/notes-and-report-{i:07}.docx",
        i % 50,
        i % 997
    )
}

/// Builds the body: 2 devices, one folder each, `n` versions with
/// [`CHUNKS_PER_VERSION`] distinct chunks each.
fn synthetic_body(
    n: usize,
    user_id: Uuid,
    storage_id: Uuid,
    keys: &DerivedKeys,
) -> RecoveryIndexBody {
    let at = Utc
        .timestamp_opt(1_797_000_000, 0)
        .single()
        .expect("valid time");
    let devices: Vec<IndexDevice> = [("Laptop", "macos"), ("Work PC", "windows")]
        .into_iter()
        .map(|(name, platform)| IndexDevice {
            id: Uuid::now_v7(),
            display_name: Some(name.to_string()),
            platform: platform.to_string(),
        })
        .collect();
    let configs: Vec<IndexConfig> = devices
        .iter()
        .map(|device| {
            let (encrypted_source_dir, source_dir_nonce) =
                encrypt_bytes(b"/Users/someone/Documents", &keys.metadata_key).expect("encrypt");
            IndexConfig {
                id: Uuid::now_v7(),
                device_id: device.id,
                display_name: "Documents".to_string(),
                encrypted_source_dir,
                source_dir_nonce,
            }
        })
        .collect();

    let mut chunks = Vec::with_capacity(n * CHUNKS_PER_VERSION);
    let mut versions = Vec::with_capacity(n);
    for i in 0..n {
        let config = &configs[i % configs.len()];
        let mut chunk_refs = Vec::with_capacity(CHUNKS_PER_VERSION);
        for c in 0..CHUNKS_PER_VERSION {
            let hash = Sha256::digest(format!("{i}-{c}").as_bytes()).to_vec();
            let hex_id = hex::encode(&hash);
            chunk_refs.push(u32::try_from(chunks.len()).expect("fits"));
            chunks.push(IndexChunk {
                hash,
                size: 4 * 1024 * 1024,
                storage_meta: ChunkStorageMeta::ObjectStore(ChunkObjectStoreMeta {
                    key: format!("{user_id}/{hex_id}"),
                    hash: hex_id,
                    encryption: None,
                }),
            });
        }
        let (encrypted_name, name_nonce) =
            encrypt_bytes(synthetic_path(i).as_bytes(), &keys.metadata_key).expect("encrypt");
        versions.push(IndexVersion {
            id: Uuid::now_v7(),
            config_id: config.id,
            device_id: config.device_id,
            encrypted_name,
            name_nonce,
            version: 1,
            size: 12 * 1024 * 1024,
            modified_at: at,
            state: VersionState::Active,
            chunk_refs,
        });
    }
    RecoveryIndexBody {
        user_id,
        storage_id,
        generated_at: at,
        skipped_versions: 0,
        devices,
        configs,
        chunks,
        versions,
    }
}

/// Encodes, decodes and lists an index of `RECOVERY_SCALE_N` versions and
/// prints the measurements as one line.
#[test]
#[ignore = "measurement; set RECOVERY_SCALE_N (default 1000), prefer --release"]
fn measure_recovery_index_scale() {
    let n: usize = std::env::var("RECOVERY_SCALE_N")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1000);
    let user_id = Uuid::now_v7();
    let storage_id = Uuid::now_v7();
    let dek = Dek::generate().expect("dek");
    let derived = DerivedKeys::derive(&dek).expect("derived keys");
    let index_keys = RecoveryIndexKeys::derive(&dek).expect("index keys");

    let body = synthetic_body(n, user_id, storage_id, &derived);
    let slot = Slot::new(0).expect("slot 0");
    // The uncompressed JSON the codec compresses; the reader caps it at
    // MAX_BODY_LEN (1 GiB), so this is the figure that bounds N.
    let json_bytes = serde_json::to_vec(&body).expect("body json").len();

    let started = Instant::now();
    let encoded = encode(&index_keys, &body, slot).expect("encode");
    let encode_ms = started.elapsed().as_secs_f64() * 1000.0;
    drop(body);
    let total_bytes: usize =
        encoded.root.bytes.len() + encoded.parts.iter().map(|p| p.bytes.len()).sum::<usize>();
    let part_count = encoded.parts.len();

    let started = Instant::now();
    let root = decode_root(&index_keys, &encoded.root.name, &encoded.root.bytes).expect("root");
    for part in &encoded.parts {
        decode_part(&index_keys, &part.name, &part.bytes).expect("part");
    }
    let decode_ms = started.elapsed().as_secs_f64() * 1000.0;

    let started = Instant::now();
    let parts: Vec<&[u8]> = encoded.parts.iter().map(|p| p.bytes.as_slice()).collect();
    let assembled = assemble(&index_keys, &root, &parts).expect("assemble");
    let assemble_ms = started.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(assembled.versions.len(), n, "every version round-trips");
    drop(assembled);
    let self_peak = peak_rss_mib(libc::RUSAGE_SELF);

    // The objects the CLI reads: keyfile, root and parts under `{user_id}/`.
    let storage = tempfile::tempdir().expect("storage dir");
    let user_dir = storage.path().join(user_id.to_string());
    fs::create_dir_all(&user_dir).expect("user dir");
    let secret = RecoverySecret::generate().expect("secret");
    let wrapped = RecoveryKey::derive(&secret)
        .expect("recovery key")
        .encrypt_dek(&dek)
        .expect("wrap dek");
    let keyfile = RecoveryKeyfile::from_recovery_row(user_id, &wrapped)
        .expect("keyfile")
        .to_json()
        .expect("keyfile json");
    fs::write(user_dir.join(KEYFILE_NAME), keyfile).expect("write keyfile");
    fs::write(user_dir.join(&encoded.root.name), &encoded.root.bytes).expect("write root");
    for part in &encoded.parts {
        fs::write(user_dir.join(&part.name), &part.bytes).expect("write part");
    }
    drop(encoded);
    let key_file = storage.path().join("key.txt");
    fs::write(
        &key_file,
        format!("Recovery key: {}\n", secret.to_display_string()),
    )
    .expect("key file");

    let started = Instant::now();
    let listed = Command::new(env!("CARGO_BIN_EXE_cloudless-recover"))
        .args(["list", "--from"])
        .arg(storage.path())
        .arg("--key-file")
        .arg(&key_file)
        .stdin(Stdio::null())
        .stderr(Stdio::inherit())
        .output()
        .expect("run cloudless-recover");
    let list_ms = started.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(listed.status.code(), Some(0), "list succeeds");
    let out = String::from_utf8_lossy(&listed.stdout);
    assert!(
        out.contains(&format!("{n} version(s) listed.")),
        "the CLI lists every version"
    );
    let child_peak = peak_rss_mib(libc::RUSAGE_CHILDREN);

    println!(
        "recovery index scale: N={n} versions, {} chunks; JSON body {:.1} MiB, encoded {:.2} MiB in 1 root + {part_count} part(s); \
         encode {encode_ms:.0} ms, decode root+parts {decode_ms:.0} ms, assemble {assemble_ms:.0} ms; \
         peak RSS test process {self_peak:.0} MiB; CLI list {list_ms:.0} ms, CLI peak RSS {child_peak:.0} MiB, \
         list output {:.1} MiB",
        n * CHUNKS_PER_VERSION,
        json_bytes as f64 / (1024.0 * 1024.0),
        total_bytes as f64 / (1024.0 * 1024.0),
        listed.stdout.len() as f64 / (1024.0 * 1024.0),
    );
}
