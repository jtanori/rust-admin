//! The `StorageBackend<T>` contract and the in-memory adapter.

use admin_core::config::{ConnectionStatus, DatabaseDriver};
use admin_core::querying::apply_list_query;
use admin_core::{
    AdminResource, BatchDeleteRequest, BatchUpdateRequest, DataError, GetListResult, RecordId,
    RestListQuery,
};
use async_trait::async_trait;
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::RwLock;

/// Universal backend contract: `admin-axum` runs over any implementation.
#[async_trait]
pub trait StorageBackend<T: AdminResource>: Send + Sync + 'static {
    fn driver_kind(&self) -> DatabaseDriver;

    /// Performs a real round trip and reports latency + record count.
    async fn health_check(&self) -> ConnectionStatus;

    async fn list(&self, query: &RestListQuery) -> Result<GetListResult<T>, DataError>;
    async fn get_one(&self, id: &RecordId) -> Result<T, DataError>;
    async fn get_many(&self, ids: &[RecordId]) -> Result<Vec<T>, DataError>;
    async fn create(&self, record: T) -> Result<T, DataError>;
    async fn update(&self, id: &RecordId, record: T) -> Result<T, DataError>;
    async fn delete(&self, id: &RecordId) -> Result<(), DataError>;
    async fn batch_delete(&self, req: &BatchDeleteRequest) -> Result<usize, DataError>;
    async fn batch_update(&self, req: &BatchUpdateRequest) -> Result<usize, DataError>;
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

    async fn delete(&self, id: &RecordId) -> Result<(), DataError> {
        let mut guard = self.data.write().await;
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
        let before = guard.len();
        guard.retain(|record| !req.ids.contains(&record.record_id()));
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
}
