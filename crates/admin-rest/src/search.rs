//! WASM HTTP federated search provider built on `gloo-net`.
//!
//! [`RestSearchProvider`] forwards [`SearchRequest`]s to the server-side
//! `GET /api/_admin/search` endpoint. Authorization is enforced by the server;
//! this transport only carries the optional development `x-admin-role` header
//! and the session cookie credentials, mirroring [`crate::RestDataProvider`].

use admin_core::{SearchError, SearchRequest, SearchResult, MAX_SEARCH_LIMIT};
use std::sync::Arc;

const SEARCH_ENDPOINT_PATH: &str = "/_admin/search";

/// Resolves the full search endpoint URL for an API root such as
/// `http://127.0.0.1:3000/api`.
pub fn search_endpoint(base_url: &str) -> String {
    format!("{}{SEARCH_ENDPOINT_PATH}", base_url.trim_end_matches('/'))
}

/// Builds the raw query pairs sent to `/api/_admin/search`.
///
/// `resources` is joined with commas and the optional limit is clamped to
/// `1..=MAX_SEARCH_LIMIT`.
pub fn search_query_pairs(request: &SearchRequest) -> Vec<(String, String)> {
    let mut pairs = vec![("q".to_string(), request.query.clone())];
    if let Some(resources) = request.normalized_resources() {
        pairs.push(("resources".to_string(), resources.join(",")));
    }
    if let Some(limit) = request.limit {
        pairs.push((
            "limit".to_string(),
            limit.clamp(1, MAX_SEARCH_LIMIT).to_string(),
        ));
    }
    pairs
}

/// Builds the percent-encoded search URL for `request`.
pub fn search_url(base_url: &str, request: &SearchRequest) -> String {
    let query = search_query_pairs(request)
        .into_iter()
        .map(|(key, value)| format!("{}={}", encode_component(&key), encode_component(&value)))
        .collect::<Vec<_>>()
        .join("&");
    format!("{}?{}", search_endpoint(base_url), query)
}

fn encode_component(raw: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(raw.len());
    for byte in raw.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(byte as char);
        } else {
            out.push('%');
            out.push(HEX[(byte >> 4) as usize] as char);
            out.push(HEX[(byte & 0x0f) as usize] as char);
        }
    }
    out
}

/// Maps an HTTP error status/body from `GET /api/_admin/search` to a
/// [`SearchError`].
///
/// The server emits `CODE: message` bodies; unknown codes/plain bodies fall
/// back to status-based mapping.
pub fn map_search_error(status: u16, body: &str) -> SearchError {
    if let Some((code, message)) = body.split_once(": ") {
        let message = message.trim().to_string();
        match code {
            "NOT_CONFIGURED" => return SearchError::NotConfigured,
            "UNAUTHORIZED" => return SearchError::Unauthorized(message),
            "RATE_LIMITED" => return SearchError::RateLimited,
            "TIMEOUT" => return SearchError::Timeout,
            "UPSTREAM_ERROR" => return SearchError::Upstream(message),
            "INVALID_REQUEST" => return SearchError::InvalidRequest(message),
            "PROVIDER_ERROR" => return SearchError::Provider(message),
            _ => {}
        }
    }

    let trimmed = body.trim();
    let detail = if trimmed.is_empty() {
        format!("HTTP {status}")
    } else {
        format!("HTTP {status}: {trimmed}")
    };
    match status {
        400 => SearchError::InvalidRequest(if trimmed.is_empty() {
            "bad request".to_string()
        } else {
            trimmed.to_string()
        }),
        401 => SearchError::Unauthorized(if trimmed.is_empty() {
            "authentication required".to_string()
        } else {
            trimmed.to_string()
        }),
        403 => SearchError::Unauthorized("forbidden".to_string()),
        408 => SearchError::Timeout,
        429 => SearchError::RateLimited,
        502 => SearchError::Upstream(if trimmed.is_empty() {
            "bad gateway".to_string()
        } else {
            trimmed.to_string()
        }),
        503 => SearchError::NotConfigured,
        500 => SearchError::Provider(if trimmed.is_empty() {
            "internal server error".to_string()
        } else {
            trimmed.to_string()
        }),
        _ => SearchError::Provider(detail),
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm {
    use super::*;
    use admin_core::{Role, SearchCaller, SearchProvider};
    use async_trait::async_trait;
    use futures::channel::oneshot;
    use gloo_net::http::{Request, RequestBuilder};
    use leptos::prelude::{GetUntracked, ReadSignal};
    use serde::Deserialize;
    use web_sys::RequestCredentials;

    #[derive(Debug, Deserialize)]
    struct SearchResponseBody {
        results: Vec<SearchResult>,
    }

    /// WASM HTTP federated search provider.
    ///
    /// Mirrors [`crate::RestDataProvider`]'s credential and development-role
    /// handling. The server derives the authoritative caller identity from the
    /// signed session in session mode and ignores `x-admin-role` there.
    #[derive(Clone)]
    pub struct RestSearchProvider {
        base_url: String,
        credentials: bool,
        credentials_signal: Option<ReadSignal<bool>>,
        role_signal: Option<ReadSignal<Role>>,
    }

    impl RestSearchProvider {
        /// Creates a provider for the given API root (e.g.
        /// `"http://localhost:3000/api"`).
        pub fn new(base_url: impl Into<String>) -> Self {
            Self {
                base_url: base_url.into().trim_end_matches('/').to_string(),
                credentials: false,
                credentials_signal: None,
                role_signal: None,
            }
        }

        /// Sends every request with `credentials: include` so the browser
        /// attaches the `HttpOnly` session cookie.
        pub fn with_credentials(mut self, include: bool) -> Self {
            self.credentials = include;
            self
        }

        /// Like [`Self::with_credentials`], but reads the flag reactively on
        /// every request.
        pub fn with_credentials_signal(mut self, signal: ReadSignal<bool>) -> Self {
            self.credentials_signal = Some(signal);
            self
        }

        /// Reads the development `x-admin-role` header from `signal`.
        pub fn with_role_signal(mut self, signal: ReadSignal<Role>) -> Self {
            self.role_signal = Some(signal);
            self
        }

        fn include_credentials(&self) -> bool {
            self.credentials
                || self
                    .credentials_signal
                    .map(|signal| signal.get_untracked())
                    .unwrap_or(false)
        }

        fn with_credentials_applied(&self, request: RequestBuilder) -> RequestBuilder {
            if self.include_credentials() {
                request.credentials(RequestCredentials::Include)
            } else {
                request
            }
        }

        fn current_role(&self) -> &'static str {
            self.role_signal
                .map(|signal| signal.get_untracked().as_str())
                .unwrap_or("Admin")
        }

        pub fn base_url(&self) -> &str {
            &self.base_url
        }

        fn get_results(
            &self,
            request: SearchRequest,
        ) -> impl std::future::Future<Output = Result<Vec<SearchResult>, SearchError>> + Send
        {
            let url = search_url(&self.base_url, &request);
            let builder = self
                .with_credentials_applied(Request::get(&url))
                .header("x-admin-role", self.current_role());
            let (result_tx, result_rx) = oneshot::channel();

            match builder.build() {
                Ok(request) => {
                    wasm_bindgen_futures::spawn_local(async move {
                        let response = match request.send().await {
                            Ok(response) => response,
                            Err(error) => {
                                let _ = result_tx.send(Err(SearchError::Provider(format!(
                                    "network error: {error}"
                                ))));
                                return;
                            }
                        };

                        if !response.ok() {
                            let status = response.status();
                            let text = response.text().await.unwrap_or_default();
                            let _ = result_tx.send(Err(map_search_error(status, &text)));
                            return;
                        }

                        let parsed = response.json::<SearchResponseBody>().await;
                        let result = parsed.map(|body| body.results).map_err(|error| {
                            SearchError::Provider(format!("deserialization failed: {error}"))
                        });
                        let _ = result_tx.send(result);
                    });
                }
                Err(error) => {
                    let _ = result_tx.send(Err(SearchError::Provider(format!(
                        "request build failed: {error}"
                    ))));
                }
            }

            Box::pin(async move {
                result_rx
                    .await
                    .unwrap_or_else(|_| Err(SearchError::Provider("channel closed".to_string())))
            })
        }
    }

    #[async_trait(?Send)]
    impl SearchProvider for RestSearchProvider {
        async fn search(
            &self,
            request: SearchRequest,
            _caller: SearchCaller,
        ) -> Result<Vec<SearchResult>, SearchError> {
            self.get_results(request).await
        }
    }

    /// Type-erased REST search provider for use in Leptos context.
    pub type SharedRestSearchProvider = Arc<dyn SearchProvider + Send + Sync>;
}

#[cfg(target_arch = "wasm32")]
pub use wasm::{RestSearchProvider, SharedRestSearchProvider};

#[cfg(not(target_arch = "wasm32"))]
mod native_stub {
    use super::*;
    use admin_core::{Role, SearchCaller, SearchProvider};
    use async_trait::async_trait;
    use leptos::prelude::ReadSignal;

    /// Native stub mirroring the WASM provider's builder surface. Requests
    /// cannot be executed outside a browser, so `search` reports
    /// [`SearchError::NotConfigured`].
    #[derive(Clone)]
    pub struct RestSearchProvider {
        base_url: String,
        credentials: bool,
        credentials_signal: Option<ReadSignal<bool>>,
        role_signal: Option<ReadSignal<Role>>,
    }

    impl RestSearchProvider {
        pub fn new(base_url: impl Into<String>) -> Self {
            Self {
                base_url: base_url.into().trim_end_matches('/').to_string(),
                credentials: false,
                credentials_signal: None,
                role_signal: None,
            }
        }

        pub fn with_credentials(mut self, include: bool) -> Self {
            self.credentials = include;
            self
        }

        pub fn with_credentials_signal(mut self, signal: ReadSignal<bool>) -> Self {
            self.credentials_signal = Some(signal);
            self
        }

        pub fn with_role_signal(mut self, signal: ReadSignal<Role>) -> Self {
            self.role_signal = Some(signal);
            self
        }

        pub fn base_url(&self) -> &str {
            &self.base_url
        }
    }

    #[async_trait]
    impl SearchProvider for RestSearchProvider {
        async fn search(
            &self,
            _request: SearchRequest,
            _caller: SearchCaller,
        ) -> Result<Vec<SearchResult>, SearchError> {
            let _ = (
                &self.credentials,
                &self.credentials_signal,
                &self.role_signal,
            );
            Err(SearchError::NotConfigured)
        }
    }

    /// Type-erased REST search provider for use in Leptos context.
    pub type SharedRestSearchProvider = Arc<dyn SearchProvider + Send + Sync>;
}

#[cfg(not(target_arch = "wasm32"))]
pub use native_stub::{RestSearchProvider, SharedRestSearchProvider};

#[cfg(test)]
mod tests {
    use super::*;
    use admin_core::{RecordId, SearchResult};

    #[test]
    fn endpoint_trims_trailing_slashes() {
        assert_eq!(
            search_endpoint("http://127.0.0.1:3000/api/"),
            "http://127.0.0.1:3000/api/_admin/search"
        );
        assert_eq!(
            search_endpoint("http://127.0.0.1:3000/api"),
            "http://127.0.0.1:3000/api/_admin/search"
        );
    }

    #[test]
    fn query_pairs_include_normalized_resources_and_clamped_limit() {
        assert_eq!(
            search_query_pairs(&SearchRequest::new("acme")),
            vec![("q".to_string(), "acme".to_string())]
        );

        let request = SearchRequest::new("a b&c")
            .with_resources([" customers ", "orders", "customers", ""])
            .with_limit(500);
        assert_eq!(
            search_query_pairs(&request),
            vec![
                ("q".to_string(), "a b&c".to_string()),
                ("resources".to_string(), "customers,orders".to_string()),
                ("limit".to_string(), MAX_SEARCH_LIMIT.to_string()),
            ]
        );

        let zero = SearchRequest::new("x").with_limit(0);
        assert_eq!(
            search_query_pairs(&zero),
            vec![
                ("q".to_string(), "x".to_string()),
                ("limit".to_string(), "1".to_string()),
            ]
        );
    }

    #[test]
    fn search_url_percent_encodes_query_values() {
        let request = SearchRequest::new("acme & sons")
            .with_resources(["customers"])
            .with_limit(5);
        assert_eq!(
            search_url("http://127.0.0.1:3000/api/", &request),
            "http://127.0.0.1:3000/api/_admin/search?q=acme%20%26%20sons&resources=customers&limit=5"
        );
    }

    #[test]
    fn error_mapping_prefers_body_codes_then_status_fallbacks() {
        assert_eq!(
            map_search_error(503, "NOT_CONFIGURED: search provider not configured"),
            SearchError::NotConfigured
        );
        assert_eq!(
            map_search_error(401, "UNAUTHORIZED: authentication required"),
            SearchError::Unauthorized("authentication required".to_string())
        );
        assert_eq!(
            map_search_error(400, "INVALID_REQUEST: q is required"),
            SearchError::InvalidRequest("q is required".to_string())
        );
        assert_eq!(
            map_search_error(408, "TIMEOUT: search timed out"),
            SearchError::Timeout
        );
        assert_eq!(
            map_search_error(429, "RATE_LIMITED: search rate limited"),
            SearchError::RateLimited
        );
        assert_eq!(
            map_search_error(502, "UPSTREAM_ERROR: upstream search failed"),
            SearchError::Upstream("upstream search failed".to_string())
        );
        assert_eq!(
            map_search_error(500, "PROVIDER_ERROR: search provider failed"),
            SearchError::Provider("search provider failed".to_string())
        );

        assert_eq!(
            map_search_error(400, "missing q"),
            SearchError::InvalidRequest("missing q".to_string())
        );
        assert_eq!(
            map_search_error(401, ""),
            SearchError::Unauthorized("authentication required".to_string())
        );
        assert_eq!(
            map_search_error(403, ""),
            SearchError::Unauthorized("forbidden".to_string())
        );
        assert_eq!(map_search_error(408, ""), SearchError::Timeout);
        assert_eq!(map_search_error(429, ""), SearchError::RateLimited);
        assert_eq!(map_search_error(503, ""), SearchError::NotConfigured);
        assert_eq!(
            map_search_error(502, ""),
            SearchError::Upstream("bad gateway".to_string())
        );
        assert_eq!(
            map_search_error(500, ""),
            SearchError::Provider("internal server error".to_string())
        );
        assert_eq!(
            map_search_error(418, "teapot"),
            SearchError::Provider("HTTP 418: teapot".to_string())
        );
    }

    #[test]
    fn results_round_trip_through_serde_shape() {
        let results = vec![SearchResult {
            id: RecordId::Number(7),
            resource: "customers".to_string(),
            resource_label: Some("Customers".to_string()),
            title: "Acme".to_string(),
            description: Some("VIP".to_string()),
            url: Some("/customers/7".to_string()),
            score: Some(1.0),
        }];
        let json = serde_json::to_string(&results).unwrap();
        let decoded: Vec<SearchResult> = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, results);
    }
}
