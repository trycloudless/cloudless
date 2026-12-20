//! Biometric unlock, tied to one account on one server in one app.
//!
//! An enrolment is a random 256-bit biometric key (BK) kept in the OS keychain
//! behind a biometric check, plus the account's encryption key (DEK) encrypted
//! with the BK and kept in the app's local store.
//!
//! Each enrolment belongs to a [`BiometricOwner`]: the app identifier, the API
//! server and the account id. The owner decides
//! - the keychain entry (service `<app identifier>.biometric`, account
//!   `biometric_key.<owner hash>`), so every account and app has its own entry;
//! - the store entry (`enrolment_v2.<owner hash>`), which also records the owner;
//! - the associated data of the AES-256-GCM encryption of the DEK, so a blob only
//!   decrypts for the owner it was made for.
//!
//! Unlock refuses before any biometric prompt when the signed-in account has no
//! enrolment. Enrolments made before owners were recorded (one shared keychain
//! entry and store entry) are removed: the user turns biometrics on again.
//!
//! The keychain and the store sit behind [`BiometricVault`] and
//! [`EnrolmentStore`] so the rules here are unit-tested with in-memory fakes;
//! the Tauri plugin adapters are at the bottom of this file.

use base64::{engine::general_purpose::STANDARD, Engine};
use cloudless_core::{domain::dek::Dek, model::base::EncryptedData};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;
use zeroize::Zeroizing;

/// File name of the local store that holds enrolment records.
pub const BIOMETRIC_STORE_PATH: &str = "biometric.json";

/// Prefix of the store key for one owner's enrolment record.
const ENROLMENT_KEY_PREFIX: &str = "enrolment_v2.";

/// Prefix of the keychain entry name for one owner's biometric key.
const KEYCHAIN_NAME_PREFIX: &str = "biometric_key.";

/// Version tag at the start of the associated data and of the owner hash input,
/// so a future layout can never be confused with this one.
const OWNER_TAG: &str = "cloudless-biometric-v2";

/// Store key set once the pre-owner enrolment has been cleaned up.
const LEGACY_CLEANUP_DONE_KEY: &str = "legacy_enrolment_removed";

/// Store keys and keychain entry used by enrolments made before owners were
/// recorded. Kept only so they can be removed.
const LEGACY_DEK_KEY: &str = "biometric_dek";
const LEGACY_ENABLED_KEY: &str = "biometric_enabled";
const LEGACY_KEYCHAIN_DOMAIN: &str = "app.cloudless.biometric";
const LEGACY_KEYCHAIN_NAME: &str = "biometric_key";

/// Who an enrolment belongs to: this app, this API server, this account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BiometricOwner {
    /// The app's bundle identifier (e.g. `com.cloudless.app`).
    pub app_identifier: String,
    /// The API server the account lives on, as configured at startup.
    pub server: String,
    /// The signed-in account.
    pub user_id: Uuid,
}

impl BiometricOwner {
    /// The owner fields joined with NUL separators after the version tag. NUL
    /// can't appear in an identifier, a URL or a UUID, so two different owners
    /// never give the same bytes.
    fn canonical(&self) -> String {
        format!(
            "{OWNER_TAG}\0{}\0{}\0{}",
            self.app_identifier, self.server, self.user_id
        )
    }

    /// Short stable id for this owner (hex SHA-256 of [`Self::canonical`]), used
    /// in the keychain and store names so they don't show the account id or URL.
    pub fn account_key(&self) -> String {
        Sha256::digest(self.canonical().as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    /// Keychain service for this app's biometric keys.
    pub fn keychain_domain(&self) -> String {
        format!("{}.biometric", self.app_identifier)
    }

    /// Keychain entry name for this owner's biometric key.
    pub fn keychain_name(&self) -> String {
        format!("{KEYCHAIN_NAME_PREFIX}{}", self.account_key())
    }

    /// Store key for this owner's enrolment record.
    fn store_key(&self) -> String {
        format!("{ENROLMENT_KEY_PREFIX}{}", self.account_key())
    }

    /// Associated data bound into the encryption of the DEK.
    fn aad(&self) -> Vec<u8> {
        self.canonical().into_bytes()
    }
}

/// What is saved in the local store for one enrolment: the owner in clear (so
/// it can be checked before any prompt) and the DEK encrypted with the BK.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct EnrolmentRecord {
    app_identifier: String,
    server: String,
    user_id: Uuid,
    blob: EncryptedData,
}

impl EnrolmentRecord {
    /// True when this record was made for exactly `owner`.
    fn is_for(&self, owner: &BiometricOwner) -> bool {
        self.app_identifier == owner.app_identifier
            && self.server == owner.server
            && self.user_id == owner.user_id
    }
}

/// Why a biometric operation failed. Every variant has a message the user can
/// act on (its `Display`); all of them leave the password unlock available.
/// The `String` payloads are technical details for logs only.
#[derive(Debug)]
pub enum BiometricError {
    /// The signed-in account has no enrolment here. Nothing was prompted.
    NotEnrolled,
    /// The OS prompt failed or was cancelled, or the keychain refused.
    Prompt(String),
    /// The saved enrolment can't produce this account's key. It has been removed.
    Unusable(String),
    /// The keychain or the local store couldn't be written or read.
    Storage(String),
}

impl std::fmt::Display for BiometricError {
    /// The message shown to the user.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::NotEnrolled => {
                "Biometric unlock isn't set up for this account on this computer. Unlock with your encryption password."
            }
            Self::Prompt(_) => {
                "Biometric authentication didn't complete. Try again or unlock with your encryption password."
            }
            Self::Unusable(_) => {
                "Biometric unlock couldn't be used for this account and has been turned off. Unlock with your encryption password, then turn it on again in Settings."
            }
            Self::Storage(_) => "Biometric unlock couldn't be saved or read on this computer.",
        })
    }
}

impl std::error::Error for BiometricError {}

impl BiometricError {
    /// The technical detail, if any, for logs.
    pub fn detail(&self) -> Option<&str> {
        match self {
            Self::NotEnrolled => None,
            Self::Prompt(d) | Self::Unusable(d) | Self::Storage(d) => Some(d),
        }
    }
}

/// The OS keychain, behind a biometric check for reads.
pub trait BiometricVault {
    /// Saves `data` under `domain`/`name`, replacing any previous value.
    fn store(&self, domain: &str, name: &str, data: String) -> Result<(), String>;
    /// Reads the value, showing the biometric prompt with `reason`.
    fn read(&self, domain: &str, name: &str, reason: &str) -> Result<String, String>;
    /// Removes the value. No prompt.
    fn remove(&self, domain: &str, name: &str) -> Result<(), String>;
}

/// The app's local key/value store (`biometric.json`).
pub trait EnrolmentStore {
    /// Reads a value.
    fn get(&self, key: &str) -> Option<serde_json::Value>;
    /// Sets a value in memory; [`EnrolmentStore::save`] writes it to disk.
    fn set(&self, key: &str, value: serde_json::Value);
    /// Deletes a value in memory.
    fn delete(&self, key: &str);
    /// Writes the store to disk.
    fn save(&self) -> Result<(), String>;
}

/// Removes an enrolment made before owners were recorded, once.
///
/// Such an enrolment can't be tied to an account, so it is never used. Its
/// keychain entry and store values are deleted (a missing keychain entry is
/// fine) and a marker is saved so this runs once. Returns true if anything was
/// found in the store. Never touches the per-owner entries.
pub fn remove_legacy_enrolment(vault: &impl BiometricVault, store: &impl EnrolmentStore) -> bool {
    if store.get(LEGACY_CLEANUP_DONE_KEY).and_then(|v| v.as_bool()) == Some(true) {
        return false;
    }
    let found = store.get(LEGACY_DEK_KEY).is_some() || store.get(LEGACY_ENABLED_KEY).is_some();
    if let Err(e) = vault.remove(LEGACY_KEYCHAIN_DOMAIN, LEGACY_KEYCHAIN_NAME) {
        // Usually "not found". The store blob is removed below either way, and
        // the keychain value alone can't decrypt anything.
        tracing::debug!("Legacy biometric keychain entry not removed: {e}");
    }
    store.delete(LEGACY_DEK_KEY);
    store.delete(LEGACY_ENABLED_KEY);
    store.set(LEGACY_CLEANUP_DONE_KEY, serde_json::json!(true));
    if let Err(e) = store.save() {
        tracing::warn!("Failed to save biometric store after legacy cleanup: {e}");
    }
    if found {
        tracing::info!("Removed a biometric enrolment that wasn't tied to an account");
    }
    found
}

/// Reads and checks the record for `owner`. `None` when there is no record, it
/// can't be parsed, or it names a different owner.
fn load_record(store: &impl EnrolmentStore, owner: &BiometricOwner) -> Option<EnrolmentRecord> {
    let value = store.get(&owner.store_key())?;
    let record: EnrolmentRecord = match serde_json::from_value(value) {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!("Ignoring unreadable biometric enrolment record: {e}");
            return None;
        }
    };
    if !record.is_for(owner) {
        tracing::warn!("Ignoring biometric enrolment record saved for another owner");
        return None;
    }
    Some(record)
}

/// True when `owner` has a usable-looking enrolment. No prompt is shown. Also
/// runs the one-time legacy cleanup so an old enrolment never shows as enabled.
pub fn is_enrolled(
    vault: &impl BiometricVault,
    store: &impl EnrolmentStore,
    owner: &BiometricOwner,
) -> bool {
    remove_legacy_enrolment(vault, store);
    load_record(store, owner).is_some()
}

/// Enrols `owner`: a new random BK goes into the keychain and `dek`, encrypted
/// with the BK and bound to `owner`, goes into the store. Replaces an earlier
/// enrolment for the same owner. Other owners' enrolments are not touched.
///
/// The caller must make sure `dek` is the signed-in account's key.
pub fn enrol(
    vault: &impl BiometricVault,
    store: &impl EnrolmentStore,
    owner: &BiometricOwner,
    dek: &Dek,
) -> Result<(), BiometricError> {
    remove_legacy_enrolment(vault, store);

    let mut bk = Zeroizing::new([0u8; 32]);
    rand::TryRngCore::try_fill_bytes(&mut rand::rngs::OsRng, &mut bk[..])
        .map_err(|e| BiometricError::Storage(format!("couldn't generate a key: {e}")))?;

    let blob = dek
        .encrypt_dek_with_raw_key_bound(&bk, &owner.aad())
        .map_err(|e| BiometricError::Storage(format!("couldn't encrypt the key: {e}")))?;
    let record = serde_json::to_value(EnrolmentRecord {
        app_identifier: owner.app_identifier.clone(),
        server: owner.server.clone(),
        user_id: owner.user_id,
        blob,
    })
    .map_err(|e| BiometricError::Storage(e.to_string()))?;

    let bk_base64 = Zeroizing::new(STANDARD.encode(&bk[..]));
    vault
        .store(
            &owner.keychain_domain(),
            &owner.keychain_name(),
            bk_base64.to_string(),
        )
        .map_err(BiometricError::Storage)?;

    store.set(&owner.store_key(), record);
    if let Err(e) = store.save() {
        // Don't leave a keychain entry with no record behind.
        store.delete(&owner.store_key());
        let _ = vault.remove(&owner.keychain_domain(), &owner.keychain_name());
        return Err(BiometricError::Storage(e));
    }
    Ok(())
}

/// Unlocks with biometrics for `owner` and returns the DEK.
///
/// Order matters: the record for exactly this owner must exist before the
/// keychain is read, so no prompt is shown to an account that isn't enrolled.
/// The BK is then read (biometric prompt) and the blob decrypted with the owner
/// as associated data. If the BK or blob can't produce a key, the enrolment is
/// removed and [`BiometricError::Unusable`] returned. A cancelled or failed
/// prompt keeps the enrolment.
pub fn unlock(
    vault: &impl BiometricVault,
    store: &impl EnrolmentStore,
    owner: &BiometricOwner,
    reason: &str,
) -> Result<Dek, BiometricError> {
    remove_legacy_enrolment(vault, store);
    let record = load_record(store, owner).ok_or(BiometricError::NotEnrolled)?;

    let bk_base64 = Zeroizing::new(
        vault
            .read(&owner.keychain_domain(), &owner.keychain_name(), reason)
            .map_err(BiometricError::Prompt)?,
    );

    let result = decode_key(&bk_base64).and_then(|bk| {
        Dek::decrypt_dek_with_raw_key_bound(&bk, &owner.aad(), &record.blob)
            .map_err(|e| e.to_string())
    });
    match result {
        Ok(dek) => Ok(dek),
        Err(reason) => {
            disable(vault, store, owner);
            Err(BiometricError::Unusable(reason))
        }
    }
}

/// Decodes the base64 keychain value into a 32-byte key.
fn decode_key(b64: &str) -> Result<Zeroizing<[u8; 32]>, String> {
    let bytes = Zeroizing::new(
        STANDARD
            .decode(b64)
            .map_err(|e| format!("invalid key encoding: {e}"))?,
    );
    if bytes.len() != 32 {
        return Err("invalid key length".to_string());
    }
    let mut key = Zeroizing::new([0u8; 32]);
    key.copy_from_slice(&bytes);
    Ok(key)
}

/// Removes `owner`'s enrolment: keychain entry and store record. Failures are
/// logged; the store record is removed even if the keychain entry isn't.
pub fn disable(vault: &impl BiometricVault, store: &impl EnrolmentStore, owner: &BiometricOwner) {
    if let Err(e) = vault.remove(&owner.keychain_domain(), &owner.keychain_name()) {
        tracing::debug!("Biometric keychain entry not removed: {e}");
    }
    store.delete(&owner.store_key());
    if let Err(e) = store.save() {
        tracing::warn!("Failed to save biometric store after disabling: {e}");
    }
}

// ── Tauri adapters ──────────────────────────────────────────────────

/// [`BiometricVault`] on `tauri-plugin-biometry`.
pub struct PluginVault<'a, R: tauri::Runtime>(pub &'a tauri::AppHandle<R>);

impl<R: tauri::Runtime> BiometricVault for PluginVault<'_, R> {
    fn store(&self, domain: &str, name: &str, data: String) -> Result<(), String> {
        use tauri_plugin_biometry::{BiometryExt, SetDataOptions};
        self.0
            .biometry()
            .set_data(SetDataOptions {
                domain: domain.to_string(),
                name: name.to_string(),
                data,
            })
            .map_err(|e| e.to_string())
    }

    fn read(&self, domain: &str, name: &str, reason: &str) -> Result<String, String> {
        use tauri_plugin_biometry::{BiometryExt, GetDataOptions};
        self.0
            .biometry()
            .get_data(GetDataOptions {
                domain: domain.to_string(),
                name: name.to_string(),
                reason: reason.to_string(),
                cancel_title: None,
            })
            .map(|r| r.data)
            .map_err(|e| e.to_string())
    }

    fn remove(&self, domain: &str, name: &str) -> Result<(), String> {
        use tauri_plugin_biometry::{BiometryExt, DataOptions};
        self.0
            .biometry()
            .remove_data(DataOptions {
                domain: domain.to_string(),
                name: name.to_string(),
            })
            .map_err(|e| e.to_string())
    }
}

/// [`EnrolmentStore`] on `tauri-plugin-store`.
pub struct PluginStore<R: tauri::Runtime>(pub std::sync::Arc<tauri_plugin_store::Store<R>>);

impl<R: tauri::Runtime> PluginStore<R> {
    /// Opens the biometric store file.
    pub fn open(app: &tauri::AppHandle<R>) -> Result<Self, String> {
        use tauri_plugin_store::StoreExt;
        app.store(BIOMETRIC_STORE_PATH)
            .map(Self)
            .map_err(|e| e.to_string())
    }
}

impl<R: tauri::Runtime> EnrolmentStore for PluginStore<R> {
    fn get(&self, key: &str) -> Option<serde_json::Value> {
        self.0.get(key)
    }
    fn set(&self, key: &str, value: serde_json::Value) {
        self.0.set(key.to_string(), value);
    }
    fn delete(&self, key: &str) {
        self.0.delete(key);
    }
    fn save(&self) -> Result<(), String> {
        self.0.save().map_err(|e| e.to_string())
    }
}

/// Whether `tauri-plugin-biometry` has a real biometry backend on the target
/// platform. Mirrors the plugin's own `cfg`: on desktop platforms other than
/// macOS and Windows (Linux, the BSDs) the plugin compiles a stub whose every
/// call, `status()` included, returns "Biometry is not supported on this
/// platform".
pub const PLATFORM_HAS_BIOMETRY: bool = !cfg!(all(
    desktop,
    not(target_os = "windows"),
    not(target_os = "macos")
));

/// Turns the plugin's `status()` result into what the UI is told.
///
/// - `Ok(status)` passes through.
/// - `Err` on a platform without a biometry backend (see
///   [`PLATFORM_HAS_BIOMETRY`]) means the feature does not exist here: it is
///   reported as not available, so the Security tab hides the controls instead
///   of showing an error banner. The reason is logged at info level.
/// - `Err` on a platform with a biometry backend is a real failure and stays an
///   error, so the user sees it (UX-FAIL-01).
///
/// Pure so the decision is unit-tested for every platform on any host.
pub fn status_response(
    result: Result<tauri_plugin_biometry::Status, tauri_plugin_biometry::Error>,
    platform_has_biometry: bool,
) -> Result<crate::models::BiometricStatusResponse, crate::error::TauriError> {
    match result {
        Ok(status) => Ok(crate::models::BiometricStatusResponse {
            is_available: status.is_available,
            biometry_type: format!("{:?}", status.biometry_type),
        }),
        Err(e) if !platform_has_biometry => {
            tracing::info!(reason = %e, "Biometric unlock not supported on this platform");
            Ok(crate::models::BiometricStatusResponse {
                is_available: false,
                biometry_type: format!("{:?}", tauri_plugin_biometry::BiometryType::None),
            })
        }
        Err(e) => Err(crate::error::TauriError::from(format!(
            "Biometry status check failed: {e}"
        ))),
    }
}

#[cfg(test)]
mod status_tests {
    //! How the plugin's status result is reported to the UI. Linux has no
    //! biometry backend, so the plugin always errors there; that must read as
    //! "not available", while the same error on macOS/Windows/mobile is real.
    use super::*;
    use tauri_plugin_biometry::{BiometryType, Error, Status};

    /// The exact error the plugin's Linux stub returns from `status()`.
    fn linux_stub_error() -> Error {
        Error::from(std::io::Error::other(
            "Biometry is not supported on this platform",
        ))
    }

    /// A status the plugin reports on a machine with Touch ID set up.
    fn touch_id_status() -> Status {
        Status {
            is_available: true,
            biometry_type: BiometryType::TouchID,
            error: None,
            error_code: None,
        }
    }

    /// Linux (no backend) + plugin error: not available, no error for the UI.
    #[test]
    fn error_without_backend_is_not_available() {
        let response = status_response(Err(linux_stub_error()), false)
            .expect("a platform without biometry must not report an error");
        assert!(!response.is_available);
        assert_eq!(response.biometry_type, "None");
    }

    /// macOS/Windows/mobile (backend present) + plugin error: still an error,
    /// so a genuine failure is shown to the user.
    #[test]
    fn error_with_backend_stays_an_error() {
        assert!(status_response(Err(linux_stub_error()), true).is_err());
    }

    /// A successful status passes through unchanged, whatever the platform.
    #[test]
    fn ok_status_passes_through() {
        for has_backend in [true, false] {
            let response = status_response(Ok(touch_id_status()), has_backend)
                .expect("an Ok status is never turned into an error");
            assert!(response.is_available);
            assert_eq!(response.biometry_type, "TouchID");
        }
    }

    /// An Ok status saying "not available" (e.g. no fingerprint enrolled on a
    /// Mac) stays not available.
    #[test]
    fn ok_unavailable_status_stays_unavailable() {
        let status = Status {
            is_available: false,
            biometry_type: BiometryType::None,
            error: Some("No biometrics enrolled".into()),
            error_code: Some("biometryNotEnrolled".into()),
        };
        let response = status_response(Ok(status), true).expect("Ok passes through");
        assert!(!response.is_available);
    }

    /// The constant follows the plugin's cfg: Linux has no backend, macOS and
    /// Windows do. Checked at compile time for the target being built.
    #[cfg(target_os = "linux")]
    const _: () = assert!(!PLATFORM_HAS_BIOMETRY);
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    const _: () = assert!(PLATFORM_HAS_BIOMETRY);
}

#[cfg(test)]
mod tests {
    //! Biometric enrolment rules, with an in-memory keychain and store. The
    //! fake keychain counts reads so tests can prove no prompt was shown.
    use super::*;
    use std::{
        cell::{Cell, RefCell},
        collections::HashMap,
    };

    /// In-memory keychain. `reads` counts biometric prompts.
    #[derive(Default)]
    struct FakeVault {
        items: RefCell<HashMap<(String, String), String>>,
        reads: Cell<u32>,
    }

    impl BiometricVault for FakeVault {
        fn store(&self, domain: &str, name: &str, data: String) -> Result<(), String> {
            self.items
                .borrow_mut()
                .insert((domain.into(), name.into()), data);
            Ok(())
        }
        fn read(&self, domain: &str, name: &str, _reason: &str) -> Result<String, String> {
            self.reads.set(self.reads.get() + 1);
            self.items
                .borrow()
                .get(&(domain.to_string(), name.to_string()))
                .cloned()
                .ok_or_else(|| "not found".to_string())
        }
        fn remove(&self, domain: &str, name: &str) -> Result<(), String> {
            self.items
                .borrow_mut()
                .remove(&(domain.to_string(), name.to_string()))
                .map(|_| ())
                .ok_or_else(|| "not found".to_string())
        }
    }

    /// In-memory store; `save` always succeeds.
    #[derive(Default)]
    struct FakeStore(RefCell<HashMap<String, serde_json::Value>>);

    impl EnrolmentStore for FakeStore {
        fn get(&self, key: &str) -> Option<serde_json::Value> {
            self.0.borrow().get(key).cloned()
        }
        fn set(&self, key: &str, value: serde_json::Value) {
            self.0.borrow_mut().insert(key.into(), value);
        }
        fn delete(&self, key: &str) {
            self.0.borrow_mut().remove(key);
        }
        fn save(&self) -> Result<(), String> {
            Ok(())
        }
    }

    fn owner(user: u128) -> BiometricOwner {
        BiometricOwner {
            app_identifier: "com.cloudless.app".into(),
            server: "https://api.example.test/".into(),
            user_id: Uuid::from_u128(user),
        }
    }

    fn dek(byte: u8) -> Dek {
        Dek {
            key: Zeroizing::new([byte; 32]),
        }
    }

    /// The enrolled account gets its own key back after the prompt.
    #[test]
    fn enrolled_owner_unlocks_own_key() {
        let (vault, store) = (FakeVault::default(), FakeStore::default());
        let a = owner(1);
        enrol(&vault, &store, &a, &dek(7)).unwrap();
        assert!(is_enrolled(&vault, &store, &a));
        let got = unlock(&vault, &store, &a, "r").unwrap();
        assert_eq!(*got.key, [7u8; 32]);
        assert_eq!(vault.reads.get(), 1);
    }

    /// An account without its own enrolment is not enrolled, and unlock returns
    /// `NotEnrolled` without a biometric prompt.
    #[test]
    fn unenrolled_account_gets_no_prompt() {
        let (vault, store) = (FakeVault::default(), FakeStore::default());
        enrol(&vault, &store, &owner(1), &dek(7)).unwrap();
        let b = owner(2);
        assert!(!is_enrolled(&vault, &store, &b));
        assert!(matches!(
            unlock(&vault, &store, &b, "r"),
            Err(BiometricError::NotEnrolled)
        ));
        assert_eq!(
            vault.reads.get(),
            0,
            "no prompt for an account that isn't enrolled"
        );
    }

    /// The same account id on another server, or in another app build, is a
    /// different owner.
    #[test]
    fn same_account_other_server_or_app_is_not_enrolled() {
        let (vault, store) = (FakeVault::default(), FakeStore::default());
        let a = owner(1);
        enrol(&vault, &store, &a, &dek(7)).unwrap();

        let other_server = BiometricOwner {
            server: "https://other.example.test/".into(),
            ..a.clone()
        };
        let other_app = BiometricOwner {
            app_identifier: "com.cloudless.app.dev".into(),
            ..a.clone()
        };
        assert!(!is_enrolled(&vault, &store, &other_server));
        assert!(!is_enrolled(&vault, &store, &other_app));
        assert_ne!(a.keychain_domain(), other_app.keychain_domain());
        assert_ne!(a.keychain_name(), other_server.keychain_name());
    }

    /// Two accounts enrolled on one computer keep separate keychain entries and
    /// each gets only its own key.
    #[test]
    fn two_accounts_have_separate_entries() {
        let (vault, store) = (FakeVault::default(), FakeStore::default());
        let (a, b) = (owner(1), owner(2));
        enrol(&vault, &store, &a, &dek(1)).unwrap();
        enrol(&vault, &store, &b, &dek(2)).unwrap();
        assert_eq!(vault.items.borrow().len(), 2);
        assert_eq!(*unlock(&vault, &store, &a, "r").unwrap().key, [1u8; 32]);
        assert_eq!(*unlock(&vault, &store, &b, "r").unwrap().key, [2u8; 32]);

        disable(&vault, &store, &a);
        assert!(!is_enrolled(&vault, &store, &a));
        assert!(
            is_enrolled(&vault, &store, &b),
            "disabling one leaves the other"
        );
    }

    /// A record is used only when its owner fields match the store key's owner;
    /// this is checked before any prompt.
    #[test]
    fn record_must_name_its_owner() {
        let (vault, store) = (FakeVault::default(), FakeStore::default());
        let (a, b) = (owner(1), owner(2));
        enrol(&vault, &store, &a, &dek(1)).unwrap();
        let a_record = store.get(&a.store_key()).unwrap();
        store.set(&b.store_key(), a_record);
        assert!(!is_enrolled(&vault, &store, &b));
        assert!(matches!(
            unlock(&vault, &store, &b, "r"),
            Err(BiometricError::NotEnrolled)
        ));
        assert_eq!(vault.reads.get(), 0);
    }

    /// The owner is bound into the encryption: a blob decrypts only with its own
    /// owner's associated data. Otherwise the enrolment is removed and the user is
    /// asked to use the password.
    #[test]
    fn blob_decrypts_only_for_its_owner() {
        let (vault, store) = (FakeVault::default(), FakeStore::default());
        let (a, b) = (owner(1), owner(2));
        enrol(&vault, &store, &a, &dek(1)).unwrap();
        enrol(&vault, &store, &b, &dek(2)).unwrap();

        // Give B's record A's blob and B's keychain entry A's key.
        let mut rec: EnrolmentRecord =
            serde_json::from_value(store.get(&a.store_key()).unwrap()).unwrap();
        rec.user_id = b.user_id;
        store.set(&b.store_key(), serde_json::to_value(&rec).unwrap());
        let a_bk = vault
            .read(&a.keychain_domain(), &a.keychain_name(), "r")
            .unwrap();
        vault
            .store(&b.keychain_domain(), &b.keychain_name(), a_bk)
            .unwrap();

        assert!(matches!(
            unlock(&vault, &store, &b, "r"),
            Err(BiometricError::Unusable(_))
        ));
        assert!(
            !is_enrolled(&vault, &store, &b),
            "unusable enrolment is removed"
        );
        assert!(is_enrolled(&vault, &store, &a));
    }

    /// A cancelled prompt (keychain read fails) keeps the enrolment.
    #[test]
    fn failed_prompt_keeps_enrolment() {
        let (vault, store) = (FakeVault::default(), FakeStore::default());
        let a = owner(1);
        enrol(&vault, &store, &a, &dek(1)).unwrap();
        vault.items.borrow_mut().clear();
        assert!(matches!(
            unlock(&vault, &store, &a, "r"),
            Err(BiometricError::Prompt(_))
        ));
        assert!(is_enrolled(&vault, &store, &a));
    }

    /// Legacy enrolment: the old shared keychain entry and store values are
    /// removed, never used, and the new per-owner entries are left alone.
    #[test]
    fn legacy_enrolment_is_removed_and_never_used() {
        let (vault, store) = (FakeVault::default(), FakeStore::default());
        let a = owner(1);
        enrol(&vault, &store, &a, &dek(1)).unwrap();
        // Simulate an old build's enrolment on top (and reset the marker).
        store.delete(LEGACY_CLEANUP_DONE_KEY);
        vault
            .store(LEGACY_KEYCHAIN_DOMAIN, LEGACY_KEYCHAIN_NAME, "old".into())
            .unwrap();
        store.set(LEGACY_DEK_KEY, serde_json::json!("{}"));
        store.set(LEGACY_ENABLED_KEY, serde_json::json!(true));

        let b = owner(2);
        assert!(
            !is_enrolled(&vault, &store, &b),
            "legacy never counts as enrolled"
        );
        assert!(store.get(LEGACY_DEK_KEY).is_none());
        assert!(store.get(LEGACY_ENABLED_KEY).is_none());
        assert!(!vault
            .items
            .borrow()
            .contains_key(&(LEGACY_KEYCHAIN_DOMAIN.into(), LEGACY_KEYCHAIN_NAME.into())));
        assert!(is_enrolled(&vault, &store, &a), "new enrolment untouched");
        assert_eq!(vault.reads.get(), 0);
    }

    /// The legacy cleanup runs once; a later call finds nothing to do.
    #[test]
    fn legacy_cleanup_runs_once() {
        let (vault, store) = (FakeVault::default(), FakeStore::default());
        store.set(LEGACY_ENABLED_KEY, serde_json::json!(true));
        assert!(remove_legacy_enrolment(&vault, &store));
        assert!(!remove_legacy_enrolment(&vault, &store));
    }

    /// Owner hashes are stable hex and differ per owner.
    #[test]
    fn account_key_is_stable_and_distinct() {
        assert_eq!(owner(1).account_key(), owner(1).account_key());
        assert_ne!(owner(1).account_key(), owner(2).account_key());
        assert_eq!(owner(1).account_key().len(), 64);
    }
}
