//! Core value types shared between the WASM client and the Axum backend.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt::Display;

/// A type-safe identifier for any persisted record.
///
/// The two variants allow the same framework to drive numeric primary keys
/// (`u64`) and string keys (UUIDs, slugs, SKUs).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RecordId {
    String(String),
    Number(u64),
}

impl Display for RecordId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RecordId::String(s) => write!(f, "{s}"),
            RecordId::Number(n) => write!(f, "{n}"),
        }
    }
}

impl From<&str> for RecordId {
    fn from(s: &str) -> Self {
        RecordId::String(s.to_string())
    }
}

impl From<String> for RecordId {
    fn from(s: String) -> Self {
        RecordId::String(s)
    }
}

impl From<u64> for RecordId {
    fn from(n: u64) -> Self {
        RecordId::Number(n)
    }
}

impl From<usize> for RecordId {
    fn from(n: usize) -> Self {
        RecordId::Number(n as u64)
    }
}

impl RecordId {
    /// Parses a path segment coming from a REST endpoint.
    pub fn parse(raw: &str) -> Self {
        match raw.parse::<u64>() {
            Ok(n) => RecordId::Number(n),
            Err(_) => RecordId::String(raw.to_string()),
        }
    }

    pub fn as_string(&self) -> String {
        self.to_string()
    }
}

/// Page-based pagination descriptor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pagination {
    pub page: u64,
    pub per_page: u64,
}

impl Default for Pagination {
    fn default() -> Self {
        Self {
            page: 1,
            per_page: 25,
        }
    }
}

impl Pagination {
    pub fn new(page: u64, per_page: u64) -> Self {
        Self {
            page: page.max(1),
            per_page: per_page.max(1),
        }
    }

    /// Zero-based offset of the first row for this page.
    pub fn offset(&self) -> u64 {
        (self.page.max(1) - 1) * self.per_page
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum SortOrder {
    #[default]
    Asc,
    Desc,
}

impl SortOrder {
    pub fn as_str(&self) -> &'static str {
        match self {
            SortOrder::Asc => "Asc",
            SortOrder::Desc => "Desc",
        }
    }

    pub fn from_str_loose(raw: &str) -> Self {
        match raw.to_ascii_lowercase().as_str() {
            "desc" | "descending" | "-1" => SortOrder::Desc,
            _ => SortOrder::Asc,
        }
    }

    pub fn toggle(&self) -> Self {
        match self {
            SortOrder::Asc => SortOrder::Desc,
            SortOrder::Desc => SortOrder::Asc,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sort {
    pub field: String,
    pub order: SortOrder,
}

impl Sort {
    pub fn asc(field: impl Into<String>) -> Self {
        Self {
            field: field.into(),
            order: SortOrder::Asc,
        }
    }

    pub fn desc(field: impl Into<String>) -> Self {
        Self {
            field: field.into(),
            order: SortOrder::Desc,
        }
    }
}

/// Free-text plus structured field filters.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct QueryFilter {
    pub search: Option<String>,
    pub fields: serde_json::Map<String, serde_json::Value>,
}

impl QueryFilter {
    pub fn search(term: impl Into<String>) -> Self {
        Self {
            search: Some(term.into()),
            fields: serde_json::Map::new(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.search
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .is_empty()
            && self.fields.is_empty()
    }
}

/// The universal query envelope used by every `DataProvider`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct GetListParams {
    pub pagination: Pagination,
    pub sort: Option<Sort>,
    pub filter: QueryFilter,
}

impl GetListParams {
    pub fn new(page: u64, per_page: u64) -> Self {
        Self {
            pagination: Pagination::new(page, per_page),
            sort: None,
            filter: QueryFilter::default(),
        }
    }

    pub fn with_page(mut self, page: u64) -> Self {
        self.pagination.page = page.max(1);
        self
    }

    pub fn with_per_page(mut self, per_page: u64) -> Self {
        self.pagination.per_page = per_page.max(1);
        self
    }

    pub fn with_sort(mut self, sort: Option<Sort>) -> Self {
        self.sort = sort;
        self
    }

    pub fn with_search(mut self, term: impl Into<String>) -> Self {
        let term = term.into();
        self.filter.search = if term.trim().is_empty() {
            None
        } else {
            Some(term)
        };
        self
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GetListResult<T> {
    pub data: Vec<T>,
    pub total: u64,
}

impl<T> GetListResult<T> {
    pub fn new(data: Vec<T>, total: u64) -> Self {
        Self { data, total }
    }

    pub fn empty() -> Self {
        Self {
            data: Vec::new(),
            total: 0,
        }
    }

    pub fn map<U>(self, f: impl FnMut(T) -> U) -> GetListResult<U> {
        GetListResult {
            data: self.data.into_iter().map(f).collect(),
            total: self.total,
        }
    }
}

/// The shared HTTP query-string contract between `admin-rest` and `admin-axum`.
///
/// `filters` carries structured field predicates (the `f_<field>=` pairs) and
/// `trash` selects the soft-delete view. Both are applied **before** pagination
/// by `admin_core::querying::apply_list_query`, which is what makes
/// `get_many_reference` correct.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RestListQuery {
    pub page: Option<u64>,
    pub per_page: Option<u64>,
    pub sort_field: Option<String>,
    pub sort_order: Option<SortOrder>,
    pub search: Option<String>,
    #[serde(default)]
    pub trash: crate::trash::TrashFilter,
    #[serde(default)]
    pub filters: HashMap<String, serde_json::Value>,
}

impl From<&GetListParams> for RestListQuery {
    fn from(params: &GetListParams) -> Self {
        Self {
            page: Some(params.pagination.page),
            per_page: Some(params.pagination.per_page),
            sort_field: params.sort.as_ref().map(|s| s.field.clone()),
            sort_order: params.sort.as_ref().map(|s| s.order),
            search: params.filter.search.clone(),
            trash: crate::trash::TrashFilter::ActiveOnly,
            filters: params
                .filter
                .fields
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
        }
    }
}

impl RestListQuery {
    /// Converts the wire query back into the provider envelope.
    pub fn to_get_list_params(&self) -> GetListParams {
        GetListParams {
            pagination: Pagination::new(self.page.unwrap_or(1), self.per_page.unwrap_or(25)),
            sort: self.sort_field.clone().map(|field| Sort {
                field,
                order: self.sort_order.unwrap_or_default(),
            }),
            filter: QueryFilter {
                search: self.search.clone(),
                fields: self
                    .filters
                    .iter()
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect(),
            },
        }
    }
}

/// Atomic bulk delete payload (`POST /api/{resource}/batch-delete`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BatchDeleteRequest {
    pub ids: Vec<RecordId>,
}

impl BatchDeleteRequest {
    pub fn new(ids: Vec<RecordId>) -> Self {
        Self { ids }
    }
}

/// Atomic bulk field update payload (`POST /api/{resource}/batch-update`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BatchUpdateRequest {
    pub ids: Vec<RecordId>,
    pub field: String,
    pub value: String,
}

impl BatchUpdateRequest {
    pub fn new(ids: Vec<RecordId>, field: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            ids,
            field: field.into(),
            value: value.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn record_id_round_trips_both_variants() {
        assert_eq!(serde_json::to_string(&RecordId::Number(42)).unwrap(), "42");
        assert_eq!(
            serde_json::to_string(&RecordId::String("abc".into())).unwrap(),
            "\"abc\""
        );

        let numeric: RecordId = serde_json::from_str("42").unwrap();
        let textual: RecordId = serde_json::from_str("\"abc\"").unwrap();
        assert_eq!(numeric, RecordId::Number(42));
        assert_eq!(textual, RecordId::String("abc".into()));
    }

    #[test]
    fn pagination_offset_is_zero_based() {
        assert_eq!(Pagination::new(1, 25).offset(), 0);
        assert_eq!(Pagination::new(3, 25).offset(), 50);
    }

    #[test]
    fn rest_query_round_trips_params() {
        let params = GetListParams {
            pagination: Pagination::new(2, 50),
            sort: Some(Sort::desc("name")),
            filter: QueryFilter::search("acme"),
        };

        let wire = RestListQuery::from(&params);
        let back = wire.to_get_list_params();

        assert_eq!(back.pagination, params.pagination);
        assert_eq!(back.sort, params.sort);
        assert_eq!(back.filter.search, params.filter.search);
    }
}
