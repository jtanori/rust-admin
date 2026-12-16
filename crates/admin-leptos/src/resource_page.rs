//! The turnkey `<ResourcePage<T> />` view.
//!
//! One call gives you: live search with a structured DSL, a visual filter
//! builder, saved views, a 100k row virtual grid, inline-editable cells, a
//! Kanban board, a hierarchical tree view, a month calendar view with
//! drag-and-drop rescheduling (when `#[admin(calendar = "...")]` is set), bulk
//! actions, streaming CSV/JSON export, an optimistic slide-over editor with
//! revision history, and audit logging.

use admin_core::aggregation::AggregationKind;
use admin_core::config::{ColumnLayout, GridDensity};
use admin_core::{
    compute_record_diff, AdminResource, AuditAction, AuditStatus, BatchDeleteRequest,
    BatchUpdateRequest, DataProviderExt, ExportFormat, ParsedSmartQuery, RecordId, RecordRevision,
    SavedViewPreset, SharedProvider,
};
use admin_forms::{use_form, FieldErrors, FormContext};
use admin_grid::{
    virtual_data_grid, virtual_tree_grid, DetailRenderer, SelectionController,
    PINNED_DEFAULT_WIDTH_PX,
};
use admin_query::QueryClient;
use admin_ui::{
    load_preferences, load_saved_views_versioned, persist_preferences, persist_saved_views,
    trigger_browser_export, AccessDeniedState, Badge, BadgeVariant, BulkActionToolbar, Button,
    ButtonSize, ButtonVariant, ConfirmDialog, EmptyResourceState, ErrorRetryState,
    FilteredEmptyState, GridSkeleton, Input, ListErrorKind, NotFoundState, SavedViewsBar, Sheet,
    ToastController, ToastVariant, TopLoadingBar, UnauthorizedState, VisualFilterBuilder,
};
use leptos::prelude::*;
use serde::{de::DeserializeOwned, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use crate::auth_context::{AuditController, AuthController};
use crate::calendar_view::calendar_view;
use crate::undo_stack::{UndoCommand, UndoRedoController};
use crate::use_list::{use_list, ListGeneration};

pub trait AdminResourceView: AdminResource + PartialEq + Serialize + DeserializeOwned {
    fn validate(record: &Self) -> Result<(), FieldErrors>;
    fn render_form(form: FormContext<Self>) -> AnyView;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ViewMode {
    Grid,
    Kanban,
    Tree,
    Calendar,
}

impl ViewMode {
    fn storage_key(self) -> &'static str {
        match self {
            ViewMode::Grid => "grid",
            ViewMode::Kanban => "kanban",
            ViewMode::Tree => "tree",
            ViewMode::Calendar => "calendar",
        }
    }

    fn label(self) -> &'static str {
        match self {
            ViewMode::Grid => "Grid",
            ViewMode::Kanban => "Kanban",
            ViewMode::Tree => "Tree",
            ViewMode::Calendar => "Calendar",
        }
    }

    fn from_storage(key: &str, has_kanban: bool, has_calendar: bool) -> Self {
        match key {
            "kanban" if has_kanban => ViewMode::Kanban,
            "tree" => ViewMode::Tree,
            "calendar" if has_calendar => ViewMode::Calendar,
            _ => ViewMode::Grid,
        }
    }

    fn available(has_kanban: bool, has_calendar: bool) -> Vec<Self> {
        let mut modes = vec![ViewMode::Grid];
        if has_kanban {
            modes.push(ViewMode::Kanban);
        }
        modes.push(ViewMode::Tree);
        if has_calendar {
            modes.push(ViewMode::Calendar);
        }
        modes
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BodyState {
    Error(ListErrorKind),
    /// `(visible_columns, row_height_px)`.
    Loading(usize, u32),
    Empty,
    FilteredEmpty,
    Content(ViewMode),
}

fn bool_signal(f: impl Fn() -> bool + Send + Sync + 'static) -> Signal<bool> {
    Signal::derive(f)
}

/// Gates calendar drag-and-drop on edit permission and the latest known
/// invalidation revision.
///
/// Unhooked `source_epoch` drift (where a provider advances its epoch without
/// triggering `QueryClient::invalidate_all`) is intentionally left to
/// `on_reschedule` so a drop attempt triggers `invalidate_all()` recovery
/// instead of deadlocking the calendar until a manual refetch.
fn can_start_calendar_drag(
    can_edit: bool,
    loaded: Option<ListGeneration>,
    invalidation_revision: u64,
) -> bool {
    can_edit && loaded.is_some_and(|gen| gen.revision == invalidation_revision)
}

/// Buffers accepted undo commands until all earlier in-flight mutations in the
/// same [`ListGeneration`] have settled, so `UndoRedoController` receives
/// commands in user-action initiation order while omitting failed or stale
/// edits.
#[derive(Debug)]
struct PendingUndoQueue<C> {
    generation: Option<ListGeneration>,
    /// Reserved slots keyed by monotonic initiation sequence (`None` while in
    /// flight, `Some(command)` once accepted and waiting for earlier slots).
    slots: BTreeMap<u64, Option<C>>,
}

impl<C> PendingUndoQueue<C> {
    fn new() -> Self {
        Self {
            generation: None,
            slots: BTreeMap::new(),
        }
    }

    fn generation(&self) -> Option<ListGeneration> {
        self.generation
    }

    fn has_pending(&self) -> bool {
        !self.slots.is_empty()
    }

    fn reserve(&mut self, generation: ListGeneration, seq: u64) {
        if self.generation != Some(generation) {
            self.slots.clear();
            self.generation = Some(generation);
        }
        self.slots.insert(seq, None);
    }

    fn complete(&mut self, generation: ListGeneration, seq: u64, command: C) -> Vec<C> {
        if self.generation != Some(generation) {
            return Vec::new();
        }
        let Some(slot) = self.slots.get_mut(&seq) else {
            return Vec::new();
        };
        *slot = Some(command);
        self.drain_ready()
    }

    fn cancel(&mut self, generation: ListGeneration, seq: u64) -> Vec<C> {
        if self.generation != Some(generation) {
            return Vec::new();
        }
        if self.slots.remove(&seq).is_none() {
            return Vec::new();
        }
        self.drain_ready()
    }

    /// Drops buffered slots only if the queue is still on `generation`,
    /// returning `true` when it matched so stale completions from an older
    /// source never clear a newer generation's queue.
    fn clear_if_generation(&mut self, generation: ListGeneration) -> bool {
        if self.generation == Some(generation) {
            self.slots.clear();
            self.generation = None;
            true
        } else {
            false
        }
    }

    fn clear(&mut self) {
        self.slots.clear();
        self.generation = None;
    }

    fn drain_ready(&mut self) -> Vec<C> {
        let mut ready = Vec::new();
        while self
            .slots
            .first_key_value()
            .is_some_and(|(_, entry)| entry.is_some())
        {
            if let Some((_, Some(command))) = self.slots.pop_first() {
                ready.push(command);
            }
        }
        ready
    }
}

#[allow(clippy::too_many_lines)]
pub fn resource_page<T: AdminResourceView>() -> impl IntoView {
    let controller = use_list::<T>(T::RESOURCE_NAME, 100_000);
    let data = controller.data;
    let set_data = controller.set_data;
    let total = controller.total;
    let sorts = controller.sorts;
    let set_sorts = controller.set_sorts;
    let search = controller.search;
    let set_search = controller.set_search;
    let is_revalidating = controller.is_revalidating;
    let loading = controller.loading;
    let data_generation = controller.data_generation;
    let list_error = controller.error;
    let error_kind = controller.error_kind;
    let refetch = controller.refetch;

    let provider = StoredValue::new(expect_context::<SharedProvider>());
    let query_client = StoredValue::new(expect_context::<QueryClient>());
    let toaster = expect_context::<ToastController>();
    let auth = expect_context::<AuthController>();
    let audit = expect_context::<AuditController>();
    let shortcuts = use_context::<crate::keyboard::ShortcutController>();
    // Optional host-supplied row-detail renderer (e.g. a master-detail child
    // sub-table). Absent → the grid's default RBAC-masked field summary.
    let detail_renderer: Option<DetailRenderer<T>> = use_context();

    let editing = RwSignal::new(Option::<T>::None);
    let drawer_tab = RwSignal::new(0usize);
    let selection = SelectionController::new();
    let expanded = RwSignal::new(HashSet::<RecordId>::new());
    // Grid presentation state. Hidden columns and aggregation choices are real
    // state (not CSS tricks): the grid filters and aggregates from these.
    let preferences = StoredValue::new(load_preferences());
    let hidden_columns = RwSignal::new(
        preferences
            .get_value()
            .hidden_columns_for(T::RESOURCE_NAME)
            .into_iter()
            .collect::<HashSet<String>>(),
    );
    let column_layout = RwSignal::new(preferences.get_value().column_layout_for(T::RESOURCE_NAME));
    let density = RwSignal::new(preferences.get_value().density);
    let aggregations = RwSignal::new(HashMap::<String, AggregationKind>::new());
    let import_open = RwSignal::new(false);
    let import_session = RwSignal::new(0u64);
    let dropped_import = RwSignal::new(Option::<(String, String)>::None);
    let pending_delete = RwSignal::new(Option::<(ListGeneration, Vec<RecordId>)>::None);
    let invalidation_revision = query_client.with_value(|client| client.invalidation_revision);

    // Full display order for a layout: pinned prefix, persisted order,
    // then columns the layout has not seen yet (new resource fields).
    fn materialize_column_order<T: AdminResource>(layout: &ColumnLayout) -> Vec<String> {
        let mut display: Vec<String> = Vec::new();
        for candidate in layout
            .pinned
            .iter()
            .map(String::as_str)
            .chain(layout.order.iter().map(String::as_str))
            .chain(T::columns().iter().map(|column| column.key))
        {
            if !display.iter().any(|entry| entry.as_str() == candidate) {
                display.push(candidate.to_string());
            }
        }
        display
    }

    // Saved layouts can reference columns the resource no longer declares
    // (renamed or removed fields). Drop them first so pin counts and
    // movement boundaries match what the grid actually renders.
    fn drop_stale_layout_keys<T: AdminResource>(layout: &mut ColumnLayout) {
        let declared = |key: &String| T::columns().iter().any(|column| column.key == key.as_str());
        layout.pinned.retain(declared);
        layout.order.retain(declared);
    }

    // Column-menu actions: arrows shift a column within the unpinned
    // region; pinning moves it directly after the existing pins and pins
    // are only movable through the pin button itself.
    let move_column = move |(key, left): (String, bool)| {
        column_layout.update(|layout| {
            drop_stale_layout_keys::<T>(layout);
            let mut display = materialize_column_order::<T>(layout);
            let Some(index) = display.iter().position(|entry| *entry == key) else {
                return;
            };
            if layout.pinned.contains(&key) {
                return;
            }
            let target = if left {
                if index == 0 {
                    return;
                }
                let previous = index - 1;
                // Never swap a column into the pinned prefix.
                if previous < layout.pinned.len() {
                    return;
                }
                previous
            } else {
                if index + 1 >= display.len() {
                    return;
                }
                index + 1
            };
            display.swap(index, target);
            layout.order = display;
        });
    };
    let toggle_pin = move |key: String| {
        column_layout.update(|layout| {
            drop_stale_layout_keys::<T>(layout);
            if layout.pinned.contains(&key) {
                layout.pinned.retain(|pinned| *pinned != key);
                return;
            }
            let mut display = materialize_column_order::<T>(layout);
            let insert_at = layout.pinned.len().min(display.len());
            display.retain(|entry| *entry != key);
            display.insert(insert_at, key.clone());
            layout.pinned.push(key.clone());
            // An explicit width keeps the sticky offsets of every later pin
            // exact (auto widths are unknowable to pure layout math).
            layout
                .widths
                .entry(key.clone())
                .or_insert(PINNED_DEFAULT_WIDTH_PX);
            layout.order = display;
        });
    };

    let select_fields = T::editable_select_fields();
    let kanban_fields = select_fields.clone();
    let has_kanban = !select_fields.is_empty();
    let calendar_field = T::calendar_field();
    let has_calendar = calendar_field.is_some();

    let initial_view = ViewMode::from_storage(
        preferences.get_value().view_for(T::RESOURCE_NAME),
        has_kanban,
        has_calendar,
    );
    let view_mode = RwSignal::new(initial_view);

    // Persist every presentation change so a reload restores it — one
    // effect per field, each re-reading storage first. Writers outside this
    // page (the theme toggle, Settings) persist without touching our
    // signals, so a monolithic write would replay this tab's snapshot of
    // unrelated fields over their newer values on every layout edit.
    Effect::new(move |_| {
        let mut preferences = load_preferences();
        preferences.density = density.get();
        if !persist_preferences(&preferences) {
            // Storage can be unavailable (private mode); the UI keeps working,
            // it just will not survive a reload.
        }
    });
    Effect::new(move |_| {
        let mut preferences = load_preferences();
        preferences
            .set_hidden_columns(T::RESOURCE_NAME, hidden_columns.get().into_iter().collect());
        if !persist_preferences(&preferences) {
            // Storage can be unavailable (private mode); the UI keeps working,
            // it just will not survive a reload.
        }
    });
    Effect::new(move |_| {
        let mut preferences = load_preferences();
        preferences.set_column_layout(T::RESOURCE_NAME, column_layout.get());
        if !persist_preferences(&preferences) {
            // Storage can be unavailable (private mode); the UI keeps working,
            // it just will not survive a reload.
        }
    });
    Effect::new(move |_| {
        let mut preferences = load_preferences();
        preferences.set_view(T::RESOURCE_NAME, view_mode.get().storage_key());
        if !persist_preferences(&preferences) {
            // Storage can be unavailable (private mode); the UI keeps working,
            // it just will not survive a reload.
        }
    });
    let revisions = RwSignal::new(Vec::<RecordRevision<T>>::new());
    let revision_seq = RwSignal::new(1u64);
    let undo = StoredValue::new(UndoRedoController::<T>::new());

    let view_key = StoredValue::new(format!("rust-admin:views:v2:{}", T::RESOURCE_NAME));
    let legacy_view_key = format!("rust-admin:views:{}", T::RESOURCE_NAME);
    let (initial_views, unsupported_views_version) =
        load_saved_views_versioned(&view_key.get_value(), &legacy_view_key);
    if let Some(version) = unsupported_views_version {
        toaster.warning(
            "Saved views skipped",
            format!("Stored saved views use unsupported schema v{version}; using defaults."),
        );
    }
    let query_text = RwSignal::new(String::new());
    let set_query_text = query_text.write_only();
    let (views, set_views) = signal(initial_views);

    // Push the free-text portion of the DSL to the data provider only when it
    // changes, so toggling structured filter chips does not trigger a refetch.
    Effect::new(move |_| {
        let parsed = ParsedSmartQuery::parse(&query_text.get());
        let next_search = parsed.free_text_terms.join(" ");
        if search.get_untracked() != next_search {
            set_search.set(next_search);
        }
    });

    let filtered = Signal::derive(move || {
        let parsed = ParsedSmartQuery::parse(&query_text.get());
        parsed.filter(&data.get())
    });
    let filtered_count = Signal::derive(move || filtered.with(Vec::len));

    // ---- Live SSE deltas ------------------------------------------------
    if let Some(feed) = use_context::<crate::realtime::LiveFeed>() {
        Effect::new(move |_| {
            let _ = feed.seq.get();
            let Some(delta) = feed.latest.get_untracked() else {
                return;
            };
            if delta.resource != T::RESOURCE_NAME {
                return;
            }

            match delta.kind {
                admin_core::DeltaKind::Deleted => {
                    if let Some(id) = delta.id {
                        set_data.update(|rows| {
                            rows.retain(|row| row.record_id().to_string() != id);
                        });
                    }
                }
                admin_core::DeltaKind::Updated | admin_core::DeltaKind::Created => {
                    if let Some(payload) = delta.payload {
                        if let Ok(record) = serde_json::from_value::<T>(payload) {
                            let id = record.record_id();
                            set_data.update(|rows| {
                                match rows.iter().position(|row| row.record_id() == id) {
                                    Some(position) => rows[position] = record.clone(),
                                    None => rows.insert(0, record.clone()),
                                }
                            });
                        }
                    }
                }
            }
            // Note: bumps for live deltas are app-level (see the LiveFeed
            // revision effect in the host app) — a page handler only ever
            // sees deltas for its own resource, while derived caches of
            // other resources (reference sub-tables) need them too.
        });
    }

    let can_edit = Signal::derive(move || auth.role.get().can_edit());
    let can_delete = Signal::derive(move || auth.role.get().can_delete());
    let role = Signal::derive(move || auth.role.get());

    // ---- Global undo / redo registration --------------------------------
    let in_flight_edits = StoredValue::new(HashSet::<(RecordId, u64, u64)>::new());
    let mutation_seq = StoredValue::new(Arc::new(AtomicU64::new(0)));
    let next_mutation_seq = move || {
        mutation_seq.with_value(|counter| counter.fetch_add(1, Ordering::SeqCst).wrapping_add(1))
    };

    let undo_generation = RwSignal::new(Option::<ListGeneration>::None);
    let pending_undo = StoredValue::new(PendingUndoQueue::<UndoCommand<T>>::new());
    let has_pending_undo = RwSignal::new(false);
    let current_source_generation = move || ListGeneration {
        source_epoch: provider.with_value(|client| client.source_epoch()),
        revision: invalidation_revision.get_untracked(),
    };
    let clear_undo_history = move || {
        undo.with_value(UndoRedoController::clear);
        undo_generation.set(None);
        pending_undo.update_value(PendingUndoQueue::clear);
        has_pending_undo.set(false);
    };
    let reserve_undo = move |expected_gen: ListGeneration, seq: u64| {
        let controller = undo.get_value();
        if undo_generation.get_untracked() != Some(expected_gen) {
            controller.clear();
            undo_generation.set(Some(expected_gen));
        }
        pending_undo.update_value(|queue| queue.reserve(expected_gen, seq));
        has_pending_undo.set(true);
    };
    let settle_undo = move |expected_gen: ListGeneration,
                            seq: u64,
                            same_source: bool,
                            command: Option<UndoCommand<T>>| {
        if !same_source {
            let cleared = pending_undo
                .try_update_value(|queue| queue.clear_if_generation(expected_gen))
                .unwrap_or(false);
            if cleared {
                if undo_generation.try_get_untracked() == Some(Some(expected_gen)) {
                    if let Some(controller) = undo.try_get_value() {
                        controller.clear();
                    }
                    let _ = undo_generation.try_set(None);
                }
                let _ = has_pending_undo.try_set(false);
            }
            return;
        }
        let Some((ready, still_pending)) = pending_undo.try_update_value(|queue| {
            let ready = match command {
                Some(cmd) => queue.complete(expected_gen, seq, cmd),
                None => queue.cancel(expected_gen, seq),
            };
            (ready, queue.has_pending())
        }) else {
            return;
        };
        if !ready.is_empty() {
            if let (Some(controller), Some(recorded_gen)) =
                (undo.try_get_value(), undo_generation.try_get_untracked())
            {
                if recorded_gen == Some(expected_gen) {
                    for cmd in ready {
                        controller.push(cmd);
                    }
                }
            }
        }
        let _ = has_pending_undo.try_set(still_pending);
    };
    let run_undo = move |redo: bool| -> Option<String> {
        let current = current_source_generation();
        let stale_queue =
            pending_undo.with_value(|queue| queue.generation().is_some_and(|gen| gen != current));
        if stale_queue || undo_generation.get_untracked() != Some(current) {
            clear_undo_history();
            return None;
        }
        if pending_undo.with_value(PendingUndoQueue::has_pending) {
            toaster.info(
                "Edits still syncing",
                if redo {
                    "Wait for pending changes to finish before redoing."
                } else {
                    "Wait for pending changes to finish before undoing."
                },
            );
            return None;
        }
        let controller = undo.get_value();
        // Bump after each compensating write commits: the local rows change
        // immediately, but revision-keyed caches read the provider and must
        // not settle on pre-write rows fetched during the window. Snapshot
        // the root-owned client first — the callback runs from spawned
        // writes that may outlive this page, and a disposed page-owned
        // `StoredValue` would panic inside `with_value`.
        let client = query_client.get_value();
        let on_committed = move || client.bump_resource(T::RESOURCE_NAME);
        let outcome = if redo {
            controller.redo(set_data, provider.get_value(), on_committed)
        } else {
            controller.undo(set_data, provider.get_value(), on_committed)
        };
        if outcome.is_some() {
            next_mutation_seq();
        }
        outcome
    };

    if let Some(shortcuts) = shortcuts {
        // The handler outlives this page (it is stored on the app root), so it
        // must not touch arena-backed values after unmount.
        let alive = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        let alive_for_cleanup = alive.clone();
        on_cleanup(move || {
            alive_for_cleanup.store(false, std::sync::atomic::Ordering::SeqCst);
        });

        shortcuts.register_undo(move |redo: bool| {
            if !alive.load(std::sync::atomic::Ordering::SeqCst) {
                return;
            }
            if let Some(label) = run_undo(redo) {
                toaster.info(
                    if redo { "Redo" } else { "Undo" },
                    format!("{label} • ⌘Z / ⌘⇧Z"),
                );
            }
        });
    }

    // ---- Optimistic single-record save ----------------------------------
    let save_record = Callback::new(move |updated: T| {
        let id = updated.record_id();
        let actor = auth.current_or_viewer();
        let expected_gen = current_source_generation();
        let previous = data.with(|rows| rows.iter().find(|row| row.record_id() == id).cloned());
        let cache_snapshot = query_client.with_value(|client| client.snapshot(T::RESOURCE_NAME));

        set_data.update(|rows| {
            if let Some(position) = rows.iter().position(|row| row.record_id() == id) {
                rows[position] = updated.clone();
            }
        });
        let my_seq = next_mutation_seq();
        query_client.with_value(|client| client.optimistic_update(T::RESOURCE_NAME, &updated));
        editing.set(None);

        let undo_command = if let Some(before) = previous.clone() {
            let diffs = compute_record_diff(&before, &updated);
            if !diffs.is_empty() {
                let sequence = revision_seq.get_untracked();
                revision_seq.set(sequence + 1);
                revisions.update(|list| {
                    list.insert(
                        0,
                        RecordRevision::new(
                            sequence,
                            id.clone(),
                            actor.name.clone(),
                            actor.role.as_str(),
                            format!("Updated {} #{}", T::RESOURCE_LABEL, id),
                            diffs,
                            updated.clone(),
                        ),
                    );
                });
            }

            reserve_undo(expected_gen, my_seq);
            Some(UndoCommand {
                label: format!("Update {} #{}", T::RESOURCE_LABEL, id),
                before_rows: vec![before],
                after_rows: vec![updated.clone()],
                affected_ids: vec![id.clone()],
            })
        } else {
            None
        };

        toaster.push(
            format!("Optimistically updated #{}", id),
            Some("Syncing with the data provider…".to_string()),
            ToastVariant::Info,
        );

        let actor_for_task = actor.clone();
        let id_for_task = id.clone();
        let record_for_task = updated.clone();
        let provider = provider.get_value();
        let query_client = query_client.get_value();

        leptos::task::spawn_local(async move {
            let result = provider
                .update::<T>(T::RESOURCE_NAME, &id_for_task, &record_for_task)
                .await;
            let same_source = invalidation_revision.try_get_untracked()
                == Some(expected_gen.revision)
                && provider.source_epoch() == expected_gen.source_epoch;

            match result {
                Ok(saved) => {
                    audit.log(
                        &actor_for_task,
                        AuditAction::Update,
                        T::RESOURCE_NAME,
                        id_for_task.to_string(),
                        format!("Saved {} #{}", T::RESOURCE_LABEL, id_for_task),
                        AuditStatus::Committed,
                    );
                    // Authoritative commit: bump so reference caches that
                    // revalidated during the optimistic window refetch.
                    query_client.bump_resource(T::RESOURCE_NAME);
                    if let Some(command) = undo_command {
                        settle_undo(expected_gen, my_seq, same_source, Some(command));
                    }
                    toaster.success(
                        format!("Saved {} #{}", T::RESOURCE_LABEL, id_for_task),
                        format!(
                            "Committed by {} ({})",
                            actor_for_task.name,
                            saved.record_id()
                        ),
                    );
                }
                Err(error) => {
                    if same_source {
                        if let Some(before) = previous {
                            let _ = set_data.try_update(|rows| {
                                if let Some(position) =
                                    rows.iter().position(|row| row.record_id() == id_for_task)
                                {
                                    rows[position] = before;
                                }
                            });
                        }
                        query_client.rollback(cache_snapshot);
                    }
                    if undo_command.is_some() {
                        settle_undo(expected_gen, my_seq, same_source, None);
                    }

                    let status = if error.is_unauthorized() {
                        AuditStatus::Denied
                    } else {
                        AuditStatus::RolledBack
                    };
                    audit.log(
                        &actor_for_task,
                        AuditAction::Update,
                        T::RESOURCE_NAME,
                        id_for_task.to_string(),
                        format!("Rolled back: {error}"),
                        status,
                    );
                    if same_source {
                        toaster.error(
                            format!("Rollback: failed to save #{}", id_for_task),
                            format!("{error} — UI restored."),
                        );
                    } else {
                        toaster.error(
                            format!("Failed to save #{}", id_for_task),
                            format!("{error} — view kept in sync with the current data source."),
                        );
                    }
                }
            }
        });
    });

    // ---- Inline cell / Kanban / Calendar commit -------------------------
    let commit_field = Callback::new(move |(id, field, value): (RecordId, String, String)| {
        let expected_gen = current_source_generation();
        let edit_key = (id.clone(), expected_gen.source_epoch, expected_gen.revision);
        if in_flight_edits.with_value(|set| set.contains(&edit_key)) {
            toaster.info(
                format!("Update pending on #{id}"),
                "Wait for the current change to finish before editing again.",
            );
            return;
        }

        let captured = RwSignal::new(Option::<(T, T)>::None);

        set_data.update(|rows| {
            if let Some(position) = rows.iter().position(|row| row.record_id() == id) {
                let before = rows[position].clone();
                if rows[position].set_field_value(&field, &value) {
                    captured.set(Some((before, rows[position].clone())));
                }
            }
        });

        let Some((before, after)) = captured.get_untracked() else {
            return;
        };

        in_flight_edits.update_value(|set| {
            set.insert(edit_key.clone());
        });

        let my_seq = next_mutation_seq();
        reserve_undo(expected_gen, my_seq);
        let _ =
            query_client.with_value(|client| client.optimistic_update(T::RESOURCE_NAME, &after));
        let actor = auth.current_or_viewer();

        toaster.info(
            format!("{} #{id} updated", T::RESOURCE_LABEL),
            format!("{field} → {value} (0ms optimistic)"),
        );

        let provider = provider.get_value();
        let query_client = query_client.get_value();
        let id_for_task = id.clone();
        let refetch_list = refetch;

        leptos::task::spawn_local(async move {
            let result = provider
                .update::<T>(T::RESOURCE_NAME, &id_for_task, &after)
                .await;
            let _ = in_flight_edits.try_update_value(|set| {
                set.remove(&edit_key);
            });
            let same_source = invalidation_revision.try_get_untracked()
                == Some(expected_gen.revision)
                && provider.source_epoch() == expected_gen.source_epoch;

            match result {
                Ok(_) => {
                    audit.log(
                        &actor,
                        AuditAction::InlineEdit,
                        T::RESOURCE_NAME,
                        id_for_task.to_string(),
                        format!("Inline edit: {field} = '{value}'"),
                        AuditStatus::Committed,
                    );
                    // Authoritative commit: bump again so derived caches
                    // (reference sub-tables) that revalidated during the
                    // optimistic window refetch against the committed store.
                    query_client.bump_resource(T::RESOURCE_NAME);
                    settle_undo(
                        expected_gen,
                        my_seq,
                        same_source,
                        Some(UndoCommand {
                            label: format!("Inline edit {} #{}", T::RESOURCE_LABEL, id_for_task),
                            before_rows: vec![before],
                            after_rows: vec![after],
                            affected_ids: vec![id_for_task],
                        }),
                    );
                }
                Err(error) => {
                    if same_source {
                        let mut restored = false;
                        let _ = set_data.try_update(|rows| {
                            if let Some(position) =
                                rows.iter().position(|row| row.record_id() == id_for_task)
                            {
                                if rows[position] == after {
                                    rows[position] = before.clone();
                                    restored = true;
                                }
                            }
                        });
                        if restored {
                            let _ = query_client.rollback_row(
                                T::RESOURCE_NAME,
                                &before,
                                &after,
                                expected_gen.revision,
                                expected_gen.source_epoch,
                            );
                            toaster.error(
                                format!("Inline edit rolled back on #{id_for_task}"),
                                error.to_string(),
                            );
                        } else {
                            query_client.invalidate_resource(T::RESOURCE_NAME);
                            if data_generation.try_get_untracked().is_some() {
                                refetch_list.dispatch(());
                            }
                            toaster.error(
                                format!("Inline edit failed on #{id_for_task}"),
                                format!("{error} — refreshing view from the data source."),
                            );
                        }
                    } else {
                        toaster.error(
                            format!("Inline edit failed on #{id_for_task}"),
                            format!("{error} — view kept in sync with the current data source."),
                        );
                    }
                    settle_undo(expected_gen, my_seq, same_source, None);
                }
            }
        });
    });

    // ---- Bulk field update ----------------------------------------------
    let on_bulk_update = Callback::new(move |(field, value): (String, String)| {
        let ids = selection.ids();
        if ids.is_empty() {
            return;
        }
        let expected_gen = current_source_generation();
        let id_set: HashSet<RecordId> = ids.iter().cloned().collect();
        let cache_snapshot = query_client.with_value(|client| client.snapshot(T::RESOURCE_NAME));
        let my_seq = next_mutation_seq();
        let captured = RwSignal::new(Vec::<(T, T)>::new());

        set_data.update(|rows| {
            let mut pairs = Vec::new();
            for row in rows.iter_mut() {
                if id_set.contains(&row.record_id()) {
                    let before = row.clone();
                    if row.set_field_value(&field, &value) {
                        pairs.push((before, row.clone()));
                    }
                }
            }
            captured.set(pairs);
        });

        let pairs = captured.get_untracked();
        query_client.with_value(|client| {
            client.optimistic_batch_update::<T>(T::RESOURCE_NAME, &id_set, &field, &value)
        });

        let undo_command = if pairs.is_empty() {
            None
        } else {
            reserve_undo(expected_gen, my_seq);
            Some(UndoCommand {
                label: format!("Bulk set {field} = '{value}' ({} rows)", pairs.len()),
                before_rows: pairs.iter().map(|(before, _)| before.clone()).collect(),
                after_rows: pairs.iter().map(|(_, after)| after.clone()).collect(),
                affected_ids: ids.clone(),
            })
        };

        let count = ids.len();
        toaster.info(
            format!("Optimistic batch update ({count} rows)"),
            format!("Set {field} = '{value}' in 0ms. Syncing…"),
        );

        let provider = provider.get_value();
        let query_client = query_client.get_value();
        let actor = auth.current_or_viewer();
        let request = BatchUpdateRequest::new(ids, field.clone(), value.clone());

        leptos::task::spawn_local(async move {
            let result = provider.update_many(T::RESOURCE_NAME, &request).await;
            let same_source = invalidation_revision.try_get_untracked()
                == Some(expected_gen.revision)
                && provider.source_epoch() == expected_gen.source_epoch;

            match result {
                Ok(updated_count) => {
                    audit.log(
                        &actor,
                        AuditAction::BulkUpdate,
                        T::RESOURCE_NAME,
                        format!("{updated_count} rows"),
                        format!("Bulk set {field} = '{value}'"),
                        AuditStatus::Committed,
                    );
                    query_client.bump_resource(T::RESOURCE_NAME);
                    if let Some(command) = undo_command {
                        settle_undo(expected_gen, my_seq, same_source, Some(command));
                    }
                    toaster.success(
                        format!("Batch update committed ({updated_count} rows)"),
                        format!("{field} = '{value}'"),
                    );
                }
                Err(error) => {
                    if same_source {
                        let _ = set_data.try_update(|rows| {
                            for (before, _) in &pairs {
                                if let Some(position) = rows
                                    .iter()
                                    .position(|row| row.record_id() == before.record_id())
                                {
                                    rows[position] = before.clone();
                                }
                            }
                        });
                        query_client.rollback(cache_snapshot);
                        toaster.error(
                            format!("Batch update rolled back ({count} rows)"),
                            error.to_string(),
                        );
                    } else {
                        toaster.error(
                            format!("Batch update failed ({count} rows)"),
                            format!("{error} — view kept in sync with the current data source."),
                        );
                    }
                    if undo_command.is_some() {
                        settle_undo(expected_gen, my_seq, same_source, None);
                    }
                }
            }
        });
    });

    // ---- CSV import ------------------------------------------------------
    // Rows are created one by one through the provider's raw create endpoint so
    // a partial payload (only the mapped columns) is accepted. Failures are
    // counted and reported; the successful rows stay.
    let on_import = Callback::new(move |payloads: Vec<serde_json::Value>| {
        if payloads.is_empty() {
            return;
        }
        let provider = provider.get_value();
        // Root-owned client, captured before spawning: the import task can
        // outlive the page, and a disposed `StoredValue` would panic.
        let query_client = query_client.get_value();
        let actor = auth.current_or_viewer();
        let total = payloads.len();

        leptos::task::spawn_local(async move {
            let mut created: Vec<T> = Vec::new();
            let mut committed = 0usize;
            let mut failed = 0usize;
            for payload in payloads {
                match provider.create_raw(T::RESOURCE_NAME, payload).await {
                    Ok(value) => {
                        // The create committed even if its response cannot be
                        // deserialized into `T` — count it for invalidation.
                        committed += 1;
                        match serde_json::from_value::<T>(value) {
                            Ok(record) => created.push(record),
                            Err(error) => {
                                failed += 1;
                                toaster
                                    .error("Imported row could not be parsed", error.to_string());
                            }
                        }
                    }
                    Err(error) => {
                        failed += 1;
                        toaster.error("Import row rejected", error.to_string());
                    }
                }
            }

            // A committed create changes the store whether or not the row
            // made it into the grid — invalidate on commit, not on parse.
            if committed > 0 {
                query_client.bump_resource(T::RESOURCE_NAME);
            }

            let imported = created.len();
            if imported > 0 {
                set_data.update(|rows| {
                    for record in created.iter().rev() {
                        rows.insert(0, record.clone());
                    }
                });
                audit.log(
                    &actor,
                    AuditAction::Create,
                    T::RESOURCE_NAME,
                    format!("{imported} rows"),
                    format!("CSV import of {total} rows"),
                    AuditStatus::Committed,
                );
                toaster.success(
                    format!("Imported {imported} rows"),
                    if failed > 0 {
                        format!("{failed} rows were rejected")
                    } else {
                        "Every mapped row was created".to_string()
                    },
                );
            } else if failed > 0 {
                toaster.error(
                    "Nothing was imported",
                    format!("{failed} rows were rejected by the server"),
                );
            }
        });
    });

    // ---- Bulk delete -----------------------------------------------------
    let on_bulk_delete = Callback::new(
        move |(expected_gen, ids): (ListGeneration, Vec<RecordId>)| {
            if ids.is_empty() {
                return;
            }
            let current_rev = invalidation_revision.get_untracked();
            let current_epoch = provider.with_value(|client| client.source_epoch());
            if expected_gen.revision != current_rev || expected_gen.source_epoch != current_epoch {
                toaster.warning(
                    "Delete cancelled",
                    "The data source changed — please review your selection and try again.",
                );
                return;
            }
            let id_set: HashSet<RecordId> = ids.iter().cloned().collect();
            let cache_snapshot =
                query_client.with_value(|client| client.snapshot(T::RESOURCE_NAME));
            let captured = RwSignal::new(Vec::<T>::new());

            set_data.update(|rows| {
                let removed: Vec<T> = rows
                    .iter()
                    .filter(|row| id_set.contains(&row.record_id()))
                    .cloned()
                    .collect();
                captured.set(removed);
                rows.retain(|row| !id_set.contains(&row.record_id()));
            });

            let deleted = captured.get_untracked();
            let count = deleted.len();
            next_mutation_seq();
            query_client
                .with_value(|client| client.optimistic_delete::<T>(T::RESOURCE_NAME, &id_set));
            let remaining: HashSet<RecordId> = selection
                .snapshot()
                .into_iter()
                .filter(|id| !id_set.contains(id))
                .collect();
            selection.restore(remaining);

            // Bulk delete is explicitly permanent ("cannot be undone"), so do
            // not push an UndoCommand: `UndoRedoController` issues compensating
            // `update` calls and would either fail to recreate deleted rows or
            // overwrite matching records in another store after a failed delete.
            toaster.info(
                format!("Optimistic delete ({count} rows)"),
                "Removed from the grid in 0ms. Committing…",
            );

            let provider = provider.get_value();
            let query_client = query_client.get_value();
            let actor = auth.current_or_viewer();
            let request = BatchDeleteRequest::new(ids);
            let refetch_list = refetch;

            leptos::task::spawn_local(async move {
                match provider
                    .delete_many_in_epoch(T::RESOURCE_NAME, &request, expected_gen.source_epoch)
                    .await
                {
                    Ok(_) => {
                        let same_source = invalidation_revision.try_get_untracked()
                            == Some(expected_gen.revision)
                            && provider.source_epoch() == expected_gen.source_epoch;
                        audit.log(
                            &actor,
                            AuditAction::BulkDelete,
                            T::RESOURCE_NAME,
                            format!("{count} rows"),
                            "Bulk delete committed",
                            AuditStatus::Committed,
                        );
                        // Authoritative commit: bump so reference caches that
                        // revalidated during the optimistic window refetch —
                        // rows the provider no longer holds.
                        query_client.bump_resource(T::RESOURCE_NAME);
                        if !same_source {
                            // A reconnect refresh may have read the same
                            // physical store under a new epoch before this
                            // already-dispatched delete committed; drop cached
                            // entries and revalidate without restoring stale rows.
                            query_client.invalidate_resource(T::RESOURCE_NAME);
                            if data_generation.try_get_untracked().is_some() {
                                refetch_list.dispatch(());
                            }
                        }
                        let detail = if same_source {
                            "Committed to the data provider."
                        } else {
                            "Committed to the previous data source — refreshing view."
                        };
                        toaster.success(format!("Deleted {count} rows"), detail);
                    }
                    Err(error) => {
                        let Some(live_rev) = invalidation_revision.try_get_untracked() else {
                            return;
                        };
                        let live_epoch = provider.source_epoch();
                        if live_rev == expected_gen.revision
                            && live_epoch == expected_gen.source_epoch
                        {
                            let _ = set_data.try_update(|rows| {
                                let existing: HashSet<RecordId> =
                                    rows.iter().map(AdminResource::record_id).collect();
                                for row in &deleted {
                                    if !existing.contains(&row.record_id()) {
                                        rows.push(row.clone());
                                    }
                                }
                            });
                            query_client.rollback(cache_snapshot);
                            toaster.error(
                                format!("Bulk delete rolled back ({count} rows restored)"),
                                error.to_string(),
                            );
                        } else {
                            // Never re-insert pre-invalidation rows or restore
                            // a stale cache snapshot across a refresh/switch.
                            if live_rev == expected_gen.revision {
                                query_client.invalidate_all();
                            } else if live_epoch == expected_gen.source_epoch
                                && data_generation.try_get_untracked().flatten().is_some()
                            {
                                refetch_list.dispatch(());
                            }
                            toaster.error(
                                "Bulk delete failed",
                                format!("{error} — view synced with the current data source."),
                            );
                        }
                    }
                }
            });
        },
    );

    // ---- Streaming export ------------------------------------------------
    let on_export = Callback::new(move |format: ExportFormat| {
        let selected = selection.ids();
        let rows: Vec<T> = if selected.is_empty() {
            filtered.get_untracked()
        } else {
            let selected_set: HashSet<RecordId> = selected.into_iter().collect();
            data.with(|all| {
                all.iter()
                    .filter(|row| selected_set.contains(&row.record_id()))
                    .cloned()
                    .collect()
            })
        };

        match trigger_browser_export(&rows, format) {
            Ok(metrics) => {
                toaster.success(
                    format!("Exported {} rows", metrics.row_count),
                    format!(
                        "{} • {:.1} KB from WASM in {:.2}ms",
                        metrics.filename,
                        metrics.byte_size as f64 / 1024.0,
                        metrics.elapsed_ms
                    ),
                );
                audit.log(
                    &auth.current_or_viewer(),
                    AuditAction::Export,
                    T::RESOURCE_NAME,
                    format!("{} rows", metrics.row_count),
                    format!(
                        "Exported {} ({:.2}ms)",
                        metrics.filename, metrics.elapsed_ms
                    ),
                    AuditStatus::Committed,
                );
            }
            Err(error) => toaster.error("Export failed", error),
        }
    });

    // ---- Saved views -----------------------------------------------------
    let on_select_query = Callback::new(move |query: String| set_query_text.set(query));

    let on_save_view = Callback::new(move |name: String| {
        let preset = SavedViewPreset::new(
            format!("view-{}", name.to_lowercase().replace(' ', "-")),
            name,
            query_text.get_untracked(),
        );
        set_views.update(|list| list.push(preset));
        persist_saved_views(&view_key.get_value(), &views.get_untracked());
        toaster.success("View saved", "Persisted to browser storage.");
    });

    let on_delete_view = Callback::new(move |id: String| {
        set_views.update(|list| list.retain(|preset| preset.id != id));
        persist_saved_views(&view_key.get_value(), &views.get_untracked());
    });

    let on_select_all = Callback::new(move |limit: usize| {
        let ids = filtered.with(|rows| {
            rows.iter()
                .take(limit)
                .map(AdminResource::record_id)
                .collect::<Vec<_>>()
        });
        selection.select_all(ids);
    });

    let on_clear_selection = Callback::new(move |_| selection.clear());
    let close_drawer = Callback::new(move |_| editing.set(None));
    let has_active_query = bool_signal(move || query_text.with(|q| !q.trim().is_empty()));
    let on_retry_list = Callback::new(move |_| {
        refetch.dispatch(());
    });
    let on_clear_filters = Callback::new(move |_| {
        set_query_text.set(String::new());
        set_search.set(String::new());
    });
    let open_import = Callback::new(move |_| {
        import_session.update(|rev| *rev = rev.wrapping_add(1));
        import_open.set(true);
    });
    let on_drop_import = Callback::new(move |(name, text): (String, String)| {
        if import_open.get_untracked() {
            return;
        }
        import_session.update(|rev| *rev = rev.wrapping_add(1));
        dropped_import.set(Some((name, text)));
        import_open.set(true);
    });

    let selection_generation = RwSignal::new(Option::<ListGeneration>::None);
    let rows_match_current_source = Signal::derive(move || {
        let Some(loaded) = data_generation.get() else {
            return false;
        };
        let current_rev = invalidation_revision.get();
        let current_epoch = provider.with_value(|client| client.source_epoch());
        loaded.revision == current_rev && loaded.source_epoch == current_epoch
    });

    let can_reschedule = bool_signal(move || {
        can_start_calendar_drag(
            can_edit.get(),
            data_generation.get(),
            invalidation_revision.get(),
        )
    });
    let on_reschedule = Callback::new(move |(id, field, value): (RecordId, String, String)| {
        if !can_edit.get_untracked() {
            return;
        }
        let current_rev = invalidation_revision.get_untracked();
        let current_epoch = provider.with_value(|client| client.source_epoch());
        let loaded = data_generation.get_untracked();
        let matches = loaded
            .is_some_and(|gen| gen.revision == current_rev && gen.source_epoch == current_epoch);
        if !matches {
            if let Some(gen) = loaded {
                if gen.source_epoch != current_epoch && gen.revision == current_rev {
                    query_client.with_value(QueryClient::invalidate_all);
                }
            }
            toaster.info(
                "Refreshing rows",
                "Wait for the list to finish refreshing before rescheduling.",
            );
            return;
        }
        commit_field.run((id, field, value));
    });

    let on_request_bulk_delete = Callback::new(move |_| {
        let ids = selection.ids();
        if ids.is_empty() {
            return;
        }
        let current_rev = invalidation_revision.get_untracked();
        let current_epoch = provider.with_value(|client| client.source_epoch());
        let Some(loaded) = data_generation.get_untracked() else {
            toaster.info(
                "Refreshing rows",
                "Wait for the list to finish refreshing before deleting.",
            );
            return;
        };
        if loaded.revision != current_rev || loaded.source_epoch != current_epoch {
            if loaded.source_epoch != current_epoch && loaded.revision == current_rev {
                query_client.with_value(QueryClient::invalidate_all);
            }
            toaster.info(
                "Refreshing rows",
                "Wait for the list to finish refreshing before deleting.",
            );
            return;
        }
        if selection_generation
            .get_untracked()
            .is_some_and(|sel_gen| sel_gen != loaded)
        {
            selection.clear();
            selection_generation.set(None);
            toaster.warning(
                "Selection cleared",
                "The data source changed — please review and re-select rows before deleting.",
            );
            return;
        }
        pending_delete.set(Some((loaded, ids)));
    });
    let on_confirm_bulk_delete = Callback::new(move |_| {
        if let Some((expected_gen, ids)) = pending_delete.get_untracked() {
            pending_delete.set(None);
            let current_rev = invalidation_revision.get_untracked();
            let current_epoch = provider.with_value(|client| client.source_epoch());
            if expected_gen.revision == current_rev && expected_gen.source_epoch == current_epoch {
                on_bulk_delete.run((expected_gen, ids));
            } else {
                if expected_gen.source_epoch != current_epoch
                    && expected_gen.revision == current_rev
                {
                    query_client.with_value(QueryClient::invalidate_all);
                }
                toaster.warning(
                    "Delete cancelled",
                    "The data source changed — please review your selection and try again.",
                );
            }
        }
    });
    let on_cancel_bulk_delete = Callback::new(move |_| pending_delete.set(None));

    // Invalidate an open bulk-delete confirmation, clear stale selection, and
    // drop undo/redo history if the backing query cache was globally
    // invalidated or switched provider epochs (even when a provider has no
    // invalidation hook registered). Refetches within the same generation keep
    // the selection intact.
    Effect::new(move |prev: Option<(u64, u64, Option<ListGeneration>)>| {
        let current_rev = invalidation_revision.get();
        let current_epoch = provider.with_value(|client| client.source_epoch());
        let loaded_gen = data_generation.get();
        let current_ids: HashSet<RecordId> = selection.ids().into_iter().collect();
        let last_loaded = prev.and_then(|(_, _, prior_loaded)| prior_loaded);
        let source_changed = prev.is_some_and(|(prior_rev, prior_epoch, _)| {
            prior_rev != current_rev || prior_epoch != current_epoch
        }) || last_loaded
            .is_some_and(|prior| loaded_gen.is_some_and(|loaded| loaded != prior))
            || selection_generation.get_untracked().is_some_and(|sel_gen| {
                sel_gen.revision != current_rev
                    || sel_gen.source_epoch != current_epoch
                    || loaded_gen.is_some_and(|loaded| loaded != sel_gen)
            });
        if let Some((pending_gen, pending_ids)) = pending_delete.get_untracked() {
            let pending_set: HashSet<RecordId> = pending_ids.into_iter().collect();
            let stale_source =
                current_rev != pending_gen.revision || current_epoch != pending_gen.source_epoch;
            if stale_source || current_ids != pending_set {
                pending_delete.set(None);
                if stale_source {
                    toaster.warning(
                        "Delete cancelled",
                        "The data source changed — please review your selection and try again.",
                    );
                }
            }
        }
        if source_changed {
            clear_undo_history();
            if !current_ids.is_empty() {
                selection.clear();
            }
            selection_generation.set(None);
        } else if current_ids.is_empty() {
            selection_generation.set(None);
        } else if selection_generation.get_untracked().is_none() {
            if let Some(loaded) = loaded_gen {
                if loaded.revision == current_rev && loaded.source_epoch == current_epoch {
                    selection_generation.set(Some(loaded));
                }
            }
        }
        (current_rev, current_epoch, loaded_gen.or(last_loaded))
    });

    // Memoise the body view decision so row updates (SSE, inline edits, filters
    // that still match) keep `virtual_data_grid` mounted with its editor state.
    let body_state = Memo::new(move |_| {
        let is_empty_data = data.with(Vec::is_empty);
        let has_query = has_active_query.get();
        let is_loading = loading.get();

        if is_empty_data {
            if list_error.with(Option::is_some) {
                return BodyState::Error(error_kind.get().unwrap_or(ListErrorKind::Other));
            }
            if is_loading {
                let columns = hidden_columns.with(|hidden| {
                    T::columns()
                        .iter()
                        .filter(|column| !hidden.contains(column.key))
                        .count()
                });
                let row_height_px = density.get().row_height_px().round() as u32;
                return BodyState::Loading(columns, row_height_px);
            }
            // `use_list` always queries page 1 (100k limit), so empty
            // unfiltered data reflects an empty collection even before `total`
            // is refreshed after a local or SSE delete.
            if !has_query {
                return BodyState::Empty;
            }
        }

        if !is_loading && has_query && filtered_count.get() == 0 {
            return BodyState::FilteredEmpty;
        }

        BodyState::Content(view_mode.get())
    });

    view! {
        <div class="mx-auto max-w-7xl space-y-4 p-8">
            <TopLoadingBar active=bool_signal(move || loading.get() || is_revalidating.get()) />
            <div class="flex flex-col justify-between gap-4 sm:flex-row sm:items-center">
                <div>
                    <div class="flex items-center gap-2.5">
                        <span class="text-2xl">{T::RESOURCE_ICON}</span>
                        <h2 class="text-2xl font-bold tracking-tight text-zinc-900 dark:text-zinc-50">
                            {T::RESOURCE_LABEL}
                        </h2>
                        {move || {
                            if loading.get() {
                                view! {
                                    <span class="animate-pulse rounded-full border border-indigo-500/20 bg-indigo-500/10 px-2 py-0.5 font-mono text-[10px] text-indigo-500 dark:text-indigo-300">
                                        "↻ Loading…"
                                    </span>
                                }.into_any()
                            } else if is_revalidating.get() {
                                view! {
                                    <span class="animate-pulse rounded-full border border-sky-500/20 bg-sky-500/10 px-2 py-0.5 font-mono text-[10px] text-sky-500">
                                        "↻ SWR revalidating"
                                    </span>
                                }.into_any()
                            } else if !auth.role.get().can_edit() {
                                view! {
                                    <Badge variant=BadgeVariant::Neutral>"🔒 Read-only role"</Badge>
                                }.into_any()
                            } else {
                                view! { <span class="hidden" /> }.into_any()
                            }
                        }}
                    </div>
                    <p class="mt-0.5 text-xs text-zinc-500">
                        "SWR caching, optimistic mutations and inline editing on a virtualized dataset."
                    </p>
                </div>

                <div class="flex w-full items-center gap-2 sm:w-auto">
                    <div class="w-full sm:w-80">
                        <Input
                            id="resource-filter".to_string()
                            placeholder=format!(
                                "Filter {}… (e.g. status:Active)",
                                T::RESOURCE_LABEL.to_lowercase()
                            )
                            value=Signal::derive(move || query_text.get())
                            on_input=Callback::new(move |value| set_query_text.set(value))
                        />
                    </div>

                    <div class="flex items-center rounded-lg border border-zinc-200 bg-zinc-100 p-0.5 text-xs dark:border-zinc-800 dark:bg-zinc-900">
                        {ViewMode::available(has_kanban, has_calendar)
                            .into_iter()
                            .map(|mode| {
                                let is_current = move || view_mode.get() == mode;
                                view! {
                                    <button
                                        type="button"
                                        class=move || format!(
                                            "cursor-pointer rounded-md px-2.5 py-1 font-medium transition-colors {}",
                                            if is_current() {
                                                "bg-white text-zinc-900 shadow-2xs dark:bg-zinc-800 dark:text-zinc-50"
                                            } else {
                                                "text-zinc-500 hover:text-zinc-900 dark:hover:text-zinc-200"
                                            },
                                        )
                                        on:click=move |_| view_mode.set(mode)
                                    >
                                        {mode.label()}
                                    </button>
                                }
                            })
                            .collect_view()}
                    </div>

                    <Button
                        variant=ButtonVariant::Outline
                        size=ButtonSize::Sm
                        title="Refetch from the provider".to_string()
                        on_click=Callback::new(move |_| {
                            refetch.dispatch(());
                        })
                    >
                        "↻"
                    </Button>

                    <details class="relative">
                        <summary class="list-none cursor-pointer rounded-md border border-zinc-200 px-2.5 py-1 text-xs font-medium text-zinc-600 hover:text-zinc-900 dark:border-zinc-800 dark:text-zinc-400 dark:hover:text-zinc-100">
                            "⚙ View"
                        </summary>
                        <div class="absolute right-0 z-40 mt-1 w-80 space-y-3 rounded-lg border border-zinc-200 bg-white p-3 text-xs shadow-lg dark:border-zinc-800 dark:bg-zinc-900">
                            <div>
                                <p class="mb-1 font-semibold uppercase tracking-wide text-zinc-400">"Row density"</p>
                                <div class="flex gap-1">
                                    {GridDensity::ALL
                                        .into_iter()
                                        .map(|option| {
                                            view! {
                                                <button
                                                    type="button"
                                                    class=move || format!(
                                                        "cursor-pointer rounded-md border px-2 py-1 font-medium transition-colors {}",
                                                        if density.get() == option {
                                                            "border-indigo-500 bg-indigo-500/10 text-indigo-600 dark:text-indigo-300"
                                                        } else {
                                                            "border-zinc-200 text-zinc-500 hover:text-zinc-900 dark:border-zinc-700 dark:hover:text-zinc-100"
                                                        },
                                                    )
                                                    on:click=move |_| density.set(option)
                                                >
                                                    {option.label()}
                                                </button>
                                            }
                                        })
                                        .collect_view()}
                                </div>
                            </div>

                            <div>
                                <p class="mb-1 font-semibold uppercase tracking-wide text-zinc-400">"Columns"</p>
                                <div class="max-h-48 space-y-1 overflow-y-auto">
                                    {T::columns()
                                        .into_iter()
                                        .map(|column| {
                                            // One clone per view closure: each `move`
                                            // closure owns its own copy of the key.
                                            let key_for_toggle = column.key.to_string();
                                            let key_for_change = key_for_toggle.clone();
                                            let key_for_left_disabled = key_for_toggle.clone();
                                            let key_for_left_click = key_for_toggle.clone();
                                            let key_for_right_disabled = key_for_toggle.clone();
                                            let key_for_right_click = key_for_toggle.clone();
                                            let key_for_pin_class = key_for_toggle.clone();
                                            let key_for_pin_title = key_for_toggle.clone();
                                            let key_for_pin_click = key_for_toggle.clone();
                                            view! {
                                                <div class="flex items-center gap-1 text-zinc-600 dark:text-zinc-300">
                                                    <label class="flex flex-1 cursor-pointer items-center gap-1.5">
                                                        <input
                                                            type="checkbox"
                                                            class="accent-indigo-500"
                                                            prop:checked=move || !hidden_columns.with(|hidden| hidden.contains(&key_for_toggle))
                                                            on:change=move |event| {
                                                                let visible = event_target_checked(&event);
                                                                hidden_columns.update(|hidden| {
                                                                    if visible {
                                                                        hidden.remove(&key_for_change);
                                                                    } else {
                                                                        hidden.insert(key_for_change.clone());
                                                                    }
                                                                });
                                                            }
                                                        />
                                                        <span class="truncate">{column.label}</span>
                                                    </label>
                                                    <button
                                                        type="button"
                                                        class="rounded px-1 text-xs hover:bg-zinc-200 disabled:opacity-30 dark:hover:bg-zinc-700"
                                                        title="Move left"
                                                        disabled=move || {
                                                            column_layout.with(|layout| {
                                                                layout.pinned.contains(&key_for_left_disabled)
                                                            })
                                                        }
                                                        on:click=move |_| {
                                                            move_column((key_for_left_click.clone(), true))
                                                        }
                                                    >
                                                        "‹"
                                                    </button>
                                                    <button
                                                        type="button"
                                                        class="rounded px-1 text-xs hover:bg-zinc-200 disabled:opacity-30 dark:hover:bg-zinc-700"
                                                        title="Move right"
                                                        disabled=move || {
                                                            column_layout.with(|layout| {
                                                                layout.pinned.contains(&key_for_right_disabled)
                                                            })
                                                        }
                                                        on:click=move |_| {
                                                            move_column((key_for_right_click.clone(), false))
                                                        }
                                                    >
                                                        "›"
                                                    </button>
                                                    <button
                                                        type="button"
                                                        class=move || {
                                                            if column_layout.with(|layout| {
                                                                layout.pinned.contains(&key_for_pin_class)
                                                            }) {
                                                                "rounded bg-indigo-500 px-1 text-xs text-white"
                                                                    .to_string()
                                                            } else {
                                                                "rounded px-1 text-xs hover:bg-zinc-200 dark:hover:bg-zinc-700"
                                                                    .to_string()
                                                            }
                                                        }
                                                        title=move || {
                                                            if column_layout.with(|layout| {
                                                                layout.pinned.contains(&key_for_pin_title)
                                                            }) {
                                                                "Unpin from left"
                                                            } else {
                                                                "Pin to left"
                                                            }
                                                        }
                                                        on:click=move |_| toggle_pin(key_for_pin_click.clone())
                                                    >
                                                        "📌"
                                                    </button>
                                                </div>
                                            }
                                        })
                                        .collect_view()}
                                </div>
                            </div>

                            <div>
                                <p class="mb-1 font-semibold uppercase tracking-wide text-zinc-400">"Footer totals"</p>
                                <div class="max-h-40 space-y-1 overflow-y-auto">
                                    {T::columns()
                                        .into_iter()
                                        .map(|column| {
                                            let key = column.key.to_string();
                                            let key_for_agg = key.clone();
                                            view! {
                                                <div class="flex items-center justify-between gap-2">
                                                    <span class="truncate text-zinc-500">{column.label}</span>
                                                    <select
                                                        class="rounded border border-zinc-200 bg-white px-1 py-0.5 text-[11px] dark:border-zinc-700 dark:bg-zinc-900"
                                                        prop:value=move || format!(
                                                            "{:?}",
                                                            aggregations.with(|kinds| {
                                                                kinds.get(&key_for_agg).copied().unwrap_or(AggregationKind::None)
                                                            })
                                                        )
                                                        on:change=move |event| {
                                                            let raw = event_target_value(&event);
                                                            let kind = AggregationKind::ALL
                                                                .into_iter()
                                                                .find(|kind| format!("{kind:?}") == raw)
                                                                .unwrap_or(AggregationKind::None);
                                                            let key = key.clone();
                                                            aggregations.update(|kinds| {
                                                                if kind == AggregationKind::None {
                                                                    kinds.remove(&key);
                                                                } else {
                                                                    kinds.insert(key, kind);
                                                                }
                                                            });
                                                        }
                                                    >
                                                        {AggregationKind::ALL
                                                            .into_iter()
                                                            .map(|kind| view! {
                                                                <option value=format!("{kind:?}")>{kind.label()}</option>
                                                            })
                                                            .collect_view()}
                                                    </select>
                                                </div>
                                            }
                                        })
                                        .collect_view()}
                                </div>
                            </div>
                        </div>
                    </details>
                </div>
            </div>

            <SavedViewsBar
                views=Signal::derive(move || views.get())
                active_query=Signal::derive(move || query_text.get())
                on_select_query=on_select_query
                on_save_current_view=on_save_view
                on_delete_view=on_delete_view
            />

            <VisualFilterBuilder columns=T::columns() query=query_text />

            {move || {
                if data.with(Vec::is_empty) {
                    return None;
                }
                list_error.get().map(|message| {
                    let title = match error_kind.get().unwrap_or(ListErrorKind::Other) {
                        ListErrorKind::Unauthorized => "Authentication required",
                        ListErrorKind::AccessDenied => "Access denied",
                        ListErrorKind::NotFound => "Resource not found",
                        ListErrorKind::Network => "Network error",
                        ListErrorKind::Other => "Could not refresh records",
                    };
                    view! {
                        <ErrorRetryState
                            title=title
                            error_message=Signal::derive(move || message.clone())
                            on_retry=on_retry_list
                            compact=true
                        />
                    }
                })
            }}

            <div class="flex items-center justify-between text-xs text-zinc-500">
                <span>
                    {move || {
                        if loading.get() {
                            "Loading rows…".to_string()
                        } else {
                            format!(
                                "{} of {} rows • {} selected",
                                filtered_count.get(),
                                total.get(),
                                selection.count(),
                            )
                        }
                    }}
                </span>
                <div class="flex items-center gap-2">
                    <Button
                        variant=ButtonVariant::Outline
                        size=ButtonSize::Sm
                        disabled=bool_signal(move || {
                            has_pending_undo.get() || !undo.get_value().can_undo()
                        })
                        on_click=Callback::new(move |_| {
                            if let Some(label) = run_undo(false) {
                                toaster.info("Undo", label);
                            }
                        })
                    >
                        "↶ Undo"
                    </Button>
                    <Button
                        variant=ButtonVariant::Outline
                        size=ButtonSize::Sm
                        disabled=bool_signal(move || {
                            has_pending_undo.get() || !undo.get_value().can_redo()
                        })
                        on_click=Callback::new(move |_| {
                            if let Some(label) = run_undo(true) {
                                toaster.info("Redo", label);
                            }
                        })
                    >
                        "↷ Redo"
                    </Button>
                    <Button
                        variant=ButtonVariant::Outline
                        size=ButtonSize::Sm
                        on_click=Callback::new(move |_| on_export.run(ExportFormat::CsvExcel))
                    >
                        "⬇ Export all"
                    </Button>
                    <Button
                        variant=ButtonVariant::Outline
                        size=ButtonSize::Sm
                        title="Bulk import from CSV".to_string()
                        on_click=open_import
                    >
                        "⬆ Import"
                    </Button>
                </div>
            </div>

            {move || match body_state.get() {
                BodyState::Error(ListErrorKind::Unauthorized) => view! {
                    <UnauthorizedState
                        detail=Signal::derive(move || list_error.get().unwrap_or_default())
                        on_retry=on_retry_list
                    />
                }
                .into_any(),
                BodyState::Error(ListErrorKind::AccessDenied) => view! {
                    <AccessDeniedState
                        detail=Signal::derive(move || list_error.get().unwrap_or_default())
                        current_role=role.get().to_string()
                        on_retry=on_retry_list
                    />
                }
                .into_any(),
                BodyState::Error(ListErrorKind::NotFound) => view! {
                    <NotFoundState
                        path_or_id=Signal::derive(|| T::RESOURCE_NAME.to_string())
                    />
                }
                .into_any(),
                BodyState::Error(ListErrorKind::Network | ListErrorKind::Other) => view! {
                    <ErrorRetryState
                        error_message=Signal::derive(move || list_error.get().unwrap_or_default())
                        on_retry=on_retry_list
                    />
                }
                .into_any(),
                BodyState::Loading(columns, row_height_px) => view! {
                    <GridSkeleton
                        columns=columns
                        rows=10
                        row_height_px=f64::from(row_height_px)
                    />
                }
                .into_any(),
                BodyState::Empty => view! {
                    <EmptyResourceState
                        resource_label=T::RESOURCE_LABEL
                        on_import_click=open_import
                        on_file_dropped=on_drop_import
                        drop_generation=Signal::derive(move || import_session.get())
                        accepted_extensions=&["csv"]
                    />
                }
                .into_any(),
                BodyState::FilteredEmpty => view! {
                    <FilteredEmptyState
                        active_query=Signal::derive(move || query_text.get())
                        on_clear_filters=on_clear_filters
                    />
                }
                .into_any(),
                BodyState::Content(ViewMode::Kanban) => view! {
                    <div>
                        {admin_ui::kanban_board::<T>(
                            filtered,
                            Signal::derive(move || {
                                T::kanban_group_field().unwrap_or_default().to_string()
                            }),
                            T::kanban_sum_field(),
                            can_edit,
                            Callback::new(move |(id, field, value)| {
                                commit_field.run((id, field, value));
                            }),
                            Callback::new(move |record: T| editing.set(Some(record))),
                        )}
                    </div>
                }
                .into_any(),
                BodyState::Content(ViewMode::Tree) => view! {
                    <div>
                        {virtual_tree_grid::<T>(
                            filtered,
                            selection,
                            Callback::new(move |record: T| editing.set(Some(record))),
                            expanded,
                            Signal::derive(move || loading.get()),
                            520.0,
                            44.0,
                            6,
                        )}
                    </div>
                }
                .into_any(),
                BodyState::Content(ViewMode::Calendar) => {
                    if let Some(date_field) = calendar_field {
                        view! {
                            <div>
                                {calendar_view::<T>(
                                    filtered,
                                    date_field,
                                    can_reschedule,
                                    on_reschedule,
                                    Callback::new(move |record: T| editing.set(Some(record))),
                                )}
                            </div>
                        }
                        .into_any()
                    } else {
                        view! { <div /> }.into_any()
                    }
                }
                BodyState::Content(ViewMode::Grid) => view! {
                    <div>
                        {virtual_data_grid::<T>(
                            filtered,
                            Signal::derive(move || sorts.get()),
                            Callback::new(move |next_sorts| set_sorts.set(next_sorts)),
                            Callback::new(move |record: T| editing.set(Some(record))),
                            can_edit,
                            Signal::derive(move || loading.get()),
                            role,
                            selection,
                            Callback::new(move |(id, field, value)| {
                                commit_field.run((id, field, value));
                            }),
                            540.0,
                            48.0,
                            6,
                            Signal::derive(move || aggregations.get()),
                            Signal::derive(move || hidden_columns.get()),
                            column_layout,
                            Signal::derive(move || density.get()),
                            detail_renderer,
                        )}
                    </div>
                }
                .into_any(),
            }}

            <BulkActionToolbar
                selected_count=Signal::derive(move || selection.count())
                total_filtered_count=filtered_count
                select_fields=kanban_fields
                can_edit=can_edit
                can_delete=can_delete
                delete_blocked=Signal::derive(move || {
                    if rows_match_current_source.get() {
                        None
                    } else if loading.get() || is_revalidating.get() {
                        Some("Refreshing…")
                    } else {
                        Some("Reload required")
                    }
                })
                on_select_all_filtered=on_select_all
                on_clear_selection=on_clear_selection
                on_bulk_update_field=on_bulk_update
                on_export=on_export
                on_bulk_delete=on_request_bulk_delete
            />

            <ConfirmDialog
                is_open=Signal::derive(move || pending_delete.with(Option::is_some))
                title=format!("Delete selected {}?", T::RESOURCE_LABEL.to_ascii_lowercase())
                description=Signal::derive(move || {
                    let count = pending_delete
                        .with(|entry| entry.as_ref().map_or(0, |(_, ids)| ids.len()));
                    let noun = if count == 1 { "record" } else { "records" };
                    let label = T::RESOURCE_LABEL.to_ascii_lowercase();
                    format!(
                        "This permanently removes {count} selected {noun} from {label} and cannot be undone."
                    )
                })
                confirm_label="Delete"
                cancel_label="Cancel"
                destructive=true
                on_cancel=on_cancel_bulk_delete
                on_confirm=on_confirm_bulk_delete
            />

            {admin_ui::import_modal::import_dialog_with_file::<T>(
                Signal::derive(move || import_open.get()),
                Some(dropped_import),
                Callback::new(move |_| import_open.set(false)),
                on_import,
            )}

            <Sheet
                is_open=Signal::derive(move || editing.get().is_some())
                on_close=close_drawer
                title=format!("Edit {}", T::RESOURCE_LABEL)
                description="Every mutation is validated, audited and optimistically applied."
            >
                {move || editing.get().map(|record| {
                    let record_id = record.record_id();
                    let engine = use_form(record.clone(), Some(T::validate));
                    let form = engine.form;
                    let is_dirty = form.is_dirty;
                    let is_submitting = form.is_submitting;
                    let submit = engine.handle_submit;
                    let on_valid = save_record;
                    let record_for_history = record_id.clone();

                    view! {
                        <div class="space-y-5">
                            <div class="flex items-center justify-between">
                                <div class="flex items-center gap-2">
                                    <Badge variant=BadgeVariant::Info>
                                        {format!("{} #{}", T::RESOURCE_LABEL, record_id)}
                                    </Badge>
                                    {move || {
                                        if is_dirty.get() {
                                            view! { <Badge variant=BadgeVariant::Warning>"Unsaved"</Badge> }
                                                .into_any()
                                        } else {
                                            view! { <span class="hidden" /> }.into_any()
                                        }
                                    }}
                                </div>
                                <div class="flex items-center rounded-lg border border-zinc-200 bg-zinc-100 p-0.5 text-xs dark:border-zinc-800 dark:bg-zinc-900">
                                    {["Fields", "History"]
                                        .into_iter()
                                        .enumerate()
                                        .map(|(index, label)| {
                                            let is_current = move || drawer_tab.get() == index;
                                            view! {
                                                <button
                                                    type="button"
                                                    class=move || format!(
                                                        "cursor-pointer rounded-md px-2.5 py-1 font-medium transition-colors {}",
                                                        if is_current() {
                                                            "bg-white text-zinc-900 shadow-2xs dark:bg-zinc-800 dark:text-zinc-50"
                                                        } else {
                                                            "text-zinc-500 hover:text-zinc-900 dark:hover:text-zinc-200"
                                                        },
                                                    )
                                                    on:click=move |_| drawer_tab.set(index)
                                                >
                                                    {label}
                                                </button>
                                            }
                                        })
                                        .collect_view()}
                                </div>
                            </div>

                            {move || {
                                if drawer_tab.get() == 0 {
                                    let form = form.clone();
                                    let submit = submit;
                                    let on_valid = on_valid;

                                    view! {
                                        <form
                                            class="space-y-4"
                                            on:submit=move |event| {
                                                event.prevent_default();
                                                submit.run(on_valid);
                                            }
                                        >
                                            {move || {
                                                if !auth.role.get().can_edit() {
                                                    view! {
                                                        <div class="rounded-lg border border-amber-500/30 bg-amber-500/10 p-3 text-xs text-amber-600 dark:text-amber-400">
                                                            <strong>"🔒 Viewer role active: "</strong>
                                                            "submitting triggers a 403 and an automatic rollback."
                                                        </div>
                                                    }
                                                    .into_any()
                                                } else {
                                                    view! { <span class="hidden" /> }.into_any()
                                                }
                                            }}

                                            {T::render_form(form.clone())}

                                            <div class="flex items-center justify-end gap-2 border-t border-zinc-100 pt-5 dark:border-zinc-900">
                                                <Button
                                                    variant=ButtonVariant::Outline
                                                    size=ButtonSize::Sm
                                                    on_click=close_drawer
                                                >
                                                    "Cancel"
                                                </Button>
                                                <Button
                                                    variant=ButtonVariant::Primary
                                                    size=ButtonSize::Sm
                                                    disabled=bool_signal(move || is_submitting.get())
                                                >
                                                    {move || {
                                                        if is_submitting.get() {
                                                            "Saving…"
                                                        } else {
                                                            "Save changes"
                                                        }
                                                    }}
                                                </Button>
                                            </div>
                                        </form>
                                    }
                                    .into_any()
                                } else {
                                    let target = record_for_history.clone();
                                    let history = Signal::derive(move || {
                                        revisions
                                            .get()
                                            .into_iter()
                                            .filter(|revision| revision.record_id == target)
                                            .collect::<Vec<_>>()
                                    });

                                    view! {
                                        <div>
                                            {admin_ui::revision_timeline::<T>(
                                                history,
                                                Callback::new(move |revision: RecordRevision<T>| {
                                                    on_valid.run(revision.snapshot_after);
                                                }),
                                            )}
                                        </div>
                                    }
                                    .into_any()
                                }
                            }}
                        </div>
                    }
                })}
            </Sheet>

            <div class="pt-2 text-center font-mono text-[10px] text-zinc-400">
                "Double-click a cell to edit • ⌘K commands • ⌘Z undo • ⌘⇧Z redo"
            </div>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::{can_start_calendar_drag, ListGeneration, PendingUndoQueue, ViewMode};

    #[test]
    fn view_mode_round_trips_storage_keys_and_falls_back_when_unsupported() {
        assert_eq!(ViewMode::from_storage("grid", false, false), ViewMode::Grid);
        assert_eq!(ViewMode::from_storage("tree", false, false), ViewMode::Tree);
        assert_eq!(
            ViewMode::from_storage("kanban", true, false),
            ViewMode::Kanban
        );
        assert_eq!(
            ViewMode::from_storage("kanban", false, false),
            ViewMode::Grid
        );
        assert_eq!(
            ViewMode::from_storage("calendar", false, true),
            ViewMode::Calendar
        );
        assert_eq!(
            ViewMode::from_storage("calendar", true, false),
            ViewMode::Grid
        );
        assert_eq!(
            ViewMode::from_storage("unknown", true, true),
            ViewMode::Grid
        );

        for mode in [
            ViewMode::Grid,
            ViewMode::Kanban,
            ViewMode::Tree,
            ViewMode::Calendar,
        ] {
            assert_eq!(ViewMode::from_storage(mode.storage_key(), true, true), mode);
            assert!(!mode.label().is_empty());
        }
    }

    #[test]
    fn view_mode_available_gates_kanban_and_calendar() {
        assert_eq!(
            ViewMode::available(false, false),
            vec![ViewMode::Grid, ViewMode::Tree]
        );
        assert_eq!(
            ViewMode::available(true, false),
            vec![ViewMode::Grid, ViewMode::Kanban, ViewMode::Tree]
        );
        assert_eq!(
            ViewMode::available(false, true),
            vec![ViewMode::Grid, ViewMode::Tree, ViewMode::Calendar]
        );
        assert_eq!(
            ViewMode::available(true, true),
            vec![
                ViewMode::Grid,
                ViewMode::Kanban,
                ViewMode::Tree,
                ViewMode::Calendar
            ]
        );
    }

    #[test]
    fn calendar_drag_blocks_readonly_and_invalidated_revisions_but_allows_epoch_recovery() {
        let gen0 = ListGeneration {
            source_epoch: 0,
            revision: 0,
        };
        assert!(!can_start_calendar_drag(false, Some(gen0), 0));
        assert!(!can_start_calendar_drag(true, None, 0));
        // Known cache invalidation blocks drag until the refreshed list arrives.
        assert!(!can_start_calendar_drag(true, Some(gen0), 1));
        // Matching revision allows dragging (including unhooked epoch drift) so
        // `on_reschedule` can trigger `invalidate_all()` recovery on drop.
        assert!(can_start_calendar_drag(true, Some(gen0), 0));
    }

    #[test]
    fn pending_undo_queue_drains_accepted_edits_in_initiation_order() {
        let gen0 = ListGeneration {
            source_epoch: 0,
            revision: 0,
        };
        let mut queue = PendingUndoQueue::new();
        assert!(!queue.has_pending());

        // Initiate inline edit (1), drawer save (2), bulk update (3).
        queue.reserve(gen0, 1);
        queue.reserve(gen0, 2);
        queue.reserve(gen0, 3);
        assert!(queue.has_pending());

        // Later edits finishing first wait behind earlier in-flight slots.
        assert!(queue.complete(gen0, 3, "bulk-3").is_empty());
        assert!(queue.complete(gen0, 2, "save-2").is_empty());
        assert!(queue.has_pending());

        // Once the earliest slot finishes, all contiguous ready commands drain
        // in initiation order so `bulk-3` lands on top of the undo stack.
        assert_eq!(
            queue.complete(gen0, 1, "inline-1"),
            vec!["inline-1", "save-2", "bulk-3"]
        );
        assert!(!queue.has_pending());
    }

    #[test]
    fn pending_undo_queue_drops_failed_edits_and_unblocks_later_ones() {
        let gen0 = ListGeneration {
            source_epoch: 0,
            revision: 0,
        };
        let mut queue = PendingUndoQueue::new();

        queue.reserve(gen0, 1);
        queue.reserve(gen0, 2);
        queue.reserve(gen0, 3);
        queue.reserve(gen0, 4);

        // 3 succeeds, 2 fails (still blocked by 1).
        assert!(queue.complete(gen0, 3, "cmd-3").is_empty());
        assert!(queue.cancel(gen0, 2).is_empty());
        // 1 fails -> omits 1 and 2, flushes 3, keeps waiting on 4.
        assert_eq!(queue.cancel(gen0, 1), vec!["cmd-3"]);
        assert!(queue.has_pending());
        // 4 fails -> queue is empty with no command emitted.
        assert!(queue.cancel(gen0, 4).is_empty());
        assert!(!queue.has_pending());
    }

    #[test]
    fn pending_undo_queue_isolates_generations_and_ignores_stale_settlements() {
        let gen0 = ListGeneration {
            source_epoch: 0,
            revision: 0,
        };
        let gen1 = ListGeneration {
            source_epoch: 1,
            revision: 0,
        };
        let mut queue = PendingUndoQueue::new();

        queue.reserve(gen0, 1);
        queue.reserve(gen0, 2);
        assert!(queue.complete(gen0, 2, "old-2").is_empty());

        // Reserving in a newer generation discards older buffered slots.
        queue.reserve(gen1, 3);
        assert_eq!(queue.generation(), Some(gen1));
        assert!(queue.complete(gen0, 1, "old-1").is_empty());
        assert!(queue.cancel(gen0, 1).is_empty());
        assert!(!queue.clear_if_generation(gen0));
        assert!(queue.has_pending());

        // Newer generation still drains cleanly.
        assert_eq!(queue.complete(gen1, 3, "new-3"), vec!["new-3"]);
        assert!(!queue.has_pending());

        // Matching clear_if_generation drops buffered slots on unhooked drift
        // without releasing them.
        queue.reserve(gen1, 4);
        queue.reserve(gen1, 5);
        assert!(queue.complete(gen1, 5, "buffered-5").is_empty());
        assert!(queue.clear_if_generation(gen1));
        assert!(!queue.has_pending());
        assert_eq!(queue.generation(), None);
        assert!(queue.cancel(gen1, 4).is_empty());
        assert!(queue.complete(gen1, 4, "late-4").is_empty());
    }
}
