//! Generic Axum CRUD router, batch endpoints and SSE delta broadcast.
//!
//! ```ignore
//! let app = AdminAxumRouter::new()
//!     .register_resource(customers)
//!     .into_router();
//! ```
//!
//! Every registered resource automatically gets:
//!
//! ```text
//! GET    /api/{resource}                 list (search, filter, trash, sort, paginate)
//! POST   /api/{resource}                 create
//! GET    /api/{resource}/many?ids=1,2    batched fetch (N+1 killer)
//! GET    /api/{resource}/_meta/aggregate active-row totals, grouped counts/sums & time-series
//! POST   /api/{resource}/batch-update    atomic bulk field update
//! POST   /api/{resource}/batch-delete    atomic bulk delete
//! GET    /api/{resource}/{id}            read one
//! PUT    /api/{resource}/{id}            update one
//! DELETE /api/{resource}/{id}            delete one (soft-delete when enabled)
//! POST   /api/{resource}/{id}/restore    restore one soft-deleted record
//! DELETE /api/{resource}/{id}/purge      permanently purge one soft-deleted record
//! POST   /api/{resource}/batch-restore   restore multiple soft-deleted records
//! POST   /api/{resource}/batch-purge     permanently purge multiple soft-deleted records
//! GET    /api/events/live-stream         SSE delta stream
//! GET    /api/_admin/connections         database connection control plane
//! ```
//!
//! Storage is pluggable: every handler talks to
//! [`admin_db::StorageBackend<T>`], so the same router runs over the in-memory
//! store, SQLite or PostgreSQL, and the connection registry can swap the live
//! backend without a restart.

pub mod auth;
pub mod connections;
pub mod setup;
pub mod switch;

use admin_auth::{AuthMode, AuthService, SessionSigner};
use admin_core::querying::{list_query_from_pairs, MAX_SORT_CHAIN};
use admin_core::trash::{is_soft_deleted, TrashFilter};
use admin_core::{
    validate_aggregate_query, AdminResource, AggregateQuery, AggregateResult, BatchDeleteRequest,
    BatchUpdateRequest, DataError, DataProvider, EnterprisePolicy, FieldPermission, GetListResult,
    RecordId, RestListQuery, Role, RpcCaller, SharedProvider,
};
use admin_db::{ConnectionRegistry, InMemoryBackend, StorageBackend};
use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{
        sse::{Event, KeepAlive, Sse},
        IntoResponse, Response,
    },
    routing::{get, post},
    Json, Router,
};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::{
    convert::Infallible,
    ops::Deref,
    sync::{Arc, OnceLock},
};
use tokio::sync::{broadcast, Mutex, RwLockReadGuard};
use tower_http::cors::{AllowOrigin, CorsLayer};

pub use admin_core::{DeltaKind, EntityDelta};

pub use auth::{AuthGuard, AuthState};

/// Process-wide SSE hub.
#[derive(Clone)]
pub struct LiveHub {
    tx: broadcast::Sender<EntityDelta>,
}

impl LiveHub {
    fn new(capacity: usize) -> Self {
        let (tx, _rx) = broadcast::channel(capacity);
        Self { tx }
    }

    pub fn emit(&self, delta: EntityDelta) {
        let _ = self.tx.send(delta);
    }

    fn subscribe(&self) -> broadcast::Receiver<EntityDelta> {
        self.tx.subscribe()
    }
}

pub fn live_hub() -> &'static LiveHub {
    static HUB: OnceLock<LiveHub> = OnceLock::new();
    HUB.get_or_init(|| LiveHub::new(2_048))
}

/// Response and optional precondition header binding a read snapshot to the
/// active storage backend generation (see [`SwitchableBackend::generation`]).
pub const BACKEND_GENERATION_HEADER: &str = "x-admin-backend-generation";

/// Response header binding a read snapshot to the router's committed profile
/// revision across all registered resources. Every resource served from the
/// same committed profile shares the same token; atomic profile activations and
/// setup re-seeds publish a new token so multi-resource clients can reject
/// batches spanning a switch even on their first read of a resource.
pub const PROFILE_GENERATION_HEADER: &str = "x-admin-profile-generation";

/// Router-scoped invalidation event emitted by connection activation and setup
/// seeding and delivered exclusively to SSE subscribers attached to the same
/// [`AdminAxumRouter`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RouterEvent {
    /// Every registered resource switched atomically to a new profile or full
    /// reseed; translated into a `Lagged` frame so clients invalidate all
    /// cached queries and aggregates.
    ProfileActivated,
    /// A single resource was reseeded without altering other resources; emitted
    /// as a payload-less resource delta so untouched resources keep their
    /// cached state, generations, and undo history.
    ResourceReset(String),
}

fn generation_headers(generation: &str, profile: Option<&str>) -> HeaderMap {
    let mut headers = HeaderMap::new();
    if let Ok(value) = axum::http::HeaderValue::from_str(generation) {
        headers.insert(
            axum::http::HeaderName::from_static(BACKEND_GENERATION_HEADER),
            value,
        );
    }
    if let Some(profile) = profile {
        if let Ok(value) = axum::http::HeaderValue::from_str(profile) {
            headers.insert(
                axum::http::HeaderName::from_static(PROFILE_GENERATION_HEADER),
                value,
            );
        }
    }
    headers
}

fn check_backend_generation(headers: &HeaderMap, current: &str) -> Result<(), Response> {
    let Some(raw) = headers.get(BACKEND_GENERATION_HEADER) else {
        return Ok(());
    };
    let expected = raw.to_str().map(str::trim).map_err(|_| {
        (
            StatusCode::BAD_REQUEST,
            format!("invalid {BACKEND_GENERATION_HEADER} header"),
        )
            .into_response()
    })?;
    if expected.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            format!("empty {BACKEND_GENERATION_HEADER} header"),
        )
            .into_response());
    }
    if expected != current {
        return Err((
            StatusCode::CONFLICT,
            generation_headers(current, None),
            "active backend changed; refresh and try again".to_string(),
        )
            .into_response());
    }
    Ok(())
}

/// CORS layer for session mode behind a split origin (e.g. the CRM demo on
/// `http://127.0.0.1:8080` calling the API on `http://127.0.0.1:3000`).
///
/// Only the listed origins get an `Access-Control-Allow-Origin` echo; the
/// layer allows credentials (required for the `HttpOnly` session cookie),
/// the methods the admin UI uses, and the `content-type` / `x-admin-role` /
/// `x-simulate-error` / `x-admin-backend-generation` request headers. Unlike
/// `CorsLayer::very_permissive` this never reflects arbitrary origins, so a
/// deployed session-mode server stays protected from cross-site requests.
///
/// ```
/// use admin_axum::{session_cors, AdminAxumRouter};
///
/// let app = AdminAxumRouter::new()
///     .secure_auth("a-32-byte-secret-for-tests-0123456")
///     .with_cors(session_cors(["http://127.0.0.1:8080"]))
///     .into_router();
/// # let _ = app;
/// ```
pub fn session_cors<I, S>(origins: I) -> CorsLayer
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    use axum::http::{header, HeaderValue, Method};

    let allowed: Vec<HeaderValue> = origins
        .into_iter()
        .filter_map(|origin| HeaderValue::from_str(origin.as_ref().trim()).ok())
        .collect();

    let mut layer = CorsLayer::new()
        .allow_credentials(true)
        .allow_methods([
            Method::GET,
            Method::POST,
            Method::PUT,
            Method::PATCH,
            Method::DELETE,
            Method::OPTIONS,
        ])
        .allow_headers([
            header::CONTENT_TYPE,
            header::ACCEPT,
            header::COOKIE,
            header::AUTHORIZATION,
            axum::http::HeaderName::from_static("x-admin-role"),
            axum::http::HeaderName::from_static("x-simulate-error"),
            axum::http::HeaderName::from_static(BACKEND_GENERATION_HEADER),
        ])
        .expose_headers([
            axum::http::HeaderName::from_static(BACKEND_GENERATION_HEADER),
            axum::http::HeaderName::from_static(PROFILE_GENERATION_HEADER),
        ]);

    layer = if allowed.is_empty() {
        layer
    } else {
        layer.allow_origin(AllowOrigin::list(allowed))
    };
    layer
}

fn chaos_requested(headers: &HeaderMap) -> bool {
    headers
        .get("x-simulate-error")
        .and_then(|value| value.to_str().ok())
        .map(|value| value.eq_ignore_ascii_case("true"))
        .unwrap_or(false)
}

fn unauthorized() -> (StatusCode, String) {
    (
        StatusCode::UNAUTHORIZED,
        "authentication required: sign in first".to_string(),
    )
}

fn deny(role: Role, capability: &str) -> (StatusCode, String) {
    (
        StatusCode::FORBIDDEN,
        format!("RBAC denied: role '{role}' cannot {capability}"),
    )
}

fn conflict() -> (StatusCode, String) {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        "Axum backend: simulated database transaction conflict".to_string(),
    )
}

/// Maps a storage error onto an HTTP response.
fn to_http(error: DataError) -> (StatusCode, String) {
    let status = match &error {
        DataError::NotFound(_) => StatusCode::NOT_FOUND,
        DataError::Unauthorized(_) => StatusCode::UNAUTHORIZED,
        DataError::Serialization(_) => StatusCode::BAD_REQUEST,
        DataError::Conflict(_) => StatusCode::CONFLICT,
        DataError::Network(_) | DataError::Custom(_) => StatusCode::INTERNAL_SERVER_ERROR,
    };
    (status, error.message())
}

fn parse_record_id(raw: &str) -> RecordId {
    match raw.parse::<u64>() {
        Ok(number) => RecordId::Number(number),
        Err(_) => RecordId::String(raw.to_string()),
    }
}

enum ActiveBackend<'a, T: AdminResource> {
    Static {
        backend: &'a Arc<dyn StorageBackend<T>>,
        generation: &'a str,
        profile_generation: Option<String>,
    },
    Guarded {
        guard: RwLockReadGuard<'a, Arc<dyn StorageBackend<T>>>,
        generation: String,
        profile_generation: Option<String>,
    },
}

impl<T: AdminResource> ActiveBackend<'_, T> {
    fn generation(&self) -> &str {
        match self {
            Self::Static { generation, .. } => generation,
            Self::Guarded { generation, .. } => generation.as_str(),
        }
    }

    fn profile_generation(&self) -> Option<&str> {
        match self {
            Self::Static {
                profile_generation, ..
            }
            | Self::Guarded {
                profile_generation, ..
            } => profile_generation.as_deref(),
        }
    }

    fn headers(&self) -> HeaderMap {
        generation_headers(self.generation(), self.profile_generation())
    }
}

impl<T: AdminResource> Deref for ActiveBackend<'_, T> {
    type Target = dyn StorageBackend<T>;

    fn deref(&self) -> &Self::Target {
        let arc: &Arc<dyn StorageBackend<T>> = match self {
            Self::Static { backend, .. } => backend,
            Self::Guarded { guard, .. } => guard,
        };
        arc.as_ref()
    }
}

/// State shared by every handler: the live backend plus the auth policy.
#[derive(Clone)]
pub struct ResourceState<T: AdminResource> {
    pub backend: Arc<dyn StorageBackend<T>>,
    pub auth: Arc<auth::AuthGuard>,
    switchable: Option<Arc<switch::SwitchableBackend<T>>>,
    static_generation: Arc<str>,
    profile_revision: Option<Arc<tokio::sync::RwLock<String>>>,
    /// Serializes the read-modify-write behind partial updates (and the
    /// whole-row writes that race with them) so two concurrent callers
    /// cannot revert fields the other one just committed.
    update_lock: Arc<tokio::sync::Mutex<()>>,
}

impl<T: AdminResource> ResourceState<T> {
    fn from_switchable(backend: Arc<switch::SwitchableBackend<T>>, auth: auth::AuthGuard) -> Self
    where
        T: Serialize + DeserializeOwned,
    {
        Self::from_switchable_with_profile(backend, auth, None)
    }

    fn from_switchable_with_profile(
        backend: Arc<switch::SwitchableBackend<T>>,
        auth: auth::AuthGuard,
        profile_revision: Option<Arc<tokio::sync::RwLock<String>>>,
    ) -> Self
    where
        T: Serialize + DeserializeOwned,
    {
        Self {
            backend: backend.clone(),
            auth: Arc::new(auth),
            switchable: Some(backend),
            static_generation: Arc::from(""),
            profile_revision,
            update_lock: Arc::new(tokio::sync::Mutex::new(())),
        }
    }

    /// Reads are allowed for any authenticated user; in session mode an
    /// anonymous request is rejected instead of silently downgraded.
    fn ensure_read(&self, headers: &HeaderMap) -> Result<Option<Role>, (StatusCode, String)> {
        let role = self.auth.role(headers);
        if self.auth.is_session_mode() && role.is_none() {
            Err(unauthorized())
        } else {
            Ok(role)
        }
    }

    /// Acquires the active inner backend, holding `SwitchableBackend`'s read
    /// guard when present so a concurrent swap waits until the handler finishes
    /// writing, reading back rows, and emitting SSE deltas.
    async fn acquire_backend(&self) -> ActiveBackend<'_, T> {
        // Hold the router-wide profile read lock across acquiring the resource's
        // backend read guard so an atomic profile switch cannot commit between
        // reading `profile_revision` and pinning this resource's backend.
        let profile_guard = match &self.profile_revision {
            Some(revision) => Some(revision.read().await),
            None => None,
        };
        let active = match &self.switchable {
            Some(switchable) => {
                let guard = switchable.read().await;
                let generation = switchable.generation();
                let profile_generation = profile_guard.as_deref().cloned();
                ActiveBackend::Guarded {
                    guard,
                    generation,
                    profile_generation,
                }
            }
            None => ActiveBackend::Static {
                backend: &self.backend,
                generation: &self.static_generation,
                profile_generation: profile_guard.as_deref().cloned(),
            },
        };
        drop(profile_guard);
        active
    }
}

/// Maximum RPC actions running at once; beyond it the endpoint answers 503
/// instead of queueing unbounded work.
const MAX_CONCURRENT_RPC: usize = 4;

/// State for the global `POST /api/_rpc` custom-action endpoint.
#[derive(Clone)]
struct RpcState {
    auth: auth::AuthGuard,
    provider: SharedProvider,
    /// Explicit opt-in that lets development-header mode dispatch RPC
    /// (see [`AdminAxumRouter::allow_rpc_in_development`]).
    allow_dev_mode: bool,
    /// Bounds in-flight actions: every admitted call holds a permit until
    /// its job finishes on the executor, so the limit stays in force for
    /// the whole execution — not just while a caller waits.
    semaphore: Arc<tokio::sync::Semaphore>,
}

/// Request envelope for `POST /api/_rpc`: a provider-defined action name
/// plus its JSON payload (`null` when the field is omitted).
#[derive(Debug, Deserialize)]
struct RpcRequest {
    action: String,
    #[serde(default)]
    payload: Option<serde_json::Value>,
}

/// One admitted RPC action travelling to the executor thread.
struct RpcJob {
    provider: SharedProvider,
    action: String,
    payload: serde_json::Value,
    /// Verified identity the router authenticated for this request.
    caller: RpcCaller,
    /// Dropped only when the job's task completes (see [`RpcState::semaphore`]).
    _permit: tokio::sync::OwnedSemaphorePermit,
    reply: tokio::sync::oneshot::Sender<Result<serde_json::Value, DataError>>,
}

/// Process-wide RPC executor: one dedicated thread owning a current-thread
/// Tokio runtime for the life of the process.
///
/// `DataProvider` is `?Send` (WASM providers hold gloo/web-sys state) while
/// axum handlers must return `Send` futures, so jobs hop to this thread via
/// a channel. The runtime outlives individual calls: tasks a provider
/// spawns with `tokio::spawn` keep running after the action returns
/// instead of being cancelled by a dropped per-call runtime.
fn rpc_executor() -> Result<&'static tokio::sync::mpsc::UnboundedSender<RpcJob>, DataError> {
    static EXECUTOR: OnceLock<tokio::sync::mpsc::UnboundedSender<RpcJob>> = OnceLock::new();
    if let Some(tx) = EXECUTOR.get() {
        return Ok(tx);
    }
    // Fallible startup: the runtime is built INSIDE the worker thread and
    // its sender is published only after the worker acknowledges readiness,
    // so a failed initialization is reported to this caller and retried by
    // the next one instead of caching a dead channel — and a runtime is
    // never dropped on this (request) thread, which would panic instead of
    // returning the mapped error.
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<RpcJob>();
    let (started_tx, started_rx) = std::sync::mpsc::channel::<Result<(), String>>();
    std::thread::Builder::new()
        .name("rust-admin-rpc".to_string())
        .spawn(move || {
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(error) => {
                    let _ = started_tx.send(Err(format!("rpc executor runtime: {error}")));
                    return;
                }
            };
            if started_tx.send(Ok(())).is_err() {
                // The first caller gave up before the worker was ready;
                // nothing was published, so the next call starts over.
                return;
            }
            runtime.block_on(async move {
                // `invoke_rpc_*` futures are `?Send`, so jobs run via
                // `spawn_local` on this thread's LocalSet; the runtime
                // itself keeps provider-spawned `tokio::spawn` tasks alive
                // for the life of the process.
                let local = tokio::task::LocalSet::new();
                local
                    .run_until(async move {
                        while let Some(job) = rx.recv().await {
                            tokio::task::spawn_local(async move {
                                // Edition-2021 precise capture: name the
                                // permit so it moves into the task and is
                                // held until the action finishes — the
                                // four-action limit must cover execution,
                                // not just dequeue.
                                let _permit = job._permit;
                                let result = job
                                    .provider
                                    .invoke_rpc_as(&job.action, job.payload, job.caller)
                                    .await;
                                let _ = job.reply.send(result);
                            });
                        }
                    })
                    .await;
            });
        })
        .map_err(|error| DataError::Custom(format!("rpc executor thread: {error}")))?;
    // Wait for the worker's startup acknowledgement without blocking the
    // async context (`blocking_recv` would panic here): the thread either
    // reports a build failure — nothing published, retried by the next
    // call — or is ready to receive jobs.
    let started = loop {
        match started_rx.try_recv() {
            Ok(result) => break result,
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                break Err("rpc executor thread exited during startup".to_string());
            }
        }
    };
    started.map_err(DataError::Custom)?;
    // Concurrent first calls may each build a worker; the loser's sender
    // drops here, its receiver closes, and that thread exits immediately.
    Ok(EXECUTOR.get_or_init(|| tx))
}

/// Enqueues an admitted action on the [`rpc_executor`] and awaits its
/// result as a `Send` future.
fn dispatch_rpc(
    provider: SharedProvider,
    action: String,
    payload: serde_json::Value,
    caller: RpcCaller,
    permit: tokio::sync::OwnedSemaphorePermit,
) -> Result<
    impl std::future::Future<Output = Result<serde_json::Value, DataError>> + Send,
    (StatusCode, String),
> {
    let executor = rpc_executor().map_err(to_http)?;
    let (reply, rx) = tokio::sync::oneshot::channel();
    executor
        .send(RpcJob {
            provider,
            action,
            payload,
            caller,
            _permit: permit,
            reply,
        })
        .map_err(|_| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "rpc executor is not running".to_string(),
            )
        })?;
    Ok(async move {
        rx.await
            .unwrap_or_else(|error| Err(DataError::Custom(format!("rpc dispatch failed: {error}"))))
    })
}

/// Dispatches a custom action to the registered RPC provider.
///
/// Identity: signed-session mode requires a real session (401 otherwise).
/// Development-header mode — which trusts client-supplied roles and
/// defaults to Admin when the header is absent — only dispatches after an
/// explicit [`AdminAxumRouter::allow_rpc_in_development`] opt-in, so
/// mounting a provider can never grant unauthenticated dispatch by
/// default. Custom actions commonly mutate state, so a write-capable role
/// (Admin/Editor) is required; Viewer is denied 403. Admission is bounded
/// by [`MAX_CONCURRENT_RPC`] (503 when saturated), and provider failures
/// travel through [`to_http`] unchanged.
async fn invoke_rpc(
    State(state): State<RpcState>,
    headers: HeaderMap,
    Json(request): Json<RpcRequest>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    if chaos_requested(&headers) {
        return Err(conflict());
    }
    if !state.auth.is_session_mode() && !state.allow_dev_mode {
        return Err((
            StatusCode::UNAUTHORIZED,
            "RPC dispatch requires signed sessions; call secure_auth/with_auth_service, or opt in explicitly with AdminAxumRouter::allow_rpc_in_development()".to_string(),
        ));
    }
    // One authenticated snapshot per request: resolving the role and the
    // subject from separate lookups could straddle a token expiry and hand
    // the provider a valid role with `subject: None` — a shape reserved
    // for development-header mode. Session mode's `role()` is exactly
    // `user().map(role)`, so deriving both from one `user()` result loses
    // nothing; a failed session still 401s through the `role()` fallback.
    let (role, subject) = match state.auth.user(&headers) {
        Some(user) => (user.role, Some(user.id)),
        None => {
            let Some(role) = state.auth.role(&headers) else {
                return Err(unauthorized());
            };
            (role, None)
        }
    };
    if !role.can_create() {
        return Err(deny(role, "invoke rpc actions"));
    }
    let permit = state.semaphore.clone().try_acquire_owned().map_err(|_| {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            format!("too many concurrent RPC actions (max {MAX_CONCURRENT_RPC})"),
        )
    })?;

    let caller = RpcCaller { role, subject };
    let payload = request.payload.unwrap_or(serde_json::Value::Null);
    dispatch_rpc(
        state.provider.clone(),
        request.action,
        payload,
        caller,
        permit,
    )?
    .await
    .map(Json)
    .map_err(to_http)
}

/// Builds the per-resource router with every CRUD and batch endpoint, backed by
/// a static [`StorageBackend`].
///
/// For a runtime-swappable [`SwitchableBackend`], use
/// [`create_switchable_admin_router`] (or [`AdminAxumRouter::register_resource`])
/// instead so `x-admin-backend-generation` tracks [`SwitchableBackend::swap`]
/// under the backend read guard rather than holding a fixed token.
pub fn create_admin_router<T>(backend: Arc<dyn StorageBackend<T>>, auth: auth::AuthGuard) -> Router
where
    T: AdminResource + Serialize + DeserializeOwned,
{
    assert_ne!(
        T::RESOURCE_NAME,
        "_rpc",
        "`_rpc` is reserved for custom-action dispatch (POST /api/_rpc); \
         rename the resource before registering it"
    );
    router_with_state(ResourceState {
        backend,
        auth: Arc::new(auth),
        switchable: None,
        static_generation: Arc::from(switch::next_generation_token()),
        profile_revision: None,
        update_lock: Arc::new(tokio::sync::Mutex::new(())),
    })
}

/// Like [`create_admin_router`], but retains the [`SwitchableBackend`] handle
/// so reads and guarded mutations hold its read lock and validate against the
/// live `x-admin-backend-generation` token across runtime swaps.
pub fn create_switchable_admin_router<T>(
    backend: Arc<switch::SwitchableBackend<T>>,
    auth: auth::AuthGuard,
) -> Router
where
    T: AdminResource + Serialize + DeserializeOwned,
{
    assert_ne!(
        T::RESOURCE_NAME,
        "_rpc",
        "`_rpc` is reserved for custom-action dispatch (POST /api/_rpc); \
         rename the resource before registering it"
    );
    router_with_state(ResourceState::from_switchable(backend, auth))
}

fn router_with_state<T>(state: ResourceState<T>) -> Router
where
    T: AdminResource + Serialize + DeserializeOwned,
{
    Router::new()
        .route("/", get(list_records::<T>).post(create_record::<T>))
        .route("/many", get(get_many_records::<T>))
        // Two-segment path keeps `GET/PUT/DELETE /{resource}/aggregate`
        // free for records whose `RecordId::String` is literally `"aggregate"`.
        .route("/_meta/aggregate", get(aggregate_records::<T>))
        .route("/batch-update", post(batch_update_records::<T>))
        .route("/batch-delete", post(batch_delete_records::<T>))
        .route("/batch-restore", post(batch_restore_records::<T>))
        .route("/batch-purge", post(batch_purge_records::<T>))
        .route(
            "/:id",
            get(get_record::<T>)
                .put(update_record::<T>)
                .delete(delete_record::<T>),
        )
        .route("/:id/restore", post(restore_record::<T>))
        .route("/:id/purge", axum::routing::delete(purge_record::<T>))
        .with_state(state)
}

#[derive(Clone, Debug, Deserialize)]
pub struct ManyQuery {
    pub ids: String,
}

/// Enforces [`MAX_SORT_CHAIN`] on a parsed list query.
fn bound_sort_chain(query: &RestListQuery) -> Result<(), String> {
    if query.sorts.len() > MAX_SORT_CHAIN {
        return Err(format!(
            "sort chain exceeds the maximum of {MAX_SORT_CHAIN} keys"
        ));
    }
    Ok(())
}

fn soft_delete_not_supported<T: AdminResource>() -> (StatusCode, String) {
    (
        StatusCode::NOT_IMPLEMENTED,
        format!(
            "resource '{}' does not enable soft delete",
            T::RESOURCE_NAME
        ),
    )
}

/// Emits a live SSE delta for a record while never broadcasting the payload of
/// a soft-deleted row to unauthenticated/non-admin SSE subscribers.
fn emit_row_delta<T: AdminResource + Serialize>(kind: DeltaKind, record: &T) {
    let id = Some(record.record_id().to_string());
    if T::supports_soft_delete() && is_soft_deleted(record) {
        live_hub().emit(EntityDelta {
            resource: T::RESOURCE_NAME.to_string(),
            kind: DeltaKind::Deleted,
            id,
            payload: None,
        });
    } else {
        live_hub().emit(EntityDelta {
            resource: T::RESOURCE_NAME.to_string(),
            kind,
            id,
            payload: serde_json::to_value(record).ok(),
        });
    }
}

async fn list_records<T>(
    State(state): State<ResourceState<T>>,
    headers: HeaderMap,
    // Ordered pairs, not a map: repeated `sort=` keys must keep their
    // position to reconstruct the multi-sort chain (a HashMap would both
    // collapse duplicates and scramble priority).
    Query(params): Query<Vec<(String, String)>>,
) -> Result<(HeaderMap, Json<GetListResult<T>>), (StatusCode, String)>
where
    T: AdminResource + Serialize + DeserializeOwned,
{
    let role = state.ensure_read(&headers)?;
    let query = list_query_from_pairs(params);
    bound_sort_chain(&query).map_err(|message| (StatusCode::BAD_REQUEST, message))?;
    if query.trash != TrashFilter::ActiveOnly && !role.as_ref().is_some_and(Role::can_delete) {
        return Err(deny(
            role.unwrap_or(Role::Viewer),
            "view soft-deleted records",
        ));
    }
    let backend = state.acquire_backend().await;
    let gen_headers = backend.headers();
    let result = backend.list(&query).await.map_err(to_http)?;
    Ok((gen_headers, Json(result)))
}

async fn aggregate_records<T>(
    State(state): State<ResourceState<T>>,
    headers: HeaderMap,
    Query(params): Query<Vec<(String, String)>>,
) -> Result<(HeaderMap, Json<AggregateResult>), (StatusCode, String)>
where
    T: AdminResource + Serialize + DeserializeOwned,
{
    let role = state.ensure_read(&headers)?;
    let query = AggregateQuery::from_query_pairs(&params)
        .map_err(|message| (StatusCode::BAD_REQUEST, message))?;
    validate_aggregate_query::<T>(&query).map_err(|message| (StatusCode::BAD_REQUEST, message))?;

    let effective_role = role.unwrap_or(Role::Viewer);
    for field in [
        query.group_by.as_deref(),
        query.date_field.as_deref(),
        query.sum_field.as_deref(),
    ]
    .into_iter()
    .flatten()
    .map(str::trim)
    .filter(|field| !field.is_empty())
    {
        if matches!(
            <T as EnterprisePolicy<T>>::field_permission(&effective_role, field),
            FieldPermission::Masked | FieldPermission::Hidden
        ) {
            return Err(deny(
                effective_role,
                &format!("aggregate restricted field '{field}'"),
            ));
        }
    }

    let backend = state.acquire_backend().await;
    let gen_headers = backend.headers();
    let result = backend.aggregate(&query).await.map_err(to_http)?;
    Ok((gen_headers, Json(result)))
}

async fn get_many_records<T>(
    State(state): State<ResourceState<T>>,
    headers: HeaderMap,
    Query(query): Query<ManyQuery>,
) -> Result<(HeaderMap, Json<Vec<T>>), (StatusCode, String)>
where
    T: AdminResource + Serialize + DeserializeOwned,
{
    let role = state.ensure_read(&headers)?;
    let ids: Vec<RecordId> = query
        .ids
        .split(',')
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(parse_record_id)
        .collect();

    let backend = state.acquire_backend().await;
    let gen_headers = backend.headers();
    let mut rows = backend.get_many(&ids).await.map_err(to_http)?;
    if T::supports_soft_delete() && !role.as_ref().is_some_and(Role::can_delete) {
        rows.retain(|row| !is_soft_deleted(row));
    }
    Ok((gen_headers, Json(rows)))
}

async fn get_record<T>(
    State(state): State<ResourceState<T>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<(HeaderMap, Json<T>), (StatusCode, String)>
where
    T: AdminResource + Serialize + DeserializeOwned,
{
    let role = state.ensure_read(&headers)?;
    let id = parse_record_id(&id);
    let backend = state.acquire_backend().await;
    let gen_headers = backend.headers();
    let record = backend.get_one(&id).await.map_err(to_http)?;
    if T::supports_soft_delete()
        && is_soft_deleted(&record)
        && !role.as_ref().is_some_and(Role::can_delete)
    {
        return Err(to_http(DataError::NotFound(id.to_string())));
    }
    Ok((gen_headers, Json(record)))
}

async fn create_record<T>(
    State(state): State<ResourceState<T>>,
    headers: HeaderMap,
    Json(payload): Json<T>,
) -> Result<(StatusCode, Json<T>), (StatusCode, String)>
where
    T: AdminResource + Serialize + DeserializeOwned,
{
    if chaos_requested(&headers) {
        return Err(conflict());
    }
    let Some(role) = state.auth.role(&headers) else {
        return Err(unauthorized());
    };
    if !role.can_create() {
        return Err(deny(role, "create records"));
    }
    if T::supports_soft_delete() && is_soft_deleted(&payload) && !role.can_delete() {
        return Err(deny(role, "create soft-deleted records"));
    }

    let backend = state.acquire_backend().await;
    let created = backend.create(payload).await.map_err(to_http)?;

    emit_row_delta(DeltaKind::Created, &created);
    drop(backend);

    Ok((StatusCode::CREATED, Json(created)))
}

async fn update_record<T>(
    State(state): State<ResourceState<T>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(payload): Json<serde_json::Value>,
) -> Result<Json<T>, (StatusCode, String)>
where
    T: AdminResource + Serialize + DeserializeOwned,
{
    let Some(role) = state.auth.role(&headers) else {
        return Err(unauthorized());
    };
    if !role.can_edit() {
        return Err(deny(role, "update records"));
    }
    if chaos_requested(&headers) {
        return Err(conflict());
    }

    let id = parse_record_id(&id);
    // Hold the per-resource write lock across the read-modify-write below:
    // merging from an unlocked snapshot would let two concurrent partial
    // updates revert each other's fields (both succeed, one edit lost).
    let _update_guard = state.update_lock.lock().await;
    let backend = state.acquire_backend().await;
    // Merge over the stored row before typing the record: a client running
    // an older build omits fields the current schema added (e.g.
    // `customer_id`), and deserializing the body directly would fill them
    // with `#[serde(default)]` — silently zeroing the stored foreign key.
    // Keys the body does carry always win, so current clients are unaffected.
    let (record, existing_snapshot) = match backend.get_one(&id).await {
        Ok(existing) => {
            if T::supports_soft_delete() && !role.can_delete() && is_soft_deleted(&existing) {
                return Err(deny(role, "update soft-deleted records"));
            }
            let record = if payload.is_object() {
                let mut merged = serde_json::to_value(&existing)
                    .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
                let patch = payload.as_object().expect("guarded by payload.is_object()");
                if let Some(merged_object) = merged.as_object_mut() {
                    for (key, value) in patch {
                        merged_object.insert(key.clone(), value.clone());
                    }
                }
                match serde_json::from_value::<T>(merged.clone()) {
                    Ok(record) => record,
                    // The body may name a field the stored row carries under a
                    // `#[serde(alias)]` (or vice versa): both keys survive the
                    // overlay and serde rejects the duplicate logical field.
                    // Drop the stored-side key so the body's value wins — the
                    // same result the old `Json<T>` extractor produced — while
                    // genuinely omitted fields keep their stored values.
                    Err(error) if error.to_string().contains("duplicate field") => {
                        let mut resolved = None;
                        let stored_only: Vec<String> = merged
                            .as_object()
                            .map(|object| {
                                object
                                    .keys()
                                    .filter(|key| !patch.contains_key(*key))
                                    .cloned()
                                    .collect()
                            })
                            .unwrap_or_default();
                        for key in stored_only {
                            let mut candidate = merged.clone();
                            if let Some(object) = candidate.as_object_mut() {
                                object.remove(&key);
                            }
                            if let Ok(record) = serde_json::from_value::<T>(candidate) {
                                resolved = Some(record);
                                break;
                            }
                        }
                        resolved.ok_or((StatusCode::UNPROCESSABLE_ENTITY, error.to_string()))?
                    }
                    Err(error) => {
                        return Err((StatusCode::UNPROCESSABLE_ENTITY, error.to_string()))
                    }
                }
            } else {
                serde_json::from_value::<T>(payload)
                    .map_err(|error| (StatusCode::UNPROCESSABLE_ENTITY, error.to_string()))?
            };
            (record, Some(existing))
        }
        Err(_) => (
            serde_json::from_value::<T>(payload)
                .map_err(|error| (StatusCode::UNPROCESSABLE_ENTITY, error.to_string()))?,
            None,
        ),
    };
    if T::supports_soft_delete() && !role.can_delete() {
        let mutates_deleted_at = match &existing_snapshot {
            Some(existing) => {
                is_soft_deleted(existing) != is_soft_deleted(&record)
                    || existing.field_value("deleted_at") != record.field_value("deleted_at")
            }
            None => is_soft_deleted(&record),
        };
        if mutates_deleted_at {
            return Err(deny(role, "modify soft-delete state"));
        }
    }
    // When updating a row that was either active or absent during the lookup
    // (without marking it deleted), guard the write on the row still being
    // active at the storage layer so a second router instance sharing the same
    // database cannot have its concurrent soft-delete (or direct trashed
    // insert) overwritten by this snapshot.
    let must_remain_active = T::supports_soft_delete()
        && !is_soft_deleted(&record)
        && existing_snapshot
            .as_ref()
            .is_none_or(|existing| !is_soft_deleted(existing));
    let updated = if must_remain_active {
        backend.update_if_active(&id, record).await
    } else {
        backend.update(&id, record).await
    }
    .map_err(to_http)?;

    emit_row_delta(DeltaKind::Updated, &updated);
    drop(backend);

    Ok(Json(updated))
}

async fn delete_record<T>(
    State(state): State<ResourceState<T>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<StatusCode, Response>
where
    T: AdminResource + Serialize + DeserializeOwned,
{
    let Some(role) = state.auth.role(&headers) else {
        return Err(unauthorized().into_response());
    };
    if !role.can_delete() {
        return Err(deny(role, "delete records").into_response());
    }
    if chaos_requested(&headers) {
        return Err(conflict().into_response());
    }

    let id = parse_record_id(&id);
    let _update_guard = state.update_lock.lock().await;
    let backend = state.acquire_backend().await;
    check_backend_generation(&headers, backend.generation())?;
    backend
        .delete(&id)
        .await
        .map_err(|error| to_http(error).into_response())?;

    live_hub().emit(EntityDelta {
        resource: T::RESOURCE_NAME.to_string(),
        kind: DeltaKind::Deleted,
        id: Some(id.to_string()),
        payload: None,
    });
    drop(backend);

    Ok(StatusCode::NO_CONTENT)
}

async fn batch_update_records<T>(
    State(state): State<ResourceState<T>>,
    headers: HeaderMap,
    Json(request): Json<BatchUpdateRequest>,
) -> Result<Json<usize>, (StatusCode, String)>
where
    T: AdminResource + Serialize + DeserializeOwned,
{
    let Some(role) = state.auth.role(&headers) else {
        return Err(unauthorized());
    };
    if !role.can_edit() {
        return Err(deny(role, "perform bulk updates"));
    }
    if chaos_requested(&headers) {
        return Err(conflict());
    }
    if T::supports_soft_delete() && !role.can_delete() && request.field == "deleted_at" {
        return Err(deny(role, "modify soft-delete state"));
    }

    // Whole-row writes share the update lock with partial updates so a
    // bulk write cannot interleave with an in-flight merge and lose it
    // (or be silently reverted by the merged snapshot).
    let _update_guard = state.update_lock.lock().await;
    let backend = state.acquire_backend().await;
    let updated = if T::supports_soft_delete() && !role.can_delete() {
        backend.batch_update_active(&request).await
    } else {
        backend.batch_update(&request).await
    }
    .map_err(to_http)?;

    if updated > 0 {
        if let Ok(rows) = backend.get_many(&request.ids).await {
            for row in rows
                .iter()
                .filter(|row| role.can_delete() || !is_soft_deleted(*row))
                .take(64)
            {
                emit_row_delta(DeltaKind::Updated, row);
            }
        }
    }
    drop(backend);

    Ok(Json(updated))
}

async fn batch_delete_records<T>(
    State(state): State<ResourceState<T>>,
    headers: HeaderMap,
    Json(request): Json<BatchDeleteRequest>,
) -> Result<Json<usize>, Response>
where
    T: AdminResource + Serialize + DeserializeOwned,
{
    let Some(role) = state.auth.role(&headers) else {
        return Err(unauthorized().into_response());
    };
    if !role.can_delete() {
        return Err(deny(role, "perform bulk deletes").into_response());
    }
    if chaos_requested(&headers) {
        return Err(conflict().into_response());
    }

    let _update_guard = state.update_lock.lock().await;
    let backend = state.acquire_backend().await;
    check_backend_generation(&headers, backend.generation())?;
    let removed = backend
        .batch_delete(&request)
        .await
        .map_err(|error| to_http(error).into_response())?;

    let mut seen = std::collections::HashSet::with_capacity(request.ids.len());
    for id in &request.ids {
        if seen.insert(id) {
            live_hub().emit(EntityDelta {
                resource: T::RESOURCE_NAME.to_string(),
                kind: DeltaKind::Deleted,
                id: Some(id.to_string()),
                payload: None,
            });
        }
    }
    drop(backend);

    Ok(Json(removed))
}

async fn restore_record<T>(
    State(state): State<ResourceState<T>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<T>, Response>
where
    T: AdminResource + Serialize + DeserializeOwned,
{
    let Some(role) = state.auth.role(&headers) else {
        return Err(unauthorized().into_response());
    };
    if !role.can_delete() {
        return Err(deny(role, "restore soft-deleted records").into_response());
    }
    if !T::supports_soft_delete() {
        return Err(soft_delete_not_supported::<T>().into_response());
    }
    if chaos_requested(&headers) {
        return Err(conflict().into_response());
    }

    let id = parse_record_id(&id);
    let _update_guard = state.update_lock.lock().await;
    let backend = state.acquire_backend().await;
    check_backend_generation(&headers, backend.generation())?;
    let restored = backend
        .restore(&id)
        .await
        .map_err(|error| to_http(error).into_response())?;

    emit_row_delta(DeltaKind::Updated, &restored);
    drop(backend);

    Ok(Json(restored))
}

async fn batch_restore_records<T>(
    State(state): State<ResourceState<T>>,
    headers: HeaderMap,
    Json(request): Json<BatchDeleteRequest>,
) -> Result<Json<usize>, Response>
where
    T: AdminResource + Serialize + DeserializeOwned,
{
    let Some(role) = state.auth.role(&headers) else {
        return Err(unauthorized().into_response());
    };
    if !role.can_delete() {
        return Err(deny(role, "restore soft-deleted records").into_response());
    }
    if !T::supports_soft_delete() {
        return Err(soft_delete_not_supported::<T>().into_response());
    }
    if chaos_requested(&headers) {
        return Err(conflict().into_response());
    }

    let _update_guard = state.update_lock.lock().await;
    let backend = state.acquire_backend().await;
    check_backend_generation(&headers, backend.generation())?;
    if request.ids.is_empty() {
        return Ok(Json(0));
    }
    let restored = backend
        .restore_many(&request.ids)
        .await
        .map_err(|error| to_http(error).into_response())?;

    let count = restored.len();

    for row in restored.iter().take(64) {
        emit_row_delta(DeltaKind::Updated, row);
    }
    drop(backend);

    Ok(Json(count))
}

async fn purge_record<T>(
    State(state): State<ResourceState<T>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<StatusCode, Response>
where
    T: AdminResource + Serialize + DeserializeOwned,
{
    let Some(role) = state.auth.role(&headers) else {
        return Err(unauthorized().into_response());
    };
    if !role.can_delete() {
        return Err(deny(role, "permanently purge records").into_response());
    }
    if !T::supports_soft_delete() {
        return Err(soft_delete_not_supported::<T>().into_response());
    }
    if chaos_requested(&headers) {
        return Err(conflict().into_response());
    }

    let id = parse_record_id(&id);
    let _update_guard = state.update_lock.lock().await;
    let backend = state.acquire_backend().await;
    check_backend_generation(&headers, backend.generation())?;
    backend
        .purge(&id)
        .await
        .map_err(|error| to_http(error).into_response())?;

    live_hub().emit(EntityDelta {
        resource: T::RESOURCE_NAME.to_string(),
        kind: DeltaKind::Deleted,
        id: Some(id.to_string()),
        payload: None,
    });
    drop(backend);

    Ok(StatusCode::NO_CONTENT)
}

async fn batch_purge_records<T>(
    State(state): State<ResourceState<T>>,
    headers: HeaderMap,
    Json(request): Json<BatchDeleteRequest>,
) -> Result<Json<usize>, Response>
where
    T: AdminResource + Serialize + DeserializeOwned,
{
    let Some(role) = state.auth.role(&headers) else {
        return Err(unauthorized().into_response());
    };
    if !role.can_delete() {
        return Err(deny(role, "permanently purge records").into_response());
    }
    if !T::supports_soft_delete() {
        return Err(soft_delete_not_supported::<T>().into_response());
    }
    if chaos_requested(&headers) {
        return Err(conflict().into_response());
    }

    let _update_guard = state.update_lock.lock().await;
    let backend = state.acquire_backend().await;
    check_backend_generation(&headers, backend.generation())?;
    if request.ids.is_empty() {
        return Ok(Json(0));
    }
    let purged = backend
        .purge_many(&request.ids)
        .await
        .map_err(|error| to_http(error).into_response())?;
    let count = purged.len();

    for id in &purged {
        live_hub().emit(EntityDelta {
            resource: T::RESOURCE_NAME.to_string(),
            kind: DeltaKind::Deleted,
            id: Some(id.to_string()),
            payload: None,
        });
    }
    drop(backend);

    Ok(Json(count))
}

/// SSE endpoint streaming every delta to connected browsers.
pub async fn live_event_stream() -> Sse<impl futures::Stream<Item = Result<Event, Infallible>>> {
    let mut receiver = live_hub().subscribe();

    let stream = async_stream::stream! {
        loop {
            match receiver.recv().await {
                Ok(delta) => {
                    if let Ok(json) = serde_json::to_string(&delta) {
                        yield Ok(Event::default().event("delta").data(json));
                    }
                }
                Err(broadcast::error::RecvError::Lagged(skipped)) => {
                    yield Ok(Event::default()
                        .event("delta")
                        .data(format!("{{\"type\":\"Lagged\",\"skipped\":{skipped}}}")));
                }
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    };

    Sse::new(stream).keep_alive(KeepAlive::new().interval(std::time::Duration::from_secs(15)))
}

#[derive(Clone)]
struct LiveStreamState {
    auth: auth::AuthGuard,
    router_events: broadcast::Sender<RouterEvent>,
}

async fn live_event_stream_guarded(
    State(state): State<LiveStreamState>,
    headers: HeaderMap,
) -> Response {
    if state.auth.is_session_mode() && state.auth.role(&headers).is_none() {
        return unauthorized().into_response();
    }
    let mut receiver = live_hub().subscribe();
    let mut router_rx = state.router_events.subscribe();

    let stream = async_stream::stream! {
        loop {
            tokio::select! {
                msg = receiver.recv() => match msg {
                    Ok(delta) => {
                        if let Ok(json) = serde_json::to_string(&delta) {
                            yield Ok::<Event, Infallible>(Event::default().event("delta").data(json));
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(skipped)) => {
                        yield Ok(Event::default()
                            .event("delta")
                            .data(format!("{{\"type\":\"Lagged\",\"skipped\":{skipped}}}")));
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                },
                event = router_rx.recv() => match event {
                    Ok(RouterEvent::ProfileActivated) | Err(broadcast::error::RecvError::Lagged(_)) => {
                        yield Ok(Event::default()
                            .event("delta")
                            .data("{\"type\":\"Lagged\",\"skipped\":0}"));
                    }
                    Ok(RouterEvent::ResourceReset(resource)) => {
                        let delta = EntityDelta {
                            resource,
                            kind: DeltaKind::Updated,
                            id: None,
                            payload: None,
                        };
                        if let Ok(json) = serde_json::to_string(&delta) {
                            yield Ok(Event::default().event("delta").data(json));
                        }
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                },
            }
        }
    };

    Sse::new(stream)
        .keep_alive(KeepAlive::new().interval(std::time::Duration::from_secs(15)))
        .into_response()
}

/// Builder that mounts one router per resource and owns the connection
/// registry used to switch storage drivers at runtime.
pub struct AdminAxumRouter {
    router: Router,
    live_stream: bool,
    registry: ConnectionRegistry,
    switches: Vec<Arc<dyn switch::ErasedSwitch>>,
    profile_revision: Arc<tokio::sync::RwLock<String>>,
    router_events: broadcast::Sender<RouterEvent>,
    auth: auth::AuthGuard,
    auth_service: Option<AuthService>,
    cors: Option<CorsLayer>,
    /// Provider serving the global `POST /api/_rpc` custom-action endpoint
    /// (see [`Self::with_rpc_provider`]).
    rpc_provider: Option<SharedProvider>,
    /// Explicit opt-in for dispatching RPC in development-header mode
    /// (see [`Self::allow_rpc_in_development`]).
    rpc_allow_dev: bool,
}

impl Default for AdminAxumRouter {
    fn default() -> Self {
        Self::new()
    }
}

impl AdminAxumRouter {
    pub fn new() -> Self {
        // Default: development header. Call `secure_auth`/`with_auth_service` to
        // require signed session cookies instead.
        Self {
            router: Router::new(),
            live_stream: false,
            registry: ConnectionRegistry::new_with_defaults(),
            switches: Vec::new(),
            profile_revision: Arc::new(tokio::sync::RwLock::new(switch::next_generation_token())),
            router_events: broadcast::channel(64).0,
            auth: auth::AuthGuard::development(),
            auth_service: None,
            cors: None,
            rpc_provider: None,
            rpc_allow_dev: false,
        }
    }

    /// Overrides the CORS layer applied by [`Self::into_router`].
    ///
    /// By default, session mode keeps responses same-origin (`CorsLayer::new()`)
    /// so browsers never send session cookies across untrusted origins, while
    /// development mode uses `CorsLayer::very_permissive()` so a separate local
    /// frontend port can call the API with credentials.
    pub fn with_cors(mut self, cors: CorsLayer) -> Self {
        self.cors = Some(cors);
        self
    }

    /// Requires signed session cookies for every request. The `/api/_admin/auth`
    /// routes are mounted so the client can bootstrap, log in and log out.
    ///
    /// # Panics
    ///
    /// Panics if `secret` is shorter than `admin_auth::MIN_SECRET_LEN` (32 bytes)
    /// so a misconfigured deployment fails closed instead of falling back to
    /// `AuthMode::DevelopmentHeader`.
    pub fn secure_auth(mut self, secret: impl AsRef<[u8]>) -> Self {
        let signer = SessionSigner::new(secret, admin_auth::DEFAULT_TTL_SECS)
            .unwrap_or_else(|error| panic!("invalid session secret for secure_auth: {error}"));
        let service = AuthService::new(Arc::new(admin_auth::UserStore::new()), signer);
        self.auth.switch_to_session(service.clone());
        self.auth_service = Some(service);
        self
    }

    /// Like [`Self::secure_auth`] but generates a random per-process secret.
    /// Sessions do not survive a restart; fine for a single-node demo.
    pub fn secure_auth_ephemeral(self) -> Self {
        let secret = SessionSigner::random_secret();
        self.secure_auth(secret)
    }

    /// Uses an existing [`AuthService`] (e.g. one backed by a shared user store).
    pub fn with_auth_service(mut self, service: AuthService) -> Self {
        self.auth.switch_to_session(service.clone());
        self.auth_service = Some(service);
        self
    }

    pub fn auth_mode(&self) -> AuthMode {
        self.auth.mode()
    }

    /// Mounts `/api/{RESOURCE_NAME}` for `T` over the in-memory store.
    ///
    /// The name `_rpc` is reserved: `POST /api/_rpc` is the custom-action
    /// endpoint, and allowing a resource there would make a client's RPC
    /// envelope land in the collection-create route instead.
    pub fn register_resource<T>(mut self, seed: Vec<T>) -> Self
    where
        T: AdminResource + Serialize + DeserializeOwned,
    {
        assert_ne!(
            T::RESOURCE_NAME,
            "_rpc",
            "`_rpc` is reserved for custom-action dispatch (POST /api/_rpc); \
             rename the resource before registering it"
        );
        let path = format!("/api/{}", T::RESOURCE_NAME);
        let switchable = Arc::new(switch::SwitchableBackend::<T>::new(Arc::new(
            InMemoryBackend::new(seed.clone()),
        )));
        let state = ResourceState::from_switchable_with_profile(
            switchable.clone(),
            self.auth.clone(),
            Some(self.profile_revision.clone()),
        );

        self.switches
            .push(Arc::new(switch::SwitchTarget::<T>::new(switchable, seed)));
        self.router = self.router.nest(&path, router_with_state::<T>(state));
        self
    }

    /// Enables `GET /api/events/live-stream`.
    pub fn with_live_stream(mut self) -> Self {
        self.live_stream = true;
        self
    }

    /// Serves `POST /api/_rpc` custom actions from `provider`
    /// (`DataProvider::invoke_rpc_raw`).
    ///
    /// Action names are provider-defined and not necessarily resource-scoped
    /// (e.g. `orders.refund`, `search.reindex`), so the endpoint is global.
    /// The route is mounted only when this is called: without a provider the
    /// `_rpc` path stays unclaimed, leaving route ownership untouched — a
    /// registered resource named `rpc` (whose create route owns
    /// `POST /api/rpc`) can never collide with it, and a resource literally
    /// named `_rpc` is rejected at registration, so the two namespaces are
    /// disjoint by construction.
    ///
    /// Dispatch requires signed sessions by default;
    /// development-header mode additionally needs
    /// [`Self::allow_rpc_in_development`].
    pub fn with_rpc_provider(mut self, provider: SharedProvider) -> Self {
        self.rpc_provider = Some(provider);
        self
    }

    /// Explicitly allows `POST /api/_rpc` dispatch in development-header
    /// mode, where roles come from a client-supplied `x-admin-role` header
    /// (defaulting to Admin when it is absent).
    ///
    /// This is a demo/test affordance: it grants unauthenticated callers
    /// whatever the registered provider's actions can do. Production
    /// routers should use signed sessions and leave this unset.
    pub fn allow_rpc_in_development(mut self) -> Self {
        self.rpc_allow_dev = true;
        self
    }

    /// Access the connection registry before mounting (e.g. to pre-register a
    /// profile supplied by the host application).
    pub fn connection_registry(&self) -> ConnectionRegistry {
        self.registry.clone()
    }

    pub fn into_router(self) -> Router {
        let mut router = self.router;

        if self.live_stream {
            let live_router = Router::new()
                .route("/api/events/live-stream", get(live_event_stream_guarded))
                .with_state(LiveStreamState {
                    auth: self.auth.clone(),
                    router_events: self.router_events.clone(),
                });
            router = router.merge(live_router);
        }

        // Custom actions live in the `_rpc` namespace — disjoint from
        // resource routes (a resource can legitimately be named `rpc`, and
        // `/api/rpc` is its create route; a resource named `_rpc` is
        // rejected by the registration assertions) — and are mounted only
        // when a provider is registered, so disabling RPC leaves route
        // ownership exactly as it was.
        let rpc_provider = self.rpc_provider;
        if let Some(provider) = rpc_provider {
            let rpc_router = Router::new()
                .route("/api/_rpc", post(invoke_rpc))
                .with_state(RpcState {
                    auth: self.auth.clone(),
                    provider,
                    allow_dev_mode: self.rpc_allow_dev,
                    semaphore: Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT_RPC)),
                });
            router = router.merge(rpc_router);
        }

        let switches = Arc::new(self.switches);
        let switch_lock = Arc::new(Mutex::new(()));
        let session_mode = self.auth.is_session_mode();

        router = router.merge(connections::connections_router(
            connections::ConnectionsState {
                auth: self.auth.clone(),
                registry: self.registry.clone(),
                switches: switches.clone(),
                switch_lock: switch_lock.clone(),
                profile_revision: self.profile_revision.clone(),
                router_events: self.router_events.clone(),
            },
        ));

        router = router.merge(setup::setup_router(setup::SetupState {
            auth: self.auth,
            service: self.auth_service.clone(),
            registry: self.registry,
            switches,
            switch_lock,
            profile_revision: self.profile_revision,
            router_events: self.router_events,
        }));

        if let Some(service) = self.auth_service {
            router = router.merge(auth::auth_router(auth::AuthState { service }));
        }

        let cors = self.cors.unwrap_or_else(|| {
            if session_mode {
                CorsLayer::new()
            } else {
                CorsLayer::very_permissive().expose_headers([
                    axum::http::HeaderName::from_static(BACKEND_GENERATION_HEADER),
                    axum::http::HeaderName::from_static(PROFILE_GENERATION_HEADER),
                ])
            }
        });

        router
            .route(
                "/api/health",
                get(|| async { Json(serde_json::json!({ "status": "ok" })) }),
            )
            .layer(cors)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use admin_core::config::{ConnectionStatus, DatabaseDriver};
    use admin_core::{ColumnDef, RestListQuery};
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use std::time::Duration;
    use tokio::sync::oneshot;
    use tokio::time::timeout;
    use tower::ServiceExt;

    #[test]
    fn bounds_pathological_sort_chains() {
        let sorts = (0..80)
            .map(|index| admin_core::Sort {
                field: format!("field_{index}"),
                order: admin_core::SortOrder::Asc,
            })
            .collect();
        let query = RestListQuery {
            sorts,
            ..Default::default()
        };
        let error = bound_sort_chain(&query).expect_err("over-limit chain must be rejected");
        assert!(error.contains(&MAX_SORT_CHAIN.to_string()), "{error}");

        let within = RestListQuery {
            sorts: query.sorts.into_iter().take(MAX_SORT_CHAIN).collect(),
            ..Default::default()
        };
        assert!(bound_sort_chain(&within).is_ok());
    }

    #[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
    struct Widget {
        id: u64,
        #[serde(alias = "display_name")]
        name: String,
        status: String,
    }

    impl AdminResource for Widget {
        const RESOURCE_NAME: &'static str = "widgets";
        const RESOURCE_LABEL: &'static str = "Widgets";
        const RESOURCE_ICON: &'static str = "▤";

        fn record_id(&self) -> admin_core::RecordId {
            admin_core::RecordId::Number(self.id)
        }

        fn columns() -> Vec<ColumnDef> {
            vec![
                ColumnDef {
                    key: "id",
                    label: "ID",
                    sortable: true,
                    searchable: false,
                    is_badge: false,
                    readonly: true,
                },
                ColumnDef {
                    key: "name",
                    label: "Name",
                    sortable: true,
                    searchable: true,
                    is_badge: false,
                    readonly: false,
                },
                ColumnDef {
                    key: "status",
                    label: "Status",
                    sortable: true,
                    searchable: false,
                    is_badge: true,
                    readonly: false,
                },
            ]
        }

        fn field_value(&self, key: &str) -> String {
            match key {
                "id" => self.id.to_string(),
                "name" => self.name.clone(),
                "status" => self.status.clone(),
                _ => String::new(),
            }
        }

        fn set_field_value(&mut self, key: &str, value: &str) -> bool {
            match key {
                "name" => {
                    self.name = value.to_string();
                    true
                }
                "status" => {
                    self.status = value.to_string();
                    true
                }
                _ => false,
            }
        }
    }

    fn app() -> Router {
        AdminAxumRouter::new()
            .register_resource(vec![
                Widget {
                    id: 1,
                    name: "Alpha".into(),
                    status: "Active".into(),
                },
                Widget {
                    id: 2,
                    name: "Beta".into(),
                    status: "Pending".into(),
                },
            ])
            .into_router()
    }

    async fn body_json(response: axum::response::Response) -> serde_json::Value {
        let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
            .await
            .unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    #[tokio::test]
    async fn lists_and_searches() {
        let response = app()
            .oneshot(
                Request::builder()
                    .uri("/api/widgets?search=alpha")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let json = body_json(response).await;
        assert_eq!(json["total"], 1);
        assert_eq!(json["data"][0]["name"], "Alpha");
    }

    #[tokio::test]
    async fn sorts_numerically() {
        let response = app()
            .oneshot(
                Request::builder()
                    .uri("/api/widgets?sort_field=id&sort_order=Desc")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        let json = body_json(response).await;
        assert_eq!(json["data"][0]["id"], 2);
    }

    /// Minimal RPC provider: echoes its payload, maps `boom` to a
    /// `DataError::NotFound`, and rejects anything else.
    /// Background-task channel used by the `spawn-bg` action: the test
    /// asserts the value arrives AFTER the RPC response already returned.
    static BG_TX: OnceLock<tokio::sync::mpsc::UnboundedSender<u64>> = OnceLock::new();

    struct EchoRpc {
        /// When set, the `slow` action parks on this watch channel until
        /// the test opens it (used to hold admission permits).
        gate: Option<Arc<tokio::sync::watch::Sender<bool>>>,
        /// When set, the `slow` action increments it before parking so a
        /// test can observe that the executor dequeued the job.
        started: Option<Arc<std::sync::atomic::AtomicUsize>>,
    }

    #[async_trait::async_trait(?Send)]
    impl DataProvider for EchoRpc {
        async fn get_list_raw(
            &self,
            _resource: &str,
            _params: admin_core::GetListParams,
        ) -> Result<GetListResult<serde_json::Value>, DataError> {
            Err(DataError::Custom("rpc-only provider".into()))
        }

        async fn get_one_raw(
            &self,
            _resource: &str,
            _id: &RecordId,
        ) -> Result<serde_json::Value, DataError> {
            Err(DataError::Custom("rpc-only provider".into()))
        }

        async fn create_raw(
            &self,
            _resource: &str,
            _payload: serde_json::Value,
        ) -> Result<serde_json::Value, DataError> {
            Err(DataError::Custom("rpc-only provider".into()))
        }

        async fn update_raw(
            &self,
            _resource: &str,
            _id: &RecordId,
            _payload: serde_json::Value,
        ) -> Result<serde_json::Value, DataError> {
            Err(DataError::Custom("rpc-only provider".into()))
        }

        async fn delete(&self, _resource: &str, _id: &RecordId) -> Result<(), DataError> {
            Err(DataError::Custom("rpc-only provider".into()))
        }

        async fn invoke_rpc_raw(
            &self,
            action: &str,
            payload: serde_json::Value,
        ) -> Result<serde_json::Value, DataError> {
            match action {
                "echo" => Ok(payload),
                "boom" => Err(DataError::NotFound("widget".into())),
                "slow" => {
                    if let Some(started) = &self.started {
                        started.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    }
                    if let Some(gate) = &self.gate {
                        let mut rx = gate.subscribe();
                        if !*rx.borrow() {
                            let _ = rx.changed().await;
                        }
                    }
                    Ok(payload)
                }
                "spawn-bg" => {
                    if let Some(tx) = BG_TX.get() {
                        let tx = tx.clone();
                        // Runs on the persistent executor runtime, so it
                        // must outlive this call returning `accepted`.
                        tokio::spawn(async move {
                            let _ = tx.send(7);
                        });
                    }
                    Ok(serde_json::json!("accepted"))
                }
                _ => Err(DataError::Custom(format!("unknown action '{action}'"))),
            }
        }

        async fn invoke_rpc_as(
            &self,
            action: &str,
            payload: serde_json::Value,
            caller: RpcCaller,
        ) -> Result<serde_json::Value, DataError> {
            if action == "whoami" {
                return Ok(serde_json::json!({
                    "role": caller.role.as_str(),
                    "subject": caller.subject,
                }));
            }
            self.invoke_rpc_raw(action, payload).await
        }
    }

    fn app_with_rpc() -> Router {
        AdminAxumRouter::new()
            .with_rpc_provider(Arc::new(EchoRpc {
                gate: None,
                started: None,
            }))
            .allow_rpc_in_development()
            .register_resource(vec![Widget {
                id: 1,
                name: "Alpha".into(),
                status: "Active".into(),
            }])
            .into_router()
    }

    async fn post_rpc(app: Router, body: &str) -> axum::response::Response {
        app.oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/_rpc")
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn rpc_dispatches_and_round_trips_the_payload() {
        let response = post_rpc(
            app_with_rpc(),
            r#"{"action":"echo","payload":{"id":7,"note":"refund"}}"#,
        )
        .await;

        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            body_json(response).await,
            serde_json::json!({ "id": 7, "note": "refund" })
        );
    }

    #[tokio::test]
    async fn rpc_route_is_absent_without_a_provider() {
        let response = post_rpc(app(), r#"{"action":"echo","payload":null}"#).await;
        // The `_rpc` route mounts only with a provider, so disabling RPC
        // leaves route ownership untouched — a resource literally named
        // `rpc` keeps owning `POST /api/rpc`.
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn rpc_in_development_mode_requires_explicit_opt_in() {
        // Provider registered, but no `allow_rpc_in_development`: the route
        // exists and must refuse to dispatch in development-header mode.
        let app = AdminAxumRouter::new()
            .with_rpc_provider(Arc::new(EchoRpc {
                gate: None,
                started: None,
            }))
            .register_resource(vec![Widget {
                id: 1,
                name: "Alpha".into(),
                status: "Active".into(),
            }])
            .into_router();
        let response = post_rpc(app, r#"{"action":"echo","payload":null}"#).await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn rpc_requires_a_write_capable_role() {
        let response = app_with_rpc()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/_rpc")
                    .header("content-type", "application/json")
                    .header("x-admin-role", "Viewer")
                    .body(Body::from(r#"{"action":"echo","payload":null}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        let text = axum::body::to_bytes(response.into_body(), 1024 * 1024)
            .await
            .unwrap();
        assert!(
            String::from_utf8_lossy(&text).contains("rpc"),
            "deny message names the capability"
        );
    }

    #[tokio::test]
    async fn rpc_propagates_provider_errors() {
        let response = post_rpc(app_with_rpc(), r#"{"action":"boom","payload":null}"#).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn rpc_rejects_a_malformed_envelope() {
        let response = post_rpc(app_with_rpc(), r#"{"payload":{}}"#).await;
        // axum's `Json` extractor rejects a missing `action` with 422.
        assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    }

    #[tokio::test]
    async fn rpc_background_tasks_outlive_the_call() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let _ = BG_TX.set(tx);

        let response = post_rpc(app_with_rpc(), r#"{"action":"spawn-bg","payload":null}"#).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(body_json(response).await, serde_json::json!("accepted"));

        // The response already returned; the spawned job must still finish
        // on the persistent executor runtime instead of being cancelled by
        // a dropped per-call runtime.
        let got = timeout(Duration::from_secs(2), rx.recv())
            .await
            .expect("background task survived the call")
            .expect("background task sent its value");
        assert_eq!(got, 7);
    }

    #[tokio::test]
    async fn rpc_passes_verified_identity_to_the_provider() {
        let response = app_with_rpc()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/_rpc")
                    .header("content-type", "application/json")
                    .header("x-admin-role", "Editor")
                    .body(Body::from(r#"{"action":"whoami","payload":null}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        // Development-header mode carries no session subject.
        assert_eq!(
            body_json(response).await,
            serde_json::json!({ "role": "Editor", "subject": null })
        );
    }

    #[tokio::test]
    async fn rpc_admission_holds_permits_while_actions_run() {
        let (gate_tx, gate_rx) = tokio::sync::watch::channel(false);
        let _gate_rx = gate_rx;
        let gate = Arc::new(gate_tx);
        let started = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let app = AdminAxumRouter::new()
            .with_rpc_provider(Arc::new(EchoRpc {
                gate: Some(gate.clone()),
                started: Some(started.clone()),
            }))
            .allow_rpc_in_development()
            .register_resource(vec![Widget {
                id: 1,
                name: "Alpha".into(),
                status: "Active".into(),
            }])
            .into_router();

        let mut tasks = Vec::new();
        for _ in 0..MAX_CONCURRENT_RPC {
            let app = app.clone();
            tasks.push(tokio::spawn(async move {
                post_rpc(app, r#"{"action":"slow","payload":{}}"#)
                    .await
                    .status()
            }));
        }

        // Wait until the executor has DEQUEUED all four jobs (they are now
        // running and — with the permit moved into the spawned future —
        // still holding their admission permits).
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while started.load(std::sync::atomic::Ordering::SeqCst) < MAX_CONCURRENT_RPC {
            assert!(
                std::time::Instant::now() < deadline,
                "executor never dequeued the four jobs"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        // A fifth request must be rejected while the four still run.
        let fifth = post_rpc(app.clone(), r#"{"action":"slow","payload":{}}"#).await;
        assert_eq!(fifth.status(), StatusCode::SERVICE_UNAVAILABLE);

        gate.send(true).unwrap();
        for task in tasks {
            assert_eq!(task.await.unwrap(), StatusCode::OK);
        }
    }

    #[tokio::test]
    async fn rpc_admission_is_bounded() {
        let (gate_tx, gate_rx) = tokio::sync::watch::channel(false);
        // Keep a receiver alive so `send` always succeeds.
        let _gate_rx = gate_rx;
        let gate = Arc::new(gate_tx);
        let app = AdminAxumRouter::new()
            .with_rpc_provider(Arc::new(EchoRpc {
                gate: Some(gate.clone()),
                started: None,
            }))
            .allow_rpc_in_development()
            .register_resource(vec![Widget {
                id: 1,
                name: "Alpha".into(),
                status: "Active".into(),
            }])
            .into_router();

        let mut tasks = Vec::new();
        for _ in 0..MAX_CONCURRENT_RPC + 1 {
            let app = app.clone();
            tasks.push(tokio::spawn(async move {
                post_rpc(app, r#"{"action":"slow","payload":{}}"#)
                    .await
                    .status()
            }));
        }
        // Let every request hit the admission gate: MAX_CONCURRENT_RPC park
        // in the provider holding permits, the extra one is rejected.
        tokio::time::sleep(Duration::from_millis(500)).await;
        gate.send(true).unwrap();

        let mut statuses = Vec::new();
        for task in tasks {
            statuses.push(task.await.unwrap());
        }
        let admitted = statuses
            .iter()
            .filter(|status| **status == StatusCode::OK)
            .count();
        let rejected = statuses
            .iter()
            .filter(|status| **status == StatusCode::SERVICE_UNAVAILABLE)
            .count();
        assert_eq!(admitted, MAX_CONCURRENT_RPC, "{statuses:?}");
        assert_eq!(rejected, 1, "{statuses:?}");
    }

    #[tokio::test]
    async fn repeated_sort_pairs_keep_priority_order() {
        // Duplicate `sort` keys must survive extraction (a map would collapse
        // them) and the FIRST pair is the primary key. id:desc → [2, 1];
        // collapsing to the last pair (name:asc) would yield [1, 2].
        let response = app()
            .oneshot(
                Request::builder()
                    .uri("/api/widgets?sort=id:desc&sort=name:asc")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let json = body_json(response).await;
        let ids: Vec<i64> = json["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["id"].as_i64().unwrap())
            .collect();
        assert_eq!(ids, vec![2, 1]);

        // Reversed pair order flips the primary key: name:asc → [1, 2].
        let response = app()
            .oneshot(
                Request::builder()
                    .uri("/api/widgets?sort=name:asc&sort=id:desc")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let json = body_json(response).await;
        let ids: Vec<i64> = json["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["id"].as_i64().unwrap())
            .collect();
        assert_eq!(ids, vec![1, 2]);
    }

    #[tokio::test]
    async fn filters_by_structured_field() {
        let response = app()
            .oneshot(
                Request::builder()
                    .uri("/api/widgets?f_status=Pending&per_page=1")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let json = body_json(response).await;
        assert_eq!(json["total"], 1);
        assert_eq!(json["data"][0]["name"], "Beta");
    }

    #[tokio::test]
    async fn structured_filters_run_before_pagination() {
        // Both widgets have a non-empty name; a master-detail style query
        // (`f_<fk>=…`) must report the true pre-pagination total even though
        // only one row fits the page — never a post-filtered single page.
        let response = app()
            .oneshot(
                Request::builder()
                    .uri("/api/widgets?f_name=__not_empty__&per_page=1")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let json = body_json(response).await;
        assert_eq!(json["total"], 2, "filter must run before pagination");
        assert_eq!(json["data"].as_array().map(Vec::len), Some(1));
    }

    #[tokio::test]
    async fn viewers_cannot_update() {
        let response = app()
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/widgets/1")
                    .header("content-type", "application/json")
                    .header("x-admin-role", "Viewer")
                    .body(Body::from(
                        serde_json::json!({ "id": 1, "name": "Nope", "status": "Active" })
                            .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn update_merges_omitted_fields_over_the_stored_row() {
        // A body that omits a field (older client build, partial writer)
        // must not clobber the stored value with a serde default: only the
        // keys the body carries are overwritten.
        let response = app()
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/widgets/1")
                    .header("content-type", "application/json")
                    .header("x-admin-role", "Admin")
                    .body(Body::from(
                        serde_json::json!({ "id": 1, "name": "Renamed" }).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let json = body_json(response).await;
        assert_eq!(json["name"], "Renamed");
        assert_eq!(
            json["status"], "Active",
            "an omitted field keeps its stored value"
        );
    }

    #[tokio::test]
    async fn update_accepts_serde_aliases_for_stored_fields() {
        // The body names the field through its serde alias while the stored
        // row serializes the canonical key; the overlay must not produce a
        // duplicate logical field. The body's value wins and the omitted
        // status keeps its stored value.
        let response = app()
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/widgets/1")
                    .header("content-type", "application/json")
                    .header("x-admin-role", "Admin")
                    .body(Body::from(
                        serde_json::json!({ "id": 1, "display_name": "Renamed" }).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let json = body_json(response).await;
        assert_eq!(json["name"], "Renamed", "alias value wins");
        assert_eq!(json["status"], "Active", "omitted field kept");
    }

    #[tokio::test]
    async fn partial_updates_compose_without_clobbering() {
        // Two disjoint partial edits in sequence: each body omits the field
        // the other one changed, and both changes must survive. One shared
        // router — `app()` per request would rebuild a freshly seeded store.
        let router = app();
        let first = router
            .clone()
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/widgets/1")
                    .header("content-type", "application/json")
                    .header("x-admin-role", "Admin")
                    .body(Body::from(
                        serde_json::json!({ "id": 1, "name": "Renamed" }).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(first.status(), StatusCode::OK);

        let second = router
            .clone()
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/widgets/1")
                    .header("content-type", "application/json")
                    .header("x-admin-role", "Admin")
                    .body(Body::from(
                        serde_json::json!({ "id": 1, "status": "Pending" }).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(second.status(), StatusCode::OK);
        let json = body_json(second).await;
        assert_eq!(
            json["name"], "Renamed",
            "first edit survives the second PUT"
        );
        assert_eq!(json["status"], "Pending");
    }

    #[tokio::test]
    async fn chaos_header_triggers_500() {
        let response = app()
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/widgets/1")
                    .header("content-type", "application/json")
                    .header("x-admin-role", "Admin")
                    .header("x-simulate-error", "true")
                    .body(Body::from(
                        serde_json::json!({ "id": 1, "name": "Broken", "status": "Active" })
                            .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
    }

    #[tokio::test]
    async fn batch_update_mutates_rows() {
        let response = app()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/widgets/batch-update")
                    .header("content-type", "application/json")
                    .header("x-admin-role", "Editor")
                    .body(Body::from(
                        serde_json::json!({
                            "ids": [1, 2],
                            "field": "status",
                            "value": "Archived"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let json = body_json(response).await;
        assert_eq!(json, 2);
    }

    // --- session-mode authentication ------------------------------------

    fn session_app() -> Router {
        AdminAxumRouter::new()
            .secure_auth("a-32-byte-secret-for-tests-0123456")
            .register_resource(vec![Widget {
                id: 1,
                name: "Alpha".into(),
                status: "Active".into(),
            }])
            .into_router()
    }

    #[tokio::test]
    async fn register_before_secure_auth_still_enforces_session_mode() {
        // Builder order must not matter: a resource registered before
        // `.secure_auth(..)` shares the guard's state, so it enforces the
        // session exactly like the control-plane routes do.
        let app = AdminAxumRouter::new()
            .register_resource(vec![Widget {
                id: 1,
                name: "Alpha".into(),
                status: "Active".into(),
            }])
            .secure_auth("a-32-byte-secret-for-tests-0123456")
            .into_router();

        let anonymous = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/widgets")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);

        let cookie = bootstrap_admin(&app).await;
        let with_cookie = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/widgets")
                    .header("cookie", &cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(with_cookie.status(), StatusCode::OK);

        // The role header cannot smuggle a write past the session.
        let sneaky = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/widgets")
                    .header("content-type", "application/json")
                    .header("x-admin-role", "Admin")
                    .body(Body::from(
                        serde_json::json!({ "id": 9, "name": "Sneaky", "status": "Active" })
                            .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(sneaky.status(), StatusCode::UNAUTHORIZED);
    }

    fn cookie_from(response: &axum::response::Response) -> String {
        response
            .headers()
            .get(axum::http::header::SET_COOKIE)
            .expect("session cookie")
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_string()
    }

    async fn bootstrap_admin(app: &Router) -> String {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/_admin/auth/bootstrap")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "email": "ada@example.com",
                            "name": "Ada",
                            "password": "super-secret-1"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::CREATED);
        cookie_from(&response)
    }

    #[tokio::test]
    async fn session_mode_rejects_anonymous_reads_and_writes() {
        let app = session_app();

        let anonymous = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/widgets")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);

        let cookie = bootstrap_admin(&app).await;

        let authorised = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/widgets")
                    .header("cookie", &cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(authorised.status(), StatusCode::OK);

        let create_without = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/widgets")
                    .header("content-type", "application/json")
                    .header("x-admin-role", "Admin")
                    .body(Body::from(
                        serde_json::json!({ "id": 9, "name": "Sneaky", "status": "Active" })
                            .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            create_without.status(),
            StatusCode::UNAUTHORIZED,
            "the role header must be ignored in session mode"
        );

        let create_with = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/widgets")
                    .header("content-type", "application/json")
                    .header("cookie", &cookie)
                    .body(Body::from(
                        serde_json::json!({ "id": 9, "name": "Legit", "status": "Active" })
                            .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(create_with.status(), StatusCode::CREATED);
    }

    #[tokio::test]
    async fn bootstrap_runs_once_and_login_issues_a_cookie() {
        let app = session_app();
        let _cookie = bootstrap_admin(&app).await;

        let second = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/_admin/auth/bootstrap")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "email": "other@example.com",
                            "name": "Other",
                            "password": "super-secret-2"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(second.status(), StatusCode::CONFLICT);

        let wrong = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/_admin/auth/login")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "email": "ada@example.com",
                            "password": "not-the-password"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(wrong.status(), StatusCode::UNAUTHORIZED);

        let login = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/_admin/auth/login")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "email": "ada@example.com",
                            "password": "super-secret-1"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(login.status(), StatusCode::OK);
        assert!(cookie_from(&login).starts_with("ra_session="));
    }

    #[tokio::test]
    async fn viewer_sessions_cannot_delete() {
        let signer =
            admin_auth::SessionSigner::new("a-32-byte-secret-for-tests-0123456", 3600).unwrap();
        let service = admin_auth::AuthService::new(Arc::new(admin_auth::UserStore::new()), signer);
        service
            .bootstrap("admin@example.com", "Admin", "super-secret-1")
            .unwrap();
        service
            .store()
            .create_user(
                "viewer@example.com",
                "Viewer",
                "super-secret-2",
                Role::Viewer,
            )
            .unwrap();
        let (_viewer, token) = service
            .login("viewer@example.com", "super-secret-2")
            .unwrap();

        let app = AdminAxumRouter::new()
            .with_auth_service(service)
            .register_resource(vec![Widget {
                id: 1,
                name: "Alpha".into(),
                status: "Active".into(),
            }])
            .into_router();

        let delete = app
            .oneshot(
                Request::builder()
                    .method("DELETE")
                    .uri("/api/widgets/1")
                    .header("cookie", format!("ra_session={token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(delete.status(), StatusCode::FORBIDDEN);
    }

    #[test]
    #[should_panic(expected = "invalid session secret")]
    fn secure_auth_panics_on_short_secret() {
        let _ = AdminAxumRouter::new().secure_auth("too-short");
    }

    #[tokio::test]
    async fn session_mode_guards_connections_and_live_stream() {
        let signer =
            admin_auth::SessionSigner::new("a-32-byte-secret-for-tests-0123456", 3600).unwrap();
        let service = admin_auth::AuthService::new(Arc::new(admin_auth::UserStore::new()), signer);
        service
            .bootstrap("admin@example.com", "Admin", "super-secret-1")
            .unwrap();
        service
            .store()
            .create_user(
                "viewer@example.com",
                "Viewer",
                "super-secret-2",
                Role::Viewer,
            )
            .unwrap();
        let (_, admin_token) = service
            .login("admin@example.com", "super-secret-1")
            .unwrap();
        let (_, viewer_token) = service
            .login("viewer@example.com", "super-secret-2")
            .unwrap();

        let app = AdminAxumRouter::new()
            .with_auth_service(service)
            .with_live_stream()
            .into_router();

        let anon_conn = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/_admin/connections")
                    .header("x-admin-role", "Admin")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(anon_conn.status(), StatusCode::UNAUTHORIZED);

        let anon_sse = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/events/live-stream")
                    .header("x-admin-role", "Admin")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(anon_sse.status(), StatusCode::UNAUTHORIZED);

        let viewer_conn = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/_admin/connections")
                    .header("cookie", format!("ra_session={viewer_token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(viewer_conn.status(), StatusCode::FORBIDDEN);

        let admin_conn = app
            .oneshot(
                Request::builder()
                    .uri("/api/_admin/connections")
                    .header("cookie", format!("ra_session={admin_token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(admin_conn.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn cors_defaults_match_auth_mode() {
        let origin = "http://127.0.0.1:8080";
        let dev_resp = AdminAxumRouter::new()
            .into_router()
            .oneshot(
                Request::builder()
                    .uri("/api/health")
                    .header("origin", origin)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            dev_resp
                .headers()
                .get("access-control-allow-origin")
                .and_then(|v| v.to_str().ok()),
            Some(origin)
        );
        assert_eq!(
            dev_resp
                .headers()
                .get("access-control-allow-credentials")
                .and_then(|v| v.to_str().ok()),
            Some("true")
        );

        let session_resp = AdminAxumRouter::new()
            .secure_auth("a-32-byte-secret-for-tests-0123456")
            .into_router()
            .oneshot(
                Request::builder()
                    .uri("/api/health")
                    .header("origin", origin)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert!(session_resp
            .headers()
            .get("access-control-allow-origin")
            .is_none());
    }

    #[tokio::test]
    async fn session_cors_only_reflects_listed_origins_with_credentials() {
        let app = AdminAxumRouter::new()
            .secure_auth("a-32-byte-secret-for-tests-0123456")
            .with_cors(session_cors(["http://127.0.0.1:8080"]))
            .into_router();

        let allowed = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/health")
                    .header("origin", "http://127.0.0.1:8080")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            allowed
                .headers()
                .get("access-control-allow-origin")
                .and_then(|value| value.to_str().ok()),
            Some("http://127.0.0.1:8080")
        );
        assert_eq!(
            allowed
                .headers()
                .get("access-control-allow-credentials")
                .and_then(|value| value.to_str().ok()),
            Some("true")
        );

        let untrusted = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/health")
                    .header("origin", "https://evil.example")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert!(untrusted
            .headers()
            .get("access-control-allow-origin")
            .is_none());

        // Preflight for a credentialed JSON mutation: the origin, the method
        // and the content-type header must all be allowed for the browser to
        // send the session cookie.
        let preflight = app
            .oneshot(
                Request::builder()
                    .method("OPTIONS")
                    .uri("/api/_admin/connections")
                    .header("origin", "http://127.0.0.1:8080")
                    .header("access-control-request-method", "POST")
                    .header("access-control-request-headers", "content-type")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            preflight
                .headers()
                .get("access-control-allow-origin")
                .and_then(|value| value.to_str().ok()),
            Some("http://127.0.0.1:8080")
        );
        assert_eq!(
            preflight
                .headers()
                .get("access-control-allow-credentials")
                .and_then(|value| value.to_str().ok()),
            Some("true")
        );
        assert!(preflight
            .headers()
            .get("access-control-allow-methods")
            .and_then(|value| value.to_str().ok())
            .is_some_and(|methods| methods.contains("POST")));
        assert!(preflight
            .headers()
            .get("access-control-allow-headers")
            .and_then(|value| value.to_str().ok())
            .is_some());
    }

    #[tokio::test]
    async fn session_cors_with_no_origins_allows_nothing_cross_origin() {
        let app = AdminAxumRouter::new()
            .secure_auth("a-32-byte-secret-for-tests-0123456")
            .with_cors(session_cors(Vec::<String>::new()))
            .into_router();
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/health")
                    .header("origin", "http://127.0.0.1:8080")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert!(response
            .headers()
            .get("access-control-allow-origin")
            .is_none());
    }

    #[tokio::test]
    async fn seed_works_in_memory_and_rejects_active_sqlite() {
        let app = AdminAxumRouter::new()
            .register_resource(vec![
                Widget {
                    id: 1,
                    name: "Alpha".into(),
                    status: "Active".into(),
                },
                Widget {
                    id: 2,
                    name: "Beta".into(),
                    status: "Pending".into(),
                },
                Widget {
                    id: 3,
                    name: "Gamma".into(),
                    status: "Active".into(),
                },
            ])
            .into_router();

        // In-memory seeding succeeds and trims the live rows.
        let seeded = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/_admin/setup/seed")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"keep":1}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(seeded.status(), StatusCode::OK);
        let seeded_json = body_json(seeded).await;
        assert_eq!(seeded_json["seeded"][0]["rows"], 1);

        // Register and activate a SQLite in-memory database.
        let sqlite_payload = serde_json::json!({
            "name": "Test SQLite",
            "driver": "sqlite",
            "connection_uri": "sqlite::memory:",
            "max_pool_size": 1
        });
        let added = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/_admin/connections")
                    .header("content-type", "application/json")
                    .body(Body::from(sqlite_payload.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(added.status(), StatusCode::CREATED);
        let added_json = body_json(added).await;
        let conn_id = added_json["id"].as_str().unwrap().to_string();

        let activated = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/_admin/connections/{conn_id}/activate"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(activated.status(), StatusCode::OK);

        // Seeding while SQLite is active must fail with 409 Conflict without
        // replacing the SQLite rows or clearing the active profile flag.
        let rejected = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/_admin/setup/seed")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"keep":0}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(rejected.status(), StatusCode::CONFLICT);

        let list = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/widgets")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(list.status(), StatusCode::OK);
        assert_eq!(body_json(list).await["total"], 3);

        let conns = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/_admin/connections")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let conns_json = body_json(conns).await;
        let active_id = conns_json
            .as_array()
            .unwrap()
            .iter()
            .find(|profile| profile["is_active"] == true)
            .and_then(|profile| profile["id"].as_str());
        assert_eq!(active_id, Some(conn_id.as_str()));

        // A live write into the active SQLite backend must survive a failed
        // activation of another connection: rollback restores the exact prior
        // backend instance instead of rebuilding a fresh in-memory store.
        let created = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/widgets")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({ "id": 4, "name": "Delta", "status": "Active" })
                            .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(created.status(), StatusCode::CREATED);

        // A failed activation from SQLite restores the prior SQLite backend
        // and re-activates the profile that was active before the attempt.
        let bad_uri = format!("sqlite://{}", std::env::temp_dir().display());
        let bad_payload = serde_json::json!({
            "name": "Broken SQLite",
            "driver": "sqlite",
            "connection_uri": bad_uri,
            "max_pool_size": 1
        });
        let bad_added = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/_admin/connections")
                    .header("content-type", "application/json")
                    .body(Body::from(bad_payload.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bad_added.status(), StatusCode::CREATED);
        let bad_id = body_json(bad_added).await["id"]
            .as_str()
            .unwrap()
            .to_string();

        let bad_act = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/_admin/connections/{bad_id}/activate"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bad_act.status(), StatusCode::BAD_REQUEST);

        // The SQLite backend is still live: the row created before the failed
        // switch is there, and reads still come from SQLite (not a reset).
        let list_after = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/widgets")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let list_after_json = body_json(list_after).await;
        assert_eq!(list_after_json["total"], 4);
        assert!(list_after_json["data"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["name"] == "Delta"));

        let after = app
            .oneshot(
                Request::builder()
                    .uri("/api/_admin/connections")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let after_json = body_json(after).await;
        let rolled_back = after_json
            .as_array()
            .unwrap()
            .iter()
            .find(|profile| profile["is_active"] == true)
            .and_then(|profile| profile["id"].as_str());
        assert_eq!(
            rolled_back,
            Some(conn_id.as_str()),
            "the previously active SQLite profile stays active after a failed switch"
        );
        let failed = after_json
            .as_array()
            .unwrap()
            .iter()
            .find(|profile| profile["id"] == bad_id.as_str())
            .unwrap();
        assert!(failed["status"]["Error"].is_string());
    }

    #[tokio::test]
    async fn setup_status_reports_session_role() {
        let signer =
            admin_auth::SessionSigner::new("a-32-byte-secret-for-tests-0123456", 3600).unwrap();
        let service = admin_auth::AuthService::new(Arc::new(admin_auth::UserStore::new()), signer);
        service
            .bootstrap("admin@example.com", "Admin", "super-secret-1")
            .unwrap();
        service
            .store()
            .create_user(
                "viewer@example.com",
                "Viewer",
                "super-secret-2",
                Role::Viewer,
            )
            .unwrap();
        let (_, admin_token) = service
            .login("admin@example.com", "super-secret-1")
            .unwrap();
        let (_, viewer_token) = service
            .login("viewer@example.com", "super-secret-2")
            .unwrap();

        let app = AdminAxumRouter::new()
            .with_auth_service(service)
            .into_router();

        let anon = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/_admin/setup")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(body_json(anon).await["role"], serde_json::Value::Null);

        let viewer = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/_admin/setup")
                    .header("cookie", format!("ra_session={viewer_token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(body_json(viewer).await["role"], "Viewer");

        let admin = app
            .oneshot(
                Request::builder()
                    .uri("/api/_admin/setup")
                    .header("cookie", format!("ra_session={admin_token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(body_json(admin).await["role"], "Admin");
    }

    struct Barrier {
        entered: Mutex<Option<oneshot::Sender<()>>>,
        release: Mutex<Option<oneshot::Receiver<()>>>,
    }

    impl Barrier {
        fn new() -> (Self, oneshot::Receiver<()>, oneshot::Sender<()>) {
            let (entered_tx, entered_rx) = oneshot::channel();
            let (release_tx, release_rx) = oneshot::channel();
            (
                Self {
                    entered: Mutex::new(Some(entered_tx)),
                    release: Mutex::new(Some(release_rx)),
                },
                entered_rx,
                release_tx,
            )
        }

        async fn pause(&self) {
            if let Some(tx) = self.entered.lock().await.take() {
                let _ = tx.send(());
            }
            let rx = self.release.lock().await.take();
            if let Some(rx) = rx {
                let _ = rx.await;
            }
        }
    }

    struct BlockingBackend {
        inner: InMemoryBackend<Widget>,
        on_create: Option<Barrier>,
        on_get_many: Option<Barrier>,
    }

    #[async_trait::async_trait]
    impl StorageBackend<Widget> for BlockingBackend {
        fn driver_kind(&self) -> DatabaseDriver {
            self.inner.driver_kind()
        }

        async fn health_check(&self) -> ConnectionStatus {
            self.inner.health_check().await
        }

        async fn list(&self, query: &RestListQuery) -> Result<GetListResult<Widget>, DataError> {
            self.inner.list(query).await
        }

        async fn get_one(&self, id: &RecordId) -> Result<Widget, DataError> {
            self.inner.get_one(id).await
        }

        async fn get_many(&self, ids: &[RecordId]) -> Result<Vec<Widget>, DataError> {
            if let Some(barrier) = &self.on_get_many {
                barrier.pause().await;
            }
            self.inner.get_many(ids).await
        }

        async fn create(&self, record: Widget) -> Result<Widget, DataError> {
            if let Some(barrier) = &self.on_create {
                barrier.pause().await;
            }
            self.inner.create(record).await
        }

        async fn update(&self, id: &RecordId, record: Widget) -> Result<Widget, DataError> {
            self.inner.update(id, record).await
        }

        async fn update_if_active(
            &self,
            id: &RecordId,
            record: Widget,
        ) -> Result<Widget, DataError> {
            self.inner.update_if_active(id, record).await
        }

        async fn delete(&self, id: &RecordId) -> Result<(), DataError> {
            self.inner.delete(id).await
        }

        async fn batch_delete(&self, req: &BatchDeleteRequest) -> Result<usize, DataError> {
            self.inner.batch_delete(req).await
        }

        async fn batch_update(&self, req: &BatchUpdateRequest) -> Result<usize, DataError> {
            self.inner.batch_update(req).await
        }

        async fn batch_update_active(&self, req: &BatchUpdateRequest) -> Result<usize, DataError> {
            self.inner.batch_update_active(req).await
        }

        async fn restore(&self, id: &RecordId) -> Result<Widget, DataError> {
            self.inner.restore(id).await
        }

        async fn restore_many(&self, ids: &[RecordId]) -> Result<Vec<Widget>, DataError> {
            self.inner.restore_many(ids).await
        }

        async fn purge(&self, id: &RecordId) -> Result<(), DataError> {
            self.inner.purge(id).await
        }

        async fn purge_many(&self, ids: &[RecordId]) -> Result<Vec<RecordId>, DataError> {
            self.inner.purge_many(ids).await
        }
    }

    fn post_json(uri: &str, body: &'static str) -> Request<Body> {
        Request::builder()
            .method("POST")
            .uri(uri)
            .header("content-type", "application/json")
            .header("x-admin-role", "Editor")
            .body(Body::from(body))
            .unwrap()
    }

    fn collect_deltas_for(
        receiver: &mut broadcast::Receiver<EntityDelta>,
        target_ids: &[&str],
    ) -> Vec<String> {
        let mut seen = Vec::new();
        loop {
            match receiver.try_recv() {
                Ok(delta) => {
                    if let Some(id) = delta.id {
                        if target_ids.contains(&id.as_str()) {
                            seen.push(id);
                        }
                    }
                }
                Err(broadcast::error::TryRecvError::Lagged(_)) => continue,
                Err(broadcast::error::TryRecvError::Empty)
                | Err(broadcast::error::TryRecvError::Closed) => break,
            }
        }
        seen
    }

    #[tokio::test]
    async fn swap_waits_for_in_flight_create_and_delta() {
        let mut deltas = live_hub().subscribe();
        let (barrier, entered_rx, release_tx) = Barrier::new();
        let blocking = BlockingBackend {
            inner: InMemoryBackend::new(Vec::new()),
            on_create: Some(barrier),
            on_get_many: None,
        };
        let switchable = Arc::new(switch::SwitchableBackend::new(Arc::new(blocking)));
        let state = ResourceState::from_switchable(switchable.clone(), AuthGuard::development());
        let router = router_with_state(state);

        let first = router.clone();
        let first_req = post_json("/", r#"{"id":99421,"name":"InFlight","status":"Active"}"#);
        let in_flight = tokio::spawn(async move { first.oneshot(first_req).await.unwrap() });

        timeout(Duration::from_secs(2), entered_rx)
            .await
            .unwrap()
            .unwrap();

        let (swapped_tx, mut swapped_rx) = oneshot::channel();
        let switch_for_swap = switchable.clone();
        let swap_task = tokio::spawn(async move {
            let replacement = Arc::new(InMemoryBackend::new(Vec::new()));
            switch_for_swap.swap(replacement).await;
            let _ = swapped_tx.send(());
        });

        let pending = timeout(Duration::from_millis(50), &mut swapped_rx).await;
        assert!(pending.is_err(), "swap must wait for in-flight create");

        let second_req = post_json("/", r#"{"id":99422,"name":"AfterSwap","status":"Active"}"#);
        let after_swap = tokio::spawn(async move { router.oneshot(second_req).await.unwrap() });

        release_tx.send(()).unwrap();
        timeout(Duration::from_secs(2), swapped_rx)
            .await
            .unwrap()
            .unwrap();

        let mut seen = collect_deltas_for(&mut deltas, &["99421", "99422"]);
        assert_eq!(seen.first().map(String::as_str), Some("99421"));

        let first_response = in_flight.await.unwrap();
        assert_eq!(first_response.status(), StatusCode::CREATED);
        let second_response = after_swap.await.unwrap();
        assert_eq!(second_response.status(), StatusCode::CREATED);
        swap_task.await.unwrap();

        seen.extend(collect_deltas_for(&mut deltas, &["99421", "99422"]));
        assert_eq!(seen, vec!["99421", "99422"]);

        let rows = switchable.list(&RestListQuery::default()).await.unwrap();
        let ids: Vec<u64> = rows.data.into_iter().map(|widget| widget.id).collect();
        assert_eq!(ids, vec![99_422]);
    }

    #[tokio::test]
    async fn swap_waits_for_batch_update_get_many_and_emit() {
        let mut deltas = live_hub().subscribe();
        let (barrier, entered_rx, release_tx) = Barrier::new();
        let seed = vec![Widget {
            id: 99_423,
            name: "Batch".into(),
            status: "Active".into(),
        }];
        let blocking = BlockingBackend {
            inner: InMemoryBackend::new(seed),
            on_create: None,
            on_get_many: Some(barrier),
        };
        let switchable = Arc::new(switch::SwitchableBackend::new(Arc::new(blocking)));
        let state = ResourceState::from_switchable(switchable.clone(), AuthGuard::development());
        let router = router_with_state(state);

        let body = r#"{"ids":[99423],"field":"status","value":"Archived"}"#;
        let req = post_json("/batch-update", body);
        let batch = tokio::spawn(async move { router.oneshot(req).await.unwrap() });

        timeout(Duration::from_secs(2), entered_rx)
            .await
            .unwrap()
            .unwrap();

        let (swapped_tx, mut swapped_rx) = oneshot::channel();
        let switch_for_swap = switchable.clone();
        let swap_task = tokio::spawn(async move {
            let replacement = Arc::new(InMemoryBackend::new(Vec::new()));
            switch_for_swap.swap(replacement).await;
            let _ = swapped_tx.send(());
        });

        let pending = timeout(Duration::from_millis(50), &mut swapped_rx).await;
        assert!(pending.is_err(), "swap must wait for batch_update");

        release_tx.send(()).unwrap();
        timeout(Duration::from_secs(2), swapped_rx)
            .await
            .unwrap()
            .unwrap();

        let seen = collect_deltas_for(&mut deltas, &["99423"]);
        assert_eq!(seen, vec!["99423"]);

        let response = batch.await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(body_json(response).await, 1);
        swap_task.await.unwrap();

        let rows = switchable.list(&RestListQuery::default()).await.unwrap();
        assert!(rows.data.is_empty());
    }

    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
    struct SoftWidget {
        id: u64,
        title: String,
        #[serde(default)]
        deleted_at: String,
    }

    impl AdminResource for SoftWidget {
        const RESOURCE_NAME: &'static str = "soft_widgets";
        const RESOURCE_LABEL: &'static str = "Soft Widgets";
        const RESOURCE_ICON: &'static str = "▤";

        fn record_id(&self) -> RecordId {
            RecordId::Number(self.id)
        }

        fn columns() -> Vec<admin_core::ColumnDef> {
            Vec::new()
        }

        fn field_value(&self, key: &str) -> String {
            match key {
                "id" => self.id.to_string(),
                "title" => self.title.clone(),
                "deleted_at" => self.deleted_at.clone(),
                _ => String::new(),
            }
        }

        fn set_field_value(&mut self, key: &str, value: &str) -> bool {
            match key {
                "title" => {
                    self.title = value.to_string();
                    true
                }
                "deleted_at" => {
                    self.deleted_at = value.to_string();
                    true
                }
                _ => false,
            }
        }

        fn supports_soft_delete() -> bool {
            true
        }
    }

    #[tokio::test]
    async fn soft_delete_endpoints_enforce_rbac_conflict_and_redacted_sse() {
        let hard_app = AdminAxumRouter::new()
            .register_resource(vec![Widget {
                id: 1,
                name: "Hard".into(),
                status: "Active".into(),
            }])
            .into_router();

        // Resource without `supports_soft_delete` returns 501 for restore/purge.
        for (method, uri, body) in [
            ("POST", "/api/widgets/1/restore", ""),
            ("DELETE", "/api/widgets/1/purge", ""),
            ("POST", "/api/widgets/batch-restore", r#"{"ids":[1]}"#),
            ("POST", "/api/widgets/batch-purge", r#"{"ids":[1]}"#),
        ] {
            let mut builder = Request::builder()
                .method(method)
                .uri(uri)
                .header("x-admin-role", "Admin");
            if !body.is_empty() {
                builder = builder.header("content-type", "application/json");
            }
            let resp = hard_app
                .clone()
                .oneshot(builder.body(Body::from(body)).unwrap())
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::NOT_IMPLEMENTED, "{method} {uri}");
        }

        let app = AdminAxumRouter::new()
            .register_resource(vec![
                SoftWidget {
                    id: 99101,
                    title: "Alpha".into(),
                    deleted_at: String::new(),
                },
                SoftWidget {
                    id: 99102,
                    title: "Beta".into(),
                    deleted_at: String::new(),
                },
            ])
            .into_router();

        let mut deltas = live_hub().subscribe();

        // Active record cannot be restored or purged (409).
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/soft_widgets/99101/restore")
                    .header("x-admin-role", "Admin")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CONFLICT);

        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("DELETE")
                    .uri("/api/soft_widgets/99101/purge")
                    .header("x-admin-role", "Admin")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CONFLICT);

        // Editor cannot create already-soft-deleted record or set deleted_at.
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/soft_widgets")
                    .header("content-type", "application/json")
                    .header("x-admin-role", "Editor")
                    .body(Body::from(
                        r#"{"id":99199,"title":"Sneaky","deleted_at":"2026-01-01T00:00:00Z"}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);

        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/soft_widgets/99101")
                    .header("content-type", "application/json")
                    .header("x-admin-role", "Editor")
                    .body(Body::from(r#"{"deleted_at":"2026-01-01T00:00:00Z"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);

        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/soft_widgets/batch-update")
                    .header("content-type", "application/json")
                    .header("x-admin-role", "Editor")
                    .body(Body::from(
                        r#"{"ids":[99101],"field":"deleted_at","value":"2026-01-01T00:00:00Z"}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);

        // Admin soft-deletes 99101; SSE emits Deleted with payload: None.
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("DELETE")
                    .uri("/api/soft_widgets/99101")
                    .header("x-admin-role", "Admin")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::NO_CONTENT);

        let mut saw_deleted = false;
        while let Ok(delta) = deltas.try_recv() {
            if delta.resource == "soft_widgets" && delta.id.as_deref() == Some("99101") {
                assert_eq!(delta.kind, DeltaKind::Deleted);
                assert!(delta.payload.is_none());
                saw_deleted = true;
            }
        }
        assert!(saw_deleted);

        // Non-admin cannot view trash, read soft-deleted record, or mutate it.
        for role in ["Viewer", "Editor"] {
            for qs in ["trash=deleted", "trash=all"] {
                let resp = app
                    .clone()
                    .oneshot(
                        Request::builder()
                            .uri(format!("/api/soft_widgets?{qs}"))
                            .header("x-admin-role", role)
                            .body(Body::empty())
                            .unwrap(),
                    )
                    .await
                    .unwrap();
                assert_eq!(resp.status(), StatusCode::FORBIDDEN, "{role} {qs}");
            }

            let resp = app
                .clone()
                .oneshot(
                    Request::builder()
                        .uri("/api/soft_widgets/99101")
                        .header("x-admin-role", role)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::NOT_FOUND, "{role} get one");

            let resp = app
                .clone()
                .oneshot(
                    Request::builder()
                        .uri("/api/soft_widgets/many?ids=99101,99102")
                        .header("x-admin-role", role)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::OK);
            let many: serde_json::Value = body_json(resp).await;
            assert_eq!(many.as_array().unwrap().len(), 1);
            assert_eq!(many[0]["id"], 99102);

            let resp = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri("/api/soft_widgets/99101/restore")
                        .header("x-admin-role", role)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::FORBIDDEN, "{role} restore");

            let resp = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method("DELETE")
                        .uri("/api/soft_widgets/99101/purge")
                        .header("x-admin-role", role)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::FORBIDDEN, "{role} purge");
        }

        // Editor PUT and batch-update on soft-deleted row are blocked/filtered.
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/soft_widgets/99101")
                    .header("content-type", "application/json")
                    .header("x-admin-role", "Editor")
                    .body(Body::from(r#"{"title":"Hacked"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);

        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/soft_widgets/batch-update")
                    .header("content-type", "application/json")
                    .header("x-admin-role", "Editor")
                    .body(Body::from(
                        r#"{"ids":[99101,99102],"field":"title","value":"Updated"}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(body_json(resp).await, 1);

        // Admin reads trash, sees 99101 unchanged, restores it.
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/soft_widgets?trash=deleted")
                    .header("x-admin-role", "Admin")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let page: serde_json::Value = body_json(resp).await;
        assert_eq!(page["total"], 1);
        assert_eq!(page["data"][0]["title"], "Alpha");

        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/soft_widgets/99101/restore")
                    .header("x-admin-role", "Admin")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let restored: SoftWidget = serde_json::from_value(body_json(resp).await).unwrap();
        assert!(restored.deleted_at.is_empty());

        // Batch soft-delete, batch-restore, batch-purge.
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/soft_widgets/batch-delete")
                    .header("content-type", "application/json")
                    .header("x-admin-role", "Admin")
                    .body(Body::from(r#"{"ids":[99101,99102,99102]}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(body_json(resp).await, 2);

        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/soft_widgets/batch-restore")
                    .header("content-type", "application/json")
                    .header("x-admin-role", "Admin")
                    .body(Body::from(r#"{"ids":[99101]}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(body_json(resp).await, 1);

        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/soft_widgets/batch-purge")
                    .header("content-type", "application/json")
                    .header("x-admin-role", "Admin")
                    .body(Body::from(r#"{"ids":[99101,99102]}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        // 99101 is active so batch-purge skips it; 99102 is purged.
        assert_eq!(body_json(resp).await, 1);

        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/soft_widgets/99102")
                    .header("x-admin-role", "Admin")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn backend_generation_header_blocks_stale_purge_after_swap() {
        let profile_a: Arc<dyn StorageBackend<SoftWidget>> =
            Arc::new(InMemoryBackend::new(vec![SoftWidget {
                id: 7,
                title: "Profile A".into(),
                deleted_at: "2026-01-01T00:00:00Z".into(),
            }]));
        let profile_b: Arc<dyn StorageBackend<SoftWidget>> =
            Arc::new(InMemoryBackend::new(vec![SoftWidget {
                id: 7,
                title: "Profile B".into(),
                deleted_at: "2026-01-02T00:00:00Z".into(),
            }]));
        let switchable = Arc::new(switch::SwitchableBackend::new(profile_a));
        let state = ResourceState::from_switchable(switchable.clone(), AuthGuard::development());
        let app = Router::new().nest("/api/soft_widgets", router_with_state(state));

        // Read trash from profile A and capture its generation token.
        let list_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/soft_widgets?trash=deleted")
                    .header("x-admin-role", "Admin")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(list_resp.status(), StatusCode::OK);
        let gen_a = list_resp
            .headers()
            .get(BACKEND_GENERATION_HEADER)
            .and_then(|v| v.to_str().ok())
            .expect("list response must emit backend generation header")
            .to_string();

        // Another admin switches to profile B before the purge reaches the server.
        switchable.swap(profile_b).await;
        let gen_b = switchable.generation();
        assert_ne!(gen_a, gen_b);

        for (method, uri, body) in [
            ("DELETE", "/api/soft_widgets/7/purge", ""),
            ("POST", "/api/soft_widgets/batch-purge", r#"{"ids":[7]}"#),
            ("POST", "/api/soft_widgets/7/restore", ""),
            ("POST", "/api/soft_widgets/batch-restore", r#"{"ids":[7]}"#),
            ("DELETE", "/api/soft_widgets/7", ""),
            ("POST", "/api/soft_widgets/batch-delete", r#"{"ids":[7]}"#),
        ] {
            let mut req = Request::builder()
                .method(method)
                .uri(uri)
                .header("x-admin-role", "Admin")
                .header(BACKEND_GENERATION_HEADER, &gen_a);
            if !body.is_empty() {
                req = req.header("content-type", "application/json");
            }
            let resp = app
                .clone()
                .oneshot(req.body(Body::from(body)).unwrap())
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::CONFLICT, "{method} {uri}");
            assert_eq!(
                resp.headers()
                    .get(BACKEND_GENERATION_HEADER)
                    .and_then(|v| v.to_str().ok()),
                Some(gen_b.as_str()),
                "409 response should advertise the new backend generation"
            );
        }

        // Empty header is rejected with 400.
        let empty = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("DELETE")
                    .uri("/api/soft_widgets/7/purge")
                    .header("x-admin-role", "Admin")
                    .header(BACKEND_GENERATION_HEADER, "  ")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(empty.status(), StatusCode::BAD_REQUEST);

        // Profile B's row #7 is still present and trashed.
        let still_there = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/soft_widgets/7")
                    .header("x-admin-role", "Admin")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(still_there.status(), StatusCode::OK);
        assert_eq!(body_json(still_there).await["title"], "Profile B");

        // Sending the fresh generation succeeds.
        let ok = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("DELETE")
                    .uri("/api/soft_widgets/7/purge")
                    .header("x-admin-role", "Admin")
                    .header(BACKEND_GENERATION_HEADER, &gen_b)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(ok.status(), StatusCode::NO_CONTENT);
    }

    #[derive(Clone, Debug, Default, Serialize, Deserialize)]
    struct MetricRow {
        id: u64,
        status: String,
        amount: String,
        email: String,
        placed_on: String,
        deleted_at: String,
    }

    impl AdminResource for MetricRow {
        const RESOURCE_NAME: &'static str = "metrics";
        const RESOURCE_LABEL: &'static str = "Metrics";
        const RESOURCE_ICON: &'static str = "▤";

        fn record_id(&self) -> RecordId {
            RecordId::Number(self.id)
        }

        fn supports_soft_delete() -> bool {
            true
        }

        fn columns() -> Vec<ColumnDef> {
            let col = |key| ColumnDef {
                key,
                label: key,
                sortable: false,
                searchable: false,
                is_badge: false,
                readonly: false,
            };
            vec![col("status"), col("amount"), col("email"), col("placed_on")]
        }

        fn field_value(&self, key: &str) -> String {
            match key {
                "status" => self.status.clone(),
                "amount" => self.amount.clone(),
                "email" => self.email.clone(),
                "placed_on" => self.placed_on.clone(),
                "deleted_at" => self.deleted_at.clone(),
                _ => String::new(),
            }
        }
    }

    #[tokio::test]
    async fn aggregate_endpoint_computes_real_groups_sums_series_and_guards() {
        let rows = vec![
            MetricRow {
                id: 1,
                status: "Active".into(),
                amount: "$100.00".into(),
                email: "a@example.com".into(),
                placed_on: "2026-10-05".into(),
                deleted_at: String::new(),
            },
            MetricRow {
                id: 2,
                status: "Pending".into(),
                amount: "$250.00".into(),
                email: "b@example.com".into(),
                placed_on: "2026-12-01".into(),
                deleted_at: String::new(),
            },
            MetricRow {
                id: 3,
                status: "Active".into(),
                amount: "$9,000.00".into(),
                email: "c@example.com".into(),
                placed_on: "2026-12-02".into(),
                deleted_at: "2026-12-03T00:00:00Z".into(),
            },
        ];

        let app = AdminAxumRouter::new()
            .register_resource(rows.clone())
            .into_router();

        // Active-only total, group counts, sum, and contiguous monthly series.
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/metrics/_meta/aggregate?group_by=status&date_field=placed_on&bucket=month&sum_field=amount&limit=12")
                    .header("x-admin-role", "Admin")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert!(resp.headers().contains_key(BACKEND_GENERATION_HEADER));
        let body = body_json(resp).await;
        assert_eq!(body["total"], 2);
        assert_eq!(body["sum"], 350.0);
        assert_eq!(body["groups"].as_array().unwrap().len(), 2);
        let series = body["series"].as_array().unwrap();
        assert_eq!(series.len(), 3);
        assert_eq!(series[0]["key"], "2026-10");
        assert_eq!(series[1]["key"], "2026-11");
        assert_eq!(series[1]["count"], 0);
        assert_eq!(series[1]["sum"], 0.0);
        assert_eq!(series[2]["key"], "2026-12");

        // Unknown / hidden fields and malformed bucket/limit return 400.
        for bad_uri in [
            "/api/metrics/_meta/aggregate?group_by=deleted_at",
            "/api/metrics/_meta/aggregate?sum_field=nope",
            "/api/metrics/_meta/aggregate?date_field=placed_on&bucket=decade",
            "/api/metrics/_meta/aggregate?limit=abc",
        ] {
            let bad = app
                .clone()
                .oneshot(
                    Request::builder()
                        .uri(bad_uri)
                        .header("x-admin-role", "Admin")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(bad.status(), StatusCode::BAD_REQUEST, "uri={bad_uri}");
        }

        // Viewer cannot aggregate masked sensitive fields (e.g. email).
        let forbidden = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/metrics/_meta/aggregate?group_by=email")
                    .header("x-admin-role", "Viewer")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(forbidden.status(), StatusCode::FORBIDDEN);

        // Session mode requires authentication.
        let secure = AdminAxumRouter::new()
            .register_resource(rows)
            .secure_auth("0123456789abcdef0123456789abcdef")
            .into_router();
        let unauth = secure
            .oneshot(
                Request::builder()
                    .uri("/api/metrics/_meta/aggregate")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);
    }

    #[derive(Clone, Debug, Default, Serialize, Deserialize)]
    struct SlugItem {
        id: String,
        label: String,
    }

    impl AdminResource for SlugItem {
        const RESOURCE_NAME: &'static str = "slug_items";
        const RESOURCE_LABEL: &'static str = "Slug items";
        const RESOURCE_ICON: &'static str = "▤";

        fn record_id(&self) -> RecordId {
            RecordId::String(self.id.clone())
        }

        fn columns() -> Vec<ColumnDef> {
            vec![ColumnDef {
                key: "label",
                label: "Label",
                sortable: false,
                searchable: false,
                is_badge: false,
                readonly: false,
            }]
        }

        fn field_value(&self, key: &str) -> String {
            match key {
                "label" => self.label.clone(),
                _ => String::new(),
            }
        }
    }

    #[tokio::test]
    async fn aggregate_route_preserves_string_id_and_scopes_profile_revision_and_sse() {
        let build_router = || {
            AdminAxumRouter::new()
                .with_live_stream()
                .register_resource(vec![SlugItem {
                    id: "aggregate".into(),
                    label: "Literal slug".into(),
                }])
                .register_resource(vec![
                    MetricRow {
                        id: 1,
                        status: "Active".into(),
                        amount: "$50.00".into(),
                        email: "a@example.com".into(),
                        placed_on: "2026-12-01".into(),
                        deleted_at: String::new(),
                    },
                    MetricRow {
                        id: 2,
                        status: "Pending".into(),
                        amount: "$75.00".into(),
                        email: "b@example.com".into(),
                        placed_on: "2026-12-02".into(),
                        deleted_at: String::new(),
                    },
                ])
                .into_router()
        };

        let app_a = build_router();
        let app_b = build_router();

        // `GET /api/slug_items/aggregate` still resolves the literal record ID.
        let item_resp = app_a
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/slug_items/aggregate")
                    .header("x-admin-role", "Admin")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(item_resp.status(), StatusCode::OK);
        let profile_a_before = item_resp
            .headers()
            .get(PROFILE_GENERATION_HEADER)
            .expect("profile generation header")
            .to_str()
            .unwrap()
            .to_string();
        assert_eq!(body_json(item_resp).await["label"], "Literal slug");

        // A second resource on the same router shares the committed profile revision.
        let agg_resp = app_a
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/metrics/_meta/aggregate")
                    .header("x-admin-role", "Admin")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(agg_resp.status(), StatusCode::OK);
        assert_eq!(
            agg_resp
                .headers()
                .get(PROFILE_GENERATION_HEADER)
                .unwrap()
                .to_str()
                .unwrap(),
            profile_a_before
        );

        let profile_b_before = app_b
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/metrics/_meta/aggregate")
                    .header("x-admin-role", "Admin")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap()
            .headers()
            .get(PROFILE_GENERATION_HEADER)
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();

        // Open SSE streams on both independent routers before mutating app_a.
        let mut sse_a = app_a
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/events/live-stream")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap()
            .into_body()
            .into_data_stream();
        let mut sse_b = app_b
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/events/live-stream")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap()
            .into_body()
            .into_data_stream();

        // Skip unrelated deltas (e.g. `widgets` / `soft_widgets`) published on
        // the process-wide `live_hub()` by other tests running in parallel.
        async fn next_relevant_sse(
            body: &mut axum::body::BodyDataStream,
            wait: std::time::Duration,
        ) -> Result<Option<String>, tokio::time::error::Elapsed> {
            use futures::StreamExt;
            let fut = async move {
                while let Some(Ok(data)) = body.next().await {
                    let text = String::from_utf8_lossy(&data).into_owned();
                    if text.contains("data:")
                        && (text.contains("metrics")
                            || text.contains("slug_items")
                            || text.contains("Lagged"))
                    {
                        return Some(text);
                    }
                }
                None
            };
            tokio::time::timeout(wait, fut).await
        }

        // Partial reseed of `metrics` leaves `profile_revision` unchanged and
        // sends a per-resource `metrics` delta (not a global `Lagged` reset),
        // without notifying `app_b`.
        let partial = app_a
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/_admin/setup/seed")
                    .header("content-type", "application/json")
                    .header("x-admin-role", "Admin")
                    .body(Body::from(r#"{"keep":1,"resources":["metrics"]}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(partial.status(), StatusCode::OK);
        let profile_after_partial = app_a
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/metrics/_meta/aggregate")
                    .header("x-admin-role", "Admin")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap()
            .headers()
            .get(PROFILE_GENERATION_HEADER)
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();
        assert_eq!(profile_after_partial, profile_a_before);
        let partial_event = next_relevant_sse(&mut sse_a, std::time::Duration::from_secs(2))
            .await
            .unwrap()
            .unwrap();
        assert!(
            partial_event.contains("\"resource\":\"metrics\""),
            "expected per-resource delta, got: {partial_event}"
        );
        assert!(!partial_event.contains("Lagged"));

        // Activating a profile on `app_a` bumps `app_a`'s revision and emits a
        // `Lagged` frame to `app_a` only; `app_b` sees neither.
        let list_profiles = app_a
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/_admin/connections")
                    .header("x-admin-role", "Admin")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let profiles = body_json(list_profiles).await;
        let mem_id = profiles
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["driver"] == "InMemory")
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string();
        let activate = app_a
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/_admin/connections/{mem_id}/activate"))
                    .header("x-admin-role", "Admin")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(activate.status(), StatusCode::OK);

        let profile_a_after = app_a
            .oneshot(
                Request::builder()
                    .uri("/api/metrics/_meta/aggregate")
                    .header("x-admin-role", "Admin")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap()
            .headers()
            .get(PROFILE_GENERATION_HEADER)
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();
        assert_ne!(profile_a_before, profile_a_after);
        let activate_event = next_relevant_sse(&mut sse_a, std::time::Duration::from_secs(2))
            .await
            .unwrap()
            .unwrap();
        assert!(
            activate_event.contains("\"type\":\"Lagged\""),
            "expected Lagged frame on app_a, got: {activate_event}"
        );

        let profile_b_after = app_b
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/metrics/_meta/aggregate")
                    .header("x-admin-role", "Admin")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap()
            .headers()
            .get(PROFILE_GENERATION_HEADER)
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();
        assert_eq!(profile_b_before, profile_b_after);
        let b_received = next_relevant_sse(&mut sse_b, std::time::Duration::from_millis(100)).await;
        assert!(
            b_received.is_err(),
            "app_b SSE stream must not receive app_a's profile invalidation, got: {b_received:?}"
        );
    }

    #[tokio::test]
    async fn activation_commit_completes_even_if_caller_drops_mid_swap() {
        let sw_a = Arc::new(switch::SwitchableBackend::<SlugItem>::new(Arc::new(
            InMemoryBackend::new(vec![SlugItem {
                id: "1".into(),
                label: "a".into(),
            }]),
        )));
        let sw_b = Arc::new(switch::SwitchableBackend::<MetricRow>::new(Arc::new(
            InMemoryBackend::new(vec![MetricRow::default()]),
        )));
        let gen_a_before = sw_a.generation();
        let gen_b_before = sw_b.generation();

        let registry = ConnectionRegistry::new_with_defaults();
        let mem_id = registry
            .list_redacted()
            .await
            .into_iter()
            .find(|p| p.driver == admin_core::config::DatabaseDriver::InMemory)
            .unwrap()
            .id;

        let profile_revision = Arc::new(tokio::sync::RwLock::new(switch::next_generation_token()));
        let rev_before = profile_revision.read().await.clone();
        let switch_lock = Arc::new(Mutex::new(()));
        let (router_events, mut router_rx) = broadcast::channel(8);

        let app = connections::connections_router(connections::ConnectionsState {
            auth: auth::AuthGuard::development(),
            registry,
            switches: Arc::new(vec![
                Arc::new(switch::SwitchTarget::new(sw_a.clone(), Vec::new())),
                Arc::new(switch::SwitchTarget::new(sw_b.clone(), Vec::new())),
            ]),
            switch_lock: switch_lock.clone(),
            profile_revision: profile_revision.clone(),
            router_events,
        });

        // Pin `sw_b`'s read guard so the commit swaps `sw_a` then blocks on `sw_b`.
        let guard_b = sw_b.read().await;
        let req_fut = app.oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/_admin/connections/{mem_id}/activate"))
                .header("x-admin-role", "Admin")
                .body(Body::empty())
                .unwrap(),
        );
        // Poll until `sw_a` has been swapped while `sw_b` is still blocked, then
        // drop `req_fut` to simulate an HTTP/1 client disconnect.
        let mut req_fut = Box::pin(req_fut);
        let timed = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                tokio::select! {
                    biased;
                    _ = &mut req_fut => panic!("activation finished while sw_b guard was held"),
                    _ = tokio::time::sleep(std::time::Duration::from_millis(5)) => {
                        if sw_a.generation() != gen_a_before {
                            break;
                        }
                    }
                }
            }
        })
        .await;
        assert!(timed.is_ok(), "timed out waiting for sw_a swap");
        assert_eq!(sw_b.generation(), gen_b_before);
        drop(req_fut);

        // Releasing `guard_b` allows the detached commit task to finish swapping
        // `sw_b` and bump `profile_revision` atomically.
        drop(guard_b);
        let _done = switch_lock.lock().await;
        assert_ne!(sw_a.generation(), gen_a_before);
        assert_ne!(sw_b.generation(), gen_b_before);
        assert_ne!(*profile_revision.read().await, rev_before);
        assert_eq!(router_rx.try_recv(), Ok(RouterEvent::ProfileActivated));
    }
}
