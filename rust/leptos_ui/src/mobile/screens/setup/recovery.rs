//! Recovery key (10).
//!
//! The desktop step ([`RecoveryKeyStep`]) inside the phone frame, unchanged:
//! it creates the key, shows it with Copy and Download, asks for both
//! acknowledgements ("CloudLess cannot recover this key" and "cannot reset my
//! encryption password") before Continue, and makes the user type the key
//! back. It has no skip and no back. The key is never logged.
//!
//! On a phone the step is given the platform, so Copy uses the sensitive
//! clipboard (cleared after a short delay, local-only), "Save to Files /
//! share" replaces "Download .txt", and the privacy screen is on while the
//! key is shown or typed back (see `RecoveryKeyFlow`).

use leptos::prelude::*;

use super::{setup_step_text, sign_out_action};
use crate::components::recovery_key_flow::phone_platform_for;
use crate::components::setup::recovery_key_step::{RecoveryKeyStep, STEP_LEAD, STEP_TITLE};
use crate::mobile::flow::FlowScreen;
use crate::state::*;

/// The recovery key screen.
#[component]
pub fn RecoveryKeyScreen() -> impl IntoView {
    let phone_platform = use_context::<SessionSignal>()
        .and_then(|(s, _)| phone_platform_for(&s.with_untracked(|s| s.device_platform.clone())));
    view! {
        <FlowScreen
            title=STEP_TITLE
            lead=STEP_LEAD
            step=setup_step_text(SetupStep::RecoveryKey)
            testid="mobile-setup-recovery-key"
            trailing=sign_out_action()
        >
            <RecoveryKeyStep hide_heading=true phone_platform=phone_platform />
        </FlowScreen>
    }
}
