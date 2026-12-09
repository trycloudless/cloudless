//! This desktop's machine id, the `physical_device_id` the server keys devices by.
//!
//! Normal builds return `machine_uid::get()` and nothing else. Builds with the
//! `e2e` feature (functional tests only, never shipped) also read
//! [`E2E_MACHINE_ID_ENV`]: when it is set and not blank, that value is used
//! instead, so one test runner can play two different computers (for example
//! replacing computer A with computer B).

use std::error::Error;

/// Environment variable that overrides the machine id in `e2e` builds only.
/// Ignored by every other build.
pub const E2E_MACHINE_ID_ENV: &str = "CLOUDLESS_E2E_MACHINE_ID";

/// This computer's machine id. Same signature as `machine_uid::get`, so call
/// sites keep their error handling.
pub fn get() -> Result<String, Box<dyn Error>> {
    #[cfg(feature = "e2e")]
    if let Some(id) = e2e_override(std::env::var(E2E_MACHINE_ID_ENV).ok()) {
        tracing::warn!("Using the machine id from {E2E_MACHINE_ID_ENV} (e2e build)");
        return Ok(id);
    }
    machine_uid::get()
}

/// The override to use for a raw env value: the trimmed value, or `None` when it
/// is unset or blank (blank means "use the real machine id").
#[cfg(any(feature = "e2e", test))]
fn e2e_override(raw: Option<String>) -> Option<String> {
    raw.map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An unset variable never overrides the real machine id.
    #[test]
    fn unset_variable_is_no_override() {
        assert_eq!(e2e_override(None), None);
    }

    /// A blank value is treated like an unset one, so a test runner that sets
    /// the variable to "" for one app instance gets the real id.
    #[test]
    fn blank_variable_is_no_override() {
        assert_eq!(e2e_override(Some(String::new())), None);
        assert_eq!(e2e_override(Some("   ".to_string())), None);
    }

    /// A real value is used, without surrounding whitespace.
    #[test]
    fn value_is_trimmed_and_used() {
        assert_eq!(
            e2e_override(Some(" e2e-computer-a \n".to_string())),
            Some("e2e-computer-a".to_string())
        );
    }

    /// Builds without the `e2e` feature ignore the variable entirely: `get()`
    /// returns exactly what `machine_uid::get()` returns. (Reading the real id
    /// may fail in some sandboxes; then both fail the same way.)
    #[cfg(not(feature = "e2e"))]
    #[test]
    fn non_e2e_build_returns_the_real_machine_id() {
        let ours = get().map_err(|e| e.to_string());
        let real = machine_uid::get().map_err(|e| e.to_string());
        assert_eq!(ours, real);
    }
}
