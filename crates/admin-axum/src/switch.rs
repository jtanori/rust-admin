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
use tokio::sync::RwLock;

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

    pub async fn current(&self) -> Arc<dyn StorageBackend<T>> {
        self.current.read().await.clone()
    }

    pub async fn swap(&self, backend: Arc<dyn StorageBackend<T>>) {
        let driver = backend.driver_kind();
        *self.current.write().await = backend;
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
        self.current().await.health_check().await
    }

    async fn list(&self, query: &RestListQuery) -> Result<GetListResult<T>, DataError> {
        self.current().await.list(query).await
    }

    async fn get_one(&self, id: &RecordId) -> Result<T, DataError> {
        self.current().await.get_one(id).await
    }

    async fn get_many(&self, ids: &[RecordId]) -> Result<Vec<T>, DataError> {
        self.current().await.get_many(ids).await
    }

    async fn create(&self, record: T) -> Result<T, DataError> {
        self.current().await.create(record).await
    }

    async fn update(&self, id: &RecordId, record: T) -> Result<T, DataError> {
        self.current().await.update(id, record).await
    }

    async fn delete(&self, id: &RecordId) -> Result<(), DataError> {
        self.current().await.delete(id).await
    }

    async fn batch_delete(&self, req: &BatchDeleteRequest) -> Result<usize, DataError> {
        self.current().await.batch_delete(req).await
    }

    async fn batch_update(&self, req: &BatchUpdateRequest) -> Result<usize, DataError> {
        self.current().await.batch_update(req).await
    }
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
}
