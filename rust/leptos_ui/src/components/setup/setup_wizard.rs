use crate::state::*;
use leptos::prelude::*;

use super::backup_config::BackupConfigSetup;
use super::device_registration::DeviceRegistration;
use super::encryption_setup::EncryptionSetup;
use super::recovery_key_step::RecoveryKeyStep;
use super::remote_storage_config::RemoteStorageConfig;

/// Position of a step in the wizard's progress dots (0-based).
pub(crate) fn step_index(s: SetupStep) -> usize {
    match s {
        SetupStep::EncryptionPassword => 0,
        SetupStep::RecoveryKey => 1,
        SetupStep::Device => 2,
        SetupStep::RemoteStorage => 3,
        SetupStep::BackupConfig => 4,
    }
}

/// Labels and steps shown in the progress indicator, in order.
pub(crate) fn wizard_steps() -> Vec<(&'static str, SetupStep)> {
    vec![
        ("Encryption", SetupStep::EncryptionPassword),
        ("Recovery key", SetupStep::RecoveryKey),
        ("Device", SetupStep::Device),
        ("Storage", SetupStep::RemoteStorage),
        ("Backup", SetupStep::BackupConfig),
    ]
}

/// Step list: one equal-width column per step, so the list can never be wider
/// than the card. The previous single flex row (dot + label + connector per
/// step) was ~650px wide and spilled out of the 432px content box of the
/// `max-w-lg` card at desktop widths. Must stay in step with [`wizard_steps`].
const STEP_LIST_CLASS: &str = "grid grid-cols-5 mb-8";

/// Line from this step's dot to the next one. It is absolutely positioned
/// inside the step's column and starts/ends 1.25rem from each dot's centre
/// (dot radius 1rem + 0.25rem breathing room), so it never adds width.
const STEP_CONNECTOR_CLASS: &str =
    "absolute top-4 left-[calc(50%+1.25rem)] right-[calc(-50%+1.25rem)] h-px bg-border";

/// Where a step sits relative to the current one; drives its colours.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StepState {
    Done,
    Active,
    Upcoming,
}

impl StepState {
    /// State of step `i` when the wizard is on step `current_idx`.
    fn of(i: usize, current_idx: usize) -> Self {
        match i.cmp(&current_idx) {
            std::cmp::Ordering::Less => StepState::Done,
            std::cmp::Ordering::Equal => StepState::Active,
            std::cmp::Ordering::Greater => StepState::Upcoming,
        }
    }
}

/// Classes for a step's numbered dot (fixed 2rem, never shrinks).
fn step_dot_class(state: StepState) -> &'static str {
    match state {
        StepState::Active => {
            "relative w-8 h-8 shrink-0 rounded-full btn-gradient flex items-center justify-center text-sm font-bold"
        }
        StepState::Done => {
            "relative w-8 h-8 shrink-0 rounded-full bg-accent flex items-center justify-center text-sm font-bold"
        }
        StepState::Upcoming => {
            "relative w-8 h-8 shrink-0 rounded-full bg-input border border-border flex items-center justify-center text-sm text-text-secondary"
        }
    }
}

/// Classes for a step's label, shown under its dot from `md` up. Small text
/// that may wrap inside its column (e.g. "Recovery key") instead of pushing
/// the list wider. Below `md` the "Step n of 5 — label" line replaces it.
fn step_label_class(state: StepState) -> &'static str {
    match state {
        StepState::Active => {
            "hidden md:block mt-1 px-0.5 max-w-full text-xs leading-tight text-center break-words font-medium text-text-primary"
        }
        StepState::Done => {
            "hidden md:block mt-1 px-0.5 max-w-full text-xs leading-tight text-center break-words font-medium text-accent"
        }
        StepState::Upcoming => {
            "hidden md:block mt-1 px-0.5 max-w-full text-xs leading-tight text-center break-words text-text-secondary"
        }
    }
}

/// The step the wizard's Back button returns to, if any (UX-SETUP-04).
///
/// Only Storage (back to Device) and Backup (back to Storage) can go back:
/// the encryption password and the recovery key are one-way (going back would
/// suggest they can be redone), and Device follows the recovery key directly.
pub(crate) fn back_target(step: SetupStep) -> Option<SetupStep> {
    match step {
        SetupStep::RemoteStorage => Some(SetupStep::Device),
        SetupStep::BackupConfig => Some(SetupStep::RemoteStorage),
        SetupStep::EncryptionPassword | SetupStep::RecoveryKey | SetupStep::Device => None,
    }
}

/// Whether the wizard shows a Back button on `step` (see [`back_target`]).
pub(crate) fn can_go_back(step: SetupStep) -> bool {
    back_target(step).is_some()
}

/// Whether the Back button is shown right now. Once the Backup step has saved
/// the folder (`folder_saved`), setup is effectively done and Back is hidden,
/// so returning to Storage can't lead to a second backup config.
pub(crate) fn show_back(step: SetupStep, folder_saved: bool) -> bool {
    can_go_back(step) && !(step == SetupStep::BackupConfig && folder_saved)
}

/// Screen-reader text for the current position, e.g. "Step 4 of 5: Storage".
pub(crate) fn step_position_text(current_idx: usize, total: usize, label: &str) -> String {
    format!("Step {} of {}: {}", current_idx + 1, total, label)
}

/// The first-run setup wizard: header (Back / Sign out), the step list and the
/// current step's form. Sign out is always available so a user who started
/// setup on the wrong account isn't trapped (UX-SETUP-04).
#[component]
pub fn SetupWizard(step: SetupStep) -> impl IntoView {
    let steps = wizard_steps();

    let current_idx = step_index(step);
    let total_steps = steps.len();
    let current_label = steps[current_idx].0;

    let set_phase = use_context::<PhaseSignal>().map(|(_, set)| set);
    if set_phase.is_none() {
        leptos::logging::error!("SetupWizard: PhaseSignal context missing");
    }
    let session_controls = SessionControls::from_context();
    let on_sign_out = move |_: leptos::ev::MouseEvent| session_controls.sign_out();

    let session = use_context::<SessionSignal>().map(|(get, _)| get);
    let back_button = move || match (back_target(step), set_phase) {
        (Some(target), Some(set_phase))
            if show_back(step, session.is_some_and(|s| s.get().config_id.is_some())) =>
        {
            view! {
                <button
                    type="button"
                    class="text-sm text-text-secondary hover:text-text-primary transition-colors"
                    on:click=move |_| set_phase.set(AppPhase::Setup(target))
                >
                    "\u{2190} Back"
                </button>
            }
            .into_any()
        }
        _ => view! { <span></span> }.into_any(),
    };

    view! {
        <div class="flex items-center justify-center min-h-screen p-4 md:p-8">
            <div class="glass bg-surface border border-border rounded-3xl p-6 md:p-10 w-full max-w-lg shadow-2xl">
                <div class="flex items-center justify-between mb-4">
                    {back_button}
                    <button
                        type="button"
                        class="text-sm text-text-secondary hover:text-text-primary transition-colors"
                        on:click=on_sign_out
                    >
                        "Sign out"
                    </button>
                </div>
                // Step indicator: one sentence for screen readers, dots for sight.
                <p class="sr-only">
                    {step_position_text(current_idx, total_steps, current_label)}
                </p>
                <div class="md:hidden text-center text-xs font-medium text-text-secondary mb-3" aria-hidden="true">
                    {format!("Step {} of {} — {}", current_idx + 1, total_steps, current_label)}
                </div>
                <ol class=STEP_LIST_CLASS aria-label="Setup steps">
                    {steps.into_iter().enumerate().map(|(i, (label, _s))| {
                        let state = StepState::of(i, current_idx);
                        view! {
                            <li
                                class="relative flex flex-col items-center min-w-0"
                                aria-current=(state == StepState::Active).then_some("step")
                            >
                                {(i < total_steps - 1).then(|| view! {
                                    <span class=STEP_CONNECTOR_CLASS aria-hidden="true"></span>
                                })}
                                <div aria-hidden="true" class=step_dot_class(state)>
                                    {if state == StepState::Done { "\u{2713}".to_string() } else { (i + 1).to_string() }}
                                </div>
                                <span class=step_label_class(state)>
                                    {label}
                                </span>
                            </li>
                        }
                    }).collect_view()}
                </ol>

                {match step {
                    SetupStep::EncryptionPassword => view! { <EncryptionSetup /> }.into_any(),
                    SetupStep::RecoveryKey => view! { <RecoveryKeyStep /> }.into_any(),
                    SetupStep::Device => view! { <DeviceRegistration /> }.into_any(),
                    SetupStep::RemoteStorage => view! { <RemoteStorageConfig /> }.into_any(),
                    SetupStep::BackupConfig => view! { <BackupConfigSetup /> }.into_any(),
                }}
            </div>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The progress dots list every step once, in wizard order, and `step_index`
    /// agrees with that order. The recovery key comes straight after the password.
    #[test]
    fn steps_and_indices_agree() {
        let steps = wizard_steps();
        assert_eq!(steps.len(), 5);
        for (i, (_, step)) in steps.iter().enumerate() {
            assert_eq!(step_index(*step), i);
        }
        assert_eq!(steps[1].1, SetupStep::RecoveryKey);
    }

    /// Back exists only on Storage and Backup, and it never leads to the
    /// encryption password or the recovery key (UX-SETUP-04).
    #[test]
    fn back_only_from_storage_and_backup() {
        assert!(!can_go_back(SetupStep::EncryptionPassword));
        assert!(!can_go_back(SetupStep::RecoveryKey));
        assert!(!can_go_back(SetupStep::Device));
        assert!(can_go_back(SetupStep::RemoteStorage));
        assert!(can_go_back(SetupStep::BackupConfig));
        assert_eq!(
            back_target(SetupStep::RemoteStorage),
            Some(SetupStep::Device)
        );
        assert_eq!(
            back_target(SetupStep::BackupConfig),
            Some(SetupStep::RemoteStorage)
        );
        for (_, step) in wizard_steps() {
            let target = back_target(step);
            assert_ne!(target, Some(SetupStep::EncryptionPassword));
            assert_ne!(target, Some(SetupStep::RecoveryKey));
        }
    }

    /// After the folder is saved, the Backup step hides Back; Storage keeps it.
    #[test]
    fn back_hidden_after_folder_saved() {
        assert!(show_back(SetupStep::BackupConfig, false));
        assert!(!show_back(SetupStep::BackupConfig, true));
        assert!(show_back(SetupStep::RemoteStorage, true));
        assert!(!show_back(SetupStep::Device, false));
    }

    /// The step list has exactly one grid column per step. If a step is added
    /// without updating `grid-cols-N`, steps would wrap onto a second row.
    #[test]
    fn step_list_has_one_column_per_step() {
        let cols = format!("grid-cols-{}", wizard_steps().len());
        assert!(STEP_LIST_CLASS.split_whitespace().any(|c| c == cols));
        // A flex row sized by its content is what overflowed the card (VIS-1).
        assert!(!STEP_LIST_CLASS.contains("flex"));
    }

    /// Labels may wrap inside their column and the connector is taken out of
    /// the flow, so neither can make the list wider than the card (VIS-1).
    #[test]
    fn labels_wrap_and_connector_adds_no_width() {
        for state in [StepState::Done, StepState::Active, StepState::Upcoming] {
            let label = step_label_class(state);
            assert!(!label.contains("whitespace-nowrap"));
            assert!(label.contains("break-words"));
            assert!(label.contains("max-w-full"));
            // Labels stay hidden on narrow screens, where the text line shows instead.
            assert!(label.starts_with("hidden md:block"));
            assert!(step_dot_class(state).contains("shrink-0"));
        }
        assert!(STEP_CONNECTOR_CLASS.starts_with("absolute "));
    }

    /// Steps before the current one are done, the current one is active and
    /// the rest are upcoming.
    #[test]
    fn step_state_follows_current_index() {
        assert_eq!(StepState::of(0, 2), StepState::Done);
        assert_eq!(StepState::of(2, 2), StepState::Active);
        assert_eq!(StepState::of(4, 2), StepState::Upcoming);
    }

    /// The screen-reader position is 1-based and names the step.
    #[test]
    fn step_position_text_is_one_based() {
        assert_eq!(step_position_text(3, 5, "Storage"), "Step 4 of 5: Storage");
    }
}
