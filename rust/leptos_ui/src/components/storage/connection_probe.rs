//! Step-by-step result of a storage connection test (UX-SETUP-03), shared by the
//! setup wizard and Settings → Storage so both describe the same rules.

use api_types::remote_storage::{ConnectionProbeReport, ConnectionProbeStep};
use leptos::prelude::*;

/// Visual tone for one line of the storage connection test.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeTone {
    Success,
    Error,
    Muted,
}

impl ProbeTone {
    /// Token text class for this tone (no raw palette colours, UX-A11Y-03).
    pub fn text_class(self) -> &'static str {
        match self {
            ProbeTone::Success => "text-success",
            ProbeTone::Error => "text-error",
            ProbeTone::Muted => "text-text-secondary",
        }
    }
}

/// Label and tone for one step (write, read, delete) of the connection test
/// (UX-SETUP-03): "Passed", "Failed: <reason>" or "Not run".
pub fn probe_step_label(step: &ConnectionProbeStep) -> (String, ProbeTone) {
    match step {
        ConnectionProbeStep::Passed => ("Passed".to_string(), ProbeTone::Success),
        ConnectionProbeStep::Failed { message } => (format!("Failed: {message}"), ProbeTone::Error),
        ConnectionProbeStep::NotRun => ("Not run".to_string(), ProbeTone::Muted),
    }
}

/// Warning shown when backups can run but deleting from the storage failed.
pub const PROBE_DELETE_FAILED_WARNING: &str =
    "Clean-up won't be able to free space: CloudLess couldn't delete files in this storage.";

/// Result of a storage connection test: one line each for Write, Read and Delete
/// (UX-SETUP-03). Saving is only described as safe when backups can run, and a
/// failed delete gets its own warning because clean-up won't free space.
#[component]
pub fn ConnectionProbeResult(report: ConnectionProbeReport) -> impl IntoView {
    let steps = [
        ("Write", report.write.clone()),
        ("Read", report.read.clone()),
        ("Delete", report.delete.clone()),
    ];
    let can_back_up = report.can_back_up();
    let delete_failed = report.delete_failed();
    view! {
        <div class="mt-2 space-y-1" role="status" data-testid="s3-probe-result">
            {steps.into_iter().map(|(name, step)| {
                let (label, tone) = probe_step_label(&step);
                view! {
                    <p class=format!("text-xs {}", tone.text_class())>
                        <span class="font-medium">{name}": "</span>{label}
                    </p>
                }
            }).collect_view()}
            {if can_back_up {
                view! {
                    <p class="text-xs text-success">"Backups can run with these settings."</p>
                }.into_any()
            } else {
                view! {
                    <p class="text-xs text-error">
                        "Backups won't work with these settings until the write and read steps pass."
                    </p>
                }.into_any()
            }}
            {delete_failed.then(|| view! {
                <p class="text-xs text-warning">{PROBE_DELETE_FAILED_WARNING}</p>
            })}
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each step reads as Passed / Failed: reason / Not run, in a token colour.
    #[test]
    fn step_labels_and_tones() {
        assert_eq!(
            probe_step_label(&ConnectionProbeStep::Passed),
            ("Passed".to_string(), ProbeTone::Success)
        );
        assert_eq!(
            probe_step_label(&ConnectionProbeStep::Failed {
                message: "Access denied".into()
            }),
            ("Failed: Access denied".to_string(), ProbeTone::Error)
        );
        assert_eq!(
            probe_step_label(&ConnectionProbeStep::NotRun),
            ("Not run".to_string(), ProbeTone::Muted)
        );
    }

    /// The delete warning says what the user loses: clean-up can't free space.
    #[test]
    fn delete_warning_mentions_clean_up() {
        assert!(PROBE_DELETE_FAILED_WARNING.starts_with("Clean-up won't be able to free space"));
    }
}
