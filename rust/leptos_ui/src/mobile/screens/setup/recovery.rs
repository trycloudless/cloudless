//! Recovery key (10).
//!
//! The desktop step ([`RecoveryKeyStep`]) inside the phone frame, unchanged:
//! it creates the key, shows it with Copy and Download, asks for both
//! acknowledgements ("CloudLess cannot recover this key" and "cannot reset my
//! encryption password") before Continue, and makes the user type the key
//! back. It has no skip and no back. The key is never logged.
//!
//! S7: the phone's sensitive clipboard (cleared after a short time, kept out
//! of clipboard history) and the privacy screen (key hidden in the app
//! switcher and from screenshots) come in a later commit and hook in here.

use leptos::prelude::*;

use super::{setup_step_text, sign_out_action};
use crate::components::setup::recovery_key_step::{RecoveryKeyStep, STEP_LEAD, STEP_TITLE};
use crate::mobile::flow::FlowScreen;
use crate::state::*;

/// The recovery key screen.
#[component]
pub fn RecoveryKeyScreen() -> impl IntoView {
    // S7: turn on the privacy screen while this screen is shown.
    view! {
        <FlowScreen
            title=STEP_TITLE
            lead=STEP_LEAD
            step=setup_step_text(SetupStep::RecoveryKey)
            testid="mobile-setup-recovery-key"
            trailing=sign_out_action()
        >
            // S7: Copy goes through the sensitive clipboard on phones.
            <RecoveryKeyStep hide_heading=true />
        </FlowScreen>
    }
}
