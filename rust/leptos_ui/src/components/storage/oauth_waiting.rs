//! "Waiting for the browser" view shown while a Google Drive or OneDrive
//! connection waits for the user to finish in the browser (UX-SETUP-05).

use leptos::prelude::*;
use shared_ui::display::ErrorAlert;

/// Title and explanation for the waiting view. `company` is who the user is
/// talking to in the browser ("Google", "Microsoft"); `service` is what is being
/// connected ("Google Drive", "OneDrive"). After a while with no answer the
/// text switches to "still waiting" and mentions the 5-minute limit.
pub fn oauth_waiting_text(company: &str, service: &str, timed_out: bool) -> (String, String) {
    if timed_out {
        (
            "Still waiting for authorization".to_string(),
            format!(
                "CloudLess is still waiting for {company} to finish connecting {service}. \
                 It stops waiting after 5 minutes."
            ),
        )
    } else {
        (
            format!("Open {company} in your browser"),
            format!("CloudLess opened your browser so you can connect {service} securely."),
        )
    }
}

/// Spinner, status text, error and the two ways out: open the same browser page
/// again, or stop waiting and pick another storage option.
#[component]
pub fn OAuthWaitingView(
    /// Who the user signs in with in the browser, e.g. "Google".
    company: &'static str,
    /// What is being connected, e.g. "Google Drive".
    service: &'static str,
    /// True once the wait has run long enough to say "still waiting".
    #[prop(into)]
    timed_out: Signal<bool>,
    /// Error from the last attempt or from reopening the browser.
    #[prop(into)]
    error: Signal<Option<String>>,
    /// Reopens the running flow's page (`reopen_oauth_url`).
    on_reopen: Callback<()>,
    /// Stops waiting (`cancel_oauth`) and returns to the provider form.
    on_cancel: Callback<()>,
) -> impl IntoView {
    view! {
        <div class="space-y-5 text-center py-4" data-testid="oauth-waiting">
            <div class="animate-spin w-10 h-10 border-2 border-primary border-t-transparent rounded-full mx-auto" aria-hidden="true"></div>

            // A11Y-01: announced when it appears and when it changes to
            // "still waiting", since the user is looking at the browser.
            <div role="status" aria-live="polite">
                {move || {
                    let (title, body) = oauth_waiting_text(company, service, timed_out.get());
                    view! {
                        <div>
                            <p class="font-medium">{title}</p>
                            <p class="text-sm text-text-secondary mt-1">{body}</p>
                        </div>
                    }
                }}
            </div>

            {move || error.get().map(|e| view! { <ErrorAlert message=e class="text-left" /> })}

            <div class="flex flex-col gap-2">
                <button
                    type="button"
                    class="w-full py-2.5 rounded-xl text-sm font-medium border border-primary-glow text-primary hover:bg-primary-tint transition-all focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary"
                    on:click=move |_| on_reopen.run(())
                >
                    "Open browser again"
                </button>
                <button
                    type="button"
                    class="w-full py-2.5 rounded-xl text-sm font-medium border border-border text-text-secondary hover:bg-bg transition-all focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-border"
                    on:click=move |_| on_cancel.run(())
                >
                    "Use another storage option"
                </button>
            </div>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The first message tells the user where to look; the later one says we
    /// are still waiting and that the wait ends after 5 minutes (the Tauri
    /// deadline), so nobody waits on a dead flow.
    #[test]
    fn waiting_text_names_company_and_service() {
        let (title, body) = oauth_waiting_text("Microsoft", "OneDrive", false);
        assert_eq!(title, "Open Microsoft in your browser");
        assert!(body.contains("connect OneDrive"));

        let (title, body) = oauth_waiting_text("Google", "Google Drive", true);
        assert_eq!(title, "Still waiting for authorization");
        assert!(body.contains("Google to finish connecting Google Drive"));
        assert!(body.contains("5 minutes"));
    }
}
