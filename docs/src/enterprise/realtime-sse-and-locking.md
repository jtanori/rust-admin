# Realtime SSE & locking

Mutations are broadcast as Server-Sent Events, and the browser patches only the
affected rows — no refetch, no scroll jump.

## The wire type

`admin-core::EntityDelta` is a flat struct so a single `serde_json::from_str`
suffices on the client:

```json
{
  "resource": "customers",
  "type": "Updated",
  "id": "42",
  "payload": { "id": 42, "name": "…", "email": "…", "company": "…", "status": "Active" }
}
```

`type` is one of `Created`, `Updated`, `Deleted`; `payload` is absent for deletes.

> **⚠️ Pitfall:** do not model this as an externally tagged enum
> (`{"Updated": {…}}`). The client reads `value["type"]`, and an externally tagged
> shape silently never matches.

## Server side

Every mutating handler emits a delta after the write succeeds:

```rust
live_hub().emit(EntityDelta::updated(
    T::RESOURCE_NAME,
    id,
    serde_json::to_value(&payload)?,
));
```

`live_hub()` is a process-wide `broadcast::Sender<EntityDelta>` (capacity 2,048).
The endpoint:

```rust
pub async fn live_event_stream() -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let mut receiver = live_hub().subscribe();

    let stream = async_stream::stream! {
        loop {
            match receiver.recv().await {
                Ok(delta) => {
                    if let Ok(json) = serde_json::to_string(&delta) {
                        yield Ok(Event::default().event("delta").data(json));
                    }
                }
                Err(RecvError::Lagged(skipped)) => { /* emit a Lagged notice */ }
                Err(RecvError::Closed) => break,
            }
        }
    };

    Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
}
```

Mount it with `.with_live_stream()` on `AdminAxumRouter`.

## Client side

One connection for the whole app:

```rust
let live_feed = LiveFeed::new();
live_feed.connect("http://127.0.0.1:3000/api".to_string());
provide_context(live_feed);
```

### Session mode

When `AdminAxumRouter` runs in session mode, `/api/events/live-stream` returns
`401` to unauthenticated requests. Browsers do not automatically retry
`EventSource` after a `401` (it transitions to `CLOSED`), so calling
`connect` once before sign-in leaves `connected == false` until you reopen it.

Defer `connect` until a session exists, or call `live_feed.connect(...)` again
after login or bootstrap succeeds — `connect` cancels and closes any prior
stream before opening the new one, and `disconnect` closes it on sign-out:

```rust
let signed_in = Memo::new(move |_| auth.user.get().map(|user| user.id));
Effect::new(move |_| match signed_in.get() {
    Some(_) => live_feed.connect(api_base.clone()),
    None => live_feed.disconnect(),
});
```

Keying the `Memo` on the user id reconnects when switching accounts without
churning on demo role toggles. `examples/crm-demo` does exactly this: the feed
opens once a user is signed in (including after the real session-mode
bootstrap/login) and `disconnect()` closes it on sign-out.

`LiveFeed` exposes `latest: RwSignal<Option<EntityDelta>>`, `seq: RwSignal<u64>` and
`connected: RwSignal<bool>`. Each resource page subscribes with an effect:

```rust
if let Some(feed) = use_context::<LiveFeed>() {
    Effect::new(move |_| {
        let _ = feed.seq.get();                       // wake on every delta
        let Some(delta) = feed.latest.get_untracked() else { return };
        if delta.resource != T::RESOURCE_NAME { return }

        match delta.kind {
            DeltaKind::Deleted => set_data.update(|rows| {
                rows.retain(|row| row.record_id().to_string() != delta.id.clone().unwrap_or_default())
            }),
            DeltaKind::Updated | DeltaKind::Created => {
                if let Some(payload) = delta.payload {
                    if let Ok(record) = serde_json::from_value::<T>(payload) {
                        set_data.update(|rows| match rows.iter().position(|r| r.record_id() == record.record_id()) {
                            Some(i) => rows[i] = record.clone(),
                            None => rows.insert(0, record.clone()),
                        });
                    }
                }
            }
        }
    });
}
```

The sequence counter matters: two deltas arriving before the effect runs would
otherwise collapse into one. Bumping `seq` guarantees a wake-up per batch.

### Why not one connection per page?

Every view switch would open a new `EventSource` and the old spawned task would
keep running. A single feed owned by the app root avoids the leak and lets the
telemetry bar and `<TelemetryHud />` (toggle with `⌘.` / `Ctrl+.`) show `SSE live` /
`offline`, the sequence number, and lagged-frame counts from the shared feed.

## Collaborative locks

`admin-core::RecordLock` describes a lease:

```rust
pub struct RecordLock {
    pub resource: String,
    pub record_id: RecordId,
    pub holder_id: String,
    pub holder_name: String,
    pub holder_role: String,
    pub acquired_at_ms: u64,
}
```

`RowLockBadge` renders two states:

* someone else holds it → amber pill with `🔒 {name}` and a `title` tooltip;
* you hold it → indigo `✎ Editing (You)`.

```rust
<RowLockBadge
    lock=Signal::derive(move || locks.get(&key).cloned())
    current_user_id=Signal::derive(move || auth.current_or_viewer().id)
/>
```

Locks can be advisory (UI only) or enforced. To enforce, add an `if_locked` check in
the Axum update handler and return `409 Conflict` when another session owns the
lease; the optimistic layer rolls back on any non-2xx response.

## Scaling notes

| Concern | Guidance |
| :--- | :--- |
| Multiple servers | replace the in-process `broadcast` with Redis pub/sub or NATS |
| Reconnect | the browser reconnects automatically on transient errors (refetch the visible page); after a `401` in session mode, call `LiveFeed::connect` once signed in |
| Throughput | batch updates emit at most 64 deltas per request in `admin-axum` |
| Ordering | SSE is ordered per connection; `seq` is per-client, not global |

> **💡 Tip:** for audit-grade realtime, persist deltas before broadcasting. A client
> that reconnects with `Last-Event-ID` can then replay the gap.

---

Next: [The cargo-admin CLI →](../backend-and-cli/cargo-admin-cli.md)
