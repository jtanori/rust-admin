//! # admin-core
//!
//! Headless contracts shared by every layer of Rust-Admin.
//!
//! This crate contains **zero UI dependencies**. It defines the data provider
//! abstraction, resource metadata, RBAC policies, revision tracking, the smart
//! query DSL, hierarchy flattening and the streaming export serializers.
//!
//! ```
//! use admin_core::prelude::*;
//!
//! let params = GetListParams::default()
//!     .with_page(2)
//!     .with_search("acme");
//!
//! assert_eq!(params.pagination.page, 2);
//! assert_eq!(params.filter.search.as_deref(), Some("acme"));
//! ```

pub mod aggregation;
pub mod ai;
pub mod auth;
pub mod calendar;
pub mod config;
pub mod data_provider;
pub mod export;
pub mod history;
pub mod i18n;
pub mod import;
pub mod lifecycle;
pub mod locks;
pub mod navigation;
pub mod openapi;
pub mod query_dsl;
pub mod querying;
pub mod rbac;
pub mod realtime;
pub mod resource;
pub mod schema;
pub mod search;
pub mod theme;
pub mod trash;
pub mod tree;
pub mod types;

pub use aggregation::*;
pub use ai::*;
pub use auth::*;
pub use calendar::*;
pub use config::*;
pub use data_provider::*;
pub use export::*;
pub use history::*;
pub use i18n::*;
pub use import::*;
pub use lifecycle::*;
pub use locks::*;
pub use navigation::*;
pub use openapi::*;
pub use query_dsl::*;
pub use querying::*;
pub use rbac::*;
pub use realtime::*;
pub use resource::*;
pub use schema::*;
pub use search::*;
pub use theme::*;
pub use trash::*;
pub use tree::*;
pub use types::*;

/// Convenience re-exports used by generated code and application code.
pub mod prelude {
    pub use crate::ai::{
        AiCompletionParams, AiCompletionResult, AiError, AiImproveParams, AiImproveResult,
        AiProvider, AiProviderInfo, LocalDeterministicProvider, SharedAiProvider,
    };
    pub use crate::auth::{AuditAction, AuditEvent, AuditStatus, Role, UserIdentity};
    pub use crate::data_provider::{DataError, DataProvider, DataProviderExt};
    pub use crate::export::{serialize_to_csv, serialize_to_json, ExportFormat};
    pub use crate::history::{compute_record_diff, FieldDiff, RecordRevision};
    pub use crate::lifecycle::LifecycleDataProvider;
    pub use crate::locks::RecordLock;
    pub use crate::navigation::{
        NavAccess, NavAccessMap, NavGroup, RecordRef, RouteState, RouteView,
    };
    pub use crate::query_dsl::{ComparisonOp, FieldPredicate, ParsedSmartQuery, SavedViewPreset};
    pub use crate::rbac::{mask_sensitive_value, EnterprisePolicy, FieldPermission};
    pub use crate::resource::{
        AdminResource, ColumnDef, ReferenceFieldMeta, ResourceMeta, SelectFieldMeta,
    };
    pub use crate::search::{
        SearchAccessPolicy, SearchCaller, SearchError, SearchGroup, SearchProvider, SearchRequest,
        SearchResult, SharedSearchProvider,
    };
    pub use crate::tree::{flatten_visible_tree, FlattenedTreeNode, HierarchicalResource};
    pub use crate::types::{
        BatchDeleteRequest, BatchUpdateRequest, GetListParams, GetListResult, Pagination,
        QueryFilter, RecordId, RestListQuery, Sort, SortOrder,
    };
}
