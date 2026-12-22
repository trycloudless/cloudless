//! Diagnostics on the phone (design S1 and 36): the consent sheet after a
//! failed backup or a crash, and the preview sheet that shows exactly the
//! report text before Send.
//!
//! The report is built by the app (`build_diagnostics_report`, redacted
//! there). Every send goes through [`send_diagnostics`] with the text that
//! was built, so what the preview shows is what would leave the phone.
//!
//! This build has no upload: [`DIAGNOSTICS_UPLOAD_ENABLED`] is `false`,
//! [`send_diagnostics`] sends nothing and the user is told so. The upload
//! (server route, storage, privacy policy, store labels) waits for its own
//! approval. "Always send" is stored but has no effect until then: the
//! consent sheet still asks every time.

use api_types::diagnostics::{BuildDiagnosticsReportRequest, DiagnosticsReportResponse};
use leptos::prelude::*;
use shared_ui::display::ToastTone;
use uuid::Uuid;
use wasm_bindgen_futures::spawn_local;

use crate::components::common::{
    read_local_storage, tauri_invoke, tauri_invoke_no_args, write_local_storage,
};
use crate::mobile::copy::*;
use crate::mobile::flow::FlowError;
use crate::mobile::shell::PhoneSheet;
use crate::state::{LoadState, SessionSignal, show_toast};

/// Whether this build can send diagnostics. `false` until the upload is
/// approved and built; while `false` nothing is ever sent.
pub const DIAGNOSTICS_UPLOAD_ENABLED: bool = false;

/// Local storage key of the "Always send" choice (`"1"` on, `"0"` off).
pub const ALWAYS_SEND_KEY: &str = "cloudless.diagnostics.always_send";

/// Local storage key that records the consent sheet was answered for a
/// failed backup job, so each failure is asked about once.
pub fn asked_key(job_id: Uuid) -> String {
    format!("cloudless.diagnostics.asked.{job_id}")
}

/// The stored "Always send" choice (off when never set).
pub fn read_always_send() -> bool {
    read_local_storage(ALWAYS_SEND_KEY).as_deref() == Some("1")
}

/// Stores the "Always send" choice.
pub fn write_always_send(on: bool) {
    write_local_storage(ALWAYS_SEND_KEY, if on { "1" } else { "0" });
}

/// Why the consent sheet opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OfferReason {
    /// The newest failed backup of this phone (asked once per job).
    FailedBackup(Uuid),
    /// The previous run crashed (the app remembers it once).
    Crash,
}

/// The failed backup to ask about, from what Home knows:
/// - `report`: the newest failed latest job of this phone's folders;
/// - `sole`: the job when it is the only failed latest job, whose cancel
///   check (`latest_cancel`, `(job, was_cancelled)`) Home runs. A cancel
///   (a Lock, the Cancel button) is not a failure worth a report, and while
///   the answer is unknown nothing is offered yet;
/// - `asked`: whether a job was already asked about.
pub fn offer_job(
    report: Option<Uuid>,
    sole: Option<Uuid>,
    latest_cancel: Option<(Uuid, bool)>,
    asked: impl Fn(Uuid) -> bool,
) -> Option<Uuid> {
    let job = report?;
    if sole == Some(job) {
        match latest_cancel {
            Some((known, false)) if known == job => {}
            _ => return None,
        }
    }
    (!asked(job)).then_some(job)
}

/// Whether to ask before sending: always, unless "Always send" is on and
/// this build can send.
pub fn should_ask(always_send: bool, upload_enabled: bool) -> bool {
    !(always_send && upload_enabled)
}

/// What a send attempt did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendOutcome {
    /// This build has no upload: nothing was sent.
    NotAvailable,
}

/// The one place diagnostics are sent from, with the exact report text
/// that was built (and shown, for the preview). With
/// [`DIAGNOSTICS_UPLOAD_ENABLED`] off it sends nothing; there is no network
/// code behind it yet.
pub fn send_diagnostics(report_text: &str) -> SendOutcome {
    leptos::logging::log!(
        "Diagnostics not sent: upload is off in this build (report of {} bytes)",
        report_text.len()
    );
    SendOutcome::NotAvailable
}

/// The message shown after a send attempt.
pub fn send_outcome_message(outcome: SendOutcome) -> &'static str {
    match outcome {
        SendOutcome::NotAvailable => DIAGNOSTICS_NOT_AVAILABLE,
    }
}

/// The consent sheet's title and body for a reason.
pub fn consent_text(reason: OfferReason) -> (&'static str, &'static str) {
    match reason {
        OfferReason::FailedBackup(_) => (DIAGNOSTICS_CONSENT_TITLE, DIAGNOSTICS_CONSENT_BODY),
        OfferReason::Crash => (DIAGNOSTICS_CRASH_TITLE, DIAGNOSTICS_CRASH_BODY),
    }
}

/// Builds the report for this phone (`build_diagnostics_report`). The
/// error is a user sentence, never raw error text.
pub async fn build_report(physical_device_id: String) -> Result<DiagnosticsReportResponse, String> {
    let request = BuildDiagnosticsReportRequest {
        physical_device_id: (!physical_device_id.is_empty()).then_some(physical_device_id),
    };
    tauri_invoke::<_, DiagnosticsReportResponse>("build_diagnostics_report", "request", request)
        .await
        .map_err(|e| e.ui_message(DIAGNOSTICS_BUILD_FAILED))
}

/// This phone's device id from the session (empty before it is known).
fn session_device_id() -> String {
    use_context::<SessionSignal>()
        .map(|(s, _)| s.with_untracked(|s| s.physical_device_id.clone()))
        .unwrap_or_default()
}

/// Shared "open the consent sheet" state: Home offers a failed backup, the
/// shell offers a crash. The first offer wins until it is answered.
#[derive(Debug, Clone, Copy)]
pub struct DiagnosticsOffer(RwSignal<Option<OfferReason>>);

impl DiagnosticsOffer {
    /// Creates the state and provides it as context.
    pub fn provide() -> Self {
        let offer = Self(RwSignal::new(None));
        provide_context(offer);
        offer
    }

    /// The state from context, if the shell provided it.
    pub fn from_context() -> Option<Self> {
        use_context::<Self>()
    }

    /// Opens the sheet for `reason` unless one is already open.
    pub fn offer(&self, reason: OfferReason) {
        if self.0.get_untracked().is_none() {
            self.0.set(Some(reason));
        }
    }
}

/// The consent sheet (design S1), mounted once in the shell. On mount it
/// asks whether the previous run crashed; Home offers failed backups.
#[component]
pub fn DiagnosticsConsent() -> impl IntoView {
    let Some(offer) = DiagnosticsOffer::from_context() else {
        leptos::logging::error!("DiagnosticsConsent: DiagnosticsOffer context missing");
        return ().into_any();
    };
    let state = offer.0;

    spawn_local(async move {
        match tauri_invoke_no_args::<bool>("take_previous_crash").await {
            Ok(true) => {
                if state.try_get_untracked().is_some_and(|s| s.is_none()) {
                    state.set(Some(OfferReason::Crash));
                }
            }
            Ok(false) => {}
            // Not offering is the safe side: the report is still in About.
            Err(e) => leptos::logging::warn!("Crash check failed: {e:?}"),
        }
    });

    let always = RwSignal::new(read_always_send());
    let busy = RwSignal::new(false);
    let error = RwSignal::new(Option::<String>::None);
    let previewing = RwSignal::new(false);

    // Records the answer (per failed job) and closes the sheet.
    let finish = move || {
        if let Some(OfferReason::FailedBackup(job)) = state.get_untracked() {
            write_local_storage(&asked_key(job), "1");
        }
        error.set(None);
        previewing.set(false);
        state.set(None);
    };

    let on_yes = move |_| {
        if busy.get_untracked() {
            return;
        }
        busy.set(true);
        error.set(None);
        write_always_send(always.get_untracked());
        let device_id = session_device_id();
        spawn_local(async move {
            match build_report(device_id).await {
                Ok(report) => {
                    let outcome = send_diagnostics(&report.text);
                    show_toast(ToastTone::Info, send_outcome_message(outcome));
                    finish();
                }
                Err(message) => {
                    let _ = error.try_set(Some(message));
                }
            }
            let _ = busy.try_set(false);
        });
    };

    (move || {
        state.get().map(|reason| {
            let (title, body) = consent_text(reason);
            view! {
                <PhoneSheet title=title on_close=Callback::new(move |()| finish())>
                    <div class="mob-sheet-stack" data-testid="mobile-diagnostics-consent">
                        <p class="mob-flow-lead">{body}</p>
                        <label class="mob-tick">
                            <input
                                type="checkbox"
                                data-testid="mobile-diagnostics-always"
                                prop:checked=move || always.get()
                                on:change=move |ev| always.set(event_target_checked(&ev))
                            />
                            <span>{DIAGNOSTICS_ALWAYS_SEND}</span>
                        </label>
                        {move || error.get().map(|m| view! { <FlowError message=m /> })}
                        <div class="mob-button-pair">
                            <button
                                type="button"
                                class="mob-btn mob-btn-secondary"
                                data-testid="mobile-diagnostics-no"
                                disabled=move || busy.get()
                                on:click=move |_| finish()
                            >
                                {DIAGNOSTICS_NO}
                            </button>
                            <button
                                type="button"
                                class="mob-btn mob-btn-primary"
                                data-testid="mobile-diagnostics-yes"
                                disabled=move || busy.get()
                                on:click=on_yes
                            >
                                {DIAGNOSTICS_YES}
                            </button>
                        </div>
                        <button
                            type="button"
                            class="mob-btn mob-btn-link"
                            data-testid="mobile-diagnostics-see"
                            disabled=move || busy.get()
                            on:click=move |_| previewing.set(true)
                        >
                            {DIAGNOSTICS_SEE_REPORT}
                        </button>
                    </div>
                </PhoneSheet>
                {move || previewing.get().then(|| view! {
                    <DiagnosticsPreviewSheet
                        on_close=Callback::new(move |()| previewing.set(false))
                        on_sent=Callback::new(move |()| finish())
                    />
                })}
            }
        })
    })
    .into_any()
}

/// The preview sheet: builds the report, shows its exact text (scrollable,
/// monospace) and sends that same text on Send. Used from About and from
/// the consent sheet.
#[component]
pub fn DiagnosticsPreviewSheet(
    /// Closes the sheet without sending.
    on_close: Callback<()>,
    /// Runs after a send attempt (the sheet closes itself first).
    #[prop(optional)]
    on_sent: Option<Callback<()>>,
) -> impl IntoView {
    let report = RwSignal::new(LoadState::<DiagnosticsReportResponse>::Loading);
    let device_id = session_device_id();
    let load = move || {
        report.set(LoadState::Loading);
        let device_id = device_id.clone();
        spawn_local(async move {
            let _ = report.try_set(LoadState::from_result(build_report(device_id).await));
        });
    };
    load();
    let load = StoredValue::new(load);

    let on_send = move |_| {
        // The text on screen is the text sent.
        let Some(text) = report.with_untracked(|r| match r {
            LoadState::Ready(r) => Some(r.text.clone()),
            _ => None,
        }) else {
            return;
        };
        let outcome = send_diagnostics(&text);
        show_toast(ToastTone::Info, send_outcome_message(outcome));
        on_close.run(());
        if let Some(sent) = on_sent {
            sent.run(());
        }
    };

    view! {
        <PhoneSheet title=DIAGNOSTICS_PREVIEW_TITLE on_close=on_close>
            <div class="mob-sheet-stack" data-testid="mobile-diagnostics-preview">
                {move || match report.get() {
                    LoadState::Loading => view! {
                        <p class="mob-hint" role="status">{DIAGNOSTICS_PREPARING}</p>
                    }
                    .into_any(),
                    LoadState::Failed(message) => view! {
                        <FlowError
                            message=message
                            on_retry=Callback::new(move |()| load.with_value(|l| l()))
                        />
                    }
                    .into_any(),
                    LoadState::Ready(r) => view! {
                        <pre
                            class="mob-diagnostics-text"
                            tabindex="0"
                            data-testid="mobile-diagnostics-text"
                        >
                            {r.text}
                        </pre>
                    }
                    .into_any(),
                }}
                <p class="mob-hint">{DIAGNOSTICS_PREVIEW_NOTE}</p>
                <button
                    type="button"
                    class="mob-btn mob-btn-primary"
                    data-testid="mobile-diagnostics-send"
                    disabled=move || !matches!(report.get(), LoadState::Ready(_))
                    on:click=on_send
                >
                    {DIAGNOSTICS_SEND}
                </button>
                <button
                    type="button"
                    class="mob-btn mob-btn-secondary"
                    on:click=move |_| on_close.run(())
                >
                    {CANCEL_LABEL}
                </button>
            </div>
        </PhoneSheet>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// This build never sends: the switch is off and a send says so.
    #[test]
    fn this_build_sends_nothing() {
        const { assert!(!DIAGNOSTICS_UPLOAD_ENABLED) };
        let outcome = send_diagnostics("CloudLess diagnostics report");
        assert_eq!(outcome, SendOutcome::NotAvailable);
        assert_eq!(
            send_outcome_message(outcome),
            "Sending isn't available in this build yet."
        );
    }

    /// While the upload is off the sheet always asks, even with "Always
    /// send" ticked: it would otherwise claim a send that never happens.
    #[test]
    fn always_send_has_no_effect_while_upload_is_off() {
        assert!(should_ask(true, DIAGNOSTICS_UPLOAD_ENABLED));
        assert!(should_ask(false, DIAGNOSTICS_UPLOAD_ENABLED));
        // Once sending exists, "Always send" skips the question.
        assert!(!should_ask(true, true));
        assert!(should_ask(false, true));
    }

    /// The asked key names the job, so each failure is asked about once.
    #[test]
    fn asked_key_is_per_job() {
        let a = Uuid::now_v7();
        let b = Uuid::now_v7();
        assert_ne!(asked_key(a), asked_key(b));
        assert!(asked_key(a).ends_with(&a.to_string()));
    }

    /// Which failed backup is offered.
    #[test]
    fn offer_job_rules() {
        let job = Uuid::now_v7();
        let other = Uuid::now_v7();
        let never = |_| false;
        // Nothing failed: nothing to offer.
        assert_eq!(offer_job(None, None, None, never), None);
        // Several folders failed (no single cancel check): offered.
        assert_eq!(offer_job(Some(job), None, None, never), Some(job));
        // The only failure, still being checked for a cancel: wait.
        assert_eq!(offer_job(Some(job), Some(job), None, never), None);
        // The check answered for another job: wait.
        assert_eq!(
            offer_job(Some(job), Some(job), Some((other, false)), never),
            None
        );
        // A cancel (a Lock) is not offered.
        assert_eq!(
            offer_job(Some(job), Some(job), Some((job, true)), never),
            None
        );
        // A real failure is offered...
        assert_eq!(
            offer_job(Some(job), Some(job), Some((job, false)), never),
            Some(job)
        );
        // ...once.
        assert_eq!(
            offer_job(Some(job), Some(job), Some((job, false)), |_| true),
            None
        );
    }

    /// Each reason has its own headline; both say what is removed.
    #[test]
    fn consent_text_per_reason() {
        let (title, body) = consent_text(OfferReason::FailedBackup(Uuid::now_v7()));
        assert_eq!(title, "Send diagnostics to CloudLess?");
        assert!(body.contains("File contents are never sent."));
        let (title, body) = consent_text(OfferReason::Crash);
        assert_eq!(title, "CloudLess closed unexpectedly");
        assert!(body.contains("Paths, file names, emails, tokens and keys are removed first."));
    }
}
