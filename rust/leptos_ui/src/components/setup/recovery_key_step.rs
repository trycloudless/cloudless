//! Setup wizard step: create the account's recovery key.
//!
//! Comes straight after the encryption password. It cannot be skipped and has no
//! Back button: going back would re-run encryption setup, which the desktop app now
//! refuses once a key exists.

use api_types::encryption::RecoveryKeyMode;
use leptos::prelude::*;

use crate::components::recovery_key_flow::RecoveryKeyFlow;
use crate::state::*;

/// Wizard step wrapping [`RecoveryKeyFlow`] in `Create` mode. Moves on to device
/// registration once the key has been confirmed and stored.
#[component]
pub fn RecoveryKeyStep() -> impl IntoView {
    // App always provides PhaseSignal; render nothing rather than panic if it is missing.
    let Some((_, set_phase)) = use_context::<PhaseSignal>() else {
        leptos::logging::error!("RecoveryKeyStep rendered without PhaseSignal context");
        return ().into_any();
    };

    view! {
        <div>
            <h2 class="text-2xl md:text-3xl font-display font-bold gradient-text mb-1">"Save Your Recovery Key"</h2>
            <p class="text-text-secondary mb-6 text-sm">
                "CloudLess cannot reset your encryption password. This key is the only other way to unlock your backup."
            </p>
            <RecoveryKeyFlow
                mode=RecoveryKeyMode::Create
                on_done=Callback::new(move |_| set_phase.set(AppPhase::Setup(SetupStep::Device)))
            />
        </div>
    }
    .into_any()
}
