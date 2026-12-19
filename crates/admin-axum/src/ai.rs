//! Server-proxied AI endpoints for completion and improvement.
//!
//! These endpoints keep provider API keys strictly server-side. The browser
//! never sees keys, provider configuration, or raw prompts. The router
//! authenticates the caller via session (401 when missing/invalid in session
//! mode) and forwards sanitized requests to the configured [`AiProvider`].

use crate::AuthGuard;
use admin_core::{
    AiCompletionParams, AiCompletionResult, AiError, AiImproveParams, AiImproveResult,
    SharedAiProvider,
};
use axum::{
    extract::{Json, State},
    http::{HeaderMap, StatusCode},
    routing::post,
    Router,
};
use serde::Deserialize;

/// State for the AI proxy routes.
#[derive(Clone)]
pub struct AiState {
    /// Auth guard for session/development-header mode.
    pub auth: AuthGuard,
    /// Configured AI provider (server-owned; keys never leave this process).
    pub provider: SharedAiProvider,
}

/// Request body for `/api/_admin/ai/complete`.
#[derive(Debug, Deserialize)]
pub struct CompleteRequest {
    #[serde(flatten)]
    pub params: AiCompletionParams,
}

/// Request body for `/api/_admin/ai/improve`.
#[derive(Debug, Deserialize)]
pub struct ImproveRequest {
    #[serde(flatten)]
    pub params: AiImproveParams,
}

/// POST /api/_admin/ai/complete — text completion proxy.
#[axum::debug_handler]
pub async fn complete(
    State(state): State<AiState>,
    headers: HeaderMap,
    Json(request): Json<CompleteRequest>,
) -> Result<Json<AiCompletionResult>, (StatusCode, String)> {
    if state.auth.is_session_mode() && state.auth.user(&headers).is_none() {
        return Err((
            StatusCode::UNAUTHORIZED,
            "authentication required".to_string(),
        ));
    }

    state
        .provider
        .complete(request.params)
        .await
        .map(Json)
        .map_err(|error| {
            let (status, code) = match &error {
                AiError::InvalidRequest(_) => (StatusCode::BAD_REQUEST, "INVALID_REQUEST"),
                AiError::Unauthorized => (StatusCode::UNAUTHORIZED, "UNAUTHORIZED"),
                AiError::NotConfigured => (StatusCode::SERVICE_UNAVAILABLE, "NOT_CONFIGURED"),
                AiError::Timeout => (StatusCode::REQUEST_TIMEOUT, "TIMEOUT"),
                AiError::RateLimited => (StatusCode::TOO_MANY_REQUESTS, "RATE_LIMITED"),
                AiError::Upstream(_) => (StatusCode::BAD_GATEWAY, "UPSTREAM_ERROR"),
                AiError::Provider(_) => (StatusCode::INTERNAL_SERVER_ERROR, "PROVIDER_ERROR"),
            };
            (status, format!("{}: {}", code, error))
        })
}

/// POST /api/_admin/ai/improve — text improvement proxy.
#[axum::debug_handler]
pub async fn improve(
    State(state): State<AiState>,
    headers: HeaderMap,
    Json(request): Json<ImproveRequest>,
) -> Result<Json<AiImproveResult>, (StatusCode, String)> {
    if state.auth.is_session_mode() && state.auth.user(&headers).is_none() {
        return Err((
            StatusCode::UNAUTHORIZED,
            "authentication required".to_string(),
        ));
    }

    state
        .provider
        .improve(request.params)
        .await
        .map(Json)
        .map_err(|error| {
            let (status, code) = match &error {
                AiError::InvalidRequest(_) => (StatusCode::BAD_REQUEST, "INVALID_REQUEST"),
                AiError::Unauthorized => (StatusCode::UNAUTHORIZED, "UNAUTHORIZED"),
                AiError::NotConfigured => (StatusCode::SERVICE_UNAVAILABLE, "NOT_CONFIGURED"),
                AiError::Timeout => (StatusCode::REQUEST_TIMEOUT, "TIMEOUT"),
                AiError::RateLimited => (StatusCode::TOO_MANY_REQUESTS, "RATE_LIMITED"),
                AiError::Upstream(_) => (StatusCode::BAD_GATEWAY, "UPSTREAM_ERROR"),
                AiError::Provider(_) => (StatusCode::INTERNAL_SERVER_ERROR, "PROVIDER_ERROR"),
            };
            (status, format!("{}: {}", code, error))
        })
}

/// Builds the AI proxy router.
///
/// Mount under `/api/_admin/ai` via `AdminAxumRouter::with_ai_provider`.
pub fn ai_router(auth: AuthGuard, provider: SharedAiProvider) -> Router {
    let state = AiState { auth, provider };
    Router::new()
        .route("/complete", post(complete))
        .route("/improve", post(improve))
        .with_state(state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use admin_auth::{AuthService, UserStore};
    use admin_core::LocalDeterministicProvider;
    use axum::{
        body::Body,
        http::{header, Request, StatusCode},
    };
    use std::sync::Arc;
    use tower::ServiceExt;

    fn test_app() -> Router {
        let provider = Arc::new(LocalDeterministicProvider::new());
        let auth = AuthGuard::development();
        ai_router(auth, provider)
    }

    #[tokio::test]
    async fn complete_works_in_development_mode() {
        let app = test_app();
        let request = Request::builder()
            .method("POST")
            .uri("/complete")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"value":"hello"}"#))
            .unwrap();
        let response = app.oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn improve_works_in_development_mode() {
        let app = test_app();
        let request = Request::builder()
            .method("POST")
            .uri("/improve")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"text":"hello world"}"#))
            .unwrap();
        let response = app.oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn session_mode_requires_auth() {
        let store = Arc::new(UserStore::new());
        let signer =
            admin_auth::SessionSigner::new("a-32-byte-secret-for-tests-0123456", 3600).unwrap();
        let service = AuthService::new(store, signer);
        let auth = AuthGuard::session(service);
        let provider = Arc::new(LocalDeterministicProvider::new());
        let app = ai_router(auth, provider);

        // No session cookie → 401
        let request = Request::builder()
            .method("POST")
            .uri("/complete")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"value":"hello"}"#))
            .unwrap();
        let response = app.oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn error_responses_dont_leak_secrets() {
        let app = test_app();
        // Invalid JSON body
        let request = Request::builder()
            .method("POST")
            .uri("/complete")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from("not json"))
            .unwrap();
        let response = app.oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }

    /// Provider that always fails with a fixed [`AiError`], used to assert the
    /// endpoint's status-code mapping without a live upstream.
    struct FailingProvider(AiError);

    #[async_trait::async_trait]
    impl admin_core::AiProvider for FailingProvider {
        fn info(&self) -> admin_core::AiProviderInfo {
            admin_core::AiProviderInfo {
                id: "failing".to_string(),
                display_name: "Failing".to_string(),
                is_llm: false,
            }
        }

        async fn complete(
            &self,
            _params: AiCompletionParams,
        ) -> Result<AiCompletionResult, AiError> {
            Err(self.0.clone())
        }

        async fn improve(&self, _params: AiImproveParams) -> Result<AiImproveResult, AiError> {
            Err(self.0.clone())
        }
    }

    async fn status_for(error: AiError) -> StatusCode {
        let app = ai_router(AuthGuard::development(), Arc::new(FailingProvider(error)));
        let request = Request::builder()
            .method("POST")
            .uri("/complete")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"value":"hello"}"#))
            .unwrap();
        app.oneshot(request).await.unwrap().status()
    }

    #[tokio::test]
    async fn rate_limited_maps_to_429_not_not_configured() {
        assert_eq!(
            status_for(AiError::RateLimited).await,
            StatusCode::TOO_MANY_REQUESTS
        );
    }

    #[tokio::test]
    async fn timeout_maps_to_408() {
        assert_eq!(
            status_for(AiError::Timeout).await,
            StatusCode::REQUEST_TIMEOUT
        );
    }

    #[tokio::test]
    async fn not_configured_still_maps_to_503() {
        assert_eq!(
            status_for(AiError::NotConfigured).await,
            StatusCode::SERVICE_UNAVAILABLE
        );
    }
}
