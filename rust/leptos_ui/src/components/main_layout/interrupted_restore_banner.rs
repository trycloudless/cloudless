//! "Resume interrupted restore?" prompt.
//!
//! A restore stopped by closing the app or losing the connection is left 'interrupted'
//! on the server. This banner asks the user whether to finish it (only the files not
//! yet restored) or discard it. Hidden while any restore is running.

use api_types::restore_job::InterruptedRestoreSummary;
use leptos::prelude::*;
use wasm_bindgen_futures::spawn_local;

use crate::components::common::{format_bytes, tauri_invoke, tauri_invoke_no_args};
use crate::state::*;

/// The banner's sentence, e.g. "A restore was interrupted: 3 files (1.2 GB) left to restore."
///
/// Pure so the wording (including the singular) is unit-tested.
pub fn interrupted_restore_message(summary: &InterruptedRestoreSummary) -> String {
    let files = if summary.pending_files == 1 {
        "1 file".to_string()
    } else {
        format!("{} files", summary.pending_files)
    };
    format!(
        "A restore was interrupted: {files} ({}) left to restore.",
        format_bytes(summary.pending_bytes.max(0) as u64)
    )
}

/// Checks once on mount for an interrupted restore on this device and, if one exists,
/// offers Resume and Discard.
#[component]
pub fn InterruptedRestoreBanner() -> impl IntoView {
    let (restore_progress, set_restore_progress) = use_context::<RestoreProgressSignal>().unwrap();
    let interrupted = RwSignal::new(None::<InterruptedRestoreSummary>);
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);

    spawn_local(async move {
        match tauri_invoke_no_args::<Option<InterruptedRestoreSummary>>("check_interrupted_restore")
            .await
        {
            Ok(found) => {
                let _ = interrupted.try_set(found);
            }
            // Not fatal for the page: the prompt just doesn't appear.
            Err(e) => leptos::logging::warn!("Interrupted restore check failed: {}", e),
        }
    });

    let resume = move |_| {
        let Some(summary) = interrupted.get_untracked() else {
            return;
        };
        busy.set(true);
        spawn_local(async move {
            match tauri_invoke::<_, ()>("resume_restore_command", "job_id", summary.job_id).await {
                Ok(()) => {
                    set_restore_progress.update(|rp| {
                        rp.is_running = true;
                        rp.phase = "Resuming...".to_string();
                        rp.completed_files = 0;
                        rp.restored_bytes = 0;
                    });
                    let _ = interrupted.try_set(None);
                }
                Err(e) => {
                    let _ = error.try_set(Some(e.user_message().to_string()));
                }
            }
            let _ = busy.try_set(false);
        });
    };

    let discard = move |_| {
        let Some(summary) = interrupted.get_untracked() else {
            return;
        };
        busy.set(true);
        spawn_local(async move {
            match tauri_invoke::<_, ()>(
                "discard_interrupted_restore_command",
                "job_id",
                summary.job_id,
            )
            .await
            {
                Ok(()) => {
                    let _ = interrupted.try_set(None);
                }
                Err(e) => {
                    let _ = error.try_set(Some(e.user_message().to_string()));
                }
            }
            let _ = busy.try_set(false);
        });
    };

    move || {
        let Some(summary) = interrupted.get() else {
            return ().into_any();
        };
        if restore_progress.get().is_running {
            return ().into_any();
        }
        view! {
            <div class="flex flex-col gap-2 bg-warning-tint border border-warning-border rounded-xl p-3 mb-4">
                <div class="flex items-center justify-between gap-3">
                    <span class="text-sm font-medium">{interrupted_restore_message(&summary)}</span>
                    <div class="flex items-center gap-2 flex-shrink-0">
                        <button
                            class="px-3 py-1 text-sm rounded-lg bg-accent text-white disabled:opacity-50"
                            disabled=move || busy.get()
                            on:click=resume
                        >
                            "Resume"
                        </button>
                        <button
                            class="px-3 py-1 text-sm rounded-lg border border-border text-text-secondary hover:text-text-primary disabled:opacity-50"
                            disabled=move || busy.get()
                            on:click=discard
                        >
                            "Discard"
                        </button>
                    </div>
                </div>
                {move || error.get().map(|e| view! { <span class="text-xs text-error">{e}</span> })}
            </div>
        }
        .into_any()
    }
}

#[cfg(test)]
mod tests {
    use chrono::Utc;
    use uuid::Uuid;

    use super::*;

    /// A summary with the given counts; other fields don't affect the message.
    fn summary(pending_files: usize, pending_bytes: i64) -> InterruptedRestoreSummary {
        InterruptedRestoreSummary {
            job_id: Uuid::now_v7(),
            backup_config_id: Uuid::now_v7(),
            destination_type: "original_path".into(),
            destination_prefix: None,
            pending_files,
            pending_bytes,
            started_at: Utc::now(),
        }
    }

    /// Plural files and a formatted size.
    #[test]
    fn message_lists_files_and_size() {
        let msg = interrupted_restore_message(&summary(3, 2048));
        assert!(
            msg.starts_with("A restore was interrupted: 3 files ("),
            "{msg}"
        );
        assert!(msg.contains(&format_bytes(2048)), "{msg}");
    }

    /// One file reads "1 file", not "1 files".
    #[test]
    fn message_uses_singular_for_one_file() {
        assert!(interrupted_restore_message(&summary(1, 10)).contains(": 1 file ("));
    }
}
