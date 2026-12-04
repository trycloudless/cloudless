//! Waitlist signup DTOs and the validation/normalisation rules for them.
//!
//! The public waitlist form (marketing site) posts a [`JoinWaitlistRequest`] to the
//! unauthenticated `POST /api/waitlist/signup` endpoint. Every field is treated as
//! hostile input: [`JoinWaitlistRequest::validate`] trims, normalises and
//! length-caps everything and is the only way to obtain a [`ValidatedWaitlistSignup`],
//! which is what the server persists.
//!
//! The rules live here (not in `api_server`) so the web form can run the exact same
//! checks client-side and show errors before submitting. The limits are exported as
//! constants for the same reason.
//!
//! Privacy: no IP addresses, cookies or fingerprints are part of this contract.

use serde::{Deserialize, Serialize};

/// Maximum length of a normalised email address (RFC 5321 forward-path limit).
pub const WAITLIST_EMAIL_MAX_LEN: usize = 254;
/// Maximum length of the email local part (before `@`, RFC 5321).
pub const WAITLIST_EMAIL_LOCAL_MAX_LEN: usize = 64;
/// Maximum length of a single DNS label in the email domain.
pub const WAITLIST_EMAIL_DOMAIN_LABEL_MAX_LEN: usize = 63;
/// Maximum length of the consent copy version string (e.g. `"2026-12-04"` or `"v1"`).
pub const WAITLIST_CONSENT_VERSION_MAX_LEN: usize = 32;
/// Maximum length of each `utm_*` attribution value.
pub const WAITLIST_UTM_MAX_LEN: usize = 256;
/// Maximum length of the external referrer, measured after the query string and
/// fragment have been stripped.
pub const WAITLIST_REFERRER_MAX_LEN: usize = 2048;
/// Maximum length of the landing path, measured after the query string and fragment
/// have been stripped.
pub const WAITLIST_LANDING_PATH_MAX_LEN: usize = 512;
/// Maximum length of the browser user agent string.
pub const WAITLIST_USER_AGENT_MAX_LEN: usize = 512;
/// Maximum length of the preferred language tag (BCP 47 tags fit in 35 characters).
pub const WAITLIST_LANGUAGE_MAX_LEN: usize = 35;

/// Which computer the person wants to back up. People who pick `Windows` form the
/// "notify me" list whose size decides when Windows code signing is worth paying for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaitlistComputer {
    Mac,
    Linux,
    Windows,
}

impl WaitlistComputer {
    /// The stable string stored in `waitlist_signups.computer` (matches the DB CHECK).
    pub fn as_str(&self) -> &'static str {
        match self {
            WaitlistComputer::Mac => "mac",
            WaitlistComputer::Linux => "linux",
            WaitlistComputer::Windows => "windows",
        }
    }
}

impl std::fmt::Display for WaitlistComputer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl std::str::FromStr for WaitlistComputer {
    type Err = String;

    /// Parses the DB / wire representation. Exact lowercase match only.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "mac" => Ok(WaitlistComputer::Mac),
            "linux" => Ok(WaitlistComputer::Linux),
            "windows" => Ok(WaitlistComputer::Windows),
            _ => Err(format!("unknown waitlist computer: {s}")),
        }
    }
}

/// Body of `POST /api/waitlist/signup`.
///
/// Only `email`, `computer` and `consent_version` are required. All other fields are
/// optional first-touch attribution / client context; empty strings are treated as
/// absent. Attribution is only stored on the first signup for an email.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct JoinWaitlistRequest {
    /// Email address. Trimmed and lowercased before storage.
    /// Defaults to empty when missing so validation (not deserialisation) reports it.
    #[serde(default)]
    pub email: String,
    /// `"mac" | "linux" | "windows"`. Required; `Option` only so a missing value is
    /// reported by validation with a clear message.
    #[serde(default)]
    pub computer: Option<WaitlistComputer>,
    /// Identifier of the form/consent wording the person agreed to.
    /// Allowed characters: ASCII letters, digits, `.`, `_`, `-`.
    #[serde(default)]
    pub consent_version: String,
    #[serde(default)]
    pub utm_source: Option<String>,
    #[serde(default)]
    pub utm_medium: Option<String>,
    #[serde(default)]
    pub utm_campaign: Option<String>,
    #[serde(default)]
    pub utm_content: Option<String>,
    #[serde(default)]
    pub utm_term: Option<String>,
    /// External referrer URL (`document.referrer` when it is another site).
    /// Must be `http(s)://…`; the query string, fragment and any userinfo are removed.
    #[serde(default)]
    pub referrer: Option<String>,
    /// Path of the page the person first landed on, e.g. `/waitlist`.
    /// Must start with `/`; the query string and fragment are removed.
    #[serde(default)]
    pub landing_path: Option<String>,
    /// Browser user agent (`navigator.userAgent`).
    #[serde(default)]
    pub user_agent: Option<String>,
    /// Preferred language tag (`navigator.language`), e.g. `en-GB`.
    #[serde(default)]
    pub language: Option<String>,
}

/// Response of `POST /api/waitlist/signup`.
///
/// Deliberately identical for a new signup and a repeat signup so the endpoint cannot
/// be used to discover whether an email is already on the list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JoinWaitlistResponse {
    /// Always `true` on HTTP 200.
    pub accepted: bool,
}

/// Why a [`JoinWaitlistRequest`] was rejected.
///
/// Messages never echo the submitted values (in particular never the email), so they
/// are safe to log and to return to the client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WaitlistValidationError {
    /// The email is empty, malformed or too long.
    InvalidEmail,
    /// `computer` was not provided.
    MissingComputer,
    /// `consent_version` is empty, too long or has disallowed characters.
    InvalidConsentVersion,
    /// An optional field is too long, contains control characters or is malformed.
    InvalidField { field: &'static str, max_len: usize },
}

impl std::fmt::Display for WaitlistValidationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WaitlistValidationError::InvalidEmail => {
                write!(
                    f,
                    "email must be a valid address of at most {WAITLIST_EMAIL_MAX_LEN} characters"
                )
            }
            WaitlistValidationError::MissingComputer => {
                f.write_str("computer is required (mac, linux or windows)")
            }
            WaitlistValidationError::InvalidConsentVersion => write!(
                f,
                "consent_version is required: 1-{WAITLIST_CONSENT_VERSION_MAX_LEN} characters of A-Z, a-z, 0-9, '.', '_' or '-'"
            ),
            WaitlistValidationError::InvalidField { field, max_len } => write!(
                f,
                "{field} is invalid: at most {max_len} characters, no control characters"
            ),
        }
    }
}

impl std::error::Error for WaitlistValidationError {}

/// A waitlist signup that passed [`JoinWaitlistRequest::validate`].
///
/// Fields are private so the only way to build one is through validation; the server
/// repository accepts nothing else. Optional fields are `None` when absent or empty.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedWaitlistSignup {
    email: String,
    computer: WaitlistComputer,
    consent_version: String,
    utm_source: Option<String>,
    utm_medium: Option<String>,
    utm_campaign: Option<String>,
    utm_content: Option<String>,
    utm_term: Option<String>,
    referrer: Option<String>,
    landing_path: Option<String>,
    user_agent: Option<String>,
    language: Option<String>,
}

impl ValidatedWaitlistSignup {
    /// Normalised (trimmed, lowercased) email. Never log this.
    pub fn email(&self) -> &str {
        &self.email
    }
    pub fn computer(&self) -> WaitlistComputer {
        self.computer
    }
    pub fn consent_version(&self) -> &str {
        &self.consent_version
    }
    pub fn utm_source(&self) -> Option<&str> {
        self.utm_source.as_deref()
    }
    pub fn utm_medium(&self) -> Option<&str> {
        self.utm_medium.as_deref()
    }
    pub fn utm_campaign(&self) -> Option<&str> {
        self.utm_campaign.as_deref()
    }
    pub fn utm_content(&self) -> Option<&str> {
        self.utm_content.as_deref()
    }
    pub fn utm_term(&self) -> Option<&str> {
        self.utm_term.as_deref()
    }
    /// Referrer without query string, fragment or userinfo.
    pub fn referrer(&self) -> Option<&str> {
        self.referrer.as_deref()
    }
    /// Landing path without query string or fragment.
    pub fn landing_path(&self) -> Option<&str> {
        self.landing_path.as_deref()
    }
    pub fn user_agent(&self) -> Option<&str> {
        self.user_agent.as_deref()
    }
    pub fn language(&self) -> Option<&str> {
        self.language.as_deref()
    }
}

impl JoinWaitlistRequest {
    /// Validates and normalises the request into a [`ValidatedWaitlistSignup`].
    ///
    /// Over-long or malformed values are rejected rather than truncated so stored data
    /// is never silently altered; the form can pre-check with the exported limits.
    pub fn validate(&self) -> Result<ValidatedWaitlistSignup, WaitlistValidationError> {
        let email = normalize_email(&self.email).ok_or(WaitlistValidationError::InvalidEmail)?;
        let computer = self
            .computer
            .ok_or(WaitlistValidationError::MissingComputer)?;
        let consent_version = normalize_consent_version(&self.consent_version)
            .ok_or(WaitlistValidationError::InvalidConsentVersion)?;

        Ok(ValidatedWaitlistSignup {
            email,
            computer,
            consent_version,
            utm_source: optional_text(&self.utm_source, "utm_source", WAITLIST_UTM_MAX_LEN)?,
            utm_medium: optional_text(&self.utm_medium, "utm_medium", WAITLIST_UTM_MAX_LEN)?,
            utm_campaign: optional_text(&self.utm_campaign, "utm_campaign", WAITLIST_UTM_MAX_LEN)?,
            utm_content: optional_text(&self.utm_content, "utm_content", WAITLIST_UTM_MAX_LEN)?,
            utm_term: optional_text(&self.utm_term, "utm_term", WAITLIST_UTM_MAX_LEN)?,
            referrer: normalize_referrer(&self.referrer)?,
            landing_path: normalize_landing_path(&self.landing_path)?,
            user_agent: optional_text(&self.user_agent, "user_agent", WAITLIST_USER_AGENT_MAX_LEN)?,
            language: normalize_language(&self.language)?,
        })
    }
}

/// Trims and lowercases an email and checks it is a plausible ASCII address.
///
/// This is intentionally stricter than RFC 5322 (no quoted local parts, no IP-literal
/// domains, ASCII only): the goal is a deliverable address that deduplicates reliably,
/// not full RFC coverage. Returns `None` when invalid.
pub fn normalize_email(raw: &str) -> Option<String> {
    let email = raw.trim().to_ascii_lowercase();
    if email.is_empty() || email.len() > WAITLIST_EMAIL_MAX_LEN || !email.is_ascii() {
        return None;
    }
    // Exactly one '@' with a non-empty local part and domain on either side.
    let (local, domain) = email.split_once('@')?;
    if domain.contains('@') {
        return None;
    }
    if !is_valid_email_local(local) || !is_valid_email_domain(domain) {
        return None;
    }
    Some(email)
}

/// Local part: 1-64 chars of RFC 5322 `atext` plus dots, no leading/trailing/double dot.
fn is_valid_email_local(local: &str) -> bool {
    const ATEXT_SPECIALS: &str = "!#$%&'*+/=?^_`{|}~-";
    !local.is_empty()
        && local.len() <= WAITLIST_EMAIL_LOCAL_MAX_LEN
        && !local.starts_with('.')
        && !local.ends_with('.')
        && !local.contains("..")
        && local
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || ATEXT_SPECIALS.contains(c))
}

/// Domain: at least two dot-separated labels of `[a-z0-9-]`, no label starting or
/// ending with `-`, and an alphabetic top-level label of 2+ chars (rejects `a@b`,
/// `a@1.2.3.4` and `a@localhost`).
fn is_valid_email_domain(domain: &str) -> bool {
    let labels: Vec<&str> = domain.split('.').collect();
    if labels.len() < 2 {
        return false;
    }
    let labels_ok = labels.iter().all(|label| {
        !label.is_empty()
            && label.len() <= WAITLIST_EMAIL_DOMAIN_LABEL_MAX_LEN
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    });
    let tld_ok = labels
        .last()
        .is_some_and(|tld| tld.len() >= 2 && tld.chars().all(|c| c.is_ascii_alphabetic()));
    labels_ok && tld_ok
}

/// Consent version: trimmed, 1-32 chars of `[A-Za-z0-9._-]`. Returns `None` when invalid.
fn normalize_consent_version(raw: &str) -> Option<String> {
    let v = raw.trim();
    let ok = !v.is_empty()
        && v.len() <= WAITLIST_CONSENT_VERSION_MAX_LEN
        && v.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-');
    ok.then(|| v.to_string())
}

/// Trims an optional free-text value. Empty → `None`. Rejects values longer than
/// `max_len` characters or containing control characters (log/CSV injection guard).
fn optional_text(
    raw: &Option<String>,
    field: &'static str,
    max_len: usize,
) -> Result<Option<String>, WaitlistValidationError> {
    let Some(value) = raw.as_deref().map(str::trim).filter(|v| !v.is_empty()) else {
        return Ok(None);
    };
    if value.chars().count() > max_len || value.chars().any(char::is_control) {
        return Err(WaitlistValidationError::InvalidField { field, max_len });
    }
    Ok(Some(value.to_string()))
}

/// Removes everything from the first `?` or `#` onwards.
fn strip_query_and_fragment(value: &str) -> &str {
    match value.find(['?', '#']) {
        Some(idx) => &value[..idx],
        None => value,
    }
}

/// Normalises the external referrer: must be an `http://` or `https://` URL with a
/// host. Query string, fragment and userinfo (`user:pass@`) are removed so no
/// search terms, tokens or credentials are stored. The length cap applies after
/// stripping.
fn normalize_referrer(raw: &Option<String>) -> Result<Option<String>, WaitlistValidationError> {
    const FIELD: &str = "referrer";
    let err = WaitlistValidationError::InvalidField {
        field: FIELD,
        max_len: WAITLIST_REFERRER_MAX_LEN,
    };
    let Some(value) = raw.as_deref().map(str::trim).filter(|v| !v.is_empty()) else {
        return Ok(None);
    };
    if value.chars().any(char::is_control) {
        return Err(err);
    }
    let stripped = strip_query_and_fragment(value);
    let lower = stripped.to_ascii_lowercase();
    let scheme_len = if lower.starts_with("https://") {
        "https://".len()
    } else if lower.starts_with("http://") {
        "http://".len()
    } else {
        return Err(err);
    };
    let (scheme, rest) = stripped.split_at(scheme_len);
    // Authority runs until the first '/'; drop any userinfo before the last '@'.
    let (authority, path) = match rest.find('/') {
        Some(idx) => rest.split_at(idx),
        None => (rest, ""),
    };
    let host = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    if host.is_empty() || host.contains(char::is_whitespace) {
        return Err(err);
    }
    let normalized = format!("{}{host}{path}", scheme.to_ascii_lowercase());
    if normalized.chars().count() > WAITLIST_REFERRER_MAX_LEN {
        return Err(err);
    }
    Ok(Some(normalized))
}

/// Normalises the landing path: must start with `/` (a path, not a full URL);
/// query string and fragment are removed before the length cap is applied.
fn normalize_landing_path(raw: &Option<String>) -> Result<Option<String>, WaitlistValidationError> {
    let err = WaitlistValidationError::InvalidField {
        field: "landing_path",
        max_len: WAITLIST_LANDING_PATH_MAX_LEN,
    };
    let Some(value) = raw.as_deref().map(str::trim).filter(|v| !v.is_empty()) else {
        return Ok(None);
    };
    let path = strip_query_and_fragment(value);
    if !path.starts_with('/')
        || path.starts_with("//")
        || path.chars().count() > WAITLIST_LANDING_PATH_MAX_LEN
        || path.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(err);
    }
    Ok(Some(path.to_string()))
}

/// Normalises the preferred language tag: 1-35 chars of `[A-Za-z0-9-]` (BCP 47 shape).
fn normalize_language(raw: &Option<String>) -> Result<Option<String>, WaitlistValidationError> {
    let Some(value) = raw.as_deref().map(str::trim).filter(|v| !v.is_empty()) else {
        return Ok(None);
    };
    if value.len() > WAITLIST_LANGUAGE_MAX_LEN
        || !value.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    {
        return Err(WaitlistValidationError::InvalidField {
            field: "language",
            max_len: WAITLIST_LANGUAGE_MAX_LEN,
        });
    }
    Ok(Some(value.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A minimal request that passes validation; tests tweak one field at a time.
    fn valid_request() -> JoinWaitlistRequest {
        JoinWaitlistRequest {
            email: "Person@Example.com".into(),
            computer: Some(WaitlistComputer::Windows),
            consent_version: "2026-12-04".into(),
            ..Default::default()
        }
    }

    // ── computer enum ────────────────────────────────────────────────

    /// The wire format and the DB CHECK constraint both use lowercase names;
    /// Display/FromStr/serde must all agree so stored rows parse back.
    #[test]
    fn computer_round_trips_through_str_and_serde() {
        for c in [
            WaitlistComputer::Mac,
            WaitlistComputer::Linux,
            WaitlistComputer::Windows,
        ] {
            assert_eq!(c.as_str().parse::<WaitlistComputer>(), Ok(c));
            let json = serde_json::to_string(&c).unwrap();
            assert_eq!(json, format!("\"{}\"", c.as_str()));
        }
        assert!("Windows".parse::<WaitlistComputer>().is_err());
        assert!(serde_json::from_str::<WaitlistComputer>("\"bsd\"").is_err());
    }

    // ── happy path / normalisation ───────────────────────────────────

    /// Email is trimmed and lowercased so `Person@Example.com` and
    /// ` person@example.com ` deduplicate to the same row.
    #[test]
    fn validate_normalises_email_and_keeps_required_fields() {
        let mut req = valid_request();
        req.email = "  Person@Example.COM \n".into();
        let v = req.validate().unwrap();
        assert_eq!(v.email(), "person@example.com");
        assert_eq!(v.computer(), WaitlistComputer::Windows);
        assert_eq!(v.consent_version(), "2026-12-04");
        assert_eq!(v.utm_source(), None);
        assert_eq!(v.referrer(), None);
    }

    /// Empty or whitespace-only optional values are stored as NULL, not "".
    #[test]
    fn validate_treats_blank_optionals_as_absent() {
        let mut req = valid_request();
        req.utm_source = Some("   ".into());
        req.referrer = Some("".into());
        req.landing_path = Some(" ".into());
        req.language = Some("".into());
        let v = req.validate().unwrap();
        assert_eq!(v.utm_source(), None);
        assert_eq!(v.referrer(), None);
        assert_eq!(v.landing_path(), None);
        assert_eq!(v.language(), None);
    }

    /// All optional attribution/context fields are kept (trimmed) when valid.
    #[test]
    fn validate_keeps_valid_attribution() {
        let mut req = valid_request();
        req.utm_source = Some(" hn ".into());
        req.utm_medium = Some("social".into());
        req.utm_campaign = Some("launch-hook-2".into());
        req.utm_content = Some("headline a".into());
        req.utm_term = Some("backup".into());
        req.user_agent = Some("Mozilla/5.0 (Macintosh)".into());
        req.language = Some("en-GB".into());
        req.landing_path = Some("/waitlist".into());
        let v = req.validate().unwrap();
        assert_eq!(v.utm_source(), Some("hn"));
        assert_eq!(v.utm_medium(), Some("social"));
        assert_eq!(v.utm_campaign(), Some("launch-hook-2"));
        assert_eq!(v.utm_content(), Some("headline a"));
        assert_eq!(v.utm_term(), Some("backup"));
        assert_eq!(v.user_agent(), Some("Mozilla/5.0 (Macintosh)"));
        assert_eq!(v.language(), Some("en-GB"));
        assert_eq!(v.landing_path(), Some("/waitlist"));
    }

    // ── email rules ──────────────────────────────────────────────────

    #[test]
    fn normalize_email_accepts_common_addresses() {
        assert_eq!(
            normalize_email("a.b+tag@mail.example.co.uk").as_deref(),
            Some("a.b+tag@mail.example.co.uk")
        );
        assert_eq!(
            normalize_email("x_y-z@sub-domain.io").as_deref(),
            Some("x_y-z@sub-domain.io")
        );
    }

    /// Each of these is malformed in a way that matters for deliverability or
    /// deduplication (or is an injection attempt) and must be rejected.
    #[test]
    fn normalize_email_rejects_malformed_addresses() {
        let bad = [
            "",
            "   ",
            "plainaddress",
            "@example.com",
            "person@",
            "a@@example.com",
            "a@b@example.com",
            "a@localhost",
            "a@1.2.3.4",
            "a@example.c",
            ".a@example.com",
            "a.@example.com",
            "a..b@example.com",
            "a b@example.com",
            "a@exa mple.com",
            "a@-example.com",
            "a@example-.com",
            "a@example..com",
            "\"quoted\"@example.com",
            "a@example.com\r\nBcc: x@y.com",
            "pérson@example.com",
            "a@exämple.com",
        ];
        for email in bad {
            assert_eq!(normalize_email(email), None, "should reject {email:?}");
        }
    }

    /// Length caps: 64-char local part and 254-char total are the RFC limits.
    #[test]
    fn normalize_email_enforces_length_limits() {
        let local_ok = "a".repeat(64);
        assert!(normalize_email(&format!("{local_ok}@example.com")).is_some());
        let local_long = "a".repeat(65);
        assert!(normalize_email(&format!("{local_long}@example.com")).is_none());

        // Build a domain of 63-char labels that pushes the total past 254.
        let label = "b".repeat(63);
        let long_domain = format!("{label}.{label}.{label}.{label}.com");
        assert!(normalize_email(&format!("a@{long_domain}")).is_none());
        let long_label = "c".repeat(64);
        assert!(normalize_email(&format!("a@{long_label}.com")).is_none());
    }

    #[test]
    fn validate_rejects_bad_email_without_echoing_it() {
        let mut req = valid_request();
        req.email = "secret-not-an-email".into();
        let err = req.validate().unwrap_err();
        assert_eq!(err, WaitlistValidationError::InvalidEmail);
        // The error message must never contain the submitted value.
        assert!(!err.to_string().contains("secret-not-an-email"));
    }

    // ── required fields ──────────────────────────────────────────────

    #[test]
    fn validate_requires_computer() {
        let mut req = valid_request();
        req.computer = None;
        assert_eq!(
            req.validate().unwrap_err(),
            WaitlistValidationError::MissingComputer
        );
    }

    #[test]
    fn validate_checks_consent_version() {
        for bad in ["", "  ", "v1 beta", "v1;drop", &"x".repeat(33)] {
            let mut req = valid_request();
            req.consent_version = bad.to_string();
            assert_eq!(
                req.validate().unwrap_err(),
                WaitlistValidationError::InvalidConsentVersion,
                "should reject {bad:?}"
            );
        }
        let mut req = valid_request();
        req.consent_version = " v1.2_b-3 ".into();
        assert_eq!(req.validate().unwrap().consent_version(), "v1.2_b-3");
    }

    // ── optional field caps ──────────────────────────────────────────

    /// Limits are in characters (not bytes) so non-ASCII campaign names are not
    /// penalised; exactly-at-limit passes, one over fails.
    #[test]
    fn utm_fields_are_length_capped_in_characters() {
        let mut req = valid_request();
        req.utm_campaign = Some("é".repeat(WAITLIST_UTM_MAX_LEN));
        assert!(req.validate().is_ok());
        req.utm_campaign = Some("é".repeat(WAITLIST_UTM_MAX_LEN + 1));
        assert_eq!(
            req.validate().unwrap_err(),
            WaitlistValidationError::InvalidField {
                field: "utm_campaign",
                max_len: WAITLIST_UTM_MAX_LEN
            }
        );
    }

    /// Control characters (newlines, NUL, escape) are rejected to stop log and
    /// spreadsheet injection via stored attribution.
    #[test]
    fn optional_text_rejects_control_characters() {
        for bad in ["a\nb", "a\u{0}b", "a\u{1b}[31mb"] {
            let mut req = valid_request();
            req.utm_source = Some(bad.into());
            assert!(req.validate().is_err(), "should reject {bad:?}");
        }
    }

    #[test]
    fn user_agent_is_length_capped() {
        let mut req = valid_request();
        req.user_agent = Some("u".repeat(WAITLIST_USER_AGENT_MAX_LEN + 1));
        assert!(matches!(
            req.validate(),
            Err(WaitlistValidationError::InvalidField {
                field: "user_agent",
                ..
            })
        ));
    }

    #[test]
    fn language_must_look_like_a_bcp47_tag() {
        let mut req = valid_request();
        req.language = Some("zh-Hant-TW".into());
        assert_eq!(req.validate().unwrap().language(), Some("zh-Hant-TW"));
        for bad in ["en_GB", "en;q=0.9", &"a".repeat(36)] {
            req.language = Some(bad.to_string());
            assert!(req.validate().is_err(), "should reject {bad:?}");
        }
    }

    // ── referrer ─────────────────────────────────────────────────────

    /// Query strings and fragments can carry search terms or tokens; they are
    /// always stripped before storage.
    #[test]
    fn referrer_strips_query_and_fragment() {
        let mut req = valid_request();
        req.referrer = Some("https://news.ycombinator.com/item?id=123#comments".into());
        assert_eq!(
            req.validate().unwrap().referrer(),
            Some("https://news.ycombinator.com/item")
        );
        req.referrer = Some("https://www.google.com/?q=backup+tool".into());
        assert_eq!(
            req.validate().unwrap().referrer(),
            Some("https://www.google.com/")
        );
        req.referrer = Some("https://t.co#frag".into());
        assert_eq!(req.validate().unwrap().referrer(), Some("https://t.co"));
    }

    /// Credentials embedded as `user:pass@host` must never be stored.
    #[test]
    fn referrer_drops_userinfo_and_lowercases_scheme() {
        let mut req = valid_request();
        req.referrer = Some("HTTPS://user:secret@example.com/path?x=1".into());
        assert_eq!(
            req.validate().unwrap().referrer(),
            Some("https://example.com/path")
        );
    }

    #[test]
    fn referrer_rejects_non_http_and_malformed_values() {
        for bad in [
            "javascript:alert(1)",
            "ftp://example.com",
            "example.com/page",
            "https://",
            "https:///path",
            "https://user@/path",
            "https://exa mple.com",
            "https://example.com/\npath",
        ] {
            let mut req = valid_request();
            req.referrer = Some(bad.into());
            assert!(req.validate().is_err(), "should reject {bad:?}");
        }
    }

    /// The cap applies after stripping, so a long tracking query does not cause
    /// an otherwise-fine referrer to be rejected.
    #[test]
    fn referrer_length_cap_applies_after_stripping() {
        let mut req = valid_request();
        let long_query = "q".repeat(5000);
        req.referrer = Some(format!("https://example.com/a?{long_query}"));
        assert_eq!(
            req.validate().unwrap().referrer(),
            Some("https://example.com/a")
        );

        let long_path = "p".repeat(WAITLIST_REFERRER_MAX_LEN);
        req.referrer = Some(format!("https://example.com/{long_path}"));
        assert!(req.validate().is_err());
    }

    // ── landing path ─────────────────────────────────────────────────

    #[test]
    fn landing_path_strips_query_and_requires_leading_slash() {
        let mut req = valid_request();
        req.landing_path = Some("/waitlist?utm_source=hn#form".into());
        assert_eq!(req.validate().unwrap().landing_path(), Some("/waitlist"));
        req.landing_path = Some("/?utm_source=hn".into());
        assert_eq!(req.validate().unwrap().landing_path(), Some("/"));
        for bad in [
            "waitlist",
            "https://trycloudless.io/waitlist",
            "//evil.example/x",
            "/a b",
        ] {
            req.landing_path = Some(bad.into());
            assert!(req.validate().is_err(), "should reject {bad:?}");
        }
        req.landing_path = Some(format!("/{}", "p".repeat(WAITLIST_LANDING_PATH_MAX_LEN)));
        assert!(req.validate().is_err());
    }

    // ── wire format ──────────────────────────────────────────────────

    /// The web form may omit every optional field; deserialisation must accept that.
    #[test]
    fn request_deserialises_with_only_required_fields() {
        let req: JoinWaitlistRequest = serde_json::from_str(
            r#"{"email":"a@example.com","computer":"linux","consent_version":"v1"}"#,
        )
        .unwrap();
        assert_eq!(req.computer, Some(WaitlistComputer::Linux));
        assert!(req.utm_source.is_none());
        assert!(req.validate().is_ok());
    }

    /// An unknown computer value is rejected at deserialisation time.
    #[test]
    fn request_rejects_unknown_computer() {
        let res = serde_json::from_str::<JoinWaitlistRequest>(
            r#"{"email":"a@example.com","computer":"amiga","consent_version":"v1"}"#,
        );
        assert!(res.is_err());
    }

    #[test]
    fn response_shape_is_stable() {
        let json = serde_json::to_string(&JoinWaitlistResponse { accepted: true }).unwrap();
        assert_eq!(json, r#"{"accepted":true}"#);
    }
}
