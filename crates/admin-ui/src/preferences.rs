//! Workspace preference persistence.
//!
//! Preferences (density, hidden columns, accent, locale, …) live in
//! `localStorage` under one versioned key, so a reload keeps the workspace the
//! way the user left it. When storage is unavailable (server-side rendering,
//! private mode, quota errors) the defaults are used instead of panicking.

use std::sync::{OnceLock, RwLock};

use admin_core::WorkspacePreferences;

pub const PREFERENCES_KEY: &str = "rust-admin:preferences:v1";

fn local_storage() -> Option<web_sys::Storage> {
    // `web_sys::window()` panics on non-wasm targets; native tests get the
    // same "no storage" path as private browsing instead of a panic.
    #[cfg(not(target_arch = "wasm32"))]
    {
        None
    }
    #[cfg(target_arch = "wasm32")]
    {
        web_sys::window()?.local_storage().ok().flatten()
    }
}

/// The stored record, but only when storage actually holds a parseable one —
/// `None` for no storage, an unreadable key, or corrupt JSON. Callers that
/// commit changes fall back to the session copy instead of resetting to
/// defaults.
fn read_stored() -> Option<WorkspacePreferences> {
    let storage = local_storage()?;
    let raw = storage.get_item(PREFERENCES_KEY).ok()??;
    serde_json::from_str(&raw).ok()
}

/// The preferences this session has applied, held in memory independently of
/// browser storage: a failed `localStorage` write (private mode, quota) must
/// not lose the user's live choices, and code that re-applies the theme later
/// (the `prefers-color-scheme` listener) must see the choice the page
/// accepted, not whatever storage still holds.
fn session() -> &'static RwLock<WorkspacePreferences> {
    static SESSION: OnceLock<RwLock<WorkspacePreferences>> = OnceLock::new();
    SESSION.get_or_init(|| RwLock::new(load_preferences()))
}

/// The session's current preferences (a clone).
pub fn current_preferences() -> WorkspacePreferences {
    session()
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

/// Records applied preferences into the session copy. Called on every
/// persist, before the storage write, so session state survives even when
/// the storage write fails.
pub fn remember_preferences(preferences: &WorkspacePreferences) {
    *session()
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = preferences.clone();
}

/// The freshest record to build a commit on: the stored copy captures writes
/// from other tabs (a grid saving a column layout while Settings is open);
/// when storage is unavailable or unreadable, the session copy keeps the
/// live choices instead of resetting them.
pub fn commit_base() -> WorkspacePreferences {
    read_stored().unwrap_or_else(current_preferences)
}

pub fn load_preferences() -> WorkspacePreferences {
    read_stored().unwrap_or_default()
}

/// Persists the preferences and reports whether the write succeeded, so a
/// caller can surface a "could not save preferences" toast instead of silently
/// pretending the choice will survive a reload.
pub fn persist_preferences(preferences: &WorkspacePreferences) -> bool {
    // Remember first: the session copy must reflect the applied choice even
    // when the storage write below fails.
    remember_preferences(preferences);
    let (Some(storage), Ok(json)) = (local_storage(), serde_json::to_string(preferences)) else {
        return false;
    };
    storage.set_item(PREFERENCES_KEY, &json).is_ok()
}

pub fn clear_preferences() {
    remember_preferences(&WorkspacePreferences::default());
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
    fn session_state_survives_when_storage_is_unavailable() {
        // Native tests have no window, hence no localStorage — exactly the
        // private-mode failure the session copy exists for: persist must
        // still record the applied choice in memory, and commit_base must
        // fall back to that copy instead of resetting to defaults.
        let custom = WorkspacePreferences {
            theme_mode: "system".to_string(),
            theme_preset: "material".to_string(),
            theme_radius_px: 14,
            ..WorkspacePreferences::default()
        };
        assert!(
            !persist_preferences(&custom),
            "native tests have no storage to write to"
        );
        assert_eq!(current_preferences(), custom);
        assert_eq!(commit_base(), custom);

        // remember_preferences is the same path persist uses.
        let mut next = current_preferences();
        next.locale = "ja-JP".to_string();
        remember_preferences(&next);
        assert_eq!(commit_base().locale, "ja-JP");
        assert_eq!(commit_base().theme_preset, "material");
    }

    #[test]
    fn defaults_are_serialisable_and_round_trip() {
        let preferences = WorkspacePreferences::default();
        let json = serde_json::to_string(&preferences).unwrap();
        let parsed: WorkspacePreferences = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, preferences);
    }
}
