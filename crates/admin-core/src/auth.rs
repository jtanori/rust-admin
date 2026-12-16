//! Authentication identities, RBAC roles and audit trail types.

use serde::{Deserialize, Serialize};
use std::fmt::Display;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum Role {
    Admin,
    Editor,
    #[default]
    Viewer,
}

impl Role {
    pub const ALL: [Role; 3] = [Role::Admin, Role::Editor, Role::Viewer];

    pub fn as_str(&self) -> &'static str {
        match self {
            Role::Admin => "Admin",
            Role::Editor => "Editor",
            Role::Viewer => "Viewer",
        }
    }

    pub fn from_header(val: &str) -> Self {
        match val.trim().to_ascii_lowercase().as_str() {
            "admin" => Role::Admin,
            "editor" => Role::Editor,
            _ => Role::Viewer,
        }
    }

    pub fn can_read(&self) -> bool {
        true
    }

    pub fn can_create(&self) -> bool {
        matches!(self, Role::Admin | Role::Editor)
    }

    pub fn can_edit(&self) -> bool {
        matches!(self, Role::Admin | Role::Editor)
    }

    pub fn can_delete(&self) -> bool {
        matches!(self, Role::Admin)
    }

    pub fn can_audit(&self) -> bool {
        matches!(self, Role::Admin)
    }
}

impl Display for Role {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserIdentity {
    pub id: String,
    pub name: String,
    pub email: String,
    pub role: Role,
}

impl UserIdentity {
    pub fn new(
        id: impl Into<String>,
        name: impl Into<String>,
        email: impl Into<String>,
        role: Role,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            email: email.into(),
            role,
        }
    }

    pub fn demo_admin() -> Self {
        Self::new("usr_01", "Sarah Connor", "sarah@acme.io", Role::Admin)
    }

    pub fn demo_editor() -> Self {
        Self::new("usr_02", "Alex Murphy", "alex@acme.io", Role::Editor)
    }

    pub fn demo_viewer() -> Self {
        Self::new("usr_03", "Rick Deckard", "deckard@acme.io", Role::Viewer)
    }

    pub fn initials(&self) -> String {
        self.name
            .split_whitespace()
            .filter_map(|part| part.chars().next())
            .take(2)
            .collect::<String>()
            .to_uppercase()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AuditStatus {
    Committed,
    RolledBack,
    Denied,
}

impl AuditStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            AuditStatus::Committed => "COMMITTED",
            AuditStatus::RolledBack => "ROLLED BACK",
            AuditStatus::Denied => "RBAC DENIED",
        }
    }
}

/// Canonical action labels used by resource pages and the audit trail.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AuditAction {
    Create,
    Update,
    Delete,
    SoftDelete,
    Restore,
    Purge,
    BulkUpdate,
    BulkDelete,
    BulkSoftDelete,
    BulkRestore,
    BulkPurge,
    Export,
    Import,
    InlineEdit,
    RoleSwitch,
    Login,
    Logout,
    Revert,
}

impl AuditAction {
    pub fn as_str(&self) -> &'static str {
        match self {
            AuditAction::Create => "CREATE",
            AuditAction::Update => "UPDATE",
            AuditAction::Delete => "DELETE",
            AuditAction::SoftDelete => "SOFT DELETE",
            AuditAction::Restore => "RESTORE",
            AuditAction::Purge => "PURGE",
            AuditAction::BulkUpdate => "BULK UPDATE",
            AuditAction::BulkDelete => "BULK DELETE",
            AuditAction::BulkSoftDelete => "BULK SOFT DELETE",
            AuditAction::BulkRestore => "BULK RESTORE",
            AuditAction::BulkPurge => "BULK PURGE",
            AuditAction::Export => "EXPORT",
            AuditAction::Import => "IMPORT",
            AuditAction::InlineEdit => "INLINE EDIT",
            AuditAction::RoleSwitch => "ROLE_SWITCH",
            AuditAction::Login => "AUTH_LOGIN",
            AuditAction::Logout => "AUTH_LOGOUT",
            AuditAction::Revert => "REVERT",
        }
    }
}

impl Display for AuditAction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

impl From<AuditAction> for String {
    fn from(action: AuditAction) -> Self {
        action.as_str().to_string()
    }
}

/// One immutable audit-ledger entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditEvent {
    pub id: u64,
    pub timestamp: String,
    pub actor_name: String,
    pub actor_role: Role,
    pub action: String,
    pub resource: String,
    pub target_id: String,
    pub details: String,
    pub status: AuditStatus,
}

impl AuditEvent {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        id: u64,
        actor: &UserIdentity,
        action: impl Into<String>,
        resource: impl Into<String>,
        target_id: impl Into<String>,
        details: impl Into<String>,
        status: AuditStatus,
    ) -> Self {
        Self {
            id,
            timestamp: timestamp_now(),
            actor_name: actor.name.clone(),
            actor_role: actor.role,
            action: action.into(),
            resource: resource.into(),
            target_id: target_id.into(),
            details: details.into(),
            status,
        }
    }
}

/// Millisecond-resolution clock label without pulling in `chrono`.
pub fn timestamp_now() -> String {
    #[cfg(target_arch = "wasm32")]
    {
        format_clock(js_sys::Date::now() as u64 % 86_400_000)
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        format_clock(ms % 86_400_000)
    }
}

fn format_clock(ms_of_day: u64) -> String {
    let total_seconds = ms_of_day / 1000;
    let hours = (total_seconds / 3600) % 24;
    let minutes = (total_seconds / 60) % 60;
    let seconds = total_seconds % 60;
    format!("{hours:02}:{minutes:02}:{seconds:02} UTC")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn role_permissions_are_monotonic() {
        assert!(Role::Admin.can_edit() && Role::Admin.can_delete());
        assert!(Role::Editor.can_edit() && !Role::Editor.can_delete());
        assert!(!Role::Viewer.can_edit());
        assert!(Role::Viewer.can_read());
    }

    #[test]
    fn role_header_parsing_is_case_insensitive() {
        assert_eq!(Role::from_header("ADMIN"), Role::Admin);
        assert_eq!(Role::from_header("editor"), Role::Editor);
        assert_eq!(Role::from_header("nonsense"), Role::Viewer);
    }

    #[test]
    fn initials_are_derived_from_name() {
        assert_eq!(UserIdentity::demo_admin().initials(), "SC");
    }
}
