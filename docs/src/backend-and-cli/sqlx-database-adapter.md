# The SQLx adapter

`admin-sqlx` builds parameterized statements for PostgreSQL and SQLite. It is a
query builder, not an ORM: you own the pool, the migrations and the row mapping.

## Why a builder instead of strings

```rust
// ❌ injection + fragile quoting
let sql = format!("SELECT * FROM {} ORDER BY {} {}", table, sort, dir);
```

Every identifier in a SQL string is unquoted code. `admin-sqlx` whitelists
identifiers against compile-time metadata and binds every value:

```rust
use admin_sqlx::{build_paginated_select_sql, validate_column_identifier};

assert_eq!(validate_column_identifier::<Invoice>("title"), Some("title"));
assert_eq!(validate_column_identifier::<Invoice>("title; DROP TABLE"), None);
```

## Listing

```rust
use admin_core::RestListQuery;
use admin_sqlx::build_paginated_select_sql;

let query = RestListQuery {
    page: Some(2),
    per_page: Some(25),
    sort_field: Some("title".into()),
    sort_order: Some(SortOrder::Desc),
    search: Some("acme".into()),
};

let builder = build_paginated_select_sql::<Invoice>("invoices", &query);
// SELECT * FROM invoices
//  WHERE (LOWER(CAST(title AS TEXT)) LIKE ? OR LOWER(CAST(status AS TEXT)) LIKE ?)
//  ORDER BY title DESC LIMIT ? OFFSET ?

let rows = builder.build_query_as::<InvoiceRow>().fetch_all(&pool).await?;
```

Generated SQL:

* `WHERE` only over `searchable` columns, wrapped in parentheses.
* `LOWER(CAST(col AS TEXT)) LIKE ?` so numeric and text columns search uniformly.
* `ORDER BY` uses a whitelisted key; an invalid field falls back to `id ASC`.
* `LIMIT`/`OFFSET` are bound, not interpolated.
* Postgres emits `$1, $2, …`; SQLite emits `?` (QueryBuilder handles the dialect).

## Counting

```rust
let total: i64 = build_count_sql::<Invoice>("invoices", &query)
    .build_query_scalar()
    .fetch_one(&pool)
    .await?;
```

Run the count and the page in one transaction if you need a consistent total:

```rust
let mut tx = pool.begin().await?;
let total: i64 = count.build_query_scalar().fetch_one(&mut *tx).await?;
let rows = select.build_query_as().fetch_all(&mut *tx).await?;
tx.commit().await?;
```

## Batch update

```rust
use admin_core::BatchUpdateRequest;

let request = BatchUpdateRequest::new(ids, "status", "Paid");

let sql = build_batch_update_sql::<Invoice>("invoices", &request)?;
// UPDATE invoices SET status = ? WHERE CAST(id AS TEXT) IN (?, ?, …)
sql.build().execute(&pool).await?;
```

An unknown column returns `Err("Invalid or unauthorized column identifier: …")` —
that is the injection guard.

## Batch delete

```rust
let sql = build_batch_delete_sql::<Invoice>("invoices", &request);
// DELETE FROM invoices WHERE CAST(id AS TEXT) IN (?, ?)
```

## Postgres dialect

```rust
let sql = admin_sqlx::pg::build_paginated_select_sql::<Invoice>("invoices", &query);
assert!(sql.sql().contains("$1"));
```

All builders exist twice: `admin_sqlx::{…}` (SQLite) and `admin_sqlx::pg::{…}`
(PostgreSQL).

## Schema conventions

The builder assumes:

* a table named after your resource (or any static name you pass),
* a column per `AdminResource` key,
* `id` comparable as text (hence `CAST(id AS TEXT)` in IN clauses — it keeps the
  builder independent of the key type).

For UUID keys, keep the cast. For composite keys, write a custom builder; the
framework does not pretend to support them generically.

## Migrations

Use `sqlx-cli`:

```bash
cargo install sqlx-cli --no-default-features --features sqlite,postgres,rustls
sqlx migrate add create_invoices
sqlx migrate run
```

Keep the table shape in sync with the struct: the macro's `columns()` is the
contract the UI trusts.

## Testing without a database

The builders expose `.sql()`:

```rust
let sql = build_paginated_select_sql::<Invoice>("invoices", &query).sql().to_string();
assert!(sql.contains("ORDER BY title DESC"));
assert!(!sql.contains("acme"), "search must be bound");
```

This is how the crate's seven unit tests run in CI — no container, no fixtures.

> **⚡ Performance note:** `LIKE '%term%'` cannot use a b-tree index. For large
> tables, add a trigram index (`pg_trgm` on Postgres) or a full-text column and
> customise the WHERE clause.

---

Next: [Custom cell renderers →](../recipes/custom-cell-renderers.md)
