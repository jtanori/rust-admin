//! Admin Axum federated search endpoint.
//!
//! `GET /api/_admin/search?q=&resources=&limit=` is mounted only when a
//! [`SearchProvider`] is configured via
//! [`AdminAxumRouter::with_search_provider`](crate::AdminAxumRouter::with_search_provider).
//!
//! Authorization is server-side: session mode resolves the caller from the
//! verified session cookie (never from query parameters or `x-admin-role`),
//! development-header mode resolves it through [`AuthGuard::role`], and every
//! provider result is filtered through [`SearchAccessPolicy`] for resource
//! list access and record show access before serialization.

use crate::AuthGuard;
use admin_core::{
    filter_search_results, group_search_results, Role, SearchAccessPolicy, SearchCaller,
    SearchError, SearchRequest, SearchResult, SharedSearchProvider, DEFAULT_SEARCH_LIMIT,
    MAX_SEARCH_LIMIT,
};
use axum::{
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
    routing::get,
    Json, Router,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;

/// Maximum federated search provider calls running at once; beyond it the
/// endpoint answers `429 RATE_LIMITED` instead of queueing unbounded work.
pub const MAX_CONCURRENT_SEARCH: usize = 4;

/// State for the search endpoint.
#[derive(Clone)]
pub struct SearchState {
    /// Auth guard for session/development-header mode.
    pub auth: AuthGuard,
    /// Configured federated search provider.
    pub provider: SharedSearchProvider,
    /// Server-side result authorization policy.
    pub policy: Arc<dyn SearchAccessPolicy>,
    /// Bounds in-flight provider calls; a permit is held until the provider
    /// future settles.
    pub semaphore: Arc<tokio::sync::Semaphore>,
}

/// Query parameters for the search endpoint.
#[derive(Debug, Deserialize)]
pub struct SearchQuery {
    /// Search query string.
    pub q: String,
    /// Optional comma-separated resource filter.
    #[serde(default)]
    pub resources: Option<String>,
    /// Requested maximum number of results (clamped to `1..=100`).
    #[serde(default)]
    pub limit: Option<usize>,
}

/// Response DTO returned by `GET /api/_admin/search`.
#[derive(Debug, Serialize)]
pub struct SearchResponse {
    /// Filtered flat result list.
    pub results: Vec<SearchResult>,
    /// Filtered results grouped by resource for display.
    pub grouped: Vec<admin_core::SearchGroup>,
    /// Total number of returned results.
    pub total: usize,
}

fn error_response(error: SearchError) -> (StatusCode, String) {
    let (status, code, message) = match error {
        SearchError::InvalidRequest(_) => (
            StatusCode::BAD_REQUEST,
            "INVALID_REQUEST",
            "invalid search request".to_string(),
        ),
        SearchError::Unauthorized(_) => (
            StatusCode::UNAUTHORIZED,
            "UNAUTHORIZED",
            "authentication required".to_string(),
        ),
        SearchError::NotConfigured => (
            StatusCode::SERVICE_UNAVAILABLE,
            "NOT_CONFIGURED",
            "search provider not configured".to_string(),
        ),
        SearchError::Timeout => (
            StatusCode::REQUEST_TIMEOUT,
            "TIMEOUT",
            "search timed out".to_string(),
        ),
        SearchError::RateLimited => (
            StatusCode::TOO_MANY_REQUESTS,
            "RATE_LIMITED",
            "search rate limited".to_string(),
        ),
        SearchError::Upstream(_) => (
            StatusCode::BAD_GATEWAY,
            "UPSTREAM_ERROR",
            "upstream search failed".to_string(),
        ),
        SearchError::Provider(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "PROVIDER_ERROR",
            "search provider failed".to_string(),
        ),
    };
    (status, format!("{code}: {message}"))
}

/// GET /api/_admin/search — federated search.
#[axum::debug_handler]
pub async fn search(
    State(state): State<SearchState>,
    headers: HeaderMap,
    Query(query): Query<SearchQuery>,
) -> Result<Json<SearchResponse>, (StatusCode, String)> {
    // Resolve the caller from the trusted identity source. Session mode never
    // reads the client-supplied role header; development-header mode follows
    // the router's configured header policy.
    let caller = if let Some(user) = state.auth.user(&headers) {
        SearchCaller {
            role: user.role,
            subject: Some(user.id),
        }
    } else if state.auth.is_session_mode() {
        return Err(error_response(SearchError::Unauthorized(
            "authentication required".to_string(),
        )));
    } else {
        SearchCaller {
            role: state.auth.role(&headers).unwrap_or(Role::Admin),
            subject: None,
        }
    };

    let resources = query.resources.map(|raw| {
        raw.split(',')
            .map(str::trim)
            .filter(|resource| !resource.is_empty())
            .map(str::to_string)
            .collect::<Vec<_>>()
    });
    let request = SearchRequest {
        query: query.q,
        resources,
        limit: Some(query.limit.unwrap_or(DEFAULT_SEARCH_LIMIT)),
    }
    .normalized();
    let response_limit = request.effective_limit();
    // Ask the provider for the full candidate window, then apply authorization
    // and only afterwards truncate to the caller's requested limit. Passing the
    // small response limit to the provider could let denied matches consume it
    // and hide allowed results.
    let provider_request = SearchRequest {
        limit: Some(MAX_SEARCH_LIMIT),
        ..request
    };

    let permit = state
        .semaphore
        .clone()
        .try_acquire_owned()
        .map_err(|_| error_response(SearchError::RateLimited))?;
    let results = state
        .provider
        .search(provider_request, caller.clone())
        .await
        .map_err(error_response)?;
    drop(permit);

    // Defense in depth: even a provider that ignores authorization cannot
    // leak a resource or record the caller may not read.
    let filtered: Vec<SearchResult> =
        filter_search_results(results, &caller, state.policy.as_ref())
            .into_iter()
            .take(response_limit)
            .collect();
    let grouped = group_search_results(filtered.clone(), &HashMap::new());

    Ok(Json(SearchResponse {
        total: filtered.len(),
        results: filtered,
        grouped,
    }))
}

/// Builds the federated search router mounted at
/// `/api/_admin/search`.
///
/// [`AdminAxumRouter::with_search_provider`](crate::AdminAxumRouter::with_search_provider)
/// merges this router only when a provider is configured.
pub fn search_router(
    auth: AuthGuard,
    provider: SharedSearchProvider,
    policy: Arc<dyn SearchAccessPolicy>,
) -> Router {
    search_router_with_limit(auth, provider, policy, MAX_CONCURRENT_SEARCH)
}

fn search_router_with_limit(
    auth: AuthGuard,
    provider: SharedSearchProvider,
    policy: Arc<dyn SearchAccessPolicy>,
    max_concurrent: usize,
) -> Router {
    let state = SearchState {
        auth,
        provider,
        policy,
        semaphore: Arc::new(tokio::sync::Semaphore::new(max_concurrent)),
    };
    Router::new()
        .route("/api/_admin/search", get(search))
        .with_state(state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use admin_auth::{AuthService, SessionSigner, UserStore};
    use admin_core::{RecordId, RoleSearchPolicy};
    use axum::{
        body::Body,
        http::{header, Request},
    };
    use std::sync::Mutex;
    use tokio::sync::Notify;
    use tower::ServiceExt;

    #[derive(Default)]
    struct Capture {
        request: Option<SearchRequest>,
        caller: Option<SearchCaller>,
    }

    struct MockProvider {
        results: Vec<SearchResult>,
        error: Option<SearchError>,
        capture: Arc<Mutex<Capture>>,
    }

    impl MockProvider {
        fn returning(results: Vec<SearchResult>) -> Arc<Self> {
            Arc::new(Self {
                results,
                error: None,
                capture: Arc::new(Mutex::new(Capture::default())),
            })
        }

        fn failing(error: SearchError) -> Arc<Self> {
            Arc::new(Self {
                results: Vec::new(),
                error: Some(error),
                capture: Arc::new(Mutex::new(Capture::default())),
            })
        }
    }

    #[async_trait::async_trait]
    impl admin_core::SearchProvider for MockProvider {
        async fn search(
            &self,
            request: SearchRequest,
            caller: SearchCaller,
        ) -> Result<Vec<SearchResult>, SearchError> {
            {
                let mut capture = self.capture.lock().unwrap();
                capture.request = Some(request.clone());
                capture.caller = Some(caller);
            }
            if let Some(error) = &self.error {
                return Err(error.clone());
            }
            Ok(self.results.clone())
        }
    }

    fn result(resource: &str, id: u64, title: &str) -> SearchResult {
        SearchResult {
            id: RecordId::Number(id),
            resource: resource.to_string(),
            resource_label: None,
            title: title.to_string(),
            description: None,
            url: None,
            score: None,
        }
    }

    fn app(provider: SharedSearchProvider, policy: Arc<dyn SearchAccessPolicy>) -> Router {
        search_router(AuthGuard::development(), provider, policy)
    }

    fn access_policy() -> Arc<dyn SearchAccessPolicy> {
        Arc::new(RoleSearchPolicy::new())
    }

    async fn body_text(response: axum::response::Response) -> String {
        let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
            .await
            .unwrap();
        String::from_utf8_lossy(&bytes).into_owned()
    }

    #[tokio::test]
    async fn development_mode_returns_grouped_results() {
        let provider = MockProvider::returning(vec![
            result("orders", 2, "Order 2"),
            result("customers", 1, "Customer 1"),
        ]);
        let app = app(provider.clone(), access_policy());
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/_admin/search?q=acme")
                    .header("x-admin-role", "Viewer")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = body_text(response).await;
        let json: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(json["total"], 2);
        assert_eq!(json["results"][0]["resource"], "orders");
        assert_eq!(json["grouped"][0]["resource"], "customers");
        assert_eq!(json["grouped"][1]["resource"], "orders");

        let capture = provider.capture.lock().unwrap();
        let caller = capture.caller.as_ref().unwrap();
        assert_eq!(caller.role, Role::Viewer);
        assert_eq!(caller.subject, None);
        assert_eq!(capture.request.as_ref().unwrap().query, "acme");
    }

    #[tokio::test]
    async fn provider_results_are_filtered_and_limited() {
        let provider = MockProvider::returning(vec![
            result("customers", 1, "Customer 1"),
            result("customers", 2, "Customer 2"),
            result("orders", 10, "Order 10"),
        ]);
        let policy = Arc::new(
            RoleSearchPolicy::new()
                .deny_resource(Role::Viewer, "orders")
                .deny_record(Role::Viewer, "customers", RecordId::Number(2)),
        );
        let app = app(provider.clone(), policy);
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/_admin/search?q=acme&limit=1000&resources=customers,orders")
                    .header("x-admin-role", "Viewer")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let json: serde_json::Value = serde_json::from_str(&body_text(response).await).unwrap();
        assert_eq!(json["total"], 1);
        assert_eq!(json["results"][0]["id"], 1);
        assert_eq!(json["grouped"].as_array().unwrap().len(), 1);

        let capture = provider.capture.lock().unwrap();
        let request = capture.request.as_ref().unwrap();
        assert_eq!(request.limit, Some(admin_core::MAX_SEARCH_LIMIT));
        assert_eq!(
            request.resources,
            Some(vec!["customers".to_string(), "orders".to_string()])
        );
    }

    #[tokio::test]
    async fn limit_is_clamped_to_at_least_one() {
        let provider = MockProvider::returning(vec![
            result("customers", 1, "Customer 1"),
            result("customers", 2, "Customer 2"),
        ]);
        let app = app(provider.clone(), access_policy());
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/_admin/search?q=acme&limit=0")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let json: serde_json::Value = serde_json::from_str(&body_text(response).await).unwrap();
        assert_eq!(json["total"], 1);

        let capture = provider.capture.lock().unwrap();
        assert_eq!(
            capture.request.as_ref().unwrap().limit,
            Some(admin_core::MAX_SEARCH_LIMIT)
        );
    }

    #[tokio::test]
    async fn session_mode_requires_auth_and_ignores_role_header() {
        let store = Arc::new(UserStore::new());
        let signer = SessionSigner::new("a-32-byte-secret-for-tests-0123456", 3600).unwrap();
        let service = AuthService::new(store, signer);
        let cookie_name = service.cookie_name().to_string();
        let (user, token) = service
            .bootstrap("ada@example.com", "Ada", "super-secret-1")
            .unwrap();
        let provider = MockProvider::returning(vec![result("customers", 1, "Customer 1")]);
        let app = search_router(
            AuthGuard::session(service),
            provider.clone(),
            access_policy(),
        );

        // No cookie -> 401 even if a role header is supplied.
        let unauthorized = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/_admin/search?q=acme")
                    .header("x-admin-role", "Admin")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);
        assert!(provider.capture.lock().unwrap().caller.is_none());

        // A valid session succeeds and the trusted role wins over the header.
        let authorized = app
            .oneshot(
                Request::builder()
                    .uri("/api/_admin/search?q=acme")
                    .header(header::COOKIE, format!("{cookie_name}={token}"))
                    .header("x-admin-role", "Viewer")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(authorized.status(), StatusCode::OK);
        let capture = provider.capture.lock().unwrap();
        let caller = capture.caller.as_ref().unwrap();
        assert_eq!(caller.role, Role::Admin);
        assert_eq!(caller.subject.as_deref(), Some(user.id.as_str()));
    }

    #[tokio::test]
    async fn errors_are_mapped_and_sanitized() {
        let cases = [
            (
                SearchError::InvalidRequest("bad query".into()),
                StatusCode::BAD_REQUEST,
                "INVALID_REQUEST",
            ),
            (
                SearchError::Unauthorized("nope".into()),
                StatusCode::UNAUTHORIZED,
                "UNAUTHORIZED",
            ),
            (
                SearchError::NotConfigured,
                StatusCode::SERVICE_UNAVAILABLE,
                "NOT_CONFIGURED",
            ),
            (SearchError::Timeout, StatusCode::REQUEST_TIMEOUT, "TIMEOUT"),
            (
                SearchError::RateLimited,
                StatusCode::TOO_MANY_REQUESTS,
                "RATE_LIMITED",
            ),
            (
                SearchError::Upstream("secret upstream detail".into()),
                StatusCode::BAD_GATEWAY,
                "UPSTREAM_ERROR",
            ),
            (
                SearchError::Provider("secret internal trace".into()),
                StatusCode::INTERNAL_SERVER_ERROR,
                "PROVIDER_ERROR",
            ),
        ];

        for (error, expected_status, expected_code) in cases {
            let provider = MockProvider::failing(error);
            let app = app(provider, access_policy());
            let response = app
                .oneshot(
                    Request::builder()
                        .uri("/api/_admin/search?q=acme")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), expected_status);
            let body = body_text(response).await;
            assert!(body.starts_with(&format!("{expected_code}: ")), "{body}");
            assert!(!body.contains("secret"), "{body}");
        }
    }

    #[tokio::test]
    async fn route_is_unclaimed_without_a_provider() {
        let app = crate::AdminAxumRouter::new().into_router();
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/_admin/search?q=acme")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn endpoint_is_mounted_through_admin_router() {
        let provider = MockProvider::returning(vec![result("customers", 1, "Customer 1")]);
        let app = crate::AdminAxumRouter::new()
            .with_search_provider(provider)
            .into_router();
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/_admin/search?q=acme")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
    }

    struct BlockingProvider {
        started: Arc<Notify>,
        release: Arc<Notify>,
    }

    #[async_trait::async_trait]
    impl admin_core::SearchProvider for BlockingProvider {
        async fn search(
            &self,
            _request: SearchRequest,
            _caller: SearchCaller,
        ) -> Result<Vec<SearchResult>, SearchError> {
            self.started.notify_one();
            self.release.notified().await;
            Ok(vec![result("customers", 1, "Customer 1")])
        }
    }

    #[tokio::test]
    async fn concurrent_provider_calls_are_bounded() {
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let provider = Arc::new(BlockingProvider {
            started: started.clone(),
            release: release.clone(),
        });
        let app = search_router_with_limit(AuthGuard::development(), provider, access_policy(), 1);

        let first_app = app.clone();
        let first = tokio::spawn(async move {
            first_app
                .oneshot(
                    Request::builder()
                        .uri("/api/_admin/search?q=acme")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap()
        });
        started.notified().await;

        let rejected = app
            .oneshot(
                Request::builder()
                    .uri("/api/_admin/search?q=acme")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(rejected.status(), StatusCode::TOO_MANY_REQUESTS);
        let body = body_text(rejected).await;
        assert!(body.starts_with("RATE_LIMITED: "), "{body}");

        release.notify_one();
        let first = first.await.unwrap();
        assert_eq!(first.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn authorization_runs_before_response_limit() {
        let provider: SharedSearchProvider = Arc::new(
            admin_core::InMemorySearchProvider::new()
                .with_result(result("billing", 1, "Acme billing"))
                .with_result(result("customers", 2, "Acme customer")),
        );
        let policy = Arc::new(RoleSearchPolicy::new().deny_resource(Role::Viewer, "billing"));
        let app = search_router(AuthGuard::development(), provider, policy);
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/_admin/search?q=acme&limit=1")
                    .header("x-admin-role", "Viewer")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let json: serde_json::Value = serde_json::from_str(&body_text(response).await).unwrap();
        assert_eq!(json["total"], 1);
        assert_eq!(json["results"][0]["resource"], "customers");
        assert_eq!(json["results"][0]["id"], 2);
    }

    #[tokio::test]
    async fn admin_router_applies_configured_policy() {
        let provider = MockProvider::returning(vec![
            result("customers", 1, "Customer 1"),
            result("customers", 2, "Customer 2"),
        ]);
        let policy = Arc::new(RoleSearchPolicy::new().deny_record(
            Role::Admin,
            "customers",
            RecordId::Number(2),
        ));
        let app = crate::AdminAxumRouter::new()
            .with_search_provider(provider)
            .with_search_policy(policy)
            .into_router();
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/_admin/search?q=acme")
                    .header("x-admin-role", "Admin")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let json: serde_json::Value = serde_json::from_str(&body_text(response).await).unwrap();
        assert_eq!(json["total"], 1);
        assert_eq!(json["results"][0]["id"], 1);
    }
}
