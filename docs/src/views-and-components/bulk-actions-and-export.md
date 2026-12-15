# Bulk actions & export

Select rows and a floating toolbar appears with three capabilities: batch field
updates, streaming exports, and RBAC-gated deletes.

## The toolbar

```rust
<BulkActionToolbar
    selected_count=Signal::derive(move || selection.count())
    total_filtered_count=filtered_count
    select_fields=T::editable_select_fields()
    can_edit=can_edit
    can_delete=can_delete
    on_select_all_filtered=on_select_all
    on_clear_selection=on_clear_selection
    on_bulk_update_field=on_bulk_update
    on_export=on_export
    on_bulk_delete=on_bulk_delete
/>
```

The `Set [field] → [value] → Apply (0ms)` controls are generated from the
resource's select fields, so a new `#[admin(select)]` field appears automatically.

## Batch update

```
snapshot cache ─► mutate every selected row in memory ─► toast
                                        │
                                        └─► POST /batch-update {ids, field, value}
                                                 ├─ Ok(n)  → audit(Committed)
                                                 └─ Err(e) → restore pairs + rollback + toast
```

Implementation notes:

* The mutation is one pass over the `Vec<T>`, calling `T::set_field_value`.
* `before/after` pairs are kept only for the affected rows, so rollback is
  proportional to the selection, not the dataset.
* The request body is a single `BatchUpdateRequest` — no N requests.
* The same path powers Kanban drag-and-drop and inline cell edits (with one ID).

```rust
let request = BatchUpdateRequest::new(ids, field.clone(), value.clone());
provider.update_many(T::RESOURCE_NAME, &request).await?;
```

## Batch delete

`POST /batch-delete` with `{ "ids": [ … ] }`. The server removes them under a
single write lock and emits one SSE `Deleted` delta per ID. On the client the rows
disappear immediately; a failure re-inserts the removed rows and restores the
selection.

RBAC: `can_delete` is `role.can_delete()` (Admin only). The button is disabled and
labelled `🔒 Delete (Admin)` for Editors and Viewers — and the server still
enforces it, so a forged client gets a 403 and a rollback.

## Streaming export

`admin-core` serializes in WASM; `admin-ui` streams the buffer to a browser
download.

```rust
use admin_core::ExportFormat;
use admin_ui::trigger_browser_export;

let metrics = trigger_browser_export(&rows, ExportFormat::CsvExcel)?;
println!(
    "{} rows, {:.1} KB, {:.2} ms",
    metrics.row_count,
    metrics.byte_size as f64 / 1024.0,
    metrics.elapsed_ms
);
```

### CSV / Excel

* RFC 4180 escaping (`"` doubled, fields with `,` `"` `\n` `\r` quoted).
* CRLF line endings.
* UTF-8 BOM (`\u{FEFF}`) so Excel detects the encoding.
* Pre-allocated `String` capacity (~24 bytes/column/row).

Measured on the host (`cargo test --release -p admin-core --test export_bench`):

```
csv export:    5000 rows ->   345.6 KB in   5.876 ms (0.0012 ms/row)
csv export: 100000 rows ->  7020.4 KB in 171.479 ms (0.0017 ms/row)
```

### JSON

`serde_json::to_string_pretty` over the selected records.

### The download mechanism

```rust
let parts = js_sys::Array::new();
parts.push(&JsValue::from_str(&payload));

let bag = BlobPropertyBag::new();
bag.set_type(format.mime_type());

let blob = Blob::new_with_str_sequence_and_options(&parts, &bag)?;
let url  = Url::create_object_url_with_blob(&blob)?;

// <a download="customers-export-5000rows.csv" href={url}> click, remove
Url::revoke_object_url(&url)?;
```

No JavaScript library, no base64 round-trip, no `eval`.

## Filenames

```text
{resource}-export-{n}rows.{csv|json}
customers-export-5000rows.csv
```

## Selection caps

`select all filtered` is capped at 5,000 in the demo (the toolbar shows the exact
number). Exports of 100,000 rows work — they are just slower and larger — but
batch mutations should stay in the low thousands because the server applies them
synchronously.

> **💡 Tip:** export what the user sees. The demo exports the *selected* rows if any
> are selected, otherwise the current filtered set, never the whole dataset by
> accident.

---

Next: [Command palette & keyboard UX →](command-palette-and-ux.md)
