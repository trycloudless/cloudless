//! Lint tests for the webview capability (`capabilities/default.json`).
//!
//! The webview gets only the permissions it uses: app commands and event
//! listening (`core:default`) and the opener plugin's URL opening for links
//! with `target="_blank"`. Plugins called only from Rust (store, biometry,
//! dialog, folder picker, device plugin) need no webview permission, and
//! granting them would let any script in the webview call them directly.
//!
//! These tests fail if the permission list changes without updating them, or
//! if UI code starts calling a plugin or a `window.__TAURI__` namespace the
//! capability does not cover.

use std::path::{Path, PathBuf};

/// The capability file shipped with the app.
const DEFAULT_CAPABILITY: &str = include_str!("../capabilities/default.json");

/// The exact permissions the main window should have.
const EXPECTED_PERMISSIONS: &[&str] = &[
    "core:default",
    "opener:allow-open-url",
    "opener:allow-default-urls",
];

/// `window.__TAURI__` namespaces the UI may bind to. `core` is `invoke` (app
/// commands) and `event` is `listen`; both are in `core:default`.
const ALLOWED_TAURI_NAMESPACES: &[&str] = &["core", "event"];

/// Reads every `.rs` file under `dir`, recursively, as (path, contents).
fn rust_sources(dir: &Path) -> Vec<(PathBuf, String)> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let entries = std::fs::read_dir(&d).expect("UI source directory is readable");
        for entry in entries {
            let path = entry.expect("directory entry is readable").path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                let code = std::fs::read_to_string(&path).expect("source file is readable");
                out.push((path, code));
            }
        }
    }
    out
}

/// Source files of the two crates that run in the webview.
fn webview_sources() -> Vec<(PathBuf, String)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = rust_sources(&root.join("leptos_ui/src"));
    files.extend(rust_sources(&root.join("shared_ui/src")));
    assert!(!files.is_empty(), "no UI sources found to scan");
    files
}

/// Namespaces in `js_namespace = ["window", "__TAURI__", "<ns>"]` bindings.
fn tauri_namespaces(code: &str) -> Vec<String> {
    let marker = "\"__TAURI__\", \"";
    code.match_indices(marker)
        .filter_map(|(i, _)| {
            let rest = &code[i + marker.len()..];
            rest.find('"').map(|end| rest[..end].to_string())
        })
        .collect()
}

/// The capability grants exactly the expected permissions to the main window.
#[test]
fn default_capability_grants_only_what_the_webview_uses() {
    let cap: serde_json::Value =
        serde_json::from_str(DEFAULT_CAPABILITY).expect("capability file is valid JSON");
    let windows: Vec<&str> = cap["windows"]
        .as_array()
        .expect("windows is an array")
        .iter()
        .filter_map(|w| w.as_str())
        .collect();
    assert_eq!(windows, ["main"]);

    let permissions: Vec<&str> = cap["permissions"]
        .as_array()
        .expect("permissions is an array")
        .iter()
        .map(|p| p.as_str().expect("permissions are plain identifiers"))
        .collect();
    assert_eq!(permissions, EXPECTED_PERMISSIONS);
}

/// UI code never calls a plugin command directly (`plugin:<name>|<cmd>`).
/// Plugins are used from Rust commands, which need no webview permission.
#[test]
fn ui_code_calls_no_plugin_commands() {
    for (path, code) in webview_sources() {
        assert!(
            !code.contains("plugin:"),
            "{} calls a plugin command from the webview; add the permission to \
             capabilities/default.json and to this test, or call it from a Rust command",
            path.display()
        );
    }
}

/// UI code binds only to `window.__TAURI__.core` and `.event`.
#[test]
fn ui_code_binds_only_to_allowed_tauri_namespaces() {
    let mut seen = Vec::new();
    for (path, code) in webview_sources() {
        for ns in tauri_namespaces(&code) {
            assert!(
                ALLOWED_TAURI_NAMESPACES.contains(&ns.as_str()),
                "{} binds to window.__TAURI__.{ns}, which capabilities/default.json \
                 may not allow",
                path.display()
            );
            seen.push(ns);
        }
    }
    // The scan found the existing bindings, so it is actually looking.
    assert!(seen.iter().any(|ns| ns == "core"));
}

/// The namespace scanner reads the third element of the binding path.
#[test]
fn tauri_namespaces_reads_binding_paths() {
    let code = r#"#[wasm_bindgen(js_namespace = ["window", "__TAURI__", "core"], catch)]
                  #[wasm_bindgen(js_namespace = ["window", "__TAURI__", "dialog"])]"#;
    assert_eq!(tauri_namespaces(code), ["core", "dialog"]);
    assert!(tauri_namespaces("no bindings here").is_empty());
}
