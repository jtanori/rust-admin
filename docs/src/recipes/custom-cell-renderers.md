# Custom cell renderers

The generic grid renders text and badges from `field_value`. Real apps need richer
cells: links, avatars, stacked name/email, money with colour, relation chips.

## Option 1: annotate the resource

Most needs are covered by metadata:

```rust
#[admin(label = "Email", input = "email")]
pub email: String,

#[admin(label = "Status", select = "Active:Active,Pending:Pending,Inactive:Inactive")]
pub status: String,   // renders as a badge
```

`field_value` decides the text; `is_badge` decides the presentation.

## Option 2: implement `field_value` with formatting

```rust
fn field_value(&self, key: &str) -> String {
    match key {
        "amount" => format!("${:.2}", self.amount),
        "created_at" => self.created_at.format("%Y-%m-%d").to_string(),
        _ => /* default */,
    }
}
```

This affects the grid, CSV export and revision diffs consistently — usually what
you want.

## Option 3: write your own grid

Copy the pattern from `admin-grid/src/data_grid.rs`; the windowing math is the only
part you must keep:

```rust
let metrics = Memo::new(move |_| calculate_virtual_window(
    rows.with(Vec::len), scroll_top.get(), 540.0, 48.0, 6, None,
));

view! {
    <div class="overflow-y-auto" style="height: 540px"
         on:scroll=move |ev| { /* set_scroll_top */ }>
        <table>
            <tbody>
                {move || {
                    let window = metrics.get();
                    rows.with(|all| all[window.start_index..window.end_index]
                        .iter()
                        .map(|row| view! {
                            <tr>
                                <td><Avatar name=row.name.clone() /></td>
                                <td>{row.status.clone()}</td>
                            </tr>
                        })
                        .collect_view())
                }}
            </tbody>
        </table>
    </div>
}
```

Do not mount `all.iter()` — the whole point is to render only the slice.

## Relational cells (N+1-free)

```rust
let companies = Arc::new(DataLoader::<Company>::new("companies", provider.clone()));

// inside a row:
reference_field(
    Signal::derive(move || RecordId::Number(row.company_id)),
    "Loading…",
    companies.clone(),
    |company: Company| view! {
        <span class="font-medium">{company.name}</span>
        <span class="text-xs text-zinc-400">{company.domain}</span>
    },
)
```

All visible rows share one batched request per tick and a local cache.

## File / image cells

```rust
<FileUploadZone
    accept="image/*"
    max_size_bytes=5_242_880
    on_file_selected=Callback::new(move |(name, bytes)| {
        // store `bytes` via your provider, or preview via an object URL
        set_attachment.set(Some(name));
    })
/>
```

`FileUploadZone` reads the file with `FileReader` in WASM, validates the size and
shows an instant preview — no server round-trip to preview.

## Money / numeric cells

Keep the value as a string in `field_value` (so sorting and CSV agree) and add
colour in the cell renderer:

```rust
<span class=move || if amount < 0.0 { "text-rose-500" } else { "text-emerald-600" }>
    {format!("${amount:.2}")}
</span>
```

The Axum backend's `smart_cmp` parses the same strings numerically, so the visual
and the sort order never disagree.

## Presence and locks in a row

```rust
<RowLockBadge
    lock=Signal::derive(move || locks.get(&lock_key("customers", &id)).cloned())
    current_user_id=Signal::derive(move || auth.current_or_viewer().id)
/>
```

Place it next to the name so collaborators are visible while scrolling.

## Design guidance

* **One primary line, one secondary line.** Name + email, order + customer.
* **Use monospace for identifiers** (`#42`, SKUs, order numbers).
* **Badges only for enumerations.** Ten colours of text is noise.
* **Right-align numbers** and use tabular figures (`font-mono`).
* **Never put a `<button>` inside a row that is also draggable** without
  `on:click` `stop_propagation`, or drags will be interpreted as clicks in some
  browsers.

---

Next: [Production deployment →](production-deployment.md)
