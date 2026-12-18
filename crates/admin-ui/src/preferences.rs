//! Workspace preference persistence.
//!
//! Preferences (density, hidden columns, accent, locale, …) live in
//! `localStorage` under one versioned key, so a reload keeps the workspace the
//! way the user left it. When storage is unavailable (server-side rendering,
//! private mode, quota errors) the defaults are used instead of panicking.

use std::sync::{OnceLock, RwLock};

use admin_core::config::ResourceUiConfig;
use admin_core::theme::Theme;
use admin_core::WorkspacePreferences;
use std::collections::{HashMap, HashSet};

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

/// What a storage read actually saw: a record, a key that is genuinely
/// absent (first run, cleared, or corrupt payload), or storage that could
/// not be read at all (blocked/private mode). Only the last case falls
/// back to the session — a cleared key must not resurrect a live tab's
/// working copy.
enum StoredState {
    Record(WorkspacePreferences),
    Absent,
    Unavailable,
}

/// Classification of a raw `localStorage` read, kept separate so the
/// absent-key path is testable without a browser.
fn classify_stored(json: Option<String>) -> StoredState {
    match json {
        None => StoredState::Absent,
        Some(json) => serde_json::from_str(&json)
            .map(StoredState::Record)
            .unwrap_or(StoredState::Absent),
    }
}

fn read_stored() -> StoredState {
    let Some(storage) = local_storage() else {
        return StoredState::Unavailable;
    };
    match storage.get_item(PREFERENCES_KEY) {
        Ok(json) => classify_stored(json),
        Err(_) => StoredState::Unavailable,
    }
}

/// What the running session holds and what storage last agreed to: the
/// applied record is kept in memory independently of browser storage (a
/// failed `localStorage` write — private mode, quota — must not lose the
/// user's live choices, and the `prefers-color-scheme` listener must see
/// the choice the page accepted), while `last_persisted` marks which fields
/// storage has actually caught up on.
/// A field this session has explicitly edited and storage has not
/// accepted yet. Pending fields stay owned by the session until a write
/// succeeds — value comparison cannot tell a rejected edit back to the
/// old value from no edit at all.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum PendingField {
    DarkMode,
    AccentColor,
    Density,
    MutationMode,
    RealtimeSse,
    SoundEffects,
    Locale,
    ThemeMode,
    ThemeRadius,
    ThemeFontScale,
    ThemePreset,
    /// A single column's width inside `resource_configs` — pending at
    /// column granularity so unrelated saves retry only the edited column.
    ColumnWidth(String, String),
    /// A single column's membership in a resource's hidden list: hide and
    /// show operations replay per column instead of replacing the list.
    HiddenColumn(String, String),
    /// A pin or unpin of one column: membership and placement replay per
    /// column, so a rejected pin never strips another tab's pin and never
    /// replays this tab's stale ordering of untouched columns.
    Pin(String, String),
    /// An explicit column reorder (the arrow controls): owns the whole
    /// sequence, unlike a pin's placement of its own key.
    ColumnOrder(String),
    /// An explicit view selection at the view selector for one resource —
    /// not the `grid` default an entry initializer writes, and never
    /// authorising another resource's view.
    View(String),
}

#[derive(Clone)]
struct SessionState {
    current: WorkspacePreferences,
    last_persisted: WorkspacePreferences,
    pending: HashSet<PendingField>,
    /// Whether this session has ever observed the stored record. Lets
    /// `commit_base` tell a record someone else *removed* (cancel the
    /// deferred edits targeted at it) from a key that never existed (a
    /// rejected first-run edit still stands).
    record_seen: bool,
    /// The theme record the DOM actually shows. Only the apply paths touch
    /// it: a grid save may adopt a newer stored theme into `current`
    /// without painting it, and the `prefers-color-scheme` watcher must
    /// keep following the theme the page is showing.
    applied: Option<(String, Theme)>,
    /// An explicit session-only accent override (`apply_accent`): painted
    /// on the DOM but never copied into a save payload, so a mode toggle
    /// keeps showing it while the stored accent stays authoritative for
    /// persistence. An explicit `apply_preferences` replaces it.
    accent_override: Option<String>,
}

fn session() -> &'static RwLock<SessionState> {
    static SESSION: OnceLock<RwLock<SessionState>> = OnceLock::new();
    SESSION.get_or_init(|| {
        // Deliberately not `load_preferences()`: that falls back to
        // `current_preferences` and would recurse through this initializer.
        let (stored, record_seen) = match read_stored() {
            StoredState::Record(record) => (record, true),
            StoredState::Absent | StoredState::Unavailable => {
                (WorkspacePreferences::default(), false)
            }
        };
        RwLock::new(SessionState {
            record_seen,
            current: stored.clone(),
            last_persisted: stored,
            pending: HashSet::new(),
            applied: None,
            accent_override: None,
        })
    })
}

fn with_session<T>(f: impl FnOnce(&mut SessionState) -> T) -> T {
    f(&mut session()
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner()))
}

/// Records the theme the page just painted: this — not `current` — is what
/// the `prefers-color-scheme` watcher re-applies, so a later grid save that
/// merely adopts a stored theme cannot re-point it.
pub(crate) fn note_applied(mode: &str, theme: &Theme) {
    with_session(|state| state.applied = Some((mode.to_string(), *theme)));
}

/// Records a session-only accent override (`apply_accent`): display-only,
/// never part of a save payload.
pub(crate) fn note_accent_override(id: &str) {
    with_session(|state| state.accent_override = Some(id.to_string()));
}

/// The session-only accent override, if the page has one.
pub(crate) fn accent_override() -> Option<String> {
    session()
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .accent_override
        .clone()
}

/// An explicit `apply_preferences` replaces the session override
/// wholesale — the saved accent is what the page shows from then on.
pub(crate) fn clear_accent_override() {
    with_session(|state| state.accent_override = None);
}

/// The theme record the DOM currently shows, if the page has applied one.
pub(crate) fn applied_theme() -> Option<(String, Theme)> {
    session()
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .applied
        .clone()
}

/// Overlays the theme fields the page has actually applied onto a working
/// record, so committing it (settings edit, export, toggle) keeps showing
/// the theme the user sees instead of a stored theme no one painted.
pub fn with_applied_theme(mut preferences: WorkspacePreferences) -> WorkspacePreferences {
    if let Some((mode, theme)) = applied_theme() {
        preferences.theme_mode = mode;
        preferences.accent_color = theme.accent.id().to_string();
        preferences.theme_radius_px = theme.radius_px;
        preferences.theme_font_scale_pct = theme.font_scale_pct;
        preferences.theme_preset = theme.preset.id().to_string();
    }
    preferences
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

/// Marks the fields a local edit actually changed as pending. Every edit
/// path (settings, grid effects, toggle, import, reset) diffs its next
/// record against the `commit_base()` it was built from, so marking is
/// structural rather than remembered per call site; a pending field stays
/// owned by this session until a write is accepted.
pub fn mark_pending(base: &WorkspacePreferences, next: &WorkspacePreferences) {
    with_session(|state| {
        macro_rules! mark {
            ($(($field:ident, $variant:ident)),+ $(,)?) => {
                $(if next.$field != base.$field {
                    state.pending.insert(PendingField::$variant);
                })+
            };
        }
        mark!(
            (dark_mode, DarkMode),
            (accent_color, AccentColor),
            (density, Density),
            (mutation_mode, MutationMode),
            (enable_realtime_sse, RealtimeSse),
            (enable_sound_effects, SoundEffects),
            (locale, Locale),
            (theme_mode, ThemeMode),
            (theme_radius_px, ThemeRadius),
            (theme_font_scale_pct, ThemeFontScale),
            (theme_preset, ThemePreset),
        );
        if next.theme_mode != base.theme_mode {
            // `dark_mode` is derived from the mode at persist time, so a
            // mode edit owns it too.
            state.pending.insert(PendingField::DarkMode);
        }
        for (resource, next_config) in &next.resource_configs {
            let base_config = base.resource_configs.get(resource);
            for (column, width) in &next_config.column_widths {
                if base_config.map(|c| c.column_widths.get(column)) != Some(Some(width)) {
                    state
                        .pending
                        .insert(PendingField::ColumnWidth(resource.clone(), column.clone()));
                }
            }
            // Hide/show operations: every column whose membership the edit
            // changed is owned by this session until a write is accepted.
            let base_hidden = base_config
                .map(|config| config.hidden_columns.as_slice())
                .unwrap_or_default();
            if base_hidden != next_config.hidden_columns {
                let changed = base_hidden
                    .iter()
                    .chain(next_config.hidden_columns.iter())
                    .collect::<std::collections::HashSet<_>>();
                for column in changed {
                    if base_hidden.contains(column) != next_config.hidden_columns.contains(column) {
                        state
                            .pending
                            .insert(PendingField::HiddenColumn(resource.clone(), column.clone()));
                    }
                }
            }
        }
    });
}

/// A Reset discards the working layout, so the column markers made
/// against it go with it; edits made after the reset mark themselves anew.
/// Keeps theme/scalar markers, which the reset itself re-marks.
pub fn retire_column_markers() {
    let mut state = session()
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    state.pending.retain(|field| {
        !matches!(
            field,
            PendingField::ColumnWidth(..)
                | PendingField::HiddenColumn(..)
                | PendingField::Pin(..)
                | PendingField::ColumnOrder(..)
                | PendingField::View(..)
        )
    });
}

/// Marks a pin/unpin of one column (layout effect only — the generic
/// diff cannot tell a pin from an initializer).
pub fn mark_pin_edit(resource: &str, column: &str) {
    let mut state = session()
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    state
        .pending
        .insert(PendingField::Pin(resource.to_string(), column.to_string()));
}

/// Marks an explicit column reorder (arrow controls), which owns the
/// whole sequence rather than a single key's placement.
pub fn mark_column_order_edit(resource: &str) {
    let mut state = session()
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    state
        .pending
        .insert(PendingField::ColumnOrder(resource.to_string()));
}

/// Marks an explicit view selection for one resource; entry initializers
/// that write the `grid` default do not.
pub fn mark_view_edit(resource: &str) {
    let mut state = session()
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    state
        .pending
        .insert(PendingField::View(resource.to_string()));
}

/// Drops a column-width marker this session no longer wants to own: a
/// pin's fallback width is written into the saved layout but must never
/// claim resize ownership over a width another tab saves later. An
/// explicit resize made before the pin keeps its marker.
pub fn clear_column_width_marker(resource: &str, column: &str) {
    let mut state = session()
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    state.pending.remove(&PendingField::ColumnWidth(
        resource.to_string(),
        column.to_string(),
    ));
}

/// Whether two layout entries are the same layout identity: same
/// columns, order, pins and hidden set — ignoring widths (the field under
/// edit) and the view (a view change is a sibling pending edit, not a
/// replacement of the layout a deferred resize was made against).
fn same_layout_identity(a: &ResourceUiConfig, b: &ResourceUiConfig) -> bool {
    let mut a = a.clone();
    let mut b = b.clone();
    a.column_widths.clear();
    b.column_widths.clear();
    a.default_view.clear();
    b.default_view.clear();
    a == b
}

/// Fields with a locally edited, storage-rejected value (the `pending`
/// set) keep the session's value; every other field takes the stored
/// record (fresh writes from other tabs, adopted values). Pure so the
/// merge rule is testable without a browser.
fn merge_unsaved(
    session: &WorkspacePreferences,
    last_persisted: &WorkspacePreferences,
    mut stored: WorkspacePreferences,
    pending: &HashSet<PendingField>,
) -> WorkspacePreferences {
    macro_rules! keep_pending {
        ($(($field:ident, $variant:ident)),+ $(,)?) => {
            $(if pending.contains(&PendingField::$variant) {
                stored.$field = session.$field.clone();
            })+
        };
    }
    keep_pending!(
        (dark_mode, DarkMode),
        (accent_color, AccentColor),
        (density, Density),
        (mutation_mode, MutationMode),
        (enable_realtime_sse, RealtimeSse),
        (enable_sound_effects, SoundEffects),
        (locale, Locale),
        (theme_mode, ThemeMode),
        (theme_radius_px, ThemeRadius),
        (theme_font_scale_pct, ThemeFontScale),
        (theme_preset, ThemePreset),
    );
    if pending.contains(&PendingField::ThemeMode) {
        // `dark_mode` follows the mode the session just chose.
        stored.dark_mode = session.dark_mode;
    }
    // The config map merges per resource and per field: a locally unsaved
    // edit to one resource must not claim entries (or fields) another tab
    // saved since.
    let column_edits_pending = pending.iter().any(|field| {
        matches!(
            field,
            PendingField::ColumnWidth(..)
                | PendingField::HiddenColumn(..)
                | PendingField::Pin(..)
                | PendingField::ColumnOrder(..)
                | PendingField::View(..)
        )
    });
    if session.resource_configs != last_persisted.resource_configs || column_edits_pending {
        stored.resource_configs = merge_resource_configs(
            &session.resource_configs,
            &last_persisted.resource_configs,
            &stored.resource_configs,
            pending,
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
    pending: &HashSet<PendingField>,
) -> HashMap<String, ResourceUiConfig> {
    let mut merged = stored.clone();
    for (resource, session_config) in session {
        let last_config = last_persisted.get(resource);
        let resource_pending = pending.iter().any(|field| {
            matches!(
                field,
                PendingField::ColumnWidth(r, _)
                    | PendingField::HiddenColumn(r, _)
                    | PendingField::Pin(r, _)
                    | PendingField::ColumnOrder(r)
                    | PendingField::View(r)
                    if r == resource
            )
        });
        if Some(session_config) == last_config && !resource_pending {
            continue; // not edited locally — the stored entry stands
        }
        match merged.get_mut(resource) {
            Some(stored_config) => {
                *stored_config = merge_resource_config(
                    session_config,
                    last_config,
                    stored_config,
                    pending,
                    resource,
                );
            }
            None if last_persisted.contains_key(resource) => {
                // Storage had this entry and no longer does (a Reset in
                // another tab landed after our failed save): rebuild it
                // from defaults and overlay only the fields that edit
                // actually owns — the failed operation's untouched widths
                // and pins must not be replayed over the reset.
                let base = ResourceUiConfig {
                    resource_name: session_config.resource_name.clone(),
                    ..ResourceUiConfig::default()
                };
                merged.insert(
                    resource.clone(),
                    merge_resource_config(session_config, last_config, &base, pending, resource),
                );
            }
            None => {
                // A genuinely new local entry (never in storage): keep it
                // whole.
                merged.insert(resource.clone(), session_config.clone());
            }
        }
    }
    // Entries the baseline had and the session no longer does were deleted
    // locally (a Reset whose write failed): the deletion is unsaved and
    // must survive the next commit — but only while storage still holds
    // exactly the entry the deletion targeted. An entry that changed since
    // is a successor layout created after the Reset; it stays.
    for (resource, last_config) in last_persisted {
        if session.contains_key(resource) {
            continue;
        }
        if stored.get(resource) == Some(last_config) {
            merged.remove(resource);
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
    pending: &HashSet<PendingField>,
    resource: &str,
) -> ResourceUiConfig {
    let last = last_persisted.cloned().unwrap_or_default();
    let mut merged = stored.clone();
    if session.resource_name != last.resource_name {
        merged.resource_name = session.resource_name.clone();
    }
    // Hidden membership merges per column: only columns this session
    // explicitly hid or showed (still pending) take the session's
    // membership; every other column follows storage.
    let mut hidden = stored.hidden_columns.clone();
    for column in session
        .hidden_columns
        .iter()
        .chain(last.hidden_columns.iter())
        .chain(pending.iter().filter_map(|field| match field {
            PendingField::HiddenColumn(r, c) if r == resource => Some(c),
            _ => None,
        }))
    {
        let owned = pending.iter().any(|field| {
            matches!(field, PendingField::HiddenColumn(r, c) if r == resource && c == column)
        });
        if !owned {
            continue;
        }
        let should_be_hidden = session.hidden_columns.contains(column);
        if should_be_hidden && !hidden.contains(column) {
            hidden.push(column.clone());
        } else if !should_be_hidden {
            hidden.retain(|existing| existing != column);
        }
    }
    merged.hidden_columns = hidden;
    // Column order: an explicit reorder owns the whole sequence; a pin
    // only replays its own key's placement onto storage's order, so the
    // retry of a rejected pin cannot undo another tab's reorder of
    // untouched columns.
    if pending.contains(&PendingField::ColumnOrder(resource.to_string())) {
        // The marker — not a value diff — carries the intent: an arrow
        // move and its inverse still replay the explicit final choice,
        // even though it equals the baseline.
        merged.column_order = session.column_order.clone();
    } else {
        // Replay in the session's own pin order so the saved placement
        // never depends on HashSet iteration order: pin A then B must
        // place A before B regardless of how the markers come back.
        for column in &session.pinned_columns {
            let marked = pending.iter().any(
                |field| matches!(field, PendingField::Pin(r, c) if r == resource && c == column),
            );
            if !marked {
                continue;
            }
            if let Some(at) = session.column_order.iter().position(|key| key == column) {
                merged.column_order.retain(|key| key != column);
                let at = at.min(merged.column_order.len());
                merged.column_order.insert(at, column.clone());
            }
        }
    }
    // View: only an explicit selection at the view selector replaces the
    // stored view — a layout edit that created the entry with the `grid`
    // default never claims an existing entry's view.
    if pending.contains(&PendingField::View(resource.to_string())) {
        // Marker-driven like the order: a Grid → Kanban → Grid round trip
        // that both failed still owns the final Grid choice.
        merged.default_view = session.default_view.clone();
    }
    // Column widths merge per column: only columns this tab edited (still
    // pending) keep the session value; every other column follows storage,
    // so a stale mounted snapshot never clobbers a width another tab saved.
    // Epoch guard, computed once per resource: the marker may only
    // replay onto the layout it was made against. Ordinary external
    // *width* edits (any columns) are still retried, but if storage's
    // entry differs in any non-width field — a Reset reverting
    // view/order/pins/hidden, a successor write — the layout was replaced
    // and the deferred resize must not land on it.
    let same_layout = same_layout_identity(&last, stored);
    let mut widths = stored.column_widths.clone();
    if same_layout {
        for (column, width) in &session.column_widths {
            let owned = pending.iter().any(|field| {
                matches!(field, PendingField::ColumnWidth(r, c) if r == resource && c == column)
            });
            if owned {
                widths.insert(column.clone(), *width);
            }
        }
    }
    // A locally added pin's width is a fallback, not an ownership claim:
    // a width another tab saved for the column wins; only a target that
    // has no width for it (a Reset elsewhere) receives the pinner's value.
    for pin in session
        .pinned_columns
        .iter()
        .chain(last.pinned_columns.iter())
    {
        let added = session.pinned_columns.contains(pin) && !last.pinned_columns.contains(pin);
        if added && !widths.contains_key(pin) {
            if let Some(width) = session.column_widths.get(pin) {
                widths.insert(pin.clone(), *width);
            }
        }
    }
    merged.column_widths = widths;
    // Pins merge per column: only pins this session actually changed take
    // the session's membership; every other pin follows storage, so a
    // rejected pin never strips another tab's pin choice.
    // Pins replay per column from the explicit markers: membership takes
    // this session's value (pin or unpin), and every unmarked pin follows
    // storage — so a rejected unpin against an originally-unpinned
    // baseline is still retried, and another tab's pin survives.
    let mut pins = stored.pinned_columns.clone();
    // Removals first (order-independent)…
    for (pending_resource, column) in pending.iter().filter_map(|field| match field {
        PendingField::Pin(r, c) => Some((r, c)),
        _ => None,
    }) {
        if pending_resource != resource || session.pinned_columns.contains(column) {
            continue;
        }
        pins.retain(|existing| existing != column);
    }
    // …then additions in the session's own pin order, so replaying two
    // rejected pins keeps Name before Status instead of HashSet order.
    for pin in &session.pinned_columns {
        let marked = pending
            .iter()
            .any(|field| matches!(field, PendingField::Pin(r, c) if r == resource && c == pin));
        if marked && !pins.contains(pin) {
            pins.push(pin.clone());
        }
    }
    merged.pinned_columns = pins;
    merged
}

/// The freshest record to build a commit on: the stored copy captures writes
/// from other tabs (a grid saving a column layout while Settings is open),
/// locally unsaved session fields are merged back on top, and when storage
/// is unavailable or unreadable the session copy keeps the live choices
/// instead of resetting them.
pub fn commit_base() -> WorkspacePreferences {
    let mut state = session()
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    reconcile_into(&mut state, read_stored())
}

/// Reconcile `state` against one storage read: cancel an observed
/// removal, retire superseded widths, rebase the baseline, advance the
/// working copy — returning the record the session now builds on.
/// Split out of [`commit_base`] so [`commit_base_if_changed`] can plan
/// the same reconciliation on a clone and install it only when a write
/// follows.
fn reconcile_into(state: &mut SessionState, stored: StoredState) -> WorkspacePreferences {
    let stored = match stored {
        // Unreadable storage: build on the session copy (round-2 finding)
        // rather than resetting to defaults.
        StoredState::Unavailable => return state.current.clone(),
        // Key cleared (or never written): the fresh record is defaults, so
        // a live tab's save cannot replay unrelated preferences over a
        // clear. Removal of a record this session *observed* cancels the
        // deferred edits targeted at it — otherwise the next successful
        // save would recreate the key with those stale values — while a
        // rejected first-run edit (the key never existed) still stands.
        StoredState::Absent => {
            if std::mem::take(&mut state.record_seen) {
                state.pending.clear();
                state.current = WorkspacePreferences::default();
                state.last_persisted = WorkspacePreferences::default();
            }
            WorkspacePreferences::default()
        }
        StoredState::Record(record) => {
            state.record_seen = true;
            record
        }
    };
    // A deferred width whose layout guard would reject it is superseded:
    // storage replaced the layout the edit was made against. Compare the
    // same baseline the width merge guards against — `last_persisted`,
    // not the working copy — so a *local* edit (a hide still pending on
    // this tab) never reads as an external replacement, and compute the
    // comparison once per resource rather than once per pending marker.
    let superseded_widths: std::collections::HashMap<String, bool> = state
        .pending
        .iter()
        .filter_map(|field| match field {
            PendingField::ColumnWidth(resource, _) => Some(resource.as_str()),
            _ => None,
        })
        .map(|resource| {
            let guarded = match state
                .last_persisted
                .resource_configs
                .get(resource)
                .zip(stored.resource_configs.get(resource))
            {
                Some((baseline, fresh)) => same_layout_identity(baseline, fresh),
                // Storage has no entry at all: that is not evidence the
                // layout was replaced — a resize made after a Reset stays
                // eligible for retry (the merge creates the entry from
                // the session's pending state).
                None => true,
            };
            (resource.to_string(), guarded)
        })
        .collect();
    let SessionState { pending, .. } = &mut *state;
    pending.retain(|field| match field {
        PendingField::ColumnWidth(resource, _) => superseded_widths
            .get(resource.as_str())
            .copied()
            .unwrap_or(false),
        _ => true,
    });
    let merged = merge_unsaved(
        &state.current,
        &state.last_persisted,
        stored.clone(),
        &state.pending,
    );
    // Rebase the baseline onto what storage actually holds for every field
    // that was not locally edited: an adopted value is clean, not a local
    // edit, and must not later block a newer write from another tab. The
    // working copy becomes the merged record so the next commit builds on
    // it rather than on pre-merge values.
    state.last_persisted = rebase_persisted(
        &state.current,
        &state.last_persisted,
        &stored,
        &state.pending,
    );
    state.current = merged.clone();
    merged
}

/// Reconcile against ONE storage read and build the candidate from that
/// same snapshot: the reconciled session (retirements, rebases, the
/// observation latch) is installed only when the candidate differs —
/// only when the handler will actually attempt the write. A no-op
/// action therefore reads storage without consuming a pending edit it
/// did not write, and the probe/reconcile double-read race closes: one
/// read serves both the decision and the write.
///
/// Returns `(base, next, extra)` when a write should be attempted;
/// `extra` carries caller-side values the builder computed alongside
/// the record (pin deltas, order flags).
pub fn commit_base_if_changed<T>(
    build: impl FnOnce(&WorkspacePreferences) -> (WorkspacePreferences, T),
) -> Option<(WorkspacePreferences, WorkspacePreferences, T)> {
    let mut state = session()
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    // Plan on a clone: nothing is installed unless a write follows.
    let mut planned = state.clone();
    let base = reconcile_into(&mut planned, read_stored());
    let (next, extra) = build(&base);
    if next == base {
        return None;
    }
    *state = planned;
    Some((base, next, extra))
}

/// The freshest record WITHOUT reconciling the session: no deferred edit
/// is retired, no baseline is rebased, no working copy is advanced.
/// Read-only consumers — the theme export, an import that may still fail
/// validation — must not consume a pending resize just because they
/// looked at the record; only a real save reconciles. The one thing a
/// read does record is the observation itself: seeing a valid record
/// latches `record_seen`, so a later removal is recognised as an
/// observed removal (and its deferred edits cancelled by the next
/// save) rather than as a key that never existed.
pub fn observe_base() -> WorkspacePreferences {
    let mut state = session()
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let stored = read_stored();
    if let StoredState::Record(_) = &stored {
        state.record_seen = true;
    }
    observe_from(stored, &state)
}

/// [`observe_base`] against an explicit storage read, kept separate so
/// the pure merge (and the no-mutation contract) is testable without a
/// browser. Takes the session by shared reference: nothing here can
/// retire a marker or advance a baseline by construction.
fn observe_from(stored: StoredState, state: &SessionState) -> WorkspacePreferences {
    match stored {
        StoredState::Unavailable => state.current.clone(),
        StoredState::Absent if state.record_seen => {
            // The record this session observed was removed by someone
            // else: show what a save would reset to — plain defaults —
            // without overlaying rejected edits the next real save will
            // cancel. (Markers are left alone: only a save cancels them.)
            WorkspacePreferences::default()
        }
        StoredState::Absent => {
            // The key never existed: first-run edits still merge over
            // defaults so the read shows what a save would write.
            merge_unsaved(
                &state.current,
                &state.last_persisted,
                WorkspacePreferences::default(),
                &state.pending,
            )
        }
        StoredState::Record(record) => merge_unsaved(
            &state.current,
            &state.last_persisted,
            record,
            &state.pending,
        ),
    }
}

/// A fresh baseline for [`commit_base`]: storage's record, except for
/// fields with locally unsaved changes (they keep their previous baseline
/// so the merge still recognises them as unsaved).
fn rebase_persisted(
    current: &WorkspacePreferences,
    last_persisted: &WorkspacePreferences,
    stored: &WorkspacePreferences,
    pending: &HashSet<PendingField>,
) -> WorkspacePreferences {
    let mut rebased = stored.clone();
    macro_rules! keep_pending_baseline {
        ($(($field:ident, $variant:ident)),+ $(,)?) => {
            $(if pending.contains(&PendingField::$variant) {
                rebased.$field = last_persisted.$field.clone();
            })+
        };
    }
    keep_pending_baseline!(
        (dark_mode, DarkMode),
        (accent_color, AccentColor),
        (density, Density),
        (mutation_mode, MutationMode),
        (enable_realtime_sse, RealtimeSse),
        (enable_sound_effects, SoundEffects),
        (locale, Locale),
        (theme_mode, ThemeMode),
        (theme_radius_px, ThemeRadius),
        (theme_font_scale_pct, ThemeFontScale),
        (theme_preset, ThemePreset),
    );
    if pending.contains(&PendingField::ThemeMode) {
        rebased.dark_mode = last_persisted.dark_mode;
    }
    let column_edits_pending = pending.iter().any(|field| {
        matches!(
            field,
            PendingField::ColumnWidth(..)
                | PendingField::HiddenColumn(..)
                | PendingField::Pin(..)
                | PendingField::ColumnOrder(..)
                | PendingField::View(..)
        )
    });
    if current.resource_configs != last_persisted.resource_configs || column_edits_pending {
        rebased.resource_configs = rebase_resource_configs(
            &current.resource_configs,
            &last_persisted.resource_configs,
            &stored.resource_configs,
            pending,
        );
    }
    rebased
}

fn rebase_resource_configs(
    current: &HashMap<String, ResourceUiConfig>,
    last_persisted: &HashMap<String, ResourceUiConfig>,
    stored: &HashMap<String, ResourceUiConfig>,
    pending: &HashSet<PendingField>,
) -> HashMap<String, ResourceUiConfig> {
    let mut rebased = stored.clone();
    for (resource, last_config) in last_persisted {
        let resource_pending = pending.iter().any(|field| {
            matches!(
                field,
                PendingField::ColumnWidth(r, _)
                    | PendingField::HiddenColumn(r, _)
                    | PendingField::Pin(r, _)
                    | PendingField::ColumnOrder(r)
                    | PendingField::View(r)
                    if r == resource
            )
        });
        let dirty = current.get(resource) != Some(last_config);
        if !dirty && !resource_pending {
            continue; // clean entry: storage's version is the baseline
        }
        match current.get(resource) {
            Some(current_config) => {
                let stored_config = stored.get(resource);
                rebased.insert(
                    resource.clone(),
                    rebase_resource_config(
                        current_config,
                        last_config,
                        stored_config,
                        pending,
                        resource,
                    ),
                );
            }
            None => {
                // Locally deleted but unsaved: keep the old entry as the
                // baseline only while storage still holds exactly the
                // targeted layout. A successor (the entry changed since)
                // supersedes the deletion and stays the clean baseline —
                // it is already in `rebased` from the stored clone — and an
                // entry storage no longer has needs no baseline.
                if stored.get(resource) == Some(last_config) {
                    rebased.insert(resource.clone(), last_config.clone());
                }
            }
        }
    }
    // Entries only the session has are unsaved additions — they are not in
    // `stored`, so cloning `stored` already left them out of the baseline.
    rebased
}

fn rebase_resource_config(
    current: &ResourceUiConfig,
    last_persisted: &ResourceUiConfig,
    stored: Option<&ResourceUiConfig>,
    pending: &HashSet<PendingField>,
    resource: &str,
) -> ResourceUiConfig {
    // When storage no longer has the entry (a Reset elsewhere), the clean
    // part of the baseline rebuilds from the same defaults the merge
    // adopts — only fields with pending edits retain the old baseline.
    let mut rebased = stored.cloned().unwrap_or_else(|| ResourceUiConfig {
        resource_name: current.resource_name.clone(),
        ..ResourceUiConfig::default()
    });
    macro_rules! keep_unsaved_baseline {
        ($($field:ident),+ $(,)?) => {
            $(if current.$field != last_persisted.$field {
                rebased.$field = last_persisted.$field.clone();
            })+
        };
    }
    keep_unsaved_baseline!(resource_name, column_order, default_view,);
    // Pins: membership replays from the explicit markers at merge time;
    // unmarked pins follow storage here (the baseline for a marked pin is
    // irrelevant — the marker, not a value diff, drives the merge).
    // Pending hides keep their old baseline membership (still unsaved);
    // every other column follows storage — or the defaults adopted after
    // a Reset.
    let mut hidden = rebased.hidden_columns.clone();
    for column in current
        .hidden_columns
        .iter()
        .chain(last_persisted.hidden_columns.iter())
        .chain(pending.iter().filter_map(|field| match field {
            PendingField::HiddenColumn(r, c) if r == resource => Some(c),
            _ => None,
        }))
    {
        let owned = pending.iter().any(|field| {
            matches!(field, PendingField::HiddenColumn(r, c) if r == resource && c == column)
        });
        if !owned {
            continue;
        }
        let should_be_hidden = last_persisted.hidden_columns.contains(column);
        if should_be_hidden && !hidden.contains(column) {
            hidden.push(column.clone());
        } else if !should_be_hidden {
            hidden.retain(|existing| existing != column);
        }
    }
    rebased.hidden_columns = hidden;
    // Pending widths keep their old baseline (still unsaved); every other
    // column follows storage — or the defaults adopted after a Reset.
    let mut widths = rebased.column_widths.clone();
    for (column, width) in &last_persisted.column_widths {
        let owned = pending.iter().any(|field| {
            matches!(field, PendingField::ColumnWidth(r, c) if r == resource && c == column)
        });
        if owned {
            widths.insert(column.clone(), *width);
        }
    }
    rebased.column_widths = widths;
    rebased
}

pub fn load_preferences() -> WorkspacePreferences {
    match read_stored() {
        StoredState::Record(record) => {
            with_session(|state| state.record_seen = true);
            record
        }
        // Storage could not be read (private/blocked mode): the session
        // copy is the best record of what this page accepted — a grid
        // effect that loads, tweaks one field and persists must not reset
        // the accepted theme.
        StoredState::Unavailable => current_preferences(),
        // The key is genuinely absent (first run or cleared): defaults —
        // a live tab's working copy must not outlive a clear.
        StoredState::Absent => WorkspacePreferences::default(),
    }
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
        with_session(|state| {
            state.last_persisted = preferences.clone();
            state.record_seen = true;
            // The write carried every pending edit — storage accepted them.
            state.pending.clear();
        });
    }
    saved
}

pub fn clear_preferences() {
    with_session(|state| {
        state.current = WorkspacePreferences::default();
        state.last_persisted = WorkspacePreferences::default();
        state.pending.clear();
        state.record_seen = false;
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
    fn an_unchanged_candidate_installs_no_reconciliation() {
        // A no-op action must not consume a pending edit it did not
        // write: an unchanged candidate returns None and installs
        // nothing — the marker stays eligible for the real save.
        let marker = HashSet::from([PendingField::ColumnWidth(
            "customers".to_string(),
            "email".to_string(),
        )]);
        with_session(|state| {
            state.pending = marker.clone();
            state.current = WorkspacePreferences::default();
            state.last_persisted = WorkspacePreferences::default();
            state.record_seen = false;
        });

        let planned = commit_base_if_changed(|base| (base.clone(), ()));

        assert!(planned.is_none());
        with_session(|state| assert_eq!(state.pending, marker));
    }

    #[test]
    fn observe_from_never_reconciles_the_session() {
        // Export and a possibly-invalid import read through observe_base:
        // the stored record must be visible, while every deferred edit
        // and both baselines stay exactly as they were — only a real
        // save may retire a marker.
        let baseline = WorkspacePreferences {
            locale: "en-US".to_string(),
            theme_preset: "material".to_string(),
            ..WorkspacePreferences::default()
        };
        let state = SessionState {
            current: baseline.clone(),
            last_persisted: baseline.clone(),
            pending: HashSet::from([PendingField::ColumnWidth(
                "customers".to_string(),
                "email".to_string(),
            )]),
            record_seen: true,
            applied: None,
            accent_override: None,
        };
        let before = (
            state.current.clone(),
            state.last_persisted.clone(),
            state.pending.clone(),
        );
        let stored = WorkspacePreferences {
            locale: "de-DE".to_string(),
            ..WorkspacePreferences::default()
        };

        let observed = observe_from(StoredState::Record(stored), &state);

        // Fresh from storage…
        assert_eq!(observed.locale, "de-DE");
        // …session untouched: nothing retired, nothing rebased.
        assert_eq!(
            (
                state.current.clone(),
                state.last_persisted.clone(),
                state.pending.clone()
            ),
            before
        );
        assert!(state.pending.contains(&PendingField::ColumnWidth(
            "customers".to_string(),
            "email".to_string(),
        )));
    }

    #[test]
    fn observe_from_shows_defaults_after_an_observed_removal() {
        // Another tab removed the record this session saw: the read-only
        // path must show plain defaults — not overlay a rejected edit —
        // while leaving the marker for the next real save to cancel.
        let edited = WorkspacePreferences {
            theme_radius_px: 14,
            ..WorkspacePreferences::default()
        };
        let marker = HashSet::from([PendingField::ColumnWidth(
            "customers".to_string(),
            "email".to_string(),
        )]);
        let state = SessionState {
            current: edited.clone(),
            last_persisted: edited.clone(),
            pending: marker.clone(),
            record_seen: true,
            applied: None,
            accent_override: None,
        };

        let observed = observe_from(StoredState::Absent, &state);

        assert_eq!(observed, WorkspacePreferences::default());
        assert!(state.pending.contains(&PendingField::ColumnWidth(
            "customers".to_string(),
            "email".to_string(),
        )));

        // A key that never existed still merges first-run edits: the
        // radius differs from its (never-accepted) baseline, so the
        // session's value rides over the defaults.
        let first_run = SessionState {
            current: edited,
            last_persisted: WorkspacePreferences::default(),
            pending: marker
                .into_iter()
                .chain([PendingField::ThemeRadius])
                .collect(),
            record_seen: false,
            applied: None,
            accent_override: None,
        };
        let observed = observe_from(StoredState::Absent, &first_run);
        assert_eq!(observed.theme_radius_px, 14);
    }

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

        // Applying a record registers it as the theme the page shows —
        // what the prefers-color-scheme watcher re-applies — independently
        // of the working copy (native tests have no DOM: the class/token
        // writes no-op, the registration still runs).
        let applied = WorkspacePreferences {
            theme_mode: "system".to_string(),
            theme_preset: "material".to_string(),
            ..WorkspacePreferences::default()
        };
        crate::theme::apply_preferences(&applied);
        let (applied_mode, applied_record) =
            applied_theme().expect("apply registers the applied theme");
        assert_eq!(applied_mode, "system");
        assert_eq!(
            applied_record.preset,
            admin_core::theme::SurfacePreset::Material
        );

        // A later record that only adopts storage (a grid save) must not
        // re-point the watcher away from the applied theme.
        let mut grid_save = current_preferences();
        grid_save.theme_mode = "light".to_string();
        grid_save.theme_preset = "shadcn".to_string();
        remember_preferences(&grid_save);
        assert_eq!(current_preferences().theme_mode(), ThemeMode::Light);
        let (applied_mode, _) = applied_theme().expect("applied theme survives a grid save");
        assert_eq!(applied_mode, "system");
    }

    #[test]
    fn rebase_marks_adopted_fields_clean_and_keeps_unsaved_baselines() {
        let last = WorkspacePreferences {
            density: GridDensity::Compact,
            locale: "en-US".to_string(),
            theme_mode: "system".to_string(),
            ..WorkspacePreferences::default()
        };
        // The working copy has an unsaved density edit and has adopted a
        // locale and theme another tab saved (both still clean here).
        let current = WorkspacePreferences {
            density: GridDensity::Comfortable,
            locale: "en-US".to_string(),
            theme_mode: "system".to_string(),
            ..WorkspacePreferences::default()
        };
        let stored = WorkspacePreferences {
            density: GridDensity::Compact,
            locale: "de-DE".to_string(),
            theme_mode: "light".to_string(),
            theme_preset: "shadcn".to_string(),
            ..WorkspacePreferences::default()
        };

        let pending = HashSet::from([PendingField::Density]);
        let rebased = rebase_persisted(&current, &last, &stored, &pending);
        // Adopted fields are clean: the baseline follows storage, so they
        // will never block a newer external write.
        assert_eq!(rebased.locale, "de-DE");
        assert_eq!(rebased.theme_mode, "light");
        assert_eq!(rebased.theme_preset, "shadcn");
        // The locally unsaved field keeps its old baseline so the next
        // merge still recognises it as unsaved.
        assert_eq!(rebased.density, GridDensity::Compact);
        assert_ne!(rebased.density, current.density);
    }

    #[test]
    fn locally_deleted_config_entries_stay_deleted() {
        let entry = |name: &str| ResourceUiConfig {
            resource_name: name.to_string(),
            ..ResourceUiConfig::default()
        };
        let last = WorkspacePreferences {
            resource_configs: HashMap::from([
                ("customers".to_string(), entry("customers")),
                ("orders".to_string(), entry("orders")),
            ]),
            ..WorkspacePreferences::default()
        };
        // Reset cleared the map but its write failed: only customers is
        // left in the session — orders was deleted locally.
        let session = WorkspacePreferences {
            resource_configs: HashMap::from([("customers".to_string(), entry("customers"))]),
            ..WorkspacePreferences::default()
        };
        // Storage still holds both entries plus one another tab added.
        let mut stored = last.clone();
        stored
            .resource_configs
            .insert("invoices".to_string(), entry("invoices"));

        let merged = merge_unsaved(&session, &last, stored, &HashSet::new());
        assert!(!merged.resource_configs.contains_key("orders"));
        assert!(merged.resource_configs.contains_key("invoices"));
        assert!(merged.resource_configs.contains_key("customers"));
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

        let pending = HashSet::from([
            PendingField::ThemeMode,
            PendingField::ThemePreset,
            PendingField::ThemeRadius,
        ]);
        let merged = merge_unsaved(&session, &last, stored, &pending);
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
        let merged = merge_unsaved(&clean_session, &clean_session, external, &HashSet::new());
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

        let pending = HashSet::from([PendingField::HiddenColumn(
            "customers".to_string(),
            "secret".to_string(),
        )]);
        let merged = merge_unsaved(&session, &last, stored, &pending);
        let customers = &merged.resource_configs["customers"];
        // Locally unsaved field wins…
        assert_eq!(customers.hidden_columns, vec!["note", "secret"]);
        // …but the clean field keeps the external write (field boundary).
        assert_eq!(customers.column_widths["name"], 300);
        // An untouched resource keeps the external entry (resource boundary).
        assert_eq!(merged.resource_configs["orders"].column_widths["id"], 200);
    }

    #[test]
    fn stored_reads_distinguish_absent_keys_from_records() {
        // A cleared key (Absent) must not be conflated with storage that
        // could not be read (Unavailable): only the latter falls back to
        // the session copy.
        assert!(matches!(classify_stored(None), StoredState::Absent));
        let json = serde_json::to_string(&WorkspacePreferences::default()).unwrap();
        assert!(matches!(
            classify_stored(Some(json)),
            StoredState::Record(_)
        ));
        assert!(matches!(
            classify_stored(Some("{not json".to_string())),
            StoredState::Absent
        ));
    }

    #[test]
    fn failed_save_after_external_reset_replays_only_the_unsaved_fields() {
        let entry = |hidden: &[&str], width: u32| ResourceUiConfig {
            resource_name: "customers".to_string(),
            hidden_columns: hidden.iter().map(|s| s.to_string()).collect(),
            column_widths: HashMap::from([("name".to_string(), width)]),
            pinned_columns: vec!["id".to_string()],
            ..ResourceUiConfig::default()
        };
        let last = WorkspacePreferences {
            resource_configs: HashMap::from([("customers".to_string(), entry(&["note"], 100))]),
            ..WorkspacePreferences::default()
        };
        // A Customers hidden-columns edit failed while storage still held
        // the full entry…
        let session = WorkspacePreferences {
            resource_configs: HashMap::from([(
                "customers".to_string(),
                entry(&["note", "secret"], 100),
            )]),
            ..WorkspacePreferences::default()
        };
        // …then another tab reset preferences: the entry is gone from
        // storage entirely.
        let stored = WorkspacePreferences::default();

        let pending = HashSet::from([PendingField::HiddenColumn(
            "customers".to_string(),
            "secret".to_string(),
        )]);
        let merged = merge_unsaved(&session, &last, stored, &pending);
        let customers = &merged.resource_configs["customers"];
        // The column the failed edit actually owns survives — the other,
        // untouched one is clean and rebuilds from defaults with widths
        // and pins.
        assert_eq!(customers.hidden_columns, vec!["secret"]);
        // …but its untouched widths and pins are not replayed over the
        // reset — they rebuild from defaults.
        assert!(customers.column_widths.is_empty());
        assert!(customers.pinned_columns.is_empty());
        assert_eq!(customers.resource_name, "customers");
    }

    #[test]
    fn a_rejected_revert_stays_pending_over_a_newer_external_value() {
        // Radius 8 → 14 failed, another tab saved 16, the user picks 8
        // again and that write fails too: `current == last_persisted`, so
        // value comparison sees nothing to protect — only the pending set
        // keeps the rejected edit owning the field.
        let current = WorkspacePreferences {
            theme_radius_px: 8,
            ..WorkspacePreferences::default()
        };
        let last = WorkspacePreferences {
            theme_radius_px: 8,
            ..WorkspacePreferences::default()
        };
        let stored = WorkspacePreferences {
            theme_radius_px: 16,
            ..WorkspacePreferences::default()
        };

        let pending = HashSet::from([PendingField::ThemeRadius]);
        let merged = merge_unsaved(&current, &last, stored.clone(), &pending);
        assert_eq!(merged.theme_radius_px, 8);

        // A tab that never edited the radius adopts the external value.
        let merged = merge_unsaved(&current, &last, stored, &HashSet::new());
        assert_eq!(merged.theme_radius_px, 16);
    }

    #[test]
    fn width_edits_are_pending_per_column() {
        // Tab A resized Name (pending) while its mounted snapshot still
        // holds the old Status width: Status must follow storage, Name must
        // keep the pending edit.
        let pending = HashSet::from([PendingField::ColumnWidth(
            "customers".to_string(),
            "name".to_string(),
        )]);
        let config = |name: u32, status: u32| ResourceUiConfig {
            resource_name: "customers".to_string(),
            column_widths: HashMap::from([
                ("name".to_string(), name),
                ("status".to_string(), status),
            ]),
            ..ResourceUiConfig::default()
        };
        let session = WorkspacePreferences {
            resource_configs: HashMap::from([("customers".to_string(), config(140, 100))]),
            ..WorkspacePreferences::default()
        };
        let last = WorkspacePreferences {
            resource_configs: HashMap::from([("customers".to_string(), config(100, 160))]),
            ..WorkspacePreferences::default()
        };
        let stored = WorkspacePreferences {
            resource_configs: HashMap::from([("customers".to_string(), config(100, 200))]),
            ..WorkspacePreferences::default()
        };

        let merged = merge_unsaved(&session, &last, stored, &pending);
        let customers = &merged.resource_configs["customers"];
        assert_eq!(customers.column_widths["name"], 140);
        assert_eq!(customers.column_widths["status"], 200);
    }

    #[test]
    fn a_pending_deletion_does_not_remove_a_successor_layout() {
        // Reset failed in this tab; another tab reset and then saved a
        // fresh layout under the same resource name. The pending deletion
        // targets the old entry — the successor stays.
        let entry = |width: u32| ResourceUiConfig {
            resource_name: "orders".to_string(),
            column_widths: HashMap::from([("id".to_string(), width)]),
            ..ResourceUiConfig::default()
        };
        let last = WorkspacePreferences {
            resource_configs: HashMap::from([("orders".to_string(), entry(80))]),
            ..WorkspacePreferences::default()
        };
        let session = WorkspacePreferences::default(); // Reset cleared it here
        let stored = WorkspacePreferences {
            resource_configs: HashMap::from([("orders".to_string(), entry(300))]),
            ..WorkspacePreferences::default()
        };

        let merged = merge_unsaved(&session, &last, stored, &HashSet::new());
        assert_eq!(
            merged.resource_configs["orders"].column_widths["id"], 300,
            "a layout saved after the Reset is a successor, not the deletion target"
        );
    }

    #[test]
    fn pending_widths_survive_an_entry_that_equals_the_baseline() {
        // Resize 100 → 140 → back to 100, both writes rejected: the entry
        // now equals `last_persisted`, but the column marker is still set —
        // the resource-level equality check must not skip the per-column
        // merge that keeps the explicit revert over an external width.
        let config = |name: u32| ResourceUiConfig {
            resource_name: "customers".to_string(),
            column_widths: HashMap::from([("name".to_string(), name)]),
            ..ResourceUiConfig::default()
        };
        let session = WorkspacePreferences {
            resource_configs: HashMap::from([("customers".to_string(), config(100))]),
            ..WorkspacePreferences::default()
        };
        let last = session.clone();
        let stored = WorkspacePreferences {
            resource_configs: HashMap::from([("customers".to_string(), config(200))]),
            ..WorkspacePreferences::default()
        };
        let pending = HashSet::from([PendingField::ColumnWidth(
            "customers".to_string(),
            "name".to_string(),
        )]);

        let merged = merge_unsaved(&session, &last, stored, &pending);
        assert_eq!(
            merged.resource_configs["customers"].column_widths["name"], 100,
            "the pending revert keeps ownership even though the entry matches the baseline"
        );
    }

    #[test]
    fn hidden_columns_replay_per_pending_column() {
        // Tab A hid Name (rejected); tab B hid Status. A's next save must
        // apply its own hide on top of B's list, not replace it with the
        // mounted snapshot.
        let config = |hidden: &[&str]| ResourceUiConfig {
            resource_name: "customers".to_string(),
            hidden_columns: hidden.iter().map(|s| s.to_string()).collect(),
            ..ResourceUiConfig::default()
        };
        let session = WorkspacePreferences {
            resource_configs: HashMap::from([("customers".to_string(), config(&["name"]))]),
            ..WorkspacePreferences::default()
        };
        let last = WorkspacePreferences {
            resource_configs: HashMap::from([("customers".to_string(), config(&[]))]),
            ..WorkspacePreferences::default()
        };
        let stored = WorkspacePreferences {
            resource_configs: HashMap::from([("customers".to_string(), config(&["status"]))]),
            ..WorkspacePreferences::default()
        };
        let pending = HashSet::from([PendingField::HiddenColumn(
            "customers".to_string(),
            "name".to_string(),
        )]);

        let merged = merge_unsaved(&session, &last, stored, &pending);
        let mut hidden = merged.resource_configs["customers"].hidden_columns.clone();
        hidden.sort();
        assert_eq!(hidden, vec!["name", "status"]);
    }

    #[test]
    fn defaults_are_serialisable_and_round_trip() {
        let preferences = WorkspacePreferences::default();
        let json = serde_json::to_string(&preferences).unwrap();
        let parsed: WorkspacePreferences = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, preferences);
    }

    #[test]
    fn hidden_only_pending_enters_the_resource_merge() {
        // The outer gate must yield to a hidden-membership marker even when
        // no width marker exists: otherwise another tab's hide is skipped
        // entirely and the pending show/hide never replays.
        let config = |hidden: &[&str]| ResourceUiConfig {
            hidden_columns: hidden.iter().map(|name| name.to_string()).collect(),
            ..Default::default()
        };
        // Session and last-persisted agree (no local config edit), while
        // storage hides `status` and this session holds a pending *show* of
        // it: without the gate the merge never runs and `status` stays
        // hidden, silently discarding the pending edit.
        let session = WorkspacePreferences {
            resource_configs: HashMap::from([("customers".to_string(), config(&[]))]),
            ..Default::default()
        };
        let last = session.clone();
        let mut stored = session.clone();
        stored.resource_configs = HashMap::from([("customers".to_string(), config(&["status"]))]);
        let pending = HashSet::from([PendingField::HiddenColumn(
            "customers".to_string(),
            "status".to_string(),
        )]);
        let merged = merge_unsaved(&session, &last, stored, &pending);
        let customers = &merged.resource_configs["customers"];
        assert_eq!(customers.hidden_columns, Vec::<String>::new());
    }

    #[test]
    fn pins_merge_per_column_so_a_rejected_pin_keeps_the_other_tabs_choice() {
        // Tab A pins `email` (write rejected, so it differs from the
        // baseline); tab B already saved a pin of `email2`. A's unrelated
        // save must retry its own pin without stripping B's.
        let config = |pins: &[&str]| ResourceUiConfig {
            pinned_columns: pins.iter().map(|pin| pin.to_string()).collect(),
            ..Default::default()
        };
        let session = WorkspacePreferences {
            resource_configs: HashMap::from([("customers".to_string(), config(&["email"]))]),
            ..Default::default()
        };
        let last = WorkspacePreferences {
            resource_configs: HashMap::from([("customers".to_string(), config(&[]))]),
            ..Default::default()
        };
        let stored = WorkspacePreferences {
            resource_configs: HashMap::from([("customers".to_string(), config(&["email2"]))]),
            ..Default::default()
        };
        let pending = HashSet::from([PendingField::Pin(
            "customers".to_string(),
            "email".to_string(),
        )]);
        let merged = merge_unsaved(&session, &last, stored, &pending);
        let pins = &merged.resource_configs["customers"].pinned_columns;
        assert!(pins.contains(&"email".to_string()), "{pins:?}");
        assert!(pins.contains(&"email2".to_string()), "{pins:?}");
    }

    #[test]
    fn a_width_marker_replays_only_onto_the_layout_it_was_made_against() {
        let config = |width: u32, view: &str| ResourceUiConfig {
            column_widths: std::iter::once(("email".to_string(), width)).collect(),
            default_view: view.to_string(),
            ..Default::default()
        };
        let pending = HashSet::from([PendingField::ColumnWidth(
            "customers".to_string(),
            "email".to_string(),
        )]);

        // Same layout apart from the edited column: the deferred resize
        // replays (session's 140 over storage's 100).
        let session = WorkspacePreferences {
            resource_configs: HashMap::from([("customers".to_string(), config(140, "grid"))]),
            ..Default::default()
        };
        let last = WorkspacePreferences {
            resource_configs: HashMap::from([("customers".to_string(), config(100, "grid"))]),
            ..Default::default()
        };
        let stored = last.clone();
        let merged = merge_unsaved(&session, &last, stored, &pending);
        assert_eq!(
            merged.resource_configs["customers"].column_widths["email"],
            140
        );

        // A successor layout (the column order changed after a Reset):
        // the deferred resize must not land on it.
        let config_successor = |width: u32, view: &str| ResourceUiConfig {
            column_widths: std::iter::once(("email".to_string(), width)).collect(),
            default_view: view.to_string(),
            column_order: vec!["name".to_string(), "email".to_string()],
            ..Default::default()
        };
        let stored_successor = WorkspacePreferences {
            resource_configs: HashMap::from([(
                "customers".to_string(),
                config_successor(100, "kanban"),
            )]),
            ..Default::default()
        };
        let merged = merge_unsaved(&session, &last, stored_successor, &pending);
        assert_eq!(
            merged.resource_configs["customers"].column_widths["email"],
            100
        );
        assert_eq!(merged.resource_configs["customers"].default_view, "kanban");

        // A view-only change is a sibling edit, not a layout replacement:
        // the resize still carries while the new view follows storage.
        let stored_new_view = WorkspacePreferences {
            resource_configs: HashMap::from([("customers".to_string(), config(100, "kanban"))]),
            ..Default::default()
        };
        let merged = merge_unsaved(&session, &last, stored_new_view, &pending);
        assert_eq!(
            merged.resource_configs["customers"].column_widths["email"],
            140
        );
        assert_eq!(merged.resource_configs["customers"].default_view, "kanban");
    }

    #[test]
    fn an_initializer_never_claims_a_stored_view_but_an_explicit_choice_does() {
        let config = |view: &str| ResourceUiConfig {
            default_view: view.to_string(),
            ..Default::default()
        };
        // A layout-only edit recreated the local entry with the `grid`
        // default; storage holds `kanban` from another tab.
        let session = WorkspacePreferences {
            resource_configs: HashMap::from([("customers".to_string(), config("grid"))]),
            ..Default::default()
        };
        let last = WorkspacePreferences::default();
        let stored = WorkspacePreferences {
            resource_configs: HashMap::from([("customers".to_string(), config("kanban"))]),
            ..Default::default()
        };
        let merged = merge_unsaved(&session, &last, stored.clone(), &HashSet::new());
        assert_eq!(merged.resource_configs["customers"].default_view, "kanban");

        // The view selector's explicit choice does replace it.
        let merged = merge_unsaved(
            &session,
            &last,
            stored,
            &HashSet::from([PendingField::View("customers".to_string())]),
        );
        assert_eq!(merged.resource_configs["customers"].default_view, "grid");
    }

    #[test]
    fn a_rejected_unpin_replays_even_when_the_baseline_was_unpinned() {
        // Tab A's baseline never had the pin; tab B pinned it; A's unpin
        // was rejected. The value diff (session == last) would miss it —
        // the marker carries the intent.
        let pinned = |pins: &[&str]| ResourceUiConfig {
            pinned_columns: pins.iter().map(|pin| pin.to_string()).collect(),
            ..Default::default()
        };
        let session = WorkspacePreferences {
            resource_configs: HashMap::from([("customers".to_string(), pinned(&[]))]),
            ..Default::default()
        };
        let last = session.clone();
        let stored = WorkspacePreferences {
            resource_configs: HashMap::from([("customers".to_string(), pinned(&["email"]))]),
            ..Default::default()
        };
        let pending = HashSet::from([PendingField::Pin(
            "customers".to_string(),
            "email".to_string(),
        )]);
        let merged = merge_unsaved(&session, &last, stored, &pending);
        assert!(merged.resource_configs["customers"]
            .pinned_columns
            .is_empty());
    }

    #[test]
    fn retire_column_markers_drops_layout_edits_and_keeps_the_rest() {
        let mut state = session()
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.pending.clear();
        state.pending.insert(PendingField::ColumnWidth(
            "customers".to_string(),
            "email".to_string(),
        ));
        state.pending.insert(PendingField::HiddenColumn(
            "orders".to_string(),
            "id".into(),
        ));
        state.pending.insert(PendingField::ThemeMode);
        drop(state);

        retire_column_markers();

        let state = session()
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        assert_eq!(state.pending, HashSet::from([PendingField::ThemeMode]));
    }
}
