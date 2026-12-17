//! Dropbox OAuth2 PKCE flow for the desktop app (preview).
//!
//! The app is a public client: only the app key is shipped, never an app
//! secret. `token_access_type=offline` returns a long-lived refresh token,
//! which is returned here for immediate client-side encryption with the DEK;
//! the CloudLess server never receives plaintext Dropbox tokens.
//!
//! Dropbox matches the redirect URI exactly and documents no loopback port
//! wildcard, so the listener binds the fixed port of the registered URI
//! (default `http://localhost:3000/api/storage/dropbox/callback`).
//! Design notes: `docs/engineering/dropbox-design.md`.

use api_types::remote_storage::DropboxCredentials;
use serde::Deserialize;

use crate::error::{TauriError, TauriResult};
use crate::oauth_flow::{
    bind_loopback, pkce_challenge, random_url_safe, urlencoded, wait_for_oauth_callback,
    LoopbackRedirectUri, OAuthFlowGuard, OAUTH_CALLBACK_TIMEOUT,
};

const AUTHORIZE_URL: &str = "https://www.dropbox.com/oauth2/authorize";
const TOKEN_URL: &str = "https://api.dropboxapi.com/oauth2/token";
const API_BASE: &str = "https://api.dropboxapi.com/2";
/// Least-privilege scopes for an App folder app (see the design doc).
pub const DROPBOX_SCOPE: &str =
    "account_info.read files.metadata.read files.content.read files.content.write";
const LOOPBACK_CALLBACK_PATH: &str = "/api/storage/dropbox/callback";
/// Redirect URI used when `DROPBOX_REDIRECT_URI` is not set. It must be
/// registered on the Dropbox app console.
pub const DEFAULT_DROPBOX_REDIRECT_URI: &str = "http://localhost:3000/api/storage/dropbox/callback";
/// Provider label in user-facing errors.
const PROVIDER: &str = "Dropbox";

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default)]
    account_id: Option<String>,
}

/// The parts of `users/get_current_account` we keep.
#[derive(Deserialize)]
struct DropboxAccount {
    account_id: String,
    #[serde(default)]
    email: Option<String>,
}

/// The `error` code of an OAuth error body; the rest is never shown or logged.
#[derive(Deserialize)]
struct OAuthError {
    #[serde(default)]
    error: Option<String>,
}

/// The `error_summary` of a Dropbox API error body.
#[derive(Deserialize)]
struct ApiError {
    #[serde(default)]
    error_summary: Option<String>,
}

/// Runs the Dropbox OAuth2 PKCE authorization flow and returns credentials
/// with the refresh token and the account identity (id + email).
pub async fn dropbox_oauth_flow(
    app: &tauri::AppHandle,
    app_key: &str,
    redirect_uri: &str,
    flow: &OAuthFlowGuard,
) -> TauriResult<DropboxCredentials> {
    let redirect = parse_redirect_uri(redirect_uri)?;
    let port = redirect.registered_port.ok_or_else(|| {
        TauriError::from("DROPBOX_REDIRECT_URI must include the registered port.")
    })?;
    let code_verifier = random_url_safe(64);
    let code_challenge = pkce_challenge(&code_verifier);
    let state = random_url_safe(32);

    let listener = bind_loopback(("127.0.0.1", port)).await?;
    let runtime_redirect_uri = redirect.runtime_uri(port)?;
    let auth_url = build_authorization_url(
        AUTHORIZE_URL,
        app_key,
        &runtime_redirect_uri,
        &state,
        &code_challenge,
    );

    flow.set_auth_url(&auth_url);
    use tauri_plugin_opener::OpenerExt;
    app.opener()
        .open_url(&auth_url, None::<&str>)
        .map_err(|e| TauriError::from(format!("Failed to open browser: {}", e)))?;

    let expected_state = state.clone();
    let cancel = flow.cancel_token();
    let (auth_code, _) = tokio::task::spawn_blocking(move || {
        wait_for_oauth_callback(
            listener,
            &expected_state,
            PROVIDER,
            OAUTH_CALLBACK_TIMEOUT,
            &cancel,
        )
    })
    .await
    .map_err(|e| TauriError::from(format!("OAuth callback task failed: {}", e)))??;

    let http = reqwest::Client::new();
    let token_resp = http
        .post(TOKEN_URL)
        .form(&[
            ("code", auth_code.as_str()),
            ("grant_type", "authorization_code"),
            ("code_verifier", code_verifier.as_str()),
            ("client_id", app_key),
            ("redirect_uri", runtime_redirect_uri.as_str()),
        ])
        .send()
        .await
        .map_err(|e| TauriError::from(format!("Dropbox token exchange request failed: {}", e)))?;

    if !token_resp.status().is_success() {
        let status = token_resp.status();
        let body = token_resp.text().await.unwrap_or_default();
        return Err(TauriError::from(token_exchange_error(status, &body)));
    }

    let tokens: TokenResponse = token_resp
        .json()
        .await
        .map_err(|e| TauriError::from(format!("Failed to parse Dropbox token response: {}", e)))?;
    let refresh_token = tokens.refresh_token.ok_or_else(|| {
        TauriError::from("Dropbox returned no refresh token (token_access_type=offline missing).")
    })?;

    let account = fetch_current_account(&http, &tokens.access_token).await?;
    if tokens
        .account_id
        .as_deref()
        .is_some_and(|id| id != account.account_id)
    {
        return Err(TauriError::from(
            "Dropbox returned inconsistent account ids. Try connecting again.",
        ));
    }
    verify_app_folder_access(&http, &tokens.access_token).await?;

    Ok(DropboxCredentials {
        app_key: app_key.to_string(),
        refresh_token,
        dropbox_account_id: Some(account.account_id),
        dropbox_account_email: account.email,
    })
}

/// Validates the Dropbox loopback redirect URI (`DROPBOX_REDIRECT_URI`).
fn parse_redirect_uri(raw: &str) -> TauriResult<LoopbackRedirectUri> {
    crate::oauth_flow::parse_loopback_redirect_uri(
        raw,
        "DROPBOX_REDIRECT_URI",
        LOOPBACK_CALLBACK_PATH,
    )
}

/// Builds the Dropbox authorize URL: code flow, PKCE S256, offline access
/// (refresh token), least-privilege scopes, and `force_reapprove` so the user
/// can pick the account on reconnect.
fn build_authorization_url(
    authorize_url: &str,
    app_key: &str,
    redirect_uri: &str,
    state: &str,
    code_challenge: &str,
) -> String {
    format!(
        "{}?client_id={}&response_type=code&redirect_uri={}&token_access_type=offline\
         &scope={}&state={}&code_challenge={}&code_challenge_method=S256&force_reapprove=true",
        authorize_url,
        urlencoded(app_key),
        urlencoded(redirect_uri),
        urlencoded(DROPBOX_SCOPE),
        urlencoded(state),
        urlencoded(code_challenge),
    )
}

/// A report-safe token-exchange error: status plus the OAuth error code only.
fn token_exchange_error(status: reqwest::StatusCode, body: &str) -> String {
    let code = serde_json::from_str::<OAuthError>(body)
        .ok()
        .and_then(|e| e.error)
        .filter(|c| !c.contains('<'))
        .unwrap_or_default();
    if code.is_empty() {
        format!("Dropbox token exchange failed ({}).", status)
    } else {
        format!("Dropbox token exchange failed ({}): {}", status, code)
    }
}

/// A report-safe API error: status plus a capped `error_summary`, no HTML.
fn api_error_message(what: &str, status: reqwest::StatusCode, body: &str) -> String {
    let summary: String = serde_json::from_str::<ApiError>(body)
        .ok()
        .and_then(|e| e.error_summary)
        .filter(|s| !s.contains('<'))
        .unwrap_or_default()
        .chars()
        .take(160)
        .collect();
    if summary.is_empty() {
        format!("Dropbox {} failed ({}).", what, status)
    } else {
        format!("Dropbox {} failed ({}): {}", what, status, summary)
    }
}

/// Fetches the account id and email used for the same-account check on reconnect.
async fn fetch_current_account(
    http: &reqwest::Client,
    access_token: &str,
) -> TauriResult<DropboxAccount> {
    let resp = http
        .post(format!("{}/users/get_current_account", API_BASE))
        .bearer_auth(access_token)
        .send()
        .await
        .map_err(|e| TauriError::from(format!("Failed to fetch Dropbox account: {}", e)))?;
    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        return Err(TauriError::from(api_error_message(
            "account lookup",
            status,
            &body,
        )));
    }
    resp.json::<DropboxAccount>()
        .await
        .map_err(|e| TauriError::from(format!("Failed to parse Dropbox account: {}", e)))
}

/// Lists the app folder root once, so a missing files scope fails at connect
/// time instead of during the first backup.
async fn verify_app_folder_access(http: &reqwest::Client, access_token: &str) -> TauriResult<()> {
    let resp = http
        .post(format!("{}/files/list_folder", API_BASE))
        .bearer_auth(access_token)
        .json(&serde_json::json!({ "path": "", "limit": 1 }))
        .send()
        .await
        .map_err(|e| TauriError::from(format!("Failed to verify Dropbox app folder: {}", e)))?;
    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        return Err(TauriError::from(api_error_message(
            "app folder check",
            status,
            &body,
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::oauth_flow::parse_callback_path;

    /// The authorize URL asks for the code flow with PKCE S256, offline access
    /// (refresh token) and exactly the least-privilege scopes; no secret.
    #[test]
    fn authorization_url_contains_required_parameters() {
        let url = build_authorization_url(
            AUTHORIZE_URL,
            "app-key",
            DEFAULT_DROPBOX_REDIRECT_URI,
            "state",
            "challenge",
        );
        assert!(url.starts_with("https://www.dropbox.com/oauth2/authorize?"));
        assert!(url.contains("client_id=app-key"));
        assert!(url.contains("response_type=code"));
        assert!(url.contains("token_access_type=offline"));
        assert!(url.contains("code_challenge=challenge"));
        assert!(url.contains("code_challenge_method=S256"));
        assert!(url.contains(
            "scope=account_info.read+files.metadata.read+files.content.read+files.content.write"
        ));
        assert!(url.contains(
            "redirect_uri=http%3A%2F%2Flocalhost%3A3000%2Fapi%2Fstorage%2Fdropbox%2Fcallback"
        ));
        assert!(!url.contains("secret"));
    }

    /// The user pressing Cancel on the Dropbox consent page redirects with
    /// `error=access_denied`: reported as a denied authorization.
    #[test]
    fn cancelled_consent_is_reported() {
        let err = parse_callback_path(
            "/api/storage/dropbox/callback?error=access_denied&error_description=The+user+chose+not+to+give+your+app+access&state=s",
            "s",
            PROVIDER,
        )
        .expect_err("denied");
        assert!(err
            .to_string()
            .contains("Dropbox authorization denied: access_denied"));
    }

    /// A redirect without a code or a state, or with a foreign state, never
    /// reaches the token exchange.
    #[test]
    fn missing_code_or_state_is_rejected() {
        assert!(parse_callback_path("/cb?state=s", "s", PROVIDER).is_err());
        assert!(parse_callback_path("/cb?code=c", "s", PROVIDER).is_err());
        assert!(parse_callback_path("/cb?code=c&state=evil", "s", PROVIDER).is_err());
        let (code, _) = parse_callback_path("/cb?code=c&state=s", "s", PROVIDER).expect("ok");
        assert_eq!(code, "c");
    }

    /// The default redirect URI is valid and keeps its fixed port; other paths,
    /// hosts and https are rejected with the setting's name.
    #[test]
    fn redirect_uri_validation() {
        let parsed = parse_redirect_uri(DEFAULT_DROPBOX_REDIRECT_URI).expect("default ok");
        assert_eq!(parsed.registered_port, Some(3000));
        assert_eq!(
            parsed.runtime_uri(3000).expect("uri"),
            DEFAULT_DROPBOX_REDIRECT_URI
        );
        for bad in [
            "http://localhost:3000/api/storage/onedrive/callback",
            "https://localhost:3000/api/storage/dropbox/callback",
            "http://example.com:3000/api/storage/dropbox/callback",
        ] {
            let err = parse_redirect_uri(bad).expect_err(bad);
            assert!(err.to_string().contains("DROPBOX_REDIRECT_URI"));
        }
        // A URI without a port parses but has no fixed port; the flow refuses it.
        assert_eq!(
            parse_redirect_uri("http://localhost/api/storage/dropbox/callback")
                .expect("parses")
                .registered_port,
            None
        );
    }

    /// Token and account responses parse; extra fields are ignored.
    #[test]
    fn token_and_account_responses_parse() {
        let t: TokenResponse = serde_json::from_str(
            r#"{"access_token":"a","token_type":"bearer","expires_in":14400,
                "refresh_token":"r","scope":"x","uid":"1","account_id":"dbid:1"}"#,
        )
        .expect("token");
        assert_eq!(t.refresh_token.as_deref(), Some("r"));
        assert_eq!(t.account_id.as_deref(), Some("dbid:1"));
        let a: DropboxAccount = serde_json::from_str(
            r#"{"account_id":"dbid:1","email":"p@example.com","name":{"display_name":"P"}}"#,
        )
        .expect("account");
        assert_eq!(a.account_id, "dbid:1");
        assert_eq!(a.email.as_deref(), Some("p@example.com"));
    }

    /// Error messages carry the status and the error code/summary only; HTML
    /// bodies and descriptions are dropped.
    #[test]
    fn error_messages_are_report_safe() {
        let s = reqwest::StatusCode::BAD_REQUEST;
        assert_eq!(
            token_exchange_error(
                s,
                r#"{"error":"invalid_grant","error_description":"code doesn't exist"}"#
            ),
            "Dropbox token exchange failed (400 Bad Request): invalid_grant"
        );
        assert_eq!(
            token_exchange_error(s, "<html>bad</html>"),
            "Dropbox token exchange failed (400 Bad Request)."
        );
        let m = api_error_message(
            "app folder check",
            reqwest::StatusCode::UNAUTHORIZED,
            r#"{"error_summary":"missing_scope/.."}"#,
        );
        assert!(m.ends_with("missing_scope/.."));
        assert!(!api_error_message("x", s, "<html>").contains('<'));
    }
}
