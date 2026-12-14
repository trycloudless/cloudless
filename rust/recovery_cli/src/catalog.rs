//! The decrypted view of the opened indexes: devices, backed-up folders,
//! files and their versions, and which versions a command works on.
//!
//! Files are grouped per backed-up folder (config) and decrypted path, so the
//! same path on two devices stays two files (device isolation).

use std::collections::{BTreeMap, HashMap};

use api_types::restore_file_info::RestoreChunkInfo;
use chrono::{DateTime, Utc};
use cloudless_core::domain::{
    metadata_crypto::decrypt_bytes,
    recovery_index::{IndexChunk, RecoveryIndexBody, Slot, VersionState},
};
use uuid::Uuid;

use crate::paths::{relative_restore_path, unique_names};

/// One storage whose index opened.
#[derive(Debug)]
pub struct StorageCatalog {
    pub storage_id: Uuid,
    pub slot: Slot,
    pub generated_at: DateTime<Utc>,
    pub skipped_versions: u64,
    /// The index's chunk table; versions refer to it by position.
    pub chunks: Vec<IndexChunk>,
}

/// A device, with its output folder name.
#[derive(Debug, Clone)]
pub struct DeviceInfo {
    pub label: String,
    pub platform: String,
    pub dir_name: String,
}

/// A backed-up folder, with its output folder name.
#[derive(Debug, Clone)]
pub struct ConfigInfo {
    pub device_id: Uuid,
    pub label: String,
    /// The decrypted source folder; `None` if it could not be decrypted.
    pub source_dir: Option<String>,
    pub dir_name: String,
}

/// One stored version of a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionEntry {
    pub version: u32,
    pub size: u64,
    pub modified_at: DateTime<Utc>,
    pub state: VersionState,
    pub chunk_refs: Vec<u32>,
}

/// One file: every version of one path in one backed-up folder.
#[derive(Debug, Clone)]
pub struct FileEntry {
    /// Position of its storage in [`Catalog::storages`].
    pub storage: usize,
    pub config_id: Uuid,
    pub device_id: Uuid,
    /// The decrypted original path; `None` when it could not be decrypted.
    pub name: Option<String>,
    /// Path relative to the backed-up folder, or why there is none.
    pub relative: Result<String, String>,
    /// Newest first.
    pub versions: Vec<VersionEntry>,
}

impl FileEntry {
    /// What to show for this file: the relative path, else the original name,
    /// else a placeholder.
    pub fn display_name(&self) -> String {
        match (&self.relative, &self.name) {
            (Ok(relative), _) => relative.clone(),
            (Err(_), Some(name)) => name.clone(),
            (Err(_), None) => "<name could not be decrypted>".to_string(),
        }
    }
}

/// Which versions to work on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Selection {
    /// Every version, not only the latest.
    pub all_versions: bool,
    /// Also files (and versions) in the bin.
    pub include_bin: bool,
}

/// One version picked for a command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Picked<'a> {
    pub version: &'a VersionEntry,
    /// True for the file's main version (written under the plain name).
    pub latest: bool,
}

/// The versions of one file a command works on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FilePick<'a> {
    /// The main version first, then older ones with `--all-versions`.
    Versions(Vec<Picked<'a>>),
    /// The file is only in the bin and `--include-bin` was not given.
    BinOnly,
}

/// Picks versions of a file (versions newest first).
///
/// The main version is the newest ACTIVE version. A file with no active
/// version is in the bin: it is skipped unless `include_bin`, and then its
/// newest version is the main one. `all_versions` adds every other version,
/// bin versions only with `include_bin`. There is never a fallback to an older
/// version because the newest one is damaged: that is the caller's failure.
pub fn pick(versions: &[VersionEntry], selection: Selection) -> FilePick<'_> {
    let main = versions
        .iter()
        .find(|v| v.state == VersionState::Active)
        .or_else(|| versions.first().filter(|_| selection.include_bin));
    let Some(main) = main else {
        return FilePick::BinOnly;
    };
    let mut picked = vec![Picked {
        version: main,
        latest: true,
    }];
    if selection.all_versions {
        picked.extend(
            versions
                .iter()
                .filter(|v| !std::ptr::eq(*v, main))
                .filter(|v| v.state == VersionState::Active || selection.include_bin)
                .map(|version| Picked {
                    version,
                    latest: false,
                }),
        );
    }
    FilePick::Versions(picked)
}

/// Everything the commands need, decrypted.
#[derive(Debug, Default)]
pub struct Catalog {
    pub storages: Vec<StorageCatalog>,
    pub devices: BTreeMap<Uuid, DeviceInfo>,
    pub configs: BTreeMap<Uuid, ConfigInfo>,
    /// Sorted by device, folder and path.
    pub files: Vec<FileEntry>,
}

/// Groups versions into files: (storage position, config, decrypted name, or
/// the version id when the name does not decrypt).
type FileKey = (usize, Uuid, Result<String, Uuid>);

/// Decrypts a UTF-8 string encrypted with the metadata key.
fn decrypt_text(ciphertext: &[u8], nonce: &[u8], metadata_key: &[u8; 32]) -> Option<String> {
    if nonce.len() != 12 {
        return None;
    }
    let bytes = decrypt_bytes(ciphertext, nonce, metadata_key).ok()?;
    String::from_utf8(bytes).ok()
}

impl Catalog {
    /// Builds the catalog from opened bodies.
    pub fn build(bodies: Vec<(Slot, RecoveryIndexBody)>, metadata_key: &[u8; 32]) -> Self {
        let mut catalog = Catalog::default();
        let mut device_labels: BTreeMap<Uuid, (String, String)> = BTreeMap::new();
        let mut config_rows: BTreeMap<Uuid, (Uuid, String, Option<String>)> = BTreeMap::new();
        // (storage, config, name) → versions. Undecryptable names get a key of
        // their own each, so they are never merged.
        let mut grouped: BTreeMap<FileKey, (Uuid, Vec<VersionEntry>)> = BTreeMap::new();

        for (slot, body) in bodies {
            let storage = catalog.storages.len();
            for device in &body.devices {
                let label = device
                    .display_name
                    .clone()
                    .filter(|n| !n.trim().is_empty())
                    .unwrap_or_else(|| format!("{} device", device.platform));
                device_labels
                    .entry(device.id)
                    .or_insert((label, device.platform.clone()));
            }
            for config in &body.configs {
                let source = decrypt_text(
                    &config.encrypted_source_dir,
                    &config.source_dir_nonce,
                    metadata_key,
                );
                config_rows.entry(config.id).or_insert((
                    config.device_id,
                    config.display_name.clone(),
                    source,
                ));
            }
            for version in &body.versions {
                let name = decrypt_text(&version.encrypted_name, &version.name_nonce, metadata_key)
                    .ok_or(version.id);
                grouped
                    .entry((storage, version.config_id, name))
                    .or_insert_with(|| (version.device_id, Vec::new()))
                    .1
                    .push(VersionEntry {
                        version: version.version,
                        size: version.size,
                        modified_at: version.modified_at,
                        state: version.state,
                        chunk_refs: version.chunk_refs.clone(),
                    });
            }
            catalog.storages.push(StorageCatalog {
                storage_id: body.storage_id,
                slot,
                generated_at: body.generated_at,
                skipped_versions: body.skipped_versions,
                chunks: body.chunks,
            });
        }

        let device_items: Vec<(Uuid, String)> = device_labels
            .iter()
            .map(|(id, (label, _))| (*id, label.clone()))
            .collect();
        let device_dirs = unique_names(&device_items, "device");
        for (id, (label, platform)) in device_labels {
            let dir_name = device_dirs
                .get(&id)
                .cloned()
                .unwrap_or_else(|| id.to_string());
            catalog.devices.insert(
                id,
                DeviceInfo {
                    label,
                    platform,
                    dir_name,
                },
            );
        }

        // Folder names only need to be unique within their device.
        let mut per_device: HashMap<Uuid, Vec<(Uuid, String)>> = HashMap::new();
        for (id, (device_id, label, _)) in &config_rows {
            per_device
                .entry(*device_id)
                .or_default()
                .push((*id, label.clone()));
        }
        let mut config_dirs = HashMap::new();
        for items in per_device.values() {
            config_dirs.extend(unique_names(items, "folder"));
        }
        for (id, (device_id, label, source_dir)) in config_rows {
            let dir_name = config_dirs
                .get(&id)
                .cloned()
                .unwrap_or_else(|| id.to_string());
            catalog.configs.insert(
                id,
                ConfigInfo {
                    device_id,
                    label,
                    source_dir,
                    dir_name,
                },
            );
        }

        for ((storage, config_id, name), (device_id, mut versions)) in grouped {
            versions.sort_by_key(|v| std::cmp::Reverse(v.version));
            let source_dir = catalog
                .configs
                .get(&config_id)
                .and_then(|c| c.source_dir.as_deref());
            let (name, relative) = match name {
                Ok(name) => {
                    let relative =
                        relative_restore_path(&name, source_dir).map_err(|e| e.to_string());
                    (Some(name), relative)
                }
                Err(_) => (
                    None,
                    Err("the file name could not be decrypted".to_string()),
                ),
            };
            catalog.files.push(FileEntry {
                storage,
                config_id,
                device_id,
                name,
                relative,
                versions,
            });
        }
        catalog.sort_files();
        catalog
    }

    /// Sorts files by device label, folder label, then display name.
    fn sort_files(&mut self) {
        let devices = &self.devices;
        let configs = &self.configs;
        self.files.sort_by_cached_key(|f| {
            (
                devices.get(&f.device_id).map(|d| d.dir_name.clone()),
                configs.get(&f.config_id).map(|c| c.dir_name.clone()),
                f.display_name(),
            )
        });
    }

    /// The restore inputs for `version` of `file`, in chunk order.
    pub fn chunk_infos(
        &self,
        file: &FileEntry,
        version: &VersionEntry,
    ) -> Result<Vec<RestoreChunkInfo>, String> {
        let chunks = &self
            .storages
            .get(file.storage)
            .ok_or("unknown storage")?
            .chunks;
        version
            .chunk_refs
            .iter()
            .enumerate()
            .map(|(position, chunk_ref)| {
                let chunk = usize::try_from(*chunk_ref)
                    .ok()
                    .and_then(|r| chunks.get(r))
                    .ok_or("the index references a missing chunk")?;
                Ok(RestoreChunkInfo {
                    // The index has no chunk row id; restore only logs it.
                    chunk_id: Uuid::nil(),
                    chunk_index: i32::try_from(position).map_err(|_| "too many chunks")?,
                    hash: chunk.hash.clone(),
                    size: i64::try_from(chunk.size).map_err(|_| "chunk too large")?,
                    storage_meta: chunk.storage_meta.clone(),
                })
            })
            .collect()
    }

    /// The device and folder output names of `file`.
    pub fn folders_of(&self, file: &FileEntry) -> (String, String) {
        let device = self
            .devices
            .get(&file.device_id)
            .map(|d| d.dir_name.clone())
            .unwrap_or_else(|| file.device_id.to_string());
        let config = self
            .configs
            .get(&file.config_id)
            .map(|c| c.dir_name.clone())
            .unwrap_or_else(|| file.config_id.to_string());
        (device, config)
    }
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;
    use cloudless_core::domain::{
        metadata_crypto::encrypt_bytes,
        recovery_index::{IndexConfig, IndexDevice, IndexVersion},
    };

    use super::*;

    /// A version with the given number and state, no chunks.
    fn v(version: u32, state: VersionState) -> VersionEntry {
        VersionEntry {
            version,
            size: 1,
            modified_at: Utc.timestamp_opt(0, 0).single().expect("time"),
            state,
            chunk_refs: vec![],
        }
    }

    /// The default pick is the newest active version only.
    #[test]
    fn default_pick_is_latest_active() {
        let versions = [v(3, VersionState::Active), v(2, VersionState::Active)];
        let FilePick::Versions(picked) = pick(&versions, Selection::default()) else {
            panic!("active file is picked");
        };
        assert_eq!(picked.len(), 1);
        assert_eq!(picked[0].version.version, 3);
        assert!(picked[0].latest);
    }

    /// A bin-only file is skipped by default and picked with --include-bin.
    #[test]
    fn bin_only_files_need_include_bin() {
        let versions = [v(2, VersionState::Bin), v(1, VersionState::Bin)];
        assert_eq!(pick(&versions, Selection::default()), FilePick::BinOnly);
        let FilePick::Versions(picked) = pick(
            &versions,
            Selection {
                include_bin: true,
                ..Selection::default()
            },
        ) else {
            panic!("picked with include_bin");
        };
        assert_eq!(picked[0].version.version, 2);
    }

    /// --all-versions adds older versions after the main one; bin versions
    /// only with --include-bin.
    #[test]
    fn all_versions_adds_older_versions() {
        let versions = [
            v(4, VersionState::Bin),
            v(3, VersionState::Active),
            v(2, VersionState::Active),
        ];
        let all = Selection {
            all_versions: true,
            include_bin: false,
        };
        let FilePick::Versions(picked) = pick(&versions, all) else {
            panic!("picked");
        };
        let numbers: Vec<u32> = picked.iter().map(|p| p.version.version).collect();
        assert_eq!(numbers, [3, 2]);
        let FilePick::Versions(picked) = pick(
            &versions,
            Selection {
                include_bin: true,
                ..all
            },
        ) else {
            panic!("picked");
        };
        let numbers: Vec<u32> = picked.iter().map(|p| p.version.version).collect();
        assert_eq!(numbers, [3, 4, 2]);
    }

    /// Builds a catalog from a body with two devices of the same name, a
    /// traversal name and an undecryptable name.
    #[test]
    fn builds_a_decrypted_catalog() {
        let key = [7u8; 32];
        let enc = |text: &str| encrypt_bytes(text.as_bytes(), &key).expect("encrypt");
        let (d1, d2, c1, c2) = (
            Uuid::now_v7(),
            Uuid::now_v7(),
            Uuid::now_v7(),
            Uuid::now_v7(),
        );
        let (src, src_nonce) = enc("/home/me/docs");
        let config = |id, device_id| IndexConfig {
            id,
            device_id,
            display_name: "Docs".into(),
            encrypted_source_dir: src.clone(),
            source_dir_nonce: src_nonce.clone(),
        };
        let version = |config_id, device_id, name: &str, number| {
            let (encrypted_name, name_nonce) = enc(name);
            IndexVersion {
                id: Uuid::now_v7(),
                config_id,
                device_id,
                encrypted_name,
                name_nonce,
                version: number,
                size: 0,
                modified_at: Utc.timestamp_opt(0, 0).single().expect("time"),
                state: VersionState::Active,
                chunk_refs: vec![],
            }
        };
        let mut broken = version(c1, d1, "x", 1);
        broken.encrypted_name = vec![0; 20];
        let body = RecoveryIndexBody {
            user_id: Uuid::now_v7(),
            storage_id: Uuid::now_v7(),
            generated_at: Utc.timestamp_opt(0, 0).single().expect("time"),
            skipped_versions: 0,
            devices: vec![
                IndexDevice {
                    id: d1,
                    display_name: Some("Laptop".into()),
                    platform: "macos".into(),
                },
                IndexDevice {
                    id: d2,
                    display_name: Some("laptop".into()),
                    platform: "linux".into(),
                },
            ],
            configs: vec![config(c1, d1), config(c2, d2)],
            chunks: vec![],
            versions: vec![
                version(c1, d1, "/home/me/docs/a.txt", 1),
                version(c1, d1, "/home/me/docs/a.txt", 2),
                // Same path on another device stays a separate file.
                version(c2, d2, "/home/me/docs/a.txt", 1),
                version(c1, d1, "/home/me/docs/../../etc/x", 1),
                broken,
            ],
        };
        let catalog = Catalog::build(vec![(Slot::ALL[0], body)], &key);

        assert_eq!(catalog.files.len(), 4);
        assert_ne!(catalog.devices[&d1].dir_name, catalog.devices[&d2].dir_name);
        let a_on_d1 = catalog
            .files
            .iter()
            .find(|f| f.device_id == d1 && f.relative.as_deref() == Ok("a.txt"))
            .expect("a.txt on device 1");
        assert_eq!(a_on_d1.versions.len(), 2);
        assert_eq!(a_on_d1.versions[0].version, 2, "newest first");
        assert!(catalog.files.iter().any(|f| f.device_id == d2));
        assert!(
            catalog
                .files
                .iter()
                .any(|f| f.relative.is_err() && f.name.is_some())
        );
        assert!(catalog.files.iter().any(|f| f.name.is_none()));
    }
}
