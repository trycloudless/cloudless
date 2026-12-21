//! Source lint tests for the UX-2 accessibility and failure-visibility rules.
//!
//! These are plain native `#[test]`s that read the UI source files at test time
//! (walking `leptos_ui/src` and `../shared_ui/src` from `CARGO_MANIFEST_DIR`), so a
//! newly added file is covered without editing a list here. Each test prints every
//! violation as `file:line: text` so the fix is easy to find.
//!
//! Before matching, each file is cleaned: comments are blanked out and
//! `#[cfg(test)] mod ... { ... }` blocks are blanked out, keeping byte offsets
//! and line numbers. The rules therefore apply to production code only, and a
//! comment that mentions a banned pattern does not trip them. The lint test
//! files themselves are skipped.
//!
//! Rules (UX-2 plan §4 C2 and the common brief "LINT RULES"):
//! 1. `fixed inset-0` only in `shared_ui/src/dialog.rs` (every overlay uses
//!    `Modal` / `ConfirmDialog`), UX-A11Y-01.
//! 2. Invoke failures are never dropped, UX-FAIL-01: no `let _ = tauri_invoke*`,
//!    no `Err(_) => {}`, no `_ => {}` arm in a match on an invoke result, and no
//!    `if let Ok(..) = tauri_invoke*` without an `else`.
//! 3. No `<tr` or `<h4` with `on:click` (not keyboard reachable), UX-A11Y-02.
//! 4. No raw Tailwind palette classes (`text-red-500` ...) in leptos_ui; use the
//!    theme tokens, UX-A11Y-03.
//! 5. The error-box class string only in `shared_ui/src/display.rs`; everything
//!    else renders `ErrorAlert`, UX-A11Y-05.
//! 6. No raw error text in the UI, UX-COPY-01: no `Some(e.to_string())` and no
//!    `format!` that interpolates a bare `e` / `err` / `error`. Use
//!    `TauriClientError::ui_message(context)` (or `user_message()`) instead.
//!    `components/common.rs` is exempt: it builds the typed error itself.
//! 7. No `.unwrap()` in the auth forms (`leptos_ui/src/components/auth/`),
//!    UX-AUTH-03: a missing context or unreadable form must show an error, not
//!    panic the WASM app on the sign-in screen.
//! 8. Every visible `<input` has an accessible name, UX-A11Y-04: an
//!    `aria-label` / `aria-labelledby`, an `id` that a `for=` in the same file
//!    points at, or a wrapping `<label>` (D13).
//! 9. No faint focus ring, UX-A11Y-07: no `ring-primary-tint` /
//!    `ring-primary-ring` as a focus ring; inputs use
//!    `focus-visible:ring-2 focus-visible:ring-primary` like `INPUT_CLASS`.
//! 10. No `.unwrap()` / `.expect(` anywhere in leptos_ui production code,
//!     UX-CODE-01, except straight after `use_context::<T>()`: a missing context
//!     is a wiring bug that fails at startup (D13). A panic in WASM kills the
//!     whole UI, so everything else handles the `None`/`Err`.
//! 11. The brand is spelled "CloudLess", UX-COPY-04: the word "Cloudless" never
//!     appears in leptos_ui, shared_ui or the Tauri commands (strings the user
//!     sees, including OS prompts).

use std::fs;
use std::path::{Path, PathBuf};

/// Files that are never scanned: the lint tests themselves quote the patterns.
const SKIPPED_FILES: &[&str] = &[
    "ux_lint_tests.rs",
    "load_error_lint_tests.rs",
    "native_controls_tests.rs",
    "token_contrast_tests.rs",
];

/// The only file allowed to render a full-screen overlay.
const DIALOG_FILE: &str = "shared_ui/src/dialog.rs";
/// The only file allowed to spell out the error-box classes.
const DISPLAY_FILE: &str = "shared_ui/src/display.rs";
/// Classes of the standard error box (see `shared_ui::display::ERROR_BOX_CLASS`).
const ERROR_BOX_CLASSES: &str = "bg-error-tint border border-error-border text-error";

/// Utility prefixes covered by the palette rule.
const PALETTE_PREFIXES: &[&str] = &["text", "bg", "border", "ring", "from", "to", "via"];
/// Tailwind palette colour names covered by the palette rule.
const PALETTE_COLOURS: &[&str] = &[
    "red", "green", "yellow", "blue", "amber", "emerald", "orange", "indigo", "purple", "pink",
    "teal", "cyan", "sky", "lime", "rose", "violet", "fuchsia", "slate", "gray", "zinc", "neutral",
    "stone",
];

/// One source file: path for messages (e.g. `leptos_ui/src/x.rs`) and its
/// cleaned text (comments and test modules blanked).
struct Source {
    label: String,
    code: String,
}

/// Recursively list the `.rs` files under `dir`, sorted for stable output.
/// Panics if the directory can't be read, so a wrong path can't pass silently.
fn rust_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let entries = fs::read_dir(dir).unwrap_or_else(|e| panic!("read_dir {}: {e}", dir.display()));
    for entry in entries {
        let path = entry.expect("dir entry").path();
        if path.is_dir() {
            out.extend(rust_files(&path));
        } else if path.extension().is_some_and(|x| x == "rs") {
            out.push(path);
        }
    }
    out.sort();
    out
}

/// Load and clean every scanned file under `<crate>/src`, labelled
/// `<crate_label>/src/...`.
fn load_crate(root: &Path, crate_label: &str) -> Vec<Source> {
    let src_dir = root.join("src");
    let files = rust_files(&src_dir);
    assert!(
        !files.is_empty(),
        "no .rs files under {}",
        src_dir.display()
    );
    files
        .into_iter()
        .filter(|p| {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            !SKIPPED_FILES.contains(&name)
        })
        .map(|p| {
            let rel = p
                .strip_prefix(&src_dir)
                .expect("under src")
                .to_string_lossy()
                .replace('\\', "/");
            let raw =
                fs::read_to_string(&p).unwrap_or_else(|e| panic!("read {}: {e}", p.display()));
            Source {
                label: format!("{crate_label}/src/{rel}"),
                code: blank_test_modules(&strip_comments(&raw)),
            }
        })
        .collect()
}

/// All scanned leptos_ui source files.
fn leptos_sources() -> Vec<Source> {
    load_crate(Path::new(env!("CARGO_MANIFEST_DIR")), "leptos_ui")
}

/// All scanned shared_ui source files.
fn shared_ui_sources() -> Vec<Source> {
    load_crate(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../shared_ui"),
        "shared_ui",
    )
}

/// Length in bytes of the string literal starting at `i` (`"..."`, `r"..."`,
/// `r#"..."#`, `b"..."`), or `None` if no string literal starts there.
fn string_literal_len(b: &[u8], i: usize) -> Option<usize> {
    let mut j = i;
    if b.get(j) == Some(&b'b') {
        j += 1;
    }
    if b.get(j) == Some(&b'r') {
        // Raw string: r, then N hashes, then a quote; ends at quote + N hashes.
        let mut k = j + 1;
        let mut hashes = 0;
        while b.get(k) == Some(&b'#') {
            hashes += 1;
            k += 1;
        }
        if b.get(k) != Some(&b'"') {
            return None;
        }
        // Only treat it as a literal if `r` starts a token (not `for"` etc.).
        if i > 0 && (b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_') {
            return None;
        }
        let mut m = k + 1;
        while m < b.len() {
            if b[m] == b'"' && (0..hashes).all(|h| b.get(m + 1 + h) == Some(&b'#')) {
                return Some(m + 1 + hashes - i);
            }
            m += 1;
        }
        return Some(b.len() - i);
    }
    if b.get(j) != Some(&b'"') {
        return None;
    }
    if j > i && i > 0 && (b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_') {
        return None;
    }
    let mut m = j + 1;
    while m < b.len() {
        match b[m] {
            b'\\' => m += 2,
            b'"' => return Some(m + 1 - i),
            _ => m += 1,
        }
    }
    Some(b.len() - i)
}

/// Length of a char literal at `i` (`'x'`, `'\n'`, `'\''`, `'{'`), or `None` for
/// a lifetime or label such as `'a`.
fn char_literal_len(b: &[u8], i: usize) -> Option<usize> {
    if b.get(i) != Some(&b'\'') {
        return None;
    }
    if b.get(i + 1) == Some(&b'\\') {
        // Escaped char: find the closing quote within a few bytes (\u{...} included).
        return (i + 3..(i + 12).min(b.len()))
            .find(|&k| b[k] == b'\'')
            .map(|k| k + 1 - i);
    }
    // One (possibly multi-byte) char followed by a quote.
    let rest = std::str::from_utf8(&b[i + 1..]).ok()?;
    let c = rest.chars().next()?;
    let after = i + 1 + c.len_utf8();
    (b.get(after) == Some(&b'\'')).then_some(after + 1 - i)
}

/// Replace comments (`//...`, `/* ... */`, nested) with spaces, outside string
/// and char literals. Newlines are kept so line numbers stay correct.
fn strip_comments(src: &str) -> String {
    let b = src.as_bytes();
    let mut out = b.to_vec();
    let mut i = 0;
    while i < b.len() {
        if let Some(n) = string_literal_len(b, i).or_else(|| char_literal_len(b, i)) {
            i += n;
            continue;
        }
        if b[i] == b'/' && b.get(i + 1) == Some(&b'/') {
            while i < b.len() && b[i] != b'\n' {
                out[i] = b' ';
                i += 1;
            }
            continue;
        }
        if b[i] == b'/' && b.get(i + 1) == Some(&b'*') {
            let mut depth = 0;
            while i < b.len() {
                if b[i] == b'/' && b.get(i + 1) == Some(&b'*') {
                    depth += 1;
                    out[i] = b' ';
                    out[i + 1] = b' ';
                    i += 2;
                } else if b[i] == b'*' && b.get(i + 1) == Some(&b'/') {
                    depth -= 1;
                    out[i] = b' ';
                    out[i + 1] = b' ';
                    i += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    if b[i] != b'\n' {
                        out[i] = b' ';
                    }
                    i += 1;
                }
            }
            continue;
        }
        i += 1;
    }
    // Only ASCII bytes were replaced by ASCII spaces at char boundaries of ASCII
    // comment markers, but a comment may contain multi-byte chars: lossy is fine
    // because those bytes became spaces too.
    String::from_utf8_lossy(&out).into_owned()
}

/// Index of the bracket that closes the one at `open` (`{`, `(` or `[`),
/// skipping string and char literals. `None` if unbalanced.
fn matching_close(code: &str, open: usize) -> Option<usize> {
    let b = code.as_bytes();
    let (o, c) = match b.get(open)? {
        b'{' => (b'{', b'}'),
        b'(' => (b'(', b')'),
        b'[' => (b'[', b']'),
        _ => return None,
    };
    let mut depth = 0usize;
    let mut i = open;
    while i < b.len() {
        if let Some(n) = string_literal_len(b, i).or_else(|| char_literal_len(b, i)) {
            i += n;
            continue;
        }
        if b[i] == o {
            depth += 1;
        } else if b[i] == c {
            depth -= 1;
            if depth == 0 {
                return Some(i);
            }
        }
        i += 1;
    }
    None
}

/// Blank out `#[cfg(test)] mod name { ... }` blocks (keeping newlines), so test
/// code that quotes banned patterns is not linted.
fn blank_test_modules(code: &str) -> String {
    let mut out = code.as_bytes().to_vec();
    let mut from = 0;
    while let Some(pos) = code[from..].find("#[cfg(test)]") {
        let start = from + pos;
        let after = code[start + "#[cfg(test)]".len()..].trim_start();
        let after_start = code.len() - after.len();
        from = start + 1;
        if !after.starts_with("mod ") {
            continue;
        }
        let Some(brace) = code[after_start..]
            .find(['{', ';'])
            .map(|k| after_start + k)
        else {
            continue;
        };
        if code.as_bytes()[brace] == b';' {
            continue; // `mod foo;`: the file itself is handled on its own.
        }
        if let Some(end) = matching_close(code, brace) {
            for byte in &mut out[start..=end] {
                if *byte != b'\n' {
                    *byte = b' ';
                }
            }
            from = end;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// 1-based line number of byte offset `pos`.
fn line_of(code: &str, pos: usize) -> usize {
    code[..pos].bytes().filter(|&b| b == b'\n').count() + 1
}

/// `file:line: trimmed line text` for a violation at byte offset `pos`.
fn report(src: &Source, pos: usize) -> String {
    let line_no = line_of(&src.code, pos);
    let text = src.code.lines().nth(line_no - 1).unwrap_or("").trim();
    format!("{}:{}: {}", src.label, line_no, text)
}

/// All scanned Tauri crate source files (only rule 11 covers them).
fn tauri_sources() -> Vec<Source> {
    load_crate(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../tauri"),
        "tauri",
    )
}

/// Whether the `.unwrap()` / `.expect(` at `pos` directly follows
/// `use_context::<T>()` (whitespace and line breaks allowed in between). Those
/// are the only allowed panics in leptos_ui (rule 10, D13).
fn follows_use_context(code: &str, pos: usize) -> bool {
    let before = &code[..pos];
    let Some(start) = before.rfind("use_context::<") else {
        return false;
    };
    let between = &before[start..];
    !between.contains(';') && between.trim_end().ends_with(">()")
}

/// Byte offsets of `.unwrap()` and `.expect(` calls that are not on a
/// `use_context::<T>()` result (rule 10).
fn disallowed_panics(code: &str) -> Vec<usize> {
    let mut hits: Vec<usize> = find_all(code, ".unwrap()")
        .into_iter()
        .chain(find_all(code, ".expect("))
        .filter(|&p| !follows_use_context(code, p))
        .collect();
    hits.sort_unstable();
    hits
}

/// Byte offsets of the word "Cloudless" (not part of a longer identifier).
fn wrong_brand_case(code: &str) -> Vec<usize> {
    let b = code.as_bytes();
    find_all(code, "Cloudless")
        .into_iter()
        .filter(|&p| {
            let end = p + "Cloudless".len();
            (p == 0 || !is_word_byte(b[p - 1])) && (end >= b.len() || !is_word_byte(b[end]))
        })
        .collect()
}

/// Byte offsets of every occurrence of `needle` in `hay`.
fn find_all(hay: &str, needle: &str) -> Vec<usize> {
    hay.match_indices(needle).map(|(i, _)| i).collect()
}

/// Fail with every violation listed, one per line.
fn assert_no_violations(rule: &str, violations: &[String]) {
    assert!(
        violations.is_empty(),
        "{rule}: {} violation(s):\n{}",
        violations.len(),
        violations.join("\n")
    );
}

/// Whether `s` (after leading whitespace) starts with an arm body that does
/// nothing: `{}` or `()` (optionally followed by a comma).
fn is_empty_arm_body(s: &str) -> bool {
    let t = s.trim_start();
    let rest = if let Some(r) = t.strip_prefix('{') {
        r.trim_start().strip_prefix('}')
    } else if let Some(r) = t.strip_prefix('(') {
        r.trim_start().strip_prefix(')')
    } else {
        None
    };
    rest.is_some()
}

/// Offsets of match arms `<pattern> => {}` / `=> ()` whose pattern (trimmed, with
/// whitespace removed) equals `pattern`, e.g. `Err(_)` or `_`.
fn empty_arms(code: &str, pattern: &str) -> Vec<usize> {
    let mut out = Vec::new();
    for arrow in find_all(code, "=>") {
        if !is_empty_arm_body(&code[arrow + 2..]) {
            continue;
        }
        // The pattern is the text between the previous `{`, `,` or newline and `=>`.
        let before = &code[..arrow];
        let start = before.rfind(['\n', '{', ',']).map_or(0, |k| k + 1);
        let pat: String = before[start..]
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        if pat == pattern {
            out.push(start + (before[start..].len() - before[start..].trim_start().len()));
        }
    }
    out
}

/// Whether a byte is part of a Rust/regex word (`[A-Za-z0-9_]`), for `\b` checks.
fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Offsets of raw palette classes in `code`, matching
/// `\b(text|bg|border|ring|from|to|via)-(red|...|stone)-\d{2,3}\b` by hand (the
/// crate has no `regex` dependency). An opacity suffix such as `/20` follows the
/// digits and does not change the match.
fn palette_matches(code: &str) -> Vec<usize> {
    let b = code.as_bytes();
    let mut out = Vec::new();
    for prefix in PALETTE_PREFIXES {
        for start in find_all(code, &format!("{prefix}-")) {
            if start > 0 && is_word_byte(b[start - 1]) {
                continue;
            }
            let after_prefix = start + prefix.len() + 1;
            for colour in PALETTE_COLOURS {
                let Some(rest) = code[after_prefix..].strip_prefix(colour) else {
                    continue;
                };
                let Some(digits) = rest.strip_prefix('-') else {
                    continue;
                };
                let n = digits.bytes().take_while(u8::is_ascii_digit).count();
                let next = digits.as_bytes().get(n).copied();
                if (2..=3).contains(&n) && !next.is_some_and(is_word_byte) {
                    out.push(start);
                }
            }
        }
    }
    out.sort_unstable();
    out
}

/// Offsets of `<tr` / `<h4` opening tags that carry `on:click`. The tag runs to
/// the first `>` outside braces and strings that is not part of `=>` or `->`.
fn clickable_tags(code: &str) -> Vec<usize> {
    let b = code.as_bytes();
    let mut out = Vec::new();
    for tag in ["<tr", "<h4"] {
        for start in find_all(code, tag) {
            let after = start + tag.len();
            if !b
                .get(after)
                .is_some_and(|c| c.is_ascii_whitespace() || *c == b'>')
            {
                continue;
            }
            let mut i = after;
            let mut depth = 0usize;
            let mut end = b.len();
            while i < b.len() {
                if let Some(n) = string_literal_len(b, i).or_else(|| char_literal_len(b, i)) {
                    i += n;
                    continue;
                }
                match b[i] {
                    b'{' | b'(' | b'[' => depth += 1,
                    b'}' | b')' | b']' => depth = depth.saturating_sub(1),
                    b'>' if depth == 0 && !matches!(b[i - 1], b'=' | b'-') => {
                        end = i;
                        break;
                    }
                    _ => {}
                }
                i += 1;
            }
            if code[after..end].contains("on:click") {
                out.push(start);
            }
        }
    }
    out.sort_unstable();
    out
}

/// Offsets of `let _ = <...>tauri_invoke...(`: the callee before the first `(`
/// mentions `tauri_invoke`.
fn discarded_invokes(code: &str) -> Vec<usize> {
    let mut out = Vec::new();
    for start in find_all(code, "let _") {
        let rest = code[start + 5..].trim_start();
        let Some(rest) = rest.strip_prefix('=') else {
            continue;
        };
        let callee = rest.split('(').next().unwrap_or("");
        if callee.contains("tauri_invoke") {
            out.push(start);
        }
    }
    out
}

/// Index of the first `{` at or after `from` that is not inside `(...)`,
/// `[...]`, a string or a char literal: the block that follows a `match` or
/// `if let` scrutinee (a struct literal inside call arguments is skipped).
fn block_open_after(code: &str, from: usize) -> Option<usize> {
    let b = code.as_bytes();
    let mut i = from;
    while i < b.len() {
        if let Some(n) = string_literal_len(b, i).or_else(|| char_literal_len(b, i)) {
            i += n;
            continue;
        }
        match b[i] {
            b'(' | b'[' => i = matching_close(code, i)?,
            b'{' => return Some(i),
            _ => {}
        }
        i += 1;
    }
    None
}

/// Offsets of `_ => {}` arms whose enclosing `match` scrutinee calls an invoke.
///
/// Heuristic: the nearest `match` before the arm whose `{ ... }` block contains
/// the arm is the enclosing match; if the text between `match` and its `{`
/// mentions `tauri_invoke`, the arm drops an invoke result. A match on a variable
/// that holds an invoke result is not caught; review covers that case.
fn wildcard_after_invoke(code: &str) -> Vec<usize> {
    let mut out = Vec::new();
    let matches = find_all(code, "match ");
    for arm in empty_arms(code, "_") {
        let enclosing = matches.iter().rev().filter(|&&m| m < arm).find_map(|&m| {
            let brace = block_open_after(code, m)?;
            let close = matching_close(code, brace)?;
            (brace < arm && arm < close).then_some((m, brace))
        });
        if let Some((m, brace)) = enclosing
            && code[m..brace].contains("tauri_invoke")
        {
            out.push(arm);
        }
    }
    out
}

/// Offsets of `if let Ok(..) = <invoke>` statements with no `else`: the error is
/// dropped. The scrutinee runs to the `{` that opens the body.
fn if_let_ok_invoke_without_else(code: &str) -> Vec<usize> {
    let mut out = Vec::new();
    for start in find_all(code, "if let Ok(") {
        let Some(paren) = code[start..].find('(').map(|k| start + k) else {
            continue;
        };
        let Some(pat_end) = matching_close(code, paren) else {
            continue;
        };
        // The body opens at the first `{` after the scrutinee at bracket depth 0.
        let body = block_open_after(code, pat_end + 1);
        let Some(body) = body else { continue };
        if !code[pat_end..body].contains("tauri_invoke") {
            continue;
        }
        let Some(close) = matching_close(code, body) else {
            continue;
        };
        if !code[close + 1..].trim_start().starts_with("else") {
            out.push(start);
        }
    }
    out
}

/// The only file allowed to stringify a raw error (it builds `TauriClientError`).
const ERROR_TYPE_FILE: &str = "leptos_ui/src/components/common.rs";
/// Names an error binding usually has in a closure or match arm.
const ERROR_NAMES: &[&str] = &["e", "err", "error"];

/// Rule 6 matcher: offsets of `Some(<err>.to_string())` and of `format!(...)`
/// calls that interpolate a bare error binding, either as an argument
/// (`format!("x {}", e)`) or inline (`format!("x {e}")`).
fn raw_error_text(code: &str) -> Vec<usize> {
    let mut out = Vec::new();
    for name in ERROR_NAMES {
        out.extend(find_all(code, &format!("Some({name}.to_string())")));
    }
    for start in find_all(code, "format!(") {
        let open = start + "format!".len();
        let Some(close) = matching_close(code, open) else {
            continue;
        };
        let inner = &code[open + 1..close];
        let inline = ERROR_NAMES
            .iter()
            .any(|n| inner.contains(&format!("{{{n}}}")) || inner.contains(&format!("{{{n}:")));
        let as_arg = inner
            .split(',')
            .skip(1)
            .any(|arg| ERROR_NAMES.contains(&arg.trim()));
        if inline || as_arg {
            out.push(start);
        }
    }
    out.sort_unstable();
    out
}

/// Rule 6 (UX-COPY-01): raw error text never goes into an error signal or toast.
#[test]
fn no_raw_error_text_in_ui() {
    let violations: Vec<String> = leptos_sources()
        .iter()
        .filter(|src| src.label != ERROR_TYPE_FILE)
        .flat_map(|src| {
            raw_error_text(&src.code)
                .into_iter()
                .map(move |p| report(src, p))
        })
        .collect();
    assert_no_violations(
        "raw error text in the UI (use `e.ui_message(\"Couldn't ...\")`)",
        &violations,
    );
}

/// Value of the attribute `name` in an element's attribute text: the quoted
/// literal, or the Rust expression up to the next whitespace. The attribute
/// must start at a word boundary, so `data-testid=` doesn't count as `id=`.
fn attr_value<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let needle = format!("{name}=");
    let mut from = 0;
    while let Some(rel) = tag[from..].find(&needle) {
        let at = from + rel;
        let boundary = at == 0 || tag.as_bytes()[at - 1].is_ascii_whitespace();
        let value_start = at + needle.len();
        if boundary {
            let rest = &tag[value_start..];
            if let Some(stripped) = rest.strip_prefix('"') {
                return stripped.find('"').map(|end| &stripped[..end]);
            }
            let end = rest
                .find(|c: char| c.is_ascii_whitespace() || c == '/')
                .unwrap_or(rest.len());
            return Some(&rest[..end]);
        }
        from = value_start;
    }
    None
}

/// Rule 8 matcher: offsets of `<input` tags without an accessible name.
/// A tag is fine when it has `aria-label`/`aria-labelledby`, is
/// `type="hidden"`, sits inside an open `<label>`, or has an `id` that some
/// `for=` in the same file names (literal or the same expression).
fn unlabelled_inputs(code: &str) -> Vec<usize> {
    let mut out = Vec::new();
    for start in find_all(code, "<input") {
        let Some(len) = code[start..].find("/>") else {
            continue;
        };
        let tag = &code[start..start + len];
        if tag.contains("aria-label") || tag.contains("type=\"hidden\"") {
            continue;
        }
        let before = &code[..start];
        let in_label = before
            .rfind("<label")
            .is_some_and(|open| !before[open..].contains("</label>"));
        if in_label {
            continue;
        }
        let referenced = attr_value(tag, "id").is_some_and(|id| {
            code.contains(&format!("for=\"{id}\"")) || code.contains(&format!("for={id}"))
        });
        if !referenced {
            out.push(start);
        }
    }
    out
}

/// Rule 8 (UX-A11Y-04): every visible input has an accessible name.
#[test]
fn every_input_has_a_label() {
    let violations: Vec<String> = leptos_sources()
        .iter()
        .chain(shared_ui_sources().iter())
        .flat_map(|src| {
            unlabelled_inputs(&src.code)
                .into_iter()
                .map(move |p| report(src, p))
        })
        .collect();
    assert_no_violations(
        "`<input` without aria-label, a matching `for=`, or a wrapping <label>",
        &violations,
    );
}

/// Rule 9 (UX-A11Y-07): focus rings use the solid primary colour. The 20%-alpha
/// tint/ring colours next to `focus:outline-none` are nearly invisible.
#[test]
fn no_faint_focus_ring() {
    let violations: Vec<String> = leptos_sources()
        .iter()
        .chain(shared_ui_sources().iter())
        .flat_map(|src| {
            ["focus:ring-primary-tint", "focus:ring-primary-ring"]
                .into_iter()
                .flat_map(|needle| find_all(&src.code, needle))
                .map(move |p| report(src, p))
                .collect::<Vec<_>>()
        })
        .collect();
    assert_no_violations(
        "faint focus ring (use focus-visible:ring-primary)",
        &violations,
    );
}

/// Directory covered by rule 7 (no `.unwrap()` in the auth forms).
const AUTH_DIR: &str = "leptos_ui/src/components/auth/";

/// Rule 7 (UX-AUTH-03): the auth forms never `.unwrap()`; they handle the
/// missing value and show an error instead of panicking.
#[test]
fn no_unwrap_in_auth_forms() {
    let sources = leptos_sources();
    let auth: Vec<&Source> = sources
        .iter()
        .filter(|src| src.label.starts_with(AUTH_DIR))
        .collect();
    // Guard against a moved directory making this rule vacuous.
    assert!(auth.len() >= 4, "expected the auth forms under {AUTH_DIR}");
    let violations: Vec<String> = auth
        .iter()
        .flat_map(|src| {
            find_all(&src.code, ".unwrap()")
                .into_iter()
                .map(move |p| report(src, p))
        })
        .collect();
    assert_no_violations("`.unwrap()` in an auth form", &violations);
}

/// Rule 10 (UX-CODE-01): leptos_ui never panics on a missing DOM node, form,
/// window or parse result; only `use_context::<T>().unwrap()` is allowed.
#[test]
fn no_unwrap_or_expect_outside_use_context() {
    let violations: Vec<String> = leptos_sources()
        .iter()
        .flat_map(|src| {
            disallowed_panics(&src.code)
                .into_iter()
                .map(move |p| report(src, p))
        })
        .collect();
    assert_no_violations("`.unwrap()`/`.expect(` outside use_context", &violations);
}

/// Rule 11 (UX-COPY-04): the brand is always "CloudLess".
#[test]
fn brand_is_spelled_cloudless_with_capital_l() {
    let mut sources = leptos_sources();
    sources.extend(shared_ui_sources());
    sources.extend(tauri_sources());
    let violations: Vec<String> = sources
        .iter()
        .flat_map(|src| {
            wrong_brand_case(&src.code)
                .into_iter()
                .map(move |p| report(src, p))
        })
        .collect();
    assert_no_violations("\"Cloudless\" (spell it CloudLess)", &violations);
}

/// Rule 1 (UX-A11Y-01): only `Modal` in dialog.rs renders a full-screen overlay.
#[test]
fn fixed_inset_0_only_in_dialog() {
    let mut violations = Vec::new();
    for src in leptos_sources().iter().chain(shared_ui_sources().iter()) {
        if src.label == DIALOG_FILE {
            continue;
        }
        for pos in find_all(&src.code, "fixed inset-0") {
            violations.push(report(src, pos));
        }
    }
    assert_no_violations(
        "`fixed inset-0` outside shared_ui/src/dialog.rs (use Modal)",
        &violations,
    );
}

/// Rule 2a (UX-FAIL-01): an invoke result is never thrown away with `let _ =`.
#[test]
fn no_discarded_invoke_results() {
    let violations: Vec<String> = leptos_sources()
        .iter()
        .flat_map(|src| {
            discarded_invokes(&src.code)
                .into_iter()
                .map(move |p| report(src, p))
        })
        .collect();
    assert_no_violations("`let _ = tauri_invoke*` drops the error", &violations);
}

/// Rule 2b (UX-FAIL-01): no empty `Err(_)` arm anywhere in leptos_ui.
#[test]
fn no_empty_err_arms() {
    let violations: Vec<String> = leptos_sources()
        .iter()
        .flat_map(|src| {
            empty_arms(&src.code, "Err(_)")
                .into_iter()
                .map(move |p| report(src, p))
        })
        .collect();
    assert_no_violations("`Err(_) => {}` drops the error", &violations);
}

/// Rule 2c (UX-FAIL-01): no empty `_` arm in a match on an invoke result, and no
/// `if let Ok(..) = tauri_invoke*` without an `else` (both drop the error).
#[test]
fn no_dropped_invoke_errors_in_match_or_if_let() {
    let mut violations = Vec::new();
    for src in &leptos_sources() {
        for pos in wildcard_after_invoke(&src.code) {
            violations.push(report(src, pos));
        }
        for pos in if_let_ok_invoke_without_else(&src.code) {
            violations.push(report(src, pos));
        }
    }
    assert_no_violations(
        "invoke error dropped (`_ => {}` on an invoke match, or `if let Ok(..) = tauri_invoke` without else)",
        &violations,
    );
}

/// Rule 3 (UX-A11Y-02): rows and headings are not buttons; put a `<button>` inside.
#[test]
fn no_clickable_tr_or_h4() {
    let violations: Vec<String> = leptos_sources()
        .iter()
        .flat_map(|src| {
            clickable_tags(&src.code)
                .into_iter()
                .map(move |p| report(src, p))
        })
        .collect();
    assert_no_violations(
        "`<tr`/`<h4` with on:click (not keyboard reachable)",
        &violations,
    );
}

/// Rule 4 (UX-A11Y-03): no raw palette colours in leptos_ui; they ignore the
/// theme and were the main contrast failures.
#[test]
fn no_raw_palette_classes() {
    let violations: Vec<String> = leptos_sources()
        .iter()
        .flat_map(|src| {
            palette_matches(&src.code)
                .into_iter()
                .map(move |p| report(src, p))
        })
        .collect();
    assert_no_violations("raw Tailwind palette class (use theme tokens)", &violations);
}

/// Rule 5 (UX-A11Y-05): error boxes go through `ErrorAlert` (role="alert").
#[test]
fn error_box_class_only_in_display() {
    let mut violations = Vec::new();
    for src in leptos_sources().iter().chain(shared_ui_sources().iter()) {
        if src.label == DISPLAY_FILE {
            continue;
        }
        for pos in find_all(&src.code, ERROR_BOX_CLASSES) {
            violations.push(report(src, pos));
        }
    }
    assert_no_violations("inline error box (use ErrorAlert)", &violations);
}

/// The scanner sees both crates; an empty walk would make every rule pass.
#[test]
fn scanner_finds_both_crates() {
    let leptos = leptos_sources();
    let shared = shared_ui_sources();
    assert!(
        leptos
            .iter()
            .any(|s| s.label == "leptos_ui/src/components/app.rs")
    );
    assert!(shared.iter().any(|s| s.label == DIALOG_FILE));
    assert!(shared.iter().any(|s| s.label == DISPLAY_FILE));
    assert!(!leptos.iter().any(|s| s.label.ends_with("ux_lint_tests.rs")));
}

// ── Tests of the matchers themselves ───────────────────────────────

/// Comments are blanked (also nested block comments), strings are kept, and
/// line numbers don't move.
#[test]
fn strip_comments_keeps_strings_and_lines() {
    let src = "let a = \"// not a comment\"; // fixed inset-0\n/* x /* y */ z */ let b = 'c';\n";
    let out = strip_comments(src);
    assert!(out.contains("\"// not a comment\""));
    assert!(!out.contains("fixed inset-0"));
    assert!(!out.contains('z'));
    assert!(out.contains("let b = 'c';"));
    assert_eq!(out.lines().count(), src.lines().count());
}

/// `#[cfg(test)] mod tests { .. }` is blanked; `#[cfg(test)] mod x;` and
/// non-module items are left alone.
#[test]
fn blank_test_modules_only_blanks_test_mods() {
    let src = "fn a() {}\n#[cfg(test)]\nmod tests {\n    fn b() { \"fixed inset-0\" }\n}\n#[cfg(test)]\nmod other;\n";
    let out = blank_test_modules(src);
    assert!(out.contains("fn a() {}"));
    assert!(!out.contains("fixed inset-0"));
    assert!(out.contains("mod other;"));
    assert_eq!(out.lines().count(), src.lines().count());
}

/// The palette matcher follows the regex: word boundary before, 2-3 digits,
/// word boundary after, opacity suffix allowed, tokens not matched.
#[test]
fn palette_matcher_follows_the_regex() {
    assert_eq!(palette_matches("class=\"text-red-500\"").len(), 1);
    assert_eq!(palette_matches("hover:bg-green-50/20").len(), 1);
    assert_eq!(palette_matches("from-indigo-600 to-purple-600").len(), 2);
    assert_eq!(
        palette_matches("text-error bg-error-tint border-warning-border").len(),
        0
    );
    assert_eq!(
        palette_matches("text-red-5000 xtext-red-500 text-red-5").len(),
        0
    );
    assert_eq!(palette_matches("ring-sky-400/50").len(), 1);
}

/// The clickable-tag matcher spans lines, ignores `=>` inside the tag and stops
/// at the end of the opening tag.
#[test]
fn clickable_tag_matcher() {
    let bad = "<tr\n  class=\"x\"\n  on:click=move |_| set(1)\n>";
    assert_eq!(clickable_tags(bad).len(), 1);
    let ok = "<tr class=\"x\"><td><button on:click=move |_| f()>\"Open\"</button></td></tr>";
    assert_eq!(clickable_tags(ok).len(), 0);
    let arrow = "<h4 class=move || if a { \"b\" } else { \"c\" } on:click=move |_| x()>";
    assert_eq!(clickable_tags(arrow).len(), 1);
    assert_eq!(clickable_tags("<thead on:click=f>").len(), 0);
}

/// The invoke matchers catch the dropped-error shapes and accept handled ones.
#[test]
fn invoke_matchers() {
    assert_eq!(
        discarded_invokes("let _ = tauri_invoke_no_args::<()>(\"x\").await;").len(),
        1
    );
    assert_eq!(discarded_invokes("let _ = set_x.try_set(1);").len(), 0);

    assert_eq!(
        empty_arms("match r { Ok(v) => f(v), Err(_) => {} }", "Err(_)").len(),
        1
    );
    assert_eq!(empty_arms("match r { Err(_) => ( ), }", "Err(_)").len(), 1);
    assert_eq!(
        empty_arms("match r { Err(e) => show(e), }", "Err(_)").len(),
        0
    );

    let with_struct = "match tauri_invoke::<_, u8>(\"x\", \"r\", Req { a: 1 }).await {\n Ok(1) => a(),\n _ => {}\n}";
    assert_eq!(wildcard_after_invoke(with_struct).len(), 1);
    let wild = "match tauri_invoke_no_args::<u8>(\"x\").await {\n Ok(1) => a(),\n _ => {}\n}";
    assert_eq!(wildcard_after_invoke(wild).len(), 1);
    let other = "match key.as_str() {\n \"a\" => b(),\n _ => {}\n}";
    assert_eq!(wildcard_after_invoke(other).len(), 0);

    let dropped =
        "if let Ok(v) = tauri_invoke::<_, u8>(\"x\", \"r\", req).await { set(v); }\nnext();";
    assert_eq!(if_let_ok_invoke_without_else(dropped).len(), 1);
    let handled =
        "if let Ok(v) = tauri_invoke_no_args::<u8>(\"x\").await { set(v); } else { show(); }";
    assert_eq!(if_let_ok_invoke_without_else(handled).len(), 0);
    let unrelated = "if let Ok(v) = parse(s) { set(v); }";
    assert_eq!(if_let_ok_invoke_without_else(unrelated).len(), 0);
}

/// The raw-error matcher catches both `format!` shapes and `Some(e.to_string())`
/// but accepts `user_message()` and unrelated names.
#[test]
fn raw_error_matcher() {
    assert_eq!(raw_error_text("set(Some(e.to_string()));").len(), 1);
    assert_eq!(raw_error_text("format!(\"Failed: {}\", e)").len(), 1);
    assert_eq!(raw_error_text("format!(\"Failed: {err}\")").len(), 1);
    assert_eq!(raw_error_text("format!(\"Failed: {e:?}\")").len(), 1);
    assert_eq!(
        raw_error_text("format!(\"Failed. {}\", e.user_message())").len(),
        0
    );
    assert_eq!(raw_error_text("format!(\"{} {}\", name, extra)").len(), 0);
    assert_eq!(raw_error_text("set(Some(rule.to_string()));").len(), 0);
}

/// Rule 8 matcher: each way of naming an input passes; a bare input and an
/// `id` nobody points at fail; `data-testid` is not mistaken for `id`.
#[test]
fn input_label_matcher() {
    assert_eq!(
        unlabelled_inputs(r#"<input type="text" aria-label="Name" />"#),
        Vec::<usize>::new()
    );
    assert_eq!(
        unlabelled_inputs(r#"<label>"Name" <input type="checkbox" /></label>"#),
        Vec::<usize>::new()
    );
    assert_eq!(
        unlabelled_inputs(r#"<label for="n">"N"</label><input id="n" />"#),
        Vec::<usize>::new()
    );
    assert_eq!(
        unlabelled_inputs(r#"<label for=nid.clone()>"N"</label><input id=nid.clone() />"#),
        Vec::<usize>::new()
    );
    assert_eq!(
        unlabelled_inputs(r#"<input type="hidden" />"#),
        Vec::<usize>::new()
    );
    assert_eq!(unlabelled_inputs(r#"<input type="text" />"#), vec![0]);
    assert_eq!(unlabelled_inputs(r#"<input data-testid="x" />"#), vec![0]);
    assert_eq!(unlabelled_inputs(r#"<input id="orphan" />"#), vec![0]);
    // A closed label before the input doesn't wrap it.
    assert_eq!(
        unlabelled_inputs(r#"<label>"A"</label><input type="text" />"#).len(),
        1
    );
}

/// Rule 10 matcher: `use_context::<T>().unwrap()` is allowed (also split over
/// lines); any other unwrap or expect is reported.
#[test]
fn disallowed_panics_allows_only_use_context() {
    assert!(disallowed_panics("let a = use_context::<Foo>().unwrap();").is_empty());
    assert!(disallowed_panics("let a = use_context::<Foo>()\n    .expect(\"x\");").is_empty());
    assert_eq!(disallowed_panics("let w = window().unwrap();").len(), 1);
    assert_eq!(
        disallowed_panics("let t = ev.target().expect(\"t\");").len(),
        1
    );
    // A use_context earlier in the function does not excuse a later unwrap.
    assert_eq!(
        disallowed_panics("let a = use_context::<Foo>().unwrap(); let b = x.unwrap();").len(),
        1
    );
}

/// Rule 11 matcher: "Cloudless" as a word is reported; "CloudLess" and longer
/// identifiers are not.
#[test]
fn wrong_brand_case_finds_only_the_word() {
    assert_eq!(wrong_brand_case(r#""Unlock your Cloudless key""#).len(), 1);
    assert!(wrong_brand_case(r#""Unlock your CloudLess key""#).is_empty());
    assert!(wrong_brand_case("struct CloudlessThing;").is_empty());
}
