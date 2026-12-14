//! Tests of the recovery index format: round trips, tampering, name binding,
//! stale parts, unknown versions, keyfile, slot choice and golden fixtures.
//!
//! Reminder for future readers: each object is `header || AES-GCM(ciphertext)`
//! with `AAD = header || object name`, and the root lists the SHA-256 of every
//! encrypted part. Most tests below check that one of those bindings holds.

use api_types::chunk::{ChunkEncryptionMeta, ChunkObjectStoreMeta, ChunkStorageMeta};
use api_types::common::EncryptionAlgorithm;
use chrono::{DateTime, TimeZone, Utc};
use sha2::Digest as _;
use uuid::Uuid;
use zeroize::Zeroizing;

use super::{
    codec::{compress, encode_with, seal},
    *,
};
use crate::{
    domain::{
        dek::Dek,
        derived_keys::DerivedKeys,
        recovery_key::{RecoveryKey, RecoverySecret},
    },
    model::{app_error::AppError, base::EncryptedData},
    test_fixtures::{legacy, recovery_v1},
};

// ---------------------------------------------------------------- helpers

/// The fixed legacy fixture DEK (0x00..0x1f).
fn dek() -> Dek {
    Dek {
        key: Zeroizing::new(legacy::DEK),
    }
}

/// Index keys of the fixture DEK.
fn keys() -> RecoveryIndexKeys {
    RecoveryIndexKeys::derive(&dek()).unwrap()
}

fn uuid(text: &str) -> Uuid {
    Uuid::parse_str(text).unwrap()
}

fn at(secs: i64) -> DateTime<Utc> {
    Utc.timestamp_opt(secs, 0).unwrap()
}

/// Storage id used by most tests.
fn storage_id() -> Uuid {
    uuid(recovery_v1::STORAGE_ID)
}

/// A small but complete body: two devices, two configs, a legacy chunk (with
/// its DB nonce) and a v2 chunk (no nonce), an active version with two chunks,
/// a second version and a version in the bin.
fn sample_body(generated_at: DateTime<Utc>) -> RecoveryIndexBody {
    let device_a = uuid("0193a5b0-7c00-7000-8000-0000000000d1");
    let device_b = uuid("0193a5b0-7c00-7000-8000-0000000000d2");
    let config_a = uuid("0193a5b0-7c00-7000-8000-0000000000c1");
    let config_b = uuid("0193a5b0-7c00-7000-8000-0000000000c2");
    let user = uuid(recovery_v1::USER_ID);
    let legacy_hash = hex::decode(legacy::CHUNK_SHA256_HEX).unwrap();
    let v2_hash = vec![0x0d; 32];
    RecoveryIndexBody {
        user_id: user,
        storage_id: storage_id(),
        generated_at,
        skipped_versions: 1,
        devices: vec![
            IndexDevice {
                id: device_a,
                display_name: Some("Work laptop".to_string()),
                platform: "macos".to_string(),
            },
            IndexDevice {
                id: device_b,
                display_name: None,
                platform: "windows".to_string(),
            },
        ],
        configs: vec![
            IndexConfig {
                id: config_a,
                device_id: device_a,
                display_name: "Documents".to_string(),
                encrypted_source_dir: vec![1, 2, 3, 4, 5],
                source_dir_nonce: vec![0x11; 12],
            },
            IndexConfig {
                id: config_b,
                device_id: device_b,
                display_name: "Photos".to_string(),
                encrypted_source_dir: vec![6, 7, 8],
                source_dir_nonce: vec![0x22; 12],
            },
        ],
        chunks: vec![
            IndexChunk {
                hash: legacy_hash,
                size: legacy::CHUNK_PLAINTEXT.len() as u64,
                storage_meta: ChunkStorageMeta::ObjectStore(ChunkObjectStoreMeta {
                    key: format!("{}/{}", recovery_v1::USER_ID, legacy::CHUNK_SHA256_HEX),
                    hash: legacy::CHUNK_SHA256_HEX.to_string(),
                    encryption: Some(ChunkEncryptionMeta {
                        nonce: legacy::CHUNK_NONCE.to_vec(),
                        algorithm: EncryptionAlgorithm::Aes256Gcm,
                    }),
                }),
            },
            IndexChunk {
                hash: v2_hash.clone(),
                size: 4096,
                storage_meta: ChunkStorageMeta::ObjectStore(ChunkObjectStoreMeta {
                    key: format!("{}/{}", recovery_v1::USER_ID, hex::encode(&v2_hash)),
                    hash: hex::encode(&v2_hash),
                    encryption: None,
                }),
            },
        ],
        versions: vec![
            IndexVersion {
                id: uuid("0193a5b0-7c00-7000-8000-0000000000e1"),
                config_id: config_a,
                device_id: device_a,
                encrypted_name: vec![0xaa; 20],
                name_nonce: vec![0x33; 12],
                version: 1,
                size: legacy::CHUNK_PLAINTEXT.len() as u64 + 4096,
                modified_at: at(1_765_000_000),
                state: VersionState::Active,
                chunk_refs: vec![0, 1],
            },
            IndexVersion {
                id: uuid("0193a5b0-7c00-7000-8000-0000000000e2"),
                config_id: config_a,
                device_id: device_a,
                encrypted_name: vec![0xaa; 20],
                name_nonce: vec![0x34; 12],
                version: 2,
                size: 4096,
                modified_at: at(1_765_100_000),
                state: VersionState::Active,
                chunk_refs: vec![1],
            },
            IndexVersion {
                id: uuid("0193a5b0-7c00-7000-8000-0000000000e3"),
                config_id: config_b,
                device_id: device_b,
                encrypted_name: vec![0xbb; 9],
                name_nonce: vec![0x35; 12],
                version: 1,
                size: legacy::CHUNK_PLAINTEXT.len() as u64,
                modified_at: at(1_765_200_000),
                state: VersionState::Bin,
                chunk_refs: vec![0],
            },
        ],
    }
}

/// A nonce source that yields `base`, then `base` with the last byte + 1, ...
fn counter_nonces(base: [u8; NONCE_LEN]) -> impl FnMut() -> RecoveryIndexResult<[u8; NONCE_LEN]> {
    let mut next = base;
    move || {
        let current = next;
        next[NONCE_LEN - 1] = next[NONCE_LEN - 1].wrapping_add(1);
        Ok(current)
    }
}

/// Encodes with counter nonces and the given object size limit.
fn encode_test(body: &RecoveryIndexBody, slot: Slot, max_object_len: usize) -> EncodedIndex {
    let mut nonces = counter_nonces([0x01; NONCE_LEN]);
    encode_with(&keys(), body, slot, &mut nonces, max_object_len).unwrap()
}

/// Decodes the root and assembles the parts of an encoded slot.
fn decode_all(encoded: &EncodedIndex) -> RecoveryIndexResult<RecoveryIndexBody> {
    let root = decode_root(&keys(), &encoded.root.name, &encoded.root.bytes)?;
    let parts: Vec<&[u8]> = encoded.parts.iter().map(|p| p.bytes.as_slice()).collect();
    assemble(&keys(), &root, &parts)
}

fn slot(i: u8) -> Slot {
    Slot::new(i).unwrap()
}

// ---------------------------------------------------------------- round trips

/// A small body fits one part and decodes back to the same value.
#[test]
fn round_trip_single_part() {
    let body = sample_body(at(1_765_300_000));
    let encoded = encode(&keys(), &body, slot(0)).unwrap();
    assert_eq!(encoded.parts.len(), 1);
    assert_eq!(encoded.root.name, root_name(storage_id(), slot(0)));
    assert_eq!(
        encoded.parts[0].name,
        part_name(storage_id(), slot(0), 0).unwrap()
    );

    let root = decode_root(&keys(), &encoded.root.name, &encoded.root.bytes).unwrap();
    assert_eq!(root.slot, slot(0));
    assert_eq!(root.storage_id, storage_id());
    assert_eq!(root.generated_at, body.generated_at);
    assert_eq!(root.part_count(), 1);
    assert_eq!(decode_all(&encoded).unwrap(), body);
}

/// The production encoder uses a fresh random nonce per object, so writing the
/// same body twice gives different bytes that both decode.
#[test]
fn production_encode_uses_random_nonces() {
    let body = sample_body(at(1));
    let a = encode(&keys(), &body, slot(1)).unwrap();
    let b = encode(&keys(), &body, slot(1)).unwrap();
    assert_ne!(a.root.bytes, b.root.bytes);
    assert_ne!(a.parts[0].bytes[12..24], b.parts[0].bytes[12..24]);
    assert_eq!(decode_all(&a).unwrap(), body);
    assert_eq!(decode_all(&b).unwrap(), body);
}

/// With a tiny object limit the body is split into many parts; every part
/// respects the limit, parts are named 000, 001, ... and the body decodes.
#[test]
fn multi_part_round_trip() {
    let body = sample_body(at(2));
    let limit = HEADER_LEN + TAG_LEN + 50;
    let encoded = encode_test(&body, slot(2), limit);
    assert!(encoded.parts.len() > 3, "expected many parts");
    for (index, part) in encoded.parts.iter().enumerate() {
        assert!(part.bytes.len() <= limit);
        assert_eq!(part.name, part_name(storage_id(), slot(2), index).unwrap());
    }
    assert_eq!(decode_all(&encoded).unwrap(), body);
}

/// A body with no versions still produces one part and round-trips.
#[test]
fn empty_body_round_trip() {
    let mut body = sample_body(at(3));
    body.versions.clear();
    body.chunks.clear();
    let encoded = encode_test(&body, slot(0), MAX_OBJECT_LEN);
    assert_eq!(encoded.parts.len(), 1);
    assert_eq!(decode_all(&encoded).unwrap(), body);
}

/// An object limit that leaves no room for data is refused, not looped on.
#[test]
fn object_limit_smaller_than_header_is_refused() {
    let mut nonces = counter_nonces([0; NONCE_LEN]);
    let result = encode_with(
        &keys(),
        &sample_body(at(0)),
        slot(0),
        &mut nonces,
        HEADER_LEN + TAG_LEN,
    );
    assert!(matches!(result, Err(RecoveryIndexError::TooLarge(_))));
}

/// The real limit: an incompressible body larger than 4 MiB is split so that
/// no object exceeds 4 MiB including header and tag, and the first part is
/// filled exactly to the limit.
#[test]
fn max_part_size_bound() {
    use rand::RngCore;
    let mut body = sample_body(at(4));
    let mut noise = vec![0u8; 5 * 1024 * 1024];
    rand::rng().fill_bytes(&mut noise);
    body.versions[0].encrypted_name = noise;
    let encoded = encode(&keys(), &body, slot(0)).unwrap();
    assert!(encoded.parts.len() >= 2);
    for part in &encoded.parts {
        assert!(part.bytes.len() <= MAX_OBJECT_LEN);
    }
    assert_eq!(encoded.parts[0].bytes.len(), MAX_OBJECT_LEN);
    assert_eq!(decode_all(&encoded).unwrap(), body);
}

/// A reader refuses an object over 4 MiB even when its header is valid.
#[test]
fn oversized_object_is_refused() {
    let encoded = encode_test(&sample_body(at(5)), slot(0), MAX_OBJECT_LEN);
    let mut big = encoded.parts[0].bytes.clone();
    big.resize(MAX_OBJECT_LEN + 1, 0);
    let result = decode_part(&keys(), &encoded.parts[0].name, &big);
    assert!(matches!(result, Err(RecoveryIndexError::TooLarge(_))));
}

// ---------------------------------------------------------------- tampering

/// Flipping any single header byte of a root or a part is detected: either the
/// header parser refuses it or AES-GCM authentication fails (the header is AAD).
#[test]
fn every_header_byte_tampered_is_rejected() {
    let encoded = encode_test(&sample_body(at(6)), slot(0), MAX_OBJECT_LEN);
    for i in 0..HEADER_LEN {
        let mut root = encoded.root.bytes.clone();
        root[i] ^= 0x01;
        assert!(
            decode_root(&keys(), &encoded.root.name, &root).is_err(),
            "root header byte {i}"
        );
        let mut part = encoded.parts[0].bytes.clone();
        part[i] ^= 0x01;
        assert!(
            decode_part(&keys(), &encoded.parts[0].name, &part).is_err(),
            "part header byte {i}"
        );
    }
}

/// Flipping a ciphertext or tag byte fails authentication.
#[test]
fn ciphertext_tampering_is_rejected() {
    let encoded = encode_test(&sample_body(at(7)), slot(0), MAX_OBJECT_LEN);
    for i in [HEADER_LEN, encoded.root.bytes.len() - 1] {
        let mut root = encoded.root.bytes.clone();
        root[i] ^= 0x80;
        assert_eq!(
            decode_root(&keys(), &encoded.root.name, &root),
            Err(RecoveryIndexError::AuthenticationFailed)
        );
    }
    let mut part = encoded.parts[0].bytes.clone();
    part[HEADER_LEN + 1] ^= 0x80;
    assert_eq!(
        decode_part(&keys(), &encoded.parts[0].name, &part).map(|_| ()),
        Err(RecoveryIndexError::AuthenticationFailed)
    );
}

/// An object only opens under its own name: a part moved to another position,
/// another slot or another storage fails authentication, and so does a root.
#[test]
fn objects_are_bound_to_their_name() {
    let body = sample_body(at(8));
    let encoded = encode_test(&body, slot(1), HEADER_LEN + TAG_LEN + 100);
    assert!(encoded.parts.len() >= 2);
    let part0 = &encoded.parts[0].bytes;
    let other_storage = uuid("0193a5b0-7c00-7000-8000-0000000000a2");
    for wrong in [
        part_name(storage_id(), slot(1), 1).unwrap(),
        part_name(storage_id(), slot(0), 0).unwrap(),
        part_name(storage_id(), slot(2), 0).unwrap(),
        part_name(other_storage, slot(1), 0).unwrap(),
    ] {
        assert_eq!(
            decode_part(&keys(), &wrong, part0).map(|_| ()),
            Err(RecoveryIndexError::AuthenticationFailed),
            "{wrong}"
        );
    }
    for wrong in [
        root_name(storage_id(), slot(0)),
        root_name(other_storage, slot(1)),
    ] {
        assert_eq!(
            decode_root(&keys(), &wrong, &encoded.root.bytes),
            Err(RecoveryIndexError::AuthenticationFailed),
            "{wrong}"
        );
    }
}

/// A root under a part name, a part under a root name, or a non-recovery name
/// is refused before decryption.
#[test]
fn kind_and_name_type_must_match() {
    let encoded = encode_test(&sample_body(at(9)), slot(0), MAX_OBJECT_LEN);
    assert_eq!(
        decode_root(&keys(), &encoded.root.name, &encoded.parts[0].bytes),
        Err(RecoveryIndexError::WrongKind {
            expected: "root",
            found: "part"
        })
    );
    assert_eq!(
        decode_part(&keys(), &encoded.parts[0].name, &encoded.root.bytes).map(|_| ()),
        Err(RecoveryIndexError::WrongKind {
            expected: "part",
            found: "root"
        })
    );
    assert!(matches!(
        decode_root(&keys(), &encoded.parts[0].name, &encoded.root.bytes),
        Err(RecoveryIndexError::InvalidName(_))
    ));
    assert!(matches!(
        decode_part(&keys(), KEYFILE_NAME, &encoded.parts[0].bytes),
        Err(RecoveryIndexError::InvalidName(_))
    ));
}

/// Parts given in the wrong order fail the root's hash check.
#[test]
fn swapped_parts_are_rejected() {
    let encoded = encode_test(&sample_body(at(10)), slot(0), HEADER_LEN + TAG_LEN + 100);
    let root = decode_root(&keys(), &encoded.root.name, &encoded.root.bytes).unwrap();
    let mut parts: Vec<&[u8]> = encoded.parts.iter().map(|p| p.bytes.as_slice()).collect();
    parts.swap(0, 1);
    assert_eq!(
        assemble(&keys(), &root, &parts),
        Err(RecoveryIndexError::PartHashMismatch { index: 0 })
    );
}

/// A part left over from an older write of the same slot is authentic under
/// its name (same key, same name), so only the root's SHA-256 list catches it.
#[test]
fn stale_part_from_older_write_is_rejected() {
    let old = encode_test(&sample_body(at(11)), slot(2), HEADER_LEN + TAG_LEN + 100);
    let mut newer_body = sample_body(at(12));
    newer_body.skipped_versions = 0;
    let mut nonces = counter_nonces([0x77; NONCE_LEN]);
    let new = encode_with(
        &keys(),
        &newer_body,
        slot(2),
        &mut nonces,
        HEADER_LEN + TAG_LEN + 100,
    )
    .unwrap();
    assert_eq!(old.parts[0].name, new.parts[0].name);

    // The stale part decrypts on its own ...
    assert!(decode_part(&keys(), &new.parts[0].name, &old.parts[0].bytes).is_ok());

    // ... but the new root refuses it.
    let root = decode_root(&keys(), &new.root.name, &new.root.bytes).unwrap();
    let mut parts: Vec<&[u8]> = new.parts.iter().map(|p| p.bytes.as_slice()).collect();
    parts[0] = &old.parts[0].bytes;
    assert_eq!(
        assemble(&keys(), &root, &parts),
        Err(RecoveryIndexError::PartHashMismatch { index: 0 })
    );
}

/// Missing or extra parts are reported as a count mismatch.
#[test]
fn part_count_mismatch_is_rejected() {
    let encoded = encode_test(&sample_body(at(13)), slot(0), HEADER_LEN + TAG_LEN + 100);
    let root = decode_root(&keys(), &encoded.root.name, &encoded.root.bytes).unwrap();
    let parts: Vec<&[u8]> = encoded.parts.iter().map(|p| p.bytes.as_slice()).collect();
    assert!(matches!(
        assemble(&keys(), &root, &parts[..parts.len() - 1]),
        Err(RecoveryIndexError::PartCountMismatch { .. })
    ));
    let mut extra = parts.clone();
    extra.push(parts[0]);
    assert!(matches!(
        assemble(&keys(), &root, &extra),
        Err(RecoveryIndexError::PartCountMismatch { .. })
    ));
}

/// A root cut short at any point is refused (truncated header, or a cut that
/// removes tag bytes and fails authentication).
#[test]
fn truncated_root_is_rejected() {
    let encoded = encode_test(&sample_body(at(14)), slot(0), MAX_OBJECT_LEN);
    let full = &encoded.root.bytes;
    for len in [
        0,
        3,
        4,
        23,
        24,
        HEADER_LEN + TAG_LEN - 1,
        HEADER_LEN + TAG_LEN,
        full.len() - 1,
    ] {
        let result = decode_root(&keys(), &encoded.root.name, &full[..len]);
        assert!(result.is_err(), "length {len}");
    }
    assert!(matches!(
        decode_root(&keys(), &encoded.root.name, &full[..10]),
        Err(RecoveryIndexError::Truncated { what: "root", .. })
    ));
}

/// A part cut short is refused on its own and by the root's hash check.
#[test]
fn truncated_part_is_rejected() {
    let encoded = encode_test(&sample_body(at(15)), slot(0), MAX_OBJECT_LEN);
    let full = &encoded.parts[0].bytes;
    for len in [0, 10, HEADER_LEN, HEADER_LEN + TAG_LEN - 1, full.len() - 1] {
        assert!(
            decode_part(&keys(), &encoded.parts[0].name, &full[..len]).is_err(),
            "length {len}"
        );
    }
    let root = decode_root(&keys(), &encoded.root.name, &encoded.root.bytes).unwrap();
    assert_eq!(
        assemble(&keys(), &root, &[&full[..full.len() - 1]]),
        Err(RecoveryIndexError::PartHashMismatch { index: 0 })
    );
}

/// Objects encrypted under another DEK fail authentication.
#[test]
fn wrong_key_is_rejected() {
    let encoded = encode_test(&sample_body(at(16)), slot(0), MAX_OBJECT_LEN);
    let other = RecoveryIndexKeys::derive(&Dek {
        key: Zeroizing::new([0x42; 32]),
    })
    .unwrap();
    assert_eq!(
        decode_root(&other, &encoded.root.name, &encoded.root.bytes),
        Err(RecoveryIndexError::AuthenticationFailed)
    );
    assert_eq!(
        decode_part(&other, &encoded.parts[0].name, &encoded.parts[0].bytes).map(|_| ()),
        Err(RecoveryIndexError::AuthenticationFailed)
    );
}

/// A file that is not a recovery object is reported as such.
#[test]
fn missing_magic_is_reported() {
    let encoded = encode_test(&sample_body(at(17)), slot(0), MAX_OBJECT_LEN);
    let mut root = encoded.root.bytes.clone();
    root[0..4].copy_from_slice(b"CLv2");
    assert_eq!(
        decode_root(&keys(), &encoded.root.name, &root),
        Err(RecoveryIndexError::NotRecoveryObject)
    );
}

// ---------------------------------------------------------------- versions

/// Unknown format, algorithm, kind, compression or key version is refused with
/// a typed error that tells the user to update the recovery tool. Nothing is
/// guessed and nothing is decrypted.
#[test]
fn unknown_versions_say_update_the_tool() {
    let encoded = encode_test(&sample_body(at(18)), slot(0), MAX_OBJECT_LEN);
    let cases: [(usize, u8, RecoveryIndexError); 5] = [
        (4, 2, RecoveryIndexError::UnsupportedFormat(2)),
        (
            5,
            2,
            RecoveryIndexError::UnsupportedAlgorithm("2".to_string()),
        ),
        (6, 3, RecoveryIndexError::UnsupportedKind(3)),
        (7, 2, RecoveryIndexError::UnsupportedCompression(2)),
        (11, 2, RecoveryIndexError::UnsupportedKeyVersion(2)),
    ];
    for (offset, value, expected) in cases {
        let mut root = encoded.root.bytes.clone();
        root[offset] = value;
        let error = decode_root(&keys(), &encoded.root.name, &root).unwrap_err();
        assert_eq!(error, expected);
        assert!(error.needs_newer_tool());
        assert!(
            error.to_string().contains("update the recovery tool"),
            "{error}"
        );
    }
    let mut root = encoded.root.bytes.clone();
    root[8] = 1; // key_version = 0x01000001
    assert_eq!(
        decode_root(&keys(), &encoded.root.name, &root),
        Err(RecoveryIndexError::UnsupportedKeyVersion(0x0100_0001))
    );
}

/// The header layout is exactly the documented one.
#[test]
fn header_layout_matches_spec() {
    let header = IndexHeader::new(ObjectKind::Part, [0xc0; NONCE_LEN]).encode();
    assert_eq!(&header[0..4], b"CLRX");
    assert_eq!(header[4..12], [1, 1, 2, 1, 0, 0, 0, 1]);
    assert_eq!(header[12..24], [0xc0; 12]);
    assert_eq!(
        IndexHeader::new(ObjectKind::Root, [0; NONCE_LEN]).encode()[6],
        1
    );
}

/// Fields a later writer adds (at any level of the body, and in the root) are
/// ignored by this reader.
#[test]
fn unknown_json_fields_are_ignored() {
    let body = sample_body(at(19));
    let mut value = serde_json::to_value(&body).unwrap();
    value["future_top_level"] = serde_json::json!({"x": 1});
    value["devices"][0]["future_device_field"] = serde_json::json!("y");
    value["configs"][0]["future_config_field"] = serde_json::json!(2);
    value["chunks"][0]["future_chunk_field"] = serde_json::json!(true);
    value["versions"][0]["future_version_field"] = serde_json::json!([1, 2]);

    let compressed = compress(&serde_json::to_vec(&value).unwrap()).unwrap();
    let part_name0 = part_name(body.storage_id, slot(0), 0).unwrap();
    let part = seal(
        &keys(),
        ObjectKind::Part,
        [5; NONCE_LEN],
        &part_name0,
        &compressed,
    )
    .unwrap();

    let root_json = serde_json::json!({
        "generated_at": body.generated_at,
        "storage_id": body.storage_id,
        "part_count": 1,
        "part_sha256": [hex::encode(sha2::Sha256::digest(&part))],
        "future_root_field": "z",
    });
    let root_plain = compress(&serde_json::to_vec(&root_json).unwrap()).unwrap();
    let name = root_name(body.storage_id, slot(0));
    let root_bytes = seal(
        &keys(),
        ObjectKind::Root,
        [6; NONCE_LEN],
        &name,
        &root_plain,
    )
    .unwrap();

    let root = decode_root(&keys(), &name, &root_bytes).unwrap();
    assert_eq!(assemble(&keys(), &root, &[&part]).unwrap(), body);
}

/// A root whose inner storage id differs from its name, or a body whose
/// storage id or time differs from its root, is inconsistent and refused.
#[test]
fn root_and_body_must_agree() {
    let body = sample_body(at(20));
    let other = uuid("0193a5b0-7c00-7000-8000-0000000000a2");
    let name = root_name(body.storage_id, slot(0));
    let root_json = serde_json::json!({
        "generated_at": body.generated_at, "storage_id": other,
        "part_count": 1, "part_sha256": [hex::encode([0u8; 32])],
    });
    let root_plain = compress(&serde_json::to_vec(&root_json).unwrap()).unwrap();
    let root_bytes = seal(
        &keys(),
        ObjectKind::Root,
        [7; NONCE_LEN],
        &name,
        &root_plain,
    )
    .unwrap();
    assert!(matches!(
        decode_root(&keys(), &name, &root_bytes),
        Err(RecoveryIndexError::Inconsistent(_))
    ));

    // Body generated_at differs from the root's.
    let encoded = encode_test(&body, slot(0), MAX_OBJECT_LEN);
    let mut root = decode_root(&keys(), &encoded.root.name, &encoded.root.bytes).unwrap();
    root.generated_at = at(21);
    assert!(matches!(
        assemble(&keys(), &root, &[&encoded.parts[0].bytes]),
        Err(RecoveryIndexError::Inconsistent(_))
    ));
}

/// A body with a dangling chunk, config or device reference is never encoded.
#[test]
fn inconsistent_body_is_not_encoded() {
    let mut body = sample_body(at(22));
    body.versions[0].chunk_refs.push(99);
    assert!(matches!(
        encode(&keys(), &body, slot(0)),
        Err(RecoveryIndexError::Inconsistent(_))
    ));
    let mut body = sample_body(at(22));
    body.versions[0].config_id = Uuid::nil();
    assert!(body.validate().is_err());
    let mut body = sample_body(at(22));
    body.configs[0].device_id = Uuid::nil();
    assert!(body.validate().is_err());
}

/// JSON errors never echo decrypted values (names, paths) into the message.
#[test]
fn json_errors_do_not_leak_values() {
    let bad = br#"{"skipped_versions": "SECRET-FILE-NAME.pdf"}"#;
    let error = serde_json::from_slice::<RecoveryIndexBody>(bad).unwrap_err();
    let ours = RecoveryIndexError::json("body", &error);
    assert!(!ours.to_string().contains("SECRET"), "{ours}");
    assert!(
        error.to_string().contains("SECRET"),
        "serde would have leaked it"
    );
}

/// Format errors convert to an integrity `AppError`, never something retryable.
#[test]
fn errors_convert_to_integrity_app_error() {
    let app: AppError = RecoveryIndexError::AuthenticationFailed.into();
    assert!(matches!(app, AppError::Integrity { .. }));
}

// ---------------------------------------------------------------- keys

/// The index key is deterministic, 32 bytes, and differs from every other
/// DEK-derived key; its Debug output hides it.
#[test]
fn index_key_is_separate_and_hidden() {
    let a = keys();
    let b = keys();
    assert_eq!(a.index_key[..], b.index_key[..]);
    let derived = DerivedKeys::derive(&dek()).unwrap();
    for other in [
        &derived.content_key,
        &derived.metadata_key,
        &derived.index_key,
    ] {
        assert_ne!(a.index_key[..], other[..]);
    }
    assert_ne!(a.index_key[..], legacy::DEK[..]);
    assert_eq!(format!("{a:?}"), "RecoveryIndexKeys { .. }");
}

// ---------------------------------------------------------------- keyfile

/// Keyfile built from a recovery row round-trips through JSON and unwraps to
/// the DEK with the right recovery key. It never contains a salt or password
/// wrap.
#[test]
fn keyfile_round_trip() {
    let dek = Dek::generate().unwrap();
    let secret = RecoverySecret::generate().unwrap();
    let recovery_key = RecoveryKey::derive(&secret).unwrap();
    let row = recovery_key.encrypt_dek(&dek).unwrap();
    let user = uuid(recovery_v1::USER_ID);

    let keyfile = RecoveryKeyfile::from_recovery_row(user, &row).unwrap();
    let json = keyfile.to_json().unwrap();
    let text = String::from_utf8(json.clone()).unwrap();
    assert!(
        !text.contains("salt") && !text.contains("password"),
        "{text}"
    );

    let parsed = RecoveryKeyfile::from_json(&json).unwrap();
    assert_eq!(parsed, keyfile);
    assert_eq!(parsed.user_id, user);
    assert_eq!(
        parsed.unwrap_dek(&recovery_key).unwrap().key[..],
        dek.key[..]
    );
}

/// A different recovery key fails authentication.
#[test]
fn keyfile_wrong_recovery_key_is_rejected() {
    let dek = Dek::generate().unwrap();
    let right = RecoveryKey::derive(&RecoverySecret::generate().unwrap()).unwrap();
    let wrong = RecoveryKey::derive(&RecoverySecret::generate().unwrap()).unwrap();
    let keyfile =
        RecoveryKeyfile::from_recovery_row(Uuid::nil(), &right.encrypt_dek(&dek).unwrap()).unwrap();
    assert_eq!(
        keyfile.unwrap_dek(&wrong).map(|_| ()),
        Err(RecoveryIndexError::AuthenticationFailed)
    );
}

/// Unknown keyfile format or algorithm says to update the tool; malformed
/// lengths and base64 are refused; unknown fields are ignored.
#[test]
fn keyfile_validation() {
    let base = |format: u32, algorithm: &str, nonce: &str, wrapped: &str| {
        serde_json::json!({
            "format": format, "user_id": recovery_v1::USER_ID, "algorithm": algorithm,
            "nonce": nonce, "wrapped_dek": wrapped, "future": {"a": 1},
        })
        .to_string()
    };
    use base64::{Engine, engine::general_purpose::STANDARD};
    let nonce = STANDARD.encode([1u8; 12]);
    let wrapped = STANDARD.encode([2u8; 48]);

    assert!(RecoveryKeyfile::from_json(base(1, "Aes256Gcm", &nonce, &wrapped).as_bytes()).is_ok());
    let err =
        RecoveryKeyfile::from_json(base(2, "Aes256Gcm", &nonce, &wrapped).as_bytes()).unwrap_err();
    assert_eq!(err, RecoveryIndexError::UnsupportedFormat(2));
    assert!(err.needs_newer_tool());
    let err =
        RecoveryKeyfile::from_json(base(1, "ChaCha20", &nonce, &wrapped).as_bytes()).unwrap_err();
    assert!(err.needs_newer_tool());
    assert!(matches!(
        RecoveryKeyfile::from_json(
            base(1, "Aes256Gcm", &STANDARD.encode([1u8; 11]), &wrapped).as_bytes()
        ),
        Err(RecoveryIndexError::InvalidKeyfile(_))
    ));
    assert!(matches!(
        RecoveryKeyfile::from_json(
            base(1, "Aes256Gcm", &nonce, &STANDARD.encode([2u8; 47])).as_bytes()
        ),
        Err(RecoveryIndexError::InvalidKeyfile(_))
    ));
    assert!(matches!(
        RecoveryKeyfile::from_json(base(1, "Aes256Gcm", "!!", &wrapped).as_bytes()),
        Err(RecoveryIndexError::InvalidBase64 { .. })
    ));
    let row = EncryptedData {
        algorithm: EncryptionAlgorithm::Aes256Gcm,
        nonce: vec![0; 8],
        ciphertext: vec![0; 48],
    };
    assert!(RecoveryKeyfile::from_recovery_row(Uuid::nil(), &row).is_err());
}

// ---------------------------------------------------------------- slots

/// Writer: the first missing or invalid slot wins; with all three valid, the
/// oldest `generated_at` is overwritten (lowest index on a tie).
#[test]
fn slot_to_write() {
    use SlotState::*;
    let v = |s| Valid {
        generated_at: at(s),
    };
    assert_eq!(choose_slot_to_write(&[Missing, Missing, Missing]), slot(0));
    assert_eq!(choose_slot_to_write(&[v(5), Missing, v(1)]), slot(1));
    assert_eq!(choose_slot_to_write(&[v(5), v(6), Invalid]), slot(2));
    assert_eq!(choose_slot_to_write(&[Invalid, Missing, v(1)]), slot(0));
    assert_eq!(choose_slot_to_write(&[v(5), v(1), v(9)]), slot(1));
    assert_eq!(choose_slot_to_write(&[v(9), v(8), v(7)]), slot(2));
    assert_eq!(choose_slot_to_write(&[v(3), v(3), v(4)]), slot(0));
}

/// Reader: newest valid first, invalid and missing slots skipped.
#[test]
fn slot_to_read() {
    use SlotState::*;
    let v = |s| Valid {
        generated_at: at(s),
    };
    assert_eq!(choose_slot_to_read(&[Missing, Invalid, Missing]), None);
    assert_eq!(choose_slot_to_read(&[v(1), v(3), v(2)]), Some(slot(1)));
    assert_eq!(
        choose_slot_to_read(&[v(1), Invalid, Missing]),
        Some(slot(0))
    );
    assert_eq!(
        read_order(&[v(1), v(3), v(2)]),
        vec![slot(1), slot(2), slot(0)]
    );
    assert_eq!(read_order(&[v(2), Invalid, v(2)]), vec![slot(0), slot(2)]);
}

/// After a write, the slot just written becomes the one read first, and the
/// next write goes elsewhere: three writes cycle through all slots.
#[test]
fn slots_rotate_round_robin() {
    let mut states = [SlotState::Missing; SLOT_COUNT];
    let mut written = Vec::new();
    for t in 1..=6 {
        let s = choose_slot_to_write(&states);
        states[usize::from(s.index())] = SlotState::Valid {
            generated_at: at(t),
        };
        assert_eq!(choose_slot_to_read(&states), Some(s));
        written.push(s.index());
    }
    assert_eq!(written, vec![0, 1, 2, 0, 1, 2]);
}

// ---------------------------------------------------------------- golden fixtures

/// Reads the golden fixtures as an offline tool would: recovery secret ->
/// keyfile -> DEK -> root -> parts -> body, and compares with `body.json`.
#[test]
fn golden_fixtures_decode() {
    let secret = RecoverySecret::from_display_string(recovery_v1::RECOVERY_KEY_DISPLAY).unwrap();
    let recovery_key = RecoveryKey::derive(&secret).unwrap();
    let keyfile = RecoveryKeyfile::from_json(recovery_v1::KEYFILE).unwrap();
    let dek = keyfile.unwrap_dek(&recovery_key).unwrap();
    assert_eq!(dek.key[..], legacy::DEK[..]);

    let keys = RecoveryIndexKeys::derive(&dek).unwrap();
    let root = decode_root(&keys, &recovery_v1::root_name(), recovery_v1::ROOT).unwrap();
    assert_eq!(root.part_count(), recovery_v1::PARTS.len());
    let body = assemble(&keys, &root, recovery_v1::PARTS).unwrap();
    let expected: RecoveryIndexBody = serde_json::from_str(recovery_v1::BODY_JSON).unwrap();
    assert_eq!(body, expected);
    assert_eq!(body, sample_body(recovery_v1::generated_at()));
}

/// Encoding the fixture body with the fixture nonces and part size gives the
/// fixture bytes exactly, so the writer cannot drift from the format.
#[test]
fn golden_fixtures_encode_byte_identical() {
    let body: RecoveryIndexBody = serde_json::from_str(recovery_v1::BODY_JSON).unwrap();
    let mut nonces = counter_nonces(recovery_v1::FIRST_NONCE);
    let encoded = encode_with(
        &keys(),
        &body,
        recovery_v1::slot(),
        &mut nonces,
        recovery_v1::MAX_OBJECT_LEN,
    )
    .unwrap();
    assert_eq!(encoded.root.name, recovery_v1::root_name());
    assert_eq!(encoded.root.bytes, recovery_v1::ROOT);
    assert_eq!(encoded.parts.len(), recovery_v1::PARTS.len());
    for (index, part) in encoded.parts.iter().enumerate() {
        assert_eq!(part.name, recovery_v1::part_name(index));
        assert_eq!(part.bytes, recovery_v1::PARTS[index], "part {index}");
    }

    // The keyfile built from the fixture row is byte-identical too.
    let row = EncryptedData {
        algorithm: EncryptionAlgorithm::Aes256Gcm,
        nonce: recovery_v1::KEYFILE_NONCE.to_vec(),
        ciphertext: RecoveryKeyfile::from_json(recovery_v1::KEYFILE)
            .unwrap()
            .wrapped_dek,
    };
    let keyfile = RecoveryKeyfile::from_recovery_row(uuid(recovery_v1::USER_ID), &row).unwrap();
    assert_eq!(keyfile.to_json().unwrap(), recovery_v1::KEYFILE);
}

/// The index key of the fixture DEK equals the value computed independently
/// with Python's standard library (`hmac`/`hashlib` HKDF-SHA256).
#[test]
fn golden_index_key() {
    assert_eq!(
        hex::encode(&keys().index_key[..]),
        recovery_v1::INDEX_KEY_HEX
    );
}

// ------------------------------------------------- server export mapping

/// The server's recovery export types (`api_types::recovery_export`) map 1:1 onto
/// the index body: the JSON of an exported device, config and chunk parses as
/// `IndexDevice`, `IndexConfig` and `IndexChunk`, and an exported version parses
/// as `IndexVersion` once its inline `chunks` are swapped for `chunk_refs`. Byte
/// fields keep the exact same base64 text both ways, so the writer copies them
/// without re-encoding.
#[test]
fn server_export_page_maps_onto_the_index_body() {
    use api_types::recovery_export::{
        RecoveryExportChunk, RecoveryExportConfig, RecoveryExportDevice, RecoveryExportVersion,
        RecoveryExportVersionState,
    };

    let device = RecoveryExportDevice {
        id: Uuid::now_v7(),
        display_name: None,
        platform: "windows".into(),
    };
    let config = RecoveryExportConfig {
        id: Uuid::now_v7(),
        device_id: device.id,
        display_name: "Photos".into(),
        encrypted_source_dir: vec![0xFB, 0xFF, 0x00, 0x10],
        source_dir_nonce: vec![3; 12],
    };
    let chunk = RecoveryExportChunk {
        hash: vec![0xEE; 32],
        size: 4_194_304,
        storage_meta: ChunkStorageMeta::ObjectStore(ChunkObjectStoreMeta {
            key: "u/obj".into(),
            hash: "ee".into(),
            encryption: None,
        }),
    };
    let version = RecoveryExportVersion {
        id: Uuid::now_v7(),
        config_id: config.id,
        device_id: device.id,
        encrypted_name: vec![0x3E, 0x3F],
        name_nonce: vec![5; 12],
        version: 7,
        size: 4_194_304,
        modified_at: Utc.with_ymd_and_hms(2026, 1, 2, 3, 4, 5).unwrap(),
        state: RecoveryExportVersionState::Bin,
        chunks: vec![chunk.clone()],
    };

    // Device, config and chunk: the export JSON is a valid body JSON as is.
    let device_json = serde_json::to_value(&device).unwrap();
    let index_device: IndexDevice = serde_json::from_value(device_json.clone()).unwrap();
    assert_eq!(serde_json::to_value(&index_device).unwrap(), device_json);

    let config_json = serde_json::to_value(&config).unwrap();
    let index_config: IndexConfig = serde_json::from_value(config_json.clone()).unwrap();
    assert_eq!(
        index_config.encrypted_source_dir,
        config.encrypted_source_dir
    );
    assert_eq!(index_config.source_dir_nonce, config.source_dir_nonce);
    assert_eq!(serde_json::to_value(&index_config).unwrap(), config_json);

    let chunk_json = serde_json::to_value(&chunk).unwrap();
    let index_chunk: IndexChunk = serde_json::from_value(chunk_json.clone()).unwrap();
    assert_eq!(index_chunk.hash, chunk.hash);
    assert_eq!(index_chunk.storage_meta, chunk.storage_meta);
    assert_eq!(serde_json::to_value(&index_chunk).unwrap(), chunk_json);

    // Version: same fields, with chunk_refs in place of the inline chunks.
    let mut version_json = serde_json::to_value(&version).unwrap();
    let object = version_json.as_object_mut().unwrap();
    object.remove("chunks");
    object.insert("chunk_refs".into(), serde_json::json!([0]));
    let index_version: IndexVersion = serde_json::from_value(version_json.clone()).unwrap();
    assert_eq!(index_version.encrypted_name, version.encrypted_name);
    assert_eq!(index_version.name_nonce, version.name_nonce);
    assert_eq!(index_version.state, VersionState::Bin);
    assert_eq!(serde_json::to_value(&index_version).unwrap(), version_json);
}
