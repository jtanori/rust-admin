//! # admin-auth
//!
//! Server-side authentication for Rust-Admin:
//!
//! * [`password`] — Argon2id hashing/verification with PHC strings.
//! * [`session`] — HMAC-SHA256 signed, expiring session tokens.
//! * [`store`] — the first-run user store, credential check and auth audit log.
//! * [`AuthService`] — the two combined, which is what the Axum layer uses.
//!
//! This crate is deliberately **not** a WASM dependency: the browser only ever
//! sees `UserView` plus an opaque `HttpOnly` cookie.

pub mod password;
pub mod session;
pub mod store;

pub use password::{hash_password, verify_password, PasswordError};
pub use session::{SessionClaims, SessionError, SessionSigner, DEFAULT_TTL_SECS};
pub use store::{AuthEvent, UserRecord, UserStore, UserStoreError, UserView};

use std::sync::Arc;

pub const DEFAULT_COOKIE_NAME: &str = "ra_session";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthError {
    NotBootstrapped,
    AlreadyBootstrapped,
    InvalidCredentials,
    Disabled,
    Store(UserStoreError),
}

impl std::fmt::Display for AuthError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotBootstrapped => {
                write!(f, "no administrator exists yet; complete the setup wizard")
            }
            Self::AlreadyBootstrapped => write!(f, "the workspace is already bootstrapped"),
            Self::InvalidCredentials => write!(f, "invalid email or password"),
            Self::Disabled => write!(f, "this account is disabled"),
            Self::Store(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for AuthError {}

/// User store + token signer. Cheap to clone (both halves are `Arc`-backed).
#[derive(Clone)]
pub struct AuthService {
    store: Arc<UserStore>,
    signer: SessionSigner,
    cookie_name: String,
}

impl AuthService {
    pub fn new(store: Arc<UserStore>, signer: SessionSigner) -> Self {
        Self {
            store,
            signer,
            cookie_name: DEFAULT_COOKIE_NAME.to_string(),
        }
    }

    pub fn with_cookie_name(mut self, name: impl Into<String>) -> Self {
        self.cookie_name = name.into();
        self
    }

    pub fn store(&self) -> &Arc<UserStore> {
        &self.store
    }

    pub fn signer(&self) -> &SessionSigner {
        &self.signer
    }

    pub fn cookie_name(&self) -> &str {
        &self.cookie_name
    }

    /// True while there are no users at all.
    pub fn setup_required(&self) -> bool {
        self.store.bootstrap_needed()
    }

    /// Creates the first administrator and returns their session token.
    pub fn bootstrap(
        &self,
        email: &str,
        name: &str,
        password: &str,
    ) -> Result<(UserView, String), AuthError> {
        let record = self
            .store
            .create_first_admin(email, name, password)
            .map_err(AuthError::Store)?;
        let token = self.issue(&record);
        Ok((UserView::from(&record), token))
    }

    pub fn login(&self, email: &str, password: &str) -> Result<(UserView, String), AuthError> {
        if self.store.bootstrap_needed() {
            return Err(AuthError::NotBootstrapped);
        }
        let record = match self.store.authenticate(email, password) {
            Ok(record) => record,
            Err(UserStoreError::Disabled) => return Err(AuthError::Disabled),
            Err(_) => return Err(AuthError::InvalidCredentials),
        };
        let token = self.issue(&record);
        Ok((UserView::from(&record), token))
    }

    pub fn issue(&self, record: &UserRecord) -> String {
        self.signer
            .issue(&record.id, &record.email, &record.name, record.role)
    }

    /// Verifies a token and re-checks the user still exists, is enabled and has
    /// the same role. A demoted user loses their old role immediately.
    pub fn resolve(&self, token: &str) -> Option<UserView> {
        let claims = self.signer.verify(token).ok()?;
        let record = self.store.find_by_id(&claims.sub)?;
        if record.disabled {
            return None;
        }
        Some(UserView::from(&record))
    }

    /// Builds the `Set-Cookie` header value for a session token.
    pub fn set_cookie(&self, token: &str) -> String {
        format!(
            "{}={token}; HttpOnly; SameSite=Lax; Path=/; Max-Age={}",
            self.cookie_name,
            self.signer.ttl_secs()
        )
    }

    pub fn clear_cookie(&self) -> String {
        format!(
            "{}=; HttpOnly; SameSite=Lax; Path=/; Max-Age=0",
            self.cookie_name
        )
    }

    /// Extracts this service's cookie from a `Cookie` header value.
    pub fn token_from_cookie_header(&self, header: &str) -> Option<String> {
        header.split(';').find_map(|pair| {
            let (name, value) = pair.split_once('=')?;
            (name.trim() == self.cookie_name).then(|| value.trim().to_string())
        })
    }
}

/// Role resolution policy for the CRUD router.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthMode {
    /// Trust the `x-admin-role` header. Only for local demos and tests; the
    /// server logs a warning when this mode is active.
    DevelopmentHeader,
    /// Require a signed session cookie. Mutations without a valid session are
    /// rejected, and the role always comes from the cookie.
    Session,
}

#[cfg(test)]
mod tests {
    use super::*;
    use admin_core::Role;

    fn service() -> AuthService {
        let signer = SessionSigner::new("a-32-byte-secret-for-tests-0123456", 3600).unwrap();
        AuthService::new(Arc::new(UserStore::new()), signer)
    }

    #[test]
    fn bootstrap_then_login_issues_verifiable_sessions() {
        let service = service();
        assert!(service.setup_required());

        let (user, token) = service
            .bootstrap("ada@example.com", "Ada", "super-secret-1")
            .unwrap();
        assert_eq!(user.role, Role::Admin);
        assert!(!service.setup_required());

        let resolved = service.resolve(&token).unwrap();
        assert_eq!(resolved.email, "ada@example.com");

        let (user, token) = service.login("ada@example.com", "super-secret-1").unwrap();
        assert_eq!(user.id, resolved.id);
        assert!(service.resolve(&token).is_some());
    }

    #[test]
    fn login_before_bootstrap_is_refused() {
        let service = service();
        assert_eq!(
            service.login("ada@example.com", "super-secret-1"),
            Err(AuthError::NotBootstrapped)
        );
    }

    #[test]
    fn wrong_password_is_an_invalid_credentials_error() {
        let service = service();
        service
            .bootstrap("ada@example.com", "Ada", "super-secret-1")
            .unwrap();
        assert_eq!(
            service.login("ada@example.com", "nope-nope-nope"),
            Err(AuthError::InvalidCredentials)
        );
    }

    #[test]
    fn demotion_invalidates_the_old_role_on_the_next_request() {
        let service = service();
        let (user, token) = service
            .bootstrap("ada@example.com", "Ada", "super-secret-1")
            .unwrap();
        assert_eq!(service.resolve(&token).unwrap().role, Role::Admin);

        service.store().set_role(&user.id, Role::Viewer).unwrap();
        assert_eq!(service.resolve(&token).unwrap().role, Role::Viewer);
    }

    #[test]
    fn disabling_a_user_kills_their_session() {
        let service = service();
        let (user, token) = service
            .bootstrap("ada@example.com", "Ada", "super-secret-1")
            .unwrap();
        service.store().set_disabled(&user.id, true).unwrap();
        assert!(service.resolve(&token).is_none());
    }

    #[test]
    fn cookies_are_httponly_and_scoped() {
        let service = service();
        let cookie = service.set_cookie("abc.def");
        assert!(cookie.starts_with("ra_session=abc.def"));
        assert!(cookie.contains("HttpOnly"));
        assert!(cookie.contains("SameSite=Lax"));
        assert!(cookie.contains("Path=/"));
        assert!(service.clear_cookie().contains("Max-Age=0"));
    }

    #[test]
    fn cookie_header_parsing_ignores_other_cookies() {
        let service = service();
        let header = "theme=dark; ra_session=abc.def; other=1";
        assert_eq!(
            service.token_from_cookie_header(header),
            Some("abc.def".to_string())
        );
        assert_eq!(service.token_from_cookie_header("theme=dark"), None);
    }
}
