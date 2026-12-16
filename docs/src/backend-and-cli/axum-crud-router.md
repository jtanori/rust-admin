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
