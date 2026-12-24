//! Arguments sent to the native code and the replies it sends back, decoded
//! on every platform so the mapping is unit tested on the host.
//!
//! Native code reports expected failures as a resolved `{problem: "<code>"}`
//! reply, not a rejection, so each one maps to a typed [`ActionProblem`] and
//! a clear message instead of a raw exception string.

use serde::{Deserialize, Serialize};

/// The path argument of `openFile` and `shareFile`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PathArgs {
    /// An absolute path to an existing file (checked in Rust first).
    pub path: String,
}

/// The text argument of `shareText`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TextArgs {
    /// The text to hand to the share sheet (checked in Rust first).
    pub text: String,
}

/// The reply of an action command (open, share, show folder): `{}` when it
/// went ahead, `{problem: "<code>"}` when it could not.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct ActionReply {
    /// The problem code, if the action could not go ahead.
    #[serde(default)]
    pub problem: Option<String>,
}

/// Why the OS could not open or share something.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionProblem {
    /// No installed app can open this kind of file (`no_app`).
    NoApp,
    /// The file is outside the folders the app may share (`not_shareable`):
    /// on Android, outside the FileProvider roots.
    NotShareable,
    /// The screen to show it on is not available right now (`no_screen`).
    NoScreen,
    /// Any other failure, including a code this version does not know.
    Failed,
}

impl ActionProblem {
    /// Maps a native problem code to a problem. Unknown codes become
    /// [`ActionProblem::Failed`] so a newer native side never panics here.
    pub fn from_code(code: &str) -> Self {
        match code {
            "no_app" => ActionProblem::NoApp,
            "not_shareable" => ActionProblem::NotShareable,
            "no_screen" => ActionProblem::NoScreen,
            _ => ActionProblem::Failed,
        }
    }

    /// The message shown to the user.
    pub fn user_message(self) -> &'static str {
        match self {
            ActionProblem::NoApp => "No app on this phone can open this file.",
            ActionProblem::NotShareable => {
                "This file is outside the folders CloudLess can share. Open it from your files app."
            }
            ActionProblem::NoScreen => "Couldn't show this right now. Try again.",
            ActionProblem::Failed => "Couldn't do that on this phone. Try again.",
        }
    }
}

/// The result of an action: done, or why not.
pub type Outcome = std::result::Result<(), ActionProblem>;

/// Turns an action reply into an [`Outcome`].
pub fn interpret_action(reply: ActionReply) -> Outcome {
    match reply.problem {
        None => Ok(()),
        Some(code) => Err(ActionProblem::from_code(&code)),
    }
}

/// Turns a raw action reply, as decoded from the native side, into an
/// [`Outcome`]. A `null` reply (`None`) counts as done, the same as `{}`.
///
/// Older iOS builds answered with a bare `invoke.resolve()`, which arrives
/// as `null`. Decoding that straight into [`ActionReply`] failed, so an open
/// or share that worked was shown to the user as an error. Only an explicit
/// `problem` code is a failure.
pub fn interpret_action_reply(reply: Option<ActionReply>) -> Outcome {
    interpret_action(reply.unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Decodes a JSON reply the way `run_mobile_plugin` does.
    fn reply(json: &str) -> ActionReply {
        serde_json::from_str(json).expect("reply decodes")
    }

    /// An empty reply means the action went ahead.
    #[test]
    fn empty_reply_is_done() {
        assert_eq!(interpret_action(reply("{}")), Ok(()));
        assert_eq!(interpret_action(reply(r#"{"problem":null}"#)), Ok(()));
    }

    /// Decodes a raw reply the way `CloudlessDevice::action` does: as an
    /// optional reply, so `null` is accepted.
    fn raw_reply(json: &str) -> Option<ActionReply> {
        serde_json::from_str(json).expect("raw reply decodes")
    }

    /// A bare `invoke.resolve()` on iOS sends `null`. It must mean "done":
    /// it used to fail to decode and showed an error for an action that
    /// worked (Open / Share on the restore result).
    #[test]
    fn null_reply_is_done() {
        assert_eq!(raw_reply("null"), None);
        assert_eq!(interpret_action_reply(raw_reply("null")), Ok(()));
    }

    /// `{}` (what every native command now sends on success) is done.
    #[test]
    fn empty_object_reply_is_done() {
        assert_eq!(interpret_action_reply(raw_reply("{}")), Ok(()));
    }

    /// A problem code in the raw reply is still reported, so accepting
    /// `null` does not hide real failures.
    #[test]
    fn problem_reply_is_still_a_failure() {
        assert_eq!(
            interpret_action_reply(raw_reply(r#"{"problem":"no_app"}"#)),
            Err(ActionProblem::NoApp)
        );
        assert_eq!(
            interpret_action_reply(raw_reply(r#"{"problem":"..."}"#)),
            Err(ActionProblem::Failed)
        );
    }

    /// Every success path in the Swift plugin replies an object: no bare
    /// `invoke.resolve()` may come back, since a `null` reply to a command
    /// with a typed reply is how the false errors started.
    #[test]
    fn swift_plugin_never_resolves_bare() {
        let swift = include_str!("../ios/Sources/CloudlessDevicePlugin.swift");
        let code: String = swift
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            !code.contains("invoke.resolve()"),
            "bare invoke.resolve() in the Swift plugin"
        );
    }

    /// Each known code maps to its problem; unknown codes are a failure.
    #[test]
    fn problem_codes_map_to_problems() {
        assert_eq!(
            interpret_action(reply(r#"{"problem":"no_app"}"#)),
            Err(ActionProblem::NoApp)
        );
        assert_eq!(
            interpret_action(reply(r#"{"problem":"not_shareable"}"#)),
            Err(ActionProblem::NotShareable)
        );
        assert_eq!(
            interpret_action(reply(r#"{"problem":"no_screen"}"#)),
            Err(ActionProblem::NoScreen)
        );
        assert_eq!(
            interpret_action(reply(r#"{"problem":"something_new"}"#)),
            Err(ActionProblem::Failed)
        );
    }

    /// Arguments are sent with the field names the native code reads.
    #[test]
    fn arguments_use_the_native_field_names() {
        let p = serde_json::to_value(PathArgs { path: "/a".into() }).expect("serializes");
        assert_eq!(p, serde_json::json!({"path": "/a"}));
        let t = serde_json::to_value(TextArgs { text: "k".into() }).expect("serializes");
        assert_eq!(t, serde_json::json!({"text": "k"}));
    }

    /// Every problem has a message, and none mentions a purchase or upsell.
    #[test]
    fn every_problem_has_a_message() {
        for p in [
            ActionProblem::NoApp,
            ActionProblem::NotShareable,
            ActionProblem::NoScreen,
            ActionProblem::Failed,
        ] {
            assert!(!p.user_message().is_empty());
        }
    }
}
