//! Open, share and "show folder" on phones, through the device plugin.
//!
//! The checks and error mapping are plain functions compiled everywhere, so
//! they are unit tested on the host; only [`run`] needs a phone. Every
//! failure becomes a [`TauriError::UserFacing`] with a short message, so the
//! user always sees why nothing opened (no silent failure).

// Desktop builds compile the checks (for the host tests) but never call them.
#![cfg_attr(not(any(target_os = "android", target_os = "ios")), allow(dead_code))]

use tauri_plugin_cloudless_device::{ActionProblem, FileProblem};

use crate::error::TauriError;

/// The user-facing error for a path or text that failed the checks.
pub(crate) fn file_problem_error(problem: FileProblem) -> TauriError {
    TauriError::user_facing(problem.user_message())
}

/// The user-facing error for an action the OS could not do.
pub(crate) fn action_problem_error(problem: ActionProblem) -> TauriError {
    TauriError::user_facing(problem.user_message())
}

/// Checks a file path before it is opened or shared, and returns it as the
/// string the plugin takes.
pub(crate) fn checked_file(path: &str) -> Result<String, TauriError> {
    tauri_plugin_cloudless_device::validate_file(path)
        .map(|_| path.to_string())
        .map_err(file_problem_error)
}

/// Checks text before it goes to the share sheet.
pub(crate) fn checked_share_text(text: &str) -> Result<String, TauriError> {
    tauri_plugin_cloudless_device::validate_share_text(text)
        .map(str::to_string)
        .map_err(file_problem_error)
}

/// The device plugin handle the app manages on phones.
#[cfg(any(target_os = "android", target_os = "ios"))]
pub(crate) type Device = tauri_plugin_cloudless_device::CloudlessDevice<tauri::Wry>;

#[cfg(any(target_os = "android", target_os = "ios"))]
use tauri_plugin_cloudless_device::Outcome;

/// Runs one device plugin call on a blocking thread (the native call waits
/// for its reply) and maps the outcome to a command result.
#[cfg(any(target_os = "android", target_os = "ios"))]
pub(crate) async fn run<F>(app: &tauri::AppHandle, call: F) -> Result<(), TauriError>
where
    F: FnOnce(Device) -> tauri_plugin_cloudless_device::Result<Outcome> + Send + 'static,
{
    use tauri::Manager;
    let device = app.state::<Device>().inner().clone();
    let outcome = tokio::task::spawn_blocking(move || call(device))
        .await
        .map_err(|e| TauriError::from(e.to_string()))?
        .map_err(|e| TauriError::from(e.to_string()))?;
    outcome.map_err(action_problem_error)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The message the UI would show for an error.
    fn shown(e: TauriError) -> String {
        match e {
            TauriError::UserFacing { message } => message,
            other => panic!("expected a user-facing error, got {other:?}"),
        }
    }

    /// A relative path is refused with the "can't be used" message, before
    /// anything is sent to the phone.
    #[test]
    fn relative_path_is_refused_with_a_message() {
        let e = checked_file("restored/a.txt").expect_err("relative path is refused");
        assert_eq!(shown(e), FileProblem::NotAbsolute.user_message());
    }

    /// A missing file says so, rather than failing later in native code.
    #[test]
    fn missing_file_is_refused_with_a_message() {
        let p = std::env::temp_dir().join("cloudless-device-actions-missing.bin");
        let _ = std::fs::remove_file(&p);
        let e = checked_file(p.to_str().expect("utf-8")).expect_err("missing file");
        assert_eq!(shown(e), FileProblem::Missing.user_message());
    }

    /// An existing file passes unchanged.
    #[test]
    fn existing_file_passes() {
        let p = std::env::temp_dir().join(format!(
            "cloudless-device-actions-{}.txt",
            std::process::id()
        ));
        std::fs::write(&p, b"x").expect("file is written");
        let s = p.to_str().expect("utf-8");
        assert_eq!(checked_file(s).expect("file passes"), s);
        let _ = std::fs::remove_file(&p);
    }

    /// Blank share text is refused; valid text passes unchanged.
    #[test]
    fn share_text_is_checked() {
        assert!(checked_share_text(" ").is_err());
        assert_eq!(checked_share_text("KEY").expect("passes"), "KEY");
    }

    /// Native problems become user-facing errors with the plugin's message.
    #[test]
    fn action_problems_are_user_facing() {
        let e = action_problem_error(ActionProblem::NoApp);
        assert_eq!(shown(e), ActionProblem::NoApp.user_message());
    }
}
