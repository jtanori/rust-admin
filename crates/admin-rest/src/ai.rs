//! WASM HTTP AI provider built on `gloo-net`.
use admin_core::{
    AiCompletionParams, AiCompletionResult, AiError, AiImproveParams, AiImproveResult, AiProvider,
    AiProviderInfo,
};
#[cfg(target_arch = "wasm32")]
use async_trait::async_trait;
#[cfg(target_arch = "wasm32")]
use futures::channel::oneshot;
#[cfg(target_arch = "wasm32")]
use futures::FutureExt;
#[cfg(target_arch = "wasm32")]
use gloo_net::http::{Request, RequestBuilder};
#[cfg(target_arch = "wasm32")]
use leptos::prelude::GetUntracked;
#[cfg(target_arch = "wasm32")]
use serde::de::DeserializeOwned;
use std::sync::Arc;
#[cfg(target_arch = "wasm32")]
use web_sys::RequestCredentials;

/// WASM HTTP AI provider that forwards requests to the server proxy.
#[cfg(target_arch = "wasm32")]
#[derive(Clone)]
pub struct RestAiProvider {
    base_url: String,
    /// Always send `credentials: include` on every request.
    credentials: bool,
    /// Reactive credential switch, for servers that pick their auth mode at
    /// runtime (e.g. `GET /api/_admin/auth/status` reporting `"session"`).
    credentials_signal: Option<leptos::prelude::ReadSignal<bool>>,
}

#[cfg(target_arch = "wasm32")]
impl RestAiProvider {
    /// Creates a new REST AI provider pointing to the given base URL.
    ///
    /// The base URL should be the API root (e.g. `"http://localhost:3000/api"`),
    /// and the provider will append `/_admin/ai/complete` and `/_admin/ai/improve`.
    pub fn new(base_url: impl Into<String>) -> Self {
        Self {
            base_url: base_url.into().trim_end_matches('/').to_string(),
            credentials: false,
            credentials_signal: None,
        }
    }

    /// Sends every request with `credentials: include` so the browser attaches
    /// the `HttpOnly` session cookie. Required when the server runs in
    /// `AuthMode::Session` behind a split origin.
    pub fn with_credentials(mut self, include: bool) -> Self {
        self.credentials = include;
        self
    }

    /// Like [`Self::with_credentials`], but reads the flag reactively on every
    /// request. Wire a signal that flips to `true` when session auth is
    /// discovered (or after login/bootstrap) so a single provider instance
    /// serves both development-header and session mode.
    pub fn with_credentials_signal(mut self, signal: leptos::prelude::ReadSignal<bool>) -> Self {
        self.credentials_signal = Some(signal);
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

    fn url(&self, path: &str) -> String {
        // Trim leading slash from path to avoid double slash in URL
        let path = path.trim_start_matches('/');
        format!("{}/_admin/ai/{}", self.base_url, path)
    }

    fn post_json<T: serde::Serialize, R: DeserializeOwned>(
        &self,
        path: &str,
        body: &T,
    ) -> impl std::future::Future<Output = Result<R, AiError>> + Send
    where
        T: Send,
        R: Send + 'static,
    {
        let request_result = self
            .with_credentials_applied(Request::post(&self.url(path)))
            .json(body)
            .map_err(|error| AiError::Provider(format!("serialization failed: {error}")));

        // Use a channel to return the final result from spawn_local (which doesn't require Send)
        let (result_tx, result_rx) = futures::channel::oneshot::channel();

        // Handle serialization error case by sending error directly, then spawn work
        match request_result {
            Ok(request) => {
                // Spawn the entire request/response handling in spawn_local (no Send required)
                wasm_bindgen_futures::spawn_local(async move {
                    let send_result = request.send().await;
                    let response = match send_result {
                        Ok(resp) => resp,
                        Err(e) => {
                            let _ = result_tx
                                .send(Err(AiError::Provider(format!("network error: {e}"))));
                            return;
                        }
                    };

                    // Handle HTTP error statuses
                    if response.status() == 401 {
                        let _ = result_tx.send(Err(AiError::Unauthorized));
                        return;
                    }
                    if response.status() == 403 {
                        let _ =
                            result_tx.send(Err(AiError::InvalidRequest("forbidden".to_string())));
                        return;
                    }

                    // For other error statuses, try to parse error from response body first
                    if !response.ok() {
                        let status = response.status();
                        let text = response
                            .text()
                            .await
                            .unwrap_or_else(|_| "unknown error".to_string());

                        // Try to parse error code from response body (format: "CODE: message")
                        let error = if let Some((code, msg)) = text.split_once(": ") {
                            match code {
                                "NOT_CONFIGURED" => AiError::NotConfigured,
                                "RATE_LIMITED" => AiError::RateLimited,
                                "TIMEOUT" => AiError::Timeout,
                                "UPSTREAM_ERROR" => AiError::Upstream(msg.to_string()),
                                "INVALID_REQUEST" => AiError::InvalidRequest(msg.to_string()),
                                "UNAUTHORIZED" => AiError::Unauthorized,
                                "PROVIDER_ERROR" => AiError::Provider(msg.to_string()),
                                _ => AiError::Provider(format!("HTTP {status}: {text}")),
                            }
                        } else {
                            // Fallback to status-based mapping
                            match status {
                                503 => AiError::NotConfigured,
                                502 => AiError::Upstream("bad gateway".to_string()),
                                429 => AiError::RateLimited,
                                408 => AiError::Timeout,
                                _ => AiError::Provider(format!("HTTP {status}: {text}")),
                            }
                        };

                        let _ = result_tx.send(Err(error));
                        return;
                    }

                    // Parse JSON response (this is the non-Send part due to JsFuture)
                    let json_result = response.json::<R>().await;
                    let result = json_result.map_err(|error| {
                        AiError::Provider(format!("deserialization failed: {error}"))
                    });
                    let _ = result_tx.send(result);
                });
            }
            Err(e) => {
                // Serialization error - send error through channel
                let _ = result_tx.send(Err(e));
            }
        }

        // Single return point - always the same async block type
        Box::pin(async move {
            result_rx
                .await
                .unwrap_or_else(|_| Err(AiError::Provider("channel closed".to_string())))
        })
    }
}

#[cfg(target_arch = "wasm32")]
#[async_trait]
impl AiProvider for RestAiProvider {
    fn info(&self) -> AiProviderInfo {
        AiProviderInfo {
            id: "rest-ai-proxy".to_string(),
            display_name: "Server AI Proxy".to_string(),
            is_llm: false, // The actual provider is server-side; this is a transport.
        }
    }

    async fn complete(&self, params: AiCompletionParams) -> Result<AiCompletionResult, AiError> {
        #[derive(serde::Serialize)]
        struct CompleteRequest {
            #[serde(flatten)]
            params: AiCompletionParams,
        }
        #[derive(serde::Deserialize)]
        struct CompleteResponse {
            text: String,
            #[serde(default)]
            metadata: Option<serde_json::Value>,
        }

        let request = CompleteRequest { params };
        let response: CompleteResponse = self.post_json("/complete", &request).await?;
        Ok(AiCompletionResult {
            text: response.text,
            metadata: response.metadata,
        })
    }

    async fn improve(&self, params: AiImproveParams) -> Result<AiImproveResult, AiError> {
        #[derive(serde::Serialize)]
        struct ImproveRequest {
            #[serde(flatten)]
            params: AiImproveParams,
        }
        #[derive(serde::Deserialize)]
        struct ImproveResponse {
            text: String,
            #[serde(default)]
            metadata: Option<serde_json::Value>,
        }

        let request = ImproveRequest { params };
        let response: ImproveResponse = self.post_json("/improve", &request).await?;
        Ok(AiImproveResult {
            text: response.text,
            metadata: response.metadata,
        })
    }
}

/// Type-erased REST AI provider for use in Leptos context.
#[cfg(target_arch = "wasm32")]
pub type SharedRestAiProvider = Arc<dyn AiProvider + Send + Sync>;

#[cfg(not(target_arch = "wasm32"))]
mod native_stub {
    use super::*;
    use async_trait::async_trait;

    /// Native stub implementation for testing on non-WASM targets.
    /// In production, the WASM implementation above is used.
    #[derive(Clone)]
    pub struct NativeRestAiProvider;

    #[async_trait]
    impl AiProvider for NativeRestAiProvider {
        fn info(&self) -> AiProviderInfo {
            AiProviderInfo {
                id: "rest-ai-proxy-native-stub".to_string(),
                display_name: "Native Test Stub".to_string(),
                is_llm: false,
            }
        }

        async fn complete(
            &self,
            _params: AiCompletionParams,
        ) -> Result<AiCompletionResult, AiError> {
            Ok(AiCompletionResult {
                text: "native-stub-completion".to_string(),
                metadata: None,
            })
        }

        async fn improve(&self, _params: AiImproveParams) -> Result<AiImproveResult, AiError> {
            Ok(AiImproveResult {
                text: "native-stub-improvement".to_string(),
                metadata: None,
            })
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub use native_stub::NativeRestAiProvider as RestAiProvider;

#[cfg(not(target_arch = "wasm32"))]
pub type SharedRestAiProvider = Arc<dyn AiProvider + Send + Sync>;
