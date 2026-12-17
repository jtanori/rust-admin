//! The `StorageBackend<T>` contract and the in-memory adapter.

use admin_core::config::{ConnectionStatus, DatabaseDriver};
use admin_core::querying::apply_list_query;
use admin_core::trash::{
    is_soft_deleted, iso_timestamp_now, restore_in_place, soft_delete_in_place,
};
use admin_core::{
    compute_aggregate, validate_aggregate_query, AdminResource, AggregateQuery, AggregateResult,
    BatchDeleteRequest, BatchUpdateRequest, DataError, GetListResult, RecordId, RestListQuery,
};
use async_trait::async_trait;
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::RwLock;

pub(crate) fn soft_delete_unsupported<T: AdminResource>(operation: &str) -> DataError {
    DataError::Custom(format!(
        "{operation} is not supported: resource '{}' does not enable soft delete",
        T::RESOURCE_NAME
    ))
}

pub(crate) fn missing_deleted_at_field<T: AdminResource>() -> DataError {
    DataError::Custom(format!(
        "resource '{}' declares soft delete without a writable `deleted_at` field",
        T::RESOURCE_NAME
    ))
}

/// Universal backend contract: `admin-axum` runs over any implementation.
#[async_trait]
pub trait StorageBackend<T: AdminResource>: Send + Sync + 'static {
    fn driver_kind(&self) -> DatabaseDriver;

    /// Performs a real round trip and reports latency + record count.
    async fn health_check(&self) -> ConnectionStatus;

    async fn list(&self, query: &RestListQuery) -> Result<GetListResult<T>, DataError>;

    /// Aggregates active (non-soft-deleted) records without cloning or
    /// paginating the entire table across the wire.
    async fn aggregate(&self, query: &AggregateQuery) -> Result<AggregateResult, DataError> {
        let _ = query;
        Err(DataError::Custom(format!(
            "aggregate is not supported by storage backend for '{}'",
            T::RESOURCE_NAME
        )))
    }
    async fn get_one(&self, id: &RecordId) -> Result<T, DataError>;
    async fn get_many(&self, ids: &[RecordId]) -> Result<Vec<T>, DataError>;
    async fn create(&self, record: T) -> Result<T, DataError>;
    async fn update(&self, id: &RecordId, record: T) -> Result<T, DataError>;
    /// Updates `id` only while the stored row is still active when
    /// `T::supports_soft_delete()` is `true`. Returns [`DataError::Conflict`]
    /// if the row exists but was concurrently soft-deleted, or
    /// [`DataError::NotFound`] if the row does not exist.
    ///
    /// Fails closed when `T::supports_soft_delete()` is `true` so a custom
    /// backend cannot silently overwrite a soft-deleted row via [`Self::update`].
    async fn update_if_active(&self, id: &RecordId, record: T) -> Result<T, DataError> {
        if T::supports_soft_delete() {
            return Err(DataError::Custom(format!(
                "storage backend for '{}' does not implement atomic update_if_active",
                T::RESOURCE_NAME
            )));
        }
        self.update(id, record).await
    }
    /// Soft-deletes `id` when `T::supports_soft_delete()` is `true`; otherwise
    /// removes the row permanently.
    async fn delete(&self, id: &RecordId) -> Result<(), DataError>;
    /// Soft-deletes each matching active row when `T::supports_soft_delete()`
    /// is `true`; otherwise removes matching rows permanently.
    async fn batch_delete(&self, req: &BatchDeleteRequest) -> Result<usize, DataError>;
    async fn batch_update(&self, req: &BatchUpdateRequest) -> Result<usize, DataError>;
    /// Like [`Self::batch_update`], but restricts updates to rows that are
    /// currently active when `T::supports_soft_delete()` is `true`, checked
    /// atomically at the storage layer.
    ///
    /// Fails closed when `T::supports_soft_delete()` is `true` so a custom
    /// backend cannot silently mutate soft-deleted rows via [`Self::batch_update`].
    async fn batch_update_active(&self, req: &BatchUpdateRequest) -> Result<usize, DataError> {
        if T::supports_soft_delete() {
            return Err(DataError::Custom(format!(
                "storage backend for '{}' does not implement atomic batch_update_active",
                T::RESOURCE_NAME
            )));
        }
        self.batch_update(req).await
    }

    /// Restores a single soft-deleted record. Returns [`DataError::NotFound`]
    /// if missing, [`DataError::Conflict`] if the record is already active.
    async fn restore(&self, id: &RecordId) -> Result<T, DataError> {
        let _ = id;
        Err(soft_delete_unsupported::<T>("restore"))
    }

    /// Restores each distinct matching soft-deleted record (skipping missing or
    /// already-active rows) and returns the restored records.
    async fn restore_many(&self, ids: &[RecordId]) -> Result<Vec<T>, DataError> {
        let _ = ids;
        Err(soft_delete_unsupported::<T>("restore"))
    }

    /// Permanently removes a soft-deleted record. Refuses to purge an active
    /// record ([`DataError::Conflict`]).
    async fn purge(&self, id: &RecordId) -> Result<(), DataError> {
        let _ = id;
        Err(soft_delete_unsupported::<T>("purge"))
    }

    /// Permanently removes each distinct matching soft-deleted record (skipping
    /// missing or active rows) and returns the purged IDs.
    async fn purge_many(&self, ids: &[RecordId]) -> Result<Vec<RecordId>, DataError> {
        let _ = ids;
        Err(soft_delete_unsupported::<T>("purge"))
    }
}

/// Thread-safe in-memory store. The default zero-setup backend.
pub struct InMemoryBackend<T> {
    data: Arc<RwLock<Vec<T>>>,
}

impl<T> Clone for InMemoryBackend<T> {
    fn clone(&self) -> Self {
        Self {
            data: self.data.clone(),
        }
    }
}

impl<T: AdminResource> InMemoryBackend<T> {
    pub fn new(seed: Vec<T>) -> Self {
        Self {
            data: Arc::new(RwLock::new(seed)),
        }
    }

    pub async fn len(&self) -> usize {
        self.data.read().await.len()
    }

    pub async fn is_empty(&self) -> bool {
        self.len().await == 0
    }
}

#[async_trait]
impl<T> StorageBackend<T> for InMemoryBackend<T>
where
    T: AdminResource + serde::Serialize + serde::de::DeserializeOwned,
{
    fn driver_kind(&self) -> DatabaseDriver {
        DatabaseDriver::InMemory
    }

    async fn health_check(&self) -> ConnectionStatus {
        let started = Instant::now();
        let count = self.data.read().await.len() as u64;
        ConnectionStatus::Connected {
            latency_ms: started.elapsed().as_millis() as u64,
            record_count: count,
        }
    }

    async fn list(&self, query: &RestListQuery) -> Result<GetListResult<T>, DataError> {
        let guard = self.data.read().await;
        Ok(apply_list_query(&guard, query))
    }

    async fn aggregate(&self, query: &AggregateQuery) -> Result<AggregateResult, DataError> {
        validate_aggregate_query::<T>(query).map_err(DataError::Serialization)?;
        let guard = self.data.read().await;
        Ok(compute_aggregate(&guard, query))
    }

    async fn get_one(&self, id: &RecordId) -> Result<T, DataError> {
        let guard = self.data.read().await;
        guard
            .iter()
            .find(|record| &record.record_id() == id)
            .cloned()
            .ok_or_else(|| DataError::NotFound(id.to_string()))
    }

    async fn get_many(&self, ids: &[RecordId]) -> Result<Vec<T>, DataError> {
        let guard = self.data.read().await;
        Ok(ids
            .iter()
            .filter_map(|id| {
                guard
                    .iter()
                    .find(|record| &record.record_id() == id)
                    .cloned()
            })
            .collect())
    }

    async fn create(&self, record: T) -> Result<T, DataError> {
        let mut guard = self.data.write().await;
        let id = record.record_id();
        if guard.iter().any(|existing| existing.record_id() == id) {
            return Err(DataError::Custom(format!(
                "record #{id} already exists in {}",
                T::RESOURCE_NAME
            )));
        }
        guard.insert(0, record.clone());
        Ok(record)
    }

    async fn update(&self, id: &RecordId, record: T) -> Result<T, DataError> {
        let mut guard = self.data.write().await;
        let Some(slot) = guard
            .iter_mut()
            .find(|existing| &existing.record_id() == id)
        else {
            return Err(DataError::NotFound(id.to_string()));
        };
        *slot = record.clone();
        Ok(record)
    }

    async fn update_if_active(&self, id: &RecordId, record: T) -> Result<T, DataError> {
        if !T::supports_soft_delete() {
            return self.update(id, record).await;
        }
        let mut guard = self.data.write().await;
        let Some(slot) = guard
            .iter_mut()
            .find(|existing| &existing.record_id() == id)
        else {
            return Err(DataError::NotFound(id.to_string()));
        };
        if is_soft_deleted(slot) {
            return Err(DataError::Conflict(format!(
                "record #{id} in {} was soft-deleted concurrently",
                T::RESOURCE_NAME
            )));
        }
        *slot = record.clone();
        Ok(record)
    }

    async fn delete(&self, id: &RecordId) -> Result<(), DataError> {
        let mut guard = self.data.write().await;
        if T::supports_soft_delete() {
            let Some(slot) = guard.iter_mut().find(|record| &record.record_id() == id) else {
                return Err(DataError::NotFound(id.to_string()));
            };
            if is_soft_deleted(slot) {
                return Err(DataError::NotFound(id.to_string()));
            }
            let timestamp = iso_timestamp_now();
            if !soft_delete_in_place(slot, &timestamp) {
                return Err(missing_deleted_at_field::<T>());
            }
            return Ok(());
        }
        let before = guard.len();
        guard.retain(|record| &record.record_id() != id);
        if guard.len() == before {
            Err(DataError::NotFound(id.to_string()))
        } else {
            Ok(())
        }
    }

    async fn batch_delete(&self, req: &BatchDeleteRequest) -> Result<usize, DataError> {
        let mut guard = self.data.write().await;
        let wanted: HashSet<&RecordId> = req.ids.iter().collect();
        if wanted.is_empty() {
            return Ok(0);
        }
        if T::supports_soft_delete() {
            let timestamp = iso_timestamp_now();
            // Stage all mutations before committing into `guard` so an error
            // (e.g. a malformed custom resource lacking `deleted_at`) leaves
            // the store untouched.
            let mut staged: Vec<(usize, T)> = Vec::new();
            for (idx, record) in guard.iter().enumerate() {
                if wanted.contains(&record.record_id()) && !is_soft_deleted(record) {
                    let mut next = record.clone();
                    if !soft_delete_in_place(&mut next, &timestamp) {
                        return Err(missing_deleted_at_field::<T>());
                    }
                    staged.push((idx, next));
                }
            }
            let moved = staged.len();
            for (idx, next) in staged {
                guard[idx] = next;
            }
            return Ok(moved);
        }
        let before = guard.len();
        guard.retain(|record| !wanted.contains(&record.record_id()));
        Ok(before - guard.len())
    }

    async fn batch_update(&self, req: &BatchUpdateRequest) -> Result<usize, DataError> {
        let mut guard = self.data.write().await;
        let mut updated = 0;
        for record in guard.iter_mut() {
            if req.ids.contains(&record.record_id())
                && record.set_field_value(&req.field, &req.value)
            {
                updated += 1;
            }
        }
        Ok(updated)
    }

    async fn batch_update_active(&self, req: &BatchUpdateRequest) -> Result<usize, DataError> {
        if !T::supports_soft_delete() {
            return self.batch_update(req).await;
        }
        let wanted: HashSet<&RecordId> = req.ids.iter().collect();
        if wanted.is_empty() {
            return Ok(0);
        }
        let mut guard = self.data.write().await;
        let mut updated = 0usize;
        for record in guard.iter_mut() {
            if wanted.contains(&record.record_id())
                && !is_soft_deleted(record)
                && record.set_field_value(&req.field, &req.value)
            {
                updated += 1;
            }
        }
        Ok(updated)
    }

    async fn restore(&self, id: &RecordId) -> Result<T, DataError> {
        if !T::supports_soft_delete() {
            return Err(soft_delete_unsupported::<T>("restore"));
        }
        let mut guard = self.data.write().await;
        let Some(slot) = guard.iter_mut().find(|record| &record.record_id() == id) else {
            return Err(DataError::NotFound(id.to_string()));
        };
        if !is_soft_deleted(slot) {
            return Err(DataError::Conflict(format!(
                "record #{id} in {} is not in the recycle bin",
                T::RESOURCE_NAME
            )));
        }
        if !restore_in_place(slot) {
            return Err(missing_deleted_at_field::<T>());
        }
        Ok(slot.clone())
    }

    async fn restore_many(&self, ids: &[RecordId]) -> Result<Vec<T>, DataError> {
        if !T::supports_soft_delete() {
            return Err(soft_delete_unsupported::<T>("restore"));
        }
        let wanted: HashSet<&RecordId> = ids.iter().collect();
        if wanted.is_empty() {
            return Ok(Vec::new());
        }
        let mut guard = self.data.write().await;
        let mut restored = Vec::new();
        for record in guard.iter_mut() {
            if wanted.contains(&record.record_id()) && is_soft_deleted(record) {
                if !restore_in_place(record) {
                    return Err(missing_deleted_at_field::<T>());
                }
                restored.push(record.clone());
            }
        }
        Ok(restored)
    }

    async fn purge(&self, id: &RecordId) -> Result<(), DataError> {
        if !T::supports_soft_delete() {
            return Err(soft_delete_unsupported::<T>("purge"));
        }
        let mut guard = self.data.write().await;
        let Some(position) = guard.iter().position(|record| &record.record_id() == id) else {
            return Err(DataError::NotFound(id.to_string()));
        };
        if !is_soft_deleted(&guard[position]) {
            return Err(DataError::Conflict(format!(
                "record #{id} in {} is active and cannot be purged; soft-delete it first",
                T::RESOURCE_NAME
            )));
        }
        guard.remove(position);
        Ok(())
    }

    async fn purge_many(&self, ids: &[RecordId]) -> Result<Vec<RecordId>, DataError> {
        if !T::supports_soft_delete() {
            return Err(soft_delete_unsupported::<T>("purge"));
        }
        let wanted: HashSet<&RecordId> = ids.iter().collect();
        if wanted.is_empty() {
            return Ok(Vec::new());
        }
        let mut guard = self.data.write().await;
        let mut purged = Vec::new();
        guard.retain(|record| {
            let id = record.record_id();
            if wanted.contains(&id) && is_soft_deleted(record) {
                purged.push(id);
                false
            } else {
                true
            }
        });
        Ok(purged)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use admin_core::trash::{soft_delete_in_place, TrashFilter};
    use admin_core::{ColumnDef, GetListParams};

    #[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
    struct Note {
        id: u64,
        title: String,
        deleted_at: String,
    }

    impl AdminResource for Note {
        const RESOURCE_NAME: &'static str = "notes";
        const RESOURCE_LABEL: &'static str = "Notes";
        const RESOURCE_ICON: &'static str = "✎";

        fn record_id(&self) -> RecordId {
            RecordId::Number(self.id)
        }

        fn columns() -> Vec<ColumnDef> {
            vec![ColumnDef {
                key: "title",
                label: "Title",
                sortable: true,
                searchable: true,
                is_badge: false,
                readonly: false,
            }]
        }

        fn field_value(&self, key: &str) -> String {
            match key {
                "id" => self.id.to_string(),
                "title" => self.title.clone(),
                "deleted_at" => self.deleted_at.clone(),
                _ => String::new(),
            }
        }

        fn set_field_value(&mut self, key: &str, value: &str) -> bool {
            match key {
                "title" => {
                    self.title = value.to_string();
                    true
                }
                "deleted_at" => {
                    self.deleted_at = value.to_string();
                    true
                }
                _ => false,
            }
        }
    }

    fn seed() -> Vec<Note> {
        vec![
            Note {
                id: 1,
                title: "Alpha".into(),
                deleted_at: String::new(),
            },
            Note {
                id: 2,
                title: "Beta".into(),
                deleted_at: String::new(),
            },
        ]
    }

    #[tokio::test]
    async fn in_memory_crud_and_batch() {
        let backend = InMemoryBackend::new(seed());

        let health = backend.health_check().await;
        assert!(matches!(
            health,
            ConnectionStatus::Connected {
                record_count: 2,
                ..
            }
        ));

        let created = backend
            .create(Note {
                id: 3,
                title: "Gamma".into(),
                deleted_at: String::new(),
            })
            .await
            .unwrap();
        assert_eq!(created.id, 3);
        assert!(backend
            .create(Note {
                id: 3,
                title: "Duplicate".into(),
                deleted_at: String::new(),
            })
            .await
            .is_err());

        let updated = backend
            .update(
                &RecordId::Number(1),
                Note {
                    id: 1,
                    title: "Alpha 2".into(),
                    deleted_at: String::new(),
                },
            )
            .await
            .unwrap();
        assert_eq!(updated.title, "Alpha 2");

        let changed = backend
            .batch_update(&BatchUpdateRequest::new(
                vec![RecordId::Number(1), RecordId::Number(2)],
                "title",
                "Renamed",
            ))
            .await
            .unwrap();
        assert_eq!(changed, 2);

        let deleted = backend
            .batch_delete(&BatchDeleteRequest::new(vec![RecordId::Number(2)]))
            .await
            .unwrap();
        assert_eq!(deleted, 1);
        assert!(backend.get_one(&RecordId::Number(2)).await.is_err());
    }

    #[tokio::test]
    async fn in_memory_honours_trash_and_structured_filters() {
        let mut rows = seed();
        soft_delete_in_place(&mut rows[1], "2026-01-01T00:00:00Z");
        let backend = InMemoryBackend::new(rows);

        let active = backend.list(&RestListQuery::default()).await.unwrap();
        assert_eq!(active.total, 1);
        assert_eq!(active.data[0].id, 1);

        let bin = backend
            .list(&RestListQuery {
                trash: TrashFilter::DeletedOnly,
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(bin.total, 1);
        assert_eq!(bin.data[0].id, 2);

        // Retrieval by id still works for soft-deleted rows.
        assert!(backend.get_one(&RecordId::Number(2)).await.is_ok());

        let mut filtered = RestListQuery {
            page: Some(1),
            per_page: Some(10),
            ..Default::default()
        };
        filtered.filters.insert("id".into(), serde_json::json!("1"));
        let result = backend.list(&filtered).await.unwrap();
        assert_eq!(result.total, 1);
        assert_eq!(result.data[0].id, 1);
        let _ = GetListParams::default();
    }

    #[tokio::test]
    async fn reference_style_filters_run_before_pagination() {
        let backend = InMemoryBackend::new(seed());

        // Both notes are active: a master-detail predicate applied before
        // pagination reports a total of 2 while returning a single-row page.
        let mut query = RestListQuery {
            page: Some(1),
            per_page: Some(1),
            ..Default::default()
        };
        query
            .filters
            .insert("deleted_at".into(), serde_json::json!("__empty__"));

        let result = backend.list(&query).await.unwrap();
        assert_eq!(result.total, 2, "filter must run before pagination");
        assert_eq!(result.data.len(), 1);
        assert_eq!(result.data[0].id, 1);
    }

    #[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
    struct SoftNote {
        id: u64,
        title: String,
        deleted_at: String,
    }

    impl AdminResource for SoftNote {
        const RESOURCE_NAME: &'static str = "soft_notes";
        const RESOURCE_LABEL: &'static str = "Soft Notes";
        const RESOURCE_ICON: &'static str = "▤";

        fn record_id(&self) -> RecordId {
            RecordId::Number(self.id)
        }

        fn columns() -> Vec<admin_core::ColumnDef> {
            Vec::new()
        }

        fn field_value(&self, key: &str) -> String {
            match key {
                "id" => self.id.to_string(),
                "title" => self.title.clone(),
                "deleted_at" => self.deleted_at.clone(),
                _ => String::new(),
            }
        }

        fn set_field_value(&mut self, key: &str, value: &str) -> bool {
            match key {
                "title" => {
                    self.title = value.to_string();
                    true
                }
                "deleted_at" => {
                    self.deleted_at = value.to_string();
                    true
                }
                _ => false,
            }
        }

        fn supports_soft_delete() -> bool {
            true
        }
    }

    #[tokio::test]
    async fn in_memory_soft_delete_restore_and_purge_lifecycle() {
        let hard = InMemoryBackend::new(vec![Note {
            id: 1,
            title: "h".into(),
            deleted_at: String::new(),
        }]);
        assert!(matches!(
            hard.restore(&RecordId::Number(1)).await,
            Err(DataError::Custom(_))
        ));
        assert!(matches!(
            hard.purge(&RecordId::Number(1)).await,
            Err(DataError::Custom(_))
        ));
        hard.delete(&RecordId::Number(1)).await.unwrap();
        assert!(hard.get_one(&RecordId::Number(1)).await.is_err());

        let backend = InMemoryBackend::new(vec![
            SoftNote {
                id: 1,
                title: "a".into(),
                deleted_at: String::new(),
            },
            SoftNote {
                id: 2,
                title: "b".into(),
                deleted_at: String::new(),
            },
            SoftNote {
                id: 3,
                title: "c".into(),
                deleted_at: String::new(),
            },
        ]);

        assert!(matches!(
            backend.restore(&RecordId::Number(1)).await,
            Err(DataError::Conflict(_))
        ));
        assert!(matches!(
            backend.purge(&RecordId::Number(1)).await,
            Err(DataError::Conflict(_))
        ));

        backend.delete(&RecordId::Number(1)).await.unwrap();
        assert!(matches!(
            backend.delete(&RecordId::Number(1)).await,
            Err(DataError::NotFound(_))
        ));

        let moved = backend
            .batch_delete(&BatchDeleteRequest::new(vec![
                RecordId::Number(1),
                RecordId::Number(2),
                RecordId::Number(2),
            ]))
            .await
            .unwrap();
        assert_eq!(moved, 1);

        let trashed = backend
            .list(&RestListQuery {
                trash: admin_core::trash::TrashFilter::DeletedOnly,
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(trashed.total, 2);

        let restored = backend.restore(&RecordId::Number(1)).await.unwrap();
        assert!(restored.deleted_at.is_empty());

        let purged_many = backend
            .purge_many(&[
                RecordId::Number(1),
                RecordId::Number(2),
                RecordId::Number(2),
            ])
            .await
            .unwrap();
        assert_eq!(purged_many, vec![RecordId::Number(2)]);
        assert!(backend.get_one(&RecordId::Number(2)).await.is_err());

        backend.delete(&RecordId::Number(1)).await.unwrap();
        let restored_many = backend
            .restore_many(&[
                RecordId::Number(1),
                RecordId::Number(1),
                RecordId::Number(3),
            ])
            .await
            .unwrap();
        assert_eq!(restored_many.len(), 1);
    }
}
