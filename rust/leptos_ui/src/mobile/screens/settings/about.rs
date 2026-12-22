//! Settings › About (wireframe 36): app version, build channel, platform and
//! a short device id (`get_app_info` and the session), and the Terms and
//! Privacy links, which open the website's legal pages like the policy
//! screen does. There is no in-app updater on phones (decision 16).
//!
//! "Last diagnostics sent" and "Send diagnostics" come with S8; until then
//! they are not rendered (the S8 comment in the view marks where they go).

use api_types::app_info::AppInfoResponse;
use api_types::policy::PolicyType;
use leptos::prelude::*;
use wasm_bindgen_futures::spawn_local;

use crate::components::auth::policy_acceptance::policy_url;
use crate::components::common::tauri_invoke_no_args;
use crate::mobile::copy::*;
use crate::mobile::flow::FlowError;
use crate::state::{LoadState, SessionSignal};

/// "iOS 18.2" when the app reports the OS version, else just "iOS".
pub(crate) fn platform_text(info: &AppInfoResponse) -> String {
    let platform = platform_label(&info.platform);
    match info.os_version.as_deref() {
        Some(version) if !version.is_empty() => format!("{platform} {version}"),
        _ => platform,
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
        // S8: the "Last diagnostics sent" line and "Send diagnostics" go
        // here once the diagnostics sheet exists.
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

    /// App details for a platform and OS version.
    fn info(platform: &str, os_version: Option<&str>) -> AppInfoResponse {
        AppInfoResponse {
            version: "1.2.3".into(),
            channel: "release".into(),
            platform: platform.into(),
            os_version: os_version.map(str::to_string),
            model: None,
        }
    }

    /// The platform line adds the OS version only when the app reports one
    /// (it doesn't yet: S7), so it never shows a blank or "None".
    #[test]
    fn platform_text_adds_the_os_version_when_known() {
        assert_eq!(platform_text(&info("ios", Some("18.2"))), "iOS 18.2");
        assert_eq!(platform_text(&info("android", None)), "Android");
        assert_eq!(platform_text(&info("android", Some(""))), "Android");
    }

    /// Both legal links have a page to open.
    #[test]
    fn legal_links_resolve() {
        assert!(policy_url(&PolicyType::TermsOfService).is_some());
        assert!(policy_url(&PolicyType::PrivacyPolicy).is_some());
    }
}
