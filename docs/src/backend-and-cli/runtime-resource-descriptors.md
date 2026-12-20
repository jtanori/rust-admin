# Runtime resource descriptors

`admin-guesser` describes records at runtime without creating a Rust
`AdminResource` type or fetching data. Pass a non-empty slice of individual
JSON objects to `infer_resource`; unwrap API response envelopes before calling it.

```rust
use admin_guesser::{infer_resource, EditGuesser, FieldOverrides, ListGuesser};
use serde_json::json;

let rows = [
    json!({"id": 1, "email": "ada@example.org"}),
    json!({"id": 2, "email": null}),
];
let resource = infer_resource("customers", &rows, &FieldOverrides::new())?;
let list = ListGuesser::new(&resource).build();
let edit = EditGuesser::new(&resource).build(); // Read-only until confirmed.
```

- Fields are ordered by their original JSON keys. Each field records missing,
  null, and non-null counts separately. These are observations, not requiredness
  or nullability declarations.
- Integer JSON tokens remain integers without conversion through floating point.
  Decimal or exponent notation contributes number evidence. Mixed integer and
  number evidence widens to number. Incompatible shapes fall back to JSON and
  carry a diagnostic. Only string arrays are inferred; empty arrays alone leave
  the item kind unknown.
- Date, date-time, email, and HTTP(S) URL hints are conservative and require
  agreement across the non-null string observations. They are not validators.
  `id` and `_id` naming hints do not identify a unique key or resolve a reference.
- `FieldOverrides` can replace the inferred kind and format for an existing key.
  Overrides do not change observed counts, and errors and diagnostics do not
  echo sample values. Explicit required/access/reference declarations are kept
  separate for producers that have that information.
- `ListGuesser` and `ShowGuesser` omit declared write-only fields. `EditGuesser`
  and `CreateGuesser` require `confirm_writes()` to produce editable hints and
  never enable declared read-only fields. This confirmation applies only to the
  projection; it performs no mutation and grants no permission.
