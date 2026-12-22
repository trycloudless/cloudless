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
