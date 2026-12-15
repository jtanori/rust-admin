# Revision history & diffs

Every save in the demo produces a field-by-field diff and a revertible snapshot.

## Computing a diff

No per-struct code is required: `T::columns()` and `T::field_value()` give a
complete, ordered projection.

```rust
pub fn compute_record_diff<T: AdminResource>(before: &T, after: &T) -> Vec<FieldDiff>;

pub struct FieldDiff {
    pub field_key: String,
    pub field_label: String,
    pub old_value: String,
    pub new_value: String,
}
```

Only changed fields are returned, in column order. Unchanged fields are omitted,
which is what makes the timeline readable.

## Revisions

```rust
pub struct RecordRevision<T> {
    pub revision_id: u64,
    pub record_id: RecordId,
    pub timestamp: String,
    pub author_name: String,
    pub author_role: String,
    pub message: String,
    pub diffs: Vec<FieldDiff>,
    pub snapshot_after: T,   // full point-in-time record
}
```

`snapshot_after` is the whole record, not a patch — reverting is a straight write,
with no replay and no chance of divergence.

## Capturing a revision

In the save path, compare the pre-edit record with the validated one:

```rust
if let Some(before) = previous.clone() {
    let diffs = compute_record_diff(&before, &updated);
    if !diffs.is_empty() {
        let sequence = revision_seq.get_untracked();
        revision_seq.set(sequence + 1);

        revisions.update(|list| list.insert(0, RecordRevision::new(
            sequence,
            id.clone(),
            actor.name.clone(),
            actor.role.as_str(),
            format!("Updated {} #{}", T::RESOURCE_LABEL, id),
            diffs,
            updated.clone(),
        )));
    }
}
```

Nothing is written until the optimistic update succeeds locally; the revision list
is the UI's ledger. To persist revisions, add a `revisions` resource and register it
like any other — the timeline works unchanged.

## Rendering the timeline

```rust
let history = Signal::derive(move || {
    revisions
        .get()
        .into_iter()
        .filter(|revision| revision.record_id == target_id)
        .collect::<Vec<_>>()
});

revision_timeline::<T>(history, Callback::new(move |revision: RecordRevision<T>| {
    save(revision.snapshot_after);   // revert = save the old snapshot
}));
```

Each entry shows:

* `v{n}`, author, role, timestamp;
* the commit message;
* a per-field diff: `label`, strikethrough old value, `→` new value;
* a **Revert to v{n}** button.

Reverting calls the normal save path, which means it is optimistic, validated,
audited and creates a *new* revision — the history stays append-only.

## Storage strategy

| Approach | Trade-off |
| :--- | :--- |
| In-memory `RwSignal<Vec<RecordRevision<T>>>` | demo default; lost on reload |
| `localStorage` per record | survives reload; size limits |
| Server resource (`/api/revisions`) | durable, multi-user; add a filter by `record_id` |
| Event sourcing | strongest audit guarantee; more infrastructure |

Because `RecordRevision<T>` is `Serialize`, any of these is a `serde_json` call
away.

## Using diffs outside history

Diffs are also useful for:

* **Notifications** — "Sarah changed `status` from Pending to Active".
* **Conflict detection** — if the fields you are editing changed server-side,
  prompt before overwriting.
* **Audit compression** — store diffs instead of full payloads.

```rust
let diffs = compute_record_diff(&old, &new);
let summary = diffs
    .iter()
    .map(|d| format!("{}: {} → {}", d.field_label, d.old_value, d.new_value))
    .collect::<Vec<_>>()
    .join("; ");
```

---

Next: [Realtime SSE & locking →](realtime-sse-and-locking.md)
