# Virtual data grid

The grid renders 100,000+ rows by mounting **18** of them.

## The windowing math

```rust
pub fn calculate_virtual_window(
    total_items: usize,
    scroll_top: f64,
    viewport_height: f64,
    row_height: f64,
    overscan: usize,
    detail: Option<(usize, f64)>,
) -> VirtualMetrics
```

```
raw_start        = floor(scroll_top / row_height)
visible_rows     = ceil(viewport_height / row_height)
start_index      = max(0, raw_start - overscan)
end_index        = min(total_items, raw_start + visible_rows + overscan)

top_spacer_px    = start_index * row_height
bottom_spacer_px = (total_items - end_index) * row_height
visible_count    = end_index - start_index
```

With a 540 px viewport, 48 px rows and 6 overscan, that is
`ceil(540/48) + 6 = 18` mounted `<tr>` elements — at 100 rows *and* at 100,000.

The spacers are real table rows with an explicit height, so the browser's
scrollbar stays proportional to the full dataset while only the slice exists in
the DOM.

> **💡 Why spacers instead of `transform`?** Table layout keeps sticky headers,
> column sizing and screen-reader semantics for free. Transform-based virtual
> scroll requires re-implementing all three.

## Using the grid

```rust
use admin_grid::{virtual_data_grid, CellSaveRequest, SelectionController};

let selection = SelectionController::new();

view! {
    {virtual_data_grid::<Customer>(
        filtered_rows,                          // Signal<Vec<Customer>>
        Signal::derive(move || sorts.get()),    // Signal<Vec<Sort>> — priority chain
        Callback::new(move |next| set_sorts.set(next)),
        Callback::new(move |record| set_editing.set(Some(record))),
        Signal::derive(move || auth.role.get().can_edit()),
        Signal::derive(move || loading.get()),
        Signal::derive(move || auth.role.get()),
        selection,
        Callback::new(move |request: CellSaveRequest| {
            let CellSaveRequest {
                record_id,
                column,
                value,
                previous_value: _,
                complete,
            } = request;
            // Optimistically apply `value`, persist it, then call
            // `complete.run(Ok(()))` or `complete.run(Err(message))` once.
            let _ = (record_id, column, value, complete);
        }),
        540.0,                                  // viewport_height
        48.0,                                   // row_height
        6,                                      // overscan
        Signal::derive(move || HashMap::new()), // aggregations
        Signal::derive(move || hidden.get()),   // hidden_columns
        column_layout,                          // RwSignal<ColumnLayout>
        Signal::derive(move || GridDensity::Standard),
        None,                                   // detail_renderer
    )}
}
```

> **Migration (multi-sort + column controls):** the sort argument is now
> `Signal<Vec<Sort>>` (the full priority chain) with a matching
> `Callback<Vec<Sort>>`, and `column_layout: RwSignal<ColumnLayout>` is
> required — it carries display order, pinned keys and pixel widths and
> should be persisted through `WorkspacePreferences`. A host app that only
> ever uses one sort key can keep a one-element vector; there is no separate
> single-sort signature.

Signals drive everything: sorting, selection, editing state and permissions.
Changing `filtered_rows` re-computes the window; scrolling only updates
`scroll_top`.

## Sorting

A plain header click **replaces** the chain with that column and cycles it
**Asc → Desc → off**; **Shift+click** appends the column as a secondary key
(advances it to `Desc`, then removes it) while the earlier keys stay put —
the header shows the priority as a numbered badge (`↑1`, `↓2`):

```rust
next_sort_chain(&current, key, /* additive */ false) // plain click
next_sort_chain(&current, key, /* additive */ true)  // Shift+click
```

The chain travels to the server as repeated `sort=<field>:<asc|desc>` pairs
in priority order (published as an OpenAPI array with `maxItems: 64`), and
the grid refuses to grow a chain past that bound.

The grid only emits a request; the provider decides how to sort. The Axum backend
uses a numeric-aware comparator, so `"$1,200.00"` sorts above `"$900.00"`.

## Selection

`SelectionController` stores a `HashSet<RecordId>`:

```rust
selection.toggle(id);            // checkbox
selection.select_all(ids);       // header checkbox / bulk "select N"
selection.count();
selection.ids();                 // Vec<RecordId>
selection.snapshot();            // HashSet for undo
selection.restore(snapshot);
```

Checking the header selects every filtered row (the demo caps "select all" at
5,000 in the bulk toolbar to keep renders predictable). Selection is O(1) per
row regardless of dataset size.

## Inline editing

Double-click a cell that is writable for the current role and row. The derive
macro emits `AdminResource::field_types()` (including hidden fields) and
`AdminResource::validate_field_value(&row, key, value)`; hand-written resources
default to text columns and accept writes, and the grid falls back to
`editable_select_fields()` (then `Text`) when field types are not provided.

### Typed editors

| `FieldType` | Editor |
| :--- | :--- |
| `Text` | text `<input>` |
| `Reference` | text `<input>` for the scalar ID/string |
| `Email` | `<input type="email">` |
| `Number` | `<input type="number" step="any">` |
| `Date` | `<input type="date">` |
| `Boolean` | `<select>` with `true` / `false` |
| `NullableBoolean` | `<select>` with empty / `true` / `false` |
| `Select` | `<select>` from `SelectFieldMeta::options` |
| `StringList`, `Unsupported` | not editable inline (edit in the form sheet) |

`ColumnDef::readonly`, hidden columns, `FieldPermission::ReadWrite`,
row-level `can_mutate_row`, and `can_edit` all gate whether a cell can open an
editor or be traversed to.

### Keyboard matrix

| Key | Action |
| :--- | :--- |
| `Enter` | validate + commit, close optimistically, move down |
| `Tab` / `Shift+Tab` | validate + commit, move to the next / previous editable cell (wraps across rows) |
| `ArrowUp` / `ArrowDown` | in text/number/email/date/reference inputs: validate + commit and stay in the column, skipping non-editable rows; stop at edges |
| `ArrowLeft` / `ArrowRight` | native caret movement in text inputs; select/boolean controls keep native arrow behavior |
| `Escape` | cancel: discard draft and any inline error, never save |
| blur | commit once (matching spreadsheet behavior); a session already consumed by `Enter`/`Tab` ignores the follow-up blur |
| change | `<select>` controls commit immediately via change; blur is a no-op |

Unchanged drafts close/move without calling the provider. On commit the editor
closes optimistically and the cell shows a subtle pending indicator until the
host completes the request.

### `CellSaveRequest` contract

```rust
pub struct CellSaveRequest {
    pub record_id: RecordId,
    pub column: &'static str,
    pub value: String,
    pub previous_value: String,
    pub complete: Callback<Result<(), String>>,
}
```

`ResourcePage` wires `on_cell_save` into its optimistic inline-edit path:

1. Run `T::validate_field_value` locally before emitting `CellSaveRequest`; a
   validation failure keeps the editor open, marks the input
   `aria-invalid="true"`, links the `role="alert"` popover with
   `aria-describedby`, and preserves the draft.
2. Record the before/after row pair and apply `T::set_field_value`.
3. Update the query cache optimistically.
4. Call `provider.update::<T>(…)`.
5. On success, log one `AuditAction::InlineEdit` / `AuditStatus::Committed`
   entry, bump the cache, settle undo, and call `complete.run(Ok(()))`.
6. On failure, restore the optimistic row, roll back the cache, log the error,
   and call `complete.run(Err(message))`.

The host must call `complete` **exactly once** for every request (including
early returns such as an already-pending record); the callback is
disposal-safe and late/duplicate completions are ignored by the grid's token
and session-generation guards. Grid pending/save/stale transitions live in the
DOM-free `admin_grid::editing::InlineEditingModel` so they can be tested without
a browser.

### Errors, stale records, and retry

* **Local validation / stale errors** appear in an anchored `role="alert"`
  popover under the still-open editor. Changing the draft clears the error;
  `Escape` cancels. A stale error (the record disappeared or the field value
  changed externally since editing began) does not call the provider and offers
  **Retry**, which re-snapshots the row value and re-validates before saving.
* **Provider failures** close the editor (after optimistic close) and leave a
  red error affordance with a popover showing the message and preserved draft.
  **Retry** reopens the editor prefilled with that draft; **Dismiss** clears the
  error. Starting a newer edit on the same cell keeps the newer input and never
  gets clobbered by a late completion for an older token.
* Concurrent writes are guarded per record/epoch; duplicate submissions for the
  same token are ignored, and a newer save token supersedes an older one.

Because the grid is virtualized, committing a cell never re-renders rows outside
the window.

## RBAC inside the grid

The grid asks `EnterprisePolicy::<T>::field_permission(role, key)` for every cell:

* `ReadWrite` → editable with the typed editor for its `FieldType`.
* `ReadOnly` → visible, not editable.
* `Masked` → `•••` via `mask_sensitive_value` (emails keep the domain).
* `Hidden` → an em dash.

Row-level predicates run before an edit starts, so an Editor cannot modify a
`Locked` row or an amount above the approval threshold.

## Sorting and column controls

Header clicks sort the list. A plain click replaces the sort with that
column and cycles it **asc → desc → off**; **Shift+click** adds the column
to a multi-sort chain — the header shows the priority as a numbered badge
next to the arrow (`↑1`, `↓2`), and later keys only break ties of earlier
ones. The chain travels as repeated `sort=<field>:<asc|desc>` query pairs
(see [data provider](../core-concepts/data-provider.md)) and is applied
before pagination by `apply_list_query`, so every backend agrees.

Column presentation persists per resource in `WorkspacePreferences`
(`ResourceUiConfig` → `ColumnLayout`):

* **Reorder** — `‹` / `›` buttons per column in the column picker move the
  column through the display order (pinned columns stay put until unpinned).
* **Resize** — drag the right edge of a header cell; the width is stored in
  `ColumnLayout.widths` and applied inline to the header, body and footer
  cells of that column.
* **Pin** — 📌 freezes a column to the left edge (`position: sticky` on the
  header, body and footer cells, offsets measured from the fixed expand /
  select columns). Pinning assigns an explicit width so later pins line up
  exactly; unpinning keeps the width.
* **Hide** — the existing checkbox hides columns; every `colspan` (spacers,
  empty state, expanded detail row) counts **visible** columns only, so the
  table stays aligned while columns are hidden.

## Row detail expansion

The `▸` toggle on every row expands one inline detail row (one at a time, so
the window stays predictable). By default it renders an RBAC-safe field
summary — hidden fields become `—`, masked fields go through
`mask_sensitive_value`.

A host app can replace the body with its own renderer — for example a
master-detail child sub-table fetched through `get_many_reference`:

```rust
provide_context(DetailRenderer::<Customer> {
    render: Callback::new(|(customer, _role)| customer_orders_detail(customer)),
    height_px: 340.0,   // estimated body height, see below
});
```

`resource_page` picks the renderer up from context and passes it to
`virtual_data_grid`; without one, the default `<dl>` summary is used.

**Scroll accuracy.** The expanded row adds real height to the content, so the
virtualizer's windowing math takes the detail as `Some((row_index, height))`
and keeps the invariant `top spacer + mounted rows + mounted detail + bottom
spacer = content height`. `height_px` is the **body** estimate: the grid adds
a fixed 52px shell for the record-id header and cell padding, so a body of
`340` occupies `392` px of content. Both numbers are estimates on purpose —
the virtualizer is pure math and never measures the DOM (the default `<dl>`
body reserves one 34px row per column — the conservative bound for narrow
viewports that stack fields — and the mounted body carries a matching
`min-height`, so short content never shifts the rows below it).

## Tree grid

```rust
virtual_tree_grid::<Category>(
    rows,
    selection,
    on_edit_row,
    expanded_ids,      // RwSignal<HashSet<RecordId>>
    520.0,
    44.0,
    6,
)
```

`flatten_visible_tree` performs a DFS over a `children_map`, emits only the
children of expanded nodes, and guards against cycles with a visited set. The
result is a flat `Vec<FlattenedTreeNode<T>>` with `depth`, `has_children` and
`child_count`, which the same virtualization math then windows.

## Performance rules

1. **Keep `row_height` fixed.** Variable heights require a measurement pass.
2. **Do not render per-row closures that read global signals.** Read them once in
   the page and pass derived signals down.
3. **Cap "select all".** Selecting 100,000 IDs is fine for the `HashSet`, but the
   bulk toolbar and exports become slow; the demo caps at 5,000.
4. **Virtualize the data, not the truth.** The full `Vec<T>` stays in memory; only
   the DOM is windowed.

---

Next: [Kanban & trees →](kanban-and-trees.md)
