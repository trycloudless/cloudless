use crate::app_env::AppEnv;
use crate::core::user::env::UserEnv;
use crate::web::routes::middlewares::{jwt_auth, require_super_admin};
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
pub mod recovery_export_route;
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

/// Builds the full HTTP router for `env`. Whatever capability provider is in
/// `env.capabilities` (built-in or a private binary's own) is used as is.
pub fn create_router(env: AppEnv, opts: RouterOptions) -> Router {
    create_router_with_extra_routes(env, opts, Router::new())
}

/// Builds the full HTTP router for `env` and merges `extra` into it.
///
/// This is the extension point for a binary that embeds this server and
/// serves routes of its own. `extra` must already have its state applied
/// (`Router<()>`), use full paths (for example `/api/my_feature/...`), and
/// must not repeat a path this router already serves: axum panics on
/// overlapping routes at start-up. Protect authenticated routes with
/// [`require_auth`], and admin-only routes additionally with [`require_admin`].
/// The merged routes get the same CORS and tracing layers
/// as the built-in ones.
pub fn create_router_with_extra_routes(env: AppEnv, opts: RouterOptions, extra: Router) -> Router {
    build_router(env.clone(), env, opts, extra)
}

/// Builds the router. `admin_env` answers the super admin check on admin
/// routes; production passes the same `AppEnv`, tests pass a fake user
/// repository so the role check runs without a database.
fn build_router<A>(env: AppEnv, admin_env: A, opts: RouterOptions, extra: Router) -> Router
where
    A: UserEnv + Clone + Send + Sync + 'static,
    A::Repo: Send + Sync,
{
    // Admin-only routes: every route here needs a SUPER_ADMIN caller.
    let admin_routes = require_admin(
        Router::<AppEnv>::new()
            .nest("/user", user_route::admin_router())
            .nest("/blog", blog_route::admin_router())
            .nest("/media", media_route::admin_router())
            .nest("/email_template", email_template_route::admin_router())
            .nest("/policy", policy_route::admin_router()),
        admin_env,
    );

    let api_routes = Router::<AppEnv>::new()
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
        .nest("/recovery_export", recovery_export_route::create_router())
        .nest("/policy", policy_route::authenticated_router())
        .merge(admin_routes)
        .with_state(env.clone());
    // `jwt_auth` wraps everything under /api, admin routes included, so an
    // unauthenticated request is answered 401 before the role check runs.
    let api_routes = require_auth(api_routes, env.clone());

    let root = Router::<AppEnv>::new()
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
pub fn require_auth<S: Clone + Send + Sync + 'static>(router: Router<S>, env: AppEnv) -> Router<S> {
    router.layer(from_fn_with_state(env, jwt_auth))
}

/// Puts every route of `router` behind the super admin check
/// ([`middlewares::require_super_admin`]): a signed-in caller who is not a
/// super admin gets 403.
///
/// Must sit inside [`require_auth`], which supplies the caller. Uses
/// `route_layer`, so only matched routes are checked and unknown paths still
/// answer 404.
pub fn require_admin<S, A>(router: Router<S>, admin_env: A) -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    A: UserEnv + Clone + Send + Sync + 'static,
    A::Repo: Send + Sync,
{
    router.route_layer(from_fn_with_state(admin_env, require_super_admin::<A>))
}

pub async fn health_check() -> impl IntoResponse {
    Json(json!({
        "status": "ok",
        "version": env!("CARGO_PKG_VERSION")
    }))
}

#[cfg(test)]
mod tests {
    //! Who may call which route: unauthenticated callers get 401 on every /api
    //! route, regular users get 403 on admin routes, super admins get through,
    //! and public and per-user routes are unchanged.
    //!
    //! The router is the real one from [`build_router`]. The database pool
    //! points at a closed local port, so handlers that reach the database fail
    //! with an error that is neither 401 nor 403. The role check uses a fake
    //! user repository, so it runs without a database. "Allowed" therefore
    //! means "the request got past authentication and the role check".
    use super::*;
    use crate::core::{CoreError, CoreResult, auth::jwt_service::JwtService, ports::UserRepo};
    use crate::infra::{
        capabilities::UnlimitedCapabilities,
        psql::{
            pg_auth_repo::PgAuthRepo, pg_backup_config_repo::PgBackupConfigRepo,
            pg_backup_job_repo::PgBackupJobRepo, pg_blog_repo::PgBlogPostRepo,
            pg_chunk_repo::PgChunkRepo, pg_dashboard_repo::PgDashboardRepo,
            pg_email_template_repo::PgEmailTemplateRepo, pg_encrypted_dek_repo::PgEncryptedDekRepo,
            pg_gc_repo::PgGcRepo, pg_local_device_repo::PgLocalDeviceRepo,
            pg_password_reset_token_repo::PgPasswordResetTokenRepo, pg_policy_repo::PgPolicyRepo,
            pg_recovery_export_repo::PgRecoveryExportRepo,
            pg_refresh_token_repo::PgRefreshTokenRepo,
            pg_remote_file_version::PgRemoteFileVersionRepo,
            pg_remote_storage_repo::PgRemoteStorageRepo, pg_restore_job_repo::PgRestoreJobRepo,
            pg_security_event_repo::PgSecurityEventRepo, pg_user_repo::PgUserRepo,
            pg_verification_code_repo::PgVerificationCodeRepo,
        },
        ses::{EmailAdapter, LogEmailAdapter},
    };
    use api_types::user::{
        AdminUserInfo, UserCreateRequest, UserCreateResponse, UserInfo, UserRole,
    };
    use async_trait::async_trait;
    use cloudless_core::adapters::local_fs_storage_adaptor::LocalFsStorageAdaptor;
    use reqwest::{Method, StatusCode};
    use std::{sync::Arc, time::Duration};
    use uuid::Uuid;

    const JWT_SECRET: &str = "route-access-test-secret";

    /// User repository for the role check: `admin_id` is a super admin, every
    /// other id is a regular user.
    #[derive(Clone)]
    struct FakeRoleRepo {
        admin_id: Uuid,
    }

    #[async_trait]
    impl UserRepo for FakeRoleRepo {
        async fn create_user(&self, _: UserCreateRequest) -> CoreResult<UserCreateResponse> {
            Err(CoreError::internal("not used by the role check"))
        }
        async fn find_by_id(&self, id: Uuid) -> CoreResult<UserInfo> {
            let role = if id == self.admin_id {
                UserRole::SuperAdmin
            } else {
                UserRole::User
            };
            Ok(UserInfo {
                id,
                name: "Test".into(),
                email: "test@example.com".into(),
                role,
            })
        }
        async fn list_all_paginated(
            &self,
            _: u32,
            _: u32,
        ) -> CoreResult<(Vec<AdminUserInfo>, u64)> {
            Err(CoreError::internal("not used by the role check"))
        }
        async fn update_password_hash(&self, _: Uuid, _: String) -> CoreResult<()> {
            Err(CoreError::internal("not used by the role check"))
        }
        async fn set_email_verified(&self, _: Uuid, _: bool) -> CoreResult<()> {
            Err(CoreError::internal("not used by the role check"))
        }
    }

    /// Env given to the admin check in tests.
    #[derive(Clone)]
    struct FakeAdminEnv(FakeRoleRepo);

    impl UserEnv for FakeAdminEnv {
        type Repo = FakeRoleRepo;
        fn user_repo(&self) -> &Self::Repo {
            &self.0
        }
    }

    /// An `AppEnv` whose database is unreachable (connection refused on a
    /// closed local port, short acquire timeout), with log-only email and
    /// local-disk media storage. Nothing here touches a real service.
    fn unreachable_db_env() -> AppEnv {
        let pool = sqlx::postgres::PgPoolOptions::new()
            .acquire_timeout(Duration::from_millis(200))
            .connect_lazy("postgres://test:test@127.0.0.1:1/test")
            .expect("lazy pool needs only a valid URL");
        let media_storage: Arc<Box<dyn cloudless_core::ports::storage::StoragePort>> =
            Arc::new(Box::new(
                LocalFsStorageAdaptor::new(&std::env::temp_dir().to_string_lossy())
                    .expect("temp dir is usable"),
            ));
        AppEnv {
            user_repo: PgUserRepo::new(pool.clone()),
            auth_repo: PgAuthRepo::new(pool.clone()),
            refresh_token_repo: PgRefreshTokenRepo::new(pool.clone()),
            jwt_service: JwtService::new(JWT_SECRET.into(), 300),
            remote_storage_repo: PgRemoteStorageRepo::new(pool.clone()),
            remote_file_version_repo: PgRemoteFileVersionRepo::new(pool.clone()),
            backup_config_repo: PgBackupConfigRepo::new(pool.clone()),
            local_device_repo: PgLocalDeviceRepo::new(pool.clone()),
            chunk_repo: PgChunkRepo::new(pool.clone()),
            dashboard_repo: PgDashboardRepo::new(pool.clone()),
            backup_job_repo: PgBackupJobRepo::new(pool.clone()),
            encrypted_dek_repo: PgEncryptedDekRepo::new(pool.clone()),
            gc_repo: PgGcRepo::new(pool.clone()),
            security_event_repo: PgSecurityEventRepo::new(pool.clone()),
            blog_repo: PgBlogPostRepo::new(pool.clone()),
            email_template_repo: PgEmailTemplateRepo::new(pool.clone()),
            password_reset_token_repo: PgPasswordResetTokenRepo::new(pool.clone()),
            policy_repo: PgPolicyRepo::new(pool.clone()),
            recovery_export_repo: PgRecoveryExportRepo::new(pool.clone()),
            restore_job_repo: PgRestoreJobRepo::new(pool.clone()),
            verification_code_repo: PgVerificationCodeRepo::new(pool),
            email_adapter: EmailAdapter::Log(LogEmailAdapter::new(false)),
            frontend_base_url: "http://localhost:3000".into(),
            media_storage,
            email_sending_enabled: false,
            capabilities: Arc::new(UnlimitedCapabilities),
        }
    }

    /// A running copy of the real router on a random local port, plus tokens
    /// for a regular user and a super admin. The server task is aborted when
    /// this is dropped, so nothing outlives the test.
    struct TestServer {
        base: String,
        client: reqwest::Client,
        user_token: String,
        admin_token: String,
        task: tokio::task::JoinHandle<()>,
    }

    impl Drop for TestServer {
        fn drop(&mut self) {
            self.task.abort();
        }
    }

    impl TestServer {
        async fn start() -> Self {
            let env = unreachable_db_env();
            let admin_id = Uuid::now_v7();
            let user_id = Uuid::now_v7();
            let user_token = env
                .jwt_service
                .create_access_token(user_id)
                .expect("token for user");
            let admin_token = env
                .jwt_service
                .create_access_token(admin_id)
                .expect("token for admin");
            let router = build_router(
                env,
                FakeAdminEnv(FakeRoleRepo { admin_id }),
                RouterOptions::default(),
                Router::new(),
            );
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
                .await
                .expect("bind a local port");
            let addr = listener.local_addr().expect("local address");
            let task = tokio::spawn(async move {
                let _ = axum::serve(listener, router).await;
            });
            Self {
                base: format!("http://{addr}"),
                client: reqwest::Client::new(),
                user_token,
                admin_token,
                task,
            }
        }

        /// Sends `method path` with an optional bearer token and a JSON body
        /// for POST/PUT, and returns the status.
        async fn status(&self, method: &Method, path: &str, token: Option<&str>) -> StatusCode {
            let mut req = self
                .client
                .request(method.clone(), format!("{}{}", self.base, path));
            if let Some(token) = token {
                req = req.bearer_auth(token);
            }
            if *method == Method::POST || *method == Method::PUT {
                req = req.json(&serde_json::json!({}));
            }
            req.send()
                .await
                .expect("request reaches the server")
                .status()
        }
    }

    /// Every admin-only route (method, path). Path ids are random v7 UUIDs.
    fn admin_routes() -> Vec<(Method, String)> {
        let id = Uuid::now_v7();
        vec![
            // Blog: writes and the draft-including reads.
            (Method::POST, "/api/blog".into()),
            (Method::PUT, format!("/api/blog/{id}")),
            (Method::DELETE, format!("/api/blog/{id}")),
            (Method::GET, "/api/blog/slug/some-draft".into()),
            (Method::GET, "/api/blog/all".into()),
            // Media upload.
            (Method::POST, "/api/media/upload".into()),
            // Email templates.
            (Method::GET, "/api/email_template".into()),
            (Method::POST, "/api/email_template".into()),
            (Method::GET, format!("/api/email_template/{id}")),
            (Method::PUT, format!("/api/email_template/{id}")),
            (Method::DELETE, format!("/api/email_template/{id}")),
            // Policy management.
            (Method::GET, "/api/policy".into()),
            (Method::POST, "/api/policy".into()),
            (Method::PUT, format!("/api/policy/{id}")),
            (Method::GET, format!("/api/policy/{id}/versions")),
            (Method::POST, "/api/policy/version".into()),
            (Method::PUT, format!("/api/policy/version/{id}")),
            (Method::POST, format!("/api/policy/version/{id}/publish")),
            // User administration.
            (Method::POST, "/api/user/create".into()),
            (Method::GET, "/api/user/list".into()),
        ]
    }

    /// No token on an admin route: 401, exactly as before the role check.
    #[tokio::test]
    async fn admin_routes_without_token_are_unauthorized() {
        let server = TestServer::start().await;
        for (method, path) in admin_routes() {
            let status = server.status(&method, &path, None).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{method} {path}");
        }
    }

    /// A regular signed-in user on an admin route: 403.
    #[tokio::test]
    async fn non_admin_is_forbidden_on_admin_routes() {
        let server = TestServer::start().await;
        for (method, path) in admin_routes() {
            let status = server
                .status(&method, &path, Some(&server.user_token))
                .await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{method} {path}");
        }
    }

    /// A super admin gets past authentication and the role check on every
    /// admin route (the handler then fails on the unreachable database or on
    /// the empty test body, which is neither 401 nor 403).
    #[tokio::test]
    async fn admin_is_allowed_on_admin_routes() {
        let server = TestServer::start().await;
        for (method, path) in admin_routes() {
            let status = server
                .status(&method, &path, Some(&server.admin_token))
                .await;
            assert_ne!(status, StatusCode::UNAUTHORIZED, "{method} {path}");
            assert_ne!(status, StatusCode::FORBIDDEN, "{method} {path}");
            // The route exists with this method (a typo in the table would
            // otherwise pass as "allowed").
            assert_ne!(status, StatusCode::NOT_FOUND, "{method} {path}");
            assert_ne!(status, StatusCode::METHOD_NOT_ALLOWED, "{method} {path}");
        }
    }

    /// Public routes stay public: published blog posts, public policy pages
    /// and media files are served without a token and without a role check.
    #[tokio::test]
    async fn public_routes_need_no_token() {
        let server = TestServer::start().await;
        let public = [
            (Method::GET, "/blog"),
            (Method::GET, "/blog/a-published-post"),
            (Method::GET, "/api/policy/public/terms"),
            (Method::GET, "/media/image.png"),
            (Method::GET, "/health"),
        ];
        for (method, path) in public {
            let status = server.status(&method, path, None).await;
            assert_ne!(status, StatusCode::UNAUTHORIZED, "{method} {path}");
            assert_ne!(status, StatusCode::FORBIDDEN, "{method} {path}");
        }
    }

    /// Signed-in routes that are not admin-only still work for a regular user,
    /// including the policy routes the desktop app calls and the policy
    /// version read that shares a path with an admin-only update.
    #[tokio::test]
    async fn regular_user_routes_stay_open_to_regular_users() {
        let server = TestServer::start().await;
        let id = Uuid::now_v7();
        let user_routes = [
            (Method::GET, "/api/user/me".to_string()),
            (Method::GET, "/api/policy/pending".to_string()),
            (Method::POST, "/api/policy/accept".to_string()),
            (Method::POST, "/api/policy/skip".to_string()),
            (Method::GET, format!("/api/policy/version/{id}")),
            (Method::GET, "/api/dashboard/stats".to_string()),
        ];
        for (method, path) in user_routes {
            let status = server
                .status(&method, &path, Some(&server.user_token))
                .await;
            assert_ne!(status, StatusCode::UNAUTHORIZED, "{method} {path}");
            assert_ne!(status, StatusCode::FORBIDDEN, "{method} {path}");
            // Still behind authentication: no token is 401.
            let anonymous = server.status(&method, &path, None).await;
            assert_eq!(anonymous, StatusCode::UNAUTHORIZED, "{method} {path}");
        }
    }
}
