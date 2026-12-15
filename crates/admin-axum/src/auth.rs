//! `/api/_admin/auth/*` — bootstrap, login, logout and session introspection.
//!
//! Sessions are signed cookies (HMAC-SHA256, `HttpOnly`, `SameSite=Lax`). No
//! token is ever exposed to JavaScript, and the role used for RBAC always comes
//! from the verified cookie when [`crate::AuthMode::Session`] is active.

use admin_auth::{AuthError, AuthMode, AuthService, UserView};
use admin_core::Role;
use axum::{
    extract::{Query, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, RwLock as StdRwLock};

#[derive(Clone)]
pub struct AuthState {
    pub service: AuthService,
}

#[derive(Clone)]
struct AuthGuardState {
    mode: AuthMode,
    service: Option<AuthService>,
}

/// Role resolution for the CRUD handlers.
///
/// State is shared across clones (`Arc<RwLock<..>>`), so a guard cloned into a
/// mounted resource router at `register_resource` time still observes a later
/// `AdminAxumRouter::secure_auth` / `with_auth_service` call. Without shared
/// state, chaining `.register_resource(..)` before `.secure_auth(..)` would
/// silently leave the CRUD routes in development-header mode while the
/// control-plane routes enforced sessions.
#[derive(Clone)]
pub struct AuthGuard {
    state: Arc<StdRwLock<AuthGuardState>>,
}

impl AuthGuard {
    fn from_state(state: AuthGuardState) -> Self {
        Self {
            state: Arc::new(StdRwLock::new(state)),
        }
    }

    pub fn development() -> Self {
        Self::from_state(AuthGuardState {
            mode: AuthMode::DevelopmentHeader,
            service: None,
        })
    }

    pub fn session(service: AuthService) -> Self {
        Self::from_state(AuthGuardState {
            mode: AuthMode::Session,
            service: Some(service),
        })
    }

    /// Switches this guard (and every clone) to session mode in place.
    ///
    /// Used by the router builder so resources registered before
    /// `secure_auth`/`with_auth_service` enforce the same session as the rest
    /// of the router.
    pub fn switch_to_session(&self, service: AuthService) {
        let mut state = self
            .state
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.mode = AuthMode::Session;
        state.service = Some(service);
    }

    /// Runs `read` under the shared-state read lock, so no per-request clone of
    /// the signer's secret happens. A poisoned lock still yields its inner
    /// guard (`PoisonError::into_inner`): the state itself is never left
    /// half-written, so reading it is safe and avoids a fail-open fallback.
    fn with_state<R>(&self, read: impl FnOnce(&AuthGuardState) -> R) -> R {
        let guard = self
            .state
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        read(&guard)
    }

    /// The configured auth mode (shared across all clones of this guard).
    pub fn mode(&self) -> AuthMode {
        self.with_state(|state| state.mode)
    }

    /// Returns the authenticated user for a request, if any.
    pub fn user(&self, headers: &HeaderMap) -> Option<UserView> {
        self.with_state(|state| {
            let service = state.service.as_ref()?;
            let token = cookie_token(headers, service)?;
            service.resolve(&token)
        })
    }

    /// The role a mutation is authorised with.
    ///
    /// In session mode a missing/expired cookie yields `None`, and callers
    /// return 401 rather than guessing. The development header is only read when
    /// the router was explicitly configured that way.
    pub fn role(&self, headers: &HeaderMap) -> Option<Role> {
        match self.mode() {
            AuthMode::Session => self.user(headers).map(|user| user.role),
            AuthMode::DevelopmentHeader => Some(
                headers
                    .get("x-admin-role")
                    .and_then(|value| value.to_str().ok())
                    .map(Role::from_header)
                    .unwrap_or(Role::Admin),
            ),
        }
    }

    pub fn is_session_mode(&self) -> bool {
        self.mode() == AuthMode::Session
    }
}

fn cookie_token(headers: &HeaderMap, service: &AuthService) -> Option<String> {
    let header = headers.get(header::COOKIE)?.to_str().ok()?;
    service.token_from_cookie_header(header)
}

pub fn auth_router(state: AuthState) -> Router {
    Router::new()
        .route("/api/_admin/auth/status", get(auth_status))
        .route("/api/_admin/auth/bootstrap", post(bootstrap))
        .route("/api/_admin/auth/login", post(login))
        .route("/api/_admin/auth/logout", post(logout))
        .route("/api/_admin/auth/me", get(me))
        .route("/api/_admin/auth/events", get(events))
        .with_state(state)
}

#[derive(Debug, Serialize)]
pub struct AuthStatus {
    pub setup_required: bool,
    pub authenticated: bool,
    pub mode: &'static str,
    pub user: Option<UserView>,
}

async fn auth_status(State(state): State<AuthState>, headers: HeaderMap) -> Json<AuthStatus> {
    let user =
        cookie_token(&headers, &state.service).and_then(|token| state.service.resolve(&token));
    Json(AuthStatus {
        setup_required: state.service.setup_required(),
        authenticated: user.is_some(),
        mode: if state.service.setup_required() {
            "setup"
        } else {
            "session"
        },
        user,
    })
}

#[derive(Debug, Deserialize)]
pub struct Credentials {
    pub email: String,
    #[serde(default)]
    pub name: String,
    pub password: String,
}

#[derive(Debug, Serialize)]
pub struct AuthSuccess {
    pub user: UserView,
    pub expires_in_secs: u64,
}

fn auth_error(error: AuthError) -> (StatusCode, String) {
    let status = match error {
        AuthError::AlreadyBootstrapped => StatusCode::CONFLICT,
        AuthError::NotBootstrapped => StatusCode::PRECONDITION_REQUIRED,
        AuthError::InvalidCredentials | AuthError::Disabled => StatusCode::UNAUTHORIZED,
        AuthError::Store(
            admin_auth::UserStoreError::AlreadyBootstrapped
            | admin_auth::UserStoreError::DuplicateEmail,
        ) => StatusCode::CONFLICT,
        AuthError::Store(
            admin_auth::UserStoreError::InvalidEmail
            | admin_auth::UserStoreError::EmptyName
            | admin_auth::UserStoreError::Password(_),
        ) => StatusCode::BAD_REQUEST,
        AuthError::Store(_) => StatusCode::BAD_REQUEST,
    };
    (status, error.to_string())
}

fn with_cookie(status: StatusCode, cookie: String, body: AuthSuccess) -> Response {
    let mut headers = HeaderMap::new();
    if let Ok(value) = HeaderValue::from_str(&cookie) {
        headers.insert(header::SET_COOKIE, value);
    }
    (status, headers, Json(body)).into_response()
}

async fn bootstrap(
    State(state): State<AuthState>,
    Json(body): Json<Credentials>,
) -> Result<Response, (StatusCode, String)> {
    let (user, token) = state
        .service
        .bootstrap(&body.email, &body.name, &body.password)
        .map_err(auth_error)?;
    let cookie = state.service.set_cookie(&token);
    Ok(with_cookie(
        StatusCode::CREATED,
        cookie,
        AuthSuccess {
            user,
            expires_in_secs: state.service.signer().ttl_secs(),
        },
    ))
}

async fn login(
    State(state): State<AuthState>,
    Json(body): Json<Credentials>,
) -> Result<Response, (StatusCode, String)> {
    let (user, token) = state
        .service
        .login(&body.email, &body.password)
        .map_err(auth_error)?;
    let cookie = state.service.set_cookie(&token);
    Ok(with_cookie(
        StatusCode::OK,
        cookie,
        AuthSuccess {
            user,
            expires_in_secs: state.service.signer().ttl_secs(),
        },
    ))
}

async fn logout(State(state): State<AuthState>) -> Response {
    let mut headers = HeaderMap::new();
    if let Ok(value) = HeaderValue::from_str(&state.service.clear_cookie()) {
        headers.insert(header::SET_COOKIE, value);
    }
    (
        StatusCode::OK,
        headers,
        Json(serde_json::json!({ "ok": true })),
    )
        .into_response()
}

async fn me(State(state): State<AuthState>, headers: HeaderMap) -> Response {
    match cookie_token(&headers, &state.service).and_then(|token| state.service.resolve(&token)) {
        Some(user) => Json(AuthStatus {
            setup_required: false,
            authenticated: true,
            mode: "session",
            user: Some(user),
        })
        .into_response(),
        None => (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({ "error": "no valid session" })),
        )
            .into_response(),
    }
}

#[derive(Debug, Deserialize)]
pub struct EventsQuery {
    #[serde(default)]
    pub limit: Option<usize>,
}

async fn events(
    State(state): State<AuthState>,
    headers: HeaderMap,
    Query(query): Query<EventsQuery>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let user = cookie_token(&headers, &state.service)
        .and_then(|token| state.service.resolve(&token))
        .ok_or((StatusCode::UNAUTHORIZED, "no valid session".to_string()))?;
    if user.role != Role::Admin {
        return Err((
            StatusCode::FORBIDDEN,
            "only administrators can read the auth audit log".to_string(),
        ));
    }
    let limit = query.limit.unwrap_or(50).clamp(1, 500);
    let events = state.service.store().recent_events(limit);
    Ok(Json(serde_json::json!({ "events": events })))
}
