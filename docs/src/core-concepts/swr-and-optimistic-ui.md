# SWR cache & optimistic UI

Two ideas make the UI feel instant:

1. **Stale-while-revalidate** — serve the cached page immediately, then refresh in
   the background.
2. **Optimistic mutations** — apply the change locally at 0 ms, snapshot the
   previous state, and roll back atomically if the server rejects it.

Both live in `admin-query`.

## `QueryClient`

```rust
let query_client = QueryClient::new();
provide_context(query_client.clone());
```

| Method | Behaviour |
| :--- | :--- |
| `get_cached_list::<T>(&key)` | `Some(result)` on hit (bumps `hits`), `None` on miss (bumps `misses`) |
| `set_cached_list(key, &rows, total)` | stores the JSON payload + total |
| `snapshot(resource)` | clones every cached page for a resource |
| `rollback(snapshot)` | restores those pages and bumps `rollbacks` |
| `optimistic_update(resource, &record)` | replaces a row in every cached page, returns a snapshot |
| `optimistic_batch_update::<T>(resource, ids, field, value)` | applies `set_field_value` across cached rows |
| `optimistic_delete::<T>(resource, ids)` | removes rows and decrements totals |
| `invalidate_resource(resource)` | drops every page for a resource |
| `clear()` | drops everything |

`QueryKey` is `(resource, serialized params)`, so pagination, sort and search are
part of the identity.

Counters are signals, which is why the demo can display them live:

```rust
<span>"SWR HITS: " <strong>{move || query_client.hits.get()}</strong></span>
```

## How `use_list` uses it

```rust
let controller = use_list::<Customer>("customers", 100_000);
```

For each fetch:

```
key = QueryKey::new(resource, &params)
if let Some(cached) = qc.get_cached_list::<T>(&key) {
    set_data(cached.data); set_loading(false); set_revalidating(true);
}
match provider.get_list::<T>(resource, params).await {
    Ok(fresh) => { qc.set_cached_list(key, &fresh.data, fresh.total); set_data(fresh.data); }
    Err(_) => {} // keep the stale page
}
set_revalidating(false);
```

Search input is debounced by 120 ms with a generation counter, so a fast typist
triggers one request per pause, not one per keystroke.

## The optimistic write path

```rust
let id = updated.record_id();
let previous_rows = data.get_untracked();
let cache_snapshot = query_client.snapshot("customers");

// 1. 0 ms UI mutation
set_data.update(|rows| {
    if let Some(pos) = rows.iter().position(|r| r.record_id() == id) {
        rows[pos] = updated.clone();
    }
});
query_client.optimistic_update("customers", &updated);
set_editing.set(None);

// 2. background commit
spawn_local(async move {
    match provider.update::<Customer>("customers", &id, &updated).await {
        Ok(_) => { /* audit + success toast */ }
        Err(error) => {
            set_data.set(previous_rows);
            query_client.rollback(cache_snapshot);
            /* audit(DENIED) + error toast */
        }
    }
});
```

The drawer closes before the request is sent. The row already shows the new value.
If the backend answers 403 or 500, the row snaps back and the audit drawer records
whether the failure was a permission denial or a rolled-back transaction.

> **⚡ Performance note:** snapshots clone only the JSON payloads of cached pages,
> never the 160k server dataset. A 5,000-row optimistic batch mutates the in-memory
> vector once and sends a single `POST /batch-update`.

## Chaos engineering

The demo exposes `x-simulate-error`, and the in-memory provider mirrors it with an
`AtomicBool`:

```rust
if self.simulate_error.load(Ordering::SeqCst) {
    return Err(DataError::Custom("Simulated HTTP 500".into()));
}
```

Toggle the checkbox, edit a row, and watch the rollback path execute end-to-end,
including the audit entry and the decrement of `rollbacks`.

## Foreign keys without N+1

Rendering 24 visible rows that each reference a `company_id` should not fire 24
requests. `DataLoader<T>` collects IDs, deduplicates them, and issues one
`get_many` call on the next tick:

```rust
let loader = Arc::new(DataLoader::<Company>::new("companies", provider.clone()));

reference_field(
    Signal::derive(move || RecordId::Number(company_id)),
    "Loading…",
    loader.clone(),
    |company: Company| view! { <span>{company.name}</span> },
)
```

All `load` calls made in the same task are coalesced; a cache hit calls back
synchronously.

## When *not* to be optimistic

Optimistic updates assume the server accepts the change. Avoid them for:

* operations with server-computed fields (prices, totals, permissions),
* destructive actions without an undo path,
* anything that must be serialized with a lock held by someone else.

The framework gives you both modes: `provider.update(…)` directly for a
pessimistic flow, or the snapshot pattern above.

---

Next: [Virtual data grid →](../views-and-components/virtual-datagrid.md)
