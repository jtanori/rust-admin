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
//! DELETE /api/{resource}/{id}            delete one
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
use admin_core::querying::list_query_from_pairs;
use admin_core::{
    AdminResource, BatchDeleteRequest, BatchUpdateRequest, DataError, GetListResult, RecordId, Role,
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
    collections::HashMap,
    convert::Infallible,
    sync::{Arc, OnceLock},
};
use tokio::sync::{broadcast, Mutex};
use tower_http::cors::CorsLayer;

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

/// State shared by every handler: the live backend plus the auth policy.
#[derive(Clone)]
pub struct ResourceState<T: AdminResource> {
    pub backend: Arc<dyn StorageBackend<T>>,
    pub auth: Arc<auth::AuthGuard>,
}

impl<T: AdminResource> ResourceState<T> {
    /// Reads are allowed for any authenticated user; in session mode an
    /// anonymous request is rejected instead of silently downgraded.
    fn ensure_read(&self, headers: &HeaderMap) -> Result<(), (StatusCode, String)> {
        if self.auth.is_session_mode() && self.auth.role(headers).is_none() {
            Err(unauthorized())
        } else {
            Ok(())
        }
    }
}

/// Builds the per-resource router with every CRUD and batch endpoint, backed by
/// any [`StorageBackend`].
pub fn create_admin_router<T>(backend: Arc<dyn StorageBackend<T>>, auth: auth::AuthGuard) -> Router
where
    T: AdminResource + Serialize + DeserializeOwned,
{
    Router::new()
        .route("/", get(list_records::<T>).post(create_record::<T>))
        .route("/many", get(get_many_records::<T>))
        .route("/batch-update", post(batch_update_records::<T>))
        .route("/batch-delete", post(batch_delete_records::<T>))
        .route(
            "/:id",
            get(get_record::<T>)
                .put(update_record::<T>)
                .delete(delete_record::<T>),
        )
        .with_state(ResourceState {
            backend,
            auth: Arc::new(auth),
        })
}

#[derive(Clone, Debug, Deserialize)]
pub struct ManyQuery {
    pub ids: String,
}

async fn list_records<T>(
    State(state): State<ResourceState<T>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
) -> Result<Json<GetListResult<T>>, (StatusCode, String)>
where
    T: AdminResource + Serialize + DeserializeOwned,
{
    state.ensure_read(&headers)?;
    let query = list_query_from_pairs(params);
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
    state.ensure_read(&headers)?;
    let ids: Vec<RecordId> = query
        .ids
        .split(',')
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(parse_record_id)
        .collect();

    state
        .backend
        .get_many(&ids)
        .await
        .map(Json)
        .map_err(to_http)
}

async fn get_record<T>(
    State(state): State<ResourceState<T>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<T>, (StatusCode, String)>
where
    T: AdminResource + Serialize + DeserializeOwned,
{
    state.ensure_read(&headers)?;
    let id = parse_record_id(&id);
    state.backend.get_one(&id).await.map(Json).map_err(to_http)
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

    let created = state.backend.create(payload).await.map_err(to_http)?;

    live_hub().emit(EntityDelta {
        resource: T::RESOURCE_NAME.to_string(),
        kind: DeltaKind::Created,
        id: Some(created.record_id().to_string()),
        payload: serde_json::to_value(&created).ok(),
    });

    Ok((StatusCode::CREATED, Json(created)))
}

async fn update_record<T>(
    State(state): State<ResourceState<T>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(payload): Json<T>,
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
    let updated = state.backend.update(&id, payload).await.map_err(to_http)?;

    live_hub().emit(EntityDelta {
        resource: T::RESOURCE_NAME.to_string(),
        kind: DeltaKind::Updated,
        id: Some(id.to_string()),
        payload: serde_json::to_value(&updated).ok(),
    });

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
    state.backend.delete(&id).await.map_err(to_http)?;

    live_hub().emit(EntityDelta {
        resource: T::RESOURCE_NAME.to_string(),
        kind: DeltaKind::Deleted,
        id: Some(id.to_string()),
        payload: None,
    });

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

    let updated = state
        .backend
        .batch_update(&request)
        .await
        .map_err(to_http)?;

    if let Ok(rows) = state.backend.get_many(&request.ids).await {
        for row in rows.iter().take(64) {
            live_hub().emit(EntityDelta {
                resource: T::RESOURCE_NAME.to_string(),
                kind: DeltaKind::Updated,
                id: Some(row.record_id().to_string()),
                payload: serde_json::to_value(row).ok(),
            });
        }
    }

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

    let removed = state
        .backend
        .batch_delete(&request)
        .await
        .map_err(to_http)?;

    for id in &request.ids {
        live_hub().emit(EntityDelta {
            resource: T::RESOURCE_NAME.to_string(),
            kind: DeltaKind::Deleted,
            id: Some(id.to_string()),
            payload: None,
        });
    }

    Ok(Json(removed))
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
        self.auth = auth::AuthGuard::session(service.clone());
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
        self.auth = auth::AuthGuard::session(service.clone());
        self.auth_service = Some(service);
        self
    }

    pub fn auth_mode(&self) -> AuthMode {
        self.auth.mode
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
        let backend: Arc<dyn StorageBackend<T>> = switchable.clone();

        self.switches
            .push(Arc::new(switch::SwitchTarget::<T>::new(switchable, seed)));
        self.router = self
            .router
            .nest(&path, create_admin_router::<T>(backend, self.auth.clone()));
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
    use admin_core::ColumnDef;
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use tower::ServiceExt;

    #[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
    struct Widget {
        id: u64,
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

        // A failed activation from SQLite rolls back to in-memory and resets
        // the active profile flag to the in-memory profile.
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
            .and_then(|profile| profile["driver"].as_str());
        assert_eq!(rolled_back, Some("InMemory"));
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
}
