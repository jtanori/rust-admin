//! Shared configuration contracts: database drivers, connection profiles,
//! grid density, mutation mode and workspace preferences.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

use crate::theme::{Accent, SurfacePreset, Theme, ThemeMode};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DatabaseDriver {
    InMemory,
    PostgreSQL,
    SQLite,
    MongoDB,
    Firestore,
    SupabasePostgREST,
}

impl DatabaseDriver {
    pub const ALL: [DatabaseDriver; 6] = [
        DatabaseDriver::InMemory,
        DatabaseDriver::PostgreSQL,
        DatabaseDriver::SQLite,
        DatabaseDriver::MongoDB,
        DatabaseDriver::Firestore,
        DatabaseDriver::SupabasePostgREST,
    ];

    pub fn label(&self) -> &'static str {
        match self {
            Self::InMemory => "In-Memory (RwLock Vec)",
            Self::PostgreSQL => "PostgreSQL (SQLx Pool)",
            Self::SQLite => "SQLite 3 (Embedded)",
            Self::MongoDB => "MongoDB (BSON Collection)",
            Self::Firestore => "Google Cloud Firestore",
            Self::SupabasePostgREST => "Supabase / PostgREST",
        }
    }

    pub fn default_uri_placeholder(&self) -> &'static str {
        match self {
            Self::InMemory => "memory://local-seed",
            Self::PostgreSQL => "postgres://admin:secret@localhost:5432/crm_prod",
            Self::SQLite => "sqlite://./data/rust_admin.db",
            Self::MongoDB => "mongodb://localhost:27017/crm_prod",
            Self::Firestore => "firestore://projects/my-gcp-project/databases/(default)",
            Self::SupabasePostgREST => "https://xyzcompany.supabase.co/rest/v1",
        }
    }

    /// Short key used by the settings UI and the connection API.
    pub fn key(&self) -> &'static str {
        match self {
            Self::InMemory => "memory",
            Self::PostgreSQL => "postgres",
            Self::SQLite => "sqlite",
            Self::MongoDB => "mongodb",
            Self::Firestore => "firestore",
            Self::SupabasePostgREST => "supabase",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        match key.trim().to_ascii_lowercase().as_str() {
            "memory" | "inmemory" | "in-memory" => Some(Self::InMemory),
            "postgres" | "postgresql" => Some(Self::PostgreSQL),
            "sqlite" => Some(Self::SQLite),
            "mongodb" | "mongo" => Some(Self::MongoDB),
            "firestore" => Some(Self::Firestore),
            "supabase" | "supabasepostgrest" | "postgrest" => Some(Self::SupabasePostgREST),
            _ => None,
        }
    }

    /// Checks only that the URI has the right shape for the driver. This is a
    /// *validation*, not a connection test — use `ConnectionRegistry::test_profile`
    /// for a real round trip.
    pub fn uri_scheme_matches(&self, uri: &str) -> bool {
        let uri = uri.trim();
        match self {
            Self::InMemory => uri.starts_with("memory://"),
            Self::PostgreSQL => uri.starts_with("postgres://") || uri.starts_with("postgresql://"),
            Self::SQLite => uri.starts_with("sqlite:"),
            Self::MongoDB => uri.starts_with("mongodb://") || uri.starts_with("mongodb+srv://"),
            Self::Firestore => uri.starts_with("firestore://"),
            Self::SupabasePostgREST => uri.starts_with("http://") || uri.starts_with("https://"),
        }
    }

    /// Drivers with an implemented storage adapter in `admin-db`.
    pub fn has_storage_adapter(&self) -> bool {
        matches!(self, Self::InMemory | Self::SQLite | Self::PostgreSQL)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConnectionStatus {
    Connected { latency_ms: u64, record_count: u64 },
    Disconnected,
    Error(String),
}

impl ConnectionStatus {
    pub fn is_connected(&self) -> bool {
        matches!(self, ConnectionStatus::Connected { .. })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DatabaseConnectionProfile {
    pub id: String,
    pub name: String,
    pub driver: DatabaseDriver,
    /// Connection URI or endpoint.
    pub connection_uri: String,
    /// Optional database / project name.
    pub database_name: String,
    /// Optional API key / bearer token (never returned to browsers by the server).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_token: Option<String>,
    pub max_pool_size: u32,
    pub is_active: bool,
    pub status: ConnectionStatus,
}

impl DatabaseConnectionProfile {
    pub fn new(
        id: impl Into<String>,
        name: impl Into<String>,
        driver: DatabaseDriver,
        connection_uri: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            driver,
            connection_uri: connection_uri.into(),
            database_name: String::new(),
            auth_token: None,
            max_pool_size: 16,
            is_active: false,
            status: ConnectionStatus::Disconnected,
        }
    }

    pub fn with_database(mut self, database_name: impl Into<String>) -> Self {
        self.database_name = database_name.into();
        self
    }

    pub fn with_pool_size(mut self, max_pool_size: u32) -> Self {
        self.max_pool_size = max_pool_size.max(1);
        self
    }

    pub fn with_token(mut self, token: Option<String>) -> Self {
        self.auth_token = token;
        self
    }

    /// Copy safe for browsers: strips credentials and tokens.
    pub fn redacted(&self) -> Self {
        let mut clone = self.clone();
        clone.auth_token = None;
        clone.connection_uri = redact_uri(&self.connection_uri);
        clone
    }
}

/// Removes `user:password@` from a URI.
pub fn redact_uri(uri: &str) -> String {
    let Some(scheme_end) = uri.find("://") else {
        return uri.to_string();
    };
    let after = &uri[scheme_end + 3..];
    let authority_end = after.find(['/', '?']).unwrap_or(after.len());
    let authority = &after[..authority_end];
    match authority.rsplit_once('@') {
        Some((_, host)) => format!(
            "{}://***@{}{}",
            &uri[..scheme_end],
            host,
            &after[authority_end..]
        ),
        None => uri.to_string(),
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum GridDensity {
    Compact,
    #[default]
    Standard,
    Comfortable,
}

impl GridDensity {
    pub const ALL: [GridDensity; 3] = [
        GridDensity::Compact,
        GridDensity::Standard,
        GridDensity::Comfortable,
    ];

    /// Pixel height used by the virtual grid for this density. The grid renders
    /// its live value, so these are the single source of truth.
    pub fn row_height_px(&self) -> f64 {
        match self {
            Self::Compact => 34.0,
            Self::Standard => 48.0,
            Self::Comfortable => 64.0,
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Compact => "Compact",
            Self::Standard => "Standard",
            Self::Comfortable => "Comfortable",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum MutationMode {
    /// 0ms local cache mutation with automatic rollback on failure.
    #[default]
    Optimistic,
    /// Wait for the server before updating the UI.
    Pessimistic,
}

impl MutationMode {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Optimistic => "Optimistic (0ms UI + rollback)",
            Self::Pessimistic => "Pessimistic (wait for commit)",
        }
    }
}

/// Per-resource column presentation for the data grid: display order,
/// keys pinned to the left edge, and explicit pixel widths. Persisted
/// through [`WorkspacePreferences`]; the grid reads it as one signal.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ColumnLayout {
    /// Full display order (all column keys, materialized on first edit).
    /// Keys missing from the grid's columns are ignored.
    #[serde(default)]
    pub order: Vec<String>,
    /// Keys frozen to the left edge, in pin order. Kept as a prefix of
    /// `order` when pins are added.
    #[serde(default)]
    pub pinned: Vec<String>,
    /// Explicit widths in px; columns without an entry stay auto-sized.
    #[serde(default)]
    pub widths: HashMap<String, u32>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourceUiConfig {
    pub resource_name: String,
    pub hidden_columns: Vec<String>,
    pub column_order: Vec<String>,
    /// `"grid" | "kanban" | "tree" | "calendar"`
    pub default_view: String,
    /// Explicit column widths (px) for the data grid.
    #[serde(default)]
    pub column_widths: HashMap<String, u32>,
    /// Column keys pinned to the left edge of the data grid.
    #[serde(default)]
    pub pinned_columns: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkspacePreferences {
    pub dark_mode: bool,
    pub accent_color: String,
    pub density: GridDensity,
    pub mutation_mode: MutationMode,
    pub enable_realtime_sse: bool,
    pub enable_sound_effects: bool,
    pub locale: String,
    pub resource_configs: HashMap<String, ResourceUiConfig>,
    /// `light` / `dark` / `system`; empty for preferences stored before the
    /// configurator existed, in which case [`WorkspacePreferences::theme_mode`]
    /// falls back to `dark_mode`.
    pub theme_mode: String,
    pub theme_radius_px: u8,
    pub theme_font_scale_pct: u8,
    /// `shadcn` (permanent default) / `material`; empty falls back to shadcn.
    pub theme_preset: String,
}

impl Default for WorkspacePreferences {
    fn default() -> Self {
        Self {
            dark_mode: false,
            accent_color: "indigo".to_string(),
            density: GridDensity::Standard,
            mutation_mode: MutationMode::Optimistic,
            enable_realtime_sse: true,
            enable_sound_effects: false,
            locale: "en-US".to_string(),
            resource_configs: HashMap::new(),
            theme_mode: String::new(),
            theme_radius_px: 8,
            theme_font_scale_pct: 100,
            theme_preset: String::new(),
        }
    }
}

impl WorkspacePreferences {
    pub const ACCENTS: [&'static str; 5] = ["indigo", "emerald", "violet", "amber", "rose"];
    pub const LOCALES: [&'static str; 5] = ["en-US", "de-DE", "fr-FR", "es-ES", "ja-JP"];
    pub const PRESETS: [&'static str; 2] = ["shadcn", "material"];

    /// The resolved color mode. Preferences stored before the configurator
    /// have an empty `theme_mode`; they follow the legacy `dark_mode` flag so
    /// a reload keeps the theme the user chose.
    pub fn theme_mode(&self) -> ThemeMode {
        if let Some(mode) = ThemeMode::from_id(&self.theme_mode) {
            return mode;
        }
        if self.theme_mode.is_empty() {
            return if self.dark_mode {
                ThemeMode::Dark
            } else {
                ThemeMode::Light
            };
        }
        ThemeMode::default()
    }

    /// The full theme (accent, radius, font scale, surface preset) described
    /// by these preferences, sanitised, with unknown ids falling back to the
    /// defaults instead of breaking the page.
    pub fn theme(&self) -> Theme {
        Theme {
            accent: Accent::from_id(&self.accent_color).unwrap_or_default(),
            radius_px: self.theme_radius_px,
            font_scale_pct: self.theme_font_scale_pct,
            preset: SurfacePreset::from_id(&self.theme_preset).unwrap_or_default(),
        }
        .sanitised()
    }

    pub fn resource_config(&self, resource: &str) -> Option<&ResourceUiConfig> {
        self.resource_configs.get(resource)
    }

    pub fn hidden_columns_for(&self, resource: &str) -> Vec<String> {
        self.resource_configs
            .get(resource)
            .map(|config| config.hidden_columns.clone())
            .unwrap_or_default()
    }

    pub fn row_height_px(&self) -> f64 {
        self.density.row_height_px()
    }

    /// The persisted column layout (order, pins, widths) for a resource.
    pub fn column_layout_for(&self, resource: &str) -> ColumnLayout {
        self.resource_configs
            .get(resource)
            .map(|config| ColumnLayout {
                order: config.column_order.clone(),
                pinned: config.pinned_columns.clone(),
                widths: config.column_widths.clone(),
            })
            .unwrap_or_default()
    }

    /// Persists a column layout, leaving the resource's other UI state alone.
    pub fn set_column_layout(&mut self, resource: &str, layout: ColumnLayout) {
        let config = self
            .resource_configs
            .entry(resource.to_string())
            .or_insert_with(|| ResourceUiConfig {
                resource_name: resource.to_string(),
                default_view: "grid".to_string(),
                ..Default::default()
            });
        config.column_order = layout.order;
        config.pinned_columns = layout.pinned;
        config.column_widths = layout.widths;
    }

    pub fn set_hidden_columns(&mut self, resource: &str, columns: Vec<String>) {
        self.resource_configs
            .entry(resource.to_string())
            .or_insert_with(|| ResourceUiConfig {
                resource_name: resource.to_string(),
                default_view: "grid".to_string(),
                ..Default::default()
            })
            .hidden_columns = columns;
    }

    /// The view the resource last used (`"grid"`, `"kanban"`, `"tree"`, `"calendar"`).
    pub fn view_for(&self, resource: &str) -> &str {
        self.resource_configs
            .get(resource)
            .map(|config| config.default_view.as_str())
            .unwrap_or("grid")
    }

    /// Alias with a clearer name for the UI call site.
    pub fn set_view(&mut self, resource: &str, view: &str) {
        self.set_default_view(resource, view);
    }

    pub fn set_default_view(&mut self, resource: &str, view: &str) {
        self.resource_configs
            .entry(resource.to_string())
            .or_insert_with(|| ResourceUiConfig {
                resource_name: resource.to_string(),
                ..Default::default()
            })
            .default_view = view.to_string();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn driver_schemas_round_trip_through_keys() {
        for driver in DatabaseDriver::ALL {
            assert_eq!(DatabaseDriver::from_key(driver.key()), Some(driver));
            assert!(driver.uri_scheme_matches(driver.default_uri_placeholder()));
        }
        assert!(DatabaseDriver::PostgreSQL.uri_scheme_matches("postgresql://host/db"));
        assert!(!DatabaseDriver::PostgreSQL.uri_scheme_matches("mysql://host/db"));
        assert!(!DatabaseDriver::MongoDB.has_storage_adapter());
        assert!(DatabaseDriver::SQLite.has_storage_adapter());
    }

    #[test]
    fn redacts_credentials_from_uris() {
        assert_eq!(
            redact_uri("postgres://admin:secret@localhost:5432/crm_prod"),
            "postgres://***@localhost:5432/crm_prod"
        );
        assert_eq!(
            redact_uri("sqlite://./data/app.db"),
            "sqlite://./data/app.db"
        );
        assert_eq!(redact_uri("memory://seed"), "memory://seed");
    }

    #[test]
    fn redacted_profile_strips_token_and_password() {
        let profile = DatabaseConnectionProfile::new(
            "c1",
            "Prod",
            DatabaseDriver::PostgreSQL,
            "postgres://u:p@db.example.com:5432/app",
        )
        .with_token(Some("secret".into()))
        .with_database("app");

        let safe = profile.redacted();
        assert!(safe.auth_token.is_none());
        assert!(!safe.connection_uri.contains("u:p"));
        assert_eq!(safe.database_name, "app");
    }

    #[test]
    fn density_maps_to_row_heights() {
        assert_eq!(GridDensity::Compact.row_height_px(), 34.0);
        assert_eq!(GridDensity::Standard.row_height_px(), 48.0);
        assert_eq!(GridDensity::Comfortable.row_height_px(), 64.0);
    }

    #[test]
    fn preferences_track_per_resource_config() {
        let mut prefs = WorkspacePreferences::default();
        prefs.set_hidden_columns("customers", vec!["email".into()]);
        prefs.set_default_view("customers", "kanban");

        assert_eq!(prefs.hidden_columns_for("customers"), vec!["email"]);
        assert_eq!(
            prefs.resource_config("customers").unwrap().default_view,
            "kanban"
        );
        assert!(prefs.hidden_columns_for("orders").is_empty());

        let json = serde_json::to_string(&prefs).unwrap();
        let back: WorkspacePreferences = serde_json::from_str(&json).unwrap();
        assert_eq!(back, prefs);
    }

    #[test]
    fn preferences_round_trip_column_layout() {
        let mut prefs = WorkspacePreferences::default();
        let layout = ColumnLayout {
            order: vec!["name".into(), "id".into(), "status".into()],
            pinned: vec!["name".into()],
            widths: HashMap::from([("name".to_string(), 220)]),
        };
        prefs.set_column_layout("orders", layout.clone());

        assert_eq!(prefs.column_layout_for("orders"), layout);
        assert_eq!(
            prefs.column_layout_for("customers"),
            ColumnLayout::default(),
            "resources without a layout stay default"
        );

        let json = serde_json::to_string(&prefs).unwrap();
        let back: WorkspacePreferences = serde_json::from_str(&json).unwrap();
        assert_eq!(back.column_layout_for("orders"), layout);
    }

    #[test]
    fn legacy_preferences_without_theme_fields_deserialise_with_defaults() {
        // Stored preferences from before the theme configurator only carry
        // the original fields; the theme fields must default instead of
        // failing the whole load (a failed load would reset every setting).
        let legacy = r#"{
            "dark_mode": true,
            "accent_color": "rose",
            "density": "Compact",
            "mutation_mode": "Pessimistic",
            "enable_realtime_sse": false,
            "enable_sound_effects": true,
            "locale": "de-DE",
            "resource_configs": {}
        }"#;
        let prefs: WorkspacePreferences = serde_json::from_str(legacy).unwrap();
        assert_eq!(prefs.accent_color, "rose");
        assert_eq!(prefs.theme_radius_px, 8);
        assert_eq!(prefs.theme_font_scale_pct, 100);
        assert_eq!(prefs.theme_preset, "");
        // An empty mode follows the legacy flag.
        assert_eq!(prefs.theme_mode(), ThemeMode::Dark);

        let light: WorkspacePreferences =
            serde_json::from_str(&legacy.replace("\"dark_mode\": true", "\"dark_mode\": false"))
                .unwrap();
        assert_eq!(light.theme_mode(), ThemeMode::Light);
    }

    #[test]
    fn preferences_build_a_sanitised_theme_with_preset_fallbacks() {
        let prefs = WorkspacePreferences {
            accent_color: "violet".to_string(),
            theme_radius_px: 40,
            theme_font_scale_pct: 90,
            theme_preset: "material".to_string(),
            theme_mode: "system".to_string(),
            ..WorkspacePreferences::default()
        };
        let theme = prefs.theme();
        assert_eq!(theme.accent, Accent::Violet);
        assert_eq!(theme.radius_px, Theme::MAX_RADIUS);
        assert_eq!(theme.font_scale_pct, 90);
        assert_eq!(theme.preset, SurfacePreset::Material);
        assert_eq!(prefs.theme_mode(), ThemeMode::System);

        let unknown = WorkspacePreferences {
            accent_color: "chartreuse".to_string(),
            theme_preset: "neumorphism".to_string(),
            theme_mode: "sepia".to_string(),
            ..WorkspacePreferences::default()
        };
        assert_eq!(unknown.theme().accent, Accent::Indigo);
        assert_eq!(unknown.theme().preset, SurfacePreset::Shadcn);
        // An unparseable stored mode falls back to the default (System).
        assert_eq!(unknown.theme_mode(), ThemeMode::System);
    }

    #[test]
    fn resource_ui_config_without_column_layout_fields_deserializes() {
        // Stored preferences from before multi-column controls only carry
        // the original fields; the new ones must default instead of
        // failing the whole load.
        let legacy = r#"{
            "resource_name": "orders",
            "hidden_columns": ["internal_note"],
            "column_order": [],
            "default_view": "grid"
        }"#;
        let config: ResourceUiConfig = serde_json::from_str(legacy).unwrap();
        assert_eq!(config.hidden_columns, vec!["internal_note"]);
        assert!(config.column_widths.is_empty());
        assert!(config.pinned_columns.is_empty());
    }

    #[test]
    fn preferences_round_trip_calendar_view() {
        let mut prefs = WorkspacePreferences::default();
        assert_eq!(prefs.view_for("orders"), "grid");
        prefs.set_view("orders", "calendar");
        assert_eq!(prefs.view_for("orders"), "calendar");

        let json = serde_json::to_string(&prefs).unwrap();
        let back: WorkspacePreferences = serde_json::from_str(&json).unwrap();
        assert_eq!(back.view_for("orders"), "calendar");
    }
}
