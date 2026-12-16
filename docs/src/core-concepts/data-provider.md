# The `DataProvider` contract

`DataProvider` is the seam between the framework and your storage. Ship with the
REST provider, use the in-memory one for demos and tests, or implement your own
for GraphQL, gRPC-Web, IndexedDB or a local cache.

## The problem with generic methods

The obvious trait is not object safe:

```rust
// ❌ cannot be stored as Rc/Arc<dyn DataProvider>
trait DataProvider {
    async fn get_list<T: DeserializeOwned>(&self, …) -> …;
}
```

Generic methods prevent dynamic dispatch, and the whole app shares one provider
through context. Rust-Admin therefore splits the trait in two:

* **`DataProvider`** — dyn-compatible, exchanges `serde_json::Value`.
* **`DataProviderExt`** — a blanket extension trait with the typed helpers.

You keep the ergonomic call sites:

```rust
let provider = expect_context::<SharedProvider>(); // Arc<dyn DataProvider + Send + Sync>
let page = provider.get_list::<Customer>("customers", params).await?;
```

## The raw trait

```rust
#[async_trait(?Send)]
pub trait DataProvider: 'static {
    async fn get_list_raw(
        &self,
        resource: &str,
        params: GetListParams,
    ) -> Result<GetListResult<serde_json::Value>, DataError>;

    async fn get_one_raw(&self, resource: &str, id: &RecordId) -> Result<serde_json::Value, DataError>;
    async fn create_raw(&self, resource: &str, payload: serde_json::Value) -> Result<serde_json::Value, DataError>;
    async fn update_raw(&self, resource: &str, id: &RecordId, payload: serde_json::Value) -> Result<serde_json::Value, DataError>;
    async fn delete(&self, resource: &str, id: &RecordId) -> Result<(), DataError>;

    async fn get_many_raw(&self, resource: &str, ids: &[RecordId]) -> Result<Vec<serde_json::Value>, DataError> { /* loop get_one_raw */ }
    async fn get_many_reference_raw(&self, resource: &str, target_field: &str, target_id: &RecordId, params: GetListParams) -> Result<GetListResult<serde_json::Value>, DataError> { /* injects filter.fields → get_list_raw */ }
    async fn delete_many(&self, resource: &str, req: &BatchDeleteRequest) -> Result<usize, DataError> { /* loop delete */ }
    async fn update_many(&self, resource: &str, req: &BatchUpdateRequest) -> Result<usize, DataError> { Ok(req.ids.len()) }
}
```

`?Send` matters: WASM is single-threaded, and `gloo-net` futures are not `Send`.
The **trait object** is still `Send + Sync` (`SharedProvider`), because Leptos
callbacks require it — only the futures are local.

### Master-detail: `get_many_reference`

`get_many_reference_raw` fetches the children of one parent row — every order
whose `customer_id` equals a customer's id, say (link through a stable id, not
an editable display name: renaming a customer must not orphan its orders).
Its default implementation folds
the predicate into `QueryFilter.fields` and delegates to `get_list_raw`, so
**filtering runs before pagination**: `total` is the true number of matching
children, never one page post-filtered on the client. On the wire the pair is
encoded as `f_<field>=<value>`, which `admin-axum` decodes and applies through
`apply_list_query` — the same path `RestDataProvider`, `MemoryDataProvider` and
the SQLx backends all honour.

The injected id is literal-escaped with a leading `\` (the escape
`field_matches` understands), so a parent whose value looks like a filter
operator — `~acme`, `>5000`, `__empty__`, differing only in case — is compared
exactly and can never over-match another parent's children.

```rust
let page = provider
    .get_many_reference::<Order>(
        "orders",
        "customer_id",
        &RecordId::String(customer.id.to_string()),
        GetListParams::new(1, 25),
    )
    .await?;
// page.total counts every matching child; page.data holds one page of them.
```

### Custom actions: `invoke_rpc`

`invoke_rpc_raw(action, payload)` dispatches a provider-defined action —
`"orders.refund"`, `"search.reindex"` — and returns its raw JSON result. The
default implementation rejects every action with `DataError::Custom`, so a
provider opts in by overriding it; the typed helper `invoke_rpc::<Req, Res>`
serializes the request and deserializes the result.

On the wire it is a single global `POST /_rpc` with an `{ action, payload }`
envelope (action names are not resource-scoped). The router passes the
verified caller identity alongside it: providers that scope actions by
role or user override `invoke_rpc_as(action, payload, caller)` (default:
forward to `invoke_rpc_raw` unchanged). The route is served by
`AdminAxumRouter::with_rpc_provider` — the route mounts only when a
provider is registered, requires signed sessions unless
`allow_rpc_in_development()` is set explicitly, and bounds concurrent
actions — see
[the axum router](../backend-and-cli/axum-crud-router.md). Because RPC
actions may trigger non-idempotent side effects, `ResilientDataProvider`
forwards them to the remote provider and **never** falls back to the local
store on a transport failure: the error surfaces to the caller instead of
being silently replayed.

## Errors are part of the contract

```rust
pub enum DataError {
    NotFound(String),
    Unauthorized(String),
    Network(String),
    Serialization(String),
    Custom(String),
}
```

The distinction is load-bearing:

| Variant | Meaning | Framework reaction |
| :--- | :--- | :--- |
| `Network` | transport failure (server down, DNS) | `ResilientDataProvider` falls back to memory |
| `Unauthorized` | HTTP 403 from RBAC | optimistic rollback + `AuditStatus::Denied` |
| `Custom` | HTTP 4xx/5xx with a body | rollback + `AuditStatus::RolledBack` |
| `Serialization` | payload shape mismatch | surfaced as an error toast |
| `NotFound` | missing record | surfaced as an error toast |

> **🔒 Security invariant:** never map an HTTP 403 to `Network`. If you do, the
> resilient provider will treat a permission failure as "offline" and silently
> serve cached data instead of rolling back.

## The REST provider

```rust
use admin_rest::RestDataProvider;

let provider = RestDataProvider::new("http://127.0.0.1:3000/api")
    .with_chaos_signal(simulate_error)   // ReadSignal<bool>
    .with_role_signal(auth.role);        // ReadSignal<Role>

let shared: SharedProvider = Arc::new(provider);
```

It sends:

* `x-admin-role: Admin | Editor | Viewer` on every mutation.
* `x-simulate-error: true` when chaos mode is enabled.
* `GET /{resource}?page=&per_page=&sort_field=&sort_order=&search=`
  — plus repeated `sort=<field>:<asc|desc>` pairs for multi-sort (priority
  follows pair order; single-sort queries keep the legacy pair only).
* `GET /{resource}/many?ids=1,2,3`
* `POST /{resource}/batch-update` and `/batch-delete`.
* `POST /_rpc` — global custom-action envelope `{ action, payload }` (see
  [`invoke_rpc`](#custom-actions-invoke_rpc)).

## Resilient provider (REST + fallback)

```rust
use admin_rest::{ResilientDataProvider, RestDataProvider};
use std::sync::Arc;

let local = Arc::new(MyMemoryProvider::new());
let resilient = Arc::new(ResilientDataProvider::new(remote, local));
let live = resilient.live();          // ReadSignal<bool> for the UI badge

let provider: SharedProvider = resilient.clone();
```

Behaviour:

* Starts optimistic (`live = true`).
* On the first `DataError::Network`, flips `live` to false and serves from memory.
* HTTP 403/500 are **not** transport failures: they propagate so the optimistic
  layer can roll back.
* `retry_remote()` re-arms the remote; the next query hits the backend.

## Writing an in-memory provider

The demo's provider (`examples/crm-shared/src/lib.rs`) is a good template: one
`TypedStore<T>` per resource behind `RwLock<Vec<T>>`, with generic
`paginate()` that uses `T::columns()` for search/sort and `T::field_value()` for
projection.

```rust
#[async_trait(?Send)]
impl DataProvider for MemoryDataProvider {
    async fn get_list_raw(&self, resource: &str, params: GetListParams)
        -> Result<GetListResult<serde_json::Value>, DataError>
    {
        Ok(self.store(resource)?.list(&params))
    }

    async fn update_raw(&self, resource: &str, id: &RecordId, payload: serde_json::Value)
        -> Result<serde_json::Value, DataError>
    {
        self.check_chaos()?;                 // test hook
        self.store(resource)?.update(id, payload)
    }

    // …create/get/delete/batch
}
```

## Query parameters

```rust
pub struct GetListParams {
    pub pagination: Pagination,  // page (1-based), per_page
    pub sort: Option<Sort>,      // field + Asc/Desc
    pub filter: QueryFilter,     // search + structured fields
}
```

Build them fluently:

```rust
let params = GetListParams::default()
    .with_page(2)
    .with_per_page(50)
    .with_search("acme")
    .with_sort(Some(Sort::desc("id")));
```

`Pagination::offset()` returns the zero-based row offset.

## Registering the provider

```rust
provide_context(provider);   // SharedProvider
provide_context(query_client);
```

`use_list` and `resource_page` look these up with `expect_context`, so a missing
provider is a clear runtime panic at page mount, not a silent empty grid.

---

Next: [Forms & validation →](forms-and-validation.md)
