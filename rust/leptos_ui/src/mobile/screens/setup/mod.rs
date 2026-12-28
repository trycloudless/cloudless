//! Phone setup steps, shown in place of the desktop setup wizard in the
//! `mobile` build: encryption password (09), recovery key (10), this phone
//! (08 and the device-limit replace, 12b), storage (11) and the first folder
//! (12).
//!
//! The steps, their order and where Back goes are the desktop wizard's
//! ([`wizard_steps`], [`back_target`], [`show_back`]); every action calls the
//! same shared functions as the desktop steps, so only the layout differs.

pub(crate) mod device;
mod encryption;
mod folder;
mod recovery;
pub(crate) mod storage;

use leptos::prelude::*;

use crate::components::setup::setup_wizard::{back_target, show_back, step_index, wizard_steps};
use crate::mobile::copy::SIGN_OUT_LABEL;
use crate::state::*;

pub use device::DeviceScreen;

/// "Step n of 5 — label" for the line above the title, from the desktop
/// wizard's step list.
pub fn setup_step_text(step: SetupStep) -> String {
    let steps = wizard_steps();
    let idx = step_index(step);
    let label = steps.get(idx).map_or("", |(label, _)| *label);
    format!("Step {} of {} \u{2014} {}", idx + 1, steps.len(), label)
}

/// Where the app bar's back button goes on `step`, if it shows one. Same rule
/// as the desktop wizard: only Storage and Folder go back, and Folder stops
/// going back once its folder is saved (`folder_saved`).
pub fn setup_back_step(step: SetupStep, folder_saved: bool) -> Option<SetupStep> {
    back_target(step).filter(|_| show_back(step, folder_saved))
}

/// The back button's action for `step` (see [`setup_back_step`]).
pub(crate) fn setup_back(step: SetupStep, folder_saved: bool) -> Option<Callback<()>> {
    let target = setup_back_step(step, folder_saved)?;
    let (_, set_phase) = use_context::<PhaseSignal>()?;
    Some(Callback::new(move |()| {
        set_phase.set(AppPhase::Setup(target))
    }))
}

/// The app bar's trailing "Sign out": setup started on the wrong account must
/// never trap the user (UX-SETUP-04).
pub(crate) fn sign_out_action() -> (&'static str, Callback<()>) {
    let controls = SessionControls::from_context();
    (SIGN_OUT_LABEL, Callback::new(move |()| controls.sign_out()))
}

/// The phone setup screen for `step`.
#[component]
pub fn MobileSetup(step: SetupStep) -> impl IntoView {
    match step {
        SetupStep::EncryptionPassword => encryption::EncryptionScreen().into_any(),
        SetupStep::RecoveryKey => recovery::RecoveryKeyScreen().into_any(),
        SetupStep::Device => DeviceScreen().into_any(),
        SetupStep::RemoteStorage => storage::StorageScreen().into_any(),
        SetupStep::BackupConfig => folder::FolderScreen().into_any(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The step line counts from 1 and uses the desktop wizard's labels, so
    /// the phone and the desktop number the steps the same way.
    #[test]
    fn step_text_numbers_from_one_with_desktop_labels() {
        assert_eq!(
            setup_step_text(SetupStep::EncryptionPassword),
            "Step 1 of 5 \u{2014} Encryption"
        );
        assert_eq!(
            setup_step_text(SetupStep::RemoteStorage),
            "Step 4 of 5 \u{2014} Storage"
        );
        assert_eq!(
            setup_step_text(SetupStep::BackupConfig),
            "Step 5 of 5 \u{2014} Backup"
        );
    }

    /// Back follows the desktop rule: the password, the recovery key and the
    /// device step are one-way; Folder loses Back once its folder is saved, so
    /// returning to Storage can't lead to a second backup config.
    #[test]
    fn back_follows_the_desktop_wizard() {
        assert_eq!(setup_back_step(SetupStep::EncryptionPassword, false), None);
        assert_eq!(setup_back_step(SetupStep::RecoveryKey, false), None);
        assert_eq!(setup_back_step(SetupStep::Device, false), None);
        assert_eq!(
            setup_back_step(SetupStep::RemoteStorage, false),
            Some(SetupStep::Device)
        );
        assert_eq!(
            setup_back_step(SetupStep::BackupConfig, false),
            Some(SetupStep::RemoteStorage)
        );
        assert_eq!(setup_back_step(SetupStep::BackupConfig, true), None);
    }
}
