//! WASM HTTP `DataProvider` built on `gloo-net`.

use admin_core::*;
use async_trait::async_trait;
use gloo_net::http::{Request, RequestBuilder};
use leptos::prelude::*;
use web_sys::RequestCredentials;

#[derive(Clone)]
pub struct RestDataProvider {
    base_url: String,
    simulate_error: Option<ReadSignal<bool>>,
    role_signal: Option<ReadSignal<Role>>,
    /// Always send `credentials: include` on every request.
    credentials: bool,
    /// Reactive credential switch, for servers that pick their auth mode at
    /// runtime (e.g. `GET /api/_admin/auth/status` reporting `"session"`).
    credentials_signal: Option<ReadSignal<bool>>,
}

impl RestDataProvider {
    pub fn new(base_url: impl Into<String>) -> Self {
        Self {
            base_url: base_url.into().trim_end_matches('/').to_string(),
            simulate_error: None,
            role_signal: None,
            credentials: false,
            credentials_signal: None,
        }
    }

    pub fn with_chaos_signal(mut self, signal: ReadSignal<bool>) -> Self {
        self.simulate_error = Some(signal);
        self
    }

    pub fn with_role_signal(mut self, signal: ReadSignal<Role>) -> Self {
        self.role_signal = Some(signal);
        self
    }

    /// Sends every request with `credentials: include` so the browser attaches
    /// the `HttpOnly` session cookie. Required when the server runs in
    /// `AuthMode::Session` behind a split origin (e.g. the demo on `:8080`
    /// talking to the API on `:3000`).
    pub fn with_credentials(mut self, include: bool) -> Self {
        self.credentials = include;
        self
    }

    /// Like [`Self::with_credentials`], but reads the flag reactively on every
    /// request. Wire a signal that flips to `true` when session auth is
    /// discovered (or after login/bootstrap) so a single provider instance
    /// serves both development-header and session mode.
    pub fn with_credentials_signal(mut self, signal: ReadSignal<bool>) -> Self {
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

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    fn is_chaos_enabled(&self) -> bool {
        self.simulate_error
            .map(|signal| signal.get_untracked())
            .unwrap_or(false)
    }

    fn current_role(&self) -> &'static str {
        self.role_signal
            .map(|signal| signal.get_untracked().as_str())
            .unwrap_or("Admin")
    }

    fn url(&self, resource: &str) -> String {
        format!("{}/{}", self.base_url, resource)
    }

    fn url_item(&self, resource: &str, id: &RecordId) -> String {
        format!("{}/{}/{}", self.base_url, resource, id)
    }

    async fn decode<T: serde::de::DeserializeOwned>(
        response: gloo_net::http::Response,
    ) -> Result<T, DataError> {
        if response.status() == 403 {
            let text = response.text().await.unwrap_or_default();
            return Err(DataError::Unauthorized(format!(
                "HTTP 403 Forbidden: {text}"
            )));
        }

        if response.status() == 404 {
            return Err(DataError::NotFound(response.url()));
        }

        if !response.ok() {
            let status = response.status();
            let text = response.text().await.unwrap_or_default();
            // HTTP status errors are server answers, not transport failures:
            // keeping them distinct lets the resilient provider avoid falling
            // back to memory when the backend intentionally returns 500/403.
            return Err(DataError::Custom(format!("HTTP {status}: {text}")));
        }

        response
            .json::<T>()
            .await
            .map_err(|error| DataError::Serialization(error.to_string()))
    }
}

#[async_trait(?Send)]
impl DataProvider for RestDataProvider {
    async fn get_list_raw(
        &self,
        resource: &str,
        params: GetListParams,
    ) -> Result<GetListResult<serde_json::Value>, DataError> {
        let wire = RestListQuery::from(&params);
        // One shared encoder for every query feature (paging, sort, search,
        // structured filters, trash) so the client and server never disagree.
        let pairs = admin_core::querying::list_query_to_pairs(&wire);
        let pairs: Vec<(&str, String)> = pairs
            .iter()
            .map(|(key, value)| (key.as_str(), value.clone()))
            .collect();

        let response = self
            .with_credentials_applied(Request::get(&self.url(resource)))
            .query(pairs)
            .send()
            .await
            .map_err(|error| DataError::Network(error.to_string()))?;

        // Axum serializes `GetListResult<T>` which deserializes into
        // `GetListResult<Value>` because `data` is an array of objects.
        let raw: GetListResult<serde_json::Value> = Self::decode(response).await?;
        Ok(raw)
    }

    async fn get_one_raw(
        &self,
        resource: &str,
        id: &RecordId,
    ) -> Result<serde_json::Value, DataError> {
        let response = self
            .with_credentials_applied(Request::get(&self.url_item(resource, id)))
            .send()
            .await
            .map_err(|error| DataError::Network(error.to_string()))?;
        Self::decode(response).await
    }

    async fn create_raw(
        &self,
        resource: &str,
        payload: serde_json::Value,
    ) -> Result<serde_json::Value, DataError> {
        let request = self
            .with_credentials_applied(Request::post(&self.url(resource)))
            .header("x-admin-role", self.current_role())
            .json(&payload)
            .map_err(|error| DataError::Serialization(error.to_string()))?;

        let response = request
            .send()
            .await
            .map_err(|error| DataError::Network(error.to_string()))?;
        Self::decode(response).await
    }

    async fn update_raw(
        &self,
        resource: &str,
        id: &RecordId,
        payload: serde_json::Value,
    ) -> Result<serde_json::Value, DataError> {
        let mut request = self
            .with_credentials_applied(Request::put(&self.url_item(resource, id)))
            .header("x-admin-role", self.current_role());

        if self.is_chaos_enabled() {
            request = request.header("x-simulate-error", "true");
        }

        let request = request
            .json(&payload)
            .map_err(|error| DataError::Serialization(error.to_string()))?;

        let response = request
            .send()
            .await
            .map_err(|error| DataError::Network(error.to_string()))?;
        Self::decode(response).await
    }

    async fn delete(&self, resource: &str, id: &RecordId) -> Result<(), DataError> {
        let mut request = self
            .with_credentials_applied(Request::delete(&self.url_item(resource, id)))
            .header("x-admin-role", self.current_role());

        if self.is_chaos_enabled() {
            request = request.header("x-simulate-error", "true");
        }

        let response = request
            .send()
            .await
            .map_err(|error| DataError::Network(error.to_string()))?;

        if response.status() == 403 {
            let text = response.text().await.unwrap_or_default();
            return Err(DataError::Unauthorized(text));
        }
        if !response.ok() {
            return Err(DataError::Custom(format!("HTTP {}", response.status())));
        }
        Ok(())
    }

    async fn get_many_raw(
        &self,
        resource: &str,
        ids: &[RecordId],
    ) -> Result<Vec<serde_json::Value>, DataError> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }

        let joined = ids
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(",");

        let response = self
            .with_credentials_applied(Request::get(&format!("{}/many", self.url(resource))))
            .header("x-admin-role", self.current_role())
            .query([("ids", joined)])
            .send()
            .await
            .map_err(|error| DataError::Network(error.to_string()))?;

        Self::decode(response).await
    }

    async fn delete_many(
        &self,
        resource: &str,
        req: &BatchDeleteRequest,
    ) -> Result<usize, DataError> {
        let mut request = self
            .with_credentials_applied(Request::post(&format!(
                "{}/batch-delete",
                self.url(resource)
            )))
            .header("x-admin-role", self.current_role());

        if self.is_chaos_enabled() {
            request = request.header("x-simulate-error", "true");
        }

        let response = request
            .json(req)
            .map_err(|error| DataError::Serialization(error.to_string()))?
            .send()
            .await
            .map_err(|error| DataError::Network(error.to_string()))?;

        Self::decode(response).await
    }

    async fn update_many(
        &self,
        resource: &str,
        req: &BatchUpdateRequest,
    ) -> Result<usize, DataError> {
        let mut request = self
            .with_credentials_applied(Request::post(&format!(
                "{}/batch-update",
                self.url(resource)
            )))
            .header("x-admin-role", self.current_role());

        if self.is_chaos_enabled() {
            request = request.header("x-simulate-error", "true");
        }

        let response = request
            .json(req)
            .map_err(|error| DataError::Serialization(error.to_string()))?
            .send()
            .await
            .map_err(|error| DataError::Network(error.to_string()))?;

        Self::decode(response).await
    }
}

/// Tries the real backend first and transparently falls back to an in-memory
/// provider when the network is unavailable.
#[derive(Clone)]
pub struct ResilientDataProvider {
    remote: RestDataProvider,
    local: SharedProvider,
    live: RwSignal<bool>,
}

impl ResilientDataProvider {
    pub fn new(remote: RestDataProvider, local: SharedProvider) -> Self {
        Self {
            remote,
            local,
            live: RwSignal::new(true),
        }
    }

    /// `true` while HTTP requests are succeeding.
    pub fn live(&self) -> ReadSignal<bool> {
        self.live.read_only()
    }

    pub fn retry_remote(&self) {
        self.live.set(true);
    }

    pub fn remote(&self) -> &RestDataProvider {
        &self.remote
    }

    fn go_offline(&self, error: &DataError) {
        if matches!(error, DataError::Network(_)) {
            self.live.set(false);
        }
    }
}

#[async_trait(?Send)]
impl DataProvider for ResilientDataProvider {
    async fn get_list_raw(
        &self,
        resource: &str,
        params: GetListParams,
    ) -> Result<GetListResult<serde_json::Value>, DataError> {
        if !self.live.get_untracked() {
            return self.local.get_list_raw(resource, params).await;
        }

        match self.remote.get_list_raw(resource, params.clone()).await {
            Ok(result) => Ok(result),
            Err(error) => {
                if matches!(error, DataError::Network(_)) {
                    self.go_offline(&error);
                    self.local.get_list_raw(resource, params).await
                } else {
                    Err(error)
                }
            }
        }
    }

    async fn get_one_raw(
        &self,
        resource: &str,
        id: &RecordId,
    ) -> Result<serde_json::Value, DataError> {
        if !self.live.get_untracked() {
            return self.local.get_one_raw(resource, id).await;
        }
        match self.remote.get_one_raw(resource, id).await {
            Ok(value) => Ok(value),
            Err(error) => {
                self.go_offline(&error);
                self.local.get_one_raw(resource, id).await
            }
        }
    }

    async fn create_raw(
        &self,
        resource: &str,
        payload: serde_json::Value,
    ) -> Result<serde_json::Value, DataError> {
        if !self.live.get_untracked() {
            return self.local.create_raw(resource, payload).await;
        }
        match self.remote.create_raw(resource, payload.clone()).await {
            Ok(value) => Ok(value),
            Err(error) => {
                self.go_offline(&error);
                self.local.create_raw(resource, payload).await
            }
        }
    }

    async fn update_raw(
        &self,
        resource: &str,
        id: &RecordId,
        payload: serde_json::Value,
    ) -> Result<serde_json::Value, DataError> {
        if !self.live.get_untracked() {
            return self.local.update_raw(resource, id, payload).await;
        }
        match self.remote.update_raw(resource, id, payload.clone()).await {
            Ok(value) => Ok(value),
            // 403 / 500 are real backend answers: surface them so optimistic
            // rollback runs. Only transport failures fall back to memory.
            Err(error @ DataError::Network(_)) => {
                self.go_offline(&error);
                self.local.update_raw(resource, id, payload).await
            }
            Err(error) => Err(error),
        }
    }

    async fn delete(&self, resource: &str, id: &RecordId) -> Result<(), DataError> {
        if !self.live.get_untracked() {
            return self.local.delete(resource, id).await;
        }
        match self.remote.delete(resource, id).await {
            Ok(()) => Ok(()),
            Err(error @ DataError::Network(_)) => {
                self.go_offline(&error);
                self.local.delete(resource, id).await
            }
            Err(error) => Err(error),
        }
    }

    async fn get_many_raw(
        &self,
        resource: &str,
        ids: &[RecordId],
    ) -> Result<Vec<serde_json::Value>, DataError> {
        if !self.live.get_untracked() {
            return self.local.get_many_raw(resource, ids).await;
        }
        match self.remote.get_many_raw(resource, ids).await {
            Ok(values) => Ok(values),
            Err(error) => {
                self.go_offline(&error);
                self.local.get_many_raw(resource, ids).await
            }
        }
    }

    async fn delete_many(
        &self,
        resource: &str,
        req: &BatchDeleteRequest,
    ) -> Result<usize, DataError> {
        if !self.live.get_untracked() {
            return self.local.delete_many(resource, req).await;
        }
        match self.remote.delete_many(resource, req).await {
            Ok(count) => Ok(count),
            Err(error @ DataError::Network(_)) => {
                self.go_offline(&error);
                self.local.delete_many(resource, req).await
            }
            Err(error) => Err(error),
        }
    }

    async fn update_many(
        &self,
        resource: &str,
        req: &BatchUpdateRequest,
    ) -> Result<usize, DataError> {
        if !self.live.get_untracked() {
            return self.local.update_many(resource, req).await;
        }
        match self.remote.update_many(resource, req).await {
            Ok(count) => Ok(count),
            Err(error @ DataError::Network(_)) => {
                self.go_offline(&error);
                self.local.update_many(resource, req).await
            }
            Err(error) => Err(error),
        }
    }
}
