//! Settings › About (wireframe 36): app version, build channel, platform
//! with the OS version and the device model (from the device plugin), and
//! a short device id (`get_app_info` and the session), and the Terms and
//! Privacy links, which open the website's legal pages like the policy
//! screen does. There is no in-app updater on phones (decision 16).
//!
//! Diagnostics (S8): "Send diagnostics" opens the preview sheet with the
//! exact report text, the "Last diagnostics sent" line, and the "Always
//! send" switch (stored, no effect while this build cannot send).

use api_types::app_info::AppInfoResponse;
use api_types::policy::PolicyType;
use leptos::prelude::*;
use wasm_bindgen_futures::spawn_local;

use crate::components::auth::policy_acceptance::policy_url;
use crate::components::common::tauri_invoke_no_args;
use crate::mobile::copy::*;
use crate::mobile::diagnostics::{DiagnosticsPreviewSheet, read_always_send, write_always_send};
use crate::mobile::flow::FlowError;
use crate::state::{LoadState, SessionSignal};

/// The platform line (wireframe 36: "iOS 26.1 · iPhone"): the OS version
/// when the app reports one, else just the platform name, then the device
/// model when known. The device plugin already names the OS ("iOS 18.2",
/// "Android 15"), so the name is only added to a bare version number.
pub(crate) fn platform_text(info: &AppInfoResponse) -> String {
    let platform = platform_label(&info.platform);
    let os = match info.os_version.as_deref().map(str::trim) {
        None | Some("") => platform,
        Some(version) if version.to_lowercase().starts_with(&platform.to_lowercase()) => {
            version.to_string()
        }
        Some(version) => format!("{platform} {version}"),
    };
    match info.model.as_deref().map(str::trim) {
        Some(model) if !model.is_empty() => format!("{os} \u{b7} {model}"),
        _ => os,
    }
}

/// Reads the app details (`get_app_info`).
async fn load_app_info() -> Result<AppInfoResponse, String> {
    tauri_invoke_no_args::<AppInfoResponse>("get_app_info")
        .await
        .map_err(|e| e.ui_message(ABOUT_LOAD_FAILED))
}

/// Settings › About screen body.
#[component]
pub(super) fn AboutSettings() -> impl IntoView {
    let device_id = use_context::<SessionSignal>()
        .map(|(s, _)| s.with_untracked(|s| s.physical_device_id.clone()))
        .unwrap_or_default();
    let info = RwSignal::new(LoadState::<AppInfoResponse>::Loading);
    let load = move || {
        info.set(LoadState::Loading);
        spawn_local(async move {
            let _ = info.try_set(LoadState::from_result(load_app_info().await));
        });
    };
    load();
    let previewing = RwSignal::new(false);
    let always = RwSignal::new(read_always_send());

    let links = [
        (
            ABOUT_TERMS,
            policy_url(&PolicyType::TermsOfService),
            "mobile-about-terms",
        ),
        (
            ABOUT_PRIVACY,
            policy_url(&PolicyType::PrivacyPolicy),
            "mobile-about-privacy",
        ),
    ];

    view! {
        {move || match info.get() {
            LoadState::Loading => ().into_any(),
            LoadState::Failed(message) => view! {
                <FlowError message=message on_retry=Callback::new(move |()| load()) />
            }
            .into_any(),
            LoadState::Ready(app) => view! {
                <dl class="mob-card mob-summary" data-testid="mobile-settings-about">
                    <dt class="mob-label">{ABOUT_VERSION_LABEL}</dt>
                    <dd class="mob-row-detail">{app.version.clone()}</dd>
                    <dt class="mob-label">{ABOUT_CHANNEL_LABEL}</dt>
                    <dd class="mob-row-detail">{channel_label(&app.channel)}</dd>
                    <dt class="mob-label">{ABOUT_PLATFORM_LABEL}</dt>
                    <dd class="mob-row-detail">{platform_text(&app)}</dd>
                </dl>
            }
            .into_any(),
        }}
        {(!device_id.is_empty()).then(|| view! {
            <dl class="mob-card mob-summary">
                <dt class="mob-label">{ABOUT_DEVICE_LABEL}</dt>
                <dd class="mob-row-detail">{short_device_id(&device_id)}</dd>
            </dl>
        })}
        <div class="mob-card" data-testid="mobile-about-diagnostics">
            <p class="mob-row-detail" data-testid="mobile-about-last-diagnostics">
                {ABOUT_LAST_DIAGNOSTICS_NEVER}
            </p>
            <p class="mob-hint">{ABOUT_DIAGNOSTICS_NOTE}</p>
            <div class="mob-card-actions">
                <button
                    type="button"
                    class="mob-btn mob-btn-secondary"
                    data-testid="mobile-about-send-diagnostics"
                    on:click=move |_| previewing.set(true)
                >
                    {ABOUT_SEND_DIAGNOSTICS}
                </button>
            </div>
        </div>
        <button
            type="button"
            role="switch"
            class="mob-card mob-switch"
            data-testid="mobile-about-always-send"
            aria-checked=move || if always.get() { "true" } else { "false" }
            on:click=move |_| {
                let on = !always.get_untracked();
                write_always_send(on);
                always.set(on);
            }
        >
            <span class="mob-row-text">
                <span class="mob-row-label">{ABOUT_ALWAYS_SEND_LABEL}</span>
                <span class="mob-row-detail">{ABOUT_ALWAYS_SEND_INACTIVE}</span>
            </span>
            <span class="mob-switch-track" aria-hidden="true"></span>
        </button>
        {move || previewing.get().then(|| view! {
            <DiagnosticsPreviewSheet on_close=Callback::new(move |()| previewing.set(false)) />
        })}
        <div class="mob-card-actions">
            {links
                .into_iter()
                .filter_map(|(label, url, testid)| url.map(|url| view! {
                    <a
                        class="mob-btn mob-btn-link"
                        href=url
                        target="_blank"
                        rel="noopener noreferrer"
                        data-testid=testid
                    >
                        {label}
                    </a>
                }))
                .collect_view()}
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// App details for a platform, OS version and model.
    fn info(platform: &str, os_version: Option<&str>, model: Option<&str>) -> AppInfoResponse {
        AppInfoResponse {
            version: "1.2.3".into(),
            channel: "release".into(),
            platform: platform.into(),
            os_version: os_version.map(str::to_string),
            model: model.map(str::to_string),
        }
    }

    /// The platform line adds the OS version only when the app reports one,
    /// so it never shows a blank or "None". A bare version number gets the
    /// platform name in front.
    #[test]
    fn platform_text_adds_the_os_version_when_known() {
        assert_eq!(platform_text(&info("ios", Some("18.2"), None)), "iOS 18.2");
        assert_eq!(platform_text(&info("android", None, None)), "Android");
        assert_eq!(platform_text(&info("android", Some(""), None)), "Android");
    }

    /// The device plugin reports "iOS 18.2" / "Android 15" with the OS name
    /// already in it: the name is not doubled ("iOS iOS 18.2"). The model
    /// follows after a middle dot, as in the wireframe.
    #[test]
    fn platform_text_uses_the_plugin_answer_and_the_model() {
        assert_eq!(
            platform_text(&info("ios", Some("iOS 26.1"), Some("iPhone"))),
            "iOS 26.1 \u{b7} iPhone"
        );
        assert_eq!(
            platform_text(&info("android", Some("Android 15"), Some("Pixel 8"))),
            "Android 15 \u{b7} Pixel 8"
        );
        // A model without an OS version, and a blank model.
        assert_eq!(
            platform_text(&info("android", None, Some("Pixel 8"))),
            "Android \u{b7} Pixel 8"
        );
        assert_eq!(
            platform_text(&info("ios", Some("iOS 26.1"), Some(" "))),
            "iOS 26.1"
        );
    }

    /// Both legal links have a page to open.
    #[test]
    fn legal_links_resolve() {
        assert!(policy_url(&PolicyType::TermsOfService).is_some());
        assert!(policy_url(&PolicyType::PrivacyPolicy).is_some());
    }
}
