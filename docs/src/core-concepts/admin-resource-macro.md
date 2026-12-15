# The `AdminResource` macro

`#[derive(AdminResource)]` turns a plain struct into a complete admin resource.
It is the only macro in the framework, and everything else — grids, forms,
Kanban, exports, REST routes — is driven by the metadata it generates.

```rust
use admin_leptos::AdminResource;
use serde::{Deserialize, Serialize};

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

## Struct-level attributes

| Attribute | Required | Effect |
| :--- | :--- | :--- |
| `resource = "…"` | no | URL segment and `RESOURCE_NAME`. Defaults to the lowercased struct name + `s`. |
| `label = "…"` | no | Human label used by the sidebar, page title and toasts. |
| `icon = "…"` | no | Glyph rendered in the sidebar (`"♙"`, `"□"`, `"▤"`, …). |
| `kanban = "…"` | no | Overrides which select field groups Kanban columns. |
| `sum = "…"` | no | Numeric field summed in Kanban column headers (currency strings are parsed). |

## Field-level attributes

| Attribute | Applies to | Effect |
| :--- | :--- | :--- |
| `id` | identity field | Implies `readonly`; used by `record_id()`. |
| `readonly` | any | Excluded from generated forms; still a grid column. |
| `required` | `String`-like | Adds a non-empty validation rule. |
| `min_length = N` | `String`-like | Adds a character-count rule (Unicode-aware). |
| `input = "email"` | `String` | Renders `<input type="email">` and adds an email rule. |
| `select = "val:Label,…"` | `String` | Renders a `<select>`, a grid badge, bulk-action menu entry and Kanban grouping. |
| `label = "…"` | any | Column header and form label. Defaults to a humanized field name. |
| `sortable` | any | Clickable grid header. |
| `searchable` | any | Included in provider-side free-text search. |
| `hidden` | any | Removed from columns and forms (still reflected). |
| `parent` | `Option<T>` / `u64` | Marks the self-referential parent pointer for the tree view. |

> **🔒 Security invariant:** `searchable` and `sortable` are the *only* fields the
> Axum router and the SQL builder will accept for search/sort/ORDER BY. Unknown
> identifiers are ignored or rejected — the macro's metadata is the whitelist.

## What gets generated

For `Invoice` above, the macro emits five items:

### 1. `impl AdminResource`

```rust
impl AdminResource for Invoice {
    const RESOURCE_NAME: &'static str = "invoices";
    const RESOURCE_LABEL: &'static str = "Invoices";
    const RESOURCE_ICON: &'static str = "▤";

    fn record_id(&self) -> RecordId { /* id */ }
    fn columns() -> Vec<ColumnDef> { /* id, title, amount, status */ }
    fn field_value(&self, key: &str) -> String { /* string projection */ }
    fn set_field_value(&mut self, key: &str, value: &str) -> bool { /* typed parse */ }
    fn editable_select_fields() -> Vec<SelectFieldMeta> { /* status */ }
    fn kanban_group_field() -> Option<&'static str> { Some("status") }
    fn kanban_sum_field() -> Option<&'static str> { Some("amount") }
}
```

`set_field_value` is type-aware: `String` assigns directly, numeric fields use
`value.parse()` and return `false` on failure, `bool` accepts
`true/1/yes/on`. Unsupported types are simply not generated, so inline editing of
e.g. `Option<u64>` is disabled instead of producing nonsense.

### 2. `validate_resource`

```rust
impl Invoice {
    pub fn validate_resource(c: &Invoice) -> Result<(), FieldErrors> { … }
}
```

Each rule appends to a `ValidationCollector` keyed by field name, so a field can
report several problems at once.

### 3. `<InvoiceGeneratedForm />`

A reactive Leptos component that takes a `FormContext<Invoice>` and renders
`FormItem + Label + Input/Select + FormMessage` for every editable field. Each
input updates only its own field and re-runs that field's validation.

### 4. `impl AdminResourceView`

```rust
impl admin_leptos::AdminResourceView for Invoice {
    fn validate(record: &Self) -> Result<(), FieldErrors> { … }
    fn render_form(form: FormContext<Self>) -> AnyView { … }
}
```

This is the glue that makes `resource_page::<Invoice>()` — and therefore
`<InvoicePage />` — possible.

### 5. `<InvoicePage />`

A prop-free component wrapping the generic page:

```rust
view! { <InvoicePage /> }
```

## Generic actions need `PartialEq`, `Serialize`, `Deserialize`

The derive requires the struct to be `Clone + Send + Sync` (via `AdminResource`),
and `AdminResourceView` additionally requires `PartialEq + Serialize +
DeserializeOwned`. In practice:

```rust
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, AdminResource)]
```

`Default` is not required by the framework, but it is handy for `mock_sample`
seeds and for constructing records in tests.

## Hierarchies

```rust
#[derive(Clone, PartialEq, Serialize, Deserialize, AdminResource)]
#[admin(resource = "categories", label = "Categories", icon = "⊟")]
pub struct Category {
    #[admin(id, readonly, label = "ID", sortable)]
    pub id: u64,

    #[admin(label = "Name", required, sortable, searchable)]
    pub name: String,

    #[admin(parent, hidden)]
    pub parent_id: Option<u64>,

    #[admin(label = "Products", sortable)]
    pub product_count: u64,

    #[admin(label = "Status", sortable, select = "Active:Active,Archived:Archived")]
    pub status: String,
}
```

`parent_id` feeds `AdminResource::parent_id`, which every resource implements (the
default is `None`). `virtual_tree_grid::<Category>()` then flattens the hierarchy
with DFS in under a millisecond and virtualizes the result.

## Debugging the expansion

The macro crate has its own test that parses the generated tokens with `syn`:

```bash
cargo test -p admin-macros
```

If an attribute is mistyped, the error points at the derive. Unknown keys are
ignored, so a typo like `serachable` silently does nothing — prefer copying the
attribute names from the tables above.

---

Next: [The `DataProvider` contract →](data-provider.md)
