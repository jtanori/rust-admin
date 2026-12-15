# Kanban & trees

Two alternative projections of the same dataset, selectable at runtime from the
Grid / Kanban / Tree toggle.

## Kanban

Any resource with a `#[admin(select = "…")]` field can render as a board.

```rust
#[admin(resource = "orders", label = "Orders", icon = "▤", kanban = "status", sum = "total_amount")]
pub struct Order { /* … */ }
```

* `kanban` picks the grouping field (defaults to the first select field).
* `sum` picks the numeric field rolled up in each column header. Currency strings
  like `"$4,800.00"` are parsed after stripping `$`, `#`, `€`, `£` and commas.

```rust
kanban_board::<Order>(
    filtered_rows,                    // Signal<Vec<Order>>
    Signal::derive(move || "status".to_string()),
    Some("total_amount"),
    can_edit,
    Callback::new(move |(id, field, value)| { /* same commit path as the grid */ }),
    Callback::new(move |record| set_editing.set(Some(record))),
)
```

### Drag and drop

Cards use HTML5 drag events:

| Event | Behaviour |
| :--- | :--- |
| `dragstart` | stores the `RecordId` (and sets `text/plain` for Firefox) |
| `dragover` | `preventDefault()` + highlights the target column |
| `drop` | commits `(id, group_field, column_value)` |
| `dragleave` | clears the highlight |

The commit is optimistic: the card moves immediately, the `PUT` happens in the
background, and a 403/500 snaps it back and logs an audit event.

Columns are computed from `T::editable_select_fields()`, so renaming an option is
a one-line change in the struct.

> **⚡ Performance note:** the board renders every card in the selected column, not
> a window. It is designed for grouping views of a few hundred rows. Use the grid
> for 100k-row scanning.

## Trees

### Declaring a hierarchy

```rust
#[admin(parent, hidden)]
pub parent_id: Option<u64>,
```

The macro implements `AdminResource::parent_id` (and every `AdminResource` gets a
blanket `HierarchicalResource` impl), so no extra trait implementation is needed.

Supported parent shapes:

* `Option<u64>` / `Option<String>` → `Some(id)` is a child, `None` is a root.
* `u64` → `0` is a root.
* `String` → empty is a root.

### Flattening

```rust
pub fn flatten_visible_tree<T: HierarchicalResource>(
    items: &[T],
    expanded_ids: &HashSet<RecordId>,
) -> Vec<FlattenedTreeNode<T>>
```

Algorithm:

1. Build `children_map: HashMap<Option<RecordId>, Vec<&T>>`, treating unknown
   parents as `None` (so orphans still render as roots).
2. DFS from `None`, pushing each node with its `depth`.
3. Recurse only when the node's id is in `expanded_ids`.
4. Track a `visited` set, so cyclic data cannot hang the UI.

The output is contiguous, which means the virtualizer can scroll a hierarchy of
100,000 nodes at the same frame rate as a flat table.

### Rendering

```rust
let expanded = RwSignal::new(HashSet::<RecordId>::new());

virtual_tree_grid::<Category>(
    rows,
    selection,
    on_edit_row,
    expanded,
    520.0,
    44.0,
    6,
)
```

The first column shows an indentation (`depth * 16px`), a `▸`/`▾` toggle when the
node has children, and the child count. `Collapse all` clears the expanded set.

### Useful helpers

```rust
// every descendant of a node (cascade selection)
let ids = admin_core::descendant_ids(&categories, &root_id);

// pixels of indentation for a node
let px = node.indent_px(16.0);
```

## Choosing a view

| Dataset | Recommended |
| :--- | :--- |
| > 5,000 rows, scanning/sorting | Grid |
| Workflow states, < 1,000 cards | Kanban |
| Self-referential parent/child | Tree |
| Mixed | Let the user toggle; `resource_page` already does |

All three share `filtered_rows`, selection and the commit callback, so switching
views preserves the filter and the audit trail.

---

Next: [Bulk actions & export →](bulk-actions-and-export.md)
