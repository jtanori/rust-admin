# Rust-Admin

**A pure-Rust, WebAssembly administration framework.** Leptos for fine-grained reactivity, Axum for a type-safe backend, `#[derive(AdminResource)]` for the boring parts, and shadcn/ui aesthetics throughout.

> No JavaScript framework. No VDOM diffing. No N+1 waterfalls. One language from the database to the DOM.

---

## What's in the box

15 crates, 2 example applications, one workspace:

| Crate | Responsibility |
| :--- | :--- |
| `admin-core` | `DataProvider` contract, resource metadata, RBAC/ABAC policies, RFC 4180 CSV import **and** export, aggregation, exact calendar math, revision diffs, smart query DSL, DFS tree flattening, SSE wire types |
| `admin-guesser` | Data-only JSON sample inference, runtime resource descriptors, and read-only-by-default view projections |
| `admin-macros` | `#[derive(AdminResource)]` — columns, validation, reflection, in-place mutation, Kanban metadata, generated Leptos forms and page components |
| `admin-forms` | Headless reactive form state, dirty/touched tracking, field-level validation |
| `admin-query` | Stale-while-revalidate cache, 0 ms optimistic mutations with atomic rollback, foreign-key `DataLoader` batching |
| `admin-ui` | shadcn-style primitives: button, badge, input, select, sheet, dialog, toast, command palette, app shell, login, audit drawer, bulk toolbar, Kanban, saved views, revision timeline, presence, wizard, upload zone, reference field, CSV import dialog, first-run setup wizard, typed `_admin` client |
| `admin-grid` | Virtual windowing math, bulk selection, 100k-row data grid, spreadsheet inline editing, virtualized tree grid, real footer aggregates, density and column visibility |
| `admin-leptos` | `use_list`, `AuthController`, `AuditController`, `UndoRedoController`, live SSE feed, global shortcuts, `resource_page::<T>()` |
| `admin-rest` | `RestDataProvider` (gloo-net) with RBAC + chaos headers, plus `ResilientDataProvider` (REST with in-memory fallback) |
| `admin-axum` | Drop-in CRUD + batch + `/many` endpoints for any `AdminResource`, server-side session auth, `/api/_admin` setup + connection control plane, SSE broadcast |
| `admin-auth` | Argon2id password hashing, HMAC-SHA256 session tokens, first-run bootstrap, user + auth-event stores |
| `admin-db` | `StorageBackend<T>` over in-memory, SQLite and PostgreSQL, connection registry with real probes and live backend switching |
| `admin-sqlx` | SQL-injection-proof `QueryBuilder` statements for PostgreSQL and SQLite (column whitelisting), plus MongoDB/Firestore query translators |
| `admin-dashboard` | Pure-Rust SVG area charts, sparklines, KPI cards, distribution bars |
| `admin-cli` | `cargo admin new resource <Name>` scaffolding, plus `cargo admin infer` codegen from samples, OpenAPI, or a live API |

Examples:

* **`examples/crm-shared`** — the four resource models (`Customer`, `Product`, `Order`, `Category`) plus an in-memory provider. Single source of truth for both binaries.
* **`examples/crm-server`** — Axum server seeding 160,000 records on `:3000`, with SSE.
* **`examples/crm-demo`** — the Leptos/WASM workspace on `:8080`.

---

## Quick start

```bash
# 0. prerequisites (Rust 1.99+ is pinned in rust-toolchain.toml)
rustup target add wasm32-unknown-unknown
cargo install --locked trunk          # or grab a prebuilt binary

# 1. assets
cd examples/crm-demo && npm install && cd ../..

# 2. backend (:3000) — 160k seeded rows + SSE (release: the debug build is
#    ~30x slower to serialize 100k rows)
cargo run --release -p crm-server

# 3. frontend (:8080), in a second terminal
cd examples/crm-demo && trunk serve --open
```

For the restricted Arena/E2B sandbox (no Rust preinstalled and crates.io
blocked), **skip both commands in step 0** (`rustup target add` and `cargo
install --locked trunk`). Run `eval "$(./scripts/bootstrap_rust_npm.sh --env)"`
from the repository root in each terminal session, including the second
terminal below: `eval` updates only that shell's `PATH`. The bootstrap installs
Rust and the wasm target from npm, then fetches vendored crates and prebuilt CLI
tools from `sandbox-vendor` when published. `trunk` is available only when that
branch includes `bin.tar.gz`. See [Rust in the agent
sandbox](docs/src/recipes/agent-sandbox-toolchain.md) for full provisioning and
offline verification steps.

Or run both with `./scripts/dev.sh`, and the full gate with `./scripts/verify.sh`.

The frontend talks to `http://127.0.0.1:3000/api`. If the backend is not running it
**automatically falls back** to an in-memory dataset and the telemetry bar shows
`In-memory fallback` instead of `Axum REST · :3000`.

By default the demo runs with `AuthMode::DevelopmentHeader`, so the RBAC
switcher in the command palette works without accounts. Start the backend with
`ADMIN_SESSION_SECRET` (32+ bytes) to switch it to real session auth: the UI
then discovers the mode at boot and shows a real bootstrap/login form with an
`HttpOnly` session cookie, and the RBAC switcher is hidden. Session auth
(`secure_auth` + `session_cors`) is what production uses; see
[Authentication & sessions](docs/src/enterprise/authentication.md).

### What to try

1. **⌘K / Ctrl+K** — command palette: jump between resources, switch RBAC role, toggle chaos mode.
2. **Grid → Kanban → Tree** — three views of the same dataset (Kanban groups by `status`; Categories render as a hierarchy).
3. **Double-click a cell** — inline edit; `Enter` commits, `Escape` cancels, 0 ms optimistic.
4. **Select rows** — the floating bulk toolbar appears: bulk status update, CSV/JSON export, delete.
5. **Type a filter** — `status:Active amount:>5000 acme` (structured DSL + free text); save it as a view.
6. **Quick Edit** — slide-over form with live validation, revision history and audit logging.
7. **⌘Z / ⌘⇧Z** — time-travel undo/redo with compensating backend updates.
8. **Tick "Simulate HTTP 500"** — watch the optimistic row and the 5,000-row batch snap back atomically.
9. **⚙ View** — switch density (the grid re-measures), hide columns, and add real footer aggregates.
10. **⌘. / Ctrl+.** — toggle the measured Telemetry HUD: real rAF FPS/frame time, `performance.memory` when the browser exposes it (else `N/A`), SWR cache counters, and SSE connected/seq/lagged state.
11. **⬆ Import** — paste CSV, map headers to columns, watch read-only columns get refused, then create rows for real.
12. **Setup** — test/activate a database, create the first admin (session mode), review the RBAC matrix, reseed rows.
13. **Settings** — `/settings` (sidebar or `⌘K`): manage database connections (test, activate, add a profile) and workspace preferences (accent, density, mutation mode, locale, dark mode) on semantic `--ra-*` tokens.

---

## Architecture

```
┌────────────────────────────────────────────────────────────────────────────┐
│                         LEPTOS + WASM CLIENT                               │
│                                                                            │
│  AppShell ─ DashboardOverview ─ resource_page::<T>() ─ Sheet/Forms          │
│      │            │                     │                                  │
│      │            │        ┌────────────┴────────────┐                     │
│      │            │        │  virtual_data_grid<T>   │  Kanban / Tree      │
│      │            │        │  windowed DOM rows      │                     │
│      │            │        └────────────┬────────────┘                     │
│      │            │                     │                                  │
│      │        admin-dashboard      admin-query (SWR + optimistic)          │
│      └──────────────┬──────────────────┘                                   │
│                     ▼                                                      │
│             Arc<dyn DataProvider + Send + Sync>                            │
│                │                        │                                  │
│      ResilientDataProvider     MemoryDataProvider (fallback)               │
└────────────────┼───────────────────────────────────────────────────────────┘
                 │ HTTP  (+ x-admin-role, x-simulate-error)
                 │ SSE   (/api/events/live-stream)
┌────────────────┼───────────────────────────────────────────────────────────┐
│                ▼                    AXUM BACKEND                            │
│   AdminAxumRouter::register_resource(seed)                                 │
│     GET    /api/{res}              search · sort · paginate                │
│     GET    /api/{res}/many?ids=    N+1 batching                            │
│     POST   /api/{res}/batch-update · /batch-delete                         │
│     GET    /api/{res}/{id} · PUT · DELETE                                  │
│     GET    /api/events/live-stream                                         │
│                                                                            │
│   admin-sqlx: parameterized QueryBuilder for PostgreSQL / SQLite           │
└────────────────────────────────────────────────────────────────────────────┘
```

### The one-line page

```rust
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, AdminResource)]
#[admin(resource = "invoices", label = "Invoices", icon = "▤", kanban = "status", sum = "amount")]
pub struct Invoice {
    #[admin(id, readonly, label = "ID", sortable)]
    pub id: u64,

    #[admin(label = "Title", required, min_length = 3, sortable, searchable)]
    pub title: String,

    #[admin(label = "Amount", required, sortable)]
    pub amount: f64,

    #[admin(label = "Status", sortable, select = "Draft:Draft,Sent:Sent,Paid:Paid")]
    pub status: String,
}
```

That single struct produces:

* `AdminResource` metadata (`RESOURCE_NAME`, `columns()`, `field_value()`, `set_field_value()`, `editable_select_fields()`, `kanban_group_field()`, `kanban_sum_field()`, `parent_id()`).
* `Invoice::validate_resource(&self)` with the `required` / `min_length` / `select` rules.
* `<InvoiceGeneratedForm form=… />` — reactive inputs wired to `FormContext`.
* `impl AdminResourceView` — validation + form rendering for the generic page.
* `<InvoicePage />` — the complete CRUD workspace.

```rust
view! { <InvoicePage /> }
```

---

## Performance

Measured on this workspace, Apple silicon, `--release`:

| Metric | Result | Where |
| :--- | :--- | :--- |
| CSV export, 5,000 rows (345 KB, UTF-8 BOM) | **5.9 ms** (~1.2 µs/row) | `crates/admin-core/tests/export_bench.rs` |
| CSV export, 100,000 rows (7.0 MB) | **171 ms** | same |
| Mounted DOM rows at 100,000 records | **18** (`ceil(540/48) + 6` overscan) | `admin-grid::virtualizer` tests |
| Optimistic mutation latency | **0 ms** UI update, network in background | `admin-query` snapshot/rollback |
| Batch update of 5,000 rows | one in-place pass + one request | `resource_page` |
| Release bundle (`trunk build --release`) | **5.9 MB** raw wasm · **897 KB** gzip · **504 KB** brotli | `examples/crm-demo/dist` |
| JS glue + CSS | 8.1 KB + 6.7 KB gzip | same |

Structural guarantees (unit-tested, not benchmarked):

* The grid mounts `visible_rows + 2 × overscan` `<tr>` nodes regardless of dataset size — scrolling past the end clamps instead of panicking.
* CSV escaping follows RFC 4180 exactly: quotes, commas, CR/LF and embedded quotes are covered by tests.
* Every SQL statement binds values; column identifiers are whitelisted against `T::columns()`.

Run the benchmarks yourself:

```bash
cargo test --release -p admin-core --test export_bench -- --nocapture
```

---

## React-Admin parity

| React-Admin feature | Rust-Admin equivalent |
| :--- | :--- |
| `<Datagrid>` | `virtual_data_grid::<T>()` (100k+ rows, inline editing) |
| `<Edit>` / `<Create>` drawers | `Sheet` + generated `<TGeneratedForm>` |
| `ra-rbac` | `EnterprisePolicy<T>` — field masks, row predicates, `Role::{Admin,Editor,Viewer}` |
| `ra-editable-datagrid` | Double-click cells, `Enter`/`Tab` commit, `Escape` cancel |
| `ra-history` | `compute_record_diff` + `RevisionTimeline<T>` + 1-click revert |
| `ra-realtime` | Axum SSE `EntityDelta` stream + `LiveFeed` |
| `ra-preferences` | `ParsedSmartQuery` DSL + `SavedViewsBar` (`localStorage`) |
| `ra-kanban` | `kanban_board::<T>()` grouped by any `#[admin(select)]` field |
| `ra-tree` | `HierarchicalResource` + `virtual_tree_grid::<T>()` |
| `ra-form-layout` | `WizardForm`, `TabbedForm` |
| `ra-relationships` | `DataLoader<T>` + `reference_field` (batched, no N+1) |
| `ra-enterprise` bulk actions | `BulkActionToolbar` + `/batch-update` + `/batch-delete` |
| CLI scaffolding | `cargo admin new resource Invoice --fields "…"` |
| Codegen from data | `cargo admin infer resource Invoice --sample rows.json --dry-run` |

---

## The CLI

```bash
cargo run -p admin-cli -- new resource Invoice \
  --fields "title:string:required:searchable:sortable,amount:f64:sortable,status:select(Draft,Sent,Paid,Overdue),customer_email:string:required:searchable" \
  --icon "🧾" \
  --dry-run
```

Drop `--dry-run` to patch three files through stable anchors:

```
✓ Shared models (examples/crm-shared/src/lib.rs)
   + Added `Invoice` model with generated validation and mock data
✓ Axum backend (examples/crm-server/src/main.rs)
   + Seeded 150 `Invoices` records
   + Mounted `/api/invoices` REST endpoints
✓ Leptos WASM app (examples/crm-demo/src/main.rs)
   + Added sidebar entry: `Invoices`
   + Added route `/invoices`
   + Registered ⌘K command: `Go to Invoices`
```

Re-running the command is a no-op (idempotent, tested).

---

## Testing

```bash
cargo test --workspace                 # 80+ unit + integration tests
cargo clippy --workspace --all-targets -- -D warnings
cargo check --target wasm32-unknown-unknown -p crm-demo
cd examples/crm-demo && trunk build --release
```

Backend smoke test:

```bash
curl -s 'localhost:3000/api/customers?page=1&per_page=3&search=Wayne&sort_field=id&sort_order=Desc'
curl -s -X POST localhost:3000/api/customers/batch-update \
  -H 'content-type: application/json' -H 'x-admin-role: Editor' \
  -d '{"ids":[1,2],"field":"status","value":"Inactive"}'
curl -sN localhost:3000/api/events/live-stream
```

---

## Deviations from the phase documents

The original 15-phase design documents were written as a narrative. A few
constructs cannot compile as printed; the workspace keeps every public API name
and fixes the mechanics:

1. **`DataProvider` is dyn-compatible.** Generic async methods (`get_list<T>`) are
   not object safe, so the trait exchanges JSON (`get_list_raw`) and the typed
   ergonomics live on the blanket `DataProviderExt` extension trait. Call sites
   still read `provider.get_list::<Customer>(…)`.
2. **Leptos 0.8 requires `Send + Sync`** for `Callback`, `ChildrenFn` and derived
   signals. Providers and the query cache therefore use `Arc` + `RwLock`/`Mutex`
   instead of `Rc` + `RefCell` (`SharedProvider = Arc<dyn DataProvider + Send + Sync>`).
3. **Macros run on syn 2.** Attribute parsing uses `parse_nested_meta`; generated
   forms are type-aware (`String`, `u64`, `f64`, `bool`, `select`) rather than
   assuming `.to_string()`/`.into()` on every field.
4. **`Sheet`/`AuditDrawer` take `ChildrenFn`** so the panel can re-render when it opens.
5. **`EntityDelta` is a flat struct** (`{"resource","type","id","payload"}`), not an
   externally tagged enum, because the client reads `value["type"]`.
6. **HTTP status errors are `DataError::Custom`**, transport failures are
   `DataError::Network`. That distinction is what lets `ResilientDataProvider`
   fall back to memory on a dead server while still surfacing 403/500 for
   optimistic rollback.
7. **One canonical error type** (`DataError`) and one module layout; the 011–014
   fragments (`AdminError`, `traits.rs`, `rbac.rs` overloads) were reconciled here.
8. **No `leptos_router`.** Views are a signal-driven registry with stable anchors,
   which is what the CLI patches; the URL hash is not used to avoid a second
   source of truth.
9. **`crm-shared`** replaces the duplicated models from the docs, so the server and
   the browser cannot drift.
10. **`admin-sqlx` ships the query builders and tests**, not a bundled live
    database; the demo runs on the Axum in-memory store.
11. **The demo falls back to memory** when the backend is unreachable (the docs
    assumed a running server).

---

## Documentation site

The full guide lives in [`docs/src`](docs/src/SUMMARY.md) and builds with mdBook:

```bash
cargo install mdbook
mdbook serve docs
```

Start with:

* [Overview](docs/src/introduction/overview.md)
* [Quickstart](docs/src/introduction/quickstart.md)
* [Architecture](docs/src/introduction/architecture.md)

## License

MIT.
