use crate::app_env::AppEnv;
use crate::core::ports::capabilities::CapabilityProvider;
use crate::web::routes::middlewares::jwt_auth;
use axum::http::{
    Method,
    header::{AUTHORIZATION, CONTENT_TYPE},
};
use axum::middleware::from_fn_with_state;
use axum::{Router, routing::get};
use tower_http::cors::{AllowOrigin, CorsLayer};

pub mod account_route;
pub mod auth_route;
pub mod backup_config_route;
pub mod backup_job_route;
pub mod blog_route;
pub mod chunk_route;
pub mod dashboard_route;
pub mod email_template_route;
pub mod encrypted_dek_route;
pub mod file_version_route;
pub mod gc_route;
pub mod hash_route;
pub mod local_device_route;
pub mod media_route;
pub mod middlewares;
pub mod password_reset_route;
pub mod policy_route;
pub mod remote_file_version_route;
pub mod remote_storage_route;
pub mod restore_job_route;
pub mod security_event_route;
pub mod user_route;

use axum::{Json, response::IntoResponse};
use serde_json::json;
use tower_http::trace::TraceLayer;

/// The authenticated caller, inserted into request extensions by
/// [`middlewares::jwt_auth`] (see [`require_auth`]).
#[derive(Clone)]
pub struct AuthContext {
    pub user_id: uuid::Uuid,
}

/// Options for building the HTTP router.
#[derive(Clone, Debug, Default)]
pub struct RouterOptions {
    /// Extra CORS origins to allow, in addition to the built-in Tauri and
    /// localhost origins. Parsed from the `CORS_ORIGINS` env var (comma-separated).
    /// Example: `["https://backup.example.com"]`
    pub extra_cors_origins: Vec<String>,
}

/// Builds the full HTTP router for `env`. Generic over the capability
/// provider so another binary can plug in its own.
pub fn create_router<C: CapabilityProvider>(env: AppEnv<C>, opts: RouterOptions) -> Router {
    create_router_with_extra_routes(env, opts, Router::new())
}

/// Builds the full HTTP router for `env` and merges `extra` into it.
///
/// This is the extension point for a binary that embeds this server and
/// serves routes of its own. `extra` must already have its state applied
/// (`Router<()>`), use full paths (for example `/api/my_feature/...`), and
/// must not repeat a path this router already serves: axum panics on
/// overlapping routes at start-up. Protect authenticated routes with
/// [`require_auth`]. The merged routes get the same CORS and tracing layers
/// as the built-in ones.
pub fn create_router_with_extra_routes<C: CapabilityProvider>(
    env: AppEnv<C>,
    opts: RouterOptions,
    extra: Router,
) -> Router {
    let api_routes = Router::<AppEnv<C>>::new()
        .nest("/account", account_route::create_router())
        .nest("/file_version", file_version_route::create_router())
        .nest("/hash", hash_route::create_router())
        .nest("/user", user_route::create_router())
        .nest("/remote_storage", remote_storage_route::create_router())
        .nest(
            "/remote_file_version",
            remote_file_version_route::create_router(),
        )
        .nest("/backup_config", backup_config_route::create_router())
        .nest("/backup_job", backup_job_route::create_router())
        .nest("/local_device", local_device_route::create_router())
        .nest("/chunk", chunk_route::create_router())
        .nest("/encrypted_dek", encrypted_dek_route::create_router())
        .nest("/restore_job", restore_job_route::create_router())
        .nest("/security_event", security_event_route::create_router())
        .nest("/dashboard", dashboard_route::create_router())
        .nest("/gc", gc_route::create_router())
        .nest("/blog", blog_route::protected_router())
        .nest("/media", media_route::protected_router())
        .nest("/email_template", email_template_route::protected_router())
        .nest("/policy", policy_route::admin_router())
        .nest("/policy", policy_route::authenticated_router())
        .with_state(env.clone());
    let api_routes = require_auth(api_routes, env.clone());

    let root = Router::<AppEnv<C>>::new()
        .route("/health", get(health_check))
        .nest("/auth", auth_route::create_router())
        .nest("/blog", blog_route::public_router())
        .nest("/media", media_route::public_router())
        .nest("/password-reset", password_reset_route::create_router())
        .nest("/api/policy", policy_route::public_router())
        .nest("/api", api_routes)
        .with_state(env)
        .merge(extra);

    // Build CORS origin list: fixed Tauri + localhost origins, plus any extras
    // supplied via CORS_ORIGINS env var (comma-separated list of URLs).
    let mut cors_origins: Vec<axum::http::HeaderValue> = vec![
        "tauri://localhost".parse().expect("valid origin"),
        "https://tauri.localhost".parse().expect("valid origin"),
        "http://localhost:3000".parse().expect("valid origin"),
    ];
    for origin in &opts.extra_cors_origins {
        match origin.parse::<axum::http::HeaderValue>() {
            Ok(v) => cors_origins.push(v),
            Err(_) => tracing::warn!("Ignoring invalid CORS origin: {}", origin),
        }
    }

    root.layer(
        CorsLayer::new()
            .allow_origin(AllowOrigin::list(cors_origins))
            .allow_methods([
                Method::GET,
                Method::POST,
                Method::PUT,
                Method::DELETE,
                Method::OPTIONS,
                Method::PATCH,
            ])
            .allow_headers([CONTENT_TYPE, AUTHORIZATION]),
    )
    .layer(TraceLayer::new_for_http())
}

/// Puts `router` behind the JWT check: requests without a valid
/// `Authorization: Bearer <access token>` get 401, and handlers can read the
/// caller from `Extension<AuthContext>`.
///
/// Public so an embedding binary can protect its own routes with exactly the
/// same check the built-in `/api` routes use.
pub fn require_auth<C: CapabilityProvider, S: Clone + Send + Sync + 'static>(
    router: Router<S>,
    env: AppEnv<C>,
) -> Router<S> {
    router.layer(from_fn_with_state(env, jwt_auth::<C>))
}

pub async fn health_check() -> impl IntoResponse {
    Json(json!({
        "status": "ok",
        "version": env!("CARGO_PKG_VERSION")
    }))
}
