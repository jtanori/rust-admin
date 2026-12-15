//! Runtime-swappable storage backend used by the connection registry.

use admin_core::config::{ConnectionStatus, DatabaseDriver};
use admin_core::{
    AdminResource, BatchDeleteRequest, BatchUpdateRequest, DataError, GetListResult, RecordId,
    RestListQuery,
};
use admin_db::{InMemoryBackend, SqlBackend, StorageBackend};
use async_trait::async_trait;
use serde::de::DeserializeOwned;
use serde::Serialize;
use std::sync::{Arc, RwLock as StdRwLock};
use tokio::sync::{RwLock, RwLockReadGuard};

/// Holds whichever [`StorageBackend`] is currently active for one resource.
///
/// Request handlers read `current()` on every call, so swapping the inner
/// backend takes effect immediately without restarting the router.
pub struct SwitchableBackend<T: AdminResource> {
    current: RwLock<Arc<dyn StorageBackend<T>>>,
    /// Mirrors the inner backend's driver so the synchronous `driver_kind`
    /// never lies about what is actually serving requests.
    driver: StdRwLock<DatabaseDriver>,
}

impl<T: AdminResource> SwitchableBackend<T> {
    pub fn new(backend: Arc<dyn StorageBackend<T>>) -> Self {
        let driver = backend.driver_kind();
        Self {
            current: RwLock::new(backend),
            driver: StdRwLock::new(driver),
        }
    }

    /// Clones the currently active backend handle.
    ///
    /// Prefer [`Self::read`] when a concurrent [`Self::swap`] must wait until
    /// an operation (and any follow-up work such as emitting SSE deltas) has
    /// completed.
    pub async fn current(&self) -> Arc<dyn StorageBackend<T>> {
        self.current.read().await.clone()
    }

    /// Holds the read lock on the active backend until the guard is dropped,
    /// so a concurrent [`Self::swap`] waits for the caller to finish.
    pub async fn read(&self) -> RwLockReadGuard<'_, Arc<dyn StorageBackend<T>>> {
        self.current.read().await
    }

    pub async fn swap(&self, backend: Arc<dyn StorageBackend<T>>) {
        let driver = backend.driver_kind();
        let mut current = self.current.write().await;
        *current = backend;
        if let Ok(mut current_driver) = self.driver.write() {
            *current_driver = driver;
        }
    }
}

#[async_trait]
impl<T> StorageBackend<T> for SwitchableBackend<T>
where
    T: AdminResource + Serialize + DeserializeOwned,
{
    fn driver_kind(&self) -> DatabaseDriver {
        self.driver
            .read()
            .map(|driver| *driver)
            .unwrap_or(DatabaseDriver::InMemory)
    }

    async fn health_check(&self) -> ConnectionStatus {
        self.current.read().await.health_check().await
    }

    async fn list(&self, query: &RestListQuery) -> Result<GetListResult<T>, DataError> {
        self.current.read().await.list(query).await
    }

    async fn get_one(&self, id: &RecordId) -> Result<T, DataError> {
        self.current.read().await.get_one(id).await
    }

    async fn get_many(&self, ids: &[RecordId]) -> Result<Vec<T>, DataError> {
        self.current.read().await.get_many(ids).await
    }

    async fn create(&self, record: T) -> Result<T, DataError> {
        self.current.read().await.create(record).await
    }

    async fn update(&self, id: &RecordId, record: T) -> Result<T, DataError> {
        self.current.read().await.update(id, record).await
    }

    async fn delete(&self, id: &RecordId) -> Result<(), DataError> {
        self.current.read().await.delete(id).await
    }

    async fn batch_delete(&self, req: &BatchDeleteRequest) -> Result<usize, DataError> {
        self.current.read().await.batch_delete(req).await
    }

    async fn batch_update(&self, req: &BatchUpdateRequest) -> Result<usize, DataError> {
        self.current.read().await.batch_update(req).await
    }
}

/// One resource's live row count and how many seed rows the host supplied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SwitchStats {
    pub name: String,
    pub rows: u64,
    pub seed_capacity: u64,
}

/// Type-erased handle the connection registry uses to move every resource to
/// another driver.
#[async_trait]
pub trait ErasedSwitch: Send + Sync {
    async fn switch(
        &self,
        driver: DatabaseDriver,
        uri: &str,
        max_pool_size: u32,
    ) -> Result<ConnectionStatus, String>;

    async fn health(&self) -> ConnectionStatus;

    /// Driver currently serving this resource's requests.
    fn driver(&self) -> DatabaseDriver;

    /// Current resource name, row count and seed capacity.
    async fn stats(&self) -> SwitchStats;

    /// Rebuilds this resource from the first `keep` seed rows, always on the
    /// in-memory driver. Returns the new row count.
    async fn seed_limit(&self, keep: usize) -> Result<u64, String>;
}

/// One registered resource: its live backend plus the seed used to initialise
/// a freshly selected storage driver.
pub struct SwitchTarget<T: AdminResource> {
    backend: Arc<SwitchableBackend<T>>,
    seed: Vec<T>,
}

impl<T> SwitchTarget<T>
where
    T: AdminResource + Serialize + DeserializeOwned,
{
    pub fn new(backend: Arc<SwitchableBackend<T>>, seed: Vec<T>) -> Self {
        Self { backend, seed }
    }
}

#[async_trait]
impl<T> ErasedSwitch for SwitchTarget<T>
where
    T: AdminResource + Serialize + DeserializeOwned,
{
    async fn switch(
        &self,
        driver: DatabaseDriver,
        uri: &str,
        max_pool_size: u32,
    ) -> Result<ConnectionStatus, String> {
        let backend: Arc<dyn StorageBackend<T>> = match driver {
            DatabaseDriver::InMemory => Arc::new(InMemoryBackend::new(self.seed.clone())),
            DatabaseDriver::SQLite => {
                let sql = SqlBackend::<T>::sqlite(uri, max_pool_size).await?;
                sql.seed_if_missing(&self.seed)
                    .await
                    .map_err(|error| error.to_string())?;
                Arc::new(sql)
            }
            DatabaseDriver::PostgreSQL => {
                let sql = SqlBackend::<T>::postgres(uri, max_pool_size).await?;
                sql.seed_if_missing(&self.seed)
                    .await
                    .map_err(|error| error.to_string())?;
                Arc::new(sql)
            }
            other => {
                return Err(format!(
                    "no storage adapter is implemented for {}",
                    other.label()
                ))
            }
        };

        let health = backend.health_check().await;
        if let ConnectionStatus::Error(message) = &health {
            return Err(message.clone());
        }
        self.backend.swap(backend).await;
        Ok(health)
    }

    async fn health(&self) -> ConnectionStatus {
        self.backend.health_check().await
    }

    fn driver(&self) -> DatabaseDriver {
        self.backend.driver_kind()
    }

    async fn stats(&self) -> SwitchStats {
        let rows = match self.backend.health_check().await {
            ConnectionStatus::Connected { record_count, .. } => record_count,
            _ => 0,
        };
        SwitchStats {
            name: T::RESOURCE_NAME.to_string(),
            rows,
            seed_capacity: self.seed.len() as u64,
        }
    }

    async fn seed_limit(&self, keep: usize) -> Result<u64, String> {
        let driver = self.backend.driver_kind();
        if driver != DatabaseDriver::InMemory {
            return Err(format!(
                "cannot seed resource '{}' on {}; only In-Memory can be seeded",
                T::RESOURCE_NAME,
                driver.label()
            ));
        }
        let seed: Vec<T> = self.seed.iter().take(keep).cloned().collect();
        let rows = seed.len() as u64;
        self.backend
            .swap(Arc::new(InMemoryBackend::new(seed)))
            .await;
        Ok(rows)
    }
}
