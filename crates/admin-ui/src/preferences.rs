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

/// What the running session holds and what storage last agreed to: the
/// applied record is kept in memory independently of browser storage (a
/// failed `localStorage` write — private mode, quota — must not lose the
/// user's live choices, and the `prefers-color-scheme` listener must see
/// the choice the page accepted), while `last_persisted` marks which fields
/// storage has actually caught up on.
struct SessionState {
    current: WorkspacePreferences,
    last_persisted: WorkspacePreferences,
}

fn session() -> &'static RwLock<SessionState> {
    static SESSION: OnceLock<RwLock<SessionState>> = OnceLock::new();
    SESSION.get_or_init(|| {
        // Deliberately not `load_preferences()`: that falls back to
        // `current_preferences` and would recurse through this initializer.
        let stored = read_stored().unwrap_or_default();
        RwLock::new(SessionState {
            current: stored.clone(),
            last_persisted: stored,
        })
    })
}

fn with_session<T>(f: impl FnOnce(&mut SessionState) -> T) -> T {
    f(&mut session()
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner()))
}

/// The session's current preferences (a clone).
pub fn current_preferences() -> WorkspacePreferences {
    session()
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .current
        .clone()
}

/// Records applied preferences into the session copy. Called on every
/// persist, before the storage write, so session state survives even when
/// the storage write fails.
pub fn remember_preferences(preferences: &WorkspacePreferences) {
    with_session(|state| state.current = preferences.clone());
}

/// Fields changed locally since the last record storage accepted keep the
/// session's value (locally unsaved work); untouched fields take the stored
/// record (fresh writes from other tabs). Pure so the merge rule is testable
/// without a browser.
fn merge_unsaved(
    session: &WorkspacePreferences,
    last_persisted: &WorkspacePreferences,
    mut stored: WorkspacePreferences,
) -> WorkspacePreferences {
    macro_rules! keep_local {
        ($($field:ident),+ $(,)?) => {
            $(if session.$field != last_persisted.$field {
                stored.$field = session.$field.clone();
            })+
        };
    }
    keep_local!(
        dark_mode,
        accent_color,
        density,
        mutation_mode,
        enable_realtime_sse,
        enable_sound_effects,
        locale,
        resource_configs,
        theme_mode,
        theme_radius_px,
        theme_font_scale_pct,
        theme_preset,
    );
    stored
}

/// The freshest record to build a commit on: the stored copy captures writes
/// from other tabs (a grid saving a column layout while Settings is open),
/// locally unsaved session fields are merged back on top, and when storage
/// is unavailable or unreadable the session copy keeps the live choices
/// instead of resetting them.
pub fn commit_base() -> WorkspacePreferences {
    let state = session()
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let Some(stored) = read_stored() else {
        return state.current.clone();
    };
    merge_unsaved(&state.current, &state.last_persisted, stored)
}

/// Ordinary loads prefer the stored record and fall back to the session
/// (not to defaults): without storage, a grid effect that loads, tweaks one
/// field and persists must not reset the accepted theme.
pub fn load_preferences() -> WorkspacePreferences {
    read_stored().unwrap_or_else(current_preferences)
}

/// Persists the preferences and reports whether the write succeeded, so a
/// caller can surface a "could not save preferences" toast instead of silently
/// pretending the choice will survive a reload.
pub fn persist_preferences(preferences: &WorkspacePreferences) -> bool {
    // Remember first: the session copy must reflect the applied choice even
    // when the storage write below fails. Only a successful write advances
    // `last_persisted`, so a failed write leaves the field marked unsaved
    // and the next commit_base() merges it back over a stale stored record.
    remember_preferences(preferences);
    let (Some(storage), Ok(json)) = (local_storage(), serde_json::to_string(preferences)) else {
        return false;
    };
    let saved = storage.set_item(PREFERENCES_KEY, &json).is_ok();
    if saved {
        with_session(|state| state.last_persisted = preferences.clone());
    }
    saved
}

pub fn clear_preferences() {
    with_session(|state| {
        state.current = WorkspacePreferences::default();
        state.last_persisted = WorkspacePreferences::default();
    });
    if let Some(storage) = local_storage() {
        let _ = storage.remove_item(PREFERENCES_KEY);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use admin_core::config::GridDensity;
    use admin_core::theme::ThemeMode;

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

        // Ordinary loads fall back to the session too: a grid effect that
        // loads, tweaks one field and persists must not reset the theme
        // when there is no storage to read.
        assert_eq!(load_preferences().theme_preset, "material");
        assert_eq!(
            load_preferences().theme_mode(),
            current_preferences().theme_mode()
        );
    }

    #[test]
    fn unsaved_session_fields_survive_a_fresher_stored_record() {
        // A failed storage write leaves `current` ahead of `last_persisted`
        // while the previous record stays readable. The merge must keep the
        // locally unsaved theme fields and still take external writes (a
        // grid column layout saved by another tab) for untouched fields.
        let last = WorkspacePreferences::default();

        let session = WorkspacePreferences {
            theme_mode: "system".to_string(),
            theme_preset: "material".to_string(),
            theme_radius_px: 14,
            ..WorkspacePreferences::default()
        };

        // Stale theme fields: the write that should have stored the new
        // theme failed, so storage still holds these.
        let stored = WorkspacePreferences {
            theme_mode: "light".to_string(),
            theme_preset: "shadcn".to_string(),
            // External, untouched locally:
            density: GridDensity::Compact,
            locale: "de-DE".to_string(),
            ..WorkspacePreferences::default()
        };

        let merged = merge_unsaved(&session, &last, stored);
        assert_eq!(merged.theme_mode(), ThemeMode::System);
        assert_eq!(merged.theme_preset, "material");
        assert_eq!(merged.theme_radius_px, 14);
        assert_eq!(merged.density, GridDensity::Compact);
        assert_eq!(merged.locale, "de-DE");

        // Clean session (current == last_persisted): the stored record wins
        // wholesale, so fresh external writes are never held back.
        let clean_session = WorkspacePreferences::default();
        let external = WorkspacePreferences {
            locale: "ja-JP".to_string(),
            ..WorkspacePreferences::default()
        };
        let merged = merge_unsaved(&clean_session, &clean_session, external);
        assert_eq!(merged.locale, "ja-JP");
    }

    #[test]
    fn defaults_are_serialisable_and_round_trip() {
        let preferences = WorkspacePreferences::default();
        let json = serde_json::to_string(&preferences).unwrap();
        let parsed: WorkspacePreferences = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, preferences);
    }
}
