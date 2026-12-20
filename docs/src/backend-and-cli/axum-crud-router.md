# The Axum CRUD router

`admin-axum` turns any `AdminResource` into twelve REST endpoints (CRUD, batch update/delete, and soft-delete restore/purge) plus an SSE stream.

## Mount it

```rust
use admin_axum::AdminAxumRouter;
use crm_shared::{seed_customers, seed_orders, Customer, Order};

#[tokio::main]
async fn main() {
    let customers: Vec<Customer> = seed_customers(100_000);
    let orders: Vec<Order> = seed_orders(50_000);

    let app = AdminAxumRouter::new()
        .register_resource(customers)
        .register_resource(orders)
        .with_live_stream()
        .into_router();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:3000").await.unwrap();
    axum::serve(listener, app).await.unwrap();
}
```

`into_router()` adds CORS (`permissive` — tighten for production) and
`GET /api/health`.

## Endpoints per resource

| Method | Path | Behaviour |
| :--- | :--- | :--- |
| `GET` | `/api/{res}` | search + sort + paginate (`?trash=deleted\|all` requires Admin), returns `{ data, total }` |
| `POST` | `/api/{res}` | create (Editor/Admin) |
| `GET` | `/api/{res}/many?ids=1,2` | batched fetch (`DataLoader`) |
| `POST` | `/api/{res}/batch-update` | atomic field update (Editor/Admin) |
| `POST` | `/api/{res}/batch-delete` | atomic delete (soft-delete when enabled) (Admin) |
| `POST` | `/api/{res}/batch-restore` | restore multiple soft-deleted records (Admin, `501` if disabled) |
| `POST` | `/api/{res}/batch-purge` | permanently purge multiple soft-deleted records (Admin, `501` if disabled) |
| `GET` | `/api/{res}/{id}` | read one (soft-deleted rows return `404` to non-admins) |
| `PUT` | `/api/{res}/{id}` | update (Editor/Admin; non-admins cannot mutate soft-deleted state) |
| `DELETE` | `/api/{res}/{id}` | delete (soft-delete when enabled) (Admin) |
| `POST` | `/api/{res}/{id}/restore` | restore one soft-deleted record (Admin, `409` if active, `501` if disabled) |
| `DELETE` | `/api/{res}/{id}/purge` | permanently purge one soft-deleted record (Admin, `409` if active, `501` if disabled) |
| `GET` | `/api/events/live-stream` | SSE deltas for all resources (soft-deleted rows emit `Deleted` without payload) |
| `POST` | `/api/_rpc` | custom action dispatch (Editor/Admin, `with_rpc_provider`) |

## Custom actions (`POST /api/_rpc`)

Action names are provider-defined and not necessarily resource-scoped
(`orders.refund`, `search.reindex`), so the endpoint is global. It lives in
the reserved `_rpc` namespace — disjoint from resource routes, so a
resource legitimately named `rpc` keeps owning `POST /api/rpc` (a
resource actually named `_rpc` is rejected at registration), and the
route is **mounted only when a provider is registered**:

```text
POST /api/_rpc
{ "action": "orders.refund", "payload": { "id": 42, "reason": "damaged" } }
```

The response body is the action's raw JSON result. Wire it up with a
provider that implements `DataProvider::invoke_rpc_raw`:

```rust
AdminAxumRouter::new()
    // With the default ephemeral session auth an anonymous demo gets a
    // 401; header/dev mode must opt in via
    // `.allow_rpc_in_development()` instead.
    .secure_auth_ephemeral()
    .with_rpc_provider(Arc::new(MyRpcProvider))
    .register_resource(vec![/* ... */])
    .into_router();
```

Semantics:

* **404** when no provider is registered — the route simply does not
  exist, so disabling RPC leaves route ownership exactly as it was.
* **401** in development-header mode unless the router explicitly opted in
  with `allow_rpc_in_development()`. Signed-session mode always requires a
  real session. Registering a provider can therefore never grant
  unauthenticated dispatch by default: development-header mode trusts
  client-supplied roles (defaulting to Admin) and is a demo affordance.
* **403** for Viewer — custom actions commonly mutate state, so the
  endpoint requires a write-capable role (Editor/Admin).
* **503** when `MAX_CONCURRENT_RPC` actions are already running; admission
  permits are held for the whole execution, not just while a caller waits.
* Provider errors travel through the standard mapping: `NotFound` → 404,
  `Unauthorized` → 401 (a provider-side auth failure, distinct from the
  router's own session gate above), `Serialization` → 400, everything
  else → 500.

Dispatch runs on a process-wide executor thread: the provider's
`async_trait(?Send)` future (WASM providers hold gloo/web-sys state) hops
there so axum's `Send` requirement holds, and the runtime outlives
individual calls — background tasks a provider starts with `tokio::spawn`
keep running after the action returns. Dispatch admission bounds the
invocations themselves: work a provider detaches beyond its own call (its
own tasks or threads) sits outside that bound, so providers that spawn
such work are responsible for bounding it themselves.

## Query parameters

```text
GET /api/customers?page=2&per_page=50&sort_field=name&sort_order=Desc&search=wayne
GET /api/customers?sort=status:asc&sort=id:desc
```

The second URL is multi-sort: repeated `sort=<field>:<asc|desc>` pairs in
priority order (the first pair is the primary key; the legacy
`sort_field`/`sort_order` pair is also emitted so older servers keep working).

`RestListQuery` is shared with the client crate:

```rust
pub struct RestListQuery {
    pub page: Option<u64>,
    pub per_page: Option<u64>,
    pub sort_field: Option<String>,   // primary key (mirrors `sorts[0]`)
    pub sort_order: Option<SortOrder>,
    pub sorts: Vec<Sort>,             // full chain when it has 2+ keys
    pub search: Option<String>,
}
```

Behaviour:

* **Search** is a case-insensitive substring across every `searchable` column.
* **Sort** uses a numeric-aware comparator, so `"$1,200.00"` sorts after `"$900.00"`;
  unknown fields fall back to insertion order.
* **Pagination** defaults to page 1 and up to 100,000 rows (the demo asks for one
  page of 100k and lets the grid virtualize).

## Federated search

Register a `SearchProvider` to mount the global federated search endpoint:

```rust
use admin_core::{RecordId, Role, RoleSearchPolicy, SearchResult, SharedSearchProvider};
use admin_core::InMemorySearchProvider;

let provider: SharedSearchProvider = std::sync::Arc::new(
    InMemorySearchProvider::new()
        .with_resource_label("customers", "Customers")
        .with_result(SearchResult {
            id: RecordId::Number(1),
            resource: "customers".to_string(),
            resource_label: Some("Customers".to_string()),
            title: "Acme Corporation".to_string(),
            description: None,
            url: Some("/customers/1".to_string()),
            score: None,
        }),
);

let policy = std::sync::Arc::new(
    RoleSearchPolicy::new()
        .deny_resource(Role::Viewer, "internal_notes")
        .deny_record(Role::Viewer, "customers", RecordId::Number(1)),
);

let app = AdminAxumRouter::new()
    .with_search_provider(provider)
    .with_search_policy(policy)
    .into_router();
```

`GET /api/_admin/search` accepts:

| Query parameter | Meaning |
| :--- | :--- |
| `q` | search query string |
| `resources` | optional comma-separated resource filter |
| `limit` | optional maximum results (`1..=100`, default `20`) |

The response is JSON:

```json
{
  "results": [
    {
      "id": 1,
      "resource": "customers",
      "resource_label": "Customers",
      "title": "Acme Corporation",
      "url": "/customers/1"
    }
  ],
  "grouped": [
    {
      "resource": "customers",
      "resource_label": "Customers",
      "results": [ /* same result shape */ ]
    }
  ],
  "total": 1
}
```

* **Mounted only with a provider.** Without `with_search_provider`, the route is
  unclaimed (`404`), matching `/api/_rpc` and `/api/_admin/ai/*`.
* **Auth gate.** In session mode a valid signed session cookie is required
  (`401` otherwise) and the caller role/subject comes from the session; the
  client-supplied `x-admin-role` header is ignored. Development-header mode
  follows the router's existing `x-admin-role` policy (default `Admin`).
* **Server-side filtering.** Before serialization, the handler filters provider
  results through `SearchAccessPolicy` for both
  `can_list_resource(caller, resource)` and `can_show_record(caller, resource, id)`,
  then clamps to the effective limit and groups results alphabetically by
  resource. Default `RoleSearchPolicy` allows every role to read unless a
  resource or record is explicitly denied; implement `SearchAccessPolicy`
  directly for dynamic/attribute-based rules.
* **Bounded/sanitized errors.** Errors map to `400` (`INVALID_REQUEST`), `401`
  (`UNAUTHORIZED`), `408` (`TIMEOUT`), `429` (`RATE_LIMITED`), `502`
  (`UPSTREAM_ERROR`), `503` (`NOT_CONFIGURED`), or `500` (`PROVIDER_ERROR`)
  with a `CODE: message` body that never includes upstream details or stack
  traces.

The matching browser transport is `admin_rest::RestSearchProvider` (see
[Command palette](../views-and-components/command-palette-and-ux.md)).

## RBAC headers

```http
PUT /api/customers/42
x-admin-role: Viewer
content-type: application/json

{"id":42,"name":"…"}
```

```http
HTTP/1.1 403 Forbidden

RBAC denied: role 'Viewer' cannot update records
```

Roles are parsed with `Role::from_header` (case-insensitive; unknown values become
`Viewer`, the safest default). Read endpoints are open in the demo.

> **🔒 Security invariant:** these headers are a demo mechanism. In production,
> derive the role from a verified session (JWT, cookie, mTLS) inside a middleware and
> ignore `x-admin-role`.

## Chaos injection

```http
PUT /api/customers/42
x-simulate-error: true
```

Returns `500` with a body, without touching the store. The client maps it to a
rollback and an audit entry. The same header guards batch endpoints, create and
delete, which is how the demo can test atomic rollback of 5,000 rows.

## Batch semantics

```http
POST /api/customers/batch-update
content-type: application/json
x-admin-role: Editor

{ "ids": [1, 2, 3], "field": "status", "value": "Inactive" }
```

* One write lock for the whole operation.
* `T::set_field_value` is called per row; rows whose value fails to parse are
  skipped (not errors).
* Returns the number of updated rows.
* Emits at most 64 SSE deltas per request to bound broadcast work.

`batch-delete` returns the number of removed rows and emits one `Deleted` delta per
ID.

On `SqlBackend`, soft-delete `batch-delete`, `batch-restore`, `batch-purge`, and
`batch-update` execute inside a single transaction using chunked compare-and-swap
statements (100 rows per statement), so any terminal error rolls back the entire
batch (and transient SQLite lock/busy/snapshot or PostgreSQL
serialization/deadlock errors retry cleanly). `purge` and `batch-purge` also
record tombstones in `admin_purged_ids` inside the same transaction so
reactivating a SQL profile does not re-seed purged demo rows (explicitly
creating a record with the same ID clears its tombstone). Permanent purge is
intentionally irreversible; the built-in `admin-leptos` UI displays a
confirmation dialog, writes a `Purge`/`BulkPurge` audit event, and prunes stale
undo entries referencing the purged IDs (API callers invoking the raw HTTP
endpoints directly must supply their own confirmation and audit workflow), while
soft-delete and restore remain undoable in the UI.

`GET /api/{res}`, `GET /api/{res}/many`, and `GET /api/{res}/{id}` emit an
opaque `x-admin-backend-generation` response header (exposed by `session_cors`
and the default development CORS layer) that advances on every
`SwitchableBackend::swap`. Sending it back on `DELETE`, `batch-delete`,
`restore`, `batch-restore`, `purge`, or `batch-purge` validates the active
backend under the read guard and fails with `409 Conflict` (carrying the fresh
header) if another administrator switched profiles while the request was in
flight.

## Testing the router

The crate's own tests use `tower::ServiceExt::oneshot` against an in-process
router:

```rust
let response = app()
    .oneshot(
        Request::builder()
            .method("PUT")
            .uri("/api/widgets/1")
            .header("content-type", "application/json")
            .header("x-admin-role", "Viewer")
            .body(Body::from(r#"{"id":1,"name":"Nope","status":"Active"}"#))
            .unwrap(),
    )
    .await
    .unwrap();

assert_eq!(response.status(), StatusCode::FORBIDDEN);
```

Covered: list + search, numeric sort, viewer rejection, chaos 500, batch update.

## Replacing the store

`create_admin_router<T>(state)` accepts `Collection<T> = Arc<RwLock<Vec<T>>>`.
Implement the same routes against SQLx (see the [SQLx adapter](sqlx-database-adapter.md))
or mount the generic router behind a database-backed `DataProvider`-shaped service.

---

Next: [The SQLx adapter →](sqlx-database-adapter.md)

## OpenAPI catalog

`GET /api/_admin/openapi.json` returns an OpenAPI 3.1 JSON document for the
resources registered on that `AdminAxumRouter`. Use `with_openapi_info(title,
version)` to override the default title and crate version. No provider or
storage access is needed to serve the catalog.

Session mode requires a valid session cookie and otherwise returns `401`.
Development-header mode follows the router's development policy. The catalog
is router-wide, not filtered by role; its presence does not grant access to
any resource operation. It contains schema and column metadata, not records
or connection settings. Responses use `Cache-Control: no-store`.

Derived resources publish known JSON wire types, declared requiredness, and
applicable format, option, and reference hints. Nullable fields allow JSON
`null` independently of whether the field must be present. Hidden fields and
fields with unknown wire types or Serde overrides are not declared as typed
properties. Untyped manual resources continue to publish `x-rust-admin-columns`
without guessed properties. Objects remain open; the catalog is not an
exhaustive validation schema. Manual resources can opt in via
`AdminResource::field_schemas()`. To document the framework's mixed
string/integer ID type on a derived field, spell it `::admin_core::RecordId`;
the derive cannot resolve whether a bare `RecordId` names that type.

`_admin` is reserved for control-plane routes, including resource names under
`_admin/`. Rename any resource using that namespace before registering it.
Declared select options describe the intended values in the admin UI; the
catalog does not add validation to the CRUD handlers or prove that stored data
conforms to those options.
