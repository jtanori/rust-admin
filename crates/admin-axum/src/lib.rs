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
//! GET    /api/{resource}                 list (search, sort, paginate)
//! POST   /api/{resource}                 create
//! GET    /api/{resource}/many?ids=1,2    batched fetch (N+1 killer)
//! POST   /api/{resource}/batch-update    atomic bulk field update
//! POST   /api/{resource}/batch-delete    atomic bulk delete
//! GET    /api/{resource}/{id}            read one
//! PUT    /api/{resource}/{id}            update one
//! DELETE /api/{resource}/{id}            delete one
//! GET    /api/events/live-stream         SSE delta stream
//! ```

use admin_core::{
    AdminResource, BatchDeleteRequest, BatchUpdateRequest, GetListResult, RestListQuery, Role,
    SortOrder,
};
use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::sse::{Event, KeepAlive, Sse},
    routing::{get, post},
    Json, Router,
};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::{
    cmp::Ordering,
    collections::HashSet,
    convert::Infallible,
    sync::{Arc, OnceLock, RwLock},
};
use tokio::sync::broadcast;
use tower_http::cors::CorsLayer;

/// Shared, thread-safe collection backing one resource.
pub type Collection<T> = Arc<RwLock<Vec<T>>>;

pub fn collection<T>(seed: Vec<T>) -> Collection<T> {
    Arc::new(RwLock::new(seed))
}

pub use admin_core::{DeltaKind, EntityDelta};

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

fn role_from(headers: &HeaderMap) -> Role {
    headers
        .get("x-admin-role")
        .and_then(|value| value.to_str().ok())
        .map(Role::from_header)
        .unwrap_or(Role::Admin)
}

fn chaos_requested(headers: &HeaderMap) -> bool {
    headers
        .get("x-simulate-error")
        .and_then(|value| value.to_str().ok())
        .map(|value| value.eq_ignore_ascii_case("true"))
        .unwrap_or(false)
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

/// Smart comparator: numeric when both values parse as currency/number.
fn smart_cmp(a: &str, b: &str) -> Ordering {
    let clean = |value: &str| {
        value
            .trim()
            .trim_start_matches(['$', '#', '€', '£'])
            .replace(',', "")
    };

    let (clean_a, clean_b) = (clean(a), clean(b));
    match (clean_a.parse::<f64>(), clean_b.parse::<f64>()) {
        (Ok(number_a), Ok(number_b)) => number_a.partial_cmp(&number_b).unwrap_or(Ordering::Equal),
        _ => a.cmp(b),
    }
}

/// Builds the per-resource router with every CRUD and batch endpoint.
pub fn create_admin_router<T>(state: Collection<T>) -> Router
where
    T: AdminResource + Serialize + DeserializeOwned + Send + Sync + 'static,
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
        .with_state(state)
}

#[derive(Clone, Debug, Deserialize)]
pub struct ManyQuery {
    pub ids: String,
}

async fn list_records<T>(
    State(state): State<Collection<T>>,
    Query(query): Query<RestListQuery>,
) -> Json<GetListResult<T>>
where
    T: AdminResource + Serialize + Send + Sync,
{
    let guard = state
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner());

    let search = query
        .search
        .as_ref()
        .map(|term| term.trim().to_lowercase())
        .filter(|term| !term.is_empty());

    let searchable: Vec<&'static str> = T::columns()
        .into_iter()
        .filter(|column| column.searchable)
        .map(|column| column.key)
        .collect();

    let mut filtered: Vec<T> = match search {
        Some(term) => guard
            .iter()
            .filter(|row| {
                searchable
                    .iter()
                    .any(|key| row.field_value(key).to_lowercase().contains(&term))
            })
            .cloned()
            .collect(),
        None => guard.clone(),
    };
    drop(guard);

    if let Some(field) = query.sort_field.as_ref() {
        let order = query.sort_order.unwrap_or(SortOrder::Asc);
        filtered.sort_by(|a, b| {
            let ordering = smart_cmp(&a.field_value(field), &b.field_value(field));
            match order {
                SortOrder::Asc => ordering,
                SortOrder::Desc => ordering.reverse(),
            }
        });
    }

    let total = filtered.len() as u64;
    let page = query.page.unwrap_or(1).max(1);
    let per_page = query.per_page.unwrap_or(100_000).min(100_000);
    let start = ((page - 1) * per_page) as usize;
    let end = start.saturating_add(per_page as usize).min(filtered.len());

    let data = if start < filtered.len() {
        filtered[start..end].to_vec()
    } else {
        Vec::new()
    };

    Json(GetListResult { data, total })
}

async fn get_many_records<T>(
    State(state): State<Collection<T>>,
    Query(query): Query<ManyQuery>,
) -> Json<Vec<T>>
where
    T: AdminResource + Serialize + Send + Sync,
{
    let ids: HashSet<String> = query
        .ids
        .split(',')
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_string)
        .collect();

    let guard = state
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let records = guard
        .iter()
        .filter(|row| ids.contains(&row.record_id().to_string()))
        .cloned()
        .collect();

    Json(records)
}

async fn get_record<T>(
    State(state): State<Collection<T>>,
    Path(id): Path<String>,
) -> Result<Json<T>, StatusCode>
where
    T: AdminResource + Serialize + Send + Sync,
{
    let guard = state
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    guard
        .iter()
        .find(|row| row.record_id().to_string() == id)
        .cloned()
        .map(Json)
        .ok_or(StatusCode::NOT_FOUND)
}

async fn create_record<T>(
    State(state): State<Collection<T>>,
    headers: HeaderMap,
    Json(payload): Json<T>,
) -> Result<(StatusCode, Json<T>), (StatusCode, String)>
where
    T: AdminResource + Serialize + DeserializeOwned + Send + Sync,
{
    if chaos_requested(&headers) {
        return Err(conflict());
    }
    let role = role_from(&headers);
    if !role.can_create() {
        return Err(deny(role, "create records"));
    }

    {
        let mut guard = state
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.push(payload.clone());
    }

    live_hub().emit(EntityDelta {
        resource: T::RESOURCE_NAME.to_string(),
        kind: DeltaKind::Created,
        id: Some(payload.record_id().to_string()),
        payload: serde_json::to_value(&payload).ok(),
    });

    Ok((StatusCode::CREATED, Json(payload)))
}

async fn update_record<T>(
    State(state): State<Collection<T>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(payload): Json<T>,
) -> Result<Json<T>, (StatusCode, String)>
where
    T: AdminResource + Serialize + DeserializeOwned + Send + Sync,
{
    let role = role_from(&headers);
    if !role.can_edit() {
        return Err(deny(role, "update records"));
    }
    if chaos_requested(&headers) {
        return Err(conflict());
    }

    let updated = {
        let mut guard = state
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(existing) = guard
            .iter_mut()
            .find(|row| row.record_id().to_string() == id)
        else {
            return Err((StatusCode::NOT_FOUND, format!("Record #{id} not found")));
        };
        *existing = payload.clone();
        payload.clone()
    };

    live_hub().emit(EntityDelta {
        resource: T::RESOURCE_NAME.to_string(),
        kind: DeltaKind::Updated,
        id: Some(id),
        payload: serde_json::to_value(&updated).ok(),
    });

    Ok(Json(updated))
}

async fn delete_record<T>(
    State(state): State<Collection<T>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<StatusCode, (StatusCode, String)>
where
    T: AdminResource + Serialize + Send + Sync,
{
    let role = role_from(&headers);
    if !role.can_delete() {
        return Err(deny(role, "delete records"));
    }
    if chaos_requested(&headers) {
        return Err(conflict());
    }

    let removed = {
        let mut guard = state
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let before = guard.len();
        guard.retain(|row| row.record_id().to_string() != id);
        before != guard.len()
    };

    if removed {
        live_hub().emit(EntityDelta {
            resource: T::RESOURCE_NAME.to_string(),
            kind: DeltaKind::Deleted,
            id: Some(id),
            payload: None,
        });
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err((StatusCode::NOT_FOUND, format!("Record #{id} not found")))
    }
}

async fn batch_update_records<T>(
    State(state): State<Collection<T>>,
    headers: HeaderMap,
    Json(request): Json<BatchUpdateRequest>,
) -> Result<Json<usize>, (StatusCode, String)>
where
    T: AdminResource + Serialize + Send + Sync,
{
    let role = role_from(&headers);
    if !role.can_edit() {
        return Err(deny(role, "perform bulk updates"));
    }
    if chaos_requested(&headers) {
        return Err(conflict());
    }

    let id_set: HashSet<String> = request.ids.iter().map(ToString::to_string).collect();
    let mut updated = 0usize;
    let mut deltas: Vec<serde_json::Value> = Vec::new();

    {
        let mut guard = state
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for row in guard.iter_mut() {
            if id_set.contains(&row.record_id().to_string())
                && row.set_field_value(&request.field, &request.value)
            {
                updated += 1;
                if deltas.len() < 64 {
                    if let Ok(value) = serde_json::to_value(&*row) {
                        deltas.push(value);
                    }
                }
            }
        }
    }

    for payload in deltas {
        live_hub().emit(EntityDelta {
            resource: T::RESOURCE_NAME.to_string(),
            kind: DeltaKind::Updated,
            id: payload
                .get("id")
                .and_then(|id| id.as_u64())
                .map(|id| id.to_string()),
            payload: Some(payload),
        });
    }

    Ok(Json(updated))
}

async fn batch_delete_records<T>(
    State(state): State<Collection<T>>,
    headers: HeaderMap,
    Json(request): Json<BatchDeleteRequest>,
) -> Result<Json<usize>, (StatusCode, String)>
where
    T: AdminResource + Serialize + Send + Sync,
{
    let role = role_from(&headers);
    if !role.can_delete() {
        return Err(deny(role, "perform bulk deletes"));
    }
    if chaos_requested(&headers) {
        return Err(conflict());
    }

    let id_set: HashSet<String> = request.ids.iter().map(ToString::to_string).collect();
    let removed = {
        let mut guard = state
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let before = guard.len();
        guard.retain(|row| !id_set.contains(&row.record_id().to_string()));
        before - guard.len()
    };

    for id in request.ids {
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

/// Builder that mounts one router per resource.
pub struct AdminAxumRouter {
    router: Router,
    live_stream: bool,
}

impl Default for AdminAxumRouter {
    fn default() -> Self {
        Self::new()
    }
}

impl AdminAxumRouter {
    pub fn new() -> Self {
        Self {
            router: Router::new(),
            live_stream: false,
        }
    }

    /// Mounts `/api/{RESOURCE_NAME}` for `T`.
    pub fn register_resource<T>(mut self, seed: Vec<T>) -> Self
    where
        T: AdminResource + Serialize + DeserializeOwned + Send + Sync + 'static,
    {
        let path = format!("/api/{}", T::RESOURCE_NAME);
        let sub_router = create_admin_router::<T>(collection(seed));
        self.router = self.router.nest(&path, sub_router);
        self
    }

    /// Enables `GET /api/events/live-stream`.
    pub fn with_live_stream(mut self) -> Self {
        self.live_stream = true;
        self
    }

    pub fn into_router(self) -> Router {
        let mut router = self.router;

        if self.live_stream {
            router = router.route("/api/events/live-stream", get(live_event_stream));
        }

        router
            .route(
                "/api/health",
                get(|| async { Json(serde_json::json!({ "status": "ok" })) }),
            )
            .layer(CorsLayer::permissive())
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
}
