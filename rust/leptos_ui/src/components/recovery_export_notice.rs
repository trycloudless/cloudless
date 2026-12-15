//! The one-time "Recovery without CloudLess" notice for accounts that existed
//! before the feature: a dismissible banner on the main screens, never a
//! blocking dialog.
//!
//! Whether to show it is decided once per account and app session and kept in
//! [`RecoveryNoticeCache`] (provided by `App`), so moving between screens does
//! not ask the desktop app again. The "seen" flag itself is stored per account
//! on this computer by the desktop app (`get_recovery_notice_seen` /
//! `mark_recovery_notice_seen`); the setup wizard marks new accounts as seen.

use std::collections::{HashMap, HashSet};

use api_types::recovery_export::RecoveryExportStatusResponse;
use leptos::prelude::*;
use serde::Serialize;
use shared_ui::display::ErrorAlert;
use uuid::Uuid;
use wasm_bindgen_futures::spawn_local;

use crate::components::common::{tauri_invoke_no_args, tauri_invoke_with_args};
use crate::components::recovery_export_copy::{
    FEATURE_TITLE, WHAT_IS_WRITTEN, WHAT_IT_REVEALS, WHEN_IT_STARTS, WHERE_TO_SEE_STATUS,
    WHY_IT_IS_WRITTEN, should_show_notice,
};
use crate::components::recovery_export_widgets::RecoveryGuideModal;
use crate::state::{IsUnlockedSignal, SessionSignal, show_error_toast};

/// How the notice was answered, as sent to `mark_recovery_notice_seen`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeSeenVia {
    /// The setup wizard showed the explanation (new account).
    Setup,
    /// The notice was answered or dismissed.
    Notice,
}

impl NoticeSeenVia {
    /// The value the desktop app's `NoticeSeenVia` (snake_case serde) accepts.
    pub fn wire_name(self) -> &'static str {
        match self {
            NoticeSeenVia::Setup => "setup",
            NoticeSeenVia::Notice => "notice",
        }
    }
}

/// Arguments of `mark_recovery_notice_seen`.
#[derive(Serialize)]
struct MarkSeenArgs {
    via: &'static str,
}

/// Arguments of `set_recovery_export_enabled`.
#[derive(Serialize)]
struct SetEnabledArgs {
    enabled: bool,
}

/// Marks the notice as seen for the signed-in account. Errors are returned so
/// callers can tell the user; the setup wizard logs them.
pub async fn mark_notice_seen(via: NoticeSeenVia) -> Result<(), String> {
    tauri_invoke_with_args::<_, ()>(
        "mark_recovery_notice_seen",
        &MarkSeenArgs {
            via: via.wire_name(),
        },
    )
    .await
    .map_err(|e| e.user_message().to_string())
}

/// Per-account decisions for this app session: `decided[user] = show?`, and
/// the accounts with a check in flight. Provided once by `App`.
#[derive(Clone, Copy)]
pub struct RecoveryNoticeCache {
    decided: RwSignal<HashMap<Uuid, bool>>,
    checking: RwSignal<HashSet<Uuid>>,
}

impl RecoveryNoticeCache {
    /// An empty cache (nothing checked yet).
    pub fn new() -> Self {
        Self {
            decided: RwSignal::new(HashMap::new()),
            checking: RwSignal::new(HashSet::new()),
        }
    }
}

impl Default for RecoveryNoticeCache {
    fn default() -> Self {
        Self::new()
    }
}

/// Asks the desktop app whether `user` should see the notice. `None` when the
/// answer is unknown (an error): the notice is then not shown this time.
async fn decide(user: Uuid) -> Option<bool> {
    let seen = match tauri_invoke_no_args::<bool>("get_recovery_notice_seen").await {
        Ok(seen) => seen,
        Err(e) => {
            leptos::logging::warn!("get_recovery_notice_seen failed: {}", e.user_message());
            return None;
        }
    };
    if seen {
        return Some(false);
    }
    match tauri_invoke_no_args::<RecoveryExportStatusResponse>("get_recovery_export_status").await {
        Ok(status) => Some(should_show_notice(true, Some(seen), Some(&status))),
        Err(e) => {
            leptos::logging::warn!(
                "get_recovery_export_status failed for notice of {user}: {}",
                e.user_message()
            );
            None
        }
    }
}

/// The notice banner. Renders nothing unless the signed-in, unlocked account
/// has not seen it and the setting is supported and on.
#[component]
pub fn RecoveryNotice() -> impl IntoView {
    let (Some(cache), Some((session, _)), Some(is_unlocked)) = (
        use_context::<RecoveryNoticeCache>(),
        use_context::<SessionSignal>(),
        use_context::<IsUnlockedSignal>(),
    ) else {
        leptos::logging::error!("RecoveryNotice rendered without its contexts");
        return ().into_any();
    };

    // The account the notice could be for: signed in and unlocked.
    let user = Memo::new(move |_| {
        if is_unlocked.get() {
            session.get().user_id
        } else {
            None
        }
    });

    // Check once per account per app session.
    Effect::new(move |_| {
        let Some(uid) = user.get() else { return };
        let known = cache.decided.with_untracked(|d| d.contains_key(&uid))
            || cache.checking.with_untracked(|c| c.contains(&uid));
        if known {
            return;
        }
        cache.checking.update(|c| {
            c.insert(uid);
        });
        spawn_local(async move {
            let answer = decide(uid).await;
            let _ = cache.checking.try_update(|c| {
                c.remove(&uid);
            });
            // Drop the answer if the account changed meanwhile: the commands
            // answer for whoever is signed in now.
            let still_same = user.try_get_untracked().flatten() == Some(uid);
            if let (Some(show), true) = (answer, still_same) {
                let _ = cache.decided.try_update(|d| {
                    d.insert(uid, show);
                });
            }
        });
    });

    let busy = RwSignal::new(false);
    let error = RwSignal::new(Option::<String>::None);
    let guide_open = RwSignal::new(false);

    // Hide for this account; the flag is saved by the caller first.
    let hide = move |uid: Uuid| {
        cache.decided.update(|d| {
            d.insert(uid, false);
        });
    };

    // "Keep on" and the close button: save "seen" and hide. A failed save
    // still hides it for this session and says it may come back.
    let keep_on = move || {
        let Some(uid) = user.get_untracked() else {
            return;
        };
        hide(uid);
        spawn_local(async move {
            if let Err(message) = mark_notice_seen(NoticeSeenVia::Notice).await {
                show_error_toast(format!(
                    "Couldn't save that you've seen the recovery notice, so it may show again. {message}"
                ));
            }
        });
    };

    // "Turn off": save the setting, then "seen". On error the notice stays
    // with the error, and nothing is marked.
    let turn_off = move || {
        let Some(uid) = user.get_untracked() else {
            return;
        };
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            let res = tauri_invoke_with_args::<_, ()>(
                "set_recovery_export_enabled",
                &SetEnabledArgs { enabled: false },
            )
            .await;
            match res {
                Ok(()) => {
                    hide(uid);
                    if let Err(message) = mark_notice_seen(NoticeSeenVia::Notice).await {
                        show_error_toast(format!(
                            "Recovery without CloudLess is off, but the notice may show again. {message}"
                        ));
                    }
                }
                Err(e) => {
                    let _ =
                        error.try_set(Some(format!("Couldn't turn it off. {}", e.user_message())));
                }
            }
            let _ = busy.try_set(false);
        });
    };

    (move || {
        let uid = user.get()?;
        let show = cache.decided.with(|d| d.get(&uid).copied()).unwrap_or(false);
        show.then(|| {
            view! {
                <div
                    class="mb-6 rounded-xl border border-border bg-primary-tint px-4 py-3 text-sm"
                    role="region"
                    aria-labelledby="recovery-notice-title"
                    data-testid="recovery-notice"
                >
                    <div class="flex items-start justify-between gap-3">
                        <h2 id="recovery-notice-title" class="font-semibold">
                            {format!("New: {FEATURE_TITLE} is on")}
                        </h2>
                        <button
                            type="button"
                            class="text-text-secondary hover:text-text-primary rounded focus-visible:ring-2 focus-visible:ring-primary"
                            aria-label="Dismiss the recovery notice"
                            disabled=move || busy.get()
                            on:click=move |_| keep_on()
                        >
                            "\u{2715}"
                        </button>
                    </div>
                    <div class="mt-1 space-y-1 text-text-secondary">
                        <p>{WHAT_IS_WRITTEN}</p>
                        <p>{WHY_IT_IS_WRITTEN}</p>
                        <p>{WHAT_IT_REVEALS}</p>
                        <p>{WHEN_IT_STARTS}" "{WHERE_TO_SEE_STATUS}</p>
                    </div>
                    {move || error.get().map(|m| view! { <ErrorAlert message=m class="mt-2" /> })}
                    <div class="flex flex-wrap gap-2 mt-3">
                        <button
                            type="button"
                            class="px-4 py-1.5 rounded-lg text-sm font-medium btn-gradient text-white disabled:opacity-50"
                            disabled=move || busy.get()
                            on:click=move |_| keep_on()
                        >
                            "Keep on"
                        </button>
                        <button
                            type="button"
                            class="px-4 py-1.5 rounded-lg text-sm border border-border text-text-secondary hover:bg-bg transition-all disabled:opacity-50"
                            disabled=move || busy.get()
                            on:click=move |_| turn_off()
                        >
                            {move || if busy.get() { "Turning off\u{2026}" } else { "Turn off" }}
                        </button>
                        <button
                            type="button"
                            class="px-4 py-1.5 rounded-lg text-sm text-primary hover:underline"
                            on:click=move |_| guide_open.set(true)
                        >
                            "Learn more"
                        </button>
                    </div>
                    {move || guide_open.get().then(|| view! {
                        <RecoveryGuideModal on_close=Callback::new(move |_| guide_open.set(false)) />
                    })}
                </div>
            }
        })
    })
    .into_any()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The `via` values match the desktop app's `NoticeSeenVia`, which
    /// deserialises snake_case names.
    #[test]
    fn via_wire_names_match_the_desktop_app() {
        assert_eq!(NoticeSeenVia::Setup.wire_name(), "setup");
        assert_eq!(NoticeSeenVia::Notice.wire_name(), "notice");
    }
}
