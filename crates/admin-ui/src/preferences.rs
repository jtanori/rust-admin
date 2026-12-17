//! Workspace preference persistence.
//!
//! Preferences (density, hidden columns, accent, locale, …) live in
//! `localStorage` under one versioned key, so a reload keeps the workspace the
//! way the user left it. When storage is unavailable (server-side rendering,
//! private mode, quota errors) the defaults are used instead of panicking.

use std::sync::{OnceLock, RwLock};

use admin_core::config::ResourceUiConfig;
use admin_core::WorkspacePreferences;
use std::collections::HashMap;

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

/// The record storage currently holds, if any (clone).
pub fn stored_preferences() -> Option<WorkspacePreferences> {
    read_stored()
}

/// Advances `last_persisted` — storage has accepted this exact record, so
/// its fields are no longer "unsaved" for [`commit_base`]'s merge.
pub fn mark_persisted(preferences: &WorkspacePreferences) {
    with_session(|state| state.last_persisted = preferences.clone());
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
        theme_mode,
        theme_radius_px,
        theme_font_scale_pct,
        theme_preset,
    );
    // The config map merges per resource and per field: a locally unsaved
    // edit to one resource must not claim entries (or fields) another tab
    // saved since.
    if session.resource_configs != last_persisted.resource_configs {
        stored.resource_configs = merge_resource_configs(
            &session.resource_configs,
            &last_persisted.resource_configs,
            &stored.resource_configs,
        );
    }
    stored
}

/// Merges `session`'s locally changed config entries over `stored`:
/// untouched entries keep the stored (possibly newer, external) version, and
/// a locally changed entry only takes the fields that actually differ from
/// `last_persisted`.
fn merge_resource_configs(
    session: &HashMap<String, ResourceUiConfig>,
    last_persisted: &HashMap<String, ResourceUiConfig>,
    stored: &HashMap<String, ResourceUiConfig>,
) -> HashMap<String, ResourceUiConfig> {
    let mut merged = stored.clone();
    for (resource, session_config) in session {
        let last_config = last_persisted.get(resource);
        if Some(session_config) == last_config {
            continue; // not edited locally — the stored entry stands
        }
        match merged.get_mut(resource) {
            Some(stored_config) => {
                *stored_config = merge_resource_config(session_config, last_config, stored_config);
            }
            None => {
                merged.insert(resource.clone(), session_config.clone());
            }
        }
    }
    merged
}

/// Field-level merge for one resource's config: only fields that differ
/// from `last_persisted` (i.e. the locally unsaved edit) take the session
/// value; everything else keeps the stored record.
fn merge_resource_config(
    session: &ResourceUiConfig,
    last_persisted: Option<&ResourceUiConfig>,
    stored: &ResourceUiConfig,
) -> ResourceUiConfig {
    let last = last_persisted.cloned().unwrap_or_default();
    let mut merged = stored.clone();
    if session.resource_name != last.resource_name {
        merged.resource_name = session.resource_name.clone();
    }
    if session.hidden_columns != last.hidden_columns {
        merged.hidden_columns = session.hidden_columns.clone();
    }
    if session.column_order != last.column_order {
        merged.column_order = session.column_order.clone();
    }
    if session.default_view != last.default_view {
        merged.default_view = session.default_view.clone();
    }
    if session.column_widths != last.column_widths {
        merged.column_widths = session.column_widths.clone();
    }
    if session.pinned_columns != last.pinned_columns {
        merged.pinned_columns = session.pinned_columns.clone();
    }
    merged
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

        // Applying a record syncs the session copy, so the
        // prefers-color-scheme watcher sees what the page actually applied
        // (native tests have no DOM: the class/token writes no-op, the
        // sync still runs).
        let applied = WorkspacePreferences {
            theme_mode: "system".to_string(),
            theme_preset: "material".to_string(),
            ..WorkspacePreferences::default()
        };
        crate::theme::apply_preferences(&applied);
        assert_eq!(current_preferences().theme_mode(), ThemeMode::System);
        assert_eq!(current_preferences().theme_preset, "material");
        // With no storage the record cannot be marked persisted, so the
        // unsaved-merge path stays armed.
        assert!(stored_preferences().is_none());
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
    fn config_map_merges_at_resource_and_field_boundaries() {
        use std::collections::HashMap;

        let config = |hidden: &[&str], width: u32| ResourceUiConfig {
            resource_name: "customers".to_string(),
            hidden_columns: hidden.iter().map(|s| s.to_string()).collect(),
            column_widths: HashMap::from([("name".to_string(), width)]),
            ..ResourceUiConfig::default()
        };
        let orders_config = |width: u32| ResourceUiConfig {
            resource_name: "orders".to_string(),
            column_widths: HashMap::from([("id".to_string(), width)]),
            ..ResourceUiConfig::default()
        };

        let last = WorkspacePreferences {
            resource_configs: HashMap::from([
                ("customers".to_string(), config(&["note"], 100)),
                ("orders".to_string(), orders_config(80)),
            ]),
            ..WorkspacePreferences::default()
        };

        // Locally unsaved: customers' hidden_columns changed (write failed).
        let mut session = last.clone();
        session
            .resource_configs
            .insert("customers".to_string(), config(&["note", "secret"], 100));

        // Storage moved on: another tab saved a new orders layout AND a new
        // customers width — neither was edited locally.
        let mut stored = last.clone();
        stored
            .resource_configs
            .insert("orders".to_string(), orders_config(200));
        stored
            .resource_configs
            .insert("customers".to_string(), config(&["note"], 300));

        let merged = merge_unsaved(&session, &last, stored);
        let customers = &merged.resource_configs["customers"];
        // Locally unsaved field wins…
        assert_eq!(customers.hidden_columns, vec!["note", "secret"]);
        // …but the clean field keeps the external write (field boundary).
        assert_eq!(customers.column_widths["name"], 300);
        // An untouched resource keeps the external entry (resource boundary).
        assert_eq!(merged.resource_configs["orders"].column_widths["id"], 200);
    }

    #[test]
    fn defaults_are_serialisable_and_round_trip() {
        let preferences = WorkspacePreferences::default();
        let json = serde_json::to_string(&preferences).unwrap();
        let parsed: WorkspacePreferences = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, preferences);
    }
}
