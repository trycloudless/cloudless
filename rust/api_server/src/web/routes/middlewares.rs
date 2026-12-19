use crate::{
    app_env::AppEnv,
    core::{
        CoreError,
        user::{application as user_application, env::UserEnv},
    },
    web::routes::AuthContext,
};
use axum::{
    extract::{Request, State},
    middleware::Next,
    response::Response,
};

pub async fn jwt_auth(
    State(env): State<AppEnv>,
    mut req: Request,
    next: Next,
) -> Result<Response, CoreError> {
    let auth = req
        .headers()
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|h| h.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .ok_or_else(|| CoreError::authentication("Missing or invalid Authorization header"))?;

    let claims = env
        .jwt_service
        .verify(auth)
        .map_err(|e| CoreError::Authentication {
            message: "Invalid or expired token".into(),
            source: Some(Box::new(e)),
        })?;

    let auth_context = AuthContext {
        user_id: claims.sub,
    };

    req.extensions_mut().insert(auth_context);

    Ok(next.run(req).await)
}

/// Lets the request through only when the signed-in caller is a super admin.
///
/// Must run inside [`jwt_auth`], which puts the caller's [`AuthContext`] on the
/// request: unauthenticated requests are answered 401 there and never reach this
/// check. The role check itself is
/// [`crate::core::user::application::require_super_admin`], which reads the role
/// from PostgreSQL (regular user -> 403). Generic over the env so tests can use
/// a fake user repository; production passes [`AppEnv`].
pub async fn require_super_admin<E>(
    State(env): State<E>,
    req: Request,
    next: Next,
) -> Result<Response, CoreError>
where
    E: UserEnv + Clone + Send + Sync + 'static,
    E::Repo: Send + Sync,
{
    // Missing context means the route was not wrapped in `jwt_auth`; refuse
    // rather than guess who the caller is.
    let user_id = req
        .extensions()
        .get::<AuthContext>()
        .map(|ctx| ctx.user_id)
        .ok_or_else(|| CoreError::authentication("Missing authentication context"))?;

    user_application::require_super_admin(&env, user_id).await?;

    Ok(next.run(req).await)
}
