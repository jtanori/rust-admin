//! Stale-while-revalidate query cache with optimistic mutation rollback.

use admin_core::{AdminResource, GetListParams, GetListResult, RecordId};
use leptos::prelude::*;
use serde::{de::DeserializeOwned, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct QueryKey {
    pub resource: String,
    pub params_hash: String,
}

impl QueryKey {
    pub fn new(resource: &str, params: &GetListParams) -> Self {
        let params_hash = serde_json::to_string(params).unwrap_or_default();
        Self {
            resource: resource.to_string(),
            params_hash,
        }
    }
}

#[derive(Clone, Debug)]
pub struct CacheEntry {
    pub payload: serde_json::Value,
    pub total: u64,
}

#[derive(Clone, Debug)]
struct StoredEntry {
    entry: CacheEntry,
    source_epoch: u64,
}

/// Opaque pre-mutation snapshot that can be restored verbatim.
#[derive(Clone, Debug, Default)]
pub struct CacheSnapshot {
    entries: Vec<(QueryKey, StoredEntry)>,
    revision: u64,
}

impl CacheSnapshot {
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[derive(Clone)]
pub struct QueryClient {
    entries: Arc<Mutex<HashMap<QueryKey, StoredEntry>>>,
    pub hits: ReadSignal<u64>,
    set_hits: WriteSignal<u64>,
    pub misses: ReadSignal<u64>,
    set_misses: WriteSignal<u64>,
    pub rollbacks: ReadSignal<u64>,
    set_rollbacks: WriteSignal<u64>,
    /// Incremented by [`Self::invalidate_all`] so active list hooks can refetch
    /// in place without remounting their enclosing page.
    pub invalidation_revision: ReadSignal<u64>,
    set_invalidation_revision: WriteSignal<u64>,
    /// Per-resource mutation counter, bumped by every optimistic write and
    /// invalidation. Derived caches that are not keyed through
    /// [`Self::invalidation_revision`] (reference sub-tables, summaries) read
    /// it reactively so they revalidate when their resource changes.
    pub resource_revisions: RwSignal<HashMap<String, u64>>,
}

impl Default for QueryClient {
    fn default() -> Self {
        Self::new()
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl QueryClient {
    pub fn new() -> Self {
        let (hits, set_hits) = signal(0u64);
        let (misses, set_misses) = signal(0u64);
        let (rollbacks, set_rollbacks) = signal(0u64);
        let (invalidation_revision, set_invalidation_revision) = signal(0u64);

        Self {
            entries: Arc::new(Mutex::new(HashMap::new())),
            hits,
            set_hits,
            misses,
            set_misses,
            rollbacks,
            set_rollbacks,
            invalidation_revision,
            set_invalidation_revision,
            resource_revisions: RwSignal::new(HashMap::new()),
        }
    }

    /// Reactive read of `resource`'s mutation counter. Calling it inside an
    /// effect subscribes that effect to every optimistic write, invalidation
    /// and live-feed update for the resource.
    pub fn resource_revision(&self, resource: &str) -> u64 {
        self.resource_revisions
            .with(|revisions| revisions.get(resource).copied().unwrap_or(0))
    }

    /// Bump `resource`'s counter so derived caches revalidate in place.
    pub fn bump_resource(&self, resource: &str) {
        self.resource_revisions.update(|revisions| {
            let counter = revisions.entry(resource.to_string()).or_insert(0);
            *counter = counter.wrapping_add(1);
        });
    }

    /// Serves a cached page in 0ms when present for epoch `0`.
    pub fn get_cached_list<T: DeserializeOwned>(&self, key: &QueryKey) -> Option<GetListResult<T>> {
        self.get_cached_list_in_epoch(key, 0)
    }

    /// Serves a cached page in 0ms when present and recorded under
    /// `source_epoch`. Entries from other provider epochs are treated as misses.
    pub fn get_cached_list_in_epoch<T: DeserializeOwned>(
        &self,
        key: &QueryKey,
        source_epoch: u64,
    ) -> Option<GetListResult<T>> {
        let entries = lock(&self.entries);
        let Some(stored) = entries
            .get(key)
            .filter(|stored| stored.source_epoch == source_epoch)
        else {
            drop(entries);
            self.set_misses.update(|count| *count += 1);
            return None;
        };

        let payload = stored.entry.payload.clone();
        let total = stored.entry.total;
        drop(entries);

        match serde_json::from_value::<Vec<T>>(payload) {
            Ok(data) => {
                self.set_hits.update(|count| *count += 1);
                Some(GetListResult { data, total })
            }
            Err(_) => {
                self.set_misses.update(|count| *count += 1);
                None
            }
        }
    }

    pub fn set_cached_list<T: Serialize>(&self, key: QueryKey, data: &[T], total: u64) {
        self.set_cached_list_in_epoch(key, data, total, 0);
    }

    /// Stores a cached page tagged with `source_epoch`.
    pub fn set_cached_list_in_epoch<T: Serialize>(
        &self,
        key: QueryKey,
        data: &[T],
        total: u64,
        source_epoch: u64,
    ) {
        if let Ok(payload) = serde_json::to_value(data) {
            lock(&self.entries).insert(
                key,
                StoredEntry {
                    entry: CacheEntry { payload, total },
                    source_epoch,
                },
            );
        }
    }

    /// Snapshots every cached page for a resource before mutating it.
    pub fn snapshot(&self, resource: &str) -> CacheSnapshot {
        let revision = self.invalidation_revision.try_get_untracked().unwrap_or(0);
        let entries = lock(&self.entries);
        CacheSnapshot {
            entries: entries
                .iter()
                .filter(|(key, _)| key.resource == resource)
                .map(|(key, stored)| (key.clone(), stored.clone()))
                .collect(),
            revision,
        }
    }

    /// Restores a snapshot after a failed mutation and bumps the rollback gauge.
    ///
    /// Snapshots captured before the most recent [`Self::invalidate_all`] are
    /// ignored so a late mutation failure cannot repopulate a cleared cache.
    pub fn rollback(&self, snapshot: CacheSnapshot) {
        if snapshot.is_empty() {
            return;
        }
        if self.invalidation_revision.try_get_untracked() != Some(snapshot.revision) {
            return;
        }

        self.set_rollbacks.update(|count| *count += 1);
        let mut entries = lock(&self.entries);
        for (key, stored) in snapshot.entries {
            entries.insert(key, stored);
        }
    }

    /// Applies an in-place mutation to every cached page of a resource.
    pub fn optimistic_update<T: AdminResource + Serialize + DeserializeOwned>(
        &self,
        resource: &str,
        updated: &T,
    ) -> CacheSnapshot {
        let snapshot = self.snapshot(resource);
        let target_id = updated.record_id();
        let mut entries = lock(&self.entries);

        for (key, stored) in entries.iter_mut() {
            self.bump_resource(resource);
            if key.resource != resource {
                continue;
            }
            let entry = &mut stored.entry;

            let Ok(mut rows) = serde_json::from_value::<Vec<T>>(entry.payload.clone()) else {
                continue;
            };

            let mut changed = false;
            for row in rows.iter_mut() {
                if row.record_id() == target_id {
                    *row = updated.clone();
                    changed = true;
                }
            }

            if changed {
                if let Ok(payload) = serde_json::to_value(&rows) {
                    entry.payload = payload;
                }
            }
        }

        drop(entries);
        snapshot
    }

    /// Mutates one field across many cached rows (bulk action path).
    pub fn optimistic_batch_update<T: AdminResource + Serialize + DeserializeOwned>(
        &self,
        resource: &str,
        ids: &HashSet<RecordId>,
        field: &str,
        value: &str,
    ) {
        self.bump_resource(resource);
        let mut entries = lock(&self.entries);

        for (key, stored) in entries.iter_mut() {
            if key.resource != resource {
                continue;
            }
            let entry = &mut stored.entry;

            let Ok(rows) = serde_json::from_value::<Vec<T>>(entry.payload.clone()) else {
                continue;
            };

            let mut rows = rows;
            let mut changed = false;
            for row in rows.iter_mut() {
                if ids.contains(&row.record_id()) && row.set_field_value(field, value) {
                    changed = true;
                }
            }

            if changed {
                if let Ok(payload) = serde_json::to_value(&rows) {
                    entry.payload = payload;
                }
            }
        }
    }

    /// Removes rows from every cached page of a resource.
    pub fn optimistic_delete<T: AdminResource + Serialize + DeserializeOwned>(
        &self,
        resource: &str,
        ids: &HashSet<RecordId>,
    ) {
        self.bump_resource(resource);
        let mut entries = lock(&self.entries);

        for (key, stored) in entries.iter_mut() {
            if key.resource != resource {
                continue;
            }
            let entry = &mut stored.entry;

            let Ok(rows) = serde_json::from_value::<Vec<T>>(entry.payload.clone()) else {
                continue;
            };

            let before = rows.len();
            let rows: Vec<T> = rows
                .into_iter()
                .filter(|row| !ids.contains(&row.record_id()))
                .collect();

            if rows.len() != before {
                let removed = (before - rows.len()) as u64;
                entry.total = entry.total.saturating_sub(removed);
                if let Ok(payload) = serde_json::to_value(&rows) {
                    entry.payload = payload;
                }
            }
        }
    }

    pub fn invalidate_resource(&self, resource: &str) {
        self.bump_resource(resource);
        lock(&self.entries).retain(|key, _| key.resource != resource);
    }

    pub fn clear(&self) {
        lock(&self.entries).clear();
    }

    /// Clears all cached pages and bumps [`Self::invalidation_revision`] so
    /// mounted list hooks refetch in place without losing UI state.
    pub fn invalidate_all(&self) {
        lock(&self.entries).clear();
        let revision = self.set_invalidation_revision;
        let _ = revision.try_update(|rev| *rev = rev.wrapping_add(1));
        self.resource_revisions.update(|revisions| {
            for counter in revisions.values_mut() {
                *counter = counter.wrapping_add(1);
            }
        });
    }

    pub fn cached_page_count(&self, resource: &str) -> usize {
        lock(&self.entries)
            .keys()
            .filter(|key| key.resource == resource)
            .count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use admin_core::ColumnDef;

    #[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
    struct Item {
        id: u64,
        name: String,
    }

    impl AdminResource for Item {
        const RESOURCE_NAME: &'static str = "items";
        const RESOURCE_LABEL: &'static str = "Items";
        const RESOURCE_ICON: &'static str = "▤";

        fn record_id(&self) -> RecordId {
            RecordId::Number(self.id)
        }

        fn columns() -> Vec<ColumnDef> {
            vec![ColumnDef {
                key: "name",
                label: "Name",
                sortable: true,
                searchable: true,
                is_badge: false,
                readonly: false,
            }]
        }

        fn field_value(&self, key: &str) -> String {
            if key == "name" {
                self.name.clone()
            } else {
                String::new()
            }
        }

        fn set_field_value(&mut self, key: &str, value: &str) -> bool {
            if key == "name" {
                self.name = value.to_string();
                true
            } else {
                false
            }
        }
    }

    fn owner() -> leptos::prelude::Owner {
        let owner = leptos::prelude::Owner::new();
        owner.set();
        owner
    }

    #[test]
    fn optimistic_update_is_reversible() {
        let _owner = owner();
        let client = QueryClient::new();
        let params = GetListParams::default();
        let key = QueryKey::new("items", &params);

        client.set_cached_list(
            key,
            &[
                Item {
                    id: 1,
                    name: "before".into(),
                },
                Item {
                    id: 2,
                    name: "untouched".into(),
                },
            ],
            2,
        );

        let updated = Item {
            id: 1,
            name: "after".into(),
        };
        let snapshot = client.optimistic_update("items", &updated);

        let cached = client
            .get_cached_list::<Item>(&QueryKey::new("items", &params))
            .unwrap();
        assert_eq!(cached.data[0].name, "after");

        client.rollback(snapshot);
        let restored = client
            .get_cached_list::<Item>(&QueryKey::new("items", &params))
            .unwrap();
        assert_eq!(restored.data[0].name, "before");
    }

    #[test]
    fn cache_hit_and_miss_are_counted() {
        let _owner = owner();
        let client = QueryClient::new();
        let params = GetListParams::default();
        let key = QueryKey::new("items", &params);

        assert!(client
            .get_cached_list::<Item>(&QueryKey::new("items", &params))
            .is_none());
        client.set_cached_list(key, &Vec::<Item>::new(), 0);
        assert!(client
            .get_cached_list::<Item>(&QueryKey::new("items", &params))
            .is_some());
        assert_eq!(client.hits.get_untracked(), 1);
        assert_eq!(client.misses.get_untracked(), 1);
    }

    #[test]
    fn invalidate_all_clears_entries_and_bumps_revision() {
        let _owner = owner();
        let client = QueryClient::new();
        let key = QueryKey::new("items", &GetListParams::default());
        client.set_cached_list(key, &Vec::<Item>::new(), 0);
        assert_eq!(client.cached_page_count("items"), 1);
        assert_eq!(client.invalidation_revision.get_untracked(), 0);

        client.invalidate_all();
        assert_eq!(client.cached_page_count("items"), 0);
        assert_eq!(client.invalidation_revision.get_untracked(), 1);
    }

    #[test]
    fn rollback_ignores_snapshot_after_invalidate_all() {
        let _owner = owner();
        let client = QueryClient::new();
        let key = QueryKey::new("items", &GetListParams::default());
        client.set_cached_list(
            key.clone(),
            &[Item {
                id: 1,
                name: "Ada".into(),
            }],
            1,
        );
        let snapshot = client.snapshot("items");
        assert!(!snapshot.is_empty());

        client.invalidate_all();
        client.rollback(snapshot);

        assert_eq!(client.cached_page_count("items"), 0);
        assert!(client.get_cached_list::<Item>(&key).is_none());
        assert_eq!(client.rollbacks.get_untracked(), 0);
    }

    #[test]
    fn cache_entries_are_isolated_by_source_epoch() {
        let _owner = owner();
        let client = QueryClient::new();
        let key = QueryKey::new("items", &GetListParams::default());
        client.set_cached_list_in_epoch(key.clone(), &Vec::<Item>::new(), 0, 1);

        assert!(client.get_cached_list_in_epoch::<Item>(&key, 0).is_none());
        assert!(client.get_cached_list_in_epoch::<Item>(&key, 1).is_some());
        assert!(client.get_cached_list_in_epoch::<Item>(&key, 2).is_none());
    }

    #[test]
    fn resource_revision_tracks_mutations_and_invalidation() {
        let _owner = owner();
        let client = QueryClient::new();
        assert_eq!(client.resource_revision("orders"), 0);
        assert_eq!(client.resource_revision("customers"), 0);

        // Direct bump (SSE deltas, undo/redo, post-commit).
        client.bump_resource("orders");
        assert_eq!(client.resource_revision("orders"), 1);
        assert_eq!(client.resource_revision("customers"), 0);

        // Invalidating one resource only bumps that resource.
        client.invalidate_resource("orders");
        assert_eq!(client.resource_revision("orders"), 2);
        assert_eq!(client.resource_revision("customers"), 0);

        // invalidate_all bumps every known resource and the global revision.
        let before = client.invalidation_revision.get_untracked();
        client.bump_resource("customers");
        client.invalidate_all();
        assert_eq!(client.resource_revision("orders"), 3);
        assert_eq!(client.resource_revision("customers"), 2);
        assert_eq!(
            client.invalidation_revision.get_untracked(),
            before.wrapping_add(1)
        );
    }
}
