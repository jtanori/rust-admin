//! First-run user store and authentication.
//!
//! Users live in process memory in this build: the demo server seeds no one and
//! the bootstrap endpoint creates the first administrator. Persisting users to
//! the SQL backends is tracked in `audit/MISSING_FEATURES.md` — the store is a
//! trait-free concrete type today, but every mutation goes through one place so
//! a SQL implementation can replace it without touching the HTTP layer.

use crate::password::{hash_password, verify_password, PasswordError};
use admin_core::Role;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::RwLock;
use std::time::{SystemTime, UNIX_EPOCH};

pub const MAX_AUDIT_EVENTS: usize = 500;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserRecord {
    pub id: String,
    pub email: String,
    pub name: String,
    pub role: Role,
    #[serde(skip_serializing)]
    pub password_hash: String,
    pub disabled: bool,
    pub created_at: u64,
}

/// Browser-safe projection: no hash, no internal counters.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserView {
    pub id: String,
    pub email: String,
    pub name: String,
    pub role: Role,
    pub disabled: bool,
    pub created_at: u64,
}

impl From<&UserRecord> for UserView {
    fn from(record: &UserRecord) -> Self {
        Self {
            id: record.id.clone(),
            email: record.email.clone(),
            name: record.name.clone(),
            role: record.role,
            disabled: record.disabled,
            created_at: record.created_at,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthEvent {
    pub at: u64,
    /// `bootstrap`, `login_success`, `login_failure`, `logout`, `role_change`.
    pub kind: String,
    pub email: String,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UserStoreError {
    InvalidEmail,
    EmptyName,
    DuplicateEmail,
    AlreadyBootstrapped,
    NotFound,
    Disabled,
    Password(PasswordError),
}

impl std::fmt::Display for UserStoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidEmail => write!(f, "a valid email address is required"),
            Self::EmptyName => write!(f, "a display name is required"),
            Self::DuplicateEmail => write!(f, "that email address is already registered"),
            Self::AlreadyBootstrapped => {
                write!(f, "the workspace already has an administrator")
            }
            Self::NotFound => write!(f, "user not found"),
            Self::Disabled => write!(f, "this account is disabled"),
            Self::Password(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for UserStoreError {}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

pub fn normalize_email(email: &str) -> String {
    email.trim().to_ascii_lowercase()
}

pub fn email_is_valid(email: &str) -> bool {
    let email = email.trim();
    let Some((local, domain)) = email.split_once('@') else {
        return false;
    };
    !local.is_empty()
        && !domain.is_empty()
        && domain.contains('.')
        && !email.contains(char::is_whitespace)
        && email.len() <= 254
}

/// In-process user store. All operations are synchronous and short.
#[derive(Debug, Default)]
pub struct UserStore {
    users: RwLock<Vec<UserRecord>>,
    events: RwLock<Vec<AuthEvent>>,
    next_id: AtomicU64,
}

impl UserStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn count(&self) -> usize {
        self.users.read().map(|users| users.len()).unwrap_or(0)
    }

    pub fn bootstrap_needed(&self) -> bool {
        self.count() == 0
    }

    pub fn list(&self) -> Vec<UserView> {
        self.users
            .read()
            .map(|users| users.iter().map(UserView::from).collect())
            .unwrap_or_default()
    }

    pub fn find_by_email(&self, email: &str) -> Option<UserRecord> {
        let email = normalize_email(email);
        self.users
            .read()
            .ok()?
            .iter()
            .find(|user| user.email == email)
            .cloned()
    }

    pub fn find_by_id(&self, id: &str) -> Option<UserRecord> {
        self.users
            .read()
            .ok()?
            .iter()
            .find(|user| user.id == id)
            .cloned()
    }

    pub fn recent_events(&self, limit: usize) -> Vec<AuthEvent> {
        let mut events = self
            .events
            .read()
            .map(|events| events.clone())
            .unwrap_or_default();
        events.reverse();
        events.truncate(limit);
        events
    }

    /// Creates the first administrator. Fails once any user exists, so a
    /// second caller cannot take over a bootstrapped workspace.
    pub fn create_first_admin(
        &self,
        email: &str,
        name: &str,
        password: &str,
    ) -> Result<UserRecord, UserStoreError> {
        if !self.bootstrap_needed() {
            return Err(UserStoreError::AlreadyBootstrapped);
        }
        let record = self.create_user(email, name, password, Role::Admin)?;
        self.record_event("bootstrap", &record.email, "first administrator created");
        Ok(record)
    }

    pub fn create_user(
        &self,
        email: &str,
        name: &str,
        password: &str,
        role: Role,
    ) -> Result<UserRecord, UserStoreError> {
        let email = normalize_email(email);
        if !email_is_valid(&email) {
            return Err(UserStoreError::InvalidEmail);
        }
        let name = name.trim().to_string();
        if name.is_empty() {
            return Err(UserStoreError::EmptyName);
        }
        let password_hash = hash_password(password).map_err(UserStoreError::Password)?;

        let mut users = self.users.write().expect("user store is not poisoned");
        if users.iter().any(|user| user.email == email) {
            return Err(UserStoreError::DuplicateEmail);
        }

        let id = format!("usr_{}", self.next_id.fetch_add(1, Ordering::SeqCst) + 1);
        let record = UserRecord {
            id,
            email,
            name,
            role,
            password_hash,
            disabled: false,
            created_at: now(),
        };
        users.push(record.clone());
        Ok(record)
    }

    /// Verifies credentials and records the attempt. The same error is returned
    /// for an unknown email and a wrong password so the API cannot be used to
    /// enumerate accounts.
    pub fn authenticate(&self, email: &str, password: &str) -> Result<UserRecord, UserStoreError> {
        let email = normalize_email(email);
        let Some(record) = self.find_by_email(&email) else {
            self.record_event("login_failure", &email, "unknown email");
            return Err(UserStoreError::NotFound);
        };
        if record.disabled {
            self.record_event("login_failure", &email, "disabled account");
            return Err(UserStoreError::Disabled);
        }
        if !verify_password(password, &record.password_hash) {
            self.record_event("login_failure", &email, "wrong password");
            return Err(UserStoreError::NotFound);
        }
        self.record_event("login_success", &email, "session issued");
        Ok(record)
    }

    pub fn set_role(&self, id: &str, role: Role) -> Result<UserView, UserStoreError> {
        let mut users = self.users.write().map_err(|_| UserStoreError::NotFound)?;
        let user = users
            .iter_mut()
            .find(|user| user.id == id)
            .ok_or(UserStoreError::NotFound)?;
        user.role = role;
        let view = UserView::from(&*user);
        drop(users);
        self.record_event("role_change", &view.email, role.as_str());
        Ok(view)
    }

    pub fn set_disabled(&self, id: &str, disabled: bool) -> Result<UserView, UserStoreError> {
        let mut users = self.users.write().map_err(|_| UserStoreError::NotFound)?;
        let user = users
            .iter_mut()
            .find(|user| user.id == id)
            .ok_or(UserStoreError::NotFound)?;
        user.disabled = disabled;
        Ok(UserView::from(&*user))
    }

    pub fn record_event(&self, kind: &str, email: &str, detail: &str) {
        if let Ok(mut events) = self.events.write() {
            events.push(AuthEvent {
                at: now(),
                kind: kind.to_string(),
                email: normalize_email(email),
                detail: detail.to_string(),
            });
            if events.len() > MAX_AUDIT_EVENTS {
                let excess = events.len() - MAX_AUDIT_EVENTS;
                events.drain(0..excess);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_email_shapes() {
        assert!(email_is_valid("ada@example.com"));
        assert!(!email_is_valid("ada"));
        assert!(!email_is_valid("ada@localhost"));
        assert!(!email_is_valid("ada @example.com"));
        assert!(!email_is_valid("@example.com"));
    }

    #[test]
    fn first_admin_bootstraps_once() {
        let store = UserStore::new();
        assert!(store.bootstrap_needed());

        let admin = store
            .create_first_admin("Admin@Example.com", "Ada", "super-secret-1")
            .unwrap();
        assert_eq!(admin.email, "admin@example.com");
        assert_eq!(admin.role, Role::Admin);
        assert!(!store.bootstrap_needed());
        assert_eq!(store.count(), 1);

        let second = store.create_first_admin("b@example.com", "Bob", "super-secret-2");
        assert_eq!(second, Err(UserStoreError::AlreadyBootstrapped));
    }

    #[test]
    fn duplicate_emails_are_rejected_case_insensitively() {
        let store = UserStore::new();
        store
            .create_first_admin("ada@example.com", "Ada", "super-secret-1")
            .unwrap();
        let error = store
            .create_user(
                "ADA@example.com",
                "Other Ada",
                "super-secret-2",
                Role::Viewer,
            )
            .unwrap_err();
        assert_eq!(error, UserStoreError::DuplicateEmail);
    }

    #[test]
    fn authenticates_only_with_the_right_password() {
        let store = UserStore::new();
        store
            .create_first_admin("ada@example.com", "Ada", "super-secret-1")
            .unwrap();

        assert!(store
            .authenticate("ada@example.com", "super-secret-1")
            .is_ok());
        assert_eq!(
            store.authenticate("ada@example.com", "wrong-password"),
            Err(UserStoreError::NotFound)
        );
        assert_eq!(
            store.authenticate("nobody@example.com", "super-secret-1"),
            Err(UserStoreError::NotFound)
        );

        let events = store.recent_events(10);
        assert!(events.iter().any(|event| event.kind == "login_success"));
        assert!(events.iter().any(|event| event.kind == "login_failure"));
    }

    #[test]
    fn disabled_accounts_cannot_authenticate() {
        let store = UserStore::new();
        let user = store
            .create_first_admin("ada@example.com", "Ada", "super-secret-1")
            .unwrap();
        store.set_disabled(&user.id, true).unwrap();
        assert_eq!(
            store.authenticate("ada@example.com", "super-secret-1"),
            Err(UserStoreError::Disabled)
        );
    }

    #[test]
    fn password_hashes_never_serialize() {
        let store = UserStore::new();
        let user = store
            .create_first_admin("ada@example.com", "Ada", "super-secret-1")
            .unwrap();
        let json = serde_json::to_string(&user).unwrap();
        assert!(!json.contains("argon2"), "hash leaked: {json}");
        assert!(json.contains("ada@example.com"));
    }

    #[test]
    fn audit_events_are_bounded() {
        let store = UserStore::new();
        for index in 0..(MAX_AUDIT_EVENTS + 25) {
            store.record_event("test", "ada@example.com", &format!("event {index}"));
        }
        assert_eq!(store.recent_events(usize::MAX).len(), MAX_AUDIT_EVENTS);
    }
}
