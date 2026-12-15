# Grid presentation, aggregates and CSV import

## Density

`GridDensity` is a real layout change, not a CSS class. The grid re-measures the
virtual window with the new row height, so the number of mounted rows stays
correct:

| Preset | Row height |
| :--- | :--- |
| `Compact` | 34px |
| `Standard` | 48px |
| `Comfortable` | 64px |

`GridDensity::row_height_px` is the single source of truth; the header displays
the live value. There is no hardcoded "60 FPS" claim anywhere in the grid.

## Column visibility

The `⚙ View` menu lists every column from `T::columns()`. Unchecking one hides
both its header and body cells (CSS `hidden` on the `<td>`/`<th>`), and the
footer aggregate for that column disappears too.

## Footer aggregates

Pick an aggregation per column (`Sum`, `Average`, `Min`, `Max`, `Median`,
`Unique`). The footer recomputes from the rows currently rendered, using
`admin_core::aggregation`, which parses the same strings the grid shows:

* `"$1,200.00"` → `1200.0`
* `"42%"` → `42.0`
* `"1_000"` → `1000.0`
* `"007"` stays a string (leading zeros are identifiers, not numbers)
* a column with no numeric values yields `None`, rendered as `Sum —`, never a
  fabricated `0`

`Sum` over a column of non-numeric text returns `None`; the footer says so.

## Persistence

Presentation choices are stored in `localStorage` under one versioned key,
`rust-admin:preferences:v1`, as `WorkspacePreferences`:

```json
{
  "dark_mode": false,
  "accent_color": "indigo",
  "density": "Compact",
  "locale": "en-US",
  "resource_configs": {
    "customers": {
      "resource_name": "customers",
      "hidden_columns": ["email"],
      "column_order": [],
      "default_view": "kanban"
    }
  }
}
```

Reloading restores density, hidden columns and the last view per resource. If
storage is unavailable (private mode, quota), `persist_preferences` returns
`false` and the UI keeps working for the session.

## CSV import

`⬆ Import` opens `admin_ui::import_modal::import_dialog::<T>()`:

1. pick a file or paste text (5 MiB limit, checked before reading)
2. the parser accepts RFC 4180: quoted commas, `""` escapes, embedded newlines,
   CRLF and a UTF-8 BOM
3. each CSV header is mapped to a resource column; unmapped headers are listed
   as skipped
4. values are coerced per column with the same conservative rules as aggregates
5. read-only columns (`id`, computed fields) are **refused**, not silently
   dropped — the Import button stays disabled until you remap or skip them
6. the preview shows the coerced payloads and any row errors with their
   physical line number
7. importing creates one row per record through the provider's `create`
   endpoint; per-row failures are counted and surfaced, successful rows stay

An audit entry records the batch (`"CSV import of N rows"`).

Parsing, coercion and planning live in `admin_core::import` and are unit-tested
without a browser:

```bash
cargo test -p admin-core import::
```

## Why not `split(',')`

The exporter writes RFC 4180. A `split(',')` importer cannot read its own
output for any value containing a comma, quote or newline. The parser here is
the counterpart of the exporter, and `"Wayne, Bruce"` round-trips.
