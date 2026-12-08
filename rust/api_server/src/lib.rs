/// CloudLess API server — public library surface.
///
/// Exposes the router construction, `AppEnv`, and all port/adapter modules so
/// that another binary can depend on this crate and run the same server with
/// its own pieces, without modifying this code:
///
/// - `app_env::AppEnv`: the server environment. Its `capabilities` field is an
///   `Arc<dyn core::ports::capabilities::CapabilityProvider>` that decides what
///   each account may do (`infra::capabilities` has the built-in ones); put
///   your own implementation there.
/// - `web::create_router_with_extra_routes`: the full router plus routes of
///   your own, served behind the same CORS and tracing layers.
/// - `web::require_auth` and `web::AuthContext`: the JWT check used by the
///   built-in `/api` routes, for protecting your own routes.
/// - `core::CoreError` / `web::web_app_error::WebAppResult`: handler errors
///   that render as the standard `ApiError` JSON body.
/// - `MIGRATOR`: the schema migrations; run them before your own.
pub mod app_env;
pub mod config;
pub mod core;
pub mod infra;
pub mod web;

/// Embedded database migrations — re-exported so the private hosted binary can
/// run `MIGRATOR.run(&pool)` without maintaining a separate migrations directory.
pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");
