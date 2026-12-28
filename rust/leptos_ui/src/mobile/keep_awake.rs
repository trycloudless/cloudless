//! Keep-awake for a whole backup run (wireframe 25's "Keep screen on").
//!
//! The holder lives in the phone shell, not in the Back up now screen, so the
//! screen stays on while the backup runs even after the user goes to another
//! screen or tab. It is released when the run stops (finished, failed or
//! cancelled) and when the shell goes away, which is what Lock and Sign out
//! do. Leaving Back up now does not release it.
//!
//! [`next`] is the whole decision, as a pure function; [`KeepAwake`] only
//! feeds it events and performs the native call it asks for.

use leptos::prelude::*;

use super::run_seams::set_keep_awake;
use crate::state::BackupProgressSignal;

/// Something that can change whether the screen should stay on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AwakeEvent {
    /// A backup was started from Back up now with the switch on.
    /// `running` is whether the progress already reports the run as running.
    Started { running: bool },
    /// The progress reports whether a backup is running.
    Progress { running: bool },
    /// The shell unmounts: the app was locked or signed out.
    ShellClosed,
}

/// The native call to make, if any.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AwakeCommand {
    TurnOn,
    TurnOff,
}

/// Given whether keep-awake is held now and an event, return whether it is
/// held afterwards and the native call to make.
///
/// - A start takes it (once; a second start while held does nothing).
/// - A start whose run is already reported as not running is not taken:
///   `start_backup` marks the run as running before it returns, so "not
///   running" here means the run already ended, and nothing would release
///   it again.
/// - Only the end of the run or the shell closing releases it, and only
///   when it is held, so nothing ever turns off a keep-awake it never took.
pub fn next(held: bool, event: AwakeEvent) -> (bool, Option<AwakeCommand>) {
    match event {
        AwakeEvent::Started { .. } if held => (true, None),
        AwakeEvent::Started { running: true } => (true, Some(AwakeCommand::TurnOn)),
        AwakeEvent::Started { running: false } => (false, None),
        AwakeEvent::Progress { running: true } => (held, None),
        AwakeEvent::Progress { running: false } | AwakeEvent::ShellClosed if held => {
            (false, Some(AwakeCommand::TurnOff))
        }
        AwakeEvent::Progress { running: false } | AwakeEvent::ShellClosed => (false, None),
    }
}

/// The shell-wide keep-awake holder, from context.
#[derive(Clone, Copy)]
pub struct KeepAwake {
    held: RwSignal<bool>,
}

impl KeepAwake {
    /// Create the holder, provide it as context and release it when the run
    /// stops or the shell unmounts. Called once by `MobileShell`.
    pub fn provide() {
        let this = Self {
            held: RwSignal::new(false),
        };
        provide_context(this);
        if let Some((bp, _)) = use_context::<BackupProgressSignal>() {
            Effect::new(move || {
                let running = bp.with(|p| p.is_running);
                this.apply(AwakeEvent::Progress { running });
            });
        } else {
            leptos::logging::error!("KeepAwake: backup progress context missing");
        }
        on_cleanup(move || this.apply(AwakeEvent::ShellClosed));
    }

    /// The holder from context. `None` (logged) outside the phone shell.
    pub fn from_context() -> Option<Self> {
        let found = use_context::<Self>();
        if found.is_none() {
            leptos::logging::error!("KeepAwake: context missing");
        }
        found
    }

    /// Keep the screen on until the run that was just started stops.
    /// `running` is the progress's `is_running` right now.
    pub fn take(&self, running: bool) {
        self.apply(AwakeEvent::Started { running });
    }

    /// Feed one event to [`next`] and make the native call it returns.
    /// Uses `try_` access because the shell's cleanup can run while its
    /// signals are being disposed.
    fn apply(&self, event: AwakeEvent) {
        let Some(held) = self.held.try_get_untracked() else {
            // Already disposed: release anyway if it may have been held.
            if event == AwakeEvent::ShellClosed {
                set_keep_awake(false);
            }
            return;
        };
        let (now_held, command) = next(held, event);
        let _ = self.held.try_set(now_held);
        match command {
            Some(AwakeCommand::TurnOn) => set_keep_awake(true),
            Some(AwakeCommand::TurnOff) => set_keep_awake(false),
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Run a sequence of events from "not held" and return the native calls
    /// made, in order, plus whether it is held at the end.
    fn run(events: &[AwakeEvent]) -> (Vec<AwakeCommand>, bool) {
        let mut held = false;
        let mut calls = Vec::new();
        for e in events {
            let (h, c) = next(held, *e);
            held = h;
            calls.extend(c);
        }
        (calls, held)
    }

    /// Leaving Back up now while the backup keeps running
    /// must NOT release keep-awake. Leaving a screen is not an event at all
    /// any more; only progress and the shell closing are, so the screen stays
    /// on through any amount of "still running" progress.
    #[test]
    fn keep_awake_lasts_while_the_run_continues() {
        let (calls, held) = run(&[
            AwakeEvent::Started { running: true },
            AwakeEvent::Progress { running: true },
            AwakeEvent::Progress { running: true },
        ]);
        assert_eq!(calls, vec![AwakeCommand::TurnOn]);
        assert!(held, "still held while the backup runs");
    }

    /// Finished, failed or cancelled all show up as "not running": the
    /// screen is released exactly once.
    #[test]
    fn keep_awake_is_released_once_when_the_run_stops() {
        let (calls, held) = run(&[
            AwakeEvent::Started { running: true },
            AwakeEvent::Progress { running: false },
            AwakeEvent::Progress { running: false },
        ]);
        assert_eq!(calls, vec![AwakeCommand::TurnOn, AwakeCommand::TurnOff]);
        assert!(!held);
    }

    /// Lock and Sign out unmount the shell: a held keep-awake is released.
    #[test]
    fn lock_or_sign_out_releases_keep_awake() {
        let (calls, held) = run(&[
            AwakeEvent::Started { running: true },
            AwakeEvent::ShellClosed,
        ]);
        assert_eq!(calls, vec![AwakeCommand::TurnOn, AwakeCommand::TurnOff]);
        assert!(!held);
    }

    /// Nothing turns off a keep-awake that was never taken (switch off, or
    /// a backup started elsewhere, e.g. from Home's Resume).
    #[test]
    fn nothing_is_released_when_it_was_never_taken() {
        let (calls, held) = run(&[
            AwakeEvent::Progress { running: true },
            AwakeEvent::Progress { running: false },
            AwakeEvent::ShellClosed,
        ]);
        assert!(calls.is_empty(), "no native call: {calls:?}");
        assert!(!held);
    }

    /// A second start while held (e.g. a quick double tap) doesn't call the
    /// native side twice, and one stop still releases it.
    #[test]
    fn a_second_start_while_held_does_nothing() {
        let (calls, _) = run(&[
            AwakeEvent::Started { running: true },
            AwakeEvent::Started { running: true },
            AwakeEvent::Progress { running: false },
        ]);
        assert_eq!(calls, vec![AwakeCommand::TurnOn, AwakeCommand::TurnOff]);
    }

    /// A start whose run already ended (a very small backup finished before
    /// the switch was read) is not taken, so it can't stay on until Lock.
    #[test]
    fn a_start_of_an_already_ended_run_is_not_taken() {
        let (calls, held) = run(&[AwakeEvent::Started { running: false }]);
        assert!(calls.is_empty(), "no native call: {calls:?}");
        assert!(!held);
    }
}
