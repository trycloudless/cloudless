use crate::auth::{RequestEnv, extract_auth, verify_auth};
use crate::env::WebsiteEnv;
use axum::response::Html;
use axum_extra::extract::cookie::CookieJar;
use cloudless_core::ports::api::blog_api_port::BlogApiPort;
use leptos::prelude::*;
use leptos::tachys::view::RenderHtml;

use crate::{components::layout::Layout, error::WebsiteError};

#[component]
fn PricingPage(content: String) -> impl IntoView {
    view! {
        <div class="max-w-4xl mx-auto px-6 py-16">
            <div inner_html=crate::markdown::markdown_to_safe_html(&content) />
        </div>
    }
}

#[component]
fn CheckIcon() -> impl IntoView {
    view! {
        <svg class="w-5 h-5 text-accent flex-shrink-0" fill="none" stroke="currentColor" viewBox="0 0 24 24">
            <path stroke-linecap="round" stroke-linejoin="round" stroke-width="2" d="M5 13l4 4L19 7" />
        </svg>
    }
}

#[component]
fn CrossIcon() -> impl IntoView {
    view! {
        <svg class="w-5 h-5 text-text-secondary/40 flex-shrink-0" fill="none" stroke="currentColor" viewBox="0 0 24 24">
            <path stroke-linecap="round" stroke-linejoin="round" stroke-width="2" d="M6 18L18 6M6 6l12 12" />
        </svg>
    }
}

/// Where people who want a paid plan sign up to hear when it goes on sale.
/// Lives on the hosted site, so it is an absolute URL.
const WAITLIST_URL: &str = "https://trycloudless.io/waitlist";

/// Refund promise shown under the plans.
const MONEY_BACK_NOTE: &str = "30-day money-back guarantee on Plus and Plus Lifetime.";

/// Meta description of the pricing page (built-in and CMS versions).
const PRICING_DESCRIPTION: &str = "CloudLess Free, Plus and Plus Lifetime plans. Encrypted backup of your computer to your own Google Drive or Microsoft OneDrive.";

/// One plan on the built-in pricing page.
///
/// Kept as data so the tests can check exactly what the page claims. Values
/// must match the `tier_limits` migration and `SubscriptionTier::limits()`
/// (Free: `free`, Plus: `starter`, Plus Lifetime: `lifetime`).
struct PlanCard {
    /// Plan name as users see it (`SubscriptionTier::display_name`).
    name: &'static str,
    /// Main price, e.g. "$29".
    price: &'static str,
    /// Text after the price, e.g. "/year".
    price_suffix: &'static str,
    /// Extra price line (the Lifetime price change), if any.
    price_note: Option<&'static str>,
    /// Feature rows: (included?, text).
    rows: [(bool, &'static str); 4],
    /// Paid plans are not on sale yet: shown with a waitlist link, no buy button.
    on_sale: bool,
}

/// The plans on the built-in pricing page, in display order. Pro is no longer
/// offered and is not listed.
const PLANS: [PlanCard; 3] = [
    PlanCard {
        name: "Free",
        price: "$0",
        price_suffix: "",
        price_note: None,
        rows: [
            (true, "1 computer"),
            (true, "1 backup configuration"),
            (false, "No scheduled backups"),
            (true, "30 days of version history"),
        ],
        on_sale: true,
    },
    PlanCard {
        name: "Plus",
        price: "$29",
        price_suffix: "/year",
        price_note: None,
        rows: [
            (true, "3 computers"),
            (true, "Unlimited backup configurations"),
            (true, "Scheduled backups"),
            (true, "Unlimited version history"),
        ],
        on_sale: false,
    },
    PlanCard {
        name: "Plus Lifetime",
        price: "$59",
        price_suffix: " one-time",
        price_note: Some("Until 31 March 2027, then $79"),
        rows: [
            (true, "3 computers"),
            (true, "Unlimited backup configurations"),
            (true, "Scheduled backups"),
            (true, "Unlimited version history"),
        ],
        on_sale: false,
    },
];

/// Renders one plan card. Free links to sign-up; paid plans say they are not
/// on sale yet and link to the waitlist (no checkout links).
#[component]
fn PlanCardView(plan: &'static PlanCard) -> impl IntoView {
    let action = if plan.on_sale {
        view! {
            <a
                href="/login"
                class="block w-full text-center border border-primary text-primary-light py-3 rounded-xl font-semibold hover:bg-primary-tint transition-all"
            >
                "Get Started Free"
            </a>
        }
        .into_any()
    } else {
        view! {
            <div class="text-center">
                <p class="text-sm text-text-secondary mb-3">"Not on sale yet."</p>
                <a
                    href=WAITLIST_URL
                    class="block w-full text-center border border-primary text-primary-light py-3 rounded-xl font-semibold hover:bg-primary-tint transition-all"
                >
                    "Join the waitlist"
                </a>
            </div>
        }
        .into_any()
    };
    view! {
        <div class="glass bg-surface border border-border rounded-2xl p-6 flex flex-col">
            <h3 class="text-lg font-semibold text-text-secondary uppercase tracking-wider mb-2">{plan.name}</h3>
            <div class="text-4xl font-display font-bold text-text-primary">
                {plan.price}
                <span class="text-lg text-text-secondary font-normal">{plan.price_suffix}</span>
            </div>
            <p class="text-sm text-text-secondary mt-1 mb-6 min-h-5">{plan.price_note.unwrap_or("")}</p>
            <ul class="space-y-3 text-sm text-text-secondary mb-8 flex-1">
                {plan.rows.iter().map(|&(included, text)| view! {
                    <li class="flex items-center gap-2">
                        {if included { view! { <CheckIcon /> }.into_any() } else { view! { <CrossIcon /> }.into_any() }}
                        {text}
                    </li>
                }).collect_view()}
            </ul>
            {action}
        </div>
    }
}

/// Built-in pricing page, shown when there is no CMS page with the slug
/// `pricing`. Lists Free, Plus and Plus Lifetime only.
#[component]
fn DefaultPricingPage() -> impl IntoView {
    view! {
        <div class="max-w-5xl mx-auto px-6 py-16">
            <div class="text-center mb-12">
                <h1 class="text-4xl md:text-5xl font-display font-bold text-white mb-4">
                    "Simple pricing"
                </h1>
                <p class="text-lg text-text-secondary">
                    "Bring your own storage. Files are encrypted on your computer before they are uploaded."
                </p>
            </div>

            <div class="grid grid-cols-1 md:grid-cols-3 gap-6">
                {PLANS.iter().map(|plan| view! { <PlanCardView plan=plan /> }).collect_view()}
            </div>

            <p class="text-center text-sm text-text-secondary mt-8">{MONEY_BACK_NOTE}</p>

            <div class="glass bg-surface border border-border rounded-2xl p-6 mt-10 max-w-3xl mx-auto">
                <h2 class="text-lg font-semibold text-text-primary mb-3">"Storage"</h2>
                <ul class="space-y-2 text-sm text-text-secondary">
                    <li>"Google Drive and Microsoft OneDrive."</li>
                    <li>"Amazon S3, SFTP and local filesystem: beta, for technical users."</li>
                </ul>
            </div>

            <p class="text-center text-xs text-text-secondary/60 mt-8">
                "All plans use storage you control. If a storage provider charges separately, those costs are billed by that provider, not CloudLess."
            </p>
        </div>
    }
}

pub async fn pricing_handler(
    RequestEnv(env): RequestEnv,
    jar: CookieJar,
) -> Result<Html<String>, WebsiteError> {
    let auth = extract_auth(&jar);
    let state = verify_auth(&env, &auth).await;
    let maybe_post = env.blog_api().get_by_slug("pricing").await;

    let html = match maybe_post {
        Ok(post) => view! {
            <Layout title="Pricing - CloudLess".to_string() auth=state description=PRICING_DESCRIPTION.to_string()>
                <PricingPage content=post.content />
            </Layout>
        }
        .to_html(),
        Err(_) => view! {
            <Layout title="Pricing - CloudLess".to_string() auth=state description=PRICING_DESCRIPTION.to_string()>
                <DefaultPricingPage />
            </Layout>
        }
        .to_html(),
    };

    Ok(Html(html))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Renders the built-in pricing page to HTML, as the handler does.
    fn page_html() -> String {
        view! { <DefaultPricingPage /> }.to_html()
    }

    /// Only the three current plans are listed, in order; Pro and the old
    /// Starter/Lifetime names are gone.
    #[test]
    fn lists_only_free_plus_and_plus_lifetime() {
        let names: Vec<&str> = PLANS.iter().map(|p| p.name).collect();
        assert_eq!(names, ["Free", "Plus", "Plus Lifetime"]);
        let html = page_html();
        assert!(!html.contains(">Pro<"), "Pro must not be listed");
        assert!(!html.contains("Starter"));
        // Old prices ($5 Starter, $9 Pro, $199 Lifetime) are gone. "$5" alone
        // would also match "$59", so compare the plan prices exactly.
        let prices: Vec<&str> = PLANS.iter().map(|p| p.price).collect();
        assert_eq!(prices, ["$0", "$29", "$59"]);
        assert!(!html.contains("$199") && !html.contains("$9<"));
    }

    /// Plan names match what the app shows (`SubscriptionTier::display_name`).
    #[test]
    fn plan_names_match_the_app() {
        use api_types::subscription::SubscriptionTier;
        assert_eq!(PLANS[0].name, SubscriptionTier::Free.display_name());
        assert_eq!(PLANS[1].name, SubscriptionTier::Starter.display_name());
        assert_eq!(PLANS[2].name, SubscriptionTier::Lifetime.display_name());
    }

    /// The rows match the limits the server enforces (see the
    /// `20261207000000_plus_plan_limits.sql` migration).
    #[test]
    fn rows_match_plan_limits() {
        assert_eq!(
            PLANS[0].rows,
            [
                (true, "1 computer"),
                (true, "1 backup configuration"),
                (false, "No scheduled backups"),
                (true, "30 days of version history"),
            ]
        );
        let plus_rows = [
            (true, "3 computers"),
            (true, "Unlimited backup configurations"),
            (true, "Scheduled backups"),
            (true, "Unlimited version history"),
        ];
        assert_eq!(PLANS[1].rows, plus_rows);
        assert_eq!(PLANS[2].rows, plus_rows);
    }

    /// Prices: Free $0, Plus $29/year, Plus Lifetime $59 until 31 March 2027
    /// then $79.
    #[test]
    fn prices_are_shown() {
        let html = page_html();
        assert!(html.contains("$0"));
        assert!(html.contains("$29") && html.contains("/year"));
        assert!(html.contains("$59") && html.contains("one-time"));
        assert!(html.contains("Until 31 March 2027, then $79"));
    }

    /// Paid plans are not on sale: no checkout links, a "not on sale yet"
    /// notice and a waitlist link instead.
    #[test]
    fn paid_plans_link_to_the_waitlist_not_checkout() {
        let html = page_html();
        assert!(!html.contains("/checkout"), "no buy buttons");
        assert!(html.contains("Not on sale yet."));
        assert_eq!(
            html.matches("href=\"https://trycloudless.io/waitlist\"")
                .count(),
            2,
            "one waitlist link per paid plan"
        );
        assert!(html.contains("href=\"/login\""), "Free still signs up");
    }

    /// The money-back guarantee and the storage list (with the beta note).
    #[test]
    fn shows_guarantee_and_storage() {
        let html = page_html();
        assert!(html.contains("30-day money-back guarantee on Plus and Plus Lifetime."));
        assert!(html.contains("Google Drive and Microsoft OneDrive."));
        assert!(html.contains("Amazon S3, SFTP and local filesystem: beta, for technical users."));
    }

    /// The page claims nothing CloudLess doesn't do (PRICE-1 brief).
    #[test]
    fn makes_no_claims_about_features_that_do_not_exist() {
        let html = page_html().to_lowercase();
        for claim in [
            "restore test",
            "proof email",
            "stall alert",
            "server-free",
            "roadmap",
            "coming soon",
        ] {
            assert!(!html.contains(claim), "page must not mention {claim:?}");
        }
    }
}
