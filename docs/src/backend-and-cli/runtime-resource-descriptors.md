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

## Importing OpenAPI JSON

Use `import_openapi(&serde_json::Value)` to import all discovered resources, or
`import_openapi_resource(&document, "customers")` to select one. Bulk discovery
recognizes exact `/api/{resource}` and `/api/{resource}/{id}` paths (either may
be absent); it does not infer resources from arbitrary operation IDs or import
all components. An explicit selector prefers a matching route, then an exact
component name, then an unambiguous PascalCase component match. If multiple
sources or matching components are ambiguous, the importer returns a typed
error instead of guessing. A resource present in both collection and item
responses uses the item schema; a structural disagreement adds a
`SchemaMismatch` diagnostic. Equivalent successful responses and JSON media
schemas are accepted; conflicting alternatives produce a contextual
`ConflictingResponseSchemas` error. Bulk imports fail as a whole when a
recognized GET resource is malformed.

The importer accepts OpenAPI 3.0.x and 3.1.x JSON. It does not load YAML,
Swagger 2.0, URLs, files, or external `$ref`s, and it is not a full OpenAPI
validator. Local JSON Pointers are decoded with RFC 6901 escaping and guarded
by cycle and depth checks, a traversal budget shared across a bulk import, and a
64 MiB cumulative schema-materialization budget. Missing, malformed, cyclic,
external, and over-limit references produce contextual `OpenApiImportError`s.

Supported field shapes are strings, integers, numbers, booleans, and arrays of
those primitive shapes. It maps requiredness, OpenAPI 3.0 `nullable` and 3.1
null unions, `readOnly`/`writeOnly`, title/description, supported date,
date-time, email and URL formats, and string enums. Unsupported compositions,
nested objects/arrays, and non-string enums are represented conservatively as
JSON/unknown and reported with diagnostics rather than flattened. Property keys
are preserved verbatim. Valid `x-rust-admin-columns` entries provide optional
sortable/searchable/readonly display hints only: they cannot override standard
field type or access metadata. Untyped component schemas may still contribute
column hints without fabricated fields. Import never infers CRUD permissions.

For a CLI handoff, use the `resource` argument as the explicit selector and
render `OpenApiImportError` to explain selection/reference failures. Surface
each descriptor diagnostic (including `SchemaMismatch`, `ExtensionConflict`,
and `UnsupportedShape`) as a warning; diagnostics are not permission or data
validation decisions.
