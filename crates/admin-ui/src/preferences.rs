//! Workspace preference persistence.
//!
//! Preferences (density, hidden columns, accent, locale, …) live in
//! `localStorage` under one versioned key, so a reload keeps the workspace the
//! way the user left it. When storage is unavailable (server-side rendering,
//! private mode, quota errors) the defaults are used instead of panicking.

use admin_core::WorkspacePreferences;

pub const PREFERENCES_KEY: &str = "rust-admin:preferences:v1";

fn local_storage() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok().flatten()
}

pub fn load_preferences() -> WorkspacePreferences {
    let Some(storage) = local_storage() else {
        return WorkspacePreferences::default();
    };
    match storage.get_item(PREFERENCES_KEY) {
        Ok(Some(raw)) => serde_json::from_str(&raw).unwrap_or_default(),
        _ => WorkspacePreferences::default(),
    }
}

/// Persists the preferences and reports whether the write succeeded, so a
/// caller can surface a "could not save preferences" toast instead of silently
/// pretending the choice will survive a reload.
pub fn persist_preferences(preferences: &WorkspacePreferences) -> bool {
    let (Some(storage), Ok(json)) = (local_storage(), serde_json::to_string(preferences)) else {
        return false;
    };
    storage.set_item(PREFERENCES_KEY, &json).is_ok()
}

pub fn clear_preferences() {
    if let Some(storage) = local_storage() {
        let _ = storage.remove_item(PREFERENCES_KEY);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_storage_key_is_versioned() {
        assert!(PREFERENCES_KEY.starts_with("rust-admin:preferences:v"));
    }

    #[test]
    fn defaults_are_serialisable_and_round_trip() {
        let preferences = WorkspacePreferences::default();
        let json = serde_json::to_string(&preferences).unwrap();
        let parsed: WorkspacePreferences = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, preferences);
    }
}
