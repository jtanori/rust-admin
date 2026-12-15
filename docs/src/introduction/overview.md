# Rust-Admin

**One language from the database to the DOM.**

Rust-Admin is a pure-Rust administration framework. The backend is Axum; the
frontend is Leptos compiled to WebAssembly. There is no JavaScript framework, no
virtual DOM and no serialization boundary you have to hand-write: the same
structs describe the database rows, the REST payloads, the table columns and the
generated forms.

```rust
#[derive(Clone, PartialEq, Serialize, Deserialize, AdminResource)]
#[admin(resource = "invoices", label = "Invoices", icon = "▤", sum = "amount")]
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

`<InvoicePage />` now renders a virtualized table, a Kanban board, a tree view, a
slide-over editor with live validation, bulk actions, CSV/JSON export, optimistic
mutations, revision history and audit logging.

---

## Why not a JavaScript admin panel?

| Concern | Typical JS admin | Rust-Admin |
| :--- | :--- | :--- |
| Rendering | VDOM diffing on every keystroke | Fine-grained signals; only the changed node updates |
| 100k rows | DOM saturation, frame drops | 18 mounted `<tr>` nodes at 100k rows |
| Type safety | Runtime `undefined` errors | Compile-time checked fields, columns, forms |
| Mutations | Server roundtrip before the UI moves | 0 ms optimistic apply, atomic rollback |
| Backend | Hand-written REST endpoints | `register_resource(seed)` per resource |
| Bundle | Several JS chunks | One `.wasm` module |

> **💡 Design principle:** the framework is headless first. `admin-core` has zero UI
> dependencies, so validators, exporters, policies and query parsing are testable
> with `cargo test` on the host, without a browser.

---

## The mental model

```
struct + #[admin(...)]  ──►  AdminResource (columns, reflection, validation)
                              │
                     ┌────────┴─────────┐
                     ▼                  ▼
             <TGeneratedForm/>    virtual_data_grid<T>
                     │                  │
                     └────────┬─────────┘
                              ▼
                     resource_page::<T>()
                              │
                              ▼
              DataProvider (REST or in-memory)
                              │
                              ▼
                Axum: list / many / batch / SSE
```

Everything is driven by three traits:

* [`AdminResource`](../core-concepts/admin-resource-macro.md) — describes a row:
  identity, columns, string projection, in-place mutation, select metadata,
  parent pointer and Kanban grouping.
* [`DataProvider`](../core-concepts/data-provider.md) — describes where rows live:
  REST, GraphQL, SQLx, or an in-memory `Vec`.
* [`AdminResourceView`](../core-concepts/forms-and-validation.md) — binds a resource
  to a form renderer and a validator, which is what makes `resource_page::<T>()`
  possible.

---

## Feature tour

* **Views** — virtual grid, spreadsheet inline editing, Kanban, hierarchical tree,
  wizard/tabbed forms.
* **Data** — SWR cache with request coalescing, optimistic mutations with snapshot
  rollback, foreign-key `DataLoader` that removes N+1 requests.
* **Enterprise** — field masking and row-level predicates, Git-style revision
  diffs with point-in-time revert, SSE live updates, collaborative row locks.
* **UX** — ⌘K command palette, structured filter DSL (`status:Active amount:>5000`),
  saved views, global ⌘Z/⌘⇧Z time-travel undo, toast stack, dark mode.
* **Backend** — one-line Axum CRUD router, RBAC header guard, chaos injection for
  testing rollbacks, SQL-injection-proof SQLx builders.
* **Tooling** — `cargo admin new resource Invoice` scaffolds shared models, server
  routes and frontend wiring idempotently.

---

## What is *not* included

Rust-Admin is a framework, not a hosted product. There is no built-in
authentication provider (the demo uses three personas and a role header), no
migration tool (use `sqlx-cli`), and no bundled component marketplace. Those are
deliberate seams: implement `DataProvider` for your storage, wrap `AdminAxumRouter`
for your auth extractor, and own the components in `admin-ui`.

---

## Next

* [Quickstart](quickstart.md) — running the demo in two terminals.
* [Architecture](architecture.md) — the crate map and data flow.
