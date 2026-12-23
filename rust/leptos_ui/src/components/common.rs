use api_types::remote_storage::{RemoteStorageType, UNSUPPORTED_STORAGE_TYPE_MESSAGE};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::fmt;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::spawn_local;

/// Typed error returned by all `tauri_invoke*` helpers.
/// Mirrors `TauriError` from the Tauri crate. On the wire it is
/// `{"code", "message", "user_facing"?, "network"?, "limit"?, "upgrade_url"?, "reason"?}`;
/// the two flags turn an `internal` code into [`TauriClientError::UserFacing`]
/// or [`TauriClientError::Network`] (UX-COPY-01), code `limit_reached`
/// becomes [`TauriClientError::LimitReached`], and `user_facing` with
/// `reason: "permission_not_granted"` becomes
/// [`TauriClientError::PermissionNotGranted`].
#[derive(Debug, Clone, Deserialize)]
#[serde(try_from = "RawTauriError")]
pub enum TauriClientError {
    NotFound {
        message: String,
    },
    Unauthorized {
        message: String,
    },
    Validation {
        message: String,
    },
    /// Unexpected failure with a technical message; never shown verbatim.
    Internal {
        message: String,
    },
    /// The request clashed with existing state, e.g. encryption is already set up or
    /// a recovery key already exists. Callers usually route the user somewhere
    /// else rather than showing a retry.
    Conflict {
        message: String,
    },
    /// A message the Tauri side wrote for the user; shown as-is.
    UserFacing {
        message: String,
    },
    /// CloudLess or the network could not be reached.
    Network {
        message: String,
    },
    /// The account's capabilities don't allow this. `message` is plan-free text
    /// from the server or core and is shown as-is; `upgrade_url` is set only when
    /// the server offered an upgrade page (never on self-hosted by default).
    LimitReached {
        limit: Option<api_types::capabilities::LimitKind>,
        message: String,
        upgrade_url: Option<String>,
    },
    /// The user signed in with the provider but left a needed permission
    /// unticked (Google Drive). Nothing was saved; `message` is curated and
    /// shown as-is, and the UI offers "Try again" instead of a red error.
    PermissionNotGranted {
        message: String,
    },
}

/// Wire value of `reason` for [`TauriClientError::PermissionNotGranted`]
/// (mirrors `PERMISSION_NOT_GRANTED_REASON` in the Tauri crate).
pub const PERMISSION_NOT_GRANTED_REASON: &str = "permission_not_granted";

/// The flat object the Tauri side sends; see [`TauriClientError`].
#[derive(Deserialize)]
struct RawTauriError {
    code: String,
    message: String,
    #[serde(default)]
    user_facing: bool,
    #[serde(default)]
    network: bool,
    #[serde(default)]
    limit: Option<api_types::capabilities::LimitKind>,
    #[serde(default)]
    upgrade_url: Option<String>,
    /// Finer reason for a `user_facing` error; unknown values are ignored so a
    /// newer Tauri build never breaks this UI.
    #[serde(default)]
    reason: Option<String>,
}

impl TryFrom<RawTauriError> for TauriClientError {
    type Error = String;

    /// Maps the wire object to a variant; unknown codes are an error so the
    /// caller falls back to `Internal` with the raw value.
    fn try_from(raw: RawTauriError) -> Result<Self, Self::Error> {
        let message = raw.message;
        // The phone bundle shows core/Tauri errors written for desktop; swap
        // their "this computer" for "this phone" once, here, for every command.
        #[cfg(feature = "mobile")]
        let message = crate::mobile::copy::for_phone(&message);
        Ok(match raw.code.as_str() {
            "not_found" => Self::NotFound { message },
            "unauthorized" => Self::Unauthorized { message },
            "validation" => Self::Validation { message },
            "conflict" => Self::Conflict { message },
            "limit_reached" => Self::LimitReached {
                limit: raw.limit,
                message,
                upgrade_url: raw.upgrade_url,
            },
            "internal"
                if raw.user_facing
                    && raw.reason.as_deref() == Some(PERMISSION_NOT_GRANTED_REASON) =>
            {
                Self::PermissionNotGranted { message }
            }
            "internal" if raw.user_facing => Self::UserFacing { message },
            "internal" if raw.network => Self::Network { message },
            "internal" => Self::Internal { message },
            other => return Err(format!("unknown error code {other}")),
        })
    }
}

/// Shown for unexpected errors that have no message written for the user (D12).
pub const GENERIC_ERROR_MESSAGE: &str =
    "Something went wrong. Try again, and if it keeps happening, contact support.";

/// Shown when CloudLess or the network can't be reached (D12).
pub const NETWORK_ERROR_MESSAGE: &str = "Can't reach CloudLess \u{2014} check your connection.";

impl fmt::Display for TauriClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let msg = match self {
            Self::NotFound { message }
            | Self::Unauthorized { message }
            | Self::Validation { message }
            | Self::Internal { message }
            | Self::Conflict { message }
            | Self::UserFacing { message }
            | Self::Network { message }
            | Self::LimitReached { message, .. }
            | Self::PermissionNotGranted { message } => message,
        };
        write!(f, "{}", msg)
    }
}

impl TauriClientError {
    /// User-facing message. Internal errors show the generic D12 text and
    /// network errors the "check your connection" text instead of raw technical
    /// details; all other variants carry a message meant for the user.
    pub fn user_message(&self) -> &str {
        match self {
            Self::Internal { .. } => GENERIC_ERROR_MESSAGE,
            Self::Network { .. } => NETWORK_ERROR_MESSAGE,
            Self::NotFound { message }
            | Self::Unauthorized { message }
            | Self::Validation { message }
            | Self::Conflict { message }
            | Self::UserFacing { message }
            | Self::LimitReached { message, .. }
            | Self::PermissionNotGranted { message } => message,
        }
    }

    /// The server's upgrade page for a limit refusal, if it offered one.
    pub fn upgrade_url(&self) -> Option<&str> {
        match self {
            Self::LimitReached { upgrade_url, .. } => upgrade_url.as_deref(),
            _ => None,
        }
    }

    /// Full sentence for an error signal or toast: what failed (`context`, e.g.
    /// "Couldn't save the storage") followed by the user message. Use this
    /// instead of `e.to_string()` so raw technical text never reaches the UI.
    /// An empty context returns the user message alone.
    pub fn ui_message(&self, context: &str) -> String {
        join_context(context, self.user_message())
    }
}

/// "Context. Detail" with exactly one full stop between them.
fn join_context(context: &str, detail: &str) -> String {
    let context = context.trim().trim_end_matches('.');
    if context.is_empty() {
        detail.to_string()
    } else {
        format!("{context}. {detail}")
    }
}

/// Shown when a submitted form can't be read (should not happen in practice;
/// replaces the `unwrap()`s the auth forms used to have, UX-AUTH-03).
pub const FORM_READ_ERROR: &str = "Couldn't read the form. Please try again.";

/// The `FormData` of the form that fired `ev`, or `None` (logged) if the
/// target isn't a form or the browser refuses to read it.
pub fn submitted_form_data(ev: &leptos::ev::SubmitEvent) -> Option<web_sys::FormData> {
    use wasm_bindgen::JsCast;
    let form = ev
        .target()
        .and_then(|t| t.dyn_into::<web_sys::HtmlFormElement>().ok());
    let Some(form) = form else {
        leptos::logging::error!("submit event target is not a form");
        return None;
    };
    match web_sys::FormData::new_with_form(&form) {
        Ok(data) => Some(data),
        Err(e) => {
            leptos::logging::error!("couldn't read form data: {:?}", e);
            None
        }
    }
}

/// Turns a rejected `invoke` into a typed error. Anything that isn't the Tauri
/// error object becomes `Internal`, so its raw text is never shown.
fn parse_tauri_error(e: JsValue) -> TauriClientError {
    serde_wasm_bindgen::from_value::<TauriClientError>(e.clone()).unwrap_or_else(|_| {
        TauriClientError::Internal {
            message: e.as_string().unwrap_or_else(|| format!("{:?}", e)),
        }
    })
}

/// Returns a masked UUID showing only the first 8 and last 5 characters.
/// Example: `"019de8d7-…-7ea91"` — safe to display in primary settings views.
pub fn masked_uuid(id: &uuid::Uuid) -> String {
    let s = id.to_string();
    let prefix = &s[..8.min(s.len())];
    let suffix = s.rsplit('-').next().unwrap_or("");
    format!("{}-\u{2026}-{}", prefix, suffix)
}

/// Copies text to clipboard using the Clipboard API.
pub fn copy_to_clipboard(text: &str) {
    if let Some(window) = web_sys::window()
        && let Ok(navigator) =
            js_sys::Reflect::get(&window, &wasm_bindgen::JsValue::from_str("navigator"))
        && let Ok(clipboard) =
            js_sys::Reflect::get(&navigator, &wasm_bindgen::JsValue::from_str("clipboard"))
    {
        let _ = js_sys::Reflect::get(&clipboard, &wasm_bindgen::JsValue::from_str("writeText"))
            .and_then(|write_fn| {
                let write_fn: js_sys::Function = wasm_bindgen::JsCast::unchecked_into(write_fn);
                write_fn.call1(&clipboard, &wasm_bindgen::JsValue::from_str(text))
            });
    }
}

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = ["window", "__TAURI__", "core"], catch)]
    async fn invoke(cmd: &str, args: JsValue) -> Result<JsValue, JsValue>;

    #[wasm_bindgen(js_namespace = ["window", "__TAURI__", "event"], catch)]
    async fn listen(event: &str, handler: &Closure<dyn FnMut(JsValue)>)
    -> Result<JsValue, JsValue>;
}

pub async fn tauri_invoke<T: Serialize, R: for<'de> Deserialize<'de>>(
    cmd: &str,
    arg_name: &str,
    args: T,
) -> Result<R, TauriClientError> {
    let obj = js_sys::Object::new();
    let value = serde_wasm_bindgen::to_value(&args).map_err(|e| TauriClientError::Internal {
        message: e.to_string(),
    })?;
    js_sys::Reflect::set(&obj, &JsValue::from_str(arg_name), &value).map_err(|e| {
        TauriClientError::Internal {
            message: format!("{:?}", e),
        }
    })?;

    match invoke(cmd, obj.into()).await {
        Ok(res) => serde_wasm_bindgen::from_value(res).map_err(|e| TauriClientError::Internal {
            message: e.to_string(),
        }),
        Err(e) => Err(parse_tauri_error(e)),
    }
}

/// Invoke a Tauri command with a pre-built serde-serializable args object.
/// The args value is serialized as the full JS object passed to invoke.
pub async fn tauri_invoke_with_args<A: Serialize, R: for<'de> Deserialize<'de>>(
    cmd: &str,
    args: &A,
) -> Result<R, TauriClientError> {
    let obj = serde_wasm_bindgen::to_value(args).map_err(|e| TauriClientError::Internal {
        message: e.to_string(),
    })?;
    match invoke(cmd, obj).await {
        Ok(res) => serde_wasm_bindgen::from_value(res).map_err(|e| TauriClientError::Internal {
            message: e.to_string(),
        }),
        Err(e) => Err(parse_tauri_error(e)),
    }
}

pub async fn tauri_invoke_no_args<R: for<'de> Deserialize<'de>>(
    cmd: &str,
) -> Result<R, TauriClientError> {
    let obj = js_sys::Object::new();
    match invoke(cmd, obj.into()).await {
        Ok(res) => serde_wasm_bindgen::from_value(res).map_err(|e| TauriClientError::Internal {
            message: e.to_string(),
        }),
        Err(e) => Err(parse_tauri_error(e)),
    }
}

/// Returns the user's local UTC offset in seconds east, obtained from JS `Date`.
fn local_utc_offset_secs() -> i32 {
    // JS getTimezoneOffset() returns minutes *west* of UTC (e.g. UTC-5 → 300).
    // chrono FixedOffset::east_opt expects seconds *east* of UTC.
    let js_offset_minutes = js_sys::Date::new_0().get_timezone_offset() as i32; // west of UTC
    -js_offset_minutes * 60 // convert to east-of-UTC seconds
}

/// The user's local offset as a `FixedOffset`, falling back to UTC if the JS
/// offset is out of range (no `unwrap`, UX-CODE-01).
fn local_offset() -> chrono::FixedOffset {
    chrono::FixedOffset::east_opt(local_utc_offset_secs())
        .unwrap_or_else(|| chrono::Offset::fix(&Utc))
}

/// Formats a `DateTime<Utc>` as a date string (`YYYY-MM-DD`) in the user's local timezone.
pub fn format_local_date(dt: &DateTime<Utc>) -> String {
    let offset = local_offset();
    dt.with_timezone(&offset).format("%Y-%m-%d").to_string()
}

/// Reads the user's 12h/24h preference from localStorage.
fn is_24h_format() -> bool {
    web_sys::window()
        .and_then(|w| w.local_storage().ok().flatten())
        .and_then(|ls| ls.get_item("date_format_24h").ok().flatten())
        .map(|v| v == "true")
        .unwrap_or(false)
}

/// Formats a `DateTime<Utc>` as a date+time string in the user's local timezone.
/// Respects the 12h/24h preference stored in localStorage.
pub fn format_local_datetime(dt: &DateTime<Utc>) -> String {
    let offset = local_offset();
    let local = dt.with_timezone(&offset);
    if is_24h_format() {
        local.format("%Y-%m-%d %H:%M").to_string()
    } else {
        local.format("%Y-%m-%d %I:%M %p").to_string()
    }
}

/// Formats a `DateTime<Utc>` as a date+time+seconds string in the user's local timezone.
/// Respects the 12h/24h preference stored in localStorage.
pub fn format_local_datetime_sec(dt: &DateTime<Utc>) -> String {
    let offset = local_offset();
    let local = dt.with_timezone(&offset);
    if is_24h_format() {
        local.format("%Y-%m-%d %H:%M:%S").to_string()
    } else {
        local.format("%Y-%m-%d %I:%M:%S %p").to_string()
    }
}

/// Compact date and time for narrow table cells, e.g. "Dec 04, 13:30" or
/// "Dec 04, 01:30 PM" (UX-LAYOUT-01). Pure so it can be unit-tested; the full
/// date belongs in the cell's `title`.
pub fn compact_datetime_label(local: &DateTime<chrono::FixedOffset>, use_24h: bool) -> String {
    if use_24h {
        local.format("%b %d, %H:%M").to_string()
    } else {
        local.format("%b %d, %I:%M %p").to_string()
    }
}

/// Formats a `DateTime<Utc>` with [`compact_datetime_label`] in the user's local
/// timezone and 12h/24h preference. Used in report tables, where the full
/// `format_local_datetime` string does not fit the column.
pub fn format_local_datetime_compact(dt: &DateTime<Utc>) -> String {
    compact_datetime_label(&dt.with_timezone(&local_offset()), is_24h_format())
}

/// The current time as a signal that ticks every `period`, for text such as
/// "Finished 12 minutes ago" and results that go away after a while
/// (UX-RUN-1 #8). The interval is cleared when the calling component unmounts.
/// If the browser refuses the interval the signal keeps its first value and the
/// failure is logged (the text then only refreshes on the next render).
pub fn use_ticking_now(period: std::time::Duration) -> leptos::prelude::ReadSignal<DateTime<Utc>> {
    use leptos::prelude::*;
    let (now, set_now) = signal(Utc::now());
    match set_interval_with_handle(
        move || {
            let _ = set_now.try_set(Utc::now());
        },
        period,
    ) {
        Ok(handle) => on_cleanup(move || handle.clear()),
        Err(e) => leptos::logging::error!("couldn't start the clock for relative times: {e:?}"),
    }
    now
}

/// Returns a human-readable relative time string, e.g. "just now", "5 minutes ago", "2 hours ago", "yesterday".
/// Older than a week: the local date and time.
pub fn format_relative_time(dt: &DateTime<Utc>) -> String {
    relative_time_label(dt, Utc::now()).unwrap_or_else(|| format_local_datetime(dt))
}

/// The relative part of [`format_relative_time`], measured from `now`: "just
/// now", "5 minutes ago", "2 hours ago", "yesterday" or "3 days ago". `None`
/// when `dt` is a week or more before `now` (the caller shows the date then).
/// A time in the future (clock skew) counts as "just now". Pure, so it is unit
/// tested without a browser.
pub fn relative_time_label(dt: &DateTime<Utc>, now: DateTime<Utc>) -> Option<String> {
    let duration = now.signed_duration_since(*dt);
    let secs = duration.num_seconds();

    let label = if secs < 60 {
        "just now".to_string()
    } else if secs < 3600 {
        let mins = duration.num_minutes();
        if mins == 1 {
            "1 minute ago".to_string()
        } else {
            format!("{} minutes ago", mins)
        }
    } else if secs < 86400 {
        let hours = duration.num_hours();
        if hours == 1 {
            "1 hour ago".to_string()
        } else {
            format!("{} hours ago", hours)
        }
    } else if secs < 172800 {
        "yesterday".to_string()
    } else if secs < 604800 {
        format!("{} days ago", duration.num_days())
    } else {
        return None;
    };
    Some(label)
}

/// Subscribe to a Tauri event and call `callback` with each decoded payload.
///
/// Failures are logged to the browser console with `console.error` (UX-FAIL-01):
/// a failed `listen` means progress events will never arrive, and a payload
/// that doesn't decode means the UI and backend disagree on the event shape.
/// Both used to be dropped silently, leaving progress bars frozen.
pub fn tauri_listen_event<R, F>(event_name: &'static str, callback: F)
where
    R: for<'de> Deserialize<'de> + 'static,
    F: Fn(R) + 'static,
{
    spawn_local(async move {
        let cb = Closure::new(move |val: JsValue| {
            let payload = match js_sys::Reflect::get(&val, &JsValue::from_str("payload")) {
                Ok(payload) => payload,
                Err(e) => {
                    web_sys::console::error_2(
                        &JsValue::from_str(&format!("Event {event_name}: no payload")),
                        &e,
                    );
                    return;
                }
            };
            match serde_wasm_bindgen::from_value::<R>(payload) {
                Ok(data) => callback(data),
                Err(e) => web_sys::console::error_1(&JsValue::from_str(&format!(
                    "Event {event_name}: couldn't decode payload: {e}"
                ))),
            }
        });
        if let Err(e) = listen(event_name, &cb).await {
            web_sys::console::error_2(
                &JsValue::from_str(&format!("Couldn't listen to event {event_name}")),
                &e,
            );
        }
        cb.forget();
    });
}

// ── Shared UI Helpers ──────────────────────────────────────────────

/// Reads `checked` from the checkbox that fired `ev`. Returns `None` (and logs)
/// if the event has no input target, so the handler leaves its state alone
/// instead of panicking the WASM app (UX-CODE-01).
pub fn event_checked(ev: &web_sys::Event) -> Option<bool> {
    let checked = ev
        .target()
        .and_then(|t| t.dyn_into::<web_sys::HtmlInputElement>().ok())
        .map(|input| input.checked());
    if checked.is_none() {
        leptos::logging::error!("change event without a checkbox target");
    }
    checked
}

/// Formats byte count into human-readable string (delegates to shared_ui).
pub fn format_bytes(bytes: u64) -> String {
    shared_ui::utils::format_bytes(bytes)
}

/// Whether `platform` (the value `get_platform` returns) is a phone: Android or
/// iOS. The unlock and device steps branch on this, so it lives here once.
pub(crate) fn is_mobile_platform(platform: &str) -> bool {
    platform == "android" || platform == "ios"
}

/// Reads a value from localStorage, returning `None` if absent or unavailable.
pub fn read_local_storage(key: &str) -> Option<String> {
    web_sys::window()
        .and_then(|w| w.local_storage().ok().flatten())
        .and_then(|ls| ls.get_item(key).ok().flatten())
}

/// Writes a value to localStorage. Silently no-ops if localStorage is unavailable.
pub fn write_local_storage(key: &str, value: &str) {
    if let Some(ls) = web_sys::window().and_then(|w| w.local_storage().ok().flatten()) {
        let _ = ls.set_item(key, value);
    }
}

/// Triggers a download of `content` as a `.txt` file named `filename` in the WebView.
pub fn download_text_file(filename: &str, content: &str) {
    use wasm_bindgen::JsCast;
    let Some(window) = web_sys::window() else {
        return;
    };
    let Some(document) = window.document() else {
        return;
    };
    let parts = js_sys::Array::new();
    parts.push(&js_sys::JsString::from(content));
    let Ok(blob) = web_sys::Blob::new_with_str_sequence(&parts) else {
        return;
    };
    let Ok(url) = web_sys::Url::create_object_url_with_blob(&blob) else {
        return;
    };
    let Ok(el) = document.create_element("a") else {
        return;
    };
    let Ok(a) = el.dyn_into::<web_sys::HtmlAnchorElement>() else {
        return;
    };
    a.set_href(&url);
    a.set_download(filename);
    a.click();
    let _ = web_sys::Url::revoke_object_url(&url);
}

/// Returns the filename (last path segment) from an absolute or relative path.
pub fn file_basename(path: &str) -> String {
    path.replace('\\', "/")
        .rsplit('/')
        .next()
        .map(|s| s.to_string())
        .unwrap_or_else(|| path.to_string())
}

/// Abbreviates a filesystem path by replacing `/Users/<name>/…` or `/home/<name>/…` with `~/…`.
/// Falls back to showing the last 2 path components for unrecognised root prefixes.
pub fn abbrev_home_path(path: &str) -> String {
    let normalized = path.replace('\\', "/");
    for prefix in &["/Users/", "/home/"] {
        if let Some(rest) = normalized.strip_prefix(prefix) {
            return if let Some(slash) = rest.find('/') {
                format!("~/{}", &rest[slash + 1..])
            } else {
                "~/".to_string()
            };
        }
    }
    short_path(&normalized)
}

/// Shortens a path to show at most the last 2 components (for mobile display).
pub fn short_path(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    let parts: Vec<&str> = trimmed.rsplit('/').take(2).collect();
    match parts.len() {
        0 => path.to_string(),
        1 => parts[0].to_string(),
        _ => format!(".../{}/{}", parts[1], parts[0]),
    }
}

/// Returns an inline SVG icon for the given remote storage type. A type this
/// version doesn't know gets a neutral question-mark icon.
pub fn storage_type_icon(storage_type: &RemoteStorageType) -> &'static str {
    match storage_type {
        RemoteStorageType::Aws => {
            r#"<svg class="w-5 h-5 text-primary" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><ellipse cx="12" cy="5" rx="9" ry="3"/><path d="M3 5v14c0 1.66 4.03 3 9 3s9-1.34 9-3V5"/><path d="M3 12c0 1.66 4.03 3 9 3s9-1.34 9-3"/></svg>"#
        }
        RemoteStorageType::GoogleDrive => {
            r#"<svg class="w-5 h-5 text-primary" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 2L2 19.5h7.5L12 14l2.5 5.5H22L12 2z"/><path d="M2 19.5h20"/><path d="M7.5 12L12 2l4.5 10"/></svg>"#
        }
        RemoteStorageType::OneDrive => {
            r#"<svg class="w-5 h-5 text-primary" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M7 18.5h9.5a4.5 4.5 0 10-1.08-8.87A6 6 0 004 11.5a3.5 3.5 0 003 7z"/><path d="M8.5 13.5h7"/><path d="M12 10v7"/></svg>"#
        }
        RemoteStorageType::Dropbox => {
            r#"<svg class="w-5 h-5 text-primary" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M21 8l-9-5-9 5v8l9 5 9-5z"/><path d="M3 8l9 5 9-5"/><path d="M12 13v8"/></svg>"#
        }
        RemoteStorageType::LocalFilesystem => {
            r#"<svg class="w-5 h-5 text-primary" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M22 12H2"/><path d="M5.45 5.11L2 12v6a2 2 0 002 2h16a2 2 0 002-2v-6l-3.45-6.89A2 2 0 0016.76 4H7.24a2 2 0 00-1.79 1.11z"/><line x1="6" y1="16" x2="6.01" y2="16"/><line x1="10" y1="16" x2="10.01" y2="16"/></svg>"#
        }
        RemoteStorageType::Sftp => {
            r#"<svg class="w-5 h-5 text-primary" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="4" width="18" height="14" rx="2"/><path d="M7 20h10"/><path d="M12 18v2"/><path d="M7 8h.01"/><path d="M10 8h.01"/><path d="M13 8h4"/><path d="M7 12h10"/></svg>"#
        }
        RemoteStorageType::Unknown(_) => {
            r#"<svg class="w-5 h-5 text-text-secondary" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="10"/><path d="M9.09 9a3 3 0 015.83 1c0 2-3 3-3 3"/><line x1="12" y1="17" x2="12.01" y2="17"/></svg>"#
        }
    }
}

/// Text for a storage in a list or picker: "Name (Type)". A storage of a type
/// this version doesn't know says it needs a newer version instead of a type.
pub fn storage_option_label(name: &str, storage_type: &RemoteStorageType) -> String {
    if storage_type.is_supported() {
        format!("{name} ({storage_type})")
    } else {
        format!("{name} ({storage_type}, needs a newer version)")
    }
}

/// The note shown next to a storage (or a folder on it) whose type this
/// version doesn't know; `None` for supported types.
pub fn unsupported_storage_note(storage_type: &RemoteStorageType) -> Option<&'static str> {
    (!storage_type.is_supported()).then_some(UNSUPPORTED_STORAGE_TYPE_MESSAGE)
}

/// Returns an inline SVG icon for a file based on its extension.
pub fn file_type_icon(filename: &str) -> &'static str {
    let ext = filename
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "pdf" => {
            r#"<svg class="w-4 h-4 text-error flex-shrink-0" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M14 2H6a2 2 0 00-2 2v16a2 2 0 002 2h12a2 2 0 002-2V8z"/><polyline points="14 2 14 8 20 8"/><line x1="16" y1="13" x2="8" y2="13"/><line x1="16" y1="17" x2="8" y2="17"/><polyline points="10 9 9 9 8 9"/></svg>"#
        }
        "jpg" | "jpeg" | "png" | "gif" | "svg" | "webp" | "bmp" | "ico" | "heic" => {
            r#"<svg class="w-4 h-4 text-info flex-shrink-0" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="3" width="18" height="18" rx="2" ry="2"/><circle cx="8.5" cy="8.5" r="1.5"/><polyline points="21 15 16 10 5 21"/></svg>"#
        }
        "mp4" | "mov" | "avi" | "mkv" | "webm" => {
            r#"<svg class="w-4 h-4 text-accent flex-shrink-0" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="2" y="2" width="20" height="20" rx="2.18" ry="2.18"/><line x1="7" y1="2" x2="7" y2="22"/><line x1="17" y1="2" x2="17" y2="22"/><line x1="2" y1="12" x2="22" y2="12"/><line x1="2" y1="7" x2="7" y2="7"/><line x1="2" y1="17" x2="7" y2="17"/><line x1="17" y1="7" x2="22" y2="7"/><line x1="17" y1="17" x2="22" y2="17"/></svg>"#
        }
        "mp3" | "wav" | "flac" | "aac" | "ogg" => {
            r#"<svg class="w-4 h-4 text-primary-light flex-shrink-0" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M9 18V5l12-2v13"/><circle cx="6" cy="18" r="3"/><circle cx="18" cy="16" r="3"/></svg>"#
        }
        "zip" | "tar" | "gz" | "rar" | "7z" | "bz2" | "xz" => {
            r#"<svg class="w-4 h-4 text-warning flex-shrink-0" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M21 16V8a2 2 0 00-1-1.73l-7-4a2 2 0 00-2 0l-7 4A2 2 0 003 8v8a2 2 0 001 1.73l7 4a2 2 0 002 0l7-4A2 2 0 0021 16z"/><polyline points="3.27 6.96 12 12.01 20.73 6.96"/><line x1="12" y1="22.08" x2="12" y2="12"/></svg>"#
        }
        "rs" | "js" | "ts" | "tsx" | "jsx" | "py" | "go" | "java" | "c" | "cpp" | "h" | "hpp"
        | "html" | "css" | "scss" | "sh" | "rb" | "swift" | "kt" => {
            r#"<svg class="w-4 h-4 text-success flex-shrink-0" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><polyline points="16 18 22 12 16 6"/><polyline points="8 6 2 12 8 18"/></svg>"#
        }
        "json" | "yaml" | "yml" | "toml" | "xml" | "csv" | "ini" | "env" => {
            r#"<svg class="w-4 h-4 text-info flex-shrink-0" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M14 2H6a2 2 0 00-2 2v16a2 2 0 002 2h12a2 2 0 002-2V8z"/><polyline points="14 2 14 8 20 8"/><circle cx="10" cy="13" r="2"/><path d="M20 17l-2-2"/></svg>"#
        }
        "doc" | "docx" | "txt" | "rtf" | "md" | "odt" => {
            r#"<svg class="w-4 h-4 text-primary flex-shrink-0" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M14 2H6a2 2 0 00-2 2v16a2 2 0 002 2h12a2 2 0 002-2V8z"/><polyline points="14 2 14 8 20 8"/><line x1="16" y1="13" x2="8" y2="13"/><line x1="16" y1="17" x2="8" y2="17"/><line x1="10" y1="9" x2="8" y2="9"/></svg>"#
        }
        "xls" | "xlsx" | "ods" => {
            r#"<svg class="w-4 h-4 text-success flex-shrink-0" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M14 2H6a2 2 0 00-2 2v16a2 2 0 002 2h12a2 2 0 002-2V8z"/><polyline points="14 2 14 8 20 8"/><rect x="8" y="12" width="8" height="6"/><line x1="12" y1="12" x2="12" y2="18"/><line x1="8" y1="15" x2="16" y2="15"/></svg>"#
        }
        "ppt" | "pptx" | "odp" => {
            r#"<svg class="w-4 h-4 text-warning flex-shrink-0" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M14 2H6a2 2 0 00-2 2v16a2 2 0 002 2h12a2 2 0 002-2V8z"/><polyline points="14 2 14 8 20 8"/><rect x="8" y="12" width="8" height="6" rx="1"/></svg>"#
        }
        _ => {
            r#"<svg class="w-4 h-4 text-text-secondary flex-shrink-0" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M14 2H6a2 2 0 00-2 2v16a2 2 0 002 2h12a2 2 0 002-2V8z"/><polyline points="14 2 14 8 20 8"/></svg>"#
        }
    }
}

/// On the phone, scroll the panel behind `node_ref` into the visible band each
/// time it appears (see `crate::mobile::reveal`). Shared desktop forms that the
/// phone reuses (SFTP storage, recovery key confirm) call this for inline
/// confirmations and errors that open below the form, where the phone's tab
/// bar or keyboard can cover them.
///
/// The desktop build has no tab bar and its own window scrolling, so there it
/// does nothing.
pub fn reveal_on_phone(node_ref: leptos::prelude::NodeRef<leptos::html::Div>) {
    #[cfg(feature = "mobile")]
    crate::mobile::reveal::reveal_when_shown(node_ref);
    #[cfg(not(feature = "mobile"))]
    let _ = node_ref;
}

#[cfg(test)]
mod storage_type_tests {
    use super::*;

    fn future() -> RemoteStorageType {
        RemoteStorageType::Unknown("FutureCloud".to_string())
    }

    /// A storage type added in a later version gets the neutral icon (not
    /// another provider's), and never panics.
    #[test]
    fn unknown_storage_type_has_neutral_icon() {
        let icon = storage_type_icon(&future());
        assert!(icon.contains("<svg"));
        assert!(icon.contains("text-text-secondary"));
        assert_ne!(icon, storage_type_icon(&RemoteStorageType::Dropbox));
    }

    /// Known types keep "Name (Type)"; unknown ones say a newer version is
    /// needed and never show the raw server string.
    #[test]
    fn option_label_marks_unknown_types() {
        assert_eq!(
            storage_option_label("Work", &RemoteStorageType::Aws),
            "Work (AWS S3)"
        );
        let label = storage_option_label("Later", &future());
        assert_eq!(label, "Later (Unsupported storage, needs a newer version)");
        assert!(!label.contains("FutureCloud"));
    }

    /// Only unknown types get the "needs a newer version" note.
    #[test]
    fn unsupported_note_only_for_unknown_types() {
        assert_eq!(unsupported_storage_note(&RemoteStorageType::Sftp), None);
        assert_eq!(
            unsupported_storage_note(&future()),
            Some("This storage type needs a newer version of CloudLess.")
        );
    }
}

#[cfg(test)]
mod compact_datetime_tests {
    use super::*;
    use chrono::TimeZone;

    /// UX-LAYOUT-01: the table date is short enough for the 132 px "Started"
    /// column in both clock styles, and keeps month, day, hour and minute.
    #[test]
    fn compact_label_is_short_in_both_clock_styles() {
        let offset = chrono::FixedOffset::east_opt(0).unwrap();
        let dt = offset.with_ymd_and_hms(2026, 12, 4, 13, 30, 0).unwrap();
        assert_eq!(compact_datetime_label(&dt, true), "Dec 04, 13:30");
        assert_eq!(compact_datetime_label(&dt, false), "Dec 04, 01:30 PM");
        // The old full format was "2026-12-04 01:30 PM" (19 chars) and overflowed.
        assert!(compact_datetime_label(&dt, false).chars().count() <= 16);
    }

    /// The relative label at each boundary: under a minute is "just now", then
    /// minutes, hours, "yesterday", days, and nothing (show the date) from a
    /// week on. Singulars are "1 minute" / "1 hour", and a time in the future
    /// (clock skew) reads "just now" rather than a negative age.
    #[test]
    fn relative_time_label_boundaries() {
        let now = Utc.with_ymd_and_hms(2026, 12, 14, 12, 0, 0).unwrap();
        let ago = |secs: i64| relative_time_label(&(now - chrono::Duration::seconds(secs)), now);
        assert_eq!(ago(0).as_deref(), Some("just now"));
        assert_eq!(ago(59).as_deref(), Some("just now"));
        assert_eq!(ago(-300).as_deref(), Some("just now"));
        assert_eq!(ago(60).as_deref(), Some("1 minute ago"));
        assert_eq!(ago(5 * 60).as_deref(), Some("5 minutes ago"));
        assert_eq!(ago(3600).as_deref(), Some("1 hour ago"));
        assert_eq!(ago(3 * 3600).as_deref(), Some("3 hours ago"));
        assert_eq!(ago(86400).as_deref(), Some("yesterday"));
        assert_eq!(ago(3 * 86400).as_deref(), Some("3 days ago"));
        assert_eq!(ago(7 * 86400), None);
    }
}

#[cfg(test)]
mod tauri_client_error_tests {
    use super::*;
    use serde::Deserialize;
    use serde::de::value::{Error as ValueError, MapDeserializer};

    /// Deserialize an error the same way `parse_tauri_error` does, from the
    /// `{code, message}` object the Tauri side sends.
    fn parse(code: &str, message: &str) -> Result<TauriClientError, ValueError> {
        let pairs = vec![("code", code), ("message", message)];
        TauriClientError::deserialize(MapDeserializer::new(pairs.into_iter()))
    }

    /// `{"code":"conflict"}` must become the Conflict variant. Before it existed,
    /// conflicts fell back to Internal and showed "check your connection".
    #[test]
    fn conflict_code_parses_to_conflict_variant() {
        let err = parse("conflict", "x");
        assert!(matches!(err, Ok(TauriClientError::Conflict { ref message }) if message == "x"));
    }

    /// A conflict's message is meant for the user, so it is shown as-is.
    #[test]
    fn conflict_user_message_is_the_server_message() {
        let err = TauriClientError::Conflict {
            message: "Encryption is already set up for this account".to_string(),
        };
        assert_eq!(
            err.user_message(),
            "Encryption is already set up for this account"
        );
        assert_eq!(
            err.to_string(),
            "Encryption is already set up for this account"
        );
    }

    /// Map a wire object with the optional flags through the same `TryFrom` serde
    /// uses (`parse` above covers the path where the flags are absent).
    fn parse_flags(code: &str, user_facing: bool, network: bool) -> TauriClientError {
        TauriClientError::try_from(RawTauriError {
            code: code.to_string(),
            message: "m".to_string(),
            user_facing,
            network,
            limit: None,
            upgrade_url: None,
            reason: None,
        })
        .expect("known code")
    }

    /// Map a `user_facing` wire object with a `reason` through the same
    /// `TryFrom` serde uses.
    fn parse_reason(reason: Option<&str>) -> TauriClientError {
        TauriClientError::try_from(RawTauriError {
            code: "internal".to_string(),
            message: "Tick the box.".to_string(),
            user_facing: true,
            network: false,
            limit: None,
            upgrade_url: None,
            reason: reason.map(str::to_string),
        })
        .expect("known code")
    }

    /// `reason: "permission_not_granted"` becomes its own variant, still shown
    /// with the curated message as-is (never the generic text).
    #[test]
    fn permission_not_granted_reason_parses() {
        let e = parse_reason(Some(PERMISSION_NOT_GRANTED_REASON));
        assert!(matches!(e, TauriClientError::PermissionNotGranted { .. }));
        assert_eq!(e.user_message(), "Tick the box.");
        assert_eq!(e.to_string(), "Tick the box.");
    }

    /// An unknown reason (from a newer Tauri build) or none at all stays a plain
    /// user-facing message, so nothing breaks.
    #[test]
    fn unknown_or_missing_reason_stays_user_facing() {
        assert!(matches!(
            parse_reason(Some("something_new")),
            TauriClientError::UserFacing { .. }
        ));
        assert!(matches!(
            parse_reason(None),
            TauriClientError::UserFacing { .. }
        ));
    }

    /// The reason only counts with `user_facing`: a bare internal error with a
    /// reason still hides its text behind the generic message.
    #[test]
    fn reason_without_user_facing_is_internal() {
        let e = TauriClientError::try_from(RawTauriError {
            code: "internal".to_string(),
            message: "raw".to_string(),
            user_facing: false,
            network: false,
            limit: None,
            upgrade_url: None,
            reason: Some(PERMISSION_NOT_GRANTED_REASON.to_string()),
        })
        .expect("known code");
        assert!(matches!(e, TauriClientError::Internal { .. }));
    }

    /// `limit_reached` keeps the server's message (shown as-is), the limit kind
    /// and the upgrade URL, so the UI can offer the server's page and nothing else.
    #[test]
    fn limit_reached_parses_with_message_and_url() {
        let e = TauriClientError::try_from(RawTauriError {
            code: "limit_reached".to_string(),
            message: "Your plan includes up to 1 computer.".to_string(),
            user_facing: false,
            network: false,
            limit: Some(api_types::capabilities::LimitKind::MaxDevices),
            upgrade_url: Some("https://example.com/up".to_string()),
            reason: None,
        })
        .expect("known code");
        assert!(matches!(
            e,
            TauriClientError::LimitReached {
                limit: Some(api_types::capabilities::LimitKind::MaxDevices),
                ..
            }
        ));
        assert_eq!(e.user_message(), "Your plan includes up to 1 computer.");
        assert_eq!(e.upgrade_url(), Some("https://example.com/up"));
    }

    /// Without `limit`/`upgrade_url` keys (self-hosted) it still parses, and
    /// no upgrade link is offered.
    #[test]
    fn limit_reached_without_url_offers_no_link() {
        let e = parse("limit_reached", "Not included in your plan.").expect("parses");
        assert_eq!(e.user_message(), "Not included in your plan.");
        assert_eq!(e.upgrade_url(), None);
        // Other variants never carry an upgrade link.
        assert_eq!(parse("conflict", "x").expect("parses").upgrade_url(), None);
    }

    /// `internal` + `user_facing` is a curated message and is shown as-is.
    #[test]
    fn user_facing_flag_shows_message() {
        let e = parse_flags("internal", true, false);
        assert!(matches!(e, TauriClientError::UserFacing { .. }));
        assert_eq!(e.user_message(), "m");
    }

    /// Walkthrough bug: a Tauri error written for desktop ("... on this computer
    /// ...") reached the phone screen as-is. The phone bundle decodes it with
    /// "this phone"; the desktop bundle keeps the text byte for byte.
    #[test]
    fn this_computer_becomes_this_phone_only_in_the_phone_bundle() {
        let desktop = "CloudLess couldn't prepare this account's list of backed-up files on this computer, so backups can't run yet.";
        let e = parse("validation", desktop).expect("validation parses");
        if cfg!(feature = "mobile") {
            assert_eq!(
                e.user_message(),
                "CloudLess couldn't prepare this account's list of backed-up files on this phone, so backups can't run yet."
            );
        } else {
            assert_eq!(e.user_message(), desktop);
        }
    }

    /// `internal` + `network` says "check your connection", never the raw text.
    #[test]
    fn network_flag_shows_connection_text() {
        let e = parse_flags("internal", false, true);
        assert!(matches!(e, TauriClientError::Network { .. }));
        assert_eq!(e.user_message(), NETWORK_ERROR_MESSAGE);
    }

    /// Plain `internal` hides the technical text behind the generic D12 message
    /// (it used to blame the connection for every internal error).
    #[test]
    fn plain_internal_is_generic() {
        let e = parse_flags("internal", false, false);
        assert_eq!(e.user_message(), GENERIC_ERROR_MESSAGE);
        assert!(!e.user_message().contains("connection"));
    }

    /// Unknown codes are rejected so `parse_tauri_error` falls back to Internal.
    #[test]
    fn unknown_code_is_rejected() {
        assert!(parse("teapot", "x").is_err());
    }

    /// `ui_message` puts the context first, with one full stop, and never the
    /// raw text of an Internal error.
    #[test]
    fn ui_message_joins_context_and_detail() {
        let internal = TauriClientError::Internal {
            message: "sqlx::Error RowNotFound".into(),
        };
        assert_eq!(
            internal.ui_message("Couldn't save the storage"),
            format!("Couldn't save the storage. {GENERIC_ERROR_MESSAGE}")
        );
        let validation = TauriClientError::Validation {
            message: "Name is too long".into(),
        };
        assert_eq!(
            validation.ui_message("Couldn't rename the folder."),
            "Couldn't rename the folder. Name is too long"
        );
        assert_eq!(validation.ui_message(""), "Name is too long");
    }

    /// The existing codes still parse (guards the shared serde tag layout).
    #[test]
    fn existing_codes_still_parse() {
        assert!(matches!(
            parse("validation", "v"),
            Ok(TauriClientError::Validation { .. })
        ));
        assert!(matches!(
            parse("not_found", "n"),
            Ok(TauriClientError::NotFound { .. })
        ));
    }
}

#[cfg(test)]
mod platform_tests {
    use super::is_mobile_platform;

    /// Only the two phone platforms count as mobile. Desktop names, an empty
    /// string (platform not loaded yet) and other casing must not, so a desktop
    /// never takes the phone device path by accident.
    #[test]
    fn only_android_and_ios_are_mobile() {
        assert!(is_mobile_platform("android"));
        assert!(is_mobile_platform("ios"));
        for other in ["macos", "windows", "linux", "", "Android", "IOS"] {
            assert!(!is_mobile_platform(other), "{other} must not be mobile");
        }
    }
}
