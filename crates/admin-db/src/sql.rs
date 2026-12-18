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
    compute_aggregate, validate_aggregate_query, AdminResource, AggregateQuery, AggregateResult,
    BatchDeleteRequest, BatchUpdateRequest, DataError, GetListResult, RecordId, RestListQuery,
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

            fn is_retryable_lock_error(error: &sqlx::Error) -> bool {
                let Some(db_error) = error.as_database_error() else {
                    return false;
                };
                // SQLite: BUSY (5), LOCKED (6), BUSY_SNAPSHOT (517), BUSY_RECOVERY (261).
                // PostgreSQL: serialization_failure (40001), deadlock_detected (40P01).
                matches!(
                    db_error.code().as_deref(),
                    Some("5" | "6" | "261" | "517" | "40001" | "40P01")
                )
            }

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

                sqlx::query(
                    "CREATE TABLE IF NOT EXISTS admin_purged_ids (
                        resource TEXT NOT NULL,
                        id TEXT NOT NULL,
                        PRIMARY KEY (resource, id)
                    )",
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
                let mut transaction = pool.begin().await.map_err(map_err)?;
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
                builder.build().execute(&mut *transaction).await.map_err(map_err)?;

                let mut clear_tombstone = QueryBuilder::<$db>::new(
                    "DELETE FROM admin_purged_ids WHERE resource = ",
                );
                clear_tombstone.push_bind(resource.to_string());
                clear_tombstone.push(" AND id = ");
                clear_tombstone.push_bind(id.to_string());
                clear_tombstone
                    .build()
                    .execute(&mut *transaction)
                    .await
                    .map_err(map_err)?;

                transaction.commit().await.map_err(map_err)?;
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

            pub async fn update_if_active(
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
                builder.push(" AND (deleted_at IS NULL OR deleted_at = '' OR deleted_at = '0')");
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

            /// Atomically deletes the row only while its payload still equals
            /// `expected` and records a tombstone in `admin_purged_ids` so a
            /// later `seed_if_missing` on profile reactivation will not
            /// resurrect the purged seed row.
            pub async fn delete_and_tombstone_if_payload_unchanged(
                pool: &Pool,
                resource: &str,
                id: &str,
                expected: &str,
            ) -> Result<bool, DataError> {
                let mut transaction = pool.begin().await.map_err(map_err)?;
                let mut builder = QueryBuilder::<$db>::new(
                    "DELETE FROM admin_records WHERE resource = ",
                );
                builder.push_bind(resource.to_string());
                builder.push(" AND id = ");
                builder.push_bind(id.to_string());
                builder.push(" AND payload = ");
                builder.push_bind(expected.to_string());
                let result = builder
                    .build()
                    .execute(&mut *transaction)
                    .await
                    .map_err(map_err)?;
                if result.rows_affected() == 0 {
                    return Ok(false);
                }

                let mut tombstone = QueryBuilder::<$db>::new(
                    "INSERT INTO admin_purged_ids (resource, id) VALUES (",
                );
                tombstone.push_bind(resource.to_string());
                tombstone.push(", ");
                tombstone.push_bind(id.to_string());
                tombstone.push(") ON CONFLICT (resource, id) DO NOTHING");
                tombstone
                    .build()
                    .execute(&mut *transaction)
                    .await
                    .map_err(map_err)?;

                transaction.commit().await.map_err(map_err)?;
                Ok(true)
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
                if rows.is_empty() {
                    return Ok(0);
                }
                let mut transaction = pool.begin().await.map_err(map_err)?;
                let mut inserted = 0u64;
                for (id, payload, deleted_at) in rows {
                    // Check `admin_purged_ids` inside the INSERT statement so a
                    // concurrent purge committing before this statement is seen
                    // immediately instead of reading a stale batch snapshot.
                    let mut builder = QueryBuilder::<$db>::new(
                        "INSERT INTO admin_records (resource, id, payload, deleted_at, updated_at) ",
                    );
                    builder.push("SELECT ");
                    builder.push_bind(resource.to_string());
                    builder.push(", ");
                    builder.push_bind(id.clone());
                    builder.push(", ");
                    builder.push_bind(payload.clone());
                    builder.push(", ");
                    builder.push_bind(deleted_at.clone());
                    builder.push(", ");
                    builder.push_bind(0_i64);
                    builder.push(
                        " WHERE NOT EXISTS (SELECT 1 FROM admin_purged_ids WHERE resource = ",
                    );
                    builder.push_bind(resource.to_string());
                    builder.push(" AND id = ");
                    builder.push_bind(id.clone());
                    builder.push(") ON CONFLICT (resource, id) DO NOTHING");
                    let result = builder
                        .build()
                        .execute(&mut *transaction)
                        .await
                        .map_err(map_err)?;
                    if result.rows_affected() > 0 {
                        // On PostgreSQL READ COMMITTED, if this INSERT blocked
                        // behind a concurrent DELETE from `purge` that then
                        // committed (with its tombstone), `ON CONFLICT` retries
                        // without re-evaluating `WHERE NOT EXISTS`. Remove the
                        // row we just inserted if a tombstone is now visible.
                        let mut cleanup = QueryBuilder::<$db>::new(
                            "DELETE FROM admin_records WHERE resource = ",
                        );
                        cleanup.push_bind(resource.to_string());
                        cleanup.push(" AND id = ");
                        cleanup.push_bind(id.clone());
                        cleanup.push(
                            " AND EXISTS (SELECT 1 FROM admin_purged_ids WHERE resource = ",
                        );
                        cleanup.push_bind(resource.to_string());
                        cleanup.push(" AND id = ");
                        cleanup.push_bind(id.clone());
                        cleanup.push(")");
                        let removed = cleanup
                            .build()
                            .execute(&mut *transaction)
                            .await
                            .map_err(map_err)?;
                        inserted += result.rows_affected().saturating_sub(removed.rows_affected());
                    }
                }
                transaction.commit().await.map_err(map_err)?;
                Ok(inserted)
            }

            async fn fetch_payloads_by_ids_tx(
                transaction: &mut sqlx::Transaction<'_, $db>,
                resource: &str,
                ids: &[&str],
            ) -> Result<Vec<(String, String)>, DataError> {
                if ids.is_empty() {
                    return Ok(Vec::new());
                }
                let mut builder = QueryBuilder::<$db>::new(
                    "SELECT id, payload FROM admin_records WHERE resource = ",
                );
                builder.push_bind(resource.to_string());
                builder.push(" AND id IN (");
                {
                    let mut separated = builder.separated(", ");
                    for id in ids {
                        separated.push_bind((*id).to_string());
                    }
                    separated.push_unseparated(")");
                }
                builder
                    .build_query_as::<(String, String)>()
                    .fetch_all(&mut **transaction)
                    .await
                    .map_err(map_err)
            }

            /// Runs a chunked, compare-and-swap batch update inside a single
            /// SQL transaction so a failure on any chunk rolls back the entire
            /// batch, and a concurrent modification retries cleanly up to
            /// [`MAX_TRASH_CAS_ATTEMPTS`] times.
            pub async fn apply_cas_updates_atomic<R, F>(
                pool: &Pool,
                resource: &str,
                ids: &[String],
                operation: &str,
                mut transform: F,
            ) -> Result<Vec<R>, DataError>
            where
                F: FnMut(&str, &str) -> Result<Option<(String, Option<String>, R)>, DataError>,
            {
                let mut seen = HashSet::with_capacity(ids.len());
                let unique: Vec<&str> = ids
                    .iter()
                    .map(String::as_str)
                    .filter(|id| seen.insert(*id))
                    .collect();
                if unique.is_empty() {
                    return Ok(Vec::new());
                }

                for _ in 0..MAX_TRASH_CAS_ATTEMPTS {
                    let mut transaction = pool.begin().await.map_err(map_err)?;
                    let mut by_id: std::collections::HashMap<String, R> =
                        std::collections::HashMap::new();
                    let mut contended = false;

                    for chunk in unique.chunks(SQL_BATCH_CHUNK) {
                        let fetched =
                            fetch_payloads_by_ids_tx(&mut transaction, resource, chunk).await?;
                        let mut updates: Vec<(String, String, String, Option<String>)> = Vec::new();
                        for (id, expected) in fetched {
                            if let Some((next_payload, deleted_at, output)) =
                                transform(&id, &expected)?
                            {
                                by_id.insert(id.clone(), output);
                                updates.push((id, expected, next_payload, deleted_at));
                            }
                        }
                        if updates.is_empty() {
                            continue;
                        }

                        // At most SQL_BATCH_CHUNK * 7 + 1 = 701 bind params.
                        let mut builder = QueryBuilder::<$db>::new(
                            "UPDATE admin_records SET payload = CASE id",
                        );
                        for (id, _, next_payload, _) in &updates {
                            builder.push(" WHEN ");
                            builder.push_bind(id.clone());
                            builder.push(" THEN ");
                            builder.push_bind(next_payload.clone());
                        }
                        builder.push(" END, deleted_at = CASE id");
                        for (id, _, _, deleted_at) in &updates {
                            builder.push(" WHEN ");
                            builder.push_bind(id.clone());
                            builder.push(" THEN ");
                            builder.push_bind(deleted_at.clone());
                        }
                        builder.push(" END WHERE resource = ");
                        builder.push_bind(resource.to_string());
                        builder.push(" AND id IN (");
                        {
                            let mut separated = builder.separated(", ");
                            for (id, _, _, _) in &updates {
                                separated.push_bind(id.clone());
                            }
                            separated.push_unseparated(")");
                        }
                        builder.push(" AND (");
                        for (idx, (id, expected, _, _)) in updates.iter().enumerate() {
                            if idx > 0 {
                                builder.push(" OR ");
                            }
                            builder.push("(id = ");
                            builder.push_bind(id.clone());
                            builder.push(" AND payload = ");
                            builder.push_bind(expected.clone());
                            builder.push(")");
                        }
                        builder.push(")");

                        let result = match builder.build().execute(&mut *transaction).await {
                            Ok(result) => result,
                            Err(error) if is_retryable_lock_error(&error) => {
                                contended = true;
                                break;
                            }
                            Err(error) => return Err(map_err(error)),
                        };
                        if result.rows_affected() != updates.len() as u64 {
                            contended = true;
                            break;
                        }
                    }

                    if contended {
                        drop(transaction);
                        continue;
                    }

                    transaction.commit().await.map_err(map_err)?;
                    let ordered = unique
                        .iter()
                        .filter_map(|id| by_id.remove(*id))
                        .collect();
                    return Ok(ordered);
                }

                Err(DataError::Conflict(format!(
                    "concurrent modification while performing {operation} on {resource}"
                )))
            }

            /// Runs a chunked, compare-and-swap batch purge inside a single SQL
            /// transaction and records purged tombstones in `admin_purged_ids`.
            pub async fn apply_cas_purges_atomic<R, F>(
                pool: &Pool,
                resource: &str,
                ids: &[String],
                mut predicate: F,
            ) -> Result<Vec<R>, DataError>
            where
                F: FnMut(&str, &str) -> Result<Option<R>, DataError>,
            {
                let mut seen = HashSet::with_capacity(ids.len());
                let unique: Vec<&str> = ids
                    .iter()
                    .map(String::as_str)
                    .filter(|id| seen.insert(*id))
                    .collect();
                if unique.is_empty() {
                    return Ok(Vec::new());
                }

                for _ in 0..MAX_TRASH_CAS_ATTEMPTS {
                    let mut transaction = pool.begin().await.map_err(map_err)?;
                    let mut by_id: std::collections::HashMap<String, R> =
                        std::collections::HashMap::new();
                    let mut contended = false;

                    for chunk in unique.chunks(SQL_BATCH_CHUNK) {
                        let fetched =
                            fetch_payloads_by_ids_tx(&mut transaction, resource, chunk).await?;
                        let mut deletes: Vec<(String, String)> = Vec::new();
                        for (id, expected) in fetched {
                            if let Some(output) = predicate(&id, &expected)? {
                                by_id.insert(id.clone(), output);
                                deletes.push((id, expected));
                            }
                        }
                        if deletes.is_empty() {
                            continue;
                        }

                        // At most SQL_BATCH_CHUNK * 3 + 1 = 301 bind params.
                        let mut builder = QueryBuilder::<$db>::new(
                            "DELETE FROM admin_records WHERE resource = ",
                        );
                        builder.push_bind(resource.to_string());
                        builder.push(" AND id IN (");
                        {
                            let mut separated = builder.separated(", ");
                            for (id, _) in &deletes {
                                separated.push_bind(id.clone());
                            }
                            separated.push_unseparated(")");
                        }
                        builder.push(" AND (");
                        for (idx, (id, expected)) in deletes.iter().enumerate() {
                            if idx > 0 {
                                builder.push(" OR ");
                            }
                            builder.push("(id = ");
                            builder.push_bind(id.clone());
                            builder.push(" AND payload = ");
                            builder.push_bind(expected.clone());
                            builder.push(")");
                        }
                        builder.push(")");

                        let result = match builder.build().execute(&mut *transaction).await {
                            Ok(result) => result,
                            Err(error) if is_retryable_lock_error(&error) => {
                                contended = true;
                                break;
                            }
                            Err(error) => return Err(map_err(error)),
                        };
                        if result.rows_affected() != deletes.len() as u64 {
                            contended = true;
                            break;
                        }

                        let mut tombstone = QueryBuilder::<$db>::new(
                            "INSERT INTO admin_purged_ids (resource, id) ",
                        );
                        tombstone.push_values(deletes.iter(), |mut row, (id, _)| {
                            row.push_bind(resource.to_string());
                            row.push_bind(id.clone());
                        });
                        tombstone.push(" ON CONFLICT (resource, id) DO NOTHING");
                        match tombstone.build().execute(&mut *transaction).await {
                            Ok(_) => {}
                            Err(error) if is_retryable_lock_error(&error) => {
                                contended = true;
                                break;
                            }
                            Err(error) => return Err(map_err(error)),
                        }
                    }

                    if contended {
                        drop(transaction);
                        continue;
                    }

                    transaction.commit().await.map_err(map_err)?;
                    let ordered = unique
                        .iter()
                        .filter_map(|id| by_id.remove(*id))
                        .collect();
                    return Ok(ordered);
                }

                Err(DataError::Conflict(format!(
                    "concurrent modification while purging records in {resource}"
                )))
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
/// Maximum rows processed per SQL `IN` / `CASE` statement inside a batched
/// transaction. `100 * 7 + 1 = 701` bind parameters stays safely under
/// SQLite's historical 999-parameter default as well as PostgreSQL's 65,535.
const SQL_BATCH_CHUNK: usize = 100;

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

    async fn cas_purge_payload(&self, key: &str, expected: &str) -> Result<bool, DataError> {
        match &self.pool {
            SqlPool::Sqlite(pool) => {
                sqlite_ops::delete_and_tombstone_if_payload_unchanged(
                    pool,
                    self.resource,
                    key,
                    expected,
                )
                .await
            }
            SqlPool::Postgres(pool) => {
                postgres_ops::delete_and_tombstone_if_payload_unchanged(
                    pool,
                    self.resource,
                    key,
                    expected,
                )
                .await
            }
        }
    }

    async fn cas_batch_update<R, F>(
        &self,
        ids: &[String],
        operation: &str,
        transform: F,
    ) -> Result<Vec<R>, DataError>
    where
        F: FnMut(&str, &str) -> Result<Option<(String, Option<String>, R)>, DataError>,
    {
        match &self.pool {
            SqlPool::Sqlite(pool) => {
                sqlite_ops::apply_cas_updates_atomic(pool, self.resource, ids, operation, transform)
                    .await
            }
            SqlPool::Postgres(pool) => {
                postgres_ops::apply_cas_updates_atomic(
                    pool,
                    self.resource,
                    ids,
                    operation,
                    transform,
                )
                .await
            }
        }
    }

    async fn cas_batch_purge<R, F>(&self, ids: &[String], predicate: F) -> Result<Vec<R>, DataError>
    where
        F: FnMut(&str, &str) -> Result<Option<R>, DataError>,
    {
        match &self.pool {
            SqlPool::Sqlite(pool) => {
                sqlite_ops::apply_cas_purges_atomic(pool, self.resource, ids, predicate).await
            }
            SqlPool::Postgres(pool) => {
                postgres_ops::apply_cas_purges_atomic(pool, self.resource, ids, predicate).await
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

    async fn aggregate(&self, query: &AggregateQuery) -> Result<AggregateResult, DataError> {
        validate_aggregate_query::<T>(query).map_err(DataError::Serialization)?;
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
        Ok(compute_aggregate(&records, query))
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

    async fn update_if_active(&self, id: &RecordId, record: T) -> Result<T, DataError> {
        if !T::supports_soft_delete() {
            return self.update(id, record).await;
        }
        let key = id.to_string();
        let payload = serde_json::to_string(&record)
            .map_err(|error| DataError::Serialization(error.to_string()))?;
        let deleted_at = deleted_at_of(&record);
        let updated = match &self.pool {
            SqlPool::Sqlite(pool) => {
                sqlite_ops::update_if_active(
                    pool,
                    self.resource,
                    &key,
                    &payload,
                    deleted_at.as_deref(),
                )
                .await?
            }
            SqlPool::Postgres(pool) => {
                postgres_ops::update_if_active(
                    pool,
                    self.resource,
                    &key,
                    &payload,
                    deleted_at.as_deref(),
                )
                .await?
            }
        };
        if updated {
            Ok(record)
        } else if self.fetch_payload(&key).await?.is_some() {
            Err(DataError::Conflict(format!(
                "record #{key} in {} was soft-deleted concurrently",
                self.resource
            )))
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
        let ids: Vec<String> = req.ids.iter().map(ToString::to_string).collect();
        if T::supports_soft_delete() {
            let timestamp = iso_timestamp_now();
            let moved: Vec<()> = self
                .cas_batch_update(&ids, "batch soft-delete", |_id, expected| {
                    let mut record: T = serde_json::from_str(expected)
                        .map_err(|error| DataError::Serialization(error.to_string()))?;
                    if is_soft_deleted(&record) {
                        return Ok(None);
                    }
                    if !soft_delete_in_place(&mut record, &timestamp) {
                        return Err(missing_deleted_at_field::<T>());
                    }
                    let next_payload = serde_json::to_string(&record)
                        .map_err(|error| DataError::Serialization(error.to_string()))?;
                    let deleted_at = deleted_at_of(&record);
                    Ok(Some((next_payload, deleted_at, ())))
                })
                .await?;
            return Ok(moved.len());
        }
        let removed = match &self.pool {
            SqlPool::Sqlite(pool) => sqlite_ops::delete_many(pool, self.resource, &ids).await?,
            SqlPool::Postgres(pool) => postgres_ops::delete_many(pool, self.resource, &ids).await?,
        };
        Ok(removed as usize)
    }

    async fn batch_update(&self, req: &BatchUpdateRequest) -> Result<usize, DataError> {
        let ids: Vec<String> = req.ids.iter().map(ToString::to_string).collect();
        let updated: Vec<()> = self
            .cas_batch_update(&ids, "batch update", |_id, expected| {
                let mut record: T = match serde_json::from_str(expected) {
                    Ok(record) => record,
                    Err(_) => return Ok(None),
                };
                if !record.set_field_value(&req.field, &req.value) {
                    return Ok(None);
                }
                let new_payload = serde_json::to_string(&record)
                    .map_err(|error| DataError::Serialization(error.to_string()))?;
                let deleted_at = deleted_at_of(&record);
                Ok(Some((new_payload, deleted_at, ())))
            })
            .await?;
        Ok(updated.len())
    }

    async fn batch_update_active(&self, req: &BatchUpdateRequest) -> Result<usize, DataError> {
        if !T::supports_soft_delete() {
            return self.batch_update(req).await;
        }
        let ids: Vec<String> = req.ids.iter().map(ToString::to_string).collect();
        let updated: Vec<()> = self
            .cas_batch_update(&ids, "batch update", |_id, expected| {
                let mut record: T = match serde_json::from_str(expected) {
                    Ok(record) => record,
                    Err(_) => return Ok(None),
                };
                if is_soft_deleted(&record) || !record.set_field_value(&req.field, &req.value) {
                    return Ok(None);
                }
                let new_payload = serde_json::to_string(&record)
                    .map_err(|error| DataError::Serialization(error.to_string()))?;
                let deleted_at = deleted_at_of(&record);
                Ok(Some((new_payload, deleted_at, ())))
            })
            .await?;
        Ok(updated.len())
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
        let keys: Vec<String> = ids.iter().map(ToString::to_string).collect();
        self.cas_batch_update(&keys, "batch restore", |_id, expected| {
            let mut record: T = serde_json::from_str(expected)
                .map_err(|error| DataError::Serialization(error.to_string()))?;
            if !is_soft_deleted(&record) {
                return Ok(None);
            }
            if !restore_in_place(&mut record) {
                return Err(missing_deleted_at_field::<T>());
            }
            let next_payload = serde_json::to_string(&record)
                .map_err(|error| DataError::Serialization(error.to_string()))?;
            Ok(Some((next_payload, None, record)))
        })
        .await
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
            if self.cas_purge_payload(&key, &expected).await? {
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
        let keys: Vec<String> = ids.iter().map(ToString::to_string).collect();
        self.cas_batch_purge(&keys, |_id, expected| {
            let record: T = serde_json::from_str(expected)
                .map_err(|error| DataError::Serialization(error.to_string()))?;
            if !is_soft_deleted(&record) {
                return Ok(None);
            }
            Ok(Some(record.record_id()))
        })
        .await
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

    #[tokio::test]
    async fn sqlite_batch_trash_operations_roll_back_atomically_on_trigger_abort() {
        let dir = tempfile::tempdir().unwrap();
        let uri = format!("sqlite://{}/atomic.db", dir.path().display());
        let backend = SqlBackend::<SoftTicket>::sqlite(&uri, 1).await.unwrap();
        backend.ensure_schema().await.unwrap();
        for id in 1..=250 {
            backend
                .create(SoftTicket {
                    id,
                    title: format!("row-{id}"),
                    deleted_at: String::new(),
                })
                .await
                .unwrap();
        }
        let SqlPool::Sqlite(pool) = backend.pool() else {
            panic!("expected sqlite pool");
        };
        sqlx::query(
            "CREATE TRIGGER abort_row_205_upd BEFORE UPDATE ON admin_records
             WHEN NEW.id = '205'
             BEGIN SELECT RAISE(ABORT, 'boom'); END;",
        )
        .execute(pool)
        .await
        .unwrap();

        let all_ids: Vec<RecordId> = (1..=250).map(RecordId::Number).collect();
        // Fails on the 3rd chunk (id 205); chunks 1 and 2 must roll back cleanly.
        assert!(backend
            .batch_delete(&BatchDeleteRequest::new(all_ids.clone()))
            .await
            .is_err());
        assert!(!is_soft_deleted(
            &backend.get_one(&RecordId::Number(1)).await.unwrap()
        ));
        assert!(!is_soft_deleted(
            &backend.get_one(&RecordId::Number(150)).await.unwrap()
        ));

        sqlx::query("DROP TRIGGER abort_row_205_upd")
            .execute(pool)
            .await
            .unwrap();
        // Multi-chunk soft-delete now succeeds across all 250 rows.
        assert_eq!(
            backend
                .batch_delete(&BatchDeleteRequest::new(all_ids.clone()))
                .await
                .unwrap(),
            250
        );

        // Trigger on restore must roll back earlier chunks too.
        sqlx::query(
            "CREATE TRIGGER abort_row_205_rst BEFORE UPDATE ON admin_records
             WHEN NEW.id = '205'
             BEGIN SELECT RAISE(ABORT, 'boom'); END;",
        )
        .execute(pool)
        .await
        .unwrap();
        assert!(backend.restore_many(&all_ids).await.is_err());
        assert!(is_soft_deleted(
            &backend.get_one(&RecordId::Number(1)).await.unwrap()
        ));
        sqlx::query("DROP TRIGGER abort_row_205_rst")
            .execute(pool)
            .await
            .unwrap();

        // Trigger on purge must roll back both deletes and tombstones.
        sqlx::query(
            "CREATE TRIGGER abort_row_205_del BEFORE DELETE ON admin_records
             WHEN OLD.id = '205'
             BEGIN SELECT RAISE(ABORT, 'boom'); END;",
        )
        .execute(pool)
        .await
        .unwrap();
        assert!(backend.purge_many(&all_ids).await.is_err());
        assert!(backend.get_one(&RecordId::Number(1)).await.is_ok());
        sqlx::query("DROP TRIGGER abort_row_205_del")
            .execute(pool)
            .await
            .unwrap();

        let purged = backend.purge_many(&all_ids).await.unwrap();
        assert_eq!(purged.len(), 250);
    }

    #[tokio::test]
    async fn sqlite_purged_seed_rows_are_not_resurrected_until_recreated() {
        let dir = tempfile::tempdir().unwrap();
        let uri = format!("sqlite://{}/seed.db", dir.path().display());
        let seed_rows = vec![
            SoftTicket {
                id: 1,
                title: "seed-1".into(),
                deleted_at: String::new(),
            },
            SoftTicket {
                id: 2,
                title: "seed-2".into(),
                deleted_at: String::new(),
            },
        ];
        let backend = SqlBackend::<SoftTicket>::sqlite(&uri, 1).await.unwrap();
        backend.seed_if_missing(&seed_rows).await.unwrap();

        backend.delete(&RecordId::Number(1)).await.unwrap();
        backend.purge(&RecordId::Number(1)).await.unwrap();
        backend.delete(&RecordId::Number(2)).await.unwrap();
        backend.purge_many(&[RecordId::Number(2)]).await.unwrap();

        // Reactivating the profile calls `seed_if_missing` again; neither row returns.
        backend.seed_if_missing(&seed_rows).await.unwrap();
        assert!(matches!(
            backend.get_one(&RecordId::Number(1)).await,
            Err(DataError::NotFound(_))
        ));
        assert!(matches!(
            backend.get_one(&RecordId::Number(2)).await,
            Err(DataError::NotFound(_))
        ));

        // Explicitly creating id 1 clears its tombstone.
        backend
            .create(SoftTicket {
                id: 1,
                title: "recreated".into(),
                deleted_at: String::new(),
            })
            .await
            .unwrap();
        assert_eq!(
            backend.get_one(&RecordId::Number(1)).await.unwrap().title,
            "recreated"
        );
    }

    #[tokio::test]
    async fn sqlite_update_if_active_and_batch_update_active_skip_soft_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let uri = format!("sqlite://{}/active.db", dir.path().display());
        let backend = SqlBackend::<SoftTicket>::sqlite(&uri, 1).await.unwrap();
        backend.ensure_schema().await.unwrap();
        for id in 1..=2 {
            backend
                .create(SoftTicket {
                    id,
                    title: format!("initial-{id}"),
                    deleted_at: String::new(),
                })
                .await
                .unwrap();
        }
        backend.delete(&RecordId::Number(1)).await.unwrap();

        let err = backend
            .update_if_active(
                &RecordId::Number(1),
                SoftTicket {
                    id: 1,
                    title: "stale".into(),
                    deleted_at: String::new(),
                },
            )
            .await
            .unwrap_err();
        assert!(matches!(err, DataError::Conflict(_)));
        assert!(is_soft_deleted(
            &backend.get_one(&RecordId::Number(1)).await.unwrap()
        ));

        let missing = backend
            .update_if_active(
                &RecordId::Number(99),
                SoftTicket {
                    id: 99,
                    title: "missing".into(),
                    deleted_at: String::new(),
                },
            )
            .await
            .unwrap_err();
        assert!(matches!(missing, DataError::NotFound(_)));

        let updated = backend
            .batch_update_active(&BatchUpdateRequest {
                ids: vec![RecordId::Number(1), RecordId::Number(2)],
                field: "title".into(),
                value: "bulk".into(),
            })
            .await
            .unwrap();
        assert_eq!(updated, 1);
        assert_eq!(
            backend.get_one(&RecordId::Number(1)).await.unwrap().title,
            "initial-1"
        );
        assert_eq!(
            backend.get_one(&RecordId::Number(2)).await.unwrap().title,
            "bulk"
        );
    }
}
