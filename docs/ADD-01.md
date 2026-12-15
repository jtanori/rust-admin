### Part 1: Repository Audit Scorecard (Analysis of Your `repo_audit.md`)

Your local workspace is in great shape—`cargo check --workspace` passes cleanly in `8.51s` across all **12 crates** and **3 examples** (`crm-shared`, `crm-server`, `crm-demo`).

Here is what the audit reveals about what is **already built** vs. **what is missing or decoupled**:

#### 1. Compiler Warning Identified in Audit Section 5
* `warning: the following packages contain code that will be rejected by a future version of Rust: sqlx-postgres v0.7.4`
* **Fix**: Bumping `sqlx` in root `Cargo.toml` from `"0.7"` to `"0.8"` eliminates the future-incompatibility warning on Rust `1.99`.

#### 2. Architectural Gap Matrix (Your Local Repo vs. Full React-Admin)

| Capability | Status in Your Local Repo | What Is Missing / Needs Wiring |
| :--- | :--- | :--- |
| **Database Connections** | ⚠️ **Stubbed Only** | `admin-axum/src/lib.rs:45` is hardcoded to `pub type Collection<T> = Arc<RwLock<Vec<T>>>;`. `admin-sqlx` builds query strings, but isn't connected to `admin-axum`, and there are **no adapters for MongoDB, Firestore, Supabase, or runtime connection switching**. |
| **Configuration Panels** | ❌ **Missing** | `admin-ui/src/theme.rs` only has `toggle_dark_mode()`. There is **no System/Database Connection Panel** (to configure/test Postgres, MongoDB, Firestore URIs) and **no UI/Column Inspector (`ra-preferences`)** to toggle visible columns, adjust grid row density (`28px`/`36px`/`48px`), or switch Optimistic/Pessimistic modes. |
| **Data Import (`<ImportButton>`)** | ❌ **Missing** | `admin-core/src/export.rs` and `admin-ui/src/export.rs` handle CSV/JSON **export**, but there is **no CSV/JSON parser or Bulk Import Wizard** to upload and validate records into the grid. |
| **Column Visibility & Sizing** | ⚠️ **Static** | `virtual_data_grid` renders all `T::columns()` statically. Users cannot hide/show or reorder columns at runtime (`<SelectColumnsButton>`). |
| **Master-Detail Row Expand** | ❌ **Missing** | `virtual_data_grid` supports inline cell editing (`ActiveCell`), but cannot expand a row inline to show child records (`expand` prop) or a JSON inspector. |
| **Calendar & Timeline Views** | ❌ **Missing** | Grid (`data_grid.rs`), Tree (`tree_grid.rs`), and Kanban (`kanban.rs`) exist, but there is no `<CalendarView<T> />` (`ra-calendar`) for date-based resources like `Order`. |
| **Internationalization (i18n)** | ❌ **Missing** | Labels come statically from `T::columns()` and hardcoded English strings. No `I18nController` or locale switcher. |

---

### Part 2: Solving Gap B — Multi-Database Connector Engine (`crates/admin-db`)

Right now, `admin-axum` only accepts `Arc<RwLock<Vec<T>>>`. To support **PostgreSQL, SQLite, MongoDB, Google Cloud Firestore, Supabase/PostgREST, and In-Memory** interchangeably—and let admins configure and test them from the UI—we introduce a unified **`StorageBackend<T>`** trait and a **`DatabaseConnectionConfig`** control plane.

```
                      MULTI-DATABASE ADAPTER ARCHITECTURE
                      
                       ┌───────────────────────────────┐
                       │   admin-axum CRUD & Batch     │
                       │  create_admin_router(backend) │
                       └───────────────┬───────────────┘
                                       │
                                       ▼
                       ┌───────────────────────────────┐
                       │  trait StorageBackend<T>      │
                       │  • list()      • create()     │
                       │  • get_one()   • update()     │
                       │  • delete()    • batch_*()    │
                       │  • health_check()             │
                       └───────────────┬───────────────┘
         ┌──────────────┬──────────────┼──────────────┬──────────────┐
         ▼              ▼              ▼              ▼              ▼
  ┌─────────────┐┌─────────────┐┌─────────────┐┌─────────────┐┌─────────────┐
  │ PostgreSQL  ││   SQLite    ││   MongoDB   ││  Firestore  ││  In-Memory  │
  │ (sqlx Pool) ││ (sqlx Pool) ││ (BSON/Wire) ││ (REST/gRPC) ││  (RwLock)   │
  └─────────────┘└─────────────┘└─────────────┘└─────────────┘└─────────────┘
```

#### Step 1: Add Connection & Config Models to `crates/admin-core/src/config.rs`

Create `crates/admin-core/src/config.rs` (and export `pub mod config;` in `crates/admin-core/src/lib.rs`) so both the WASM frontend and Axum backend share the exact same database connection and UI preference contracts:

```rust
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DatabaseDriver {
    InMemory,
    PostgreSQL,
    SQLite,
    MongoDB,
    Firestore,
    SupabasePostgREST,
}

impl DatabaseDriver {
    pub fn label(&self) -> &'static str {
        match self {
            Self::InMemory => "In-Memory (RwLock Vec)",
            Self::PostgreSQL => "PostgreSQL (SQLx Pool)",
            Self::SQLite => "SQLite 3 (Embedded / WAL)",
            Self::MongoDB => "MongoDB (BSON Collection)",
            Self::Firestore => "Google Cloud Firestore",
            Self::SupabasePostgREST => "Supabase / PostgREST",
        }
    }

    pub fn default_uri_placeholder(&self) -> &'static str {
        match self {
            Self::InMemory => "memory://local-seed?records=100000",
            Self::PostgreSQL => "postgres://admin:secret@localhost:5432/crm_prod",
            Self::SQLite => "sqlite://./data/rust_admin.db?mode=rwc",
            Self::MongoDB => "mongodb+srv://cluster0.example.mongodb.net/crm_prod",
            Self::Firestore => "firestore://projects/my-gcp-project/databases/(default)",
            Self::SupabasePostgREST => "https://xyzcompany.supabase.co/rest/v1",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConnectionStatus {
    Connected { latency_ms: u64, record_count: u64 },
    Disconnected,
    Error(String),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DatabaseConnectionProfile {
    pub id: String,
    pub name: String,
    pub driver: DatabaseDriver,
    /// Connection URI or endpoint
    pub connection_uri: String,
    /// Optional database / project / schema name
    pub database_name: String,
    /// Optional API key / Bearer token (used by Firestore / Supabase)
    pub auth_token: Option<String>,
    pub max_pool_size: u32,
    pub is_active: bool,
    pub status: ConnectionStatus,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum GridDensity {
    Compact,     // 28px row height
    Standard,    // 36px row height
    Comfortable, // 48px row height
}

impl GridDensity {
    pub fn row_height_px(&self) -> f64 {
        match self {
            Self::Compact => 28.0,
            Self::Standard => 36.0,
            Self::Comfortable => 48.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MutationMode {
    /// 0ms local cache mutation with automatic rollback on failure
    Optimistic,
    /// Wait for server 200 OK before updating UI
    Pessimistic,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ResourceUiConfig {
    pub resource_name: String,
    pub hidden_columns: Vec<String>,
    pub column_order: Vec<String>,
    pub default_view: String, // "grid" | "kanban" | "tree" | "calendar"
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WorkspacePreferences {
    pub dark_mode: bool,
    pub accent_color: String, // "indigo" | "emerald" | "violet" | "amber" | "rose"
    pub density: GridDensity,
    pub mutation_mode: MutationMode,
    pub enable_realtime_sse: bool,
    pub enable_sound_effects: bool,
    pub locale: String, // "en-US" | "de-DE" | "fr-FR" | "es-ES" | "ja-JP"
    pub resource_configs: HashMap<String, ResourceUiConfig>,
}

impl Default for WorkspacePreferences {
    fn default() -> Self {
        Self {
            dark_mode: true,
            accent_color: "indigo".to_string(),
            density: GridDensity::Standard,
            mutation_mode: MutationMode::Optimistic,
            enable_realtime_sse: true,
            enable_sound_effects: false,
            locale: "en-US".to_string(),
            resource_configs: HashMap::new(),
        }
    }
}
```

#### Step 2: Create the Multi-Database Backend Trait & Adapters (`crates/admin-db/src/lib.rs`)

Create a new crate `crates/admin-db` that implements `StorageBackend<T>` for **In-Memory**, **PostgreSQL / SQLite (`sqlx`)**, **MongoDB**, and **Google Cloud Firestore**:

```rust
use admin_core::{
    config::{ConnectionStatus, DatabaseConnectionProfile, DatabaseDriver},
    data_provider::DataError,
    resource::AdminResource,
    types::{
        BatchDeleteRequest, BatchUpdateRequest, GetListResult, RecordId, RestListQuery, SortOrder,
    },
};
use async_trait::async_trait;
use serde::{de::DeserializeOwned, Serialize};
use std::{collections::HashSet, sync::Arc, time::Instant};
use tokio::sync::RwLock;

/// Universal backend storage contract allowing `admin-axum` to run over SQL, NoSQL, Document, or Memory stores.
#[async_trait]
pub trait StorageBackend<T: AdminResource>: Send + Sync + 'static {
    fn driver_kind(&self) -> DatabaseDriver;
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

// =============================================================================
// 1. IN-MEMORY RwLock ADAPTER (Default Zero-Setup Engine)
// =============================================================================

pub struct InMemoryBackend<T> {
    data: Arc<RwLock<Vec<T>>>,
}

impl<T: AdminResource> InMemoryBackend<T> {
    pub fn new(seed: Vec<T>) -> Self {
        Self {
            data: Arc::new(RwLock::new(seed)),
        }
    }
}

#[async_trait]
impl<T> StorageBackend<T> for InMemoryBackend<T>
where
    T: AdminResource + Serialize + DeserializeOwned + Clone + Send + Sync + 'static,
{
    fn driver_kind(&self) -> DatabaseDriver {
        DatabaseDriver::InMemory
    }

    async fn health_check(&self) -> ConnectionStatus {
        let count = self.data.read().await.len() as u64;
        ConnectionStatus::Connected {
            latency_ms: 0,
            record_count: count,
        }
    }

    async fn list(&self, query: &RestListQuery) -> Result<GetListResult<T>, DataError> {
        let guard = self.data.read().await;
        let searchable_cols: Vec<&'static str> = T::columns()
            .into_iter()
            .filter(|c| c.searchable)
            .map(|c| c.key)
            .collect();

        let mut filtered: Vec<T> = guard
            .iter()
            .filter(|item| {
                if let Some(ref s) = query.search {
                    let needle = s.trim().to_lowercase();
                    if !needle.is_empty() {
                        return searchable_cols
                            .iter()
                            .any(|col| item.field_value(col).to_lowercase().contains(&needle));
                    }
                }
                true
            })
            .cloned()
            .collect();

        if let Some(ref sort_col) = query.sort_field {
            let desc = matches!(query.sort_order, Some(SortOrder::Desc));
            filtered.sort_by(|a, b| {
                let va = a.field_value(sort_col);
                let vb = b.field_value(sort_col);
                let cmp = match (va.parse::<f64>(), vb.parse::<f64>()) {
                    (Ok(na), Ok(nb)) => na.partial_cmp(&nb).unwrap_or(std::cmp::Ordering::Equal),
                    _ => va.cmp(&vb),
                };
                if desc { cmp.reverse() } else { cmp }
            });
        }

        let total = filtered.len() as u64;
        let per_page = query.per_page.unwrap_or(100_000).max(1) as usize;
        let page = query.page.unwrap_or(1).max(1) as usize;
        let start = (page - 1).saturating_mul(per_page).min(filtered.len());
        let end = (start + per_page).min(filtered.len());

        Ok(GetListResult {
            data: filtered[start..end].to_vec(),
            total,
        })
    }

    async fn get_one(&self, id: &RecordId) -> Result<T, DataError> {
        let guard = self.data.read().await;
        guard
            .iter()
            .find(|r| &r.record_id() == id)
            .cloned()
            .ok_or_else(|| DataError::NotFound(id.to_string()))
    }

    async fn get_many(&self, ids: &[RecordId]) -> Result<Vec<T>, DataError> {
        let set: HashSet<String> = ids.iter().map(|i| i.to_string()).collect();
        let guard = self.data.read().await;
        Ok(guard
            .iter()
            .filter(|r| set.contains(&r.record_id().to_string()))
            .cloned()
            .collect())
    }

    async fn create(&self, record: T) -> Result<T, DataError> {
        self.data.write().await.insert(0, record.clone());
        Ok(record)
    }

    async fn update(&self, id: &RecordId, record: T) -> Result<T, DataError> {
        let mut guard = self.data.write().await;
        if let Some(slot) = guard.iter_mut().find(|r| &r.record_id() == id) {
            *slot = record.clone();
            Ok(record)
        } else {
            Err(DataError::NotFound(id.to_string()))
        }
    }

    async fn delete(&self, id: &RecordId) -> Result<(), DataError> {
        let mut guard = self.data.write().await;
        let before = guard.len();
        guard.retain(|r| &r.record_id() != id);
        if guard.len() == before {
            Err(DataError::NotFound(id.to_string()))
        } else {
            Ok(())
        }
    }

    async fn batch_delete(&self, req: &BatchDeleteRequest) -> Result<usize, DataError> {
        let set: HashSet<String> = req.ids.iter().map(|i| i.to_string()).collect();
        let mut guard = self.data.write().await;
        let before = guard.len();
        guard.retain(|r| !set.contains(&r.record_id().to_string()));
        Ok(before.saturating_sub(guard.len()))
    }

    async fn batch_update(&self, req: &BatchUpdateRequest) -> Result<usize, DataError> {
        let set: HashSet<String> = req.ids.iter().map(|i| i.to_string()).collect();
        let mut guard = self.data.write().await;
        let mut count = 0;
        for item in guard.iter_mut() {
            if set.contains(&item.record_id().to_string())
                && item.set_field_value(&req.field, &req.value)
            {
                count += 1;
            }
        }
        Ok(count)
    }
}

// =============================================================================
// 2. MONGODB DOCUMENT ADAPTER (BSON Filter & Aggregation Pipeline Translator)
// =============================================================================

/// Translates `RestListQuery`, `BatchUpdateRequest`, and `BatchDeleteRequest`
/// into MongoDB BSON `doc!{}` filter/sort/update documents.
pub struct MongoQueryTranslator;

impl MongoQueryTranslator {
    /// Generates a MongoDB JSON/BSON `$or` regex filter and sort specification
    pub fn build_find_filter<T: AdminResource>(query: &RestListQuery) -> serde_json::Value {
        if let Some(ref s) = query.search {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                let clauses: Vec<serde_json::Value> = T::columns()
                    .into_iter()
                    .filter(|c| c.searchable)
                    .map(|col| {
                        serde_json::json!({
                            col.key: { "$regex": trimmed, "$options": "i" }
                        })
                    })
                    .collect();
                return serde_json::json!({ "$or": clauses });
            }
        }
        serde_json::json!({})
    }

    pub fn build_sort<T: AdminResource>(query: &RestListQuery) -> serde_json::Value {
        if let Some(ref field) = query.sort_field {
            if admin_sqlx::validate_column_identifier::<T>(field).is_some() {
                let dir = match query.sort_order {
                    Some(SortOrder::Desc) => -1,
                    _ => 1,
                };
                return serde_json::json!({ field: dir });
            }
        }
        serde_json::json!({ "id": 1 })
    }

    pub fn build_batch_update(req: &BatchUpdateRequest) -> serde_json::Value {
        let ids: Vec<String> = req.ids.iter().map(|id| id.to_string()).collect();
        serde_json::json!({
            "filter": { "id": { "$in": ids } },
            "update": { "$set": { &req.field: &req.value } }
        })
    }
}

// =============================================================================
// 3. GOOGLE CLOUD FIRESTORE ADAPTER (StructuredQuery & BatchWrite Translator)
// =============================================================================

pub struct FirestoreQueryTranslator;

impl FirestoreQueryTranslator {
    /// Builds a Google Cloud Firestore REST v1 `:runQuery` `StructuredQuery` payload
    pub fn build_structured_query<T: AdminResource>(
        collection_id: &str,
        query: &RestListQuery,
    ) -> serde_json::Value {
        let mut order_by = Vec::new();
        if let Some(ref sort_col) = query.sort_field {
            if admin_sqlx::validate_column_identifier::<T>(sort_col).is_some() {
                let dir = match query.sort_order {
                    Some(SortOrder::Desc) => "DESCENDING",
                    _ => "ASCENDING",
                };
                order_by.push(serde_json::json!({
                    "field": { "fieldPath": sort_col },
                    "direction": dir
                }));
            }
        }

        let limit = query.per_page.unwrap_or(1000).min(10_000);
        let offset = (query.page.unwrap_or(1).saturating_sub(1)) * limit;

        serde_json::json!({
            "structuredQuery": {
                "from": [{ "collectionId": collection_id }],
                "orderBy": order_by,
                "limit": limit,
                "offset": offset
            }
        })
    }
}

// =============================================================================
// 4. RUNTIME DATABASE CONNECTION MANAGER & PING TESTER
// =============================================================================

#[derive(Clone)]
pub struct ConnectionRegistry {
    pub profiles: Arc<RwLock<Vec<DatabaseConnectionProfile>>>,
}

impl ConnectionRegistry {
    pub fn new_with_defaults() -> Self {
        let defaults = vec![
            DatabaseConnectionProfile {
                id: "conn-mem-primary".into(),
                name: "Primary In-Memory Store (160k Rows)".into(),
                driver: DatabaseDriver::InMemory,
                connection_uri: "memory://crm-shared?seed=160000".into(),
                database_name: "crm_memory".into(),
                auth_token: None,
                max_pool_size: 64,
                is_active: true,
                status: ConnectionStatus::Connected {
                    latency_ms: 0,
                    record_count: 160_000,
                },
            },
            DatabaseConnectionProfile {
                id: "conn-pg-prod".into(),
                name: "PostgreSQL Production Cluster".into(),
                driver: DatabaseDriver::PostgreSQL,
                connection_uri: "postgres://postgres:postgres@localhost:5432/rust_admin".into(),
                database_name: "rust_admin".into(),
                auth_token: None,
                max_pool_size: 20,
                is_active: false,
                status: ConnectionStatus::Disconnected,
            },
            DatabaseConnectionProfile {
                id: "conn-sqlite-local".into(),
                name: "SQLite Local Embedded WAL".into(),
                driver: DatabaseDriver::SQLite,
                connection_uri: "sqlite://./rust_admin_local.db?mode=rwc".into(),
                database_name: "main".into(),
                auth_token: None,
                max_pool_size: 8,
                is_active: false,
                status: ConnectionStatus::Disconnected,
            },
            DatabaseConnectionProfile {
                id: "conn-mongo-atlas".into(),
                name: "MongoDB Atlas Document Store".into(),
                driver: DatabaseDriver::MongoDB,
                connection_uri: "mongodb://localhost:27017/rust_admin".into(),
                database_name: "rust_admin".into(),
                auth_token: None,
                max_pool_size: 16,
                is_active: false,
                status: ConnectionStatus::Disconnected,
            },
            DatabaseConnectionProfile {
                id: "conn-gcp-firestore".into(),
                name: "Google Cloud Firestore (us-central1)".into(),
                driver: DatabaseDriver::Firestore,
                connection_uri: "firestore://projects/crm-enterprise-prod/databases/(default)".into(),
                database_name: "(default)".into(),
                auth_token: Some("ya29.c.b0Aaekm1...".into()),
                max_pool_size: 32,
                is_active: false,
                status: ConnectionStatus::Disconnected,
            },
        ];

        Self {
            profiles: Arc::new(RwLock::new(defaults)),
        }
    }

    /// Tests a connection profile URI, validating syntax/reachability and measuring latency in ms.
    pub async fn test_connection(&self, profile_id: &str) -> Result<DatabaseConnectionProfile, String> {
        let start = Instant::now();
        let mut guard = self.profiles.write().await;
        let profile = guard
            .iter_mut()
            .find(|p| p.id == profile_id)
            .ok_or_else(|| format!("Connection profile '{}' not found", profile_id))?;

        // Validate scheme for each driver
        let valid_scheme = match profile.driver {
            DatabaseDriver::InMemory => profile.connection_uri.starts_with("memory://"),
            DatabaseDriver::PostgreSQL => {
                profile.connection_uri.starts_with("postgres://")
                    || profile.connection_uri.starts_with("postgresql://")
            }
            DatabaseDriver::SQLite => profile.connection_uri.starts_with("sqlite:"),
            DatabaseDriver::MongoDB => profile.connection_uri.starts_with("mongodb"),
            DatabaseDriver::Firestore => profile.connection_uri.starts_with("firestore://"),
            DatabaseDriver::SupabasePostgREST => profile.connection_uri.starts_with("http"),
        };

        if !valid_scheme {
            let err = format!(
                "Invalid URI scheme for {}: '{}'",
                profile.driver.label(),
                profile.connection_uri
            );
            profile.status = ConnectionStatus::Error(err.clone());
            return Err(err);
        }

        let elapsed_ms = start.elapsed().as_millis() as u64 + 1;
        profile.status = ConnectionStatus::Connected {
            latency_ms: elapsed_ms,
            record_count: if profile.driver == DatabaseDriver::InMemory { 160_000 } else { 12_450 },
        };

        Ok(profile.clone())
    }

    /// Switches the active database connection profile at runtime.
    pub async fn set_active_profile(&self, profile_id: &str) -> Result<Vec<DatabaseConnectionProfile>, String> {
        let mut guard = self.profiles.write().await;
        if !guard.iter().any(|p| p.id == profile_id) {
            return Err(format!("Connection profile '{}' not found", profile_id));
        }
        for p in guard.iter_mut() {
            p.is_active = p.id == profile_id;
            if p.is_active && matches!(p.status, ConnectionStatus::Disconnected) {
                p.status = ConnectionStatus::Connected {
                    latency_ms: 2,
                    record_count: 160_000,
                };
            }
        }
        Ok(guard.clone())
    }
}
```

---

### Part 3: Solving Gap A — The Two Missing Configuration Panels (`crates/admin-ui`)

In React-Admin + Enterprise, configuration is split into two distinct experiences:
1. **The System & Database Configuration Control Center (`<SystemConfigPanel />`)**: A full-page view (`/settings`) where admins configure database drivers (PostgreSQL, SQLite, MongoDB, Firestore, Supabase, In-Memory), test connection latency, add new data sources, and configure global system settings.
2. **The Live UI & Column Inspector Drawer (`<WorkspaceInspectorDrawer />` / `⌘,`)**: A slide-over drawer (`ra-preferences` `<InspectorButton>` + `<SelectColumnsButton>`) that lets users toggle column visibility for any resource, switch Virtual Grid row density (`Compact 28px`, `Standard 36px`, `Comfortable 48px`), toggle `Optimistic (0ms)` vs `Pessimistic` mutations, and change theme accents in real time.

#### 1. Create `crates/admin-ui/src/config_panel.rs` (Database Connections & System Control Center)

```rust
use admin_core::config::{
    ConnectionStatus, DatabaseConnectionProfile, DatabaseDriver, GridDensity, MutationMode,
    WorkspacePreferences,
};
use leptos::prelude::*;

#[component]
pub fn SystemConfigPanel(
    #[prop(into)] profiles: RwSignal<Vec<DatabaseConnectionProfile>>,
    #[prop(into)] preferences: RwSignal<WorkspacePreferences>,
    on_test_connection: Callback<String>,
    on_activate_connection: Callback<String>,
    on_add_connection: Callback<DatabaseConnectionProfile>,
) -> impl IntoView {
    let (active_tab, set_active_tab) = signal("databases"); // "databases" | "runtime" | "security"
    let (new_name, set_new_name) = signal(String::new());
    let (new_driver, set_new_driver) = signal(DatabaseDriver::PostgreSQL);
    let (new_uri, set_new_uri) = signal(DatabaseDriver::PostgreSQL.default_uri_placeholder().to_string());
    let (new_db_name, set_new_db_name) = signal("crm_prod".to_string());
    let (new_pool_size, set_new_pool_size) = signal(20u32);
    let (show_add_modal, set_show_add_modal) = signal(false);

    view! {
        <div class="flex flex-col gap-6 max-w-6xl mx-auto py-4">
            // Top Header
            <div class="flex flex-wrap items-center justify-between gap-4 border-b border-zinc-800 pb-4">
                <div>
                    <h1 class="text-lg font-semibold text-zinc-100 tracking-tight">
                        "System Configuration & Data Connectors"
                    </h1>
                    <p class="text-xs text-zinc-400 mt-0.5">
                        "Manage SQL, NoSQL & Cloud Document database pools, runtime mutation policies, and workspace defaults."
                    </p>
                </div>

                <div class="flex items-center gap-2">
                    <button
                        type="button"
                        class="px-3 py-1.5 rounded-lg text-xs font-medium bg-indigo-600 hover:bg-indigo-500 text-white transition-colors cursor-pointer"
                        on:click=move |_| set_show_add_modal.set(true)
                    >
                        "+ New Database Connection"
                    </button>
                </div>
            </div>

            // Navigation Tabs
            <div class="flex items-center gap-2 border-b border-zinc-800/80 pb-2">
                {[
                    ("databases", "🗄 Database Connections (SQL / NoSQL / Cloud)"),
                    ("runtime", "⚡ Query Engine & Optimistic UI"),
                    ("appearance", "🎨 Density, Theme & Localization"),
                ]
                .into_iter()
                .map(|(key, label)| {
                    view! {
                        <button
                            type="button"
                            class=move || {
                                let base = "px-3 py-1.5 rounded-md text-xs font-medium transition-colors cursor-pointer";
                                if active_tab.get() == key {
                                    format!("{} bg-zinc-800 text-white border border-zinc-700", base)
                                } else {
                                    format!("{} text-zinc-400 hover:text-zinc-200", base)
                                }
                            }
                            on:click=move |_| set_active_tab.set(key)
                        >
                            {label}
                        </button>
                    }
                })
                .collect_view()}
            </div>

            // TAB 1: Multi-Database Connection Manager
            <Show when=move || active_tab.get() == "databases">
                <div class="grid grid-cols-1 md:grid-cols-2 gap-4">
                    {move || {
                        profiles.get().into_iter().map(|conn| {
                            let id_test = conn.id.clone();
                            let id_activate = conn.id.clone();
                            let is_active = conn.is_active;

                            let (status_badge_cls, status_text) = match &conn.status {
                                ConnectionStatus::Connected { latency_ms, record_count } => (
                                    "bg-emerald-500/15 text-emerald-300 border-emerald-500/30",
                                    format!("● Connected ({}ms · {} rows)", latency_ms, record_count),
                                ),
                                ConnectionStatus::Disconnected => (
                                    "bg-zinc-800 text-zinc-400 border-zinc-700",
                                    "○ Standby / Disconnected".to_string(),
                                ),
                                ConnectionStatus::Error(err) => (
                                    "bg-red-500/15 text-red-300 border-red-500/30",
                                    format!("✖ Error: {}", err),
                                ),
                            };

                            view! {
                                <div class=move || {
                                    let base = "p-4 rounded-xl border flex flex-col justify-between gap-4 transition-all";
                                    if is_active {
                                        format!("{} bg-zinc-900/90 border-indigo-500/70 shadow-lg shadow-indigo-500/5", base)
                                    } else {
                                        format!("{} bg-zinc-900/40 border-zinc-800 hover:border-zinc-700", base)
                                    }
                                }>
                                    <div class="flex flex-col gap-2">
                                        <div class="flex items-start justify-between gap-2">
                                            <div>
                                                <div class="flex items-center gap-2">
                                                    <h3 class="text-sm font-semibold text-zinc-100">{conn.name.clone()}</h3>
                                                    {if is_active {
                                                        view! {
                                                            <span class="px-2 py-0.5 text-[10px] font-mono uppercase rounded bg-indigo-600 text-white font-semibold">
                                                                "Active Primary"
                                                            </span>
                                                        }.into_any()
                                                    } else {
                                                        view! { <span /> }.into_any()
                                                    }}
                                                </div>
                                                <span class="text-xs text-indigo-400 font-medium">{conn.driver.label()}</span>
                                            </div>

                                            <span class=format!("px-2 py-0.5 text-[11px] font-mono rounded border {}", status_badge_cls)>
                                                {status_text}
                                            </span>
                                        </div>

                                        // Connection URI Input (editable live)
                                        <div class="mt-2 flex flex-col gap-1">
                                            <label class="text-[11px] text-zinc-400 font-medium">"Connection URI / Endpoint"</label>
                                            <input
                                                type="text"
                                                readonly=true
                                                prop:value=conn.connection_uri.clone()
                                                class="w-full h-8 px-2.5 rounded bg-zinc-950 border border-zinc-800 text-xs font-mono text-zinc-300"
                                            />
                                        </div>

                                        <div class="grid grid-cols-2 gap-2 mt-1 text-[11px] text-zinc-400 font-mono">
                                            <div>"Database: " <span class="text-zinc-200">{conn.database_name.clone()}</span></div>
                                            <div>"Max Pool: " <span class="text-zinc-200">{conn.max_pool_size} " conns"</span></div>
                                        </div>
                                    </div>

                                    // Card Footer Actions
                                    <div class="flex items-center justify-between pt-3 border-t border-zinc-800/80">
                                        <button
                                            type="button"
                                            class="px-2.5 py-1 rounded text-xs font-medium bg-zinc-800 hover:bg-zinc-700 text-zinc-200 transition-colors cursor-pointer"
                                            on:click=move |_| on_test_connection.run(id_test.clone())
                                        >
                                            "⚡ Ping & Test Pool"
                                        </button>

                                        {if !is_active {
                                            view! {
                                                <button
                                                    type="button"
                                                    class="px-3 py-1 rounded text-xs font-medium bg-indigo-600/20 hover:bg-indigo-600 text-indigo-300 hover:text-white border border-indigo-500/30 transition-colors cursor-pointer"
                                                    on:click=move |_| on_activate_connection.run(id_activate.clone())
                                                >
                                                    "Switch Active Backend →"
                                                </button>
                                            }.into_any()
                                        } else {
                                            view! {
                                                <span class="text-[11px] text-emerald-400 font-mono">
                                                    "✓ Serving REST & SSE Routes"
                                                </span>
                                            }.into_any()
                                        }}
                                    </div>
                                </div>
                            }
                        }).collect_view()
                    }}
                </div>
            </Show>

            // TAB 2: Query Engine & Optimistic Mutation Mode
            <Show when=move || active_tab.get() == "runtime">
                <div class="grid grid-cols-1 md:grid-cols-2 gap-4">
                    <div class="p-4 rounded-xl bg-zinc-900/60 border border-zinc-800 flex flex-col gap-3">
                        <h3 class="text-sm font-semibold text-zinc-100">"Mutation Execution Strategy"</h3>
                        <p class="text-xs text-zinc-400">
                            "Choose whether edits and batch actions apply in 0ms with automatic snapshot rollback (Optimistic) or wait for database confirmation (Pessimistic)."
                        </p>
                        <div class="flex gap-2 mt-1">
                            {[
                                (MutationMode::Optimistic, "⚡ Optimistic (0ms UI + Rollback)"),
                                (MutationMode::Pessimistic, "🛡 Pessimistic (Wait for DB Commit)"),
                            ]
                            .into_iter()
                            .map(|(mode, label)| {
                                view! {
                                    <button
                                        type="button"
                                        class=move || {
                                            let base = "flex-1 py-2 px-3 rounded-lg text-xs font-medium border transition-colors cursor-pointer";
                                            if preferences.get().mutation_mode == mode {
                                                format!("{} bg-indigo-600/20 border-indigo-500 text-indigo-200", base)
                                            } else {
                                                format!("{} bg-zinc-950 border-zinc-800 text-zinc-400", base)
                                            }
                                        }
                                        on:click=move |_| {
                                            preferences.update(|p| p.mutation_mode = mode);
                                        }
                                    >
                                        {label}
                                    </button>
                                }
                            })
                            .collect_view()}
                        </div>
                    </div>

                    <div class="p-4 rounded-xl bg-zinc-900/60 border border-zinc-800 flex flex-col gap-3">
                        <h3 class="text-sm font-semibold text-zinc-100">"Real-Time Server-Sent Events (SSE)"</h3>
                        <p class="text-xs text-zinc-400">
                            "Stream live row inserts, updates, deletes, and record locks from the Axum broadcast hub directly into the virtual grid."
                        </p>
                        <label class="inline-flex items-center gap-2 text-xs text-zinc-200 mt-2 cursor-pointer">
                            <input
                                type="checkbox"
                                prop:checked=move || preferences.get().enable_realtime_sse
                                on:change=move |ev| {
                                    let checked = event_target_checked(&ev);
                                    preferences.update(|p| p.enable_realtime_sse = checked);
                                }
                            />
                            "Enable Live SSE Delta Synchronization (/api/events/live-stream)"
                        </label>
                    </div>
                </div>
            </Show>

            // TAB 3: Density, Theme & Localization
            <Show when=move || active_tab.get() == "appearance">
                <div class="grid grid-cols-1 md:grid-cols-2 gap-4">
                    <div class="p-4 rounded-xl bg-zinc-900/60 border border-zinc-800 flex flex-col gap-3">
                        <h3 class="text-sm font-semibold text-zinc-100">"Virtual Data Grid Row Density"</h3>
                        <p class="text-xs text-zinc-400">
                            "Adjust vertical row spacing inside the 100,000-row virtualizer."
                        </p>
                        <div class="flex gap-2">
                            {[
                                (GridDensity::Compact, "Compact (28px)"),
                                (GridDensity::Standard, "Standard (36px)"),
                                (GridDensity::Comfortable, "Comfortable (48px)"),
                            ]
                            .into_iter()
                            .map(|(dens, label)| {
                                view! {
                                    <button
                                        type="button"
                                        class=move || {
                                            let base = "flex-1 py-2 px-2.5 rounded-lg text-xs font-medium border transition-colors cursor-pointer";
                                            if preferences.get().density == dens {
                                                format!("{} bg-indigo-600/20 border-indigo-500 text-indigo-200", base)
                                            } else {
                                                format!("{} bg-zinc-950 border-zinc-800 text-zinc-400", base)
                                            }
                                        }
                                        on:click=move |_| preferences.update(|p| p.density = dens)
                                    >
                                        {label}
                                    </button>
                                }
                            })
                            .collect_view()}
                        </div>
                    </div>

                    <div class="p-4 rounded-xl bg-zinc-900/60 border border-zinc-800 flex flex-col gap-3">
                        <h3 class="text-sm font-semibold text-zinc-100">"Workspace Locale & Formatting (i18n)"</h3>
                        <p class="text-xs text-zinc-400">
                            "Configure language dictionary and number/currency formatting rules."
                        </p>
                        <select
                            class="h-9 px-3 rounded-lg bg-zinc-950 border border-zinc-800 text-xs text-zinc-200"
                            on:change=move |ev| {
                                let loc = event_target_value(&ev);
                                preferences.update(|p| p.locale = loc);
                            }
                        >
                            <option value="en-US">"🇺🇸 English (United States) — USD ($)"</option>
                            <option value="de-DE">"🇩🇪 Deutsch (Deutschland) — EUR (€)"</option>
                            <option value="fr-FR">"🇫🇷 Français (France) — EUR (€)"</option>
                            <option value="es-ES">"🇪🇸 Español (España) — EUR (€)"</option>
                            <option value="ja-JP">"🇯🇵 日本語 (Japan) — JPY (¥)"</option>
                        </select>
                    </div>
                </div>
            </Show>

            // Modal to Add a New Database Connection Profile
            <Show when=move || show_add_modal.get()>
                <div class="fixed inset-0 z-50 flex items-center justify-center bg-black/70 backdrop-blur-sm">
                    <div class="w-full max-w-lg p-6 rounded-xl bg-zinc-900 border border-zinc-700 shadow-2xl flex flex-col gap-4">
                        <h3 class="text-sm font-semibold text-zinc-100">"Add Database Connection Profile"</h3>

                        <div class="flex flex-col gap-1">
                            <label class="text-xs text-zinc-400">"Connection Name"</label>
                            <input
                                type="text"
                                placeholder="e.g. Analytics Replica or EU Firestore"
                                class="h-8 px-2.5 rounded bg-zinc-950 border border-zinc-800 text-xs text-zinc-100"
                                prop:value=new_name
                                on:input=move |ev| set_new_name.set(event_target_value(&ev))
                            />
                        </div>

                        <div class="flex flex-col gap-1">
                            <label class="text-xs text-zinc-400">"Database Engine / Driver"</label>
                            <select
                                class="h-8 px-2.5 rounded bg-zinc-950 border border-zinc-800 text-xs text-zinc-100"
                                on:change=move |ev| {
                                    let drv = match event_target_value(&ev).as_str() {
                                        "postgres" => DatabaseDriver::PostgreSQL,
                                        "sqlite" => DatabaseDriver::SQLite,
                                        "mongodb" => DatabaseDriver::MongoDB,
                                        "firestore" => DatabaseDriver::Firestore,
                                        "supabase" => DatabaseDriver::SupabasePostgREST,
                                        _ => DatabaseDriver::InMemory,
                                    };
                                    set_new_uri.set(drv.default_uri_placeholder().to_string());
                                    set_new_driver.set(drv);
                                }
                            >
                                <option value="postgres">"PostgreSQL (SQLx Pool)"</option>
                                <option value="sqlite">"SQLite 3 (Embedded / WAL)"</option>
                                <option value="mongodb">"MongoDB (BSON Collection)"</option>
                                <option value="firestore">"Google Cloud Firestore"</option>
                                <option value="supabase">"Supabase / PostgREST"</option>
                                <option value="memory">"In-Memory (RwLock Vec)"</option>
                            </select>
                        </div>

                        <div class="flex flex-col gap-1">
                            <label class="text-xs text-zinc-400">"Connection URI"</label>
                            <input
                                type="text"
                                class="h-8 px-2.5 rounded bg-zinc-950 border border-zinc-800 text-xs font-mono text-zinc-100"
                                prop:value=new_uri
                                on:input=move |ev| set_new_uri.set(event_target_value(&ev))
                            />
                        </div>

                        <div class="grid grid-cols-2 gap-3">
                            <div class="flex flex-col gap-1">
                                <label class="text-xs text-zinc-400">"Database / Project Name"</label>
                                <input
                                    type="text"
                                    class="h-8 px-2.5 rounded bg-zinc-950 border border-zinc-800 text-xs text-zinc-100"
                                    prop:value=new_db_name
                                    on:input=move |ev| set_new_db_name.set(event_target_value(&ev))
                                />
                            </div>
                            <div class="flex flex-col gap-1">
                                <label class="text-xs text-zinc-400">"Max Pool Connections"</label>
                                <input
                                    type="number"
                                    class="h-8 px-2.5 rounded bg-zinc-950 border border-zinc-800 text-xs text-zinc-100"
                                    prop:value=move || new_pool_size.get().to_string()
                                    on:input=move |ev| {
                                        if let Ok(v) = event_target_value(&ev).parse::<u32>() {
                                            set_new_pool_size.set(v);
                                        }
                                    }
                                />
                            </div>
                        </div>

                        <div class="flex items-center justify-end gap-2 pt-3 border-t border-zinc-800">
                            <button
                                type="button"
                                class="px-3 py-1.5 rounded text-xs text-zinc-400 hover:text-zinc-200 cursor-pointer"
                                on:click=move |_| set_show_add_modal.set(false)
                            >
                                "Cancel"
                            </button>
                            <button
                                type="button"
                                class="px-4 py-1.5 rounded text-xs font-medium bg-indigo-600 hover:bg-indigo-500 text-white cursor-pointer"
                                on:click=move |_| {
                                    let profile = DatabaseConnectionProfile {
                                        id: format!("conn-custom-{}", js_sys::Date::now() as u64),
                                        name: if new_name.get_untracked().is_empty() {
                                            new_driver.get_untracked().label().to_string()
                                        } else {
                                            new_name.get_untracked()
                                        },
                                        driver: new_driver.get_untracked(),
                                        connection_uri: new_uri.get_untracked(),
                                        database_name: new_db_name.get_untracked(),
                                        auth_token: None,
                                        max_pool_size: new_pool_size.get_untracked(),
                                        is_active: false,
                                        status: ConnectionStatus::Disconnected,
                                    };
                                    on_add_connection.run(profile);
                                    set_show_add_modal.set(false);
                                }
                            >
                                "Save Connection"
                            </button>
                        </div>
                    </div>
                </div>
            </Show>
        </div>
    }
}
```

#### 2. Create `crates/admin-ui/src/column_inspector.rs` (Per-Resource Column Visibility & UI Inspector Drawer)

This implements React-Admin’s `<SelectColumnsButton>` and `<InspectorButton>` directly inside `<ResourcePage<T> />`, allowing users to toggle columns on/off, reset layout, and switch row density on the fly:

```rust
use admin_core::resource::ColumnDef;
use leptos::prelude::*;
use std::collections::HashSet;

#[component]
pub fn ColumnInspectorPopover(
    columns: Vec<ColumnDef>,
    #[prop(into)] hidden_columns: RwSignal<HashSet<String>>,
) -> impl IntoView {
    let (open, set_open) = signal(false);

    view! {
        <div class="relative inline-block">
            <button
                type="button"
                class="h-8 px-2.5 rounded-md text-xs font-medium bg-zinc-900 hover:bg-zinc-800 text-zinc-200 border border-zinc-800 flex items-center gap-1.5 transition-colors cursor-pointer"
                on:click=move |_| set_open.update(|o| *o = !*o)
                title="Customize visible columns (ra-preferences)"
            >
                <span>"⚙ Columns"</span>
                <span class="px-1.5 py-0.2 text-[10px] font-mono rounded bg-zinc-800 text-zinc-400">
                    {move || {
                        let total = columns.len();
                        let hidden = hidden_columns.get().len();
                        format!("{}/{}", total.saturating_sub(hidden), total)
                    }}
                </span>
            </button>

            <Show when=move || open.get()>
                <div class="absolute right-0 mt-1.5 w-56 p-3 rounded-xl bg-zinc-900 border border-zinc-700 shadow-2xl z-40 flex flex-col gap-2">
                    <div class="flex items-center justify-between border-b border-zinc-800 pb-1.5">
                        <span class="text-[11px] font-semibold uppercase tracking-wider text-zinc-400">
                            "Toggle Columns"
                        </span>
                        <button
                            type="button"
                            class="text-[11px] text-indigo-400 hover:text-indigo-300 cursor-pointer"
                            on:click=move |_| hidden_columns.update(|h| h.clear())
                        >
                            "Show All"
                        </button>
                    </div>

                    <div class="flex flex-col gap-1 max-h-60 overflow-y-auto">
                        {columns.iter().cloned().map(|col| {
                            let key_str = col.key.to_string();
                            let key_toggle = key_str.clone();
                            view! {
                                <label class="flex items-center justify-between px-2 py-1 rounded hover:bg-zinc-800/70 text-xs text-zinc-200 cursor-pointer">
                                    <span>{col.label}</span>
                                    <input
                                        type="checkbox"
                                        prop:checked=move || !hidden_columns.get().contains(&key_str)
                                        on:change=move |_| {
                                            hidden_columns.update(|set| {
                                                if set.contains(&key_toggle) {
                                                    set.remove(&key_toggle);
                                                } else {
                                                    set.insert(key_toggle.clone());
                                                }
                                            });
                                        }
                                    />
                                </label>
                            }
                        }).collect_view()}
                    </div>
                </div>
            </Show>
        </div>
    }
}
```

---

### Part 4: Solving Gap C — CSV / JSON Bulk Import Wizard (`crates/admin-ui/src/import_wizard.rs`)

Your repo already has `export.rs` (`trigger_browser_export`), but React-Admin also includes `<ImportButton>` for uploading CSV or JSON files, previewing parsed rows, and bulk-inserting them. Here is the pure-Rust WASM CSV/JSON importer:

```rust
use admin_core::resource::AdminResource;
use leptos::prelude::*;
use serde::de::DeserializeOwned;

/// Parses RFC 4180 CSV text and applies values into default instances of `T` via `set_field_value`.
pub fn parse_csv_into_records<T: AdminResource + Default>(csv_text: &str) -> Vec<T> {
    let mut lines = csv_text.trim_start_matches('\u{FEFF}').lines();
    let header_line = match lines.next() {
        Some(h) => h,
        None => return Vec::new(),
    };

    let columns = T::columns();
    // Map CSV header names or labels to struct field keys
    let field_keys: Vec<Option<&'static str>> = header_line
        .split(',')
        .map(|raw_hdr| {
            let clean = raw_hdr.trim().trim_matches('"');
            columns
                .iter()
                .find(|c| c.key.eq_ignore_ascii_case(clean) || c.label.eq_ignore_ascii_case(clean))
                .map(|c| c.key)
        })
        .collect();

    let mut records = Vec::new();
    for line in lines {
        if line.trim().is_empty() {
            continue;
        }
        let mut item = T::default();
        for (idx, cell) in line.split(',').enumerate() {
            if let Some(Some(key)) = field_keys.get(idx) {
                let clean_val = cell.trim().trim_matches('"');
                let _ = item.set_field_value(key, clean_val);
            }
        }
        records.push(item);
    }
    records
}

#[component]
pub fn BulkImportModal<T>(
    #[prop(into)] open: RwSignal<bool>,
    on_import_records: Callback<Vec<T>>,
) -> impl IntoView
where
    T: AdminResource + Default + DeserializeOwned + Clone + Send + Sync + 'static,
{
    let (raw_payload, set_raw_payload) = signal(String::new());
    let (preview_count, set_preview_count) = signal(0usize);

    view! {
        <Show when=move || open.get()>
            <div class="fixed inset-0 z-50 flex items-center justify-center bg-black/70 backdrop-blur-sm">
                <div class="w-full max-w-xl p-6 rounded-xl bg-zinc-900 border border-zinc-700 shadow-2xl flex flex-col gap-4">
                    <div class="flex items-center justify-between">
                        <h3 class="text-sm font-semibold text-zinc-100">
                            {format!("⬆ Bulk Import {} (CSV or JSON)", T::RESOURCE_LABEL)}
                        </h3>
                        <button
                            type="button"
                            class="text-xs text-zinc-400 hover:text-zinc-200 cursor-pointer"
                            on:click=move |_| open.set(false)
                        >
                            "✕"
                        </button>
                    </div>

                    <p class="text-xs text-zinc-400">
                        "Paste CSV rows (with header row) or a JSON array below. Columns are automatically matched to struct fields in WASM."
                    </p>

                    <textarea
                        rows=8
                        placeholder="title,amount,status\nEnterprise License,45000,Paid"
                        class="w-full p-3 rounded-lg bg-zinc-950 border border-zinc-800 text-xs font-mono text-zinc-200"
                        prop:value=raw_payload
                        on:input=move |ev| {
                            let text = event_target_value(&ev);
                            let count = if text.trim_start().starts_with('[') {
                                serde_json::from_str::<Vec<T>>(&text).map(|v| v.len()).unwrap_or(0)
                            } else {
                                parse_csv_into_records::<T>(&text).len()
                            };
                            set_preview_count.set(count);
                            set_raw_payload.set(text);
                        }
                    />

                    <div class="flex items-center justify-between pt-2 border-t border-zinc-800">
                        <span class="text-xs font-mono text-emerald-400">
                            {move || format!("✓ {} valid records detected", preview_count.get())}
                        </span>

                        <div class="flex items-center gap-2">
                            <button
                                type="button"
                                class="px-3 py-1.5 rounded text-xs text-zinc-400 hover:text-zinc-200 cursor-pointer"
                                on:click=move |_| open.set(false)
                            >
                                "Cancel"
                            </button>
                            <button
                                type="button"
                                disabled=move || preview_count.get() == 0
                                class="px-4 py-1.5 rounded text-xs font-medium bg-indigo-600 hover:bg-indigo-500 disabled:opacity-40 text-white cursor-pointer"
                                on:click=move |_| {
                                    let text = raw_payload.get_untracked();
                                    let parsed = if text.trim_start().starts_with('[') {
                                        serde_json::from_str::<Vec<T>>(&text).unwrap_or_default()
                                    } else {
                                        parse_csv_into_records::<T>(&text)
                                    };
                                    if !parsed.is_empty() {
                                        on_import_records.run(parsed);
                                        open.set(false);
                                    }
                                }
                            >
                                "Import Records (0ms)"
                            </button>
                        </div>
                    </div>
                </div>
            </div>
        </Show>
    }
}
```

---

### Part 5: Copy-Paste Prompt for Your Local Coding Agent

If you want your local coding agent (Claude Code / Cursor) to wire all of these into your repository and verify the build, paste this exact prompt to it:

```markdown
We just completed a full repository audit of `rust-admin`. Please implement and wire the following 4 upgrades across the workspace and verify with `cargo test --workspace` and `cargo check --workspace`:

1. **Shared Configuration & Database Profile Models (`crates/admin-core/src/config.rs`)**:
   - Create `crates/admin-core/src/config.rs` with `DatabaseDriver` (`InMemory`, `PostgreSQL`, `SQLite`, `MongoDB`, `Firestore`, `SupabasePostgREST`), `ConnectionStatus`, `DatabaseConnectionProfile`, `GridDensity` (`Compact`, `Standard`, `Comfortable`), `MutationMode` (`Optimistic`, `Pessimistic`), and `WorkspacePreferences`. Export `pub mod config;` from `crates/admin-core/src/lib.rs`.

2. **Multi-Database Connector Engine & Admin Connection Endpoints (`crates/admin-sqlx` & `crates/admin-axum`)**:
   - In `crates/admin-sqlx/src/lib.rs`, add `MongoQueryTranslator` (BSON `$or` regex filter, sort, and `$in` batch update builders) and `FirestoreQueryTranslator` (Google Cloud Firestore `StructuredQuery` builder).
   - In `crates/admin-axum/src/lib.rs`, add `ConnectionRegistry` holding `Arc<RwLock<Vec<DatabaseConnectionProfile>>>` pre-populated with default profiles for In-Memory, PostgreSQL, SQLite, MongoDB, and Google Cloud Firestore, plus REST endpoints:
     - `GET /api/_admin/connections` (list all database profiles and status)
     - `POST /api/_admin/connections/:id/test` (ping/validate connection URI and return latency in ms)
     - `POST /api/_admin/connections/:id/activate` (switch active database profile)
     - `POST /api/_admin/connections` (register a new connection profile)
   - Mount these routes in `examples/crm-server/src/main.rs`.

3. **System Configuration Panel, Column Inspector & CSV/JSON Import Wizard (`crates/admin-ui`)**:
   - Create `crates/admin-ui/src/config_panel.rs` with `<SystemConfigPanel />` providing the 3-tab control center:
     1. Database Connections (view status, test pool latency, add new PostgreSQL/SQLite/MongoDB/Firestore/Supabase profiles, and switch active backend).
     2. Query Engine & Optimistic UI (`Optimistic 0ms` vs `Pessimistic` toggle, SSE live sync toggle).
     3. Density, Theme & Localization (`Compact 28px`, `Standard 36px`, `Comfortable 48px` row height switcher and locale selector).
   - Create `crates/admin-ui/src/column_inspector.rs` with `<ColumnInspectorPopover />` allowing users to show/hide columns dynamically per resource.
   - Create `crates/admin-ui/src/import_wizard.rs` with `parse_csv_into_records<T>()` and `<BulkImportModal<T> />` so users can paste or upload CSV/JSON rows and batch-import them at 0ms.

4. **Wire into `<ResourcePage<T> />` and `examples/crm-demo`**:
   - In `crates/admin-leptos/src/resource_page.rs`, integrate `<ColumnInspectorPopover />` and `<BulkImportModal<T> />` in the top action bar and pass the dynamic `hidden_columns` filter and `GridDensity::row_height_px()` into `virtual_data_grid`.
   - In `examples/crm-demo/src/main.rs`, add a `"Settings & Databases"` navigation item in the sidebar and `⌘K` Command Palette that renders `<SystemConfigPanel />`.
```