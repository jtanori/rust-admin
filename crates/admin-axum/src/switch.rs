//! Runtime-swappable storage backend used by the connection registry.

use admin_core::config::{ConnectionStatus, DatabaseDriver};
use admin_core::{
    AdminResource, AggregateQuery, AggregateResult, BatchDeleteRequest, BatchUpdateRequest,
    DataError, GetListResult, RecordId, RestListQuery,
};
use admin_db::{InMemoryBackend, SqlBackend, StorageBackend};
use async_trait::async_trait;
use serde::de::DeserializeOwned;
use serde::Serialize;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, RwLock as StdRwLock};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::{RwLock, RwLockReadGuard};

/// Monotonic counter shared across every backend swap and static state in this
/// process so two distinct active backends never share the same generation.
pub(crate) fn next_generation_token() -> String {
    static BOOT_NONCE: OnceLock<u128> = OnceLock::new();
    static NEXT_SEQ: AtomicU64 = AtomicU64::new(1);
    let nonce = *BOOT_NONCE.get_or_init(|| {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let pid = std::process::id() as u128;
        nanos ^ (pid << 64)
    });
    let seq = NEXT_SEQ.fetch_add(1, Ordering::SeqCst);
    format!("{nonce:x}-{seq}")
}

/// Holds whichever [`StorageBackend`] is currently active for one resource.
///
/// Request handlers read `current()` on every call, so swapping the inner
/// backend takes effect immediately without restarting the router.
pub struct SwitchableBackend<T: AdminResource> {
    current: RwLock<Arc<dyn StorageBackend<T>>>,
    /// Mirrors the inner backend's driver so the synchronous `driver_kind`
    /// never lies about what is actually serving requests.
    driver: StdRwLock<DatabaseDriver>,
    /// Opaque `<boot_nonce>-<seq>` generation token updated atomically inside
    /// [`Self::swap`] while holding the write lock on `current`.
    generation: StdRwLock<String>,
}

impl<T: AdminResource> SwitchableBackend<T> {
    pub fn new(backend: Arc<dyn StorageBackend<T>>) -> Self {
        let driver = backend.driver_kind();
        Self {
            current: RwLock::new(backend),
            driver: StdRwLock::new(driver),
            generation: StdRwLock::new(next_generation_token()),
        }
    }

    /// Returns the opaque generation token of the currently active backend.
    ///
    /// Callers that also need the token to stay fixed across a read or write
    /// should hold [`Self::read`] while reading the token and executing.
    pub fn generation(&self) -> String {
        self.generation
            .read()
            .map(|g| g.clone())
            .unwrap_or_default()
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
        // Allocate the sequence token while holding the write lock so
        // concurrent swaps can never publish generations out of order.
        let next_gen = next_generation_token();
        *current = backend;
        if let Ok(mut current_driver) = self.driver.write() {
            *current_driver = driver;
        }
        if let Ok(mut current_gen) = self.generation.write() {
            *current_gen = next_gen;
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

    async fn aggregate(&self, query: &AggregateQuery) -> Result<AggregateResult, DataError> {
        self.current.read().await.aggregate(query).await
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

    async fn update_if_active(&self, id: &RecordId, record: T) -> Result<T, DataError> {
        self.current.read().await.update_if_active(id, record).await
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

    async fn batch_update_active(&self, req: &BatchUpdateRequest) -> Result<usize, DataError> {
        self.current.read().await.batch_update_active(req).await
    }

    async fn restore(&self, id: &RecordId) -> Result<T, DataError> {
        self.current.read().await.restore(id).await
    }

    async fn restore_many(&self, ids: &[RecordId]) -> Result<Vec<T>, DataError> {
        self.current.read().await.restore_many(ids).await
    }

    async fn purge(&self, id: &RecordId) -> Result<(), DataError> {
        self.current.read().await.purge(id).await
    }

    async fn purge_many(&self, ids: &[RecordId]) -> Result<Vec<RecordId>, DataError> {
        self.current.read().await.purge_many(ids).await
    }
}

/// Opaque capture of one resource's active backend.
///
/// [`ErasedSwitch::snapshot`] returns one before a runtime switch and
/// [`ErasedSwitch::restore`] puts the exact same backend instance back — same
/// rows, same connection pool — so a failed activation never leaves a resource
/// on a fresh, empty or re-seeded backend.
pub struct BackendSnapshot(Box<dyn std::any::Any + Send + Sync>);

impl std::fmt::Debug for BackendSnapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("BackendSnapshot(..)")
    }
}

impl BackendSnapshot {
    /// Wraps any `Send + Sync` state an [`ErasedSwitch`] implementation wants to
    /// hand back to [`ErasedSwitch::restore`].
    pub fn new<B: Send + Sync + 'static>(backend: B) -> Self {
        Self(Box::new(backend))
    }

    /// Unwraps a snapshot captured by the same implementation and type.
    pub fn downcast<B: Send + Sync + 'static>(self) -> Result<B, String> {
        self.0
            .downcast::<B>()
            .map(|captured| *captured)
            .map_err(|_| "backend snapshot was captured for a different resource type".to_string())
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

    /// Builds and health-checks a replacement backend without activating it so
    /// a multi-resource activation can commit every resource atomically under
    /// the router's profile revision write lock (or discard all staged backends
    /// on failure without exposing a partial or rolled-back state).
    async fn prepare(
        &self,
        driver: DatabaseDriver,
        uri: &str,
        max_pool_size: u32,
    ) -> Result<(BackendSnapshot, ConnectionStatus), String>;

    async fn health(&self) -> ConnectionStatus;

    /// Driver currently serving this resource's requests.
    fn driver(&self) -> DatabaseDriver;

    /// Current resource name, row count and seed capacity.
    async fn stats(&self) -> SwitchStats;

    /// Rebuilds this resource from the first `keep` seed rows, always on the
    /// in-memory driver. Returns the new row count.
    async fn seed_limit(&self, keep: usize) -> Result<u64, String>;

    /// Captures the backend currently serving this resource so a failed
    /// activation can put back the *exact* prior backend instance.
    async fn snapshot(&self) -> BackendSnapshot;

    /// Re-activates a backend previously captured by [`Self::snapshot`].
    async fn restore(&self, snapshot: BackendSnapshot) -> Result<(), String>;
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
        let (prepared, health) = self.prepare(driver, uri, max_pool_size).await?;
        self.restore(prepared).await?;
        Ok(health)
    }

    async fn prepare(
        &self,
        driver: DatabaseDriver,
        uri: &str,
        max_pool_size: u32,
    ) -> Result<(BackendSnapshot, ConnectionStatus), String> {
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
        Ok((BackendSnapshot::new(backend), health))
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

    async fn snapshot(&self) -> BackendSnapshot {
        BackendSnapshot::new(self.backend.current().await)
    }

    async fn restore(&self, snapshot: BackendSnapshot) -> Result<(), String> {
        let backend: Arc<dyn StorageBackend<T>> = snapshot.downcast()?;
        self.backend.swap(backend).await;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use admin_core::ColumnDef;

    #[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
    struct Note {
        id: u64,
        title: String,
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
                _ => String::new(),
            }
        }
    }

    fn seed() -> Vec<Note> {
        vec![Note {
            id: 1,
            title: "Alpha".into(),
        }]
    }

    #[tokio::test]
    async fn restore_puts_back_the_exact_prior_backend_with_live_writes() {
        let switchable = Arc::new(SwitchableBackend::<Note>::new(Arc::new(
            InMemoryBackend::new(seed()),
        )));
        let target = SwitchTarget::new(switchable.clone(), seed());

        // A live write lands in the currently active backend.
        let live = switchable.current().await;
        live.create(Note {
            id: 2,
            title: "Live row".into(),
        })
        .await
        .unwrap();

        // Snapshot, then run a switch that would rebuild the seed from scratch.
        let snapshot = target.snapshot().await;
        let switched = target
            .switch(DatabaseDriver::InMemory, "memory://local", 1)
            .await;
        assert!(switched.is_ok());
        let rebuilt = switchable.current().await;
        let rebuilt_rows = rebuilt.list(&RestListQuery::default()).await.unwrap();
        assert_eq!(
            rebuilt_rows.total, 1,
            "a fresh in-memory switch only holds the seed"
        );

        // Restoring the snapshot resurrects the live row.
        target.restore(snapshot).await.unwrap();
        let restored = switchable.current().await;
        let restored_rows = restored.list(&RestListQuery::default()).await.unwrap();
        assert_eq!(restored_rows.total, 2);
        assert!(restored_rows
            .data
            .iter()
            .any(|note| note.title == "Live row"));
    }
}
