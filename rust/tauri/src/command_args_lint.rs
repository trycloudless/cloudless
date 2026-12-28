//! Lint test: every Tauri command with a multi-word argument must use snake_case names.
//!
//! Tauri 2 expects camelCase argument names from JavaScript by default
//! (`job_id` must be sent as `jobId`). The Leptos UI sends snake_case keys, so a
//! command without `#[tauri::command(rename_all = "snake_case")]` silently receives
//! "missing argument" errors for every multi-word parameter. This test reads
//! `commands.rs` and fails if any such command slips in.
//!
//! It also checks that every `#[tracing::instrument]` on a command skips the
//! arguments Tauri injects (`State`, `AppHandle`, `Window`, `WebviewWindow`).
//! Their `Debug` output is huge (an `AppHandle` prints the whole app state), so an
//! unskipped one floods every log line inside the span and the diagnostics export.

/// Argument types Tauri injects itself. Their names never come from the UI, so they
/// do not need renaming.
const INJECTED_TYPES: &[&str] = &[
    "State<",
    "tauri::State<",
    "AppHandle",
    "tauri::AppHandle",
    "Window",
    "tauri::Window",
    "WebviewWindow",
    "tauri::WebviewWindow",
];

/// Return the names of commands in `src` that take a multi-word argument (one with
/// an underscore, ignoring a leading `_`) but lack `rename_all = "snake_case"`.
///
/// This is a line-based scan, not a Rust parser: it relies on the repo's rustfmt
/// layout where the attribute is on its own line just above the `fn`.
pub(crate) fn commands_missing_snake_case(src: &str) -> Vec<String> {
    let mut offenders = Vec::new();
    let mut lines = src.lines().peekable();

    while let Some(line) = lines.next() {
        let trimmed = line.trim();
        if !trimmed.starts_with("#[tauri::command") {
            continue;
        }
        let has_snake_case = trimmed.contains("rename_all = \"snake_case\"");

        // Collect the signature from the `fn` line up to the opening brace.
        let mut signature = String::new();
        let mut in_fn = false;
        for next in lines.by_ref() {
            let t = next.trim();
            if !in_fn
                && (t.starts_with("pub async fn")
                    || t.starts_with("pub fn")
                    || t.starts_with("async fn")
                    || t.starts_with("fn "))
            {
                in_fn = true;
            }
            if in_fn {
                signature.push_str(t);
                signature.push(' ');
                if t.ends_with('{') || t.ends_with("where") {
                    break;
                }
            }
        }

        let Some((name, params)) = split_signature(&signature) else {
            continue;
        };
        let needs_rename = params.iter().any(|(param, ty)| {
            let param = param.trim_start_matches('_');
            param.contains('_') && !INJECTED_TYPES.iter().any(|inj| ty.starts_with(inj))
        });
        if needs_rename && !has_snake_case {
            offenders.push(name);
        }
    }
    offenders
}

/// Return the names of instrumented commands in `src` whose
/// `#[tracing::instrument(...)]` records an injected argument (`State`,
/// `AppHandle`, `Window`, `WebviewWindow`) because it is missing from `skip(...)`.
///
/// Like [`commands_missing_snake_case`], this is a line-based scan that relies on
/// rustfmt putting each attribute on its own line just above the `fn`. A
/// `skip_all` attribute counts as skipping everything.
pub(crate) fn instrumented_commands_recording_injected_args(src: &str) -> Vec<String> {
    let mut offenders = Vec::new();
    let mut lines = src.lines().peekable();

    while let Some(line) = lines.next() {
        let trimmed = line.trim();
        if !(trimmed.starts_with("#[tracing::instrument") || trimmed.starts_with("#[instrument")) {
            continue;
        }
        let skip_all = trimmed.contains("skip_all");
        let skipped = skipped_names(trimmed);

        // Collect the signature from the `fn` line up to the opening brace.
        let mut signature = String::new();
        let mut in_fn = false;
        for next in lines.by_ref() {
            let t = next.trim();
            if !in_fn
                && (t.starts_with("pub async fn")
                    || t.starts_with("pub fn")
                    || t.starts_with("async fn")
                    || t.starts_with("fn "))
            {
                in_fn = true;
            }
            if in_fn {
                signature.push_str(t);
                signature.push(' ');
                if t.ends_with('{') || t.ends_with("where") {
                    break;
                }
            }
        }
        if skip_all {
            continue;
        }
        let Some((name, params)) = split_signature(&signature) else {
            continue;
        };
        let records_injected = params.iter().any(|(param, ty)| {
            INJECTED_TYPES.iter().any(|inj| ty.starts_with(inj))
                && !skipped.iter().any(|s| s == param)
        });
        if records_injected {
            offenders.push(name);
        }
    }
    offenders
}

/// The argument names inside the first `skip(...)` of an `instrument` attribute
/// line, or an empty list when there is none.
fn skipped_names(attribute: &str) -> Vec<String> {
    let Some(start) = attribute.find("skip(") else {
        return Vec::new();
    };
    let rest = &attribute[start + "skip(".len()..];
    let Some(end) = rest.find(')') else {
        return Vec::new();
    };
    rest[..end]
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

/// Split `pub async fn name<...>(a: A, b: B<C, D>) -> R {` into the function name and
/// its `(param, type)` pairs, splitting only on commas outside `<>` / `()`.
fn split_signature(signature: &str) -> Option<(String, Vec<(String, String)>)> {
    let after_fn = signature.split("fn ").nth(1)?;
    let name: String = after_fn
        .chars()
        .take_while(|c| c.is_alphanumeric() || *c == '_')
        .collect();
    let open = after_fn.find('(')?;

    // Find the matching close paren for the parameter list.
    let mut depth = 0i32;
    let mut close = None;
    for (i, c) in after_fn[open..].char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    close = Some(open + i);
                    break;
                }
            }
            _ => {}
        }
    }
    let inner = &after_fn[open + 1..close?];

    let mut params = Vec::new();
    let mut current = String::new();
    let mut depth = 0i32;
    for c in inner.chars() {
        match c {
            '<' | '(' | '[' => depth += 1,
            '>' | ')' | ']' => depth -= 1,
            _ => {}
        }
        if c == ',' && depth == 0 {
            params.push(std::mem::take(&mut current));
        } else {
            current.push(c);
        }
    }
    params.push(current);

    let pairs = params
        .into_iter()
        .filter_map(|p| {
            let (n, t) = p.split_once(':')?;
            let n = n.trim().trim_start_matches("mut ").to_string();
            Some((n, t.trim().to_string()))
        })
        .collect();
    Some((name, pairs))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The real command file must have no offenders. If this fails, add
    /// `#[tauri::command(rename_all = "snake_case")]` to the named commands.
    #[test]
    fn all_commands_with_multi_word_args_use_snake_case() {
        let offenders = commands_missing_snake_case(include_str!("commands.rs"));
        assert!(
            offenders.is_empty(),
            "commands missing rename_all = \"snake_case\": {offenders:?}"
        );
    }

    /// A multi-word argument without the attribute is reported.
    #[test]
    fn flags_multi_word_arg_without_rename() {
        let src = "#[tauri::command]\npub async fn resume(\n    state: State<'_, AppState>,\n    job_id: Uuid,\n) -> TauriResult<()> {\n}\n";
        assert_eq!(commands_missing_snake_case(src), vec!["resume".to_string()]);
    }

    /// The same command with the attribute passes.
    #[test]
    fn accepts_multi_word_arg_with_rename() {
        let src = "#[tauri::command(rename_all = \"snake_case\")]\npub async fn resume(\n    state: State<'_, AppState>,\n    job_id: Uuid,\n) -> TauriResult<()> {\n}\n";
        assert!(commands_missing_snake_case(src).is_empty());
    }

    /// Single-word args, and injected args like `app_handle: AppHandle`, need no
    /// rename because their names never come from the UI.
    #[test]
    fn ignores_single_word_and_injected_args() {
        let src = "#[tauri::command]\n#[tracing::instrument(skip(state))]\npub async fn unlock(\n    state: State<'_, AppState>,\n    app_handle: AppHandle,\n    request: Req,\n) -> TauriResult<()> {\n}\n";
        assert!(commands_missing_snake_case(src).is_empty());
    }

    /// The real command file must have no instrumented command that records an
    /// injected argument. If this fails, add the named argument (`app_handle`,
    /// `state`, `window`, ...) to the command's `skip(...)` list.
    #[test]
    fn all_instrumented_commands_skip_injected_args() {
        let offenders = instrumented_commands_recording_injected_args(include_str!("commands.rs"));
        assert!(
            offenders.is_empty(),
            "instrumented commands recording an injected argument: {offenders:?}"
        );
    }

    /// The walkthrough bug: `app_handle: AppHandle` missing from `skip(...)` puts
    /// the whole `AppHandle { .. }` Debug dump in every log line of the span.
    #[test]
    fn flags_instrumented_command_with_unskipped_app_handle() {
        let src = "#[tauri::command]\n#[tracing::instrument(skip(state, request), fields(email = %x))]\npub async fn login(\n    state: State<'_, AppState>,\n    app_handle: AppHandle,\n    request: Req,\n) -> TauriResult<()> {\n}\n";
        assert_eq!(
            instrumented_commands_recording_injected_args(src),
            vec!["login".to_string()]
        );
    }

    /// `State`, `Window` and `WebviewWindow` are injected too and must be skipped.
    #[test]
    fn flags_unskipped_state_and_window() {
        let state = "#[tracing::instrument(skip(app_handle))]\npub async fn a(\n    state: State<'_, AppState>,\n    app_handle: AppHandle,\n) -> R {\n}\n";
        let window =
            "#[tracing::instrument]\npub async fn b(window: tauri::WebviewWindow) -> R {\n}\n";
        assert_eq!(
            instrumented_commands_recording_injected_args(state),
            vec!["a".to_string()]
        );
        assert_eq!(
            instrumented_commands_recording_injected_args(window),
            vec!["b".to_string()]
        );
    }

    /// Skipping every injected argument (or `skip_all`) passes, and plain data
    /// arguments such as `job_id: Uuid` may stay recorded.
    #[test]
    fn accepts_skipped_injected_args_and_recorded_data_args() {
        let skipped = "#[tracing::instrument(skip(state, app_handle))]\npub async fn a(\n    state: State<'_, AppState>,\n    app_handle: AppHandle,\n    job_id: Uuid,\n) -> R {\n}\n";
        let skip_all =
            "#[tracing::instrument(skip_all)]\npub async fn b(app_handle: AppHandle) -> R {\n}\n";
        assert!(instrumented_commands_recording_injected_args(skipped).is_empty());
        assert!(instrumented_commands_recording_injected_args(skip_all).is_empty());
    }

    /// Commas inside generic types do not split parameters.
    #[test]
    fn split_signature_respects_generics() {
        let (name, params) =
            split_signature("pub async fn f(a: HashMap<String, u8>, b_c: Vec<(u8, u8)>) -> R {")
                .unwrap_or_default();
        assert_eq!(name, "f");
        assert_eq!(params.len(), 2);
        assert_eq!(params[1].0, "b_c");
    }
}
