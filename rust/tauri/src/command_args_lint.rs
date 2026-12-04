//! Lint test: every Tauri command with a multi-word argument must use snake_case names.
//!
//! Tauri 2 expects camelCase argument names from JavaScript by default
//! (`job_id` must be sent as `jobId`). The Leptos UI sends snake_case keys, so a
//! command without `#[tauri::command(rename_all = "snake_case")]` silently receives
//! "missing argument" errors for every multi-word parameter. This test reads
//! `commands.rs` and fails if any such command slips in.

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
