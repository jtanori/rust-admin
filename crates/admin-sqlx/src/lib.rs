//! SQL-injection-proof query builders for PostgreSQL and SQLite.
//!
//! Every column identifier is validated against `T::columns()` at compile-time
//! reflection level, and every value is bound as a parameter.

use admin_core::{AdminResource, BatchDeleteRequest, BatchUpdateRequest, RestListQuery, SortOrder};
use sqlx::QueryBuilder;

pub mod translate;

pub use translate::{
    firestore_structured_query, mongo_field_predicate, mongo_filter, mongo_find_command,
    regex_escape,
};

/// Returns the static column key if `candidate` is a real column on `T`.
pub fn validate_column_identifier<T: AdminResource>(candidate: &str) -> Option<&'static str> {
    T::columns()
        .into_iter()
        .find(|column| column.key == candidate)
        .map(|column| column.key)
}

fn searchable_columns<T: AdminResource>() -> Vec<&'static str> {
    T::columns()
        .into_iter()
        .filter(|column| column.searchable)
        .map(|column| column.key)
        .collect()
}

macro_rules! dialect_builders {
    ($module:ident, $db:ty) => {
        pub mod $module {
            use super::*;

            /// `SELECT * FROM table [WHERE …] [ORDER BY …] LIMIT ? OFFSET ?`
            pub fn build_paginated_select_sql<T: AdminResource>(
                table_name: &'static str,
                query: &RestListQuery,
            ) -> QueryBuilder<'static, $db> {
                let mut builder = QueryBuilder::<$db>::new(format!("SELECT * FROM {table_name}"));

                if let Some(search) = query.search.as_ref().map(|term| term.trim()) {
                    let columns = searchable_columns::<T>();
                    if !search.is_empty() && !columns.is_empty() {
                        builder.push(" WHERE (");
                        let pattern = format!("%{}%", search.to_lowercase());
                        for (index, column) in columns.iter().enumerate() {
                            if index > 0 {
                                builder.push(" OR ");
                            }
                            builder.push(format!("LOWER(CAST({column} AS TEXT)) LIKE "));
                            builder.push_bind(pattern.clone());
                        }
                        builder.push(")");
                    }
                }

                // Emit the full chain so secondary tie-breakers apply before
                // LIMIT, validating every key against `T` (unknown keys are
                // skipped; if nothing survives, fall back to the primary key).
                let chain = query.sort_chain();
                let mut emitted = false;
                for sort in &chain {
                    let Some(safe) = validate_column_identifier::<T>(&sort.field) else {
                        continue;
                    };
                    let direction = match sort.order {
                        SortOrder::Asc => "ASC",
                        SortOrder::Desc => "DESC",
                    };
                    if emitted {
                        builder.push(", ");
                    } else {
                        builder.push(" ORDER BY ");
                        emitted = true;
                    }
                    builder.push(format!("{safe} {direction}"));
                }
                if !emitted {
                    builder.push(" ORDER BY id ASC");
                }

                let per_page = query.per_page.unwrap_or(100_000).clamp(1, 100_000) as i64;
                let page = query.page.unwrap_or(1).max(1) as i64;
                let offset = (page - 1) * per_page;

                builder.push(" LIMIT ");
                builder.push_bind(per_page);
                builder.push(" OFFSET ");
                builder.push_bind(offset);

                builder
            }

            /// `SELECT COUNT(*) FROM table [WHERE …]`
            pub fn build_count_sql<T: AdminResource>(
                table_name: &'static str,
                query: &RestListQuery,
            ) -> QueryBuilder<'static, $db> {
                let mut builder =
                    QueryBuilder::<$db>::new(format!("SELECT COUNT(*) FROM {table_name}"));

                if let Some(search) = query.search.as_ref().map(|term| term.trim()) {
                    let columns = searchable_columns::<T>();
                    if !search.is_empty() && !columns.is_empty() {
                        builder.push(" WHERE (");
                        let pattern = format!("%{}%", search.to_lowercase());
                        for (index, column) in columns.iter().enumerate() {
                            if index > 0 {
                                builder.push(" OR ");
                            }
                            builder.push(format!("LOWER(CAST({column} AS TEXT)) LIKE "));
                            builder.push_bind(pattern.clone());
                        }
                        builder.push(")");
                    }
                }

                builder
            }

            /// `UPDATE table SET field = ? WHERE CAST(id AS TEXT) IN (?, …)`
            pub fn build_batch_update_sql<T: AdminResource>(
                table_name: &'static str,
                request: &BatchUpdateRequest,
            ) -> Result<QueryBuilder<'static, $db>, String> {
                let safe_column =
                    validate_column_identifier::<T>(&request.field).ok_or_else(|| {
                        format!(
                            "Invalid or unauthorized column identifier: {}",
                            request.field
                        )
                    })?;

                let mut builder =
                    QueryBuilder::<$db>::new(format!("UPDATE {table_name} SET {safe_column} = "));
                builder.push_bind(request.value.clone());
                builder.push(" WHERE CAST(id AS TEXT) IN (");

                {
                    let mut separated = builder.separated(", ");
                    for id in &request.ids {
                        separated.push_bind(id.to_string());
                    }
                    separated.push_unseparated(")");
                }

                Ok(builder)
            }

            /// `DELETE FROM table WHERE CAST(id AS TEXT) IN (?, …)`
            pub fn build_batch_delete_sql<T: AdminResource>(
                table_name: &'static str,
                request: &BatchDeleteRequest,
            ) -> QueryBuilder<'static, $db> {
                let mut builder = QueryBuilder::<$db>::new(format!(
                    "DELETE FROM {table_name} WHERE CAST(id AS TEXT) IN ("
                ));

                {
                    let mut separated = builder.separated(", ");
                    for id in &request.ids {
                        separated.push_bind(id.to_string());
                    }
                    separated.push_unseparated(")");
                }

                builder
            }

            /// Convenience shim so `DB` stays a compile-time-only concern.
            pub fn supports_database(_: &$db) -> bool {
                true
            }
        }
    };
}

dialect_builders!(sqlite, sqlx::Sqlite);
dialect_builders!(postgres, sqlx::Postgres);

/// Default dialect used by the docs (`SQLite`).
pub use sqlite::{
    build_batch_delete_sql, build_batch_update_sql, build_count_sql, build_paginated_select_sql,
};

/// Postgres variants (`$1`, `$2`, … placeholders).
pub mod pg {
    pub use super::postgres::{
        build_batch_delete_sql, build_batch_update_sql, build_count_sql, build_paginated_select_sql,
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use admin_core::{ColumnDef, RecordId};

    #[derive(Clone)]
    struct Invoice {
        id: u64,
        title: String,
        status: String,
    }

    impl AdminResource for Invoice {
        const RESOURCE_NAME: &'static str = "invoices";
        const RESOURCE_LABEL: &'static str = "Invoices";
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
                    searchable: true,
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
                _ => String::new(),
            }
        }
    }

    #[test]
    fn validates_column_identifiers() {
        assert_eq!(
            validate_column_identifier::<Invoice>("title"),
            Some("title")
        );
        assert_eq!(
            validate_column_identifier::<Invoice>("title; DROP TABLE"),
            None
        );
        assert_eq!(validate_column_identifier::<Invoice>("nope"), None);
    }

    #[test]
    fn builds_parameterized_search_and_sort() {
        let query = RestListQuery {
            page: Some(2),
            per_page: Some(25),
            sort_field: Some("title".into()),
            sort_order: Some(SortOrder::Desc),
            search: Some("acme".into()),
            ..Default::default()
        };

        let builder = build_paginated_select_sql::<Invoice>("invoices", &query);
        let sql = builder.sql().to_string();

        assert!(sql.starts_with("SELECT * FROM invoices"));
        assert!(sql.contains("LOWER(CAST(title AS TEXT)) LIKE ?"));
        assert!(sql.contains("ORDER BY title DESC"));
        assert!(sql.contains("LIMIT ?"));
        assert!(sql.contains("OFFSET ?"));
        assert!(
            !sql.contains("acme"),
            "search must be bound, not interpolated"
        );
    }

    #[test]
    fn rejects_unknown_sort_columns() {
        let query = RestListQuery {
            sort_field: Some("title; DROP TABLE invoices".into()),
            ..Default::default()
        };

        let sql = build_paginated_select_sql::<Invoice>("invoices", &query)
            .sql()
            .to_string();
        assert!(sql.contains("ORDER BY id ASC"));
        assert!(!sql.contains("DROP TABLE"));
    }

    #[test]
    fn builds_multi_key_sort_chains_before_limit() {
        let query = RestListQuery {
            sorts: vec![
                admin_core::Sort {
                    field: "status".into(),
                    order: SortOrder::Asc,
                },
                admin_core::Sort {
                    field: "title".into(),
                    order: SortOrder::Desc,
                },
            ],
            ..Default::default()
        };

        let sql = build_paginated_select_sql::<Invoice>("invoices", &query)
            .sql()
            .to_string();

        assert!(sql.contains("ORDER BY status ASC, title DESC"), "{sql}");
        let order_at = sql.find("ORDER BY").expect("ORDER BY clause");
        let limit_at = sql.find("LIMIT").expect("LIMIT clause");
        assert!(order_at < limit_at, "sort must run before pagination");
    }

    #[test]
    fn builds_batch_update_with_whitelisted_column() {
        let request = BatchUpdateRequest::new(
            vec![RecordId::Number(1), RecordId::Number(2)],
            "status",
            "Paid",
        );

        let sql = build_batch_update_sql::<Invoice>("invoices", &request)
            .unwrap()
            .sql()
            .to_string();

        assert!(sql.starts_with("UPDATE invoices SET status = ?"));
        assert!(sql.contains("IN (?, ?)"));
        assert!(!sql.contains("Paid"));
    }

    #[test]
    fn batch_update_rejects_unknown_column() {
        let request =
            BatchUpdateRequest::new(vec![RecordId::Number(1)], "status = 'Paid'; --", "x");
        assert!(build_batch_update_sql::<Invoice>("invoices", &request).is_err());
    }

    #[test]
    fn builds_batch_delete() {
        let request = BatchDeleteRequest::new(vec![RecordId::Number(7)]);
        let sql = build_batch_delete_sql::<Invoice>("invoices", &request)
            .sql()
            .to_string();
        assert!(sql.starts_with("DELETE FROM invoices WHERE CAST(id AS TEXT) IN (?)"));
    }

    #[test]
    fn postgres_dialect_uses_numbered_placeholders() {
        let query = RestListQuery {
            search: Some("paid".into()),
            ..Default::default()
        };
        let sql = pg::build_paginated_select_sql::<Invoice>("invoices", &query)
            .sql()
            .to_string();
        assert!(
            sql.contains("$1"),
            "postgres placeholders should be numbered: {sql}"
        );
    }
}
