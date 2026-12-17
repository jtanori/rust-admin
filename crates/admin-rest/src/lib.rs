//! WASM HTTP `DataProvider` built on `gloo-net`.

use admin_core::*;
use async_trait::async_trait;
use gloo_net::http::{Request, RequestBuilder};
use leptos::prelude::*;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, RwLock as StdRwLock};
use web_sys::RequestCredentials;

const BACKEND_GENERATION_HEADER: &str = "x-admin-backend-generation";
const PROFILE_GENERATION_HEADER: &str = "x-admin-profile-generation";

#[derive(Default)]
struct BackendGenerations {
    /// Latest accepted server backend generation token per resource.
    latest: HashMap<String, String>,
    /// Token observed for `(resource, rest_epoch)` so epoch-guarded writes can
    /// prove to the server that the active backend has not swapped since read.
    by_epoch: HashMap<(String, u64), String>,
    /// Latest accepted router-wide committed profile revision across resources.
    profile_generation: Option<String>,
}

fn parse_generation(token: &str) -> Option<(&str, u64)> {
    let (nonce, seq) = token.rsplit_once('-')?;
    if nonce.is_empty() {
        return None;
    }
    Some((nonce, seq.parse().ok()?))
}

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
    /// Monotonic epoch bumped whenever the server advertises a new backend
    /// generation token for any already-observed resource (e.g. after another
    /// admin switches the active database profile).
    epoch: Arc<AtomicU64>,
    /// Set once any response from the remote server includes
    /// `x-admin-backend-generation`. Once set, epoch-guarded writes refuse to
    /// proceed without a recorded generation token for `(resource, epoch)`.
    server_emits_generation: Arc<AtomicBool>,
    generations: Arc<StdRwLock<BackendGenerations>>,
}

impl RestDataProvider {
    pub fn new(base_url: impl Into<String>) -> Self {
        Self {
            base_url: base_url.into().trim_end_matches('/').to_string(),
            simulate_error: None,
            role_signal: None,
            credentials: false,
            credentials_signal: None,
            epoch: Arc::new(AtomicU64::new(0)),
            server_emits_generation: Arc::new(AtomicBool::new(false)),
            generations: Arc::new(StdRwLock::new(BackendGenerations::default())),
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
        format!(
            "{}/{}/{}",
            self.base_url,
            resource,
            encode_path_segment(&id.to_string())
        )
    }

    fn record_backend_generation(&self, resource: &str, token: &str) {
        self.server_emits_generation.store(true, Ordering::SeqCst);
        let Ok(mut state) = self.generations.write() else {
            return;
        };
        let current_epoch = self.epoch.load(Ordering::SeqCst);
        if let Some(prev) = state.latest.get(resource).cloned() {
            if prev == token {
                state
                    .by_epoch
                    .insert((resource.to_string(), current_epoch), prev);
                return;
            }
            if let (Some((p_nonce, p_seq)), Some((n_nonce, n_seq))) =
                (parse_generation(&prev), parse_generation(token))
            {
                if p_nonce == n_nonce && n_seq < p_seq {
                    // Out-of-order response from before a backend swap.
                    return;
                }
            }
            let next_epoch = self.epoch.fetch_add(1, Ordering::SeqCst).wrapping_add(1);
            state.latest.insert(resource.to_string(), token.to_string());
            if state.by_epoch.len() >= 128 {
                let floor = next_epoch.saturating_sub(4);
                state.by_epoch.retain(|(_, epoch), _| *epoch >= floor);
            }
            state
                .by_epoch
                .insert((resource.to_string(), next_epoch), token.to_string());
        } else {
            state.latest.insert(resource.to_string(), token.to_string());
            state
                .by_epoch
                .insert((resource.to_string(), current_epoch), token.to_string());
        }
    }

    fn record_profile_generation(&self, token: &str) {
        let Ok(mut state) = self.generations.write() else {
            return;
        };
        match state.profile_generation.as_deref() {
            None => {
                state.profile_generation = Some(token.to_string());
            }
            Some(prev) if prev == token => {}
            Some(prev) => {
                // Any mismatch across responses (a newer committed profile, a
                // server restart, or a late out-of-order response from an
                // earlier profile) advances `epoch` so multi-resource callers
                // cannot combine responses from two profiles. Within the same
                // boot nonce, never rewind the watermark to an older sequence.
                let is_older_same_boot = matches!(
                    (parse_generation(prev), parse_generation(token)),
                    (Some((p_nonce, p_seq)), Some((n_nonce, n_seq)))
                        if p_nonce == n_nonce && n_seq < p_seq
                );
                if !is_older_same_boot {
                    state.profile_generation = Some(token.to_string());
                }
                self.epoch.fetch_add(1, Ordering::SeqCst);
            }
        }
    }

    fn observe_response_generation(&self, resource: &str, response: &gloo_net::http::Response) {
        if !(response.ok() || response.status() == 409) {
            return;
        }
        if let Some(profile) = response.headers().get(PROFILE_GENERATION_HEADER) {
            let trimmed = profile.trim();
            if !trimmed.is_empty() {
                self.record_profile_generation(trimmed);
            }
        }
        if let Some(token) = response.headers().get(BACKEND_GENERATION_HEADER) {
            let trimmed = token.trim();
            if !trimmed.is_empty() {
                self.record_backend_generation(resource, trimmed);
            }
        }
    }

    fn generation_for(&self, resource: &str, expected_epoch: u64) -> Option<String> {
        self.generations.read().ok().and_then(|state| {
            state
                .by_epoch
                .get(&(resource.to_string(), expected_epoch))
                .cloned()
        })
    }

    /// Resolves the backend generation token required for an epoch-guarded
    /// mutation. Once the server has advertised `x-admin-backend-generation`
    /// on any response, a missing token for `(resource, expected_epoch)` is
    /// rejected rather than downgraded to an unguarded request.
    fn generation_for_guarded(
        &self,
        resource: &str,
        expected_epoch: u64,
        operation: &str,
    ) -> Result<Option<String>, DataError> {
        match self.generation_for(resource, expected_epoch) {
            Some(token) => Ok(Some(token)),
            None if self.server_emits_generation.load(Ordering::SeqCst) => {
                Err(admin_core::source_epoch_mismatch_for(operation))
            }
            None => Ok(None),
        }
    }

    fn attach_generation(request: RequestBuilder, generation: Option<&str>) -> RequestBuilder {
        match generation {
            Some(token) => request.header(BACKEND_GENERATION_HEADER, token),
            None => request,
        }
    }

    async fn delete_with_generation(
        &self,
        resource: &str,
        id: &RecordId,
        generation: Option<&str>,
    ) -> Result<(), DataError> {
        let mut request = Self::attach_generation(
            self.with_credentials_applied(Request::delete(&self.url_item(resource, id)))
                .header("x-admin-role", self.current_role()),
            generation,
        );
        if self.is_chaos_enabled() {
            request = request.header("x-simulate-error", "true");
        }
        let response = request
            .send()
            .await
            .map_err(|error| DataError::Network(error.to_string()))?;
        self.observe_response_generation(resource, &response);
        Self::check_empty(response).await
    }

    async fn delete_many_with_generation(
        &self,
        resource: &str,
        req: &BatchDeleteRequest,
        generation: Option<&str>,
    ) -> Result<usize, DataError> {
        let mut request = Self::attach_generation(
            self.with_credentials_applied(Request::post(&format!(
                "{}/batch-delete",
                self.url(resource)
            )))
            .header("x-admin-role", self.current_role()),
            generation,
        );
        if self.is_chaos_enabled() {
            request = request.header("x-simulate-error", "true");
        }
        let response = request
            .json(req)
            .map_err(|error| DataError::Serialization(error.to_string()))?
            .send()
            .await
            .map_err(|error| DataError::Network(error.to_string()))?;
        self.observe_response_generation(resource, &response);
        Self::decode(response).await
    }

    async fn restore_with_generation(
        &self,
        resource: &str,
        id: &RecordId,
        generation: Option<&str>,
    ) -> Result<serde_json::Value, DataError> {
        let mut request = Self::attach_generation(
            self.with_credentials_applied(Request::post(&format!(
                "{}/restore",
                self.url_item(resource, id)
            )))
            .header("x-admin-role", self.current_role()),
            generation,
        );
        if self.is_chaos_enabled() {
            request = request.header("x-simulate-error", "true");
        }
        let response = request
            .send()
            .await
            .map_err(|error| DataError::Network(error.to_string()))?;
        self.observe_response_generation(resource, &response);
        Self::decode(response).await
    }

    async fn restore_many_with_generation(
        &self,
        resource: &str,
        ids: &[RecordId],
        generation: Option<&str>,
    ) -> Result<usize, DataError> {
        if ids.is_empty() {
            return Ok(0);
        }
        let mut request = Self::attach_generation(
            self.with_credentials_applied(Request::post(&format!(
                "{}/batch-restore",
                self.url(resource)
            )))
            .header("x-admin-role", self.current_role()),
            generation,
        );
        if self.is_chaos_enabled() {
            request = request.header("x-simulate-error", "true");
        }
        let response = request
            .json(&BatchDeleteRequest { ids: ids.to_vec() })
            .map_err(|error| DataError::Serialization(error.to_string()))?
            .send()
            .await
            .map_err(|error| DataError::Network(error.to_string()))?;
        self.observe_response_generation(resource, &response);
        Self::decode(response).await
    }

    async fn purge_with_generation(
        &self,
        resource: &str,
        id: &RecordId,
        generation: Option<&str>,
    ) -> Result<(), DataError> {
        let mut request = Self::attach_generation(
            self.with_credentials_applied(Request::delete(&format!(
                "{}/purge",
                self.url_item(resource, id)
            )))
            .header("x-admin-role", self.current_role()),
            generation,
        );
        if self.is_chaos_enabled() {
            request = request.header("x-simulate-error", "true");
        }
        let response = request
            .send()
            .await
            .map_err(|error| DataError::Network(error.to_string()))?;
        self.observe_response_generation(resource, &response);
        Self::check_empty(response).await
    }

    async fn purge_many_with_generation(
        &self,
        resource: &str,
        ids: &[RecordId],
        generation: Option<&str>,
    ) -> Result<usize, DataError> {
        if ids.is_empty() {
            return Ok(0);
        }
        let mut request = Self::attach_generation(
            self.with_credentials_applied(Request::post(&format!(
                "{}/batch-purge",
                self.url(resource)
            )))
            .header("x-admin-role", self.current_role()),
            generation,
        );
        if self.is_chaos_enabled() {
            request = request.header("x-simulate-error", "true");
        }
        let response = request
            .json(&BatchDeleteRequest { ids: ids.to_vec() })
            .map_err(|error| DataError::Serialization(error.to_string()))?
            .send()
            .await
            .map_err(|error| DataError::Network(error.to_string()))?;
        self.observe_response_generation(resource, &response);
        Self::decode(response).await
    }

    async fn check_empty(response: gloo_net::http::Response) -> Result<(), DataError> {
        if response.status() == 403 {
            let text = response.text().await.unwrap_or_default();
            return Err(DataError::Unauthorized(format!(
                "HTTP 403 Forbidden: {text}"
            )));
        }
        if response.status() == 404 {
            return Err(DataError::NotFound(response.url()));
        }
        if response.status() == 409 {
            let text = response.text().await.unwrap_or_default();
            return Err(DataError::Conflict(text));
        }
        if !response.ok() {
            let status = response.status();
            let text = response.text().await.unwrap_or_default();
            return Err(DataError::Custom(format!("HTTP {status}: {text}")));
        }
        Ok(())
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

        if response.status() == 409 {
            let text = response.text().await.unwrap_or_default();
            return Err(DataError::Conflict(text));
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
            .header("x-admin-role", self.current_role())
            .query(pairs)
            .send()
            .await
            .map_err(|error| DataError::Network(error.to_string()))?;

        self.observe_response_generation(resource, &response);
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
            .header("x-admin-role", self.current_role())
            .send()
            .await
            .map_err(|error| DataError::Network(error.to_string()))?;
        self.observe_response_generation(resource, &response);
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

    fn source_epoch(&self) -> u64 {
        self.epoch.load(Ordering::SeqCst)
    }

    async fn delete(&self, resource: &str, id: &RecordId) -> Result<(), DataError> {
        self.delete_with_generation(resource, id, None).await
    }

    async fn delete_in_epoch(
        &self,
        resource: &str,
        id: &RecordId,
        expected_epoch: u64,
    ) -> Result<(), DataError> {
        if self.source_epoch() != expected_epoch {
            return Err(admin_core::source_epoch_mismatch_for("delete"));
        }
        let generation = self.generation_for_guarded(resource, expected_epoch, "delete")?;
        self.delete_with_generation(resource, id, generation.as_deref())
            .await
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

        self.observe_response_generation(resource, &response);
        Self::decode(response).await
    }

    async fn delete_many(
        &self,
        resource: &str,
        req: &BatchDeleteRequest,
    ) -> Result<usize, DataError> {
        self.delete_many_with_generation(resource, req, None).await
    }

    async fn delete_many_in_epoch(
        &self,
        resource: &str,
        req: &BatchDeleteRequest,
        expected_epoch: u64,
    ) -> Result<usize, DataError> {
        if self.source_epoch() != expected_epoch {
            return Err(DataError::Custom(
                "The active data source changed before the bulk delete ran.".to_string(),
            ));
        }
        let generation = self.generation_for_guarded(resource, expected_epoch, "bulk delete")?;
        self.delete_many_with_generation(resource, req, generation.as_deref())
            .await
    }

    async fn restore_raw(
        &self,
        resource: &str,
        id: &RecordId,
    ) -> Result<serde_json::Value, DataError> {
        self.restore_with_generation(resource, id, None).await
    }

    async fn restore_in_epoch_raw(
        &self,
        resource: &str,
        id: &RecordId,
        expected_epoch: u64,
    ) -> Result<serde_json::Value, DataError> {
        if self.source_epoch() != expected_epoch {
            return Err(admin_core::source_epoch_mismatch_for("restore"));
        }
        let generation = self.generation_for_guarded(resource, expected_epoch, "restore")?;
        self.restore_with_generation(resource, id, generation.as_deref())
            .await
    }

    async fn restore_many(&self, resource: &str, ids: &[RecordId]) -> Result<usize, DataError> {
        self.restore_many_with_generation(resource, ids, None).await
    }

    async fn restore_many_in_epoch(
        &self,
        resource: &str,
        ids: &[RecordId],
        expected_epoch: u64,
    ) -> Result<usize, DataError> {
        if self.source_epoch() != expected_epoch {
            return Err(admin_core::source_epoch_mismatch_for("restore"));
        }
        if ids.is_empty() {
            return Ok(0);
        }
        let generation = self.generation_for_guarded(resource, expected_epoch, "restore")?;
        self.restore_many_with_generation(resource, ids, generation.as_deref())
            .await
    }

    async fn purge(&self, resource: &str, id: &RecordId) -> Result<(), DataError> {
        self.purge_with_generation(resource, id, None).await
    }

    async fn purge_in_epoch(
        &self,
        resource: &str,
        id: &RecordId,
        expected_epoch: u64,
    ) -> Result<(), DataError> {
        if self.source_epoch() != expected_epoch {
            return Err(admin_core::source_epoch_mismatch_for("purge"));
        }
        let generation = self.generation_for_guarded(resource, expected_epoch, "purge")?;
        self.purge_with_generation(resource, id, generation.as_deref())
            .await
    }

    async fn purge_many(&self, resource: &str, ids: &[RecordId]) -> Result<usize, DataError> {
        self.purge_many_with_generation(resource, ids, None).await
    }

    async fn purge_many_in_epoch(
        &self,
        resource: &str,
        ids: &[RecordId],
        expected_epoch: u64,
    ) -> Result<usize, DataError> {
        if self.source_epoch() != expected_epoch {
            return Err(admin_core::source_epoch_mismatch_for("purge"));
        }
        if ids.is_empty() {
            return Ok(0);
        }
        let generation = self.generation_for_guarded(resource, expected_epoch, "purge")?;
        self.purge_many_with_generation(resource, ids, generation.as_deref())
            .await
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

    /// Forwards a custom action to the server's global `POST {base}/_rpc`
    /// endpoint as an `{ action, payload }` envelope; the response body is
    /// the action's raw result.
    async fn invoke_rpc_raw(
        &self,
        action: &str,
        payload: serde_json::Value,
    ) -> Result<serde_json::Value, DataError> {
        let envelope = serde_json::json!({ "action": action, "payload": payload });

        let mut request = self
            .with_credentials_applied(Request::post(&format!("{}/_rpc", self.base_url)))
            .header("x-admin-role", self.current_role());

        if self.is_chaos_enabled() {
            request = request.header("x-simulate-error", "true");
        }

        let response = request
            .json(&envelope)
            .map_err(|error| DataError::Serialization(error.to_string()))?
            .send()
            .await
            .map_err(|error| DataError::Network(error.to_string()))?;

        Self::decode(response).await
    }

    async fn aggregate(
        &self,
        resource: &str,
        query: AggregateQuery,
    ) -> Result<AggregateResult, DataError> {
        let pairs = query.to_query_pairs();
        let pairs: Vec<(&str, String)> = pairs
            .iter()
            .map(|(key, value)| (key.as_str(), value.clone()))
            .collect();

        let response = self
            .with_credentials_applied(Request::get(&format!(
                "{}/_meta/aggregate",
                self.url(resource)
            )))
            .header("x-admin-role", self.current_role())
            .query(pairs)
            .send()
            .await
            .map_err(|error| DataError::Network(error.to_string()))?;

        self.observe_response_generation(resource, &response);
        Self::decode(response).await
    }
}

type StateChangeHook = Arc<dyn Fn(bool) + Send + Sync>;

/// Tries the real backend first and transparently falls back to an in-memory
/// provider when the network is unavailable.
#[derive(Clone)]
pub struct ResilientDataProvider {
    remote: RestDataProvider,
    local: SharedProvider,
    live: RwSignal<bool>,
    epoch: Arc<AtomicU64>,
    on_state_change: Option<StateChangeHook>,
}

impl ResilientDataProvider {
    pub fn new(remote: RestDataProvider, local: SharedProvider) -> Self {
        Self {
            remote,
            local,
            live: RwSignal::new(true),
            epoch: Arc::new(AtomicU64::new(0)),
            on_state_change: None,
        }
    }

    /// Registers a synchronous hook invoked with the new `live` state whenever
    /// the provider switches between the remote backend and the local fallback
    /// (after [`DataProvider::source_epoch`] and [`Self::live`] are updated).
    pub fn with_on_state_change(mut self, hook: impl Fn(bool) + Send + Sync + 'static) -> Self {
        self.on_state_change = Some(Arc::new(hook));
        self
    }

    /// `true` while HTTP requests are succeeding.
    pub fn live(&self) -> ReadSignal<bool> {
        self.live.read_only()
    }

    pub fn retry_remote(&self) {
        self.set_live(true);
    }

    pub fn remote(&self) -> &RestDataProvider {
        &self.remote
    }

    fn snapshot_with_remote(&self) -> (u64, u64, bool) {
        self.live.with_untracked(|live| {
            let local = self.epoch.load(Ordering::SeqCst);
            let remote = self.remote.source_epoch();
            (local.wrapping_add(remote), remote, *live)
        })
    }

    fn snapshot_state(&self) -> (u64, bool) {
        let (combined, _, is_live) = self.snapshot_with_remote();
        (combined, is_live)
    }

    fn set_live(&self, next: bool) {
        let mut changed = false;
        self.live.update(|live| {
            if *live != next {
                *live = next;
                self.epoch.fetch_add(1, Ordering::SeqCst);
                changed = true;
            }
        });
        if changed {
            if let Some(hook) = &self.on_state_change {
                hook(next);
            }
        }
    }

    fn go_offline(&self, error: &DataError) {
        if matches!(error, DataError::Network(_)) {
            self.set_live(false);
        }
    }
}

/// Returns `true` when a failed remote read may transition to and fall back on
/// the local store: only on network failures within the same `source_epoch` so
/// `NotFound`/`Forbidden` responses and superseded epochs never mask remote
/// errors with local records.
fn should_fallback_read(error: &DataError, start_epoch: u64, current_epoch: u64) -> bool {
    matches!(error, DataError::Network(_)) && start_epoch == current_epoch
}

#[async_trait(?Send)]
impl DataProvider for ResilientDataProvider {
    async fn get_list_raw(
        &self,
        resource: &str,
        params: GetListParams,
    ) -> Result<GetListResult<serde_json::Value>, DataError> {
        let (start_epoch, is_live) = self.snapshot_state();
        if !is_live {
            return self.local.get_list_raw(resource, params).await;
        }

        match self.remote.get_list_raw(resource, params.clone()).await {
            Ok(result) => Ok(result),
            Err(error) => {
                if matches!(error, DataError::Network(_)) {
                    if self.source_epoch() == start_epoch {
                        self.go_offline(&error);
                    }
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
        let (start_epoch, is_live) = self.snapshot_state();
        if !is_live {
            return self.local.get_one_raw(resource, id).await;
        }
        match self.remote.get_one_raw(resource, id).await {
            Ok(value) => Ok(value),
            Err(error) if should_fallback_read(&error, start_epoch, self.source_epoch()) => {
                self.go_offline(&error);
                self.local.get_one_raw(resource, id).await
            }
            Err(error) => Err(error),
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

    fn source_epoch(&self) -> u64 {
        self.epoch
            .load(Ordering::SeqCst)
            .wrapping_add(self.remote.source_epoch())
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

    async fn delete_many_in_epoch(
        &self,
        resource: &str,
        req: &BatchDeleteRequest,
        expected_epoch: u64,
    ) -> Result<usize, DataError> {
        let (current_epoch, remote_epoch, is_live) = self.snapshot_with_remote();
        if current_epoch != expected_epoch {
            return Err(DataError::Custom(
                "The active data source changed before the bulk delete ran.".to_string(),
            ));
        }
        if !is_live {
            return self.local.delete_many(resource, req).await;
        }
        match self
            .remote
            .delete_many_in_epoch(resource, req, remote_epoch)
            .await
        {
            Ok(count) => Ok(count),
            Err(error @ DataError::Network(_)) => {
                // Do not silently fail over to `self.local`: the operator
                // approved deleting remote records, not browser-memory ones.
                if self.source_epoch() == expected_epoch {
                    self.go_offline(&error);
                }
                Err(error)
            }
            Err(error) => Err(error),
        }
    }

    async fn delete_in_epoch(
        &self,
        resource: &str,
        id: &RecordId,
        expected_epoch: u64,
    ) -> Result<(), DataError> {
        let (current_epoch, remote_epoch, is_live) = self.snapshot_with_remote();
        if current_epoch != expected_epoch {
            return Err(admin_core::source_epoch_mismatch_for("delete"));
        }
        if !is_live {
            return self.local.delete(resource, id).await;
        }
        match self
            .remote
            .delete_in_epoch(resource, id, remote_epoch)
            .await
        {
            Ok(()) => Ok(()),
            Err(error @ DataError::Network(_)) => {
                if self.source_epoch() == expected_epoch {
                    self.go_offline(&error);
                }
                Err(error)
            }
            Err(error) => Err(error),
        }
    }

    async fn restore_raw(
        &self,
        resource: &str,
        id: &RecordId,
    ) -> Result<serde_json::Value, DataError> {
        let (expected_epoch, is_live) = self.snapshot_state();
        if !is_live {
            return self.local.restore_raw(resource, id).await;
        }
        match self.remote.restore_raw(resource, id).await {
            Ok(value) => Ok(value),
            Err(error @ DataError::Network(_)) => {
                if self.source_epoch() == expected_epoch {
                    self.go_offline(&error);
                }
                Err(error)
            }
            Err(error) => Err(error),
        }
    }

    async fn restore_in_epoch_raw(
        &self,
        resource: &str,
        id: &RecordId,
        expected_epoch: u64,
    ) -> Result<serde_json::Value, DataError> {
        let (current_epoch, remote_epoch, is_live) = self.snapshot_with_remote();
        if current_epoch != expected_epoch {
            return Err(admin_core::source_epoch_mismatch_for("restore"));
        }
        if !is_live {
            return self.local.restore_raw(resource, id).await;
        }
        match self
            .remote
            .restore_in_epoch_raw(resource, id, remote_epoch)
            .await
        {
            Ok(value) => Ok(value),
            Err(error @ DataError::Network(_)) => {
                if self.source_epoch() == expected_epoch {
                    self.go_offline(&error);
                }
                Err(error)
            }
            Err(error) => Err(error),
        }
    }

    async fn restore_many(&self, resource: &str, ids: &[RecordId]) -> Result<usize, DataError> {
        let (expected_epoch, is_live) = self.snapshot_state();
        if !is_live {
            return self.local.restore_many(resource, ids).await;
        }
        match self.remote.restore_many(resource, ids).await {
            Ok(count) => Ok(count),
            Err(error @ DataError::Network(_)) => {
                if self.source_epoch() == expected_epoch {
                    self.go_offline(&error);
                }
                Err(error)
            }
            Err(error) => Err(error),
        }
    }

    async fn restore_many_in_epoch(
        &self,
        resource: &str,
        ids: &[RecordId],
        expected_epoch: u64,
    ) -> Result<usize, DataError> {
        let (current_epoch, remote_epoch, is_live) = self.snapshot_with_remote();
        if current_epoch != expected_epoch {
            return Err(admin_core::source_epoch_mismatch_for("restore"));
        }
        if ids.is_empty() {
            return Ok(0);
        }
        if !is_live {
            return self.local.restore_many(resource, ids).await;
        }
        match self
            .remote
            .restore_many_in_epoch(resource, ids, remote_epoch)
            .await
        {
            Ok(count) => Ok(count),
            Err(error @ DataError::Network(_)) => {
                if self.source_epoch() == expected_epoch {
                    self.go_offline(&error);
                }
                Err(error)
            }
            Err(error) => Err(error),
        }
    }

    async fn purge(&self, resource: &str, id: &RecordId) -> Result<(), DataError> {
        let (expected_epoch, is_live) = self.snapshot_state();
        if !is_live {
            return self.local.purge(resource, id).await;
        }
        match self.remote.purge(resource, id).await {
            Ok(()) => Ok(()),
            Err(error @ DataError::Network(_)) => {
                if self.source_epoch() == expected_epoch {
                    self.go_offline(&error);
                }
                Err(error)
            }
            Err(error) => Err(error),
        }
    }

    async fn purge_in_epoch(
        &self,
        resource: &str,
        id: &RecordId,
        expected_epoch: u64,
    ) -> Result<(), DataError> {
        let (current_epoch, remote_epoch, is_live) = self.snapshot_with_remote();
        if current_epoch != expected_epoch {
            return Err(admin_core::source_epoch_mismatch_for("purge"));
        }
        if !is_live {
            return self.local.purge(resource, id).await;
        }
        match self.remote.purge_in_epoch(resource, id, remote_epoch).await {
            Ok(()) => Ok(()),
            Err(error @ DataError::Network(_)) => {
                if self.source_epoch() == expected_epoch {
                    self.go_offline(&error);
                }
                Err(error)
            }
            Err(error) => Err(error),
        }
    }

    async fn purge_many(&self, resource: &str, ids: &[RecordId]) -> Result<usize, DataError> {
        let (expected_epoch, is_live) = self.snapshot_state();
        if !is_live {
            return self.local.purge_many(resource, ids).await;
        }
        match self.remote.purge_many(resource, ids).await {
            Ok(count) => Ok(count),
            Err(error @ DataError::Network(_)) => {
                if self.source_epoch() == expected_epoch {
                    self.go_offline(&error);
                }
                Err(error)
            }
            Err(error) => Err(error),
        }
    }

    async fn purge_many_in_epoch(
        &self,
        resource: &str,
        ids: &[RecordId],
        expected_epoch: u64,
    ) -> Result<usize, DataError> {
        let (current_epoch, remote_epoch, is_live) = self.snapshot_with_remote();
        if current_epoch != expected_epoch {
            return Err(admin_core::source_epoch_mismatch_for("purge"));
        }
        if ids.is_empty() {
            return Ok(0);
        }
        if !is_live {
            return self.local.purge_many(resource, ids).await;
        }
        match self
            .remote
            .purge_many_in_epoch(resource, ids, remote_epoch)
            .await
        {
            Ok(count) => Ok(count),
            Err(error @ DataError::Network(_)) => {
                if self.source_epoch() == expected_epoch {
                    self.go_offline(&error);
                }
                Err(error)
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

    async fn aggregate(
        &self,
        resource: &str,
        query: AggregateQuery,
    ) -> Result<AggregateResult, DataError> {
        let (start_epoch, is_live) = self.snapshot_state();
        if !is_live {
            return self.local.aggregate(resource, query).await;
        }
        match self.remote.aggregate(resource, query.clone()).await {
            Ok(result) => Ok(result),
            Err(error) if should_fallback_read(&error, start_epoch, self.source_epoch()) => {
                self.go_offline(&error);
                self.local.aggregate(resource, query).await
            }
            Err(error) => Err(error),
        }
    }

    /// Forwards to the remote provider with **no local fallback**: RPC
    /// actions may be non-idempotent (see `DataProvider::invoke_rpc_raw`),
    /// so a transport failure must surface to the caller instead of being
    /// silently replayed against the fallback store.
    async fn invoke_rpc_raw(
        &self,
        action: &str,
        payload: serde_json::Value,
    ) -> Result<serde_json::Value, DataError> {
        self.remote.invoke_rpc_raw(action, payload).await
    }
}

/// Percent-encodes a single URL path segment per RFC 3986 unreserved characters
/// (`ALPHA / DIGIT / "-" / "." / "_" / "~"`).
fn encode_path_segment(raw: &str) -> String {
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::Future;
    use std::pin::pin;
    use std::sync::Mutex;
    use std::task::{Context, Poll, Waker};

    #[derive(Default)]
    struct RecordingLocal {
        deleted: Mutex<Vec<RecordId>>,
        restored: Mutex<Vec<RecordId>>,
        purged: Mutex<Vec<RecordId>>,
    }

    #[async_trait(?Send)]
    impl DataProvider for RecordingLocal {
        async fn get_list_raw(
            &self,
            _resource: &str,
            _params: GetListParams,
        ) -> Result<GetListResult<serde_json::Value>, DataError> {
            Ok(GetListResult {
                data: Vec::new(),
                total: 0,
            })
        }

        async fn get_one_raw(
            &self,
            _resource: &str,
            id: &RecordId,
        ) -> Result<serde_json::Value, DataError> {
            Err(DataError::NotFound(id.to_string()))
        }

        async fn create_raw(
            &self,
            _resource: &str,
            payload: serde_json::Value,
        ) -> Result<serde_json::Value, DataError> {
            Ok(payload)
        }

        async fn update_raw(
            &self,
            _resource: &str,
            _id: &RecordId,
            payload: serde_json::Value,
        ) -> Result<serde_json::Value, DataError> {
            Ok(payload)
        }

        async fn delete(&self, _resource: &str, id: &RecordId) -> Result<(), DataError> {
            self.deleted.lock().unwrap().push(id.clone());
            Ok(())
        }

        async fn restore_raw(
            &self,
            _resource: &str,
            id: &RecordId,
        ) -> Result<serde_json::Value, DataError> {
            self.restored.lock().unwrap().push(id.clone());
            Ok(serde_json::json!({ "id": id }))
        }

        async fn purge(&self, _resource: &str, id: &RecordId) -> Result<(), DataError> {
            self.purged.lock().unwrap().push(id.clone());
            Ok(())
        }
    }

    fn poll_ready<F: Future>(future: F) -> F::Output {
        let mut future = pin!(future);
        let mut cx = Context::from_waker(Waker::noop());
        match future.as_mut().poll(&mut cx) {
            Poll::Ready(output) => output,
            Poll::Pending => panic!("test future unexpectedly yielded Pending"),
        }
    }

    #[test]
    fn epoch_tracks_transitions_and_guards_delete_many() {
        let owner = Owner::new();
        owner.set();

        let local = Arc::new(RecordingLocal::default());
        let events = Arc::new(Mutex::new(Vec::<(bool, u64)>::new()));
        let events_hook = events.clone();

        let provider = Arc::new(
            ResilientDataProvider::new(
                RestDataProvider::new("http://127.0.0.1:3000/api"),
                local.clone(),
            )
            .with_on_state_change(move |live| {
                events_hook.lock().unwrap().push((live, u64::from(live)));
            }),
        );
        let shared: SharedProvider = provider.clone();

        assert_eq!(shared.source_epoch(), 0);
        // Non-network errors must not flip offline or bump the epoch.
        provider.go_offline(&DataError::Custom("HTTP 500".into()));
        assert_eq!(shared.source_epoch(), 0);
        assert!(provider.live().get_untracked());

        // Network failure switches offline once; repeated calls are idempotent.
        provider.go_offline(&DataError::Network("refused".into()));
        provider.go_offline(&DataError::Network("refused".into()));
        assert_eq!(shared.source_epoch(), 1);
        assert!(!provider.live().get_untracked());

        let req = BatchDeleteRequest::new(vec![RecordId::Number(1)]);
        // A delete approved under epoch 0 (remote) must not execute on epoch 1 (local).
        let stale = poll_ready(shared.delete_many_in_epoch("customers", &req, 0));
        assert!(stale.is_err());
        assert!(local.deleted.lock().unwrap().is_empty());

        // A delete approved under epoch 1 (local) executes on local.
        let fresh = poll_ready(shared.delete_many_in_epoch("customers", &req, 1));
        assert_eq!(fresh.unwrap(), 1);
        assert_eq!(*local.deleted.lock().unwrap(), vec![RecordId::Number(1)]);

        // Reconnecting bumps the epoch to 2 and fires the hook again.
        provider.retry_remote();
        assert_eq!(shared.source_epoch(), 2);
        assert!(provider.live().get_untracked());

        // A delete approved under epoch 1 (local) must not hit epoch 2 (remote).
        let stale_reconnect = poll_ready(shared.delete_many_in_epoch("customers", &req, 1));
        assert!(stale_reconnect.is_err());

        // Single delete, restore, and purge epoch guards reject stale epochs.
        let one = RecordId::Number(7);
        assert!(poll_ready(shared.delete_in_epoch("customers", &one, 1)).is_err());
        assert!(poll_ready(shared.restore_in_epoch_raw("customers", &one, 1)).is_err());
        assert!(poll_ready(shared.restore_many_in_epoch(
            "customers",
            std::slice::from_ref(&one),
            1
        ))
        .is_err());
        assert!(poll_ready(shared.purge_in_epoch("customers", &one, 1)).is_err());
        assert!(
            poll_ready(shared.purge_many_in_epoch("customers", std::slice::from_ref(&one), 1))
                .is_err()
        );
        assert!(local.restored.lock().unwrap().is_empty());
        assert!(local.purged.lock().unwrap().is_empty());

        // Offline epoch (3) forwards matching single/batch restore & purge to local.
        provider.go_offline(&DataError::Network("down".into()));
        assert_eq!(shared.source_epoch(), 3);
        poll_ready(shared.delete_in_epoch("customers", &one, 3)).unwrap();
        poll_ready(shared.restore_in_epoch_raw("customers", &one, 3)).unwrap();
        assert_eq!(
            poll_ready(shared.restore_many_in_epoch("customers", &[one.clone(), one.clone()], 3))
                .unwrap(),
            1
        );
        poll_ready(shared.purge_in_epoch("customers", &one, 3)).unwrap();
        assert_eq!(
            poll_ready(shared.purge_many_in_epoch("customers", &[one.clone(), one.clone()], 3))
                .unwrap(),
            1
        );
        assert_eq!(local.restored.lock().unwrap().len(), 2);
        assert_eq!(local.purged.lock().unwrap().len(), 2);

        assert_eq!(
            *events.lock().unwrap(),
            vec![(false, 0), (true, 1), (false, 0)]
        );

        // Read fallback is restricted to network errors in the same source epoch.
        assert!(should_fallback_read(
            &DataError::Network("down".into()),
            2,
            2
        ));
        assert!(!should_fallback_read(
            &DataError::Network("down".into()),
            1,
            2
        ));
        assert!(!should_fallback_read(
            &DataError::NotFound("1".into()),
            2,
            2
        ));
        assert!(!should_fallback_read(
            &DataError::Unauthorized("1".into()),
            2,
            2
        ));
        assert!(!should_fallback_read(
            &DataError::Serialization("bad json".into()),
            2,
            2
        ));
        assert!(!should_fallback_read(
            &DataError::Custom("HTTP 500".into()),
            2,
            2
        ));
    }

    #[test]
    fn url_item_percent_encodes_reserved_segment_bytes() {
        let provider = RestDataProvider::new("http://127.0.0.1:3000/api");
        assert_eq!(
            provider.url_item("products", &RecordId::Number(42)),
            "http://127.0.0.1:3000/api/products/42"
        );
        assert_eq!(
            provider.url_item("products", &RecordId::String("item#1".into())),
            "http://127.0.0.1:3000/api/products/item%231"
        );
        assert_eq!(
            provider.url_item("products", &RecordId::String("a/b?c=1&d=%20".into())),
            "http://127.0.0.1:3000/api/products/a%2Fb%3Fc%3D1%26d%3D%2520"
        );
        assert_eq!(
            provider.url_item("products", &RecordId::String("café-1.0_~".into())),
            "http://127.0.0.1:3000/api/products/caf%C3%A9-1.0_~"
        );
    }

    #[test]
    fn rest_provider_tracks_backend_generations_and_ignores_stale_order() {
        let provider = RestDataProvider::new("http://127.0.0.1:3000/api");
        assert_eq!(provider.source_epoch(), 0);
        assert_eq!(provider.generation_for("customers", 0), None);
        // Before the server has ever advertised a generation, guarded calls stay backwards-compatible.
        assert_eq!(
            provider
                .generation_for_guarded("customers", 0, "purge")
                .unwrap(),
            None
        );

        // First observation per resource binds without spuriously bumping.
        provider.record_backend_generation("customers", "abc-1");
        provider.record_backend_generation("orders", "abc-2");
        assert_eq!(provider.source_epoch(), 0);
        assert_eq!(
            provider.generation_for("customers", 0).as_deref(),
            Some("abc-1")
        );
        // Once the server advertises generations, an unobserved resource is rejected rather than unguarded.
        assert!(provider
            .generation_for_guarded("products", 0, "purge")
            .is_err());
        assert_eq!(
            provider.generation_for("orders", 0).as_deref(),
            Some("abc-2")
        );

        // Same generation does not bump.
        provider.record_backend_generation("customers", "abc-1");
        assert_eq!(provider.source_epoch(), 0);

        // Newer sequence bumps epoch and records the new binding.
        provider.record_backend_generation("customers", "abc-5");
        assert_eq!(provider.source_epoch(), 1);
        assert_eq!(
            provider.generation_for("customers", 1).as_deref(),
            Some("abc-5")
        );

        // Out-of-order response with lower sequence from the same boot nonce is ignored.
        provider.record_backend_generation("customers", "abc-3");
        assert_eq!(provider.source_epoch(), 1);
        assert_eq!(
            provider.generation_for("customers", 1).as_deref(),
            Some("abc-5")
        );

        // Different boot nonce (e.g. server restart) bumps even with seq 1.
        provider.record_backend_generation("customers", "def-1");
        assert_eq!(provider.source_epoch(), 2);
        assert_eq!(
            provider.generation_for("customers", 2).as_deref(),
            Some("def-1")
        );

        // Stale epoch purge is rejected locally before issuing a request.
        let owner = leptos::prelude::Owner::new();
        owner.set();
        let local = Arc::new(RecordingLocal::default());
        let resilient = ResilientDataProvider::new(provider.clone(), local);
        assert_eq!(resilient.source_epoch(), 2);
        resilient.go_offline(&DataError::Network("down".into()));
        assert_eq!(resilient.source_epoch(), 3);
        resilient.retry_remote();
        assert_eq!(resilient.source_epoch(), 4);
        let (combined, remote_epoch, is_live) = resilient.snapshot_with_remote();
        assert_eq!((combined, remote_epoch, is_live), (4, 2, true));
    }

    #[test]
    fn profile_generation_tracks_cross_resource_consistency() {
        let provider = RestDataProvider::new("/api");

        // Unseen resources sharing the same committed profile do not bump epoch.
        provider.record_profile_generation("boot-1");
        provider.record_backend_generation("customers", "boot-2");
        assert_eq!(provider.source_epoch(), 0);
        provider.record_profile_generation("boot-1");
        provider.record_backend_generation("products", "boot-3");
        assert_eq!(provider.source_epoch(), 0);

        // Even an unseen resource carrying a newer profile bumps epoch immediately
        // so an in-flight multi-resource batch rejects the mixed snapshot.
        provider.record_profile_generation("boot-4");
        provider.record_backend_generation("orders", "boot-5");
        assert_eq!(provider.source_epoch(), 1);

        // A late out-of-order response from an earlier profile bumps epoch to
        // reject the stale batch without rewinding the profile watermark.
        provider.record_profile_generation("boot-1");
        assert_eq!(provider.source_epoch(), 2);
        provider.record_profile_generation("boot-4");
        assert_eq!(provider.source_epoch(), 2);

        // A new boot nonce after server restart advances both watermark and epoch.
        provider.record_profile_generation("next-1");
        assert_eq!(provider.source_epoch(), 3);
    }
}
