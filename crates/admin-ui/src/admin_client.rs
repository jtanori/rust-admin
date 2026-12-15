//! Typed client for the `_admin` control-plane endpoints.
//!
//! Everything here talks to routes the Axum layer actually serves:
//!
//! ```text
//! GET  /api/_admin/auth/status      GET  /api/_admin/setup
//! POST /api/_admin/auth/bootstrap   POST /api/_admin/setup/seed
//! POST /api/_admin/auth/login       GET  /api/_admin/connections
//! POST /api/_admin/auth/logout      POST /api/_admin/connections
//! GET  /api/_admin/auth/me          POST /api/_admin/connections/{id}/test
//!                                   POST /api/_admin/connections/{id}/activate
//! ```
//!
//! Requests send cookies (`credentials: include`), which is what makes the
//! `HttpOnly` session cookie work from WASM: JavaScript never sees the token.
//! Every method returns `Result<_, AdminClientError>` with the server's status
//! and message, so the UI can show why something failed instead of guessing.

use admin_core::config::DatabaseConnectionProfile;
use admin_core::Role;
use gloo_net::http::{Method, RequestBuilder};
use serde::{de::DeserializeOwned, Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdminClientError {
    pub status: u16,
    pub message: String,
}

impl std::fmt::Display for AdminClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.status == 0 {
            write!(f, "network error: {}", self.message)
        } else {
            write!(f, "HTTP {}: {}", self.status, self.message)
        }
    }
}

/// The browser-safe user projection returned by the auth endpoints.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionUser {
    pub id: String,
    pub email: String,
    pub name: String,
    pub role: Role,
    #[serde(default)]
    pub disabled: bool,
    #[serde(default)]
    pub created_at: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AuthStatus {
    pub setup_required: bool,
    pub authenticated: bool,
    pub mode: String,
    pub user: Option<SessionUser>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AuthSuccess {
    pub user: SessionUser,
    pub expires_in_secs: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ResourceSeed {
    pub name: String,
    pub rows: u64,
    pub seed_capacity: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SetupStatus {
    /// `"development-header"` or `"session"` — which identity model the server
    /// is running, so the wizard can say so instead of pretending.
    #[serde(default)]
    pub mode: String,
    pub setup_required: bool,
    pub authenticated: bool,
    /// Role of the signed-in session user, if any (`None` in dev mode).
    #[serde(default)]
    pub role: Option<Role>,
    pub database_connections: Vec<DatabaseConnectionProfile>,
    pub resources: Vec<ResourceSeed>,
    /// `None` in development-header mode: there is no server-side user store.
    pub users: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SeedResult {
    pub seeded: Vec<ResourceSeed>,
}

/// Body of `POST /api/_admin/connections`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddConnectionRequest {
    pub name: String,
    /// Driver key: `memory | postgres | sqlite | mongodb | firestore | supabase`.
    pub driver: String,
    pub connection_uri: String,
    #[serde(default)]
    pub database_name: String,
    #[serde(default)]
    pub max_pool_size: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_token: Option<String>,
}

#[derive(Clone, Debug)]
pub struct AdminClient {
    base: String,
}

impl AdminClient {
    /// `base` is the API root, e.g. `http://127.0.0.1:3000/api`.
    pub fn new(base: impl Into<String>) -> Self {
        Self {
            base: base.into().trim_end_matches('/').to_string(),
        }
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.base, path)
    }

    fn request(&self, path: &str) -> RequestBuilder {
        RequestBuilder::new(&self.url(path)).credentials(web_sys::RequestCredentials::Include)
    }

    async fn read<T: DeserializeOwned>(
        response: gloo_net::http::Response,
    ) -> Result<T, AdminClientError> {
        let status = response.status();
        if !(200..300).contains(&status) {
            let message = response
                .text()
                .await
                .unwrap_or_else(|_| "request failed".to_string());
            return Err(AdminClientError { status, message });
        }
        response
            .json::<T>()
            .await
            .map_err(|error| AdminClientError {
                status,
                message: format!("could not decode response: {error}"),
            })
    }

    async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T, AdminClientError> {
        let response = self.request(path).send().await.map_err(network)?;
        Self::read(response).await
    }

    async fn post<B: Serialize, T: DeserializeOwned>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<T, AdminClientError> {
        let response = self
            .request(path)
            .method(Method::POST)
            .json(body)
            .map_err(|error| AdminClientError {
                status: 0,
                message: error.to_string(),
            })?
            .send()
            .await
            .map_err(network)?;
        Self::read(response).await
    }

    /// Probes `GET /api/health` (with `credentials: include`, matching the
    /// rest of [`AdminClient`]) to confirm the backend is reachable and returns
    /// a JSON `2xx` response.
    pub async fn health(&self) -> Result<serde_json::Value, AdminClientError> {
        self.get("/health").await
    }

    pub async fn auth_status(&self) -> Result<AuthStatus, AdminClientError> {
        self.get("/_admin/auth/status").await
    }

    pub async fn bootstrap(
        &self,
        email: &str,
        name: &str,
        password: &str,
    ) -> Result<AuthSuccess, AdminClientError> {
        self.post(
            "/_admin/auth/bootstrap",
            &serde_json::json!({ "email": email, "name": name, "password": password }),
        )
        .await
    }

    pub async fn login(
        &self,
        email: &str,
        password: &str,
    ) -> Result<AuthSuccess, AdminClientError> {
        self.post(
            "/_admin/auth/login",
            &serde_json::json!({ "email": email, "password": password }),
        )
        .await
    }

    pub async fn logout(&self) -> Result<(), AdminClientError> {
        let response = self
            .request("/_admin/auth/logout")
            .method(Method::POST)
            .send()
            .await
            .map_err(network)?;
        if (200..300).contains(&response.status()) {
            Ok(())
        } else {
            Err(AdminClientError {
                status: response.status(),
                message: response.text().await.unwrap_or_default(),
            })
        }
    }

    pub async fn setup_status(&self) -> Result<SetupStatus, AdminClientError> {
        self.get("/_admin/setup").await
    }

    pub async fn seed(
        &self,
        keep: usize,
        resources: Option<Vec<String>>,
    ) -> Result<SeedResult, AdminClientError> {
        self.post(
            "/_admin/setup/seed",
            &serde_json::json!({ "keep": keep, "resources": resources }),
        )
        .await
    }

    pub async fn connections(&self) -> Result<Vec<DatabaseConnectionProfile>, AdminClientError> {
        self.get("/_admin/connections").await
    }

    /// Registers a new (inactive) connection profile. The server validates the
    /// name and URI scheme and answers `201 Created` with the redacted profile.
    pub async fn add_connection(
        &self,
        request: &AddConnectionRequest,
    ) -> Result<DatabaseConnectionProfile, AdminClientError> {
        self.post("/_admin/connections", request).await
    }

    pub async fn test_connection(
        &self,
        id: &str,
    ) -> Result<DatabaseConnectionProfile, AdminClientError> {
        let response = self
            .request(&format!("/_admin/connections/{id}/test"))
            .method(Method::POST)
            .send()
            .await
            .map_err(network)?;
        // The endpoint answers with the refreshed profile itself.
        Self::read(response).await
    }

    pub async fn activate_connection(
        &self,
        id: &str,
    ) -> Result<Vec<DatabaseConnectionProfile>, AdminClientError> {
        let response = self
            .request(&format!("/_admin/connections/{id}/activate"))
            .method(Method::POST)
            .send()
            .await
            .map_err(network)?;
        Self::read(response).await
    }
}

fn network(error: gloo_net::Error) -> AdminClientError {
    AdminClientError {
        status: 0,
        message: error.to_string(),
    }
}

/// Helper used by tests and the wizard: does this password satisfy the server
/// rule? Mirrors `admin_auth::password::MIN_PASSWORD_LEN` without pulling the
/// server crate into WASM.
pub const MIN_PASSWORD_LEN: usize = 8;

pub fn password_problem(password: &str) -> Option<String> {
    if password.chars().count() < MIN_PASSWORD_LEN {
        Some(format!(
            "Use at least {MIN_PASSWORD_LEN} characters; a passphrase is fine."
        ))
    } else {
        None
    }
}

pub fn email_problem(email: &str) -> Option<String> {
    let email = email.trim();
    let Some((local, domain)) = email.split_once('@') else {
        return Some("Enter an email address like ada@example.com".to_string());
    };
    if local.is_empty() || domain.is_empty() || !domain.contains('.') || email.contains(' ') {
        Some("Enter an email address like ada@example.com".to_string())
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_passwords_like_the_server() {
        assert!(password_problem("short").is_some());
        assert!(password_problem("long enough").is_none());
    }

    #[test]
    fn validates_email_shapes() {
        assert!(email_problem("ada@example.com").is_none());
        assert!(email_problem("ada").is_some());
        assert!(email_problem("ada@localhost").is_some());
        assert!(email_problem("ada @example.com").is_some());
    }

    #[test]
    fn add_connection_request_serialises_optional_fields() {
        let request = AddConnectionRequest {
            name: "Reporting".into(),
            driver: "sqlite".into(),
            connection_uri: "sqlite://./data/reporting.db".into(),
            database_name: String::new(),
            max_pool_size: Some(8),
            auth_token: None,
        };
        let json = serde_json::to_value(&request).unwrap();
        assert_eq!(json["driver"], "sqlite");
        assert_eq!(json["max_pool_size"], 8);
        assert!(json.get("auth_token").is_none());

        let parsed: AddConnectionRequest = serde_json::from_value(serde_json::json!({
            "name": "Minimal",
            "driver": "memory",
            "connection_uri": "memory://local"
        }))
        .unwrap();
        assert_eq!(parsed.database_name, "");
        assert_eq!(parsed.max_pool_size, None);
    }

    #[test]
    fn base_urls_lose_their_trailing_slash() {
        let client = AdminClient::new("http://127.0.0.1:3000/api/");
        assert_eq!(
            client.url("/_admin/setup"),
            "http://127.0.0.1:3000/api/_admin/setup"
        );
    }
}
