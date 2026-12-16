//! Persistent SQLite / PostgreSQL backend.
//!
//! Rows are stored as JSON documents in a single portable table:
//!
//! ```sql
//! admin_records(resource TEXT, id TEXT, payload TEXT, deleted_at TEXT, updated_at BIGINT,
//!               PRIMARY KEY (resource, id))
//! ```
//!
//! This lets *any* `AdminResource` persist without per-struct DDL. Query
//! semantics (search, structured filters, trash, sorting, pagination) are
//! applied by [`admin_core::querying::apply_list_query`] after loading the
//! resource's rows, so the three backends can never disagree.

use crate::backend::{missing_deleted_at_field, soft_delete_unsupported, StorageBackend};
use admin_core::config::{ConnectionStatus, DatabaseDriver};
use admin_core::querying::apply_list_query;
use admin_core::trash::{
    is_soft_deleted, iso_timestamp_now, restore_in_place, soft_delete_in_place,
};
use admin_core::{
    AdminResource, BatchDeleteRequest, BatchUpdateRequest, DataError, GetListResult, RecordId,
    RestListQuery,
};
use async_trait::async_trait;
use sqlx::postgres::PgPoolOptions;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::QueryBuilder;
use std::collections::HashSet;
use std::marker::PhantomData;
use std::str::FromStr;
use std::time::{Duration, Instant};

pub const DEFAULT_TABLE: &str = "admin_records";

#[derive(Clone)]
pub enum SqlPool {
    Sqlite(sqlx::SqlitePool),
    Postgres(sqlx::PgPool),
}

impl SqlPool {
    pub fn driver(&self) -> DatabaseDriver {
        match self {
            SqlPool::Sqlite(_) => DatabaseDriver::SQLite,
            SqlPool::Postgres(_) => DatabaseDriver::PostgreSQL,
        }
    }

    pub async fn close(&self) {
        match self {
            SqlPool::Sqlite(pool) => pool.close().await,
            SqlPool::Postgres(pool) => pool.close().await,
        }
    }
}

fn sqlite_path_from_uri(uri: &str) -> Option<String> {
    let rest = uri
        .strip_prefix("sqlite://")
        .or_else(|| uri.strip_prefix("sqlite:"))?;
    let path = rest.split('?').next().unwrap_or(rest);
    Some(path.to_string())
}

/// Opens (and creates, if needed) a SQLite pool for an URI such as
/// `sqlite://./data/rust_admin.db` or `sqlite::memory:`.
pub async fn connect_sqlite(uri: &str, max_connections: u32) -> Result<sqlx::SqlitePool, String> {
    let path = sqlite_path_from_uri(uri).ok_or_else(|| format!("invalid SQLite URI: {uri}"))?;
    if path != ":memory:" && !path.is_empty() {
        if let Some(parent) = std::path::Path::new(&path).parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
            }
        }
    }

    let options = SqliteConnectOptions::from_str(uri)
        .map_err(|error| format!("invalid SQLite URI: {error}"))?
        .create_if_missing(true)
        .foreign_keys(true);

    SqlitePoolOptions::new()
        .max_connections(max_connections.max(1))
        .acquire_timeout(Duration::from_secs(5))
        .connect_with(options)
        .await
        .map_err(|error| format!("failed to open SQLite database: {error}"))
}

pub async fn connect_postgres(uri: &str, max_connections: u32) -> Result<sqlx::PgPool, String> {
    PgPoolOptions::new()
        .max_connections(max_connections.max(1))
        .acquire_timeout(Duration::from_secs(5))
        .connect(uri)
        .await
        .map_err(|error| format!("failed to connect to PostgreSQL: {error}"))
}

macro_rules! sql_driver_ops {
    ($module:ident, $db:ty, $pool:ty) => {
        mod $module {
            use super::*;
            type Pool = $pool;

            fn map_err(error: sqlx::Error) -> DataError {
                if let Some(db_error) = error.as_database_error() {
                    if db_error.is_unique_violation() {
                        return DataError::Custom("record already exists".into());
                    }
                }
                DataError::Custom(format!("database error: {error}"))
            }

            pub async fn ensure_schema(pool: &Pool) -> Result<(), DataError> {
                sqlx::query(
                    "CREATE TABLE IF NOT EXISTS admin_records (
                        resource TEXT NOT NULL,
                        id TEXT NOT NULL,
                        payload TEXT NOT NULL,
                        deleted_at TEXT,
                        updated_at BIGINT NOT NULL DEFAULT 0,
                        PRIMARY KEY (resource, id)
                    )",
                )
                .execute(pool)
                .await
                .map_err(map_err)?;

                sqlx::query(
                    "CREATE INDEX IF NOT EXISTS idx_admin_records_resource ON admin_records (resource)",
                )
                .execute(pool)
                .await
                .map_err(map_err)?;

                Ok(())
            }

            pub async fn ping(pool: &Pool) -> Result<(), DataError> {
                sqlx::query("SELECT 1").execute(pool).await.map_err(map_err)?;
                Ok(())
            }

            pub async fn total_count(pool: &Pool) -> Result<i64, DataError> {
                let mut builder = QueryBuilder::<$db>::new("SELECT COUNT(*) FROM admin_records");
                builder
                    .build_query_scalar::<i64>()
                    .fetch_one(pool)
                    .await
                    .map_err(map_err)
            }

            pub async fn count(pool: &Pool, resource: &str) -> Result<i64, DataError> {
                let mut builder =
                    QueryBuilder::<$db>::new("SELECT COUNT(*) FROM admin_records WHERE resource = ");
                builder.push_bind(resource.to_string());
                builder
                    .build_query_scalar::<i64>()
                    .fetch_one(pool)
                    .await
                    .map_err(map_err)
            }

            pub async fn fetch_payloads(pool: &Pool, resource: &str) -> Result<Vec<String>, DataError> {
                let mut builder =
                    QueryBuilder::<$db>::new("SELECT payload FROM admin_records WHERE resource = ");
                builder.push_bind(resource.to_string());
                builder
                    .build_query_scalar::<String>()
                    .fetch_all(pool)
                    .await
                    .map_err(map_err)
            }

            /// Returns `(id, payload, deleted_at)` for every row of `resource`.
            pub async fn fetch_records(
                pool: &Pool,
                resource: &str,
            ) -> Result<Vec<(String, String, Option<String>)>, DataError> {
                let mut builder = QueryBuilder::<$db>::new(
                    "SELECT id, payload, deleted_at FROM admin_records WHERE resource = ",
                );
                builder.push_bind(resource.to_string());
                builder
                    .build_query_as::<(String, String, Option<String>)>()
                    .fetch_all(pool)
                    .await
                    .map_err(map_err)
            }

            /// Reads one row of `resource` by id.
            pub async fn get_record(
                pool: &Pool,
                resource: &str,
                id: &str,
            ) -> Result<Option<(String, String, Option<String>)>, DataError> {
                let mut builder = QueryBuilder::<$db>::new(
                    "SELECT id, payload, deleted_at FROM admin_records WHERE resource = ",
                );
                builder.push_bind(resource.to_string());
                builder.push(" AND id = ");
                builder.push_bind(id.to_string());
                builder
                    .build_query_as::<(String, String, Option<String>)>()
                    .fetch_optional(pool)
                    .await
                    .map_err(map_err)
            }

            /// Compare-and-swap write: replaces the row only while its
            /// payload still equals `expected`, so a reader that merges a
            /// snapshot cannot clobber a concurrent commit.
            pub async fn update_if_payload_unchanged(
                pool: &Pool,
                resource: &str,
                id: &str,
                payload: &str,
                deleted_at: Option<&str>,
                expected: &str,
            ) -> Result<bool, DataError> {
                let mut builder = QueryBuilder::<$db>::new("UPDATE admin_records SET payload = ");
                builder.push_bind(payload.to_string());
                builder.push(", deleted_at = ");
                builder.push_bind(deleted_at.map(str::to_string));
                builder.push(" WHERE resource = ");
                builder.push_bind(resource.to_string());
                builder.push(" AND id = ");
                builder.push_bind(id.to_string());
                builder.push(" AND payload = ");
                builder.push_bind(expected.to_string());
                let result = builder.build().execute(pool).await.map_err(map_err)?;
                Ok(result.rows_affected() > 0)
            }

            pub async fn get_payload(
                pool: &Pool,
                resource: &str,
                id: &str,
            ) -> Result<Option<String>, DataError> {
                let mut builder = QueryBuilder::<$db>::new(
                    "SELECT payload FROM admin_records WHERE resource = ",
                );
                builder.push_bind(resource.to_string());
                builder.push(" AND id = ");
                builder.push_bind(id.to_string());
                builder
                    .build_query_scalar::<String>()
                    .fetch_optional(pool)
                    .await
                    .map_err(map_err)
            }

            pub async fn insert(
                pool: &Pool,
                resource: &str,
                id: &str,
                payload: &str,
                deleted_at: Option<&str>,
            ) -> Result<(), DataError> {
                let mut builder = QueryBuilder::<$db>::new(
                    "INSERT INTO admin_records (resource, id, payload, deleted_at, updated_at) ",
                );
                builder.push("VALUES (");
                builder.push_bind(resource.to_string());
                builder.push(", ");
                builder.push_bind(id.to_string());
                builder.push(", ");
                builder.push_bind(payload.to_string());
                builder.push(", ");
                builder.push_bind(deleted_at.map(str::to_string));
                builder.push(", ");
                builder.push_bind(0_i64);
                builder.push(")");
                builder.build().execute(pool).await.map_err(map_err)?;
                Ok(())
            }

            pub async fn update(
                pool: &Pool,
                resource: &str,
                id: &str,
                payload: &str,
                deleted_at: Option<&str>,
            ) -> Result<bool, DataError> {
                let mut builder = QueryBuilder::<$db>::new(
                    "UPDATE admin_records SET payload = ",
                );
                builder.push_bind(payload.to_string());
                builder.push(", deleted_at = ");
                builder.push_bind(deleted_at.map(str::to_string));
                builder.push(" WHERE resource = ");
                builder.push_bind(resource.to_string());
                builder.push(" AND id = ");
                builder.push_bind(id.to_string());
                let result = builder.build().execute(pool).await.map_err(map_err)?;
                Ok(result.rows_affected() > 0)
            }

            pub async fn delete(pool: &Pool, resource: &str, id: &str) -> Result<bool, DataError> {
                let mut builder = QueryBuilder::<$db>::new(
                    "DELETE FROM admin_records WHERE resource = ",
                );
                builder.push_bind(resource.to_string());
                builder.push(" AND id = ");
                builder.push_bind(id.to_string());
                let result = builder.build().execute(pool).await.map_err(map_err)?;
                Ok(result.rows_affected() > 0)
            }

            pub async fn delete_if_payload_unchanged(
                pool: &Pool,
                resource: &str,
                id: &str,
                expected: &str,
            ) -> Result<bool, DataError> {
                let mut builder = QueryBuilder::<$db>::new(
                    "DELETE FROM admin_records WHERE resource = ",
                );
                builder.push_bind(resource.to_string());
                builder.push(" AND id = ");
                builder.push_bind(id.to_string());
                builder.push(" AND payload = ");
                builder.push_bind(expected.to_string());
                let result = builder.build().execute(pool).await.map_err(map_err)?;
                Ok(result.rows_affected() > 0)
            }

            pub async fn delete_many(
                pool: &Pool,
                resource: &str,
                ids: &[String],
            ) -> Result<u64, DataError> {
                if ids.is_empty() {
                    return Ok(0);
                }
                let mut builder = QueryBuilder::<$db>::new(
                    "DELETE FROM admin_records WHERE resource = ",
                );
                builder.push_bind(resource.to_string());
                builder.push(" AND id IN (");
                {
                    let mut separated = builder.separated(", ");
                    for id in ids {
                        separated.push_bind(id.clone());
                    }
                    separated.push_unseparated(")");
                }
                let result = builder.build().execute(pool).await.map_err(map_err)?;
                Ok(result.rows_affected())
            }

            pub async fn seed_or_ignore(
                pool: &Pool,
                resource: &str,
                rows: &[(String, String, Option<String>)],
            ) -> Result<u64, DataError> {
                let mut transaction = pool.begin().await.map_err(map_err)?;
                for (id, payload, deleted_at) in rows {
                    let mut builder = QueryBuilder::<$db>::new(
                        "INSERT INTO admin_records (resource, id, payload, deleted_at, updated_at) ",
                    );
                    builder.push("VALUES (");
                    builder.push_bind(resource.to_string());
                    builder.push(", ");
                    builder.push_bind(id.clone());
                    builder.push(", ");
                    builder.push_bind(payload.clone());
                    builder.push(", ");
                    builder.push_bind(deleted_at.clone());
                    builder.push(", ");
                    builder.push_bind(0_i64);
                    builder.push(") ON CONFLICT (resource, id) DO NOTHING");
                    builder.build().execute(&mut *transaction).await.map_err(map_err)?;
                }
                transaction.commit().await.map_err(map_err)?;
                Ok(rows.len() as u64)
            }

            pub async fn apply_updates(
                pool: &Pool,
                resource: &str,
                updates: &[(String, String, Option<String>)],
            ) -> Result<(), DataError> {
                if updates.is_empty() {
                    return Ok(());
                }
                let mut transaction = pool.begin().await.map_err(map_err)?;
                for (id, payload, deleted_at) in updates {
                    let mut builder =
                        QueryBuilder::<$db>::new("UPDATE admin_records SET payload = ");
                    builder.push_bind(payload.clone());
                    builder.push(", deleted_at = ");
                    builder.push_bind(deleted_at.clone());
                    builder.push(" WHERE resource = ");
                    builder.push_bind(resource.to_string());
                    builder.push(" AND id = ");
                    builder.push_bind(id.clone());
                    builder.build().execute(&mut *transaction).await.map_err(map_err)?;
                }
                transaction.commit().await.map_err(map_err)?;
                Ok(())
            }
        }
    };
}

sql_driver_ops!(sqlite_ops, sqlx::Sqlite, sqlx::SqlitePool);
sql_driver_ops!(postgres_ops, sqlx::Postgres, sqlx::PgPool);

/// Persistent backend over SQLite or PostgreSQL.
pub struct SqlBackend<T: AdminResource> {
    pool: SqlPool,
    resource: &'static str,
    _marker: PhantomData<fn() -> T>,
}

impl<T: AdminResource + serde::Serialize> SqlBackend<T> {
    pub fn from_pool(pool: SqlPool) -> Self {
        Self {
            pool,
            resource: T::RESOURCE_NAME,
            _marker: PhantomData,
        }
    }

    pub async fn sqlite(uri: &str, max_connections: u32) -> Result<Self, String> {
        let pool = connect_sqlite(uri, max_connections).await?;
        Ok(Self::from_pool(SqlPool::Sqlite(pool)))
    }

    pub async fn postgres(uri: &str, max_connections: u32) -> Result<Self, String> {
        let pool = connect_postgres(uri, max_connections).await?;
        Ok(Self::from_pool(SqlPool::Postgres(pool)))
    }

    pub fn pool(&self) -> &SqlPool {
        &self.pool
    }

    pub async fn ensure_schema(&self) -> Result<(), DataError> {
        match &self.pool {
            SqlPool::Sqlite(pool) => sqlite_ops::ensure_schema(pool).await,
            SqlPool::Postgres(pool) => postgres_ops::ensure_schema(pool).await,
        }
    }

    /// Inserts `seed` rows that are not yet present, after backfilling any
    /// field the current schema carries but an existing row (written by an
    /// older build) lacks — only **missing** keys are filled from the
    /// matching seed row, so existing values (including valid ids) are never
    /// overwritten. Returns the number of rows handed to the database.
    pub async fn seed_if_missing(&self, seed: &[T]) -> Result<u64, DataError>
    where
        T: serde::de::DeserializeOwned,
    {
        self.ensure_schema().await?;
        let rows = rows_for(seed)?;
        self.backfill_missing_fields(&rows).await?;
        match &self.pool {
            SqlPool::Sqlite(pool) => sqlite_ops::seed_or_ignore(pool, self.resource, &rows).await,
            SqlPool::Postgres(pool) => {
                postgres_ops::seed_or_ignore(pool, self.resource, &rows).await
            }
        }
    }

    /// Fills fields missing from existing payloads with the values the
    /// current seed would give them (e.g. `customer_id` on orders seeded
    /// before the reference relationship existed). Rows without a seed match
    /// and rows already carrying every field are left untouched.
    async fn backfill_missing_fields(
        &self,
        rows: &[(String, String, Option<String>)],
    ) -> Result<(), DataError>
    where
        T: serde::de::DeserializeOwned,
    {
        let existing = match &self.pool {
            SqlPool::Sqlite(pool) => sqlite_ops::fetch_records(pool, self.resource).await?,
            SqlPool::Postgres(pool) => postgres_ops::fetch_records(pool, self.resource).await?,
        };
        if existing.is_empty() {
            return Ok(());
        }
        let seed_by_id: std::collections::HashMap<&str, &str> = rows
            .iter()
            .map(|(id, payload, _)| (id.as_str(), payload.as_str()))
            .collect();
        for (id, mut stored, mut deleted_at) in existing {
            let Some(seed_payload) = seed_by_id.get(id.as_str()) else {
                continue;
            };
            // Conditional write: if a concurrent pool commits between our
            // read and this update, the CAS fails — refetch and merge
            // against the newer snapshot instead of clobbering it. If the
            // row keeps changing faster than we can merge, report the
            // conflict rather than silently leaving the field missing.
            let mut attempts = 0u32;
            while let Some(merged) = merge_missing_keys::<T>(&stored, seed_payload)? {
                if attempts >= 3 {
                    return Err(DataError::Custom(format!(
                        "backfill contention on {}/{}: concurrent updates kept conflicting",
                        self.resource, id
                    )));
                }
                attempts += 1;
                let applied = match &self.pool {
                    SqlPool::Sqlite(pool) => {
                        sqlite_ops::update_if_payload_unchanged(
                            pool,
                            self.resource,
                            &id,
                            &merged,
                            deleted_at.as_deref(),
                            &stored,
                        )
                        .await?
                    }
                    SqlPool::Postgres(pool) => {
                        postgres_ops::update_if_payload_unchanged(
                            pool,
                            self.resource,
                            &id,
                            &merged,
                            deleted_at.as_deref(),
                            &stored,
                        )
                        .await?
                    }
                };
                if applied {
                    break;
                }
                let fresh = match &self.pool {
                    SqlPool::Sqlite(pool) => {
                        sqlite_ops::get_record(pool, self.resource, &id).await?
                    }
                    SqlPool::Postgres(pool) => {
                        postgres_ops::get_record(pool, self.resource, &id).await?
                    }
                };
                let Some((_, fresh_payload, fresh_deleted_at)) = fresh else {
                    // Row deleted concurrently — nothing left to backfill.
                    break;
                };
                stored = fresh_payload;
                deleted_at = fresh_deleted_at;
            }
        }
        Ok(())
    }

    pub async fn count(&self) -> Result<u64, DataError> {
        let count = match &self.pool {
            SqlPool::Sqlite(pool) => sqlite_ops::count(pool, self.resource).await?,
            SqlPool::Postgres(pool) => postgres_ops::count(pool, self.resource).await?,
        };
        Ok(count.max(0) as u64)
    }
}

fn rows_for<T: AdminResource + serde::Serialize>(
    records: &[T],
) -> Result<Vec<(String, String, Option<String>)>, DataError> {
    records
        .iter()
        .map(|record| {
            let payload = serde_json::to_string(record)
                .map_err(|error| DataError::Serialization(error.to_string()))?;
            Ok((
                record.record_id().to_string(),
                payload,
                deleted_at_of(record),
            ))
        })
        .collect()
}

/// Adds keys present in `seed` but absent from `stored`, returning the
/// merged JSON — or `None` when nothing was missing. Existing keys are
/// never overwritten, so user-edited values and valid ids survive. A seed
/// key the stored row already carries under a `#[serde(alias)]` name is
/// skipped (see [`alias_conflict`]) instead of creating a duplicate field.
fn merge_missing_keys<T: serde::de::DeserializeOwned>(
    stored: &str,
    seed: &str,
) -> Result<Option<String>, DataError> {
    let mut stored_value: serde_json::Value = serde_json::from_str(stored)
        .map_err(|error| DataError::Serialization(error.to_string()))?;
    let seed_value: serde_json::Value =
        serde_json::from_str(seed).map_err(|error| DataError::Serialization(error.to_string()))?;

    let missing: Vec<(String, serde_json::Value)> = {
        let (Some(stored_object), Some(seed_object)) =
            (stored_value.as_object(), seed_value.as_object())
        else {
            return Ok(None);
        };
        seed_object
            .iter()
            .filter(|(key, _)| !stored_object.contains_key(*key))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect()
    };
    if missing.is_empty() {
        return Ok(None);
    }

    let rejected: Vec<String> = missing
        .iter()
        .filter(|(key, value)| alias_conflict::<T>(&stored_value, key, value))
        .map(|(key, _)| key.clone())
        .collect();

    let Some(stored_object) = stored_value.as_object_mut() else {
        return Ok(None);
    };
    let mut changed = false;
    for (key, value) in missing {
        if rejected.contains(&key) {
            continue;
        }
        stored_object.insert(key, value);
        changed = true;
    }
    if changed {
        Ok(Some(serde_json::to_string(&stored_value).map_err(
            |error| DataError::Serialization(error.to_string()),
        )?))
    } else {
        Ok(None)
    }
}

/// True when inserting `key`/`value` into `stored` would make `T` fail to
/// deserialize with a duplicate-field error — i.e. the stored payload
/// already represents the same logical field under a `#[serde(alias)]`
/// name. The existing (aliased) value must be kept as-is.
fn alias_conflict<T: serde::de::DeserializeOwned>(
    stored: &serde_json::Value,
    key: &str,
    value: &serde_json::Value,
) -> bool {
    let mut candidate = stored.clone();
    if let Some(object) = candidate.as_object_mut() {
        object.insert(key.to_string(), value.clone());
    }
    match serde_json::from_value::<T>(candidate) {
        Ok(_) => false,
        Err(error) => error.to_string().contains("duplicate field"),
    }
}

const MAX_TRASH_CAS_ATTEMPTS: usize = 8;

fn deleted_at_of<T: AdminResource>(record: &T) -> Option<String> {
    is_soft_deleted(record).then(|| record.field_value("deleted_at"))
}

impl<T> SqlBackend<T>
where
    T: AdminResource + serde::Serialize + serde::de::DeserializeOwned,
{
    async fn fetch_payload(&self, key: &str) -> Result<Option<String>, DataError> {
        match &self.pool {
            SqlPool::Sqlite(pool) => sqlite_ops::get_payload(pool, self.resource, key).await,
            SqlPool::Postgres(pool) => postgres_ops::get_payload(pool, self.resource, key).await,
        }
    }

    async fn cas_update_payload(
        &self,
        key: &str,
        payload: &str,
        deleted_at: Option<&str>,
        expected: &str,
    ) -> Result<bool, DataError> {
        match &self.pool {
            SqlPool::Sqlite(pool) => {
                sqlite_ops::update_if_payload_unchanged(
                    pool,
                    self.resource,
                    key,
                    payload,
                    deleted_at,
                    expected,
                )
                .await
            }
            SqlPool::Postgres(pool) => {
                postgres_ops::update_if_payload_unchanged(
                    pool,
                    self.resource,
                    key,
                    payload,
                    deleted_at,
                    expected,
                )
                .await
            }
        }
    }

    async fn cas_delete_payload(&self, key: &str, expected: &str) -> Result<bool, DataError> {
        match &self.pool {
            SqlPool::Sqlite(pool) => {
                sqlite_ops::delete_if_payload_unchanged(pool, self.resource, key, expected).await
            }
            SqlPool::Postgres(pool) => {
                postgres_ops::delete_if_payload_unchanged(pool, self.resource, key, expected).await
            }
        }
    }

    async fn soft_delete_one(&self, id: &RecordId, timestamp: &str) -> Result<(), DataError> {
        let key = id.to_string();
        for _ in 0..MAX_TRASH_CAS_ATTEMPTS {
            let Some(expected) = self.fetch_payload(&key).await? else {
                return Err(DataError::NotFound(key));
            };
            let mut record: T = serde_json::from_str(&expected)
                .map_err(|error| DataError::Serialization(error.to_string()))?;
            if is_soft_deleted(&record) {
                return Err(DataError::NotFound(key));
            }
            if !soft_delete_in_place(&mut record, timestamp) {
                return Err(missing_deleted_at_field::<T>());
            }
            let next_payload = serde_json::to_string(&record)
                .map_err(|error| DataError::Serialization(error.to_string()))?;
            let deleted_at = deleted_at_of(&record);
            if self
                .cas_update_payload(&key, &next_payload, deleted_at.as_deref(), &expected)
                .await?
            {
                return Ok(());
            }
        }
        Err(DataError::Conflict(format!(
            "concurrent modification while soft-deleting record #{key}"
        )))
    }
}

#[async_trait]
impl<T> StorageBackend<T> for SqlBackend<T>
where
    T: AdminResource + serde::Serialize + serde::de::DeserializeOwned,
{
    fn driver_kind(&self) -> DatabaseDriver {
        self.pool.driver()
    }

    async fn health_check(&self) -> ConnectionStatus {
        let started = Instant::now();
        let pinged = match &self.pool {
            SqlPool::Sqlite(pool) => sqlite_ops::ping(pool).await,
            SqlPool::Postgres(pool) => postgres_ops::ping(pool).await,
        };

        if let Err(error) = pinged {
            return ConnectionStatus::Error(error.to_string());
        }

        let count = self.count().await.unwrap_or(0);
        ConnectionStatus::Connected {
            latency_ms: started.elapsed().as_millis() as u64,
            record_count: count,
        }
    }

    async fn list(&self, query: &RestListQuery) -> Result<GetListResult<T>, DataError> {
        let payloads = match &self.pool {
            SqlPool::Sqlite(pool) => sqlite_ops::fetch_payloads(pool, self.resource).await?,
            SqlPool::Postgres(pool) => postgres_ops::fetch_payloads(pool, self.resource).await?,
        };

        let records = payloads
            .into_iter()
            .map(|payload| {
                serde_json::from_str::<T>(&payload)
                    .map_err(|error| DataError::Serialization(error.to_string()))
            })
            .collect::<Result<Vec<T>, DataError>>()?;

        Ok(apply_list_query(&records, query))
    }

    async fn get_one(&self, id: &RecordId) -> Result<T, DataError> {
        let payload = match &self.pool {
            SqlPool::Sqlite(pool) => {
                sqlite_ops::get_payload(pool, self.resource, &id.to_string()).await?
            }
            SqlPool::Postgres(pool) => {
                postgres_ops::get_payload(pool, self.resource, &id.to_string()).await?
            }
        };
        match payload {
            Some(payload) => serde_json::from_str(&payload)
                .map_err(|error| DataError::Serialization(error.to_string())),
            None => Err(DataError::NotFound(id.to_string())),
        }
    }

    async fn get_many(&self, ids: &[RecordId]) -> Result<Vec<T>, DataError> {
        let payloads = match &self.pool {
            SqlPool::Sqlite(pool) => sqlite_ops::fetch_payloads(pool, self.resource).await?,
            SqlPool::Postgres(pool) => postgres_ops::fetch_payloads(pool, self.resource).await?,
        };
        let mut records: Vec<T> = Vec::new();
        for payload in payloads {
            if let Ok(record) = serde_json::from_str::<T>(&payload) {
                records.push(record);
            }
        }
        Ok(ids
            .iter()
            .filter_map(|id| {
                records
                    .iter()
                    .find(|record| &record.record_id() == id)
                    .cloned()
            })
            .collect())
    }

    async fn create(&self, record: T) -> Result<T, DataError> {
        let id = record.record_id().to_string();
        let payload = serde_json::to_string(&record)
            .map_err(|error| DataError::Serialization(error.to_string()))?;
        let deleted_at = deleted_at_of(&record);
        match &self.pool {
            SqlPool::Sqlite(pool) => {
                sqlite_ops::insert(pool, self.resource, &id, &payload, deleted_at.as_deref())
                    .await?
            }
            SqlPool::Postgres(pool) => {
                postgres_ops::insert(pool, self.resource, &id, &payload, deleted_at.as_deref())
                    .await?
            }
        }
        Ok(record)
    }

    async fn update(&self, id: &RecordId, record: T) -> Result<T, DataError> {
        let key = id.to_string();
        let payload = serde_json::to_string(&record)
            .map_err(|error| DataError::Serialization(error.to_string()))?;
        let deleted_at = deleted_at_of(&record);
        let updated = match &self.pool {
            SqlPool::Sqlite(pool) => {
                sqlite_ops::update(pool, self.resource, &key, &payload, deleted_at.as_deref())
                    .await?
            }
            SqlPool::Postgres(pool) => {
                postgres_ops::update(pool, self.resource, &key, &payload, deleted_at.as_deref())
                    .await?
            }
        };
        if updated {
            Ok(record)
        } else {
            Err(DataError::NotFound(key))
        }
    }

    async fn delete(&self, id: &RecordId) -> Result<(), DataError> {
        if T::supports_soft_delete() {
            let timestamp = iso_timestamp_now();
            return self.soft_delete_one(id, &timestamp).await;
        }
        let key = id.to_string();
        let deleted = match &self.pool {
            SqlPool::Sqlite(pool) => sqlite_ops::delete(pool, self.resource, &key).await?,
            SqlPool::Postgres(pool) => postgres_ops::delete(pool, self.resource, &key).await?,
        };
        if deleted {
            Ok(())
        } else {
            Err(DataError::NotFound(key))
        }
    }

    async fn batch_delete(&self, req: &BatchDeleteRequest) -> Result<usize, DataError> {
        if T::supports_soft_delete() {
            let timestamp = iso_timestamp_now();
            let mut seen = HashSet::with_capacity(req.ids.len());
            let mut moved = 0usize;
            for id in &req.ids {
                if !seen.insert(id.clone()) {
                    continue;
                }
                match self.soft_delete_one(id, &timestamp).await {
                    Ok(()) => moved += 1,
                    Err(DataError::NotFound(_)) => {}
                    Err(error) => return Err(error),
                }
            }
            return Ok(moved);
        }
        let ids: Vec<String> = req.ids.iter().map(ToString::to_string).collect();
        let removed = match &self.pool {
            SqlPool::Sqlite(pool) => sqlite_ops::delete_many(pool, self.resource, &ids).await?,
            SqlPool::Postgres(pool) => postgres_ops::delete_many(pool, self.resource, &ids).await?,
        };
        Ok(removed as usize)
    }

    async fn batch_update(&self, req: &BatchUpdateRequest) -> Result<usize, DataError> {
        let wanted: std::collections::HashSet<String> =
            req.ids.iter().map(ToString::to_string).collect();
        let payloads = match &self.pool {
            SqlPool::Sqlite(pool) => sqlite_ops::fetch_payloads(pool, self.resource).await?,
            SqlPool::Postgres(pool) => postgres_ops::fetch_payloads(pool, self.resource).await?,
        };

        let mut updates: Vec<(String, String, Option<String>)> = Vec::new();
        for payload in payloads {
            let Ok(mut record) = serde_json::from_str::<T>(&payload) else {
                continue;
            };
            let id = record.record_id().to_string();
            if wanted.contains(&id) && record.set_field_value(&req.field, &req.value) {
                let new_payload = serde_json::to_string(&record)
                    .map_err(|error| DataError::Serialization(error.to_string()))?;
                let deleted_at = deleted_at_of(&record);
                updates.push((id, new_payload, deleted_at));
            }
        }

        let count = updates.len();
        match &self.pool {
            SqlPool::Sqlite(pool) => {
                sqlite_ops::apply_updates(pool, self.resource, &updates).await?
            }
            SqlPool::Postgres(pool) => {
                postgres_ops::apply_updates(pool, self.resource, &updates).await?
            }
        }
        Ok(count)
    }

    async fn restore(&self, id: &RecordId) -> Result<T, DataError> {
        if !T::supports_soft_delete() {
            return Err(soft_delete_unsupported::<T>("restore"));
        }
        let key = id.to_string();
        for _ in 0..MAX_TRASH_CAS_ATTEMPTS {
            let Some(expected) = self.fetch_payload(&key).await? else {
                return Err(DataError::NotFound(key));
            };
            let mut record: T = serde_json::from_str(&expected)
                .map_err(|error| DataError::Serialization(error.to_string()))?;
            if !is_soft_deleted(&record) {
                return Err(DataError::Conflict(format!(
                    "record #{key} in {} is not in the recycle bin",
                    self.resource
                )));
            }
            if !restore_in_place(&mut record) {
                return Err(missing_deleted_at_field::<T>());
            }
            let next_payload = serde_json::to_string(&record)
                .map_err(|error| DataError::Serialization(error.to_string()))?;
            if self
                .cas_update_payload(&key, &next_payload, None, &expected)
                .await?
            {
                return Ok(record);
            }
        }
        Err(DataError::Conflict(format!(
            "concurrent modification while restoring record #{key}"
        )))
    }

    async fn restore_many(&self, ids: &[RecordId]) -> Result<Vec<T>, DataError> {
        if !T::supports_soft_delete() {
            return Err(soft_delete_unsupported::<T>("restore"));
        }
        let mut seen = HashSet::with_capacity(ids.len());
        let mut restored = Vec::new();
        for id in ids {
            if !seen.insert(id.clone()) {
                continue;
            }
            match self.restore(id).await {
                Ok(record) => restored.push(record),
                Err(DataError::NotFound(_) | DataError::Conflict(_)) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(restored)
    }

    async fn purge(&self, id: &RecordId) -> Result<(), DataError> {
        if !T::supports_soft_delete() {
            return Err(soft_delete_unsupported::<T>("purge"));
        }
        let key = id.to_string();
        for _ in 0..MAX_TRASH_CAS_ATTEMPTS {
            let Some(expected) = self.fetch_payload(&key).await? else {
                return Err(DataError::NotFound(key));
            };
            let record: T = serde_json::from_str(&expected)
                .map_err(|error| DataError::Serialization(error.to_string()))?;
            if !is_soft_deleted(&record) {
                return Err(DataError::Conflict(format!(
                    "record #{key} in {} is active and cannot be purged; soft-delete it first",
                    self.resource
                )));
            }
            if self.cas_delete_payload(&key, &expected).await? {
                return Ok(());
            }
        }
        Err(DataError::Conflict(format!(
            "concurrent modification while purging record #{key}"
        )))
    }

    async fn purge_many(&self, ids: &[RecordId]) -> Result<Vec<RecordId>, DataError> {
        if !T::supports_soft_delete() {
            return Err(soft_delete_unsupported::<T>("purge"));
        }
        let mut seen = HashSet::with_capacity(ids.len());
        let mut purged = Vec::new();
        for id in ids {
            if !seen.insert(id.clone()) {
                continue;
            }
            match self.purge(id).await {
                Ok(()) => purged.push(id.clone()),
                Err(DataError::NotFound(_) | DataError::Conflict(_)) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(purged)
    }
}

/// Real round trip used by the connection registry: connects, runs `SELECT 1`,
/// and measures the elapsed wall-clock time plus the row count in
/// `admin_records`.
pub async fn probe_sql(
    driver: DatabaseDriver,
    uri: &str,
    max_connections: u32,
) -> Result<(u64, u64), String> {
    match driver {
        DatabaseDriver::SQLite => {
            let pool = connect_sqlite(uri, max_connections).await?;
            let started = Instant::now();
            sqlite_ops::ping(&pool)
                .await
                .map_err(|error| error.to_string())?;
            let latency = started.elapsed().as_millis() as u64;
            let rows = sqlite_ops::total_count(&pool).await.unwrap_or(0).max(0) as u64;
            pool.close().await;
            Ok((latency, rows))
        }
        DatabaseDriver::PostgreSQL => {
            let pool = connect_postgres(uri, max_connections).await?;
            let started = Instant::now();
            postgres_ops::ping(&pool)
                .await
                .map_err(|error| error.to_string())?;
            let latency = started.elapsed().as_millis() as u64;
            let rows = postgres_ops::total_count(&pool).await.unwrap_or(0).max(0) as u64;
            pool.close().await;
            Ok((latency, rows))
        }
        other => Err(format!(
            "no storage adapter is implemented for {}",
            other.label()
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use admin_core::trash::TrashFilter;
    use admin_core::{ColumnDef, GetListParams};

    #[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
    struct Ticket {
        id: u64,
        title: String,
        status: String,
        amount: String,
        deleted_at: String,
    }

    impl AdminResource for Ticket {
        const RESOURCE_NAME: &'static str = "tickets";
        const RESOURCE_LABEL: &'static str = "Tickets";
        const RESOURCE_ICON: &'static str = "▤";

        fn record_id(&self) -> RecordId {
            RecordId::Number(self.id)
        }

        fn columns() -> Vec<ColumnDef> {
            vec![
                ColumnDef {
                    key: "id",
                    label: "ID",
                    sortable: true,
                    searchable: false,
                    is_badge: false,
                    readonly: true,
                },
                ColumnDef {
                    key: "title",
                    label: "Title",
                    sortable: true,
                    searchable: true,
                    is_badge: false,
                    readonly: false,
                },
                ColumnDef {
                    key: "status",
                    label: "Status",
                    sortable: true,
                    searchable: false,
                    is_badge: true,
                    readonly: false,
                },
                ColumnDef {
                    key: "amount",
                    label: "Amount",
                    sortable: true,
                    searchable: false,
                    is_badge: false,
                    readonly: false,
                },
            ]
        }

        fn field_value(&self, key: &str) -> String {
            match key {
                "id" => self.id.to_string(),
                "title" => self.title.clone(),
                "status" => self.status.clone(),
                "amount" => self.amount.clone(),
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
                "status" => {
                    self.status = value.to_string();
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

    fn seed() -> Vec<Ticket> {
        (1..=3)
            .map(|id| Ticket {
                id,
                title: format!("Ticket {id}"),
                status: if id % 2 == 0 { "Open" } else { "Closed" }.into(),
                amount: format!("${}.00", id * 100),
                deleted_at: String::new(),
            })
            .collect()
    }

    async fn temp_sqlite() -> (tempfile::TempDir, SqlBackend<Ticket>) {
        let dir = tempfile::tempdir().unwrap();
        let uri = format!("sqlite://{}/test.db", dir.path().display());
        let backend = SqlBackend::<Ticket>::sqlite(&uri, 2).await.unwrap();
        (dir, backend)
    }

    #[tokio::test]
    async fn seed_backfills_fields_missing_from_legacy_payloads() {
        let dir = tempfile::tempdir().unwrap();
        let uri = format!("sqlite://{}/backfill.db", dir.path().display());
        let backend = SqlBackend::<Ticket>::sqlite(&uri, 2).await.unwrap();
        backend.ensure_schema().await.unwrap();

        // A row written by an older build: no `amount` field, user-edited title.
        let pool = match backend.pool() {
            SqlPool::Sqlite(pool) => pool.clone(),
            SqlPool::Postgres(_) => panic!("sqlite-only test"),
        };
        sqlite_ops::seed_or_ignore(
            &pool,
            Ticket::RESOURCE_NAME,
            &[(
                "1".into(),
                r#"{"id":1,"title":"Legacy title","status":"Open","deleted_at":""}"#.to_string(),
                None,
            )],
        )
        .await
        .unwrap();

        backend.seed_if_missing(&seed()).await.unwrap();

        let restored = backend
            .get_one(&RecordId::String("1".into()))
            .await
            .expect("legacy row must deserialize after backfill");
        assert_eq!(restored.title, "Legacy title", "existing values stay");
        assert_eq!(restored.amount, "$100.00", "missing field filled from seed");

        // Re-running the seed is idempotent and never overwrites.
        backend.seed_if_missing(&seed()).await.unwrap();
        let again = backend
            .get_one(&RecordId::String("1".into()))
            .await
            .unwrap();
        assert_eq!(again.title, "Legacy title");
        assert_eq!(again.amount, "$100.00");
    }

    #[derive(Debug, serde::Deserialize)]
    #[allow(dead_code)] // only exercised through serde's alias handling
    struct AliasedRecord {
        #[serde(alias = "customer")]
        customer_id: u64,
    }

    #[test]
    fn merge_missing_keys_keeps_alias_fields_intact() {
        // The stored payload carries the field under its serde alias —
        // adding the canonical key would create a duplicate field that
        // breaks typed reads, so the aliased value stays as-is.
        let merged = merge_missing_keys::<AliasedRecord>(
            r#"{"id":1,"customer":7}"#,
            r#"{"id":1,"customer":9,"extra":"x"}"#,
        )
        .unwrap()
        .expect("other missing keys still merge");
        let value: serde_json::Value = serde_json::from_str(&merged).unwrap();
        assert_eq!(value.get("customer"), Some(&serde_json::json!(7)));
        assert!(
            value.get("customer_id").is_none(),
            "canonical key must not duplicate the alias"
        );
        assert_eq!(value.get("extra"), Some(&serde_json::json!("x")));

        // A genuinely missing key still backfills from the seed.
        let merged = merge_missing_keys::<AliasedRecord>(r#"{"id":1}"#, r#"{"id":1,"customer":9}"#)
            .unwrap()
            .expect("missing field backfills");
        let value: serde_json::Value = serde_json::from_str(&merged).unwrap();
        assert_eq!(value.get("customer"), Some(&serde_json::json!(9)));
    }

    #[tokio::test]
    async fn sqlite_persists_across_connections() {
        let dir = tempfile::tempdir().unwrap();
        let uri = format!("sqlite://{}/persist.db", dir.path().display());

        {
            let backend = SqlBackend::<Ticket>::sqlite(&uri, 2).await.unwrap();
            backend.seed_if_missing(&seed()).await.unwrap();

            let created = backend
                .create(Ticket {
                    id: 4,
                    title: "Fresh".into(),
                    status: "Open".into(),
                    amount: "$400.00".into(),
                    deleted_at: String::new(),
                })
                .await
                .unwrap();
            assert_eq!(created.id, 4);

            backend
                .update(
                    &RecordId::Number(1),
                    Ticket {
                        id: 1,
                        title: "Edited".into(),
                        status: "Closed".into(),
                        amount: "$100.00".into(),
                        deleted_at: String::new(),
                    },
                )
                .await
                .unwrap();

            backend.pool().close().await;
        }

        // Re-open the same file: the data must still be there.
        let reopened = SqlBackend::<Ticket>::sqlite(&uri, 2).await.unwrap();
        // Seeding again must not duplicate or overwrite edited rows.
        reopened.seed_if_missing(&seed()).await.unwrap();

        let all = reopened.list(&RestListQuery::default()).await.unwrap();
        assert_eq!(all.total, 4);
        let edited = reopened.get_one(&RecordId::Number(1)).await.unwrap();
        assert_eq!(edited.title, "Edited");
        assert!(reopened.get_one(&RecordId::Number(99)).await.is_err());
    }

    #[tokio::test]
    async fn sqlite_list_filters_sorts_and_paginates() {
        let (_dir, backend) = temp_sqlite().await;
        backend.seed_if_missing(&seed()).await.unwrap();

        let mut query = RestListQuery {
            search: Some("Ticket".into()),
            sort_field: Some("amount".into()),
            sort_order: Some(admin_core::SortOrder::Desc),
            page: Some(1),
            per_page: Some(2),
            ..Default::default()
        };
        query
            .filters
            .insert("status".into(), serde_json::json!("Open"));

        let page = backend.list(&query).await.unwrap();
        assert_eq!(page.total, 1);
        assert_eq!(page.data[0].id, 2);

        let mut by_id = RestListQuery {
            sort_field: Some("id".into()),
            sort_order: Some(admin_core::SortOrder::Asc),
            ..Default::default()
        };
        by_id.filters.insert("id".into(), serde_json::json!("2"));
        assert_eq!(backend.list(&by_id).await.unwrap().total, 1);
    }

    #[tokio::test]
    async fn sqlite_soft_delete_is_hidden_from_default_list() {
        let (_dir, backend) = temp_sqlite().await;
        backend.seed_if_missing(&seed()).await.unwrap();

        let mut ticket = backend.get_one(&RecordId::Number(3)).await.unwrap();
        ticket.deleted_at = "2026-02-02T00:00:00Z".into();
        backend.update(&RecordId::Number(3), ticket).await.unwrap();

        let active = backend.list(&RestListQuery::default()).await.unwrap();
        assert_eq!(active.total, 2);

        let bin = backend
            .list(&RestListQuery {
                trash: TrashFilter::DeletedOnly,
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(bin.total, 1);
        assert_eq!(bin.data[0].id, 3);
    }

    #[tokio::test]
    async fn sqlite_batch_update_and_delete() {
        let (_dir, backend) = temp_sqlite().await;
        backend.seed_if_missing(&seed()).await.unwrap();

        let updated = backend
            .batch_update(&BatchUpdateRequest::new(
                vec![RecordId::Number(1), RecordId::Number(2)],
                "status",
                "Archived",
            ))
            .await
            .unwrap();
        assert_eq!(updated, 2);
        assert_eq!(
            backend.get_one(&RecordId::Number(2)).await.unwrap().status,
            "Archived"
        );

        let removed = backend
            .batch_delete(&BatchDeleteRequest::new(vec![RecordId::Number(1)]))
            .await
            .unwrap();
        assert_eq!(removed, 1);
        assert_eq!(backend.check_remaining().await, 2);
    }

    impl<T: AdminResource + serde::Serialize + serde::de::DeserializeOwned> SqlBackend<T> {
        async fn check_remaining(&self) -> u64 {
            self.count().await.unwrap_or(0)
        }
    }

    #[tokio::test]
    async fn sqlite_health_check_is_a_real_round_trip() {
        let (_dir, backend) = temp_sqlite().await;
        backend.seed_if_missing(&seed()).await.unwrap();

        match backend.health_check().await {
            ConnectionStatus::Connected {
                record_count,
                latency_ms,
            } => {
                assert_eq!(record_count, 3);
                assert!(latency_ms < 5_000);
            }
            other => panic!("expected Connected, got {other:?}"),
        }
        assert_eq!(backend.driver_kind(), DatabaseDriver::SQLite);
        assert!(GetListParams::default().pagination.per_page > 0);
    }

    #[tokio::test]
    async fn probe_reports_unimplemented_drivers_instead_of_pretending() {
        let error = probe_sql(DatabaseDriver::MongoDB, "mongodb://localhost:27017/x", 1)
            .await
            .unwrap_err();
        assert!(error.contains("no storage adapter"));
        let error = probe_sql(DatabaseDriver::Firestore, "firestore://projects/x", 1)
            .await
            .unwrap_err();
        assert!(error.contains("no storage adapter"));
    }

    #[tokio::test]
    async fn probe_sqlite_measures_real_latency_and_rows() {
        let dir = tempfile::tempdir().unwrap();
        let uri = format!("sqlite://{}/probe.db", dir.path().display());

        let (latency, rows) = probe_sql(DatabaseDriver::SQLite, &uri, 1).await.unwrap();
        assert!(latency < 5_000);
        assert_eq!(rows, 0);

        let (latency, rows) = probe_sql(DatabaseDriver::SQLite, &uri, 1).await.unwrap();
        assert!(latency < 5_000);
        assert_eq!(rows, 0);
    }

    #[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
    struct SoftTicket {
        id: u64,
        title: String,
        #[serde(default)]
        deleted_at: String,
    }

    impl AdminResource for SoftTicket {
        const RESOURCE_NAME: &'static str = "soft_tickets";
        const RESOURCE_LABEL: &'static str = "Soft Tickets";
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
    async fn sqlite_soft_delete_restore_and_purge_lifecycle() {
        let dir = tempfile::tempdir().unwrap();
        let uri = format!("sqlite://{}/soft.db", dir.path().display());
        let backend = SqlBackend::<SoftTicket>::sqlite(&uri, 1).await.unwrap();
        backend.ensure_schema().await.unwrap();
        backend
            .create(SoftTicket {
                id: 1,
                title: "first".into(),
                deleted_at: String::new(),
            })
            .await
            .unwrap();
        backend
            .create(SoftTicket {
                id: 2,
                title: "second".into(),
                deleted_at: "0".into(),
            })
            .await
            .unwrap();

        // `"0"` is treated as active by `is_soft_deleted` / `deleted_at_of`.
        assert_eq!(
            deleted_at_of(&backend.get_one(&RecordId::Number(2)).await.unwrap()),
            None
        );
        assert!(matches!(
            backend.purge(&RecordId::Number(1)).await,
            Err(DataError::Conflict(_))
        ));
        assert!(matches!(
            backend.restore(&RecordId::Number(1)).await,
            Err(DataError::Conflict(_))
        ));

        backend.delete(&RecordId::Number(1)).await.unwrap();
        assert_eq!(
            backend
                .batch_delete(&BatchDeleteRequest::new(vec![
                    RecordId::Number(1),
                    RecordId::Number(2),
                    RecordId::Number(2),
                ]))
                .await
                .unwrap(),
            1
        );

        let restored = backend.restore(&RecordId::Number(1)).await.unwrap();
        assert!(restored.deleted_at.is_empty());

        backend.purge(&RecordId::Number(2)).await.unwrap();
        assert!(matches!(
            backend.get_one(&RecordId::Number(2)).await,
            Err(DataError::NotFound(_))
        ));

        backend.delete(&RecordId::Number(1)).await.unwrap();
        let purged = backend
            .purge_many(&[RecordId::Number(1), RecordId::Number(99)])
            .await
            .unwrap();
        assert_eq!(purged, vec![RecordId::Number(1)]);
    }
}
