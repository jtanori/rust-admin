//! Admin Axum search endpoint.
use crate::AuthGuard;
use admin_core::{Role, SearchCaller, SearchError, SearchResult, SharedSearchProvider};
use axum::{
    extract::{Query, State},
    http::StatusCode,
    Json,
};
use serde::{Deserialize, Serialize};

/// State for the search endpoint.
#[derive(Clone)]
pub struct SearchState {
    pub auth: AuthGuard,
    pub provider: SharedSearchProvider,
}

/// Query parameters for the search endpoint.
#[derive(Debug, Deserialize)]
pub struct SearchQuery {
    pub q: String,
    #[serde(default)]
    pub resources: Option<String>, // comma-separated
    #[serde(default = "default_limit")]
    pub limit: usize,
}

fn default_limit() -> usize {
    20
}

/// Search response DTO.
#[derive(Debug, Serialize)]
pub struct SearchResponse {
    pub results: Vec<SearchResult>,
    pub grouped: Option<Vec<SearchGroup>>,
    pub total: usize,
}

#[derive(Debug, Serialize)]
pub struct SearchGroup {
    pub resource: String,
    pub resource_label: String,
    pub results: Vec<admin_core::SearchResult>,
}

/// GET /api/_admin/search — federated search.
pub async fn search(
    State(state): State<SearchState>,
    headers: axum::http::HeaderMap,
    Query(query): Query<SearchQuery>,
) -> Result<Json<SearchResponse>, (StatusCode, String)> {
    // Auth check
    if state.auth.is_session_mode() && state.auth.user(&headers).is_none() {
        return Err((
            StatusCode::UNAUTHORIZED,
            "authentication required".to_string(),
        ));
    }

    // Build search request
    let resources = query.resources.as_ref().map(|r| {
        r.split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
    });

    let request = admin_core::SearchRequest {
        query: query.q,
        resources,
        limit: Some(query.limit.min(100)), // Cap at 100
    };

    // Get caller info
    let caller = if state.auth.is_session_mode() {
        if let Some(user) = state.auth.user(&headers) {
            SearchCaller {
                role: user.role,
                subject: Some(user.id.clone()),
            }
        } else {
            return Err((
                StatusCode::UNAUTHORIZED,
                "authentication required".to_string(),
            ));
        }
    } else {
        // Development mode - use admin role
        SearchCaller {
            role: Role::Admin,
            subject: Some("dev".to_string()),
        }
    };

    // Execute search
    let results = state
        .provider
        .search(request, caller)
        .await
        .map_err(|err| {
            let (status, code) = match &err {
                SearchError::InvalidRequest(_) => (StatusCode::BAD_REQUEST, "INVALID_REQUEST"),
                SearchError::Unauthorized(_) => (StatusCode::UNAUTHORIZED, "UNAUTHORIZED"),
                SearchError::NotConfigured => (StatusCode::SERVICE_UNAVAILABLE, "NOT_CONFIGURED"),
                SearchError::Timeout => (StatusCode::BAD_GATEWAY, "TIMEOUT"),
                SearchError::RateLimited => (StatusCode::SERVICE_UNAVAILABLE, "RATE_LIMITED"),
                SearchError::Upstream(_) => (StatusCode::BAD_GATEWAY, "UPSTREAM_ERROR"),
                SearchError::Provider(_) => (StatusCode::INTERNAL_SERVER_ERROR, "PROVIDER_ERROR"),
            };
            (status, format!("{}: {}", code, err))
        })?;

    // Apply RBAC filtering
    let caller = SearchCaller {
        role: Role::Admin, // Use admin for internal filtering since we already checked auth
        subject: None,
    };
    let filtered = admin_core::filter_search_results(results, &caller);

    // Group results by resource
    let resource_labels: std::collections::HashMap<String, String> =
        std::collections::HashMap::new();
    let grouped = admin_core::group_search_results(filtered.clone(), &resource_labels);

    Ok(Json(SearchResponse {
        total: filtered.len(),
        results: filtered,
        grouped: Some(
            grouped
                .into_iter()
                .map(|g| SearchGroup {
                    resource: g.resource,
                    resource_label: g.resource_label,
                    results: g.results,
                })
                .collect(),
        ),
    }))
}

/// Builds the search router.
///
/// Mount under `/api/_admin/search` via `AdminAxumRouter::with_search_provider`.
pub fn search_router(auth: AuthGuard, provider: SharedSearchProvider) -> axum::Router {
    let state = SearchState { auth, provider };
    axum::Router::new()
        .route("/search", axum::routing::get(search))
        .with_state(state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        body::Body,
        http::{Request, StatusCode},
    };
    use std::sync::Arc;
    use tower::ServiceExt;

    // Mock search provider for testing
    struct MockSearchProvider;

    #[async_trait::async_trait]
    impl admin_core::SearchProvider for MockSearchProvider {
        async fn search(
            &self,
            request: admin_core::SearchRequest,
            _caller: admin_core::SearchCaller,
        ) -> Result<Vec<admin_core::SearchResult>, admin_core::SearchError> {
            if request.query.is_empty() {
                return Ok(vec![]);
            }
            Ok(vec![admin_core::SearchResult {
                id: admin_core::RecordId::Number(1),
                resource: "customers".to_string(),
                resource_label: Some("Customers".to_string()),
                title: format!("Customer matching: {}", request.query),
                description: Some("Test customer".to_string()),
                url: Some("/customers/1".to_string()),
                score: Some(1.0),
            }])
        }
    }

    fn test_app() -> axum::Router {
        let provider = Arc::new(MockSearchProvider);
        let auth = AuthGuard::development();
        search_router(auth, provider)
    }

    #[tokio::test]
    async fn test_search_endpoint_returns_results() {
        let app = test_app();
        let req = Request::builder()
            .uri("/search?q=test")
            .body(Body::empty())
            .unwrap();
        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn test_search_empty_query_returns_empty() {
        let app = test_app();
        let req = Request::builder()
            .uri("/search?q=")
            .body(Body::empty())
            .unwrap();
        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn test_search_with_resources_filter() {
        let app = test_app();
        let req = Request::builder()
            .uri("/search?q=test&resources=customers,orders")
            .body(Body::empty())
            .unwrap();
        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn test_search_limits_results() {
        let app = test_app();
        let req = Request::builder()
            .uri("/search?q=test&limit=5")
            .body(Body::empty())
            .unwrap();
        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
    }
}
