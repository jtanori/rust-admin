//! Connection profiles and real connection probes.

use crate::sql::probe_sql;
use admin_core::config::{ConnectionStatus, DatabaseConnectionProfile, DatabaseDriver};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::RwLock;

#[derive(Clone)]
pub struct ConnectionRegistry {
    profiles: Arc<RwLock<Vec<DatabaseConnectionProfile>>>,
    next_id: Arc<AtomicU64>,
}

impl Default for ConnectionRegistry {
    fn default() -> Self {
        Self::new_with_defaults()
    }
}

fn default_profiles() -> Vec<DatabaseConnectionProfile> {
    let mut profiles = vec![
        DatabaseConnectionProfile::new(
            "conn-memory",
            "Primary in-memory store",
            DatabaseDriver::InMemory,
            "memory://crm-shared?seed=160000",
        )
        .with_database("crm_memory")
        .with_pool_size(64),
        DatabaseConnectionProfile::new(
            "conn-sqlite",
            "SQLite local file (persistent)",
            DatabaseDriver::SQLite,
            "sqlite://./data/rust-admin-demo.db",
        )
        .with_database("main")
        .with_pool_size(8),
        DatabaseConnectionProfile::new(
            "conn-postgres",
            "PostgreSQL (docker)",
            DatabaseDriver::PostgreSQL,
            "postgres://postgres:postgres@localhost:5435/rust_admin",
        )
        .with_database("rust_admin")
        .with_pool_size(16),
        DatabaseConnectionProfile::new(
            "conn-mongodb",
            "MongoDB (adapter not implemented)",
            DatabaseDriver::MongoDB,
            "mongodb://localhost:27017/rust_admin",
        )
        .with_database("rust_admin"),
        DatabaseConnectionProfile::new(
            "conn-firestore",
            "Google Cloud Firestore (adapter not implemented)",
            DatabaseDriver::Firestore,
            "firestore://projects/example/databases/(default)",
        )
        .with_database("(default)"),
        DatabaseConnectionProfile::new(
            "conn-supabase",
            "Supabase / PostgREST (adapter not implemented)",
            DatabaseDriver::SupabasePostgREST,
            "https://example.supabase.co/rest/v1",
        )
        .with_database("public"),
    ];
    // The router boots on the in-memory backend, so that profile is genuinely
    // the active one from the first request. No latency is invented: `status`
    // stays Disconnected until a real probe runs.
    if let Some(first) = profiles.first_mut() {
        first.is_active = true;
    }
    profiles
}

impl ConnectionRegistry {
    pub fn new_with_defaults() -> Self {
        Self {
            profiles: Arc::new(RwLock::new(default_profiles())),
            next_id: Arc::new(AtomicU64::new(1)),
        }
    }

    pub async fn list(&self) -> Vec<DatabaseConnectionProfile> {
        self.profiles.read().await.clone()
    }

    /// Listing safe to send to browsers: tokens removed and passwords masked.
    pub async fn list_redacted(&self) -> Vec<DatabaseConnectionProfile> {
        self.profiles
            .read()
            .await
            .iter()
            .map(DatabaseConnectionProfile::redacted)
            .collect()
    }

    pub async fn get(&self, id: &str) -> Option<DatabaseConnectionProfile> {
        self.profiles
            .read()
            .await
            .iter()
            .find(|profile| profile.id == id)
            .cloned()
    }

    pub async fn active(&self) -> Option<DatabaseConnectionProfile> {
        self.profiles
            .read()
            .await
            .iter()
            .find(|profile| profile.is_active)
            .cloned()
    }

    /// Validates and registers a new connection profile (inactive by default).
    pub async fn add(
        &self,
        mut profile: DatabaseConnectionProfile,
    ) -> Result<DatabaseConnectionProfile, String> {
        if profile.name.trim().is_empty() {
            return Err("connection name is required".to_string());
        }
        if !profile.driver.uri_scheme_matches(&profile.connection_uri) {
            return Err(format!(
                "URI '{}' is not valid for {}",
                profile.connection_uri,
                profile.driver.label()
            ));
        }

        let mut profiles = self.profiles.write().await;
        if profile.id.trim().is_empty() {
            profile.id = format!(
                "conn-custom-{}",
                self.next_id.fetch_add(1, Ordering::SeqCst)
            );
        }
        if profiles.iter().any(|existing| existing.id == profile.id) {
            return Err(format!("connection id '{}' already exists", profile.id));
        }
        profile.is_active = false;
        profile.status = ConnectionStatus::Disconnected;
        profiles.push(profile.clone());
        Ok(profile)
    }

    /// Real probe: opens a connection and executes `SELECT 1`, measuring the
    /// round-trip latency. Drivers without a storage adapter report an error
    /// instead of a fake success.
    pub async fn test_profile(&self, id: &str) -> Result<DatabaseConnectionProfile, String> {
        let profile = self
            .get(id)
            .await
            .ok_or_else(|| format!("connection profile '{id}' not found"))?;

        let started = Instant::now();
        let outcome = match profile.driver {
            DatabaseDriver::InMemory => Ok((started.elapsed().as_millis() as u64, 0)),
            driver => probe_sql(driver, &profile.connection_uri, profile.max_pool_size).await,
        };

        let status = match outcome {
            Ok((latency_ms, record_count)) => ConnectionStatus::Connected {
                latency_ms,
                record_count,
            },
            Err(message) => ConnectionStatus::Error(message.clone()),
        };

        let mut profiles = self.profiles.write().await;
        let entry = profiles
            .iter_mut()
            .find(|candidate| candidate.id == id)
            .ok_or_else(|| format!("connection profile '{id}' not found"))?;
        entry.status = status.clone();

        match status {
            ConnectionStatus::Error(message) => Err(message),
            _ => Ok(entry.clone()),
        }
    }

    /// Marks a profile as the active one. This only flips flags; the router is
    /// responsible for actually swapping its live storage backends.
    pub async fn set_active(&self, id: &str) -> Result<Vec<DatabaseConnectionProfile>, String> {
        let mut profiles = self.profiles.write().await;
        if !profiles.iter().any(|profile| profile.id == id) {
            return Err(format!("connection profile '{id}' not found"));
        }
        for profile in profiles.iter_mut() {
            profile.is_active = profile.id == id;
        }
        Ok(profiles.clone())
    }

    pub async fn set_status(&self, id: &str, status: ConnectionStatus) {
        let mut profiles = self.profiles.write().await;
        if let Some(profile) = profiles.iter_mut().find(|profile| profile.id == id) {
            profile.status = status;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn starts_with_one_active_in_memory_profile() {
        let registry = ConnectionRegistry::new_with_defaults();
        let profiles = registry.list().await;
        let active: Vec<_> = profiles.iter().filter(|p| p.is_active).collect();
        assert_eq!(active.len(), 1);
        assert_eq!(active[0].driver, DatabaseDriver::InMemory);
        assert_eq!(registry.active().await.unwrap().id, "conn-memory");
    }

    #[tokio::test]
    async fn redacted_listing_hides_secrets() {
        let registry = ConnectionRegistry::new_with_defaults();
        let profile = DatabaseConnectionProfile::new(
            "conn-secret",
            "Secret",
            DatabaseDriver::PostgreSQL,
            "postgres://user:topsecret@db.internal:5432/app",
        )
        .with_token(Some("token-123".into()));
        registry.add(profile).await.unwrap();

        let full = registry.get("conn-secret").await.unwrap();
        assert!(full.connection_uri.contains("topsecret"));

        let redacted = registry.list_redacted().await;
        let safe = redacted.iter().find(|p| p.id == "conn-secret").unwrap();
        assert!(!safe.connection_uri.contains("topsecret"));
        assert!(!safe.connection_uri.contains("user:"));
        assert!(safe.auth_token.is_none());
    }

    #[tokio::test]
    async fn add_validates_scheme_and_uniqueness() {
        let registry = ConnectionRegistry::new_with_defaults();

        let bad = DatabaseConnectionProfile::new(
            "conn-bad",
            "Bad",
            DatabaseDriver::PostgreSQL,
            "mysql://localhost/x",
        );
        assert!(registry.add(bad).await.is_err());

        let duplicate = DatabaseConnectionProfile::new(
            "conn-sqlite",
            "Dup",
            DatabaseDriver::SQLite,
            "sqlite://./x.db",
        );
        assert!(registry.add(duplicate).await.is_err());

        let good = DatabaseConnectionProfile::new(
            "conn-custom",
            "Custom",
            DatabaseDriver::SQLite,
            "sqlite://./custom.db",
        );
        let saved = registry.add(good).await.unwrap();
        assert!(!saved.is_active);
        assert_eq!(saved.status, ConnectionStatus::Disconnected);
    }

    #[tokio::test]
    async fn testing_unimplemented_drivers_reports_an_error_not_a_fake_success() {
        let registry = ConnectionRegistry::new_with_defaults();

        let error = registry.test_profile("conn-mongodb").await.unwrap_err();
        assert!(error.contains("no storage adapter"));
        let stored = registry.get("conn-mongodb").await.unwrap();
        assert!(matches!(stored.status, ConnectionStatus::Error(_)));

        let error = registry.test_profile("conn-firestore").await.unwrap_err();
        assert!(error.contains("no storage adapter"));
    }

    #[tokio::test]
    async fn testing_a_new_sqlite_file_is_a_real_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let registry = ConnectionRegistry::new_with_defaults();
        let uri = format!("sqlite://{}/probe.db", dir.path().display());

        registry
            .add(DatabaseConnectionProfile::new(
                "conn-test",
                "Test",
                DatabaseDriver::SQLite,
                uri,
            ))
            .await
            .unwrap();

        let tested = registry.test_profile("conn-test").await.unwrap();
        assert!(matches!(tested.status, ConnectionStatus::Connected { .. }));
        assert!(dir.path().join("probe.db").exists());
    }

    #[tokio::test]
    async fn set_active_moves_the_flag() {
        let registry = ConnectionRegistry::new_with_defaults();
        let profiles = registry.set_active("conn-sqlite").await.unwrap();
        assert_eq!(
            profiles
                .iter()
                .filter(|p| p.is_active)
                .map(|p| p.id.as_str())
                .collect::<Vec<_>>(),
            vec!["conn-sqlite"]
        );
        assert!(registry.set_active("missing").await.is_err());
    }
}
