//! Real PostgreSQL round trip.
//!
//! Skipped unless `TEST_POSTGRES_URL` points at a live server, e.g.
//!
//! ```text
//! docker run -d --name rust-admin-pg -e POSTGRES_PASSWORD=postgres \
//!   -e POSTGRES_DB=rust_admin -p 5433:5432 postgres:16-alpine
//! TEST_POSTGRES_URL=postgres://postgres:postgres@localhost:5433/rust_admin \
//!   cargo test -p admin-db --test postgres_roundtrip
//! ```
//!
//! The audit records whether this test actually ran; it never reports a pass
//! when the variable is absent.

use admin_core::config::ConnectionStatus;
use admin_core::config::DatabaseDriver;
use admin_core::trash::TrashFilter;
use admin_core::{AdminResource, BatchUpdateRequest, ColumnDef, RecordId, RestListQuery};
use admin_db::{probe_sql, SqlBackend, StorageBackend};

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct PgRow {
    id: u64,
    title: String,
    status: String,
    deleted_at: String,
}

impl AdminResource for PgRow {
    const RESOURCE_NAME: &'static str = "pg_probe_rows";
    const RESOURCE_LABEL: &'static str = "PG Probe Rows";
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
        ]
    }

    fn field_value(&self, key: &str) -> String {
        match key {
            "id" => self.id.to_string(),
            "title" => self.title.clone(),
            "status" => self.status.clone(),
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

#[tokio::test]
async fn postgres_crud_filters_and_persistence() {
    let Ok(url) = std::env::var("TEST_POSTGRES_URL") else {
        eprintln!("TEST_POSTGRES_URL not set — skipping the PostgreSQL round trip");
        return;
    };

    // Start from a clean slate for this resource only.
    let backend = SqlBackend::<PgRow>::postgres(&url, 4)
        .await
        .expect("connect");
    backend.ensure_schema().await.expect("schema");
    {
        // Borrow the live pool: closing a clone would close the shared pool.
        let pool = match backend.pool() {
            admin_db::SqlPool::Postgres(pool) => pool,
            _ => unreachable!(),
        };
        sqlx::query("DELETE FROM admin_records WHERE resource = 'pg_probe_rows'")
            .execute(pool)
            .await
            .expect("cleanup");
    }

    let seed = vec![
        PgRow {
            id: 1,
            title: "Alpha".into(),
            status: "Open".into(),
            deleted_at: String::new(),
        },
        PgRow {
            id: 2,
            title: "Beta".into(),
            status: "Closed".into(),
            deleted_at: String::new(),
        },
        PgRow {
            id: 3,
            title: "Gamma".into(),
            status: "Open".into(),
            deleted_at: String::new(),
        },
    ];
    backend.seed_if_missing(&seed).await.expect("seed");
    assert_eq!(backend.count().await.unwrap(), 3);

    // Real health check: SELECT 1 plus a row count.
    match backend.health_check().await {
        ConnectionStatus::Connected {
            latency_ms,
            record_count,
        } => {
            assert_eq!(record_count, 3);
            assert!(latency_ms < 10_000, "latency {latency_ms}ms");
        }
        other => panic!("expected Connected, got {other:?}"),
    }

    // Structured filter applied before pagination.
    let mut query = RestListQuery {
        per_page: Some(1),
        sort_field: Some("id".into()),
        ..Default::default()
    };
    query
        .filters
        .insert("status".into(), serde_json::json!("Open"));
    let page = backend.list(&query).await.unwrap();
    assert_eq!(page.data.len(), 1);
    assert_eq!(page.total, 2, "filter must run before pagination");

    // Search.
    let found = backend
        .list(&RestListQuery {
            search: Some("beta".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(found.total, 1);
    assert_eq!(found.data[0].id, 2);

    // Optimistic-style update.
    let mut row = backend.get_one(&RecordId::Number(1)).await.unwrap();
    row.title = "Alpha (edited)".into();
    backend.update(&RecordId::Number(1), row).await.unwrap();
    assert_eq!(
        backend.get_one(&RecordId::Number(1)).await.unwrap().title,
        "Alpha (edited)"
    );

    // Batch update and soft delete.
    assert_eq!(
        backend
            .batch_update(&BatchUpdateRequest::new(
                vec![RecordId::Number(2)],
                "status",
                "Archived"
            ))
            .await
            .unwrap(),
        1
    );
    let mut row = backend.get_one(&RecordId::Number(3)).await.unwrap();
    row.deleted_at = "2026-03-03T00:00:00Z".into();
    backend.update(&RecordId::Number(3), row).await.unwrap();

    assert_eq!(
        backend.list(&RestListQuery::default()).await.unwrap().total,
        2
    );
    let bin = backend
        .list(&RestListQuery {
            trash: TrashFilter::DeletedOnly,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(bin.total, 1);
    assert_eq!(bin.data[0].id, 3);

    // Re-open a fresh pool: the rows must still be there.
    backend.pool().close().await;
    let reopened = SqlBackend::<PgRow>::postgres(&url, 2)
        .await
        .expect("reconnect");
    assert_eq!(reopened.count().await.unwrap(), 3);
    assert_eq!(
        reopened.get_one(&RecordId::Number(1)).await.unwrap().status,
        "Open"
    );

    // probe_sql measures a genuine round trip.
    let (latency, rows) = probe_sql(DatabaseDriver::PostgreSQL, &url, 2)
        .await
        .expect("probe");
    assert!(latency < 10_000);
    assert!(rows >= 3, "probe should see persisted rows, saw {rows}");

    reopened.pool().close().await;
}

#[tokio::test]
async fn postgres_reports_a_real_connection_failure() {
    let error = SqlBackend::<PgRow>::postgres("postgres://nobody:nobody@127.0.0.1:1/none", 1)
        .await
        .err()
        .expect("connection to a closed port must fail");
    assert!(!error.is_empty());
}
