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
    AdminResource, BatchDeleteRequest, BatchUpdateRequest, DataError, GetListResult, RecordId,
    RestListQuery, Role,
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

/// CORS layer for session mode behind a split origin (e.g. the CRM demo on
/// `http://127.0.0.1:8080` calling the API on `http://127.0.0.1:3000`).
///
/// Only the listed origins get an `Access-Control-Allow-Origin` echo; the
/// layer allows credentials (required for the `HttpOnly` session cookie),
/// the methods the admin UI uses, and the `content-type` / `x-admin-role` /
/// `x-simulate-error` request headers. Unlike `CorsLayer::very_permissive`
/// this never reflects arbitrary origins, so a deployed session-mode server
/// stays protected from cross-site requests.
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
    Static(&'a Arc<dyn StorageBackend<T>>),
    Guarded(RwLockReadGuard<'a, Arc<dyn StorageBackend<T>>>),
}

impl<T: AdminResource> Deref for ActiveBackend<'_, T> {
    type Target = dyn StorageBackend<T>;

    fn deref(&self) -> &Self::Target {
        let arc: &Arc<dyn StorageBackend<T>> = match self {
            Self::Static(backend) => backend,
            Self::Guarded(guard) => guard,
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
        Self {
            backend: backend.clone(),
            auth: Arc::new(auth),
            switchable: Some(backend),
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
        match &self.switchable {
            Some(switchable) => ActiveBackend::Guarded(switchable.read().await),
            None => ActiveBackend::Static(&self.backend),
        }
    }
}

/// Builds the per-resource router with every CRUD and batch endpoint, backed by
/// any [`StorageBackend`].
pub fn create_admin_router<T>(backend: Arc<dyn StorageBackend<T>>, auth: auth::AuthGuard) -> Router
where
    T: AdminResource + Serialize + DeserializeOwned,
{
    router_with_state(ResourceState {
        backend,
        auth: Arc::new(auth),
        switchable: None,
        update_lock: Arc::new(tokio::sync::Mutex::new(())),
    })
}

fn router_with_state<T>(state: ResourceState<T>) -> Router
where
    T: AdminResource + Serialize + DeserializeOwned,
{
    Router::new()
        .route("/", get(list_records::<T>).post(create_record::<T>))
        .route("/many", get(get_many_records::<T>))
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
) -> Result<Json<GetListResult<T>>, (StatusCode, String)>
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
    state.backend.list(&query).await.map(Json).map_err(to_http)
}

async fn get_many_records<T>(
    State(state): State<ResourceState<T>>,
    headers: HeaderMap,
    Query(query): Query<ManyQuery>,
) -> Result<Json<Vec<T>>, (StatusCode, String)>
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

    let mut rows = state.backend.get_many(&ids).await.map_err(to_http)?;
    if T::supports_soft_delete() && !role.as_ref().is_some_and(Role::can_delete) {
        rows.retain(|row| !is_soft_deleted(row));
    }
    Ok(Json(rows))
}

async fn get_record<T>(
    State(state): State<ResourceState<T>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<T>, (StatusCode, String)>
where
    T: AdminResource + Serialize + DeserializeOwned,
{
    let role = state.ensure_read(&headers)?;
    let id = parse_record_id(&id);
    let record = state.backend.get_one(&id).await.map_err(to_http)?;
    if T::supports_soft_delete()
        && is_soft_deleted(&record)
        && !role.as_ref().is_some_and(Role::can_delete)
    {
        return Err(to_http(DataError::NotFound(id.to_string())));
    }
    Ok(Json(record))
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
    let updated = backend.update(&id, record).await.map_err(to_http)?;

    emit_row_delta(DeltaKind::Updated, &updated);
    drop(backend);

    Ok(Json(updated))
}

async fn delete_record<T>(
    State(state): State<ResourceState<T>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<StatusCode, (StatusCode, String)>
where
    T: AdminResource + Serialize + DeserializeOwned,
{
    let Some(role) = state.auth.role(&headers) else {
        return Err(unauthorized());
    };
    if !role.can_delete() {
        return Err(deny(role, "delete records"));
    }
    if chaos_requested(&headers) {
        return Err(conflict());
    }

    let id = parse_record_id(&id);
    let _update_guard = state.update_lock.lock().await;
    let backend = state.acquire_backend().await;
    backend.delete(&id).await.map_err(to_http)?;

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
    Json(mut request): Json<BatchUpdateRequest>,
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
    if T::supports_soft_delete() && !role.can_delete() {
        let active_rows = backend.get_many(&request.ids).await.map_err(to_http)?;
        let active_ids: std::collections::HashSet<RecordId> = active_rows
            .into_iter()
            .filter(|row| !is_soft_deleted(row))
            .map(|row| row.record_id())
            .collect();
        request.ids.retain(|id| active_ids.contains(id));
        if request.ids.is_empty() {
            return Ok(Json(0));
        }
    }
    let updated = backend.batch_update(&request).await.map_err(to_http)?;

    if let Ok(rows) = backend.get_many(&request.ids).await {
        for row in rows.iter().take(64) {
            emit_row_delta(DeltaKind::Updated, row);
        }
    }
    drop(backend);

    Ok(Json(updated))
}

async fn batch_delete_records<T>(
    State(state): State<ResourceState<T>>,
    headers: HeaderMap,
    Json(request): Json<BatchDeleteRequest>,
) -> Result<Json<usize>, (StatusCode, String)>
where
    T: AdminResource + Serialize + DeserializeOwned,
{
    let Some(role) = state.auth.role(&headers) else {
        return Err(unauthorized());
    };
    if !role.can_delete() {
        return Err(deny(role, "perform bulk deletes"));
    }
    if chaos_requested(&headers) {
        return Err(conflict());
    }

    let _update_guard = state.update_lock.lock().await;
    let backend = state.acquire_backend().await;
    let removed = backend.batch_delete(&request).await.map_err(to_http)?;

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
) -> Result<Json<T>, (StatusCode, String)>
where
    T: AdminResource + Serialize + DeserializeOwned,
{
    let Some(role) = state.auth.role(&headers) else {
        return Err(unauthorized());
    };
    if !role.can_delete() {
        return Err(deny(role, "restore soft-deleted records"));
    }
    if !T::supports_soft_delete() {
        return Err(soft_delete_not_supported::<T>());
    }
    if chaos_requested(&headers) {
        return Err(conflict());
    }

    let id = parse_record_id(&id);
    let _update_guard = state.update_lock.lock().await;
    let backend = state.acquire_backend().await;
    let restored = backend.restore(&id).await.map_err(to_http)?;

    emit_row_delta(DeltaKind::Updated, &restored);
    drop(backend);

    Ok(Json(restored))
}

async fn batch_restore_records<T>(
    State(state): State<ResourceState<T>>,
    headers: HeaderMap,
    Json(request): Json<BatchDeleteRequest>,
) -> Result<Json<usize>, (StatusCode, String)>
where
    T: AdminResource + Serialize + DeserializeOwned,
{
    let Some(role) = state.auth.role(&headers) else {
        return Err(unauthorized());
    };
    if !role.can_delete() {
        return Err(deny(role, "restore soft-deleted records"));
    }
    if !T::supports_soft_delete() {
        return Err(soft_delete_not_supported::<T>());
    }
    if chaos_requested(&headers) {
        return Err(conflict());
    }
    if request.ids.is_empty() {
        return Ok(Json(0));
    }

    let _update_guard = state.update_lock.lock().await;
    let backend = state.acquire_backend().await;
    let restored = backend.restore_many(&request.ids).await.map_err(to_http)?;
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
) -> Result<StatusCode, (StatusCode, String)>
where
    T: AdminResource + Serialize + DeserializeOwned,
{
    let Some(role) = state.auth.role(&headers) else {
        return Err(unauthorized());
    };
    if !role.can_delete() {
        return Err(deny(role, "permanently purge records"));
    }
    if !T::supports_soft_delete() {
        return Err(soft_delete_not_supported::<T>());
    }
    if chaos_requested(&headers) {
        return Err(conflict());
    }

    let id = parse_record_id(&id);
    let _update_guard = state.update_lock.lock().await;
    let backend = state.acquire_backend().await;
    backend.purge(&id).await.map_err(to_http)?;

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
) -> Result<Json<usize>, (StatusCode, String)>
where
    T: AdminResource + Serialize + DeserializeOwned,
{
    let Some(role) = state.auth.role(&headers) else {
        return Err(unauthorized());
    };
    if !role.can_delete() {
        return Err(deny(role, "permanently purge records"));
    }
    if !T::supports_soft_delete() {
        return Err(soft_delete_not_supported::<T>());
    }
    if chaos_requested(&headers) {
        return Err(conflict());
    }
    if request.ids.is_empty() {
        return Ok(Json(0));
    }

    let _update_guard = state.update_lock.lock().await;
    let backend = state.acquire_backend().await;
    let purged = backend.purge_many(&request.ids).await.map_err(to_http)?;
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

async fn live_event_stream_guarded(
    State(auth): State<auth::AuthGuard>,
    headers: HeaderMap,
) -> Response {
    if auth.is_session_mode() && auth.role(&headers).is_none() {
        return unauthorized().into_response();
    }
    live_event_stream().await.into_response()
}

/// Builder that mounts one router per resource and owns the connection
/// registry used to switch storage drivers at runtime.
pub struct AdminAxumRouter {
    router: Router,
    live_stream: bool,
    registry: ConnectionRegistry,
    switches: Vec<Arc<dyn switch::ErasedSwitch>>,
    auth: auth::AuthGuard,
    auth_service: Option<AuthService>,
    cors: Option<CorsLayer>,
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
            auth: auth::AuthGuard::development(),
            auth_service: None,
            cors: None,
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
    pub fn register_resource<T>(mut self, seed: Vec<T>) -> Self
    where
        T: AdminResource + Serialize + DeserializeOwned,
    {
        let path = format!("/api/{}", T::RESOURCE_NAME);
        let switchable = Arc::new(switch::SwitchableBackend::<T>::new(Arc::new(
            InMemoryBackend::new(seed.clone()),
        )));
        let state = ResourceState::from_switchable(switchable.clone(), self.auth.clone());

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
                .with_state(self.auth.clone());
            router = router.merge(live_router);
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
            },
        ));

        router = router.merge(setup::setup_router(setup::SetupState {
            auth: self.auth,
            service: self.auth_service.clone(),
            registry: self.registry,
            switches,
            switch_lock,
        }));

        if let Some(service) = self.auth_service {
            router = router.merge(auth::auth_router(auth::AuthState { service }));
        }

        let cors = self.cors.unwrap_or_else(|| {
            if session_mode {
                CorsLayer::new()
            } else {
                CorsLayer::very_permissive()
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

        async fn delete(&self, id: &RecordId) -> Result<(), DataError> {
            self.inner.delete(id).await
        }

        async fn batch_delete(&self, req: &BatchDeleteRequest) -> Result<usize, DataError> {
            self.inner.batch_delete(req).await
        }

        async fn batch_update(&self, req: &BatchUpdateRequest) -> Result<usize, DataError> {
            self.inner.batch_update(req).await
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
}
