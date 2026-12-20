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
use admin_core::trash::{is_soft_deleted, iso_timestamp_now, soft_delete_in_place, TrashFilter};
use admin_core::{
    compute_record_diff, AdminResource, AuditAction, AuditStatus, BatchDeleteRequest,
    BatchUpdateRequest, DataError, DataProviderExt, ExportFormat, GetListParams, ParsedSmartQuery,
    RecordId, RecordRevision, SavedViewPreset, SharedProvider, Sort,
};
use admin_forms::{
    decide_autosave, form_draft_key, use_form, AutoSaveConfig, AutoSaveDecision, AutoSaveMode,
    AutoSaveStatus, DecodedDraft, FieldErrors, FormContext, FormDraftEnvelope,
};
use admin_grid::{
    virtual_data_grid, virtual_tree_grid, DetailRenderer, SelectionController,
    PINNED_DEFAULT_WIDTH_PX,
};
use admin_query::QueryClient;
use admin_ui::{
    clear_form_draft, clear_form_draft_if_matches, load_form_draft, load_saved_views_versioned,
    persist_preferences, persist_saved_views, recycle_bin_purge_scope, save_form_draft,
    trigger_browser_export, AccessDeniedState, AutoSaveIndicator, Badge, BadgeVariant,
    BulkActionToolbar, Button, ButtonSize, ButtonVariant, ConfirmDialog, EmptyResourceState,
    ErrorRetryState, FilteredEmptyState, GridSkeleton, Input, ListErrorKind, NotFoundState,
    RecycleBinDrawer, RecycleBinPurgeScope, RecycleBinQuery, SavedViewsBar, Sheet, ToastController,
    ToastVariant, TopLoadingBar, UnauthorizedState, VisualFilterBuilder,
};
use gloo_timers::future::TimeoutFuture;
use leptos::prelude::*;
use serde::{de::DeserializeOwned, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use crate::auth_context::{AuditController, AuthController};
use crate::calendar_view::calendar_view;
use crate::undo_stack::{
    UndoApplyCallbacks, UndoApplyOutcome, UndoCommand, UndoRedoController, UndoTransition,
};
use crate::unsaved_guard::{UnsavedChangesDialog, UnsavedChangesGuard};
use crate::use_list::{use_list, ListGeneration};

const RECYCLE_BIN_SEARCH_DEBOUNCE_MS: u32 = 120;

fn recycle_bin_list_params_with_id_field(
    query: &RecycleBinQuery,
    id_field: &'static str,
) -> GetListParams {
    // A unique key keeps pages stable even when a provider's scan order changes.
    let mut params = GetListParams::new(query.page, query.per_page.max(1))
        .with_trash(TrashFilter::DeletedOnly)
        .with_sort(Some(Sort::asc(id_field)));
    if !query.search.trim().is_empty() {
        params = params.with_search(query.search.clone());
    }
    params
}

#[cfg(test)]
fn recycle_bin_list_params(query: &RecycleBinQuery) -> GetListParams {
    recycle_bin_list_params_with_id_field(query, "id")
}

fn recycle_bin_list_params_for<T: AdminResource>(query: &RecycleBinQuery) -> GetListParams {
    recycle_bin_list_params_with_id_field(query, T::id_field())
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum PendingDelete {
    Bulk(ListGeneration, Vec<RecordId>),
    Single {
        session_id: u64,
        generation: ListGeneration,
        id: RecordId,
    },
}

impl PendingDelete {
    fn generation(&self) -> ListGeneration {
        match self {
            Self::Bulk(generation, _) | Self::Single { generation, .. } => *generation,
        }
    }

    fn count(&self) -> usize {
        match self {
            Self::Bulk(_, ids) => ids.len(),
            Self::Single { .. } => 1,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum PendingPurge {
    Single {
        generation: ListGeneration,
        query_generation: u64,
        query: RecycleBinQuery,
        snapshot_token: u64,
        id: RecordId,
    },
    Many {
        generation: ListGeneration,
        query_generation: u64,
        query: RecycleBinQuery,
        snapshot_token: u64,
        ids: Vec<RecordId>,
        scope: RecycleBinPurgeScope,
    },
}

impl PendingPurge {
    fn generation(&self) -> ListGeneration {
        match self {
            Self::Single { generation, .. } | Self::Many { generation, .. } => *generation,
        }
    }

    fn query(&self) -> &RecycleBinQuery {
        match self {
            Self::Single { query, .. } | Self::Many { query, .. } => query,
        }
    }

    fn query_generation(&self) -> u64 {
        match self {
            Self::Single {
                query_generation, ..
            }
            | Self::Many {
                query_generation, ..
            } => *query_generation,
        }
    }

    fn snapshot_token(&self) -> u64 {
        match self {
            Self::Single { snapshot_token, .. } | Self::Many { snapshot_token, .. } => {
                *snapshot_token
            }
        }
    }

    fn overlaps(&self, ids: &[RecordId]) -> bool {
        match self {
            Self::Single { id, .. } => ids.contains(id),
            Self::Many { ids: requested, .. } => requested.iter().any(|id| ids.contains(id)),
        }
    }
}

/// Recover an epoch drift only while the published drawer snapshot still needs
/// revalidation. A snapshot already loaded at the live epoch owns its own
/// confirmations and must not be invalidated by an older mutation failure.
fn epoch_drift_needs_invalidation(
    expected: ListGeneration,
    current: Option<ListGeneration>,
    current_trash: Option<ListGeneration>,
) -> bool {
    let Some(current) = current else {
        return false;
    };
    current.revision == expected.revision
        && current.source_epoch != expected.source_epoch
        && current_trash != Some(current)
}

/// Return the exact ID for a definite single-row failure while the live source
/// generation still matches the request. The published drawer generation may
/// be absent during a replacement query; the failed ID must be retained until
/// a read started after the failure revalidates it. Bulk errors do not identify
/// which individual rows failed.
fn definite_failed_id(
    is_single: bool,
    error: &DataError,
    expected: ListGeneration,
    current: Option<ListGeneration>,
    requested: &[RecordId],
) -> Option<RecordId> {
    if !is_single
        || requested.len() != 1
        || !matches!(error, DataError::NotFound(_) | DataError::Conflict(_))
        || current != Some(expected)
    {
        return None;
    }
    requested.first().cloned()
}

/// A current read clears a failure block only when it returns the exact typed
/// ID and a record that is still soft-deleted. In particular, a numeric ID must
/// not be treated as the string ID `"1"` while REST identity handling is
/// deferred.
fn current_read_confirms_deleted(actual: &RecordId, expected: &RecordId, deleted: bool) -> bool {
    actual == expected && deleted
}

/// Sequence numbers wrap in the existing fetch counter. This comparison keeps
/// the high-water mark useful across that wrap without treating an older read
/// as a newer revalidation.
fn is_newer_fetch_token(token: u64, marker: u64) -> bool {
    token != marker && token.wrapping_sub(marker) < (1u64 << 63)
}

fn retain_revalidated_unavailable_ids(
    blocked: &mut HashSet<RecordId>,
    markers: &HashMap<RecordId, u64>,
    token: u64,
    revalidated_ids: &HashSet<RecordId>,
) {
    blocked.retain(|id| {
        let revalidated = markers.get(id).is_some_and(|failure_token| {
            is_newer_fetch_token(token, *failure_token) && revalidated_ids.contains(id)
        });
        !revalidated
    });
}

fn purge_request_is_current(
    request: &PendingPurge,
    current_generation: ListGeneration,
    current_query_generation: u64,
    current_query: &RecycleBinQuery,
    current_snapshot_token: u64,
) -> bool {
    request.generation() == current_generation
        && request.query_generation() == current_query_generation
        && request.query() == current_query
        && request.snapshot_token() == current_snapshot_token
}

fn purge_failure_invalidates_snapshot(
    request: &PendingPurge,
    current_generation: ListGeneration,
    current_trash_generation: ListGeneration,
    current_query_generation: u64,
    current_query: &RecycleBinQuery,
    current_snapshot_token: u64,
    current_fetch_token: u64,
) -> bool {
    current_fetch_token == request.snapshot_token()
        && current_trash_generation == request.generation()
        && purge_request_is_current(
            request,
            current_generation,
            current_query_generation,
            current_query,
            current_snapshot_token,
        )
}

fn purge_ids_are_current(
    is_single: bool,
    loaded_ids: &[RecordId],
    requested_ids: &[RecordId],
) -> bool {
    if requested_ids.is_empty() {
        return false;
    }
    if is_single {
        return loaded_ids.contains(&requested_ids[0]);
    }
    let loaded: HashSet<RecordId> = loaded_ids.iter().cloned().collect();
    let requested: HashSet<RecordId> = requested_ids.iter().cloned().collect();
    loaded.len() == requested_ids.len() && loaded == requested
}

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

    #[cfg_attr(not(test), allow(dead_code))]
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

#[derive(Clone, Debug, PartialEq, Eq)]
enum PendingDrawerAction<T> {
    Close,
    Open {
        record_id: RecordId,
        generation: ListGeneration,
    },
    Restore {
        snapshot: T,
        generation: ListGeneration,
    },
}

impl<T> PendingDrawerAction<T> {
    fn source_generation(&self) -> Option<ListGeneration> {
        match self {
            Self::Close => None,
            Self::Open { generation, .. } | Self::Restore { generation, .. } => Some(*generation),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LoadedDraftAction {
    Offer,
    ClearMatching,
    KeepHidden,
}

fn classify_loaded_draft<T: PartialEq>(
    draft: &T,
    current: &T,
    write_in_flight: bool,
) -> LoadedDraftAction {
    if draft != current {
        LoadedDraftAction::Offer
    } else if write_in_flight {
        LoadedDraftAction::KeepHidden
    } else {
        LoadedDraftAction::ClearMatching
    }
}

fn is_dirty_or_diverged<T: PartialEq>(
    is_dirty: bool,
    current: &T,
    in_flight_snapshot: Option<&T>,
) -> bool {
    is_dirty || in_flight_snapshot.is_some_and(|submitted| current != submitted)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct AutoSaveInputs {
    values_rev: u64,
    is_dirty: bool,
    can_edit: bool,
    schedule_tick: u64,
    prompt_open: bool,
}

impl AutoSaveInputs {
    fn only_prompt_toggled(self, prev: Option<Self>) -> bool {
        prev.is_some_and(|prior| {
            prior.prompt_open != self.prompt_open
                && prior.values_rev == self.values_rev
                && prior.is_dirty == self.is_dirty
                && prior.can_edit == self.can_edit
                && prior.schedule_tick == self.schedule_tick
        })
    }
}

fn next_needs_autosave(
    prev_needs: bool,
    mode: AutoSaveMode,
    inputs: AutoSaveInputs,
    only_prompt_toggled: bool,
    saving_now: bool,
    skip_restored_draft: bool,
) -> bool {
    if !inputs.is_dirty || skip_restored_draft || mode == AutoSaveMode::Off {
        return false;
    }
    if !only_prompt_toggled && !saving_now && inputs.can_edit {
        return true;
    }
    prev_needs
}

/// Computes the next [`AutoSaveStatus`] after form values, dirtiness, or edit
/// permission change. Returns `None` when the existing status should remain
/// unchanged (for example preserving `Saved` after a clean commit or `Saving`
/// while a pessimistic `AutoCommit` is in flight).
fn next_status_on_change(
    current: &AutoSaveStatus,
    mode: AutoSaveMode,
    is_dirty: bool,
    auto_saving: bool,
    just_restored_at: Option<&str>,
) -> Option<AutoSaveStatus> {
    if !is_dirty {
        return match current {
            AutoSaveStatus::Idle | AutoSaveStatus::Saved { .. } => None,
            AutoSaveStatus::Saving if auto_saving => None,
            _ => Some(AutoSaveStatus::Idle),
        };
    }
    if auto_saving {
        return None;
    }
    if let Some(saved_at) = just_restored_at {
        if mode == AutoSaveMode::Draft {
            let next = AutoSaveStatus::SavedDraft {
                saved_at: saved_at.to_string(),
            };
            return (*current != next).then_some(next);
        }
    }
    (*current != AutoSaveStatus::Dirty).then_some(AutoSaveStatus::Dirty)
}

fn resolve_restore_generation(
    origin_epoch: u64,
    current: ListGeneration,
) -> Option<ListGeneration> {
    (origin_epoch == current.source_epoch).then_some(current)
}

/// Tracks records with an in-flight mutation, indexed by `source_epoch` (without
/// invalidation revision) so conflict checks borrow `&RecordId` with zero
/// per-ID allocation and same-epoch cache invalidations cannot admit overlapping
/// writes.
#[derive(Default)]
struct InFlightEdits {
    by_epoch: HashMap<u64, HashSet<RecordId>>,
}

impl InFlightEdits {
    fn contains(&self, id: &RecordId, source_epoch: u64) -> bool {
        self.by_epoch
            .get(&source_epoch)
            .is_some_and(|ids| ids.contains(id))
    }

    fn insert(&mut self, id: RecordId, source_epoch: u64) {
        self.by_epoch.entry(source_epoch).or_default().insert(id);
    }

    fn remove(&mut self, id: &RecordId, source_epoch: u64) {
        if let Some(ids) = self.by_epoch.get_mut(&source_epoch) {
            ids.remove(id);
            if ids.is_empty() {
                self.by_epoch.remove(&source_epoch);
            }
        }
    }

    fn try_reserve_all<'a>(
        &mut self,
        ids: impl IntoIterator<Item = &'a RecordId>,
        source_epoch: u64,
    ) -> Option<Vec<RecordId>> {
        let mut unique = Vec::new();
        let mut seen = HashSet::new();
        let existing = self.by_epoch.get(&source_epoch);
        for id in ids {
            if !seen.insert(id) {
                continue;
            }
            if existing.is_some_and(|set| set.contains(id)) {
                return None;
            }
            unique.push(id);
        }
        let owned: Vec<RecordId> = unique.into_iter().cloned().collect();
        if !owned.is_empty() {
            let entry = self.by_epoch.entry(source_epoch).or_default();
            entry.extend(owned.iter().cloned());
        }
        Some(owned)
    }

    fn release_all(&mut self, ids: &[RecordId], source_epoch: u64) {
        if let Some(set) = self.by_epoch.get_mut(&source_epoch) {
            for id in ids {
                set.remove(id);
            }
            if set.is_empty() {
                self.by_epoch.remove(&source_epoch);
            }
        }
    }
}

/// Draft snapshots owned by the currently open drawer session so cleanup on
/// save, clean revert, or discard confirmation never removes a newer draft
/// written in another tab.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ActiveDrawerDrafts<T> {
    session_id: u64,
    /// Last draft written by this drawer session (`AutoSaveMode::Draft`).
    written: Option<T>,
    /// Pre-existing draft accepted via the recovery banner's **Restore** button.
    restored: Option<T>,
}

impl<T> ActiveDrawerDrafts<T> {
    fn new(session_id: u64) -> Self {
        Self {
            session_id,
            written: None,
            restored: None,
        }
    }
}

fn clear_matching_drafts<T: DeserializeOwned + PartialEq>(key: &str, candidates: &[Option<&T>]) {
    for (idx, candidate) in candidates.iter().enumerate() {
        let Some(value) = candidate else {
            continue;
        };
        let already_checked = candidates[..idx]
            .iter()
            .flatten()
            .any(|prior| *prior == *value);
        if !already_checked && clear_form_draft_if_matches(key, *value) {
            return;
        }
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
    let autosave_config: AutoSaveConfig = use_context().unwrap_or_default();
    let unsaved_guard: Option<UnsavedChangesGuard> = use_context();
    let drawer_guard = UnsavedChangesGuard::new();
    // Optional host-supplied row-detail renderer (e.g. a master-detail child
    // sub-table). Absent → the grid's default RBAC-masked field summary.
    let detail_renderer: Option<DetailRenderer<T>> = use_context();

    let active_drawer_session = Arc::new(AtomicU64::new(0));
    let session_for_cleanup = active_drawer_session.clone();
    on_cleanup(move || {
        session_for_cleanup.fetch_add(1, Ordering::SeqCst);
    });
    let editing = RwSignal::new(Option::<(u64, ListGeneration, T)>::None);
    let active_drawer_drafts = StoredValue::new(Option::<ActiveDrawerDrafts<T>>::None);
    let drawer_tab = RwSignal::new(0usize);
    let pending_drawer_action = StoredValue::new(Option::<PendingDrawerAction<T>>::None);
    let selection = SelectionController::new();
    let expanded = RwSignal::new(HashSet::<RecordId>::new());
    // Grid presentation state. Hidden columns and aggregation choices are real
    // state (not CSS tricks): the grid filters and aggregates from these.
    // An initialization read, not a save: mounting this page must never
    // retire a pending edit another tab's transient change would trip.
    let preferences = StoredValue::new(admin_ui::preferences::observe_base());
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
    let pending_delete = RwSignal::new(Option::<PendingDelete>::None);
    let trash_open = RwSignal::new(false);
    let trash_rows = RwSignal::new(Vec::<T>::new());
    let trash_total = RwSignal::new(0u64);
    let trash_loading = RwSignal::new(false);
    let trash_error = RwSignal::new(Option::<String>::None);
    let trash_generation = RwSignal::new(Option::<ListGeneration>::None);
    let trash_snapshot_token = RwSignal::new(0u64);
    let trash_busy_ids = RwSignal::new(HashSet::<RecordId>::new());
    let trash_unavailable_ids = RwSignal::new(HashSet::<RecordId>::new());
    // Per-ID fetch markers for row-level reconciliation. A read that started
    // before one definite failure cannot clear that row's block, while a newer
    // failure for another row does not keep unrelated rows disabled.
    let trash_unavailable_fetch_tokens = RwSignal::new(HashMap::<RecordId, u64>::new());
    let trash_fetch_seq = StoredValue::new(Arc::new(AtomicU64::new(0)));
    // Orders current-row reconciliation independently of list-fetch tokens.
    // The per-ID high-water mark lets an older get_one clear only its own row;
    // a newer failure for the same typed ID always wins.
    let trash_reconciliation_seq = StoredValue::new(Arc::new(AtomicU64::new(0)));
    let trash_reconciliation_latest = StoredValue::new(HashMap::<RecordId, u64>::new());
    let trash_search_seq = StoredValue::new(Arc::new(AtomicU64::new(0)));
    let trash_refresh_tick = RwSignal::new(0u64);
    let trash_query = RwSignal::new(RecycleBinQuery::default());
    let trash_query_generation = RwSignal::new(0u64);
    let pending_purge = RwSignal::new(Option::<PendingPurge>::None);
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
            // Resolve it against the freshest stored layout first, so the
            // mounted grid and the saved layout agree on one value (a width
            // another tab saved wins; a Reset's fallback is adopted). A
            // non-reconciling read: choosing the width is not a write, so
            // it must not retire a pending resize — reconciliation stays
            // in the save path when the pin actually changes the record.
            let fresh_width = admin_ui::preferences::observe_base()
                .column_layout_for(T::RESOURCE_NAME)
                .widths
                .get(&key)
                .copied();
            let width = fresh_width.unwrap_or_else(|| {
                layout
                    .widths
                    .get(&key)
                    .copied()
                    .unwrap_or(PINNED_DEFAULT_WIDTH_PX)
            });
            layout.widths.insert(key.clone(), width);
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
    // effect per field, each re-reading the freshest shared record
    // (`commit_base`: stored writes from other tabs, plus any session
    // fields storage has not accepted yet). Writers outside this page (the
    // theme toggle, Settings) persist without touching our signals, so a
    // monolithic write would replay this tab's snapshot of unrelated fields
    // over their newer values on every layout edit.
    let previous_layout =
        StoredValue::new(preferences.get_value().column_layout_for(T::RESOURCE_NAME));
    let mut density_hydrated = false;
    Effect::new(move |_| {
        let now = density.get();
        // The first run is initialization: no intent, so no reconciling
        // read (and no write).
        if !density_hydrated {
            density_hydrated = true;
            return;
        }
        // One storage read serves the decision and the write: a no-op
        // click installs no reconciliation, so a pending edit it did not
        // write stays eligible for retry.
        let Some((base, next, ())) = admin_ui::preferences::commit_base_if_changed(|base| {
            let mut next = base.clone();
            next.density = now;
            (next, ())
        }) else {
            return;
        };
        admin_ui::preferences::mark_pending(&base, &next);
        if !persist_preferences(&next) {
            // Storage can be unavailable (private mode); the UI keeps
            // working, it just will not survive a reload.
        }
    });
    let previous_hidden = RwSignal::new(hidden_columns.get_untracked());
    Effect::new(move |_| {
        let mounted = hidden_columns.get();
        // Persist only the membership this signal just changed: the mounted
        // list can lag another tab's fresh hides, and replaying the whole
        // list would mark (and retry) shows this grid never made.
        let changed: Vec<String> = previous_hidden
            .get_untracked()
            .symmetric_difference(&mounted)
            .cloned()
            .collect();
        previous_hidden.set(mounted.clone());
        if changed.is_empty() {
            return;
        }
        let apply_changed = |base: &admin_core::config::WorkspacePreferences| {
            let mut next = base.clone();
            let mut list = next.hidden_columns_for(T::RESOURCE_NAME);
            for field in &changed {
                if mounted.contains(field) {
                    if !list.contains(field) {
                        list.push(field.clone());
                    }
                } else {
                    list.retain(|existing| existing != field);
                }
            }
            next.set_hidden_columns(T::RESOURCE_NAME, list);
            next
        };
        // One storage read for decision and write: a no-op membership
        // change installs no reconciliation — a pending edit it did not
        // write stays eligible.
        let Some((base, next, ())) =
            admin_ui::preferences::commit_base_if_changed(|base| (apply_changed(base), ()))
        else {
            return;
        };
        admin_ui::preferences::mark_pending(&base, &next);
        if !persist_preferences(&next) {
            // Storage can be unavailable (private mode); the UI keeps
            // working, it just will not survive a reload.
        }
    });
    Effect::new(move |_| {
        let layout = column_layout.get();
        let previous = previous_layout.get_value();
        // Mount (or an echo of the stored value): nothing changed, so
        // there is no intent — skip the reconciling read entirely.
        if layout == previous {
            return;
        }
        // Build the candidate a write would produce from `base`: this
        // tab's deltas since `previous` patched onto the layout `base`
        // actually holds.
        let build = |base: &admin_core::config::WorkspacePreferences| {
            let mut next = base.clone();
            // Patch what this tab changed onto the freshest record: the signal
            // holds a mounted snapshot for columns this tab never touched, and
            // writing those back would clobber widths other tabs saved.
            let mut merged_layout = next.column_layout_for(T::RESOURCE_NAME);
            let newly_pinned: Vec<String> = layout
                .pinned
                .iter()
                .filter(|pin| !previous.pinned.contains(pin))
                .cloned()
                .collect();
            if layout.widths != previous.widths {
                for (column, width) in &layout.widths {
                    // A pin-derived width is a fallback, never a resize: the
                    // pin block below supplies it only where the fresh layout
                    // has none, so a concurrent width from another tab wins.
                    if previous.widths.get(column) != Some(width) && !newly_pinned.contains(column)
                    {
                        merged_layout.widths.insert(column.clone(), *width);
                    }
                }
            }
            // Reorder intent lives in the relative sequence of the surviving
            // columns (or in a column set that grew) — never in a pure
            // removal: an unpin prunes a retired key from the mounted order,
            // and that cleanup is not an arrow move. Computed only when the
            // order actually changed, with membership sets, so a width-only
            // edit never pays for the diff.
            let mut explicit_order_edit = false;
            if layout.order != previous.order {
                let mounted_set: HashSet<&String> = layout.order.iter().collect();
                let previous_set: HashSet<&String> = previous.order.iter().collect();
                let survivors_changed = {
                    let mounted: Vec<&String> = layout
                        .order
                        .iter()
                        .filter(|key| previous_set.contains(key))
                        .collect();
                    let before: Vec<&String> = previous
                        .order
                        .iter()
                        .filter(|key| mounted_set.contains(key))
                        .collect();
                    mounted != before
                };
                let order_set_grew = layout.order.iter().any(|key| !previous_set.contains(key));
                if newly_pinned.is_empty() && (survivors_changed || order_set_grew) {
                    // An explicit reorder (column arrows): this tab edited the
                    // sequence itself and owns it.
                    merged_layout.order = layout.order.clone();
                    explicit_order_edit = true;
                } else if newly_pinned.is_empty() {
                    // Stale-key cleanup only: drop the keys no longer declared
                    // as columns. A valid key merely absent from the mounted
                    // order (another tab's newer or reordered columns) stays,
                    // in the fresh sequence.
                    let declared: HashSet<&str> =
                        T::columns().iter().map(|column| column.key).collect();
                    merged_layout
                        .order
                        .retain(|key| declared.contains(key.as_str()));
                } else {
                    // A pin only places its own key: every other column keeps
                    // the fresh order, so a rejected pin cannot replay this
                    // tab's stale sequence over another tab's reorder.
                    for pin in &newly_pinned {
                        if let Some(at) = layout.order.iter().position(|key| key == pin) {
                            merged_layout.order.retain(|key| key != pin);
                            let at = at.min(merged_layout.order.len());
                            merged_layout.order.insert(at, pin.clone());
                        }
                    }
                }
            }
            if layout.pinned != previous.pinned {
                // Per-pin membership: only the pins this tab changed are
                // applied to the fresh list, so another tab's pin survives a
                // write this tab makes for a different column.
                for pin in &newly_pinned {
                    if !merged_layout.pinned.contains(pin) {
                        merged_layout.pinned.push(pin.clone());
                    }
                }
                for pin in previous
                    .pinned
                    .iter()
                    .filter(|pin| !layout.pinned.contains(pin))
                {
                    merged_layout.pinned.retain(|existing| existing != pin);
                }
                // A newly pinned column must carry an explicit width into the
                // saved layout too: a fresh layout that lost it (a Reset in
                // another tab) would reload onto the fallback while the mounted
                // grid keeps showing the width the user sees.
                for pin in &newly_pinned {
                    if !merged_layout.widths.contains_key(pin) {
                        let width = layout
                            .widths
                            .get(pin)
                            .copied()
                            .unwrap_or(PINNED_DEFAULT_WIDTH_PX);
                        merged_layout.widths.insert(pin.clone(), width);
                    }
                }
            }
            let removed_pins: Vec<String> = previous
                .pinned
                .iter()
                .filter(|pin| !layout.pinned.contains(pin))
                .cloned()
                .collect();

            next.set_column_layout(T::RESOURCE_NAME, merged_layout);
            (next, (newly_pinned, removed_pins, explicit_order_edit))
        };
        // One storage read serves the decision and the write: the
        // candidate is built from the same snapshot the reconciliation
        // plans against, and a no-op click installs no reconciliation —
        // a pending edit it did not write stays eligible.
        let Some((base, next, (newly_pinned, removed_pins, explicit_order_edit))) =
            admin_ui::preferences::commit_base_if_changed(build)
        else {
            if let Some(mut slot) = previous_layout.try_write_value() {
                *slot = layout;
            }
            return;
        };
        if let Some(mut slot) = previous_layout.try_write_value() {
            *slot = layout;
        }
        admin_ui::preferences::mark_pending(&base, &next);
        // A pin's fallback width (the fresh layout had none) is written
        // but never owned: an explicit resize marker predating the pin
        // keeps retrying, while the fallback must not overwrite a width
        // another tab saves later.
        for pin in &newly_pinned {
            admin_ui::preferences::mark_pin_edit(T::RESOURCE_NAME, pin);
            if !base
                .column_layout_for(T::RESOURCE_NAME)
                .widths
                .contains_key(pin)
            {
                admin_ui::preferences::clear_column_width_marker(T::RESOURCE_NAME, pin);
            }
        }
        for pin in &removed_pins {
            admin_ui::preferences::mark_pin_edit(T::RESOURCE_NAME, pin);
        }
        if explicit_order_edit {
            admin_ui::preferences::mark_column_order_edit(T::RESOURCE_NAME);
        }
        if !persist_preferences(&next) {
            // Storage can be unavailable (private mode); the UI keeps
            // working, it just will not survive a reload.
        }
    });
    let mut view_initialised = false;
    Effect::new(move |_| {
        let storage_key = view_mode.get().storage_key();
        // The first run only reflects the stored view into the selector:
        // a mount-time fallback (an empty `default_view`, a Reset) is not
        // an explicit choice and must never claim ownership of the view.
        if !view_initialised {
            view_initialised = true;
            return;
        }
        // One storage read for decision and write: re-selecting the
        // stored view installs no reconciliation — nothing written,
        // nothing retired.
        let Some((base, next, ())) = admin_ui::preferences::commit_base_if_changed(|base| {
            let mut next = base.clone();
            next.set_view(T::RESOURCE_NAME, storage_key);
            (next, ())
        }) else {
            return;
        };
        admin_ui::preferences::mark_pending(&base, &next);
        // The effect only writes on an explicit selection: mark it even
        // when the resolved view equals the default — a missing entry
        // being created resolves to `grid` on both sides — so a failed
        // save can retry the choice instead of adopting another tab's
        // later view.
        admin_ui::preferences::mark_view_edit(T::RESOURCE_NAME);
        if !persist_preferences(&next) {
            // Storage can be unavailable (private mode); the UI keeps
            // working, it just will not survive a reload.
        }
    });
    let revisions = RwSignal::new(Vec::<(u64, RecordRevision<T>)>::new());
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
                            if T::supports_soft_delete() && is_soft_deleted(&record) {
                                set_data.update(|rows| {
                                    rows.retain(|row| row.record_id() != id);
                                });
                            } else {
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
            }
            if T::supports_soft_delete() {
                if trash_open.get_untracked() && auth.role.get_untracked().can_delete() {
                    trash_refresh_tick.update(|tick| *tick = tick.wrapping_add(1));
                } else {
                    trash_generation.set(None);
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
    let in_flight_edits = StoredValue::new(InFlightEdits::default());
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
    let fetch_trash = Callback::new(move |()| {
        if !T::supports_soft_delete() || !can_delete.try_get_untracked().unwrap_or(false) {
            return;
        }
        let query = trash_query.get_untracked();
        let target_gen = current_source_generation();
        let token =
            trash_fetch_seq.with_value(|seq| seq.fetch_add(1, Ordering::SeqCst).wrapping_add(1));
        // An immediate refresh also supersedes any timer still waiting for a
        // debounced search to fire.
        trash_search_seq.with_value(|seq| {
            seq.fetch_add(1, Ordering::SeqCst);
        });
        // A refresh can replace the rows behind an open confirmation. Always
        // require the operator to review the newly loaded page before purging.
        pending_purge.set(None);
        trash_loading.set(true);
        trash_error.set(None);
        if trash_generation.get_untracked() != Some(target_gen) {
            trash_rows.set(Vec::new());
            trash_total.set(0);
        }
        let provider = provider.get_value();
        let query_client = query_client.get_value();
        let seq_counter = trash_fetch_seq.get_value();
        leptos::task::spawn_local(async move {
            let params = recycle_bin_list_params_for::<T>(&query);
            let result = provider.get_list::<T>(T::RESOURCE_NAME, params).await;
            if seq_counter.load(Ordering::SeqCst) != token {
                return;
            }
            let Some(still_open) = trash_open.try_get_untracked() else {
                return;
            };
            if !still_open || !can_delete.try_get_untracked().unwrap_or(false) {
                let _ = trash_loading.try_set(false);
                return;
            }
            let Some(live_rev) = invalidation_revision.try_get_untracked() else {
                let _ = trash_loading.try_set(false);
                return;
            };
            let live_epoch = provider.source_epoch();
            if live_rev != target_gen.revision || live_epoch != target_gen.source_epoch {
                let _ = trash_generation.try_set(None);
                let _ = trash_loading.try_set(false);
                if live_rev == target_gen.revision {
                    query_client.invalidate_all();
                }
                return;
            }
            // The sequence guard covers normal query changes; this check also
            // covers a query replaced without going through the callback.
            if trash_query.try_get_untracked() != Some(query.clone()) {
                return;
            }
            match result {
                Ok(page) => {
                    let clamped = query.clamped(page.total);
                    if clamped != query {
                        // The current page no longer exists (for example after
                        // the last row on it was restored). Load the clamped
                        // page rather than publishing an empty, invalid page.
                        let _ = trash_query.try_set(clamped);
                        let _ = trash_query_generation.try_update(|generation| {
                            *generation = generation.wrapping_add(1);
                        });
                        let _ = trash_generation.try_set(None);
                        let _ = trash_rows.try_set(Vec::new());
                        let _ = trash_total.try_set(page.total);
                        let _ = trash_loading.try_set(false);
                        let _ = trash_refresh_tick.try_update(|tick| {
                            *tick = tick.wrapping_add(1);
                        });
                        return;
                    }
                    // Each published page gets a new identity so an older
                    // mutation cannot invalidate or dismiss a newer snapshot.
                    let revalidated_ids: HashSet<RecordId> = page
                        .data
                        .iter()
                        .filter(|row| is_soft_deleted(*row))
                        .map(AdminResource::record_id)
                        .collect();
                    let _ = trash_snapshot_token.try_set(token);
                    let _ = trash_rows.try_set(page.data);
                    let _ = trash_total.try_set(page.total);
                    let _ = trash_generation.try_set(Some(target_gen));
                    // Only a refresh started after a row's failure can
                    // revalidate that exact typed ID, and only when the page
                    // still contains that row as soft-deleted. Missing, active,
                    // and failed reads must not make it actionable again.
                    let _ = trash_unavailable_ids.try_update(|blocked| {
                        let _ = trash_unavailable_fetch_tokens.try_with_untracked(|markers| {
                            retain_revalidated_unavailable_ids(
                                blocked,
                                markers,
                                token,
                                &revalidated_ids,
                            );
                        });
                    });
                }
                Err(error) => {
                    let _ = trash_error.try_set(Some(error.to_string()));
                }
            }
            let _ = trash_loading.try_set(false);
        });
    });

    // A mutation can change the deleted rows without advancing the global
    // source revision. Invalidate the snapshot before re-reading so a failed
    // refresh cannot leave the old rows eligible for destructive actions.
    let invalidate_trash_after_mutation = move || {
        let _ = trash_generation.try_set(None);
        let _ = pending_purge.try_set(None);
    };

    let on_trash_query_change = Callback::new(move |next: RecycleBinQuery| {
        let previous = trash_query.get_untracked();
        if next == previous {
            return;
        }
        let search_changed = next.search != previous.search;
        pending_purge.set(None);
        trash_query.set(next);
        trash_query_generation.update(|generation| {
            *generation = generation.wrapping_add(1);
        });
        trash_generation.set(None);
        trash_rows.set(Vec::new());
        trash_total.set(0);
        // Keep definite failed IDs and their fetch marker across replacement
        // queries. Only a read started after the failure may revalidate them.
        trash_error.set(None);
        trash_loading.set(true);
        // Invalidate both the in-flight request and a pending search timer.
        trash_fetch_seq.with_value(|seq| {
            seq.fetch_add(1, Ordering::SeqCst);
        });
        let search_token =
            trash_search_seq.with_value(|seq| seq.fetch_add(1, Ordering::SeqCst).wrapping_add(1));
        let search_counter = trash_search_seq.get_value();
        if !search_changed {
            fetch_trash.run(());
            return;
        }
        let fetch = fetch_trash;
        leptos::task::spawn_local(async move {
            TimeoutFuture::new(RECYCLE_BIN_SEARCH_DEBOUNCE_MS).await;
            if search_counter.load(Ordering::SeqCst) != search_token {
                return;
            }
            if trash_open.try_get_untracked() == Some(true)
                && can_delete.try_get_untracked().unwrap_or(false)
            {
                fetch.run(());
            }
        });
    });

    if T::supports_soft_delete() {
        Effect::new(move |prev: Option<u64>| {
            let tick = trash_refresh_tick.get();
            if prev.is_some_and(|prior| prior != tick)
                && trash_open.get_untracked()
                && can_delete.get_untracked()
            {
                fetch_trash.run(());
            }
            tick
        });
    }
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
        if let Some((UndoTransition::SoftDelete | UndoTransition::Restore, label)) =
            controller.peek_next_transition(redo)
        {
            if !can_delete.get_untracked() {
                audit.log(
                    &auth.current_or_viewer(),
                    AuditAction::Revert,
                    T::RESOURCE_NAME,
                    if redo { "redo" } else { "undo" },
                    format!("Denied: {label}"),
                    AuditStatus::Denied,
                );
                toaster.warning(
                    "Permission required",
                    "Only administrators can undo or redo soft-delete actions.",
                );
                return None;
            }
        }
        // Bump after each compensating write commits: the local rows change
        // immediately, but revision-keyed caches read the provider and must
        // not settle on pre-write rows fetched during the window. Snapshot
        // the root-owned client first — the callback runs from spawned
        // writes that may outlive this page, and a disposed page-owned
        // `StoredValue` would panic inside `with_value`.
        let client = query_client.get_value();
        let actor = auth.current_or_viewer();
        let actor_for_fail = actor.clone();
        let verb = if redo { "Redo" } else { "Undo" };
        let refetch_for_commit = refetch;
        let refetch_for_fail = refetch;
        let on_committed = move |transition: UndoTransition,
                                 applied: usize,
                                 requested: usize,
                                 label: &str| {
            client.bump_resource(T::RESOURCE_NAME);
            match transition {
                UndoTransition::Update => {}
                UndoTransition::SoftDelete | UndoTransition::Restore => {
                    client.invalidate_resource(T::RESOURCE_NAME);
                    if applied > 0 {
                        let action = match (transition, requested == 1) {
                            (UndoTransition::SoftDelete, true) => AuditAction::SoftDelete,
                            (UndoTransition::SoftDelete, false) => AuditAction::BulkSoftDelete,
                            (UndoTransition::Restore, true) => AuditAction::Restore,
                            (UndoTransition::Restore, false) => AuditAction::BulkRestore,
                            (UndoTransition::Update, _) => unreachable!(),
                        };
                        audit.log(
                            &actor,
                            action,
                            T::RESOURCE_NAME,
                            format!("{applied} rows"),
                            format!("{verb}: {label}"),
                            AuditStatus::Committed,
                        );
                        if applied < requested {
                            toaster.info(
                                verb,
                                format!(
                                    "Updated {applied} of {requested} records (remaining rows had already changed or been purged)."
                                ),
                            );
                        }
                    } else {
                        toaster.info(
                            verb,
                            "No records were updated (they may have already changed or been purged).",
                        );
                    }
                    if data_generation.try_get_untracked().is_some() {
                        refetch_for_commit.dispatch(());
                    }
                    invalidate_trash_after_mutation();
                    if trash_open.try_get_untracked() == Some(true)
                        && can_delete.try_get_untracked().unwrap_or(false)
                    {
                        let _ = fetch_trash.try_run(());
                    } else {
                        let _ = trash_generation.try_set(None);
                    }
                }
            }
        };
        let client_for_fail = query_client.get_value();
        let controller_for_fail = controller.clone();
        let provider_for_fail_inner = provider.get_value();
        let on_failed =
            move |transition: UndoTransition, ids: Vec<RecordId>, error: DataError, label: &str| {
                let action = match (transition, ids.len() == 1) {
                    (UndoTransition::SoftDelete, true) => AuditAction::SoftDelete,
                    (UndoTransition::SoftDelete, false) => AuditAction::BulkSoftDelete,
                    (UndoTransition::Restore, true) => AuditAction::Restore,
                    (UndoTransition::Restore, false) => AuditAction::BulkRestore,
                    (UndoTransition::Update, _) => AuditAction::Revert,
                };
                let status = if error.is_unauthorized() {
                    AuditStatus::Denied
                } else {
                    AuditStatus::RolledBack
                };
                audit.log(
                    &actor_for_fail,
                    action,
                    T::RESOURCE_NAME,
                    if ids.len() == 1 {
                        ids[0].to_string()
                    } else {
                        format!("{} rows", ids.len())
                    },
                    format!("{verb} failed ({label}): {error}"),
                    status,
                );
                if matches!(error, DataError::NotFound(_))
                    && undo_generation.try_get_untracked() == Some(Some(current))
                {
                    let id_set: HashSet<RecordId> = ids.into_iter().collect();
                    controller_for_fail.drop_entries_touching(&id_set);
                }
                let provider_for_fail = provider_for_fail_inner.clone();
                if invalidation_revision.try_get_untracked() == Some(current.revision)
                    && provider_for_fail.source_epoch() != current.source_epoch
                {
                    client_for_fail.invalidate_all();
                } else {
                    client_for_fail.invalidate_resource(T::RESOURCE_NAME);
                }
                if data_generation.try_get_untracked().is_some() {
                    refetch_for_fail.dispatch(());
                }
                if matches!(
                    transition,
                    UndoTransition::SoftDelete | UndoTransition::Restore
                ) {
                    invalidate_trash_after_mutation();
                }
                if trash_open.try_get_untracked() == Some(true)
                    && can_delete.try_get_untracked().unwrap_or(false)
                {
                    let _ = fetch_trash.try_run(());
                } else {
                    let _ = trash_generation.try_set(None);
                }
                toaster.error(format!("{verb} failed"), error.to_string());
            };
        let epoch = current.source_epoch;
        let on_settled = move |id: RecordId| {
            let _ = in_flight_edits.try_update_value(|edits| edits.remove(&id, epoch));
        };
        let try_reserve = |ids: &[RecordId]| {
            in_flight_edits
                .try_update_value(|edits| edits.try_reserve_all(ids, epoch).is_some())
                .unwrap_or(false)
        };
        let provider_for_apply = provider.get_value();
        let provider_for_gen = provider_for_apply.clone();
        let is_same_generation = move || {
            invalidation_revision.try_get_untracked() == Some(current.revision)
                && provider_for_gen.source_epoch() == current.source_epoch
                && undo_generation.try_get_untracked() == Some(Some(current))
        };
        match controller.try_apply_if_unblocked(
            redo,
            set_data,
            provider_for_apply,
            epoch,
            try_reserve,
            UndoApplyCallbacks {
                is_same_generation,
                on_committed,
                on_failed,
                on_settled,
            },
        ) {
            UndoApplyOutcome::Applied(label) => {
                next_mutation_seq();
                Some(label)
            }
            UndoApplyOutcome::Blocked => {
                toaster.info(
                    "Edits still syncing",
                    if redo {
                        "Wait for pending changes to finish before redoing."
                    } else {
                        "Wait for pending changes to finish before undoing."
                    },
                );
                None
            }
            UndoApplyOutcome::Empty => None,
        }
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
    let session_for_save = active_drawer_session.clone();
    let save_record = Callback::new(
        move |(updated, origin_gen, written_draft, restored_draft): (
            T,
            ListGeneration,
            Option<T>,
            Option<T>,
        )| {
            let expected_gen = current_source_generation();
            let epoch = expected_gen.source_epoch;
            if epoch != origin_gen.source_epoch {
                if origin_gen.revision == expected_gen.revision {
                    query_client.with_value(QueryClient::invalidate_all);
                }
                toaster.warning(
                    "Save cancelled",
                    "The data source changed — reopen this record from the updated list before saving.",
                );
                return;
            }
            let id = updated.record_id();
            let actor = auth.current_or_viewer();
            if in_flight_edits.with_value(|edits| edits.contains(&id, epoch)) {
                toaster.info(
                    format!("Update pending on #{id}"),
                    "Wait for the current change to finish before editing again.",
                );
                return;
            }
            in_flight_edits.update_value(|edits| edits.insert(id.clone(), epoch));
            let draft_scope = auth
                .user
                .with_untracked(|user| user.as_ref().map(|identity| identity.id.clone()));
            let draft_key = form_draft_key(T::RESOURCE_NAME, &id, draft_scope.as_deref());
            let previous = data.with(|rows| rows.iter().find(|row| row.record_id() == id).cloned());
            let cache_snapshot =
                query_client.with_value(|client| client.snapshot(T::RESOURCE_NAME));

            set_data.update(|rows| {
                if let Some(position) = rows.iter().position(|row| row.record_id() == id) {
                    rows[position] = updated.clone();
                }
            });
            let my_seq = next_mutation_seq();
            query_client.with_value(|client| client.optimistic_update(T::RESOURCE_NAME, &updated));
            session_for_save.fetch_add(1, Ordering::SeqCst);
            active_drawer_drafts.set_value(None);
            editing.set(None);

            let undo_command = if let Some(before) = previous.clone() {
                let diffs = compute_record_diff(&before, &updated);
                if !diffs.is_empty() {
                    let sequence = revision_seq.get_untracked();
                    revision_seq.set(sequence + 1);
                    revisions.update(|list| {
                        list.insert(
                            0,
                            (
                                expected_gen.source_epoch,
                                RecordRevision::new(
                                    sequence,
                                    id.clone(),
                                    actor.name.clone(),
                                    actor.role.as_str(),
                                    format!("Updated {} #{}", T::RESOURCE_LABEL, id),
                                    diffs,
                                    updated.clone(),
                                ),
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
                let _ = in_flight_edits.try_update_value(|edits| {
                    edits.remove(&id_for_task, epoch);
                });
                let same_epoch = provider.source_epoch() == expected_gen.source_epoch;
                let same_source = invalidation_revision.try_get_untracked()
                    == Some(expected_gen.revision)
                    && same_epoch;

                match result {
                    Ok(saved) => {
                        if same_epoch && autosave_config.mode != AutoSaveMode::Off {
                            clear_matching_drafts(
                                &draft_key,
                                &[
                                    Some(&record_for_task),
                                    Some(&saved),
                                    written_draft.as_ref(),
                                    restored_draft.as_ref(),
                                ],
                            );
                        }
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
                                format!(
                                    "{error} — view kept in sync with the current data source."
                                ),
                            );
                        }
                    }
                }
            });
        },
    );

    // ---- Inline cell / Kanban / Calendar commit -------------------------
    let commit_field = Callback::new(move |(id, field, value): (RecordId, String, String)| {
        let expected_gen = current_source_generation();
        let epoch = expected_gen.source_epoch;
        if in_flight_edits.with_value(|edits| edits.contains(&id, epoch)) {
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

        in_flight_edits.update_value(|edits| edits.insert(id.clone(), epoch));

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
            let _ = in_flight_edits.try_update_value(|edits| {
                edits.remove(&id_for_task, epoch);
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
        let epoch = expected_gen.source_epoch;
        let id_set: HashSet<RecordId> = ids.iter().cloned().collect();
        let Some(reserved_ids) = in_flight_edits
            .try_update_value(|edits| edits.try_reserve_all(&id_set, epoch))
            .flatten()
        else {
            toaster.info(
                "Update pending on selected rows",
                "Wait for the current change to finish before running a bulk update.",
            );
            return;
        };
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
            let _ = in_flight_edits.try_update_value(|edits| {
                edits.release_all(&reserved_ids, epoch);
            });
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
            let epoch = expected_gen.source_epoch;
            let id_set: HashSet<RecordId> = ids.iter().cloned().collect();
            let Some(reserved_ids) = in_flight_edits
                .try_update_value(|edits| edits.try_reserve_all(&id_set, epoch))
                .flatten()
            else {
                toaster.info(
                    "Update pending on selected rows",
                    "Wait for the current change to finish before deleting.",
                );
                return;
            };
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
            let soft_delete = T::supports_soft_delete();
            let my_seq = next_mutation_seq();
            if soft_delete && !deleted.is_empty() {
                reserve_undo(expected_gen, my_seq);
            }
            let deleted_after: Vec<T> = if soft_delete {
                let timestamp = iso_timestamp_now();
                deleted
                    .iter()
                    .cloned()
                    .map(|mut row| {
                        let _ = soft_delete_in_place(&mut row, &timestamp);
                        row
                    })
                    .collect()
            } else {
                Vec::new()
            };
            query_client
                .with_value(|client| client.optimistic_delete::<T>(T::RESOURCE_NAME, &id_set));
            let remaining: HashSet<RecordId> = selection
                .snapshot()
                .into_iter()
                .filter(|id| !id_set.contains(id))
                .collect();
            selection.restore(remaining);

            if soft_delete {
                toaster.info(
                    format!(
                        "Moving {count} {} to recycle bin",
                        if count == 1 { "row" } else { "rows" }
                    ),
                    "Removed from the grid in 0ms. Committing…",
                );
            } else {
                // Hard delete is permanent ("cannot be undone"), so no
                // UndoCommand is reserved.
                toaster.info(
                    format!("Optimistic delete ({count} rows)"),
                    "Removed from the grid in 0ms. Committing…",
                );
            }

            let provider = provider.get_value();
            let query_client = query_client.get_value();
            let actor = auth.current_or_viewer();
            let requested_ids = ids.clone();
            let request = BatchDeleteRequest::new(ids);
            let refetch_list = refetch;

            leptos::task::spawn_local(async move {
                let result = provider
                    .delete_many_in_epoch(T::RESOURCE_NAME, &request, epoch)
                    .await;
                let _ = in_flight_edits.try_update_value(|edits| {
                    edits.release_all(&reserved_ids, epoch);
                });
                match result {
                    Ok(removed) => {
                        let same_source = invalidation_revision.try_get_untracked()
                            == Some(expected_gen.revision)
                            && provider.source_epoch() == expected_gen.source_epoch;
                        let audit_action = if soft_delete {
                            if requested_ids.len() == 1 {
                                AuditAction::SoftDelete
                            } else {
                                AuditAction::BulkSoftDelete
                            }
                        } else {
                            AuditAction::BulkDelete
                        };
                        let audit_target = if requested_ids.len() == 1 {
                            requested_ids[0].to_string()
                        } else {
                            format!("{removed} rows")
                        };
                        audit.log(
                            &actor,
                            audit_action,
                            T::RESOURCE_NAME,
                            audit_target,
                            if soft_delete {
                                "Moved to recycle bin"
                            } else {
                                "Bulk delete committed"
                            },
                            AuditStatus::Committed,
                        );
                        let unique_requested = id_set.len();
                        let captured_ids: HashSet<RecordId> =
                            deleted.iter().map(AdminResource::record_id).collect();
                        let all_requested_captured_and_moved =
                            removed > 0 && removed == unique_requested && captured_ids == id_set;
                        if soft_delete && !deleted.is_empty() {
                            // Batch delete responses are count-only: only push
                            // an undo entry when we captured the exact full
                            // requested ID set (e.g. nothing selected off-page
                            // or filtered out) and every distinct requested ID
                            // was moved, so undoing cannot restore the wrong
                            // row when counts accidentally match.
                            let command = all_requested_captured_and_moved.then(|| {
                                let noun = if removed == 1 { "row" } else { "rows" };
                                UndoCommand {
                                    label: format!("Move {removed} {noun} to recycle bin"),
                                    affected_ids: deleted
                                        .iter()
                                        .map(AdminResource::record_id)
                                        .collect(),
                                    before_rows: deleted.clone(),
                                    after_rows: deleted_after,
                                }
                            });
                            settle_undo(expected_gen, my_seq, same_source, command);
                        }
                        if soft_delete {
                            query_client.invalidate_resource(T::RESOURCE_NAME);
                        } else {
                            // Authoritative commit: bump so reference caches that
                            // revalidated during the optimistic window refetch —
                            // rows the provider no longer holds.
                            query_client.bump_resource(T::RESOURCE_NAME);
                        }
                        if same_source {
                            if soft_delete {
                                if trash_generation.try_get_untracked() == Some(Some(expected_gen))
                                {
                                    let _ = trash_total
                                        .try_update(|n| *n = n.saturating_add(removed as u64));
                                }
                                invalidate_trash_after_mutation();
                                if trash_open.try_get_untracked() == Some(true)
                                    && can_delete.try_get_untracked().unwrap_or(false)
                                {
                                    let _ = fetch_trash.try_run(());
                                }
                                if !all_requested_captured_and_moved
                                    && data_generation.try_get_untracked().is_some()
                                {
                                    refetch_list.dispatch(());
                                }
                            }
                        } else {
                            // A reconnect refresh may have read the same
                            // physical store under a new epoch before this
                            // already-dispatched delete committed; drop cached
                            // entries and revalidate without restoring stale rows.
                            query_client.invalidate_resource(T::RESOURCE_NAME);
                            if data_generation.try_get_untracked().is_some() {
                                refetch_list.dispatch(());
                            }
                        }
                        if soft_delete {
                            let noun = if removed == 1 { "row" } else { "rows" };
                            let detail = if !same_source {
                                "Committed to the previous data source — refreshing view."
                            } else if all_requested_captured_and_moved {
                                "Restore from the Recycle Bin or press ⌘Z to undo."
                            } else if removed == unique_requested && removed > 0 {
                                "Some selected rows were outside the loaded view — restore from the Recycle Bin if needed."
                            } else {
                                "Some rows were already moved or removed."
                            };
                            toaster
                                .success(format!("Moved {removed} {noun} to recycle bin"), detail);
                        } else {
                            let detail = if same_source {
                                "Committed to the data provider."
                            } else {
                                "Committed to the previous data source — refreshing view."
                            };
                            toaster.success(format!("Deleted {count} rows"), detail);
                        }
                    }
                    Err(error) => {
                        let status = if error.is_unauthorized() {
                            AuditStatus::Denied
                        } else {
                            AuditStatus::RolledBack
                        };
                        let audit_action = if soft_delete {
                            if requested_ids.len() == 1 {
                                AuditAction::SoftDelete
                            } else {
                                AuditAction::BulkSoftDelete
                            }
                        } else {
                            AuditAction::BulkDelete
                        };
                        audit.log(
                            &actor,
                            audit_action,
                            T::RESOURCE_NAME,
                            if requested_ids.len() == 1 {
                                requested_ids[0].to_string()
                            } else {
                                format!("{count} rows")
                            },
                            format!("Delete failed: {error}"),
                            status,
                        );
                        let live_rev_opt = invalidation_revision.try_get_untracked();
                        let live_epoch = provider.source_epoch();
                        let same_source = live_rev_opt == Some(expected_gen.revision)
                            && live_epoch == expected_gen.source_epoch;
                        if soft_delete && !deleted.is_empty() {
                            settle_undo(expected_gen, my_seq, same_source, None);
                        }
                        let Some(live_rev) = live_rev_opt else {
                            return;
                        };
                        if same_source && matches!(error, DataError::Network(_)) {
                            // A dropped connection or timeout leaves the remote
                            // commit outcome uncertain; invalidate and refetch
                            // instead of asserting that the batch rolled back.
                            query_client.invalidate_resource(T::RESOURCE_NAME);
                            if data_generation.try_get_untracked().is_some() {
                                refetch_list.dispatch(());
                            }
                            if soft_delete {
                                invalidate_trash_after_mutation();
                                if trash_open.try_get_untracked() == Some(true)
                                    && can_delete.try_get_untracked().unwrap_or(false)
                                {
                                    let _ = fetch_trash.try_run(());
                                } else {
                                    let _ = trash_generation.try_set(None);
                                }
                            }
                            toaster.error(
                                if soft_delete {
                                    "Move to recycle bin failed"
                                } else {
                                    "Bulk delete failed"
                                },
                                format!("{error} — refreshing view to confirm server state."),
                            );
                        } else if same_source {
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
                                if soft_delete {
                                    format!(
                                        "Move to recycle bin rolled back ({count} rows restored)"
                                    )
                                } else {
                                    format!("Bulk delete rolled back ({count} rows restored)")
                                },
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
                                if soft_delete {
                                    "Move to recycle bin failed"
                                } else {
                                    "Bulk delete failed"
                                },
                                format!("{error} — view synced with the current data source."),
                            );
                        }
                    }
                }
            });
        },
    );

    // ---- Single-record soft-delete (from the edit drawer) ----------------
    let on_single_soft_delete =
        Callback::new(move |(expected_gen, id): (ListGeneration, RecordId)| {
            if !T::supports_soft_delete() || !can_delete.get_untracked() {
                return;
            }
            let current = current_source_generation();
            if expected_gen != current {
                toaster.warning(
                    "Delete cancelled",
                    "The data source changed — reopen the record before moving it to the bin.",
                );
                return;
            }
            let epoch = expected_gen.source_epoch;
            let Some(reserved_ids) = in_flight_edits
                .try_update_value(|edits| edits.try_reserve_all(std::slice::from_ref(&id), epoch))
                .flatten()
            else {
                toaster.info(
                    "Update pending on record",
                    "Wait for the current change to finish before moving to the recycle bin.",
                );
                return;
            };
            let id_set: HashSet<RecordId> = std::iter::once(id.clone()).collect();
            let cache_snapshot =
                query_client.with_value(|client| client.snapshot(T::RESOURCE_NAME));
            let captured = RwSignal::new(Option::<T>::None);
            set_data.update(|rows| {
                if let Some(pos) = rows.iter().position(|row| row.record_id() == id) {
                    captured.set(Some(rows.remove(pos)));
                }
            });
            let before = captured.get_untracked();
            let my_seq = next_mutation_seq();
            if before.is_some() {
                reserve_undo(expected_gen, my_seq);
            }
            let after = before.clone().map(|mut row| {
                let ts = iso_timestamp_now();
                let _ = soft_delete_in_place(&mut row, &ts);
                row
            });
            query_client
                .with_value(|client| client.optimistic_delete::<T>(T::RESOURCE_NAME, &id_set));
            let remaining: HashSet<RecordId> = selection
                .snapshot()
                .into_iter()
                .filter(|selected| selected != &id)
                .collect();
            selection.restore(remaining);

            let provider = provider.get_value();
            let query_client = query_client.get_value();
            let actor = auth.current_or_viewer();
            let refetch_list = refetch;
            leptos::task::spawn_local(async move {
                let result = provider.delete_in_epoch(T::RESOURCE_NAME, &id, epoch).await;
                let _ = in_flight_edits.try_update_value(|edits| {
                    edits.release_all(&reserved_ids, epoch);
                });
                let live_rev_opt = invalidation_revision.try_get_untracked();
                let live_epoch = provider.source_epoch();
                let same_source = live_rev_opt == Some(expected_gen.revision)
                    && live_epoch == expected_gen.source_epoch;
                match result {
                    Ok(()) => {
                        audit.log(
                            &actor,
                            AuditAction::SoftDelete,
                            T::RESOURCE_NAME,
                            id.to_string(),
                            format!("Moved {} #{id} to recycle bin", T::RESOURCE_LABEL),
                            AuditStatus::Committed,
                        );
                        if let (Some(before_row), Some(after_row)) = (before, after) {
                            settle_undo(
                                expected_gen,
                                my_seq,
                                same_source,
                                Some(UndoCommand {
                                    label: format!("Move #{id} to recycle bin"),
                                    affected_ids: vec![id.clone()],
                                    before_rows: vec![before_row],
                                    after_rows: vec![after_row],
                                }),
                            );
                        }
                        query_client.invalidate_resource(T::RESOURCE_NAME);
                        if same_source {
                            if trash_generation.try_get_untracked() == Some(Some(expected_gen)) {
                                let _ = trash_total.try_update(|n| *n = n.saturating_add(1));
                            }
                            invalidate_trash_after_mutation();
                            if trash_open.try_get_untracked() == Some(true)
                                && can_delete.try_get_untracked().unwrap_or(false)
                            {
                                let _ = fetch_trash.try_run(());
                            }
                        }
                        if data_generation.try_get_untracked().is_some() {
                            refetch_list.dispatch(());
                        }
                        toaster.success(
                            format!("Moved #{id} to recycle bin"),
                            "Restore from the Recycle Bin or press ⌘Z to undo.",
                        );
                    }
                    Err(error) => {
                        audit.log(
                            &actor,
                            AuditAction::SoftDelete,
                            T::RESOURCE_NAME,
                            id.to_string(),
                            format!("Move to recycle bin failed: {error}"),
                            if error.is_unauthorized() {
                                AuditStatus::Denied
                            } else {
                                AuditStatus::RolledBack
                            },
                        );
                        if before.is_some() {
                            settle_undo(expected_gen, my_seq, same_source, None);
                        }
                        let Some(live_rev) = live_rev_opt else {
                            return;
                        };
                        if same_source {
                            if let Some(before_row) = before {
                                let _ = set_data.try_update(|rows| {
                                    if !rows.iter().any(|row| row.record_id() == id) {
                                        rows.push(before_row);
                                    }
                                });
                            }
                            query_client.rollback(cache_snapshot);
                        } else if live_rev == expected_gen.revision {
                            query_client.invalidate_all();
                        }
                        toaster.error("Move to recycle bin failed", error.to_string());
                    }
                }
            });
        });

    // ---- Recycle bin: restore & permanent purge --------------------------
    let on_restore_record = Callback::new(move |id: RecordId| {
        if !T::supports_soft_delete() || !can_delete.get_untracked() {
            toaster.warning(
                "Permission required",
                "Only administrators can restore soft-deleted records.",
            );
            return;
        }
        let current = current_source_generation();
        if trash_generation.get_untracked() != Some(current) || trash_loading.get_untracked() {
            toaster.info(
                "Refreshing recycle bin",
                "Wait for the recycle bin to finish refreshing before restoring.",
            );
            fetch_trash.run(());
            return;
        }
        if trash_unavailable_ids.with_untracked(|ids| ids.contains(&id)) {
            fetch_trash.run(());
            return;
        }
        if trash_busy_ids.with_untracked(|ids| ids.contains(&id)) {
            return;
        }
        let epoch = current.source_epoch;
        let Some(reserved_ids) = in_flight_edits
            .try_update_value(|edits| edits.try_reserve_all(std::slice::from_ref(&id), epoch))
            .flatten()
        else {
            toaster.info(
                "Operation pending",
                "Wait for the current change on this record to finish.",
            );
            return;
        };
        let before_row = trash_rows
            .with_untracked(|rows| rows.iter().find(|row| row.record_id() == id).cloned());
        let my_seq = next_mutation_seq();
        if before_row.is_some() {
            reserve_undo(current, my_seq);
        }
        trash_busy_ids.update(|ids| {
            ids.insert(id.clone());
        });

        let provider = provider.get_value();
        let query_client = query_client.get_value();
        let actor = auth.current_or_viewer();
        let refetch_list = refetch;
        leptos::task::spawn_local(async move {
            let result = provider
                .restore_in_epoch::<T>(T::RESOURCE_NAME, &id, epoch)
                .await;
            let _ = trash_busy_ids.try_update(|ids| {
                ids.remove(&id);
            });
            let _ = in_flight_edits.try_update_value(|edits| {
                edits.release_all(&reserved_ids, epoch);
            });
            let live_rev_opt = invalidation_revision.try_get_untracked();
            let live_epoch = provider.source_epoch();
            let same_source =
                live_rev_opt == Some(current.revision) && live_epoch == current.source_epoch;
            match result {
                Ok(restored) => {
                    audit.log(
                        &actor,
                        AuditAction::Restore,
                        T::RESOURCE_NAME,
                        id.to_string(),
                        format!("Restored {} #{id} from recycle bin", T::RESOURCE_LABEL),
                        AuditStatus::Committed,
                    );
                    if let Some(before) = before_row {
                        settle_undo(
                            current,
                            my_seq,
                            same_source,
                            Some(UndoCommand {
                                label: format!("Restore #{id}"),
                                affected_ids: vec![id.clone()],
                                before_rows: vec![before],
                                after_rows: vec![restored],
                            }),
                        );
                    }
                    query_client.invalidate_resource(T::RESOURCE_NAME);
                    invalidate_trash_after_mutation();
                    // Re-read the active page/search after a restore. The
                    // mutation may have finished after the operator changed
                    // pages, and the current page may now need clamping.
                    if trash_open.try_get_untracked() == Some(true)
                        && can_delete.try_get_untracked().unwrap_or(false)
                    {
                        let _ = fetch_trash.try_run(());
                    } else {
                        let _ = trash_generation.try_set(None);
                    }
                    if data_generation.try_get_untracked().is_some() {
                        refetch_list.dispatch(());
                    }
                    toaster.success(
                        format!("Restored #{id}"),
                        "Returned to the active list. Press ⌘Z to undo.",
                    );
                }
                Err(error) => {
                    if before_row.is_some() {
                        settle_undo(current, my_seq, same_source, None);
                    }
                    audit.log(
                        &actor,
                        AuditAction::Restore,
                        T::RESOURCE_NAME,
                        id.to_string(),
                        format!("Restore failed: {error}"),
                        if error.is_unauthorized() {
                            AuditStatus::Denied
                        } else {
                            AuditStatus::RolledBack
                        },
                    );
                    let definite_restore_failure = same_source
                        && matches!(error, DataError::NotFound(_) | DataError::Conflict(_));
                    let mut unrelated_confirmation_is_open = false;
                    if definite_restore_failure {
                        // Only a confirmation for the refused row is stale.
                        // Leave an unrelated operator confirmation untouched.
                        let overlaps = pending_purge
                            .try_with_untracked(|pending| {
                                pending.as_ref().is_some_and(|pending| {
                                    pending.overlaps(std::slice::from_ref(&id))
                                })
                            })
                            .unwrap_or(false);
                        if overlaps {
                            let _ = pending_purge.try_set(None);
                        }
                        unrelated_confirmation_is_open =
                            pending_purge.try_get_untracked().flatten().is_some();
                        let fetch_token = trash_fetch_seq
                            .try_with_value(|seq| seq.load(Ordering::SeqCst))
                            .unwrap_or(0);
                        let _ = trash_unavailable_fetch_tokens.try_update(|markers| {
                            markers.insert(id.clone(), fetch_token);
                        });
                        let _ = trash_unavailable_ids.try_update(|blocked| {
                            blocked.insert(id.clone());
                        });
                    }
                    if !same_source
                        && invalidation_revision.try_get_untracked() == Some(current.revision)
                        && provider.source_epoch() != current.source_epoch
                    {
                        query_client.invalidate_all();
                    } else if definite_restore_failure
                        && !unrelated_confirmation_is_open
                        && trash_open.try_get_untracked() == Some(true)
                        && can_delete.try_get_untracked().unwrap_or(false)
                    {
                        invalidate_trash_after_mutation();
                        let _ = fetch_trash.try_run(());
                    }
                    if matches!(error, DataError::Conflict(_))
                        && data_generation.try_get_untracked().is_some()
                    {
                        refetch_list.dispatch(());
                    }
                    toaster.error("Restore failed", error.to_string());
                }
            }
        });
    });

    let on_request_purge = Callback::new(move |id: RecordId| {
        if !T::supports_soft_delete() || !can_delete.get_untracked() {
            return;
        }
        let current = current_source_generation();
        if trash_generation.get_untracked() != Some(current) || trash_loading.get_untracked() {
            fetch_trash.run(());
            return;
        }
        let query = trash_query.get_untracked();
        let query_generation = trash_query_generation.get_untracked();
        let snapshot_token = trash_snapshot_token.get_untracked();
        let id_is_loaded =
            trash_rows.with_untracked(|rows| rows.iter().any(|row| row.record_id() == id));
        if !id_is_loaded {
            fetch_trash.run(());
            return;
        }
        if trash_unavailable_ids.with_untracked(|ids| ids.contains(&id)) {
            fetch_trash.run(());
            return;
        }
        pending_purge.set(Some(PendingPurge::Single {
            generation: current,
            query_generation,
            query,
            snapshot_token,
            id,
        }));
    });

    let on_request_purge_all = Callback::new(move |()| {
        if !T::supports_soft_delete() || !can_delete.get_untracked() {
            return;
        }
        let current = current_source_generation();
        if trash_generation.get_untracked() != Some(current) || trash_loading.get_untracked() {
            fetch_trash.run(());
            return;
        }
        let ids: Vec<RecordId> =
            trash_rows.with_untracked(|rows| rows.iter().map(AdminResource::record_id).collect());
        if ids.is_empty() {
            return;
        }
        if trash_unavailable_ids.with_untracked(|blocked| ids.iter().any(|id| blocked.contains(id)))
        {
            fetch_trash.run(());
            return;
        }
        let query = trash_query.get_untracked();
        let query_generation = trash_query_generation.get_untracked();
        let snapshot_token = trash_snapshot_token.get_untracked();
        let scope = recycle_bin_purge_scope(&query, ids.len(), trash_total.get_untracked());
        pending_purge.set(Some(PendingPurge::Many {
            generation: current,
            query_generation,
            query,
            snapshot_token,
            ids,
            scope,
        }));
    });

    let on_cancel_purge = Callback::new(move |_| pending_purge.set(None));
    let on_confirm_purge = Callback::new(move |_| {
        let Some(request) = pending_purge.get_untracked() else {
            return;
        };
        pending_purge.set(None);
        if !T::supports_soft_delete() || !can_delete.get_untracked() {
            return;
        }
        let current = current_source_generation();
        let current_query_generation = trash_query_generation.get_untracked();
        let current_query = trash_query.get_untracked();
        let current_snapshot_token = trash_snapshot_token.get_untracked();
        if !purge_request_is_current(
            &request,
            current,
            current_query_generation,
            &current_query,
            current_snapshot_token,
        ) || trash_generation.get_untracked() != Some(current)
            || trash_loading.get_untracked()
        {
            toaster.warning(
                "Purge cancelled",
                "The recycle bin query or data source changed — please review it and try again.",
            );
            return;
        }
        let expected_gen = request.generation();
        let (ids, is_single) = match &request {
            PendingPurge::Single { id, .. } => (vec![id.clone()], true),
            PendingPurge::Many { ids, .. } => (ids.clone(), false),
        };
        let loaded_ids: Vec<RecordId> =
            trash_rows.with_untracked(|rows| rows.iter().map(AdminResource::record_id).collect());
        if !purge_ids_are_current(is_single, &loaded_ids, &ids) {
            toaster.warning(
                "Purge cancelled",
                "The recycle bin rows changed — please review the current page and try again.",
            );
            fetch_trash.run(());
            return;
        }
        if trash_unavailable_ids.with_untracked(|blocked| ids.iter().any(|id| blocked.contains(id)))
        {
            fetch_trash.run(());
            return;
        }
        let epoch = expected_gen.source_epoch;
        let Some(reserved_ids) = in_flight_edits
            .try_update_value(|edits| edits.try_reserve_all(&ids, epoch))
            .flatten()
        else {
            toaster.info(
                "Operation pending",
                "Wait for current changes on these records to finish before purging.",
            );
            return;
        };
        trash_busy_ids.update(|busy| {
            for id in &ids {
                busy.insert(id.clone());
            }
        });
        let provider = provider.get_value();
        let query_client = query_client.get_value();
        let actor = auth.current_or_viewer();
        let undo_controller = undo.get_value();
        leptos::task::spawn_local(async move {
            let result = if is_single {
                provider
                    .purge_in_epoch(T::RESOURCE_NAME, &ids[0], epoch)
                    .await
                    .map(|()| 1usize)
            } else {
                provider
                    .purge_many_in_epoch(T::RESOURCE_NAME, &ids, epoch)
                    .await
            };
            let _ = trash_busy_ids.try_update(|busy| {
                for id in &ids {
                    busy.remove(id);
                }
            });
            let _ = in_flight_edits.try_update_value(|edits| {
                edits.release_all(&reserved_ids, epoch);
            });
            let current_generation =
                invalidation_revision
                    .try_get_untracked()
                    .map(|revision| ListGeneration {
                        source_epoch: provider.source_epoch(),
                        revision,
                    });
            let action = if is_single {
                AuditAction::Purge
            } else {
                AuditAction::BulkPurge
            };
            match result {
                Ok(purged_count) => {
                    let purged_set: HashSet<RecordId> = ids.iter().cloned().collect();
                    audit.log(
                        &actor,
                        action,
                        T::RESOURCE_NAME,
                        if is_single {
                            ids[0].to_string()
                        } else {
                            format!("{purged_count} rows")
                        },
                        "Permanently purged from recycle bin",
                        AuditStatus::Committed,
                    );
                    let all_purged = is_single || purged_count == purged_set.len();
                    if all_purged {
                        if undo_generation.try_get_untracked() == Some(Some(expected_gen)) {
                            undo_controller.drop_entries_touching(&purged_set);
                        }
                        let _ = revisions.try_update(|entries| {
                            entries.retain(|(rev_epoch, rev)| {
                                !(*rev_epoch == epoch && purged_set.contains(&rev.record_id))
                            });
                        });
                    }
                    query_client.invalidate_resource(T::RESOURCE_NAME);
                    invalidate_trash_after_mutation();
                    // Always re-read the active query after a purge. This
                    // handles partial batches, page changes while in flight,
                    // and a page that becomes invalid after the last row is
                    // permanently removed.
                    if trash_open.try_get_untracked() == Some(true)
                        && can_delete.try_get_untracked().unwrap_or(false)
                    {
                        let _ = fetch_trash.try_run(());
                    } else {
                        let _ = trash_generation.try_set(None);
                    }
                    if is_single {
                        toaster.success(
                            format!("Permanently purged #{}", ids[0]),
                            "This record can no longer be restored.",
                        );
                    } else if purged_count < purged_set.len() {
                        toaster.success(
                            format!("Purged {purged_count} of {} records", purged_set.len()),
                            "Remaining records were already restored or removed.",
                        );
                    } else {
                        let noun = if purged_count == 1 {
                            "record"
                        } else {
                            "records"
                        };
                        toaster.success(
                            format!("Permanently purged {purged_count} {noun}"),
                            "These records can no longer be restored.",
                        );
                    }
                }
                Err(error) => {
                    audit.log(
                        &actor,
                        action,
                        T::RESOURCE_NAME,
                        if is_single {
                            ids[0].to_string()
                        } else {
                            format!("{} rows", ids.len())
                        },
                        format!("Purge failed: {error}"),
                        if error.is_unauthorized() {
                            AuditStatus::Denied
                        } else {
                            AuditStatus::RolledBack
                        },
                    );
                    // Report and prune the refused operation's existing undo
                    // entries before awaiting reconciliation. A newer restore
                    // completed during that read must not be erased by this
                    // late NotFound.
                    if matches!(error, DataError::NotFound(_))
                        && undo_generation.try_get_untracked() == Some(Some(expected_gen))
                    {
                        let missing: HashSet<RecordId> = ids.iter().cloned().collect();
                        undo_controller.drop_entries_touching(&missing);
                    }
                    toaster.error("Purge failed", error.to_string());

                    // A definite single-row refusal is evidence for its exact
                    // typed ID even if a replacement query has cleared the
                    // published generation. Keep the ID and fetch marker until
                    // a read started after this refusal revalidates it.
                    let failed_id = definite_failed_id(
                        is_single,
                        &error,
                        expected_gen,
                        current_generation,
                        &ids,
                    );
                    let fetch_token = trash_fetch_seq
                        .try_with_value(|seq| seq.load(Ordering::SeqCst))
                        .unwrap_or(0);
                    let mut reconciliation_seq = None;
                    // Cancel only a newer confirmation covering the refused
                    // operation. An unrelated confirmation survives and keeps
                    // its current snapshot instead of being invalidated below.
                    let cancel_confirmation = current_generation == Some(expected_gen)
                        && pending_purge
                            .try_with_untracked(|pending| {
                                pending
                                    .as_ref()
                                    .is_some_and(|pending| pending.overlaps(&ids))
                            })
                            .unwrap_or(false);
                    if cancel_confirmation {
                        let _ = pending_purge.try_set(None);
                    }
                    if let Some(id) = failed_id.as_ref() {
                        let seq = trash_reconciliation_seq.try_with_value(|seq| {
                            seq.fetch_add(1, Ordering::SeqCst).wrapping_add(1)
                        });
                        if let Some(seq) = seq {
                            let _ = trash_reconciliation_latest.try_update_value(|latest| {
                                latest.insert(id.clone(), seq);
                            });
                            reconciliation_seq = Some(seq);
                        }
                        // Do not let a read that started before this failure
                        // clear the new block when it eventually publishes.
                        let _ = trash_unavailable_fetch_tokens.try_update(|markers| {
                            markers.insert(id.clone(), fetch_token);
                        });
                        let _ = trash_unavailable_ids.try_update(|blocked| {
                            blocked.insert(id.clone());
                        });
                    }

                    // Invalidate and, when authorized, refresh before awaiting
                    // reconciliation. A list read that started during the
                    // purge owns the snapshot and any later reconciliation.
                    let current_trash_generation = trash_generation.try_get_untracked().flatten();
                    let authorizing_snapshot_is_current = if let (
                        Some(current_generation),
                        Some(current_trash_generation),
                        Some(current_query),
                        Some(current_query_generation),
                        Some(current_snapshot_token),
                    ) = (
                        current_generation,
                        current_trash_generation,
                        trash_query.try_get_untracked(),
                        trash_query_generation.try_get_untracked(),
                        trash_snapshot_token.try_get_untracked(),
                    ) {
                        purge_failure_invalidates_snapshot(
                            &request,
                            current_generation,
                            current_trash_generation,
                            current_query_generation,
                            &current_query,
                            current_snapshot_token,
                            fetch_token,
                        )
                    } else {
                        false
                    };
                    let newer_confirmation_is_open =
                        pending_purge.try_get_untracked().flatten().is_some();
                    if epoch_drift_needs_invalidation(
                        expected_gen,
                        current_generation,
                        current_trash_generation,
                    ) {
                        query_client.invalidate_all();
                    } else if authorizing_snapshot_is_current
                        && !newer_confirmation_is_open
                        && matches!(error, DataError::NotFound(_) | DataError::Conflict(_))
                        && trash_open.try_get_untracked() == Some(true)
                        && can_delete.try_get_untracked().unwrap_or(false)
                    {
                        invalidate_trash_after_mutation();
                        let _ = fetch_trash.try_run(());
                    }

                    if let (Some(id), Some(seq)) = (failed_id.as_ref(), reconciliation_seq) {
                        // This read starts after the refusal. It can prove
                        // that a row published by a successor read is valid
                        // again instead of relying on response arrival order.
                        let current_record = provider.get_one::<T>(T::RESOURCE_NAME, id).await;
                        let current_generation_after_read = invalidation_revision
                            .try_get_untracked()
                            .map(|revision| ListGeneration {
                                source_epoch: provider.source_epoch(),
                                revision,
                            });
                        let reconciliation_is_latest = trash_reconciliation_latest
                            .try_with_value(|latest| latest.get(id) == Some(&seq))
                            .unwrap_or(false);
                        // If a newer list read started while get_one was in
                        // flight, let that read own the reconciliation.
                        let fetch_is_latest = trash_fetch_seq
                            .try_with_value(|current| current.load(Ordering::SeqCst) == fetch_token)
                            .unwrap_or(false);
                        if reconciliation_is_latest
                            && fetch_is_latest
                            && current_generation_after_read == Some(expected_gen)
                        {
                            let confirms_deleted = match current_record {
                                Ok(record) => current_read_confirms_deleted(
                                    &record.record_id(),
                                    id,
                                    is_soft_deleted(&record),
                                ),
                                Err(_) => false,
                            };
                            let _ = trash_unavailable_ids.try_update(|blocked| {
                                if confirms_deleted {
                                    blocked.remove(id);
                                } else {
                                    // A missing/active row or a failed read
                                    // cannot make a stale recycle-bin row
                                    // actionable.
                                    blocked.insert(id.clone());
                                }
                            });
                        }
                        let current_trash_generation_after_read =
                            trash_generation.try_get_untracked().flatten();
                        if epoch_drift_needs_invalidation(
                            expected_gen,
                            current_generation_after_read,
                            current_trash_generation_after_read,
                        ) {
                            query_client.invalidate_all();
                        }
                    }
                }
            }
        });
    });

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
    let session_for_drawer = active_drawer_session.clone();
    let apply_drawer_action = Callback::new(
        move |(action, confirmed_discard): (PendingDrawerAction<T>, bool)| {
            let discard_current_draft = || {
                if autosave_config.mode == AutoSaveMode::Off {
                    return;
                }
                let Some((active_session, id)) = editing
                    .try_with_untracked(|slot| {
                        slot.as_ref()
                            .map(|(session_id, _, record)| (*session_id, record.record_id()))
                    })
                    .flatten()
                else {
                    return;
                };
                let Some(drafts) = active_drawer_drafts
                    .try_with_value(|slot| {
                        slot.as_ref()
                            .filter(|drafts| drafts.session_id == active_session)
                            .cloned()
                    })
                    .flatten()
                else {
                    return;
                };
                let scope = auth
                    .user
                    .try_with_untracked(|user| user.as_ref().map(|identity| identity.id.clone()))
                    .flatten();
                let key = form_draft_key(T::RESOURCE_NAME, &id, scope.as_deref());
                clear_matching_drafts(&key, &[drafts.written.as_ref(), drafts.restored.as_ref()]);
            };
            let reject_if_stale_generation =
                |expected: ListGeneration, require_loaded_match: bool, title: &str| -> bool {
                    let current = current_source_generation();
                    let stale = expected != current
                        || (require_loaded_match
                            && data_generation.get_untracked() != Some(expected));
                    if stale {
                        if expected.source_epoch != current.source_epoch
                            && expected.revision == current.revision
                        {
                            query_client.with_value(QueryClient::invalidate_all);
                        }
                        toaster.warning(
                            title,
                            "The data source changed — please refresh and try again.",
                        );
                    }
                    stale
                };

            match action {
                PendingDrawerAction::Close => {
                    if confirmed_discard {
                        discard_current_draft();
                    }
                    session_for_drawer.fetch_add(1, Ordering::SeqCst);
                    active_drawer_drafts.set_value(None);
                    editing.set(None);
                }
                PendingDrawerAction::Open {
                    record_id,
                    generation,
                } => {
                    if reject_if_stale_generation(generation, true, "Action cancelled") {
                        return;
                    }
                    if in_flight_edits
                        .with_value(|edits| edits.contains(&record_id, generation.source_epoch))
                    {
                        toaster.info(
                            format!("Update pending on #{record_id}"),
                            "Wait for the current change to finish before editing again.",
                        );
                        return;
                    }
                    // Re-read the latest row from `data` rather than reusing the
                    // pre-prompt snapshot so a same-store live update during the
                    // confirmation window is not overwritten, and keep current
                    // unsaved edits intact if the destination row disappeared.
                    let Some(record) = data.with_untracked(|rows| {
                        rows.iter()
                            .find(|row| row.record_id() == record_id)
                            .cloned()
                    }) else {
                        toaster.warning(
                            "Record unavailable",
                            if confirmed_discard {
                                "This record is no longer in the current list — your unsaved edits were kept."
                            } else {
                                "This record is no longer in the current list."
                            },
                        );
                        return;
                    };
                    if confirmed_discard {
                        discard_current_draft();
                    }
                    let next_session = session_for_drawer
                        .fetch_add(1, Ordering::SeqCst)
                        .wrapping_add(1);
                    active_drawer_drafts.set_value(Some(ActiveDrawerDrafts::new(next_session)));
                    drawer_tab.set(0);
                    editing.set(Some((next_session, generation, record)));
                }
                PendingDrawerAction::Restore {
                    snapshot,
                    generation,
                } => {
                    if reject_if_stale_generation(generation, false, "Restore cancelled") {
                        return;
                    }
                    let record_id = snapshot.record_id();
                    if in_flight_edits
                        .with_value(|edits| edits.contains(&record_id, generation.source_epoch))
                    {
                        toaster.info(
                            format!("Update pending on #{record_id}"),
                            "Wait for the current change to finish before editing again.",
                        );
                        return;
                    }
                    if confirmed_discard {
                        discard_current_draft();
                    }
                    save_record.run((snapshot, generation, None, None));
                }
            }
        },
    );
    let confirm_drawer_discard = Callback::new(move |_| {
        if let Some(action) = pending_drawer_action
            .try_update_value(Option::take)
            .flatten()
        {
            apply_drawer_action.run((action, true));
        }
    });
    let cancel_drawer_discard = Callback::new(move |_| {
        let _ = pending_drawer_action.try_update_value(Option::take);
    });
    let drawer_prompt_open = drawer_guard.prompt_open_signal();
    let app_prompt_open = unsaved_guard.map(|guard| guard.prompt_open_signal());
    let request_drawer_action = Callback::new(move |action: PendingDrawerAction<T>| {
        if drawer_prompt_open.get_untracked()
            || app_prompt_open.is_some_and(|sig| sig.get_untracked())
        {
            return;
        }
        if let PendingDrawerAction::Open {
            ref record_id,
            generation,
        } = action
        {
            let already_open = editing.with_untracked(|slot| {
                slot.as_ref().is_some_and(|(_, open_gen, current)| {
                    *open_gen == generation && current.record_id() == *record_id
                })
            });
            if already_open {
                return;
            }
        }
        if !drawer_guard.is_dirty_untracked() {
            apply_drawer_action.run((action, false));
            return;
        }
        pending_drawer_action.set_value(Some(action));
        drawer_guard.confirm_or_run(confirm_drawer_discard, Some(cancel_drawer_discard));
    });
    let close_drawer = Callback::new(move |_| {
        request_drawer_action.run(PendingDrawerAction::Close);
    });
    let open_drawer = Callback::new(move |record: T| {
        let current_gen = current_source_generation();
        let loaded = data_generation.get_untracked();
        let Some(generation) = loaded.filter(|gen| *gen == current_gen) else {
            if let Some(gen) = loaded {
                if gen.source_epoch != current_gen.source_epoch
                    && gen.revision == current_gen.revision
                {
                    query_client.with_value(QueryClient::invalidate_all);
                }
            }
            toaster.info(
                "Refreshing rows",
                "Wait for the list to finish refreshing before opening a record.",
            );
            return;
        };
        let record_id = record.record_id();
        if in_flight_edits.with_value(|edits| edits.contains(&record_id, generation.source_epoch)) {
            toaster.info(
                format!("Update pending on #{record_id}"),
                "Wait for the current change to finish before editing again.",
            );
            return;
        }
        request_drawer_action.run(PendingDrawerAction::Open {
            record_id,
            generation,
        });
    });
    let restore_revision = Callback::new(move |(snapshot, origin_gen): (T, ListGeneration)| {
        let current_gen = current_source_generation();
        let Some(generation) = resolve_restore_generation(origin_gen.source_epoch, current_gen)
        else {
            revisions.set(Vec::new());
            if origin_gen.revision == current_gen.revision {
                query_client.with_value(QueryClient::invalidate_all);
            }
            toaster.warning(
                "Restore cancelled",
                "The data source changed — please refresh and try again.",
            );
            return;
        };
        request_drawer_action.run(PendingDrawerAction::Restore {
            snapshot,
            generation,
        });
    });
    let drawer_is_open = Memo::new(move |_| editing.with(Option::is_some));
    let session_for_sheet = StoredValue::new(active_drawer_session.clone());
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
        pending_delete.set(Some(PendingDelete::Bulk(loaded, ids)));
    });
    let session_for_confirm_delete = active_drawer_session.clone();
    let on_confirm_bulk_delete = Callback::new(move |_| {
        if let Some(request) = pending_delete.get_untracked() {
            pending_delete.set(None);
            let current_rev = invalidation_revision.get_untracked();
            let current_epoch = provider.with_value(|client| client.source_epoch());
            let expected_gen = request.generation();
            if expected_gen.revision != current_rev || expected_gen.source_epoch != current_epoch {
                if expected_gen.source_epoch != current_epoch
                    && expected_gen.revision == current_rev
                {
                    query_client.with_value(QueryClient::invalidate_all);
                }
                toaster.warning(
                    "Delete cancelled",
                    "The data source changed — please review your selection and try again.",
                );
                return;
            }
            match request {
                PendingDelete::Bulk(_, ids) => on_bulk_delete.run((expected_gen, ids)),
                PendingDelete::Single {
                    session_id,
                    generation,
                    id,
                } => {
                    let matches_open = editing.with_untracked(|slot| {
                        slot.as_ref()
                            .is_some_and(|(open_session, _, _)| *open_session == session_id)
                    });
                    if matches_open {
                        let draft_scope = auth
                            .user
                            .with_untracked(|u| u.as_ref().map(|identity| identity.id.clone()));
                        let key = form_draft_key(T::RESOURCE_NAME, &id, draft_scope.as_deref());
                        if let Some(drafts) = active_drawer_drafts
                            .try_update_value(|slot| slot.take())
                            .flatten()
                        {
                            clear_matching_drafts(
                                &key,
                                &[drafts.written.as_ref(), drafts.restored.as_ref()],
                            );
                        }
                        session_for_confirm_delete.fetch_add(1, Ordering::SeqCst);
                        editing.set(None);
                    }
                    on_single_soft_delete.run((generation, id));
                }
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
        if let Some(pending) = pending_delete.get_untracked() {
            let pending_gen = pending.generation();
            let stale_source =
                current_rev != pending_gen.revision || current_epoch != pending_gen.source_epoch;
            let invalidated_target = match &pending {
                PendingDelete::Bulk(_, pending_ids) => {
                    let pending_set: HashSet<&RecordId> = pending_ids.iter().collect();
                    let current_refs: HashSet<&RecordId> = current_ids.iter().collect();
                    current_refs != pending_set
                }
                PendingDelete::Single { session_id, .. } => editing.with_untracked(|slot| {
                    !slot
                        .as_ref()
                        .is_some_and(|(open_session, _, _)| open_session == session_id)
                }),
            };
            if stale_source || invalidated_target {
                pending_delete.set(None);
                if stale_source {
                    toaster.warning(
                        "Delete cancelled",
                        "The data source changed — please review your selection and try again.",
                    );
                }
            }
        }
        if let Some(pending) = pending_purge.get_untracked() {
            let pending_gen = pending.generation();
            let query_changed = pending.query() != &trash_query.get_untracked()
                || pending.query_generation() != trash_query_generation.get_untracked();
            if current_rev != pending_gen.revision
                || current_epoch != pending_gen.source_epoch
                || query_changed
            {
                pending_purge.set(None);
                toaster.warning(
                    "Purge cancelled",
                    "The recycle bin query or data source changed — please review it and try again.",
                );
            }
        }
        if let Some(pending_gen) = pending_drawer_action
            .try_with_value(|slot| {
                slot.as_ref()
                    .and_then(PendingDrawerAction::source_generation)
            })
            .flatten()
        {
            if current_rev != pending_gen.revision || current_epoch != pending_gen.source_epoch {
                drawer_guard.cancel();
                toaster.warning(
                    "Action cancelled",
                    "The data source changed — please review and try again.",
                );
            }
        }
        let epoch_changed = prev.is_some_and(|(_, prior_epoch, _)| prior_epoch != current_epoch)
            || last_loaded.is_some_and(|prior| {
                loaded_gen.is_some_and(|loaded| loaded.source_epoch != prior.source_epoch)
            });
        if epoch_changed {
            revisions.set(Vec::new());
        }
        if source_changed {
            clear_undo_history();
            if T::supports_soft_delete() {
                trash_fetch_seq.with_value(|seq| {
                    seq.fetch_add(1, Ordering::SeqCst);
                });
                trash_search_seq.with_value(|seq| {
                    seq.fetch_add(1, Ordering::SeqCst);
                });
                pending_purge.set(None);
                trash_generation.set(None);
                trash_rows.set(Vec::new());
                trash_total.set(0);
                trash_unavailable_ids.set(HashSet::new());
                trash_unavailable_fetch_tokens.set(HashMap::new());
                trash_error.set(None);
                trash_loading.set(false);
                if trash_open.get_untracked() && can_delete.get_untracked() {
                    fetch_trash.run(());
                }
            }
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

    if T::supports_soft_delete() {
        Effect::new(move |_| {
            if !can_delete.get() {
                trash_fetch_seq.with_value(|seq| {
                    seq.fetch_add(1, Ordering::SeqCst);
                });
                trash_search_seq.with_value(|seq| {
                    seq.fetch_add(1, Ordering::SeqCst);
                });
                trash_open.set(false);
                pending_purge.set(None);
                trash_rows.set(Vec::new());
                trash_total.set(0);
                trash_generation.set(None);
                trash_unavailable_ids.set(HashSet::new());
                trash_unavailable_fetch_tokens.set(HashMap::new());
                trash_error.set(None);
                trash_loading.set(false);
                if pending_delete.with_untracked(Option::is_some) {
                    pending_delete.set(None);
                }
            }
        });
    }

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

    let i18n = admin_ui::use_i18n();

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
                                        {format!("↻ {}", i18n.t("resource.loading_badge"))}
                                    </span>
                                }.into_any()
                            } else if is_revalidating.get() {
                                view! {
                                    <span class="animate-pulse rounded-full border border-sky-500/20 bg-sky-500/10 px-2 py-0.5 font-mono text-[10px] text-sky-500">
                                        {format!("↻ {}", i18n.t("resource.revalidating_badge"))}
                                    </span>
                                }.into_any()
                            } else if !auth.role.get().can_edit() {
                                view! {
                                    <Badge variant=BadgeVariant::Neutral>
                                        {move || format!("🔒 {}", i18n.t("resource.readonly_badge"))}
                                    </Badge>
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
                                        {move || {
                                            let key = match mode {
                                                ViewMode::Grid => "view.grid",
                                                ViewMode::Kanban => "view.kanban",
                                                ViewMode::Tree => "view.tree",
                                                ViewMode::Calendar => "view.calendar",
                                            };
                                            i18n.t(key)
                                        }}
                                    </button>
                                }
                            })
                            .collect_view()}
                    </div>

                    <span class="inline-flex" title=move || i18n.t("action.refetch")>
                        <Button
                            variant=ButtonVariant::Outline
                            size=ButtonSize::Sm
                            on_click=Callback::new(move |_| {
                                refetch.dispatch(());
                            })
                        >
                            <span aria-hidden="true">"↻"</span>
                            <span class="sr-only">{move || i18n.t("action.refetch")}</span>
                        </Button>
                    </span>

                    <details class="relative">
                        <summary class="list-none cursor-pointer rounded-md border border-zinc-200 px-2.5 py-1 text-xs font-medium text-zinc-600 hover:text-zinc-900 dark:border-zinc-800 dark:text-zinc-400 dark:hover:text-zinc-100">
                            {move || format!("⚙ {}", i18n.t("resource.view_menu"))}
                        </summary>
                        <div class="absolute right-0 z-40 mt-1 w-80 space-y-3 rounded-lg border border-zinc-200 bg-white p-3 text-xs shadow-lg dark:border-zinc-800 dark:bg-zinc-900">
                            <div>
                                <p class="mb-1 font-semibold uppercase tracking-wide text-zinc-400">
                                    {move || i18n.t("resource.row_density")}
                                </p>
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
                                                    {move || admin_ui::density_label(&i18n, option)}
                                                </button>
                                            }
                                        })
                                        .collect_view()}
                                </div>
                            </div>

                            <div>
                                <p class="mb-1 font-semibold uppercase tracking-wide text-zinc-400">
                                    {move || i18n.t("resource.columns")}
                                </p>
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
                                                        title=move || i18n.t("resource.move_left")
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
                                                        title=move || i18n.t("resource.move_right")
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
                                                                i18n.t("resource.unpin_left")
                                                            } else {
                                                                i18n.t("resource.pin_left")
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
                                <p class="mb-1 font-semibold uppercase tracking-wide text-zinc-400">
                                    {move || i18n.t("resource.footer_totals")}
                                </p>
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
                                                                <option value=format!("{kind:?}")>
                                                                    {move || admin_ui::aggregation_label(&i18n, kind)}
                                                                </option>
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
                    let kind = error_kind.get().unwrap_or(ListErrorKind::Other);
                    let title_key = match kind {
                        ListErrorKind::Unauthorized => "state.unauthorized_title",
                        ListErrorKind::AccessDenied => "state.forbidden_short",
                        ListErrorKind::NotFound => "state.not_found_resource",
                        ListErrorKind::Network => "state.error_network",
                        ListErrorKind::Other => "state.error_refresh_title",
                    };
                    view! {
                        <ErrorRetryState
                            title=move || i18n.t(title_key)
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
                            i18n.t("resource.loading_rows")
                        } else {
                            let shown = i18n.format_count(filtered_count.get() as u64);
                            let all = i18n.format_count(total.get());
                            let selected = i18n.format_count(selection.count() as u64);
                            format!(
                                "{shown} / {all} • {}",
                                i18n.tf("resource.bulk_selected", &[("count", &selected)]),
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
                                toaster.info(i18n.t_untracked("action.undo"), label);
                            }
                        })
                    >
                        {move || format!("↶ {}", i18n.t("action.undo"))}
                    </Button>
                    <Button
                        variant=ButtonVariant::Outline
                        size=ButtonSize::Sm
                        disabled=bool_signal(move || {
                            has_pending_undo.get() || !undo.get_value().can_redo()
                        })
                        on_click=Callback::new(move |_| {
                            if let Some(label) = run_undo(true) {
                                toaster.info(i18n.t_untracked("action.redo"), label);
                            }
                        })
                    >
                        {move || format!("↷ {}", i18n.t("action.redo"))}
                    </Button>
                    {T::supports_soft_delete().then(|| {
                        view! {
                            <Show when=move || can_delete.get()>
                                <span class="inline-flex" title=move || i18n.t("trash.open_title")>
                                    <Button
                                        variant=ButtonVariant::Outline
                                        size=ButtonSize::Sm
                                        on_click=Callback::new(move |_| {
                                            trash_open.set(true);
                                            fetch_trash.run(());
                                        })
                                    >
                                        {move || {
                                            let loaded = trash_generation.with(Option::is_some);
                                            let count = trash_total.get();
                                            if loaded && count > 0 {
                                                let count_str = i18n.format_count(count);
                                                format!(
                                                    "🗑 {}",
                                                    i18n.tf("trash.button_count", &[("count", &count_str)])
                                                )
                                            } else {
                                                format!("🗑 {}", i18n.t("trash.button"))
                                            }
                                        }}
                                    </Button>
                                </span>
                            </Show>
                        }
                    })}
                    <Button
                        variant=ButtonVariant::Outline
                        size=ButtonSize::Sm
                        on_click=Callback::new(move |_| on_export.run(ExportFormat::CsvExcel))
                    >
                        {move || format!("⬇ {}", i18n.t("action.export_all"))}
                    </Button>
                    <Button
                        variant=ButtonVariant::Outline
                        size=ButtonSize::Sm
                        title="Bulk import from CSV".to_string()
                        on_click=open_import
                    >
                        {move || format!("⬆ {}", i18n.t("action.import"))}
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
                            open_drawer,
                        )}
                    </div>
                }
                .into_any(),
                BodyState::Content(ViewMode::Tree) => view! {
                    <div>
                        {virtual_tree_grid::<T>(
                            filtered,
                            selection,
                            open_drawer,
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
                                    open_drawer,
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
                            open_drawer,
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
                delete_label=move || {
                    if T::supports_soft_delete() {
                        format!("🗑 {}", i18n.t("action.move_to_bin"))
                    } else {
                        format!("🗑 {}", i18n.t("action.delete_selected"))
                    }
                }
                on_select_all_filtered=on_select_all
                on_clear_selection=on_clear_selection
                on_bulk_update_field=on_bulk_update
                on_export=on_export
                on_bulk_delete=on_request_bulk_delete
            />

            {admin_ui::import_modal::import_dialog_with_file::<T>(
                Signal::derive(move || import_open.get()),
                Some(dropped_import),
                Callback::new(move |_| import_open.set(false)),
                on_import,
            )}

            <Sheet
                is_open=drawer_is_open
                on_close=close_drawer
                title=move || i18n.tf("resource.edit_title", &[("resource", T::RESOURCE_LABEL)])
                description="Every mutation is validated, audited and optimistically applied."
            >
                {move || editing.get().map(|(session_id, open_gen, record)| {
                    let record_id = record.record_id();
                    let engine = use_form(record.clone(), Some(T::validate));
                    let form = engine.form;
                    let is_dirty = form.is_dirty;
                    let is_submitting = form.is_submitting;
                    let submit = engine.handle_submit;
                    let record_for_history = record_id.clone();
                    let record_for_delete = StoredValue::new(record_id.clone());

                    let draft_scope = auth
                        .user
                        .with_untracked(|user| user.as_ref().map(|identity| identity.id.clone()));
                    let draft_key = StoredValue::new(form_draft_key(
                        T::RESOURCE_NAME,
                        &record_id,
                        draft_scope.as_deref(),
                    ));
                    let write_in_flight = in_flight_edits
                        .try_with_value(|edits| edits.contains(&record_id, open_gen.source_epoch))
                        .unwrap_or(false);
                    let mut warned_unsupported = false;
                    let initial_draft = if autosave_config.mode == AutoSaveMode::Off {
                        None
                    } else {
                        match load_form_draft::<T>(&draft_key.get_value()) {
                            Some(DecodedDraft::Loaded(envelope)) => {
                                match classify_loaded_draft(
                                    &envelope.value,
                                    &record,
                                    write_in_flight,
                                ) {
                                    LoadedDraftAction::Offer => Some(envelope),
                                    LoadedDraftAction::ClearMatching => {
                                        let _ = clear_form_draft_if_matches(
                                            &draft_key.get_value(),
                                            &envelope.value,
                                        );
                                        None
                                    }
                                    LoadedDraftAction::KeepHidden => None,
                                }
                            }
                            Some(DecodedDraft::UnsupportedVersion(version)) => {
                                warned_unsupported = true;
                                toaster.warning(
                                    "Draft skipped",
                                    format!(
                                        "Stored draft uses unsupported schema v{version} and was left intact. New edits will not be saved as a local draft — save manually."
                                    ),
                                );
                                None
                            }
                            Some(DecodedDraft::Invalid) => {
                                clear_form_draft(&draft_key.get_value());
                                None
                            }
                            None => None,
                        }
                    };
                    let pending_draft = RwSignal::new(Option::<FormDraftEnvelope<T>>::None);
                    pending_draft.set(initial_draft);

                    let autosave_status = RwSignal::new(AutoSaveStatus::Idle);
                    let auto_saving = RwSignal::new(false);
                    let in_flight_snapshot = RwSignal::new(Option::<T>::None);
                    let schedule_tick = RwSignal::new(0u64);
                    let just_restored_at = StoredValue::new(Option::<String>::None);
                    let on_valid = Callback::new(move |updated: T| {
                        let (written, restored) = active_drawer_drafts
                            .try_with_value(|slot| {
                                slot.as_ref()
                                    .filter(|drafts| drafts.session_id == session_id)
                                    .map(|drafts| (drafts.written.clone(), drafts.restored.clone()))
                            })
                            .flatten()
                            .unwrap_or((None, None));
                        save_record.run((updated, open_gen, written, restored));
                    });
                    let warned_unsupported_draft = StoredValue::new(warned_unsupported);
                    let needs_autosave = StoredValue::new(false);
                    let debounce_gen = Arc::new(AtomicU64::new(0));
                    let debounce_for_cleanup = debounce_gen.clone();
                    on_cleanup(move || {
                        debounce_for_cleanup.fetch_add(1, Ordering::SeqCst);
                    });

                    let any_prompt_open = move || {
                        drawer_prompt_open.try_get().unwrap_or(false)
                            || pending_delete.try_with(Option::is_some).unwrap_or(false)
                            || app_prompt_open.is_some_and(|sig| sig.try_get().unwrap_or(false))
                    };
                    let any_prompt_open_untracked = move || {
                        drawer_prompt_open.try_get_untracked().unwrap_or(false)
                            || pending_delete
                                .try_with_untracked(Option::is_some)
                                .unwrap_or(false)
                            || app_prompt_open
                                .is_some_and(|sig| sig.try_get_untracked().unwrap_or(false))
                    };

                    // Track dirtiness scoped to this drawer session so
                    // closing or saving clears the guard synchronously before
                    // reactive disposal runs, and stay dirty while an
                    // in-flight `AutoCommit` snapshot differs from the current
                    // form values (e.g. `A -> B (in flight) -> A`).
                    let values_for_dirty = form.values;
                    let active_dirty = Signal::derive(move || {
                        let still_active = editing
                            .try_with(|slot| {
                                slot.as_ref().map(|(id, _, _)| *id) == Some(session_id)
                            })
                            .unwrap_or(false);
                        if !still_active {
                            return false;
                        }
                        let dirty = is_dirty.get();
                        if dirty {
                            return true;
                        }
                        in_flight_snapshot
                            .try_with(|submitted| {
                                submitted.as_ref().is_some_and(|snapshot| {
                                    values_for_dirty
                                        .try_with(|current| {
                                            is_dirty_or_diverged(dirty, current, Some(snapshot))
                                        })
                                        .unwrap_or(false)
                                })
                            })
                            .unwrap_or(false)
                    });
                    drawer_guard.track(active_dirty);
                    if let Some(app_guard) = unsaved_guard {
                        app_guard.track(active_dirty);
                    }

                    let session_counter = session_for_sheet.get_value();
                    let form_for_autosave = form.clone();
                    let id_for_autosave = record_id.clone();
                    let run_autosave = Callback::new(move |_| {
                        if session_counter.load(Ordering::SeqCst) != session_id
                            || any_prompt_open_untracked()
                        {
                            return;
                        }
                        let dirty = is_dirty.try_get_untracked().unwrap_or(false);
                        let busy = is_submitting.try_get_untracked().unwrap_or(false)
                            || auto_saving.try_get_untracked().unwrap_or(false);
                        let editable = auth
                            .role
                            .try_get_untracked()
                            .is_some_and(|current_role| current_role.can_edit());
                        let valid = if autosave_config.mode == AutoSaveMode::AutoCommit {
                            form_for_autosave.check_valid()
                        } else {
                            true
                        };
                        match decide_autosave(
                            autosave_config.mode,
                            dirty,
                            valid,
                            editable,
                            busy,
                        ) {
                            AutoSaveDecision::Skip => {
                                if !dirty || autosave_config.mode == AutoSaveMode::Off {
                                    let _ = needs_autosave.try_set_value(false);
                                }
                            }
                            AutoSaveDecision::WaitForValid => {
                                let _ = needs_autosave.try_set_value(false);
                                let _ = autosave_status.try_set(AutoSaveStatus::Invalid);
                            }
                            AutoSaveDecision::SaveDraft => {
                                let _ = needs_autosave.try_set_value(false);
                                let saved_at = admin_core::auth::timestamp_now();
                                let key = draft_key.get_value();
                                let snapshot = form_for_autosave.values.try_get_untracked();
                                let wrote = snapshot
                                    .as_ref()
                                    .is_some_and(|value| save_form_draft(&key, value, &saved_at));
                                if wrote {
                                    let _ = active_drawer_drafts.try_update_value(|slot| {
                                        if let Some(drafts) = slot
                                            .as_mut()
                                            .filter(|drafts| drafts.session_id == session_id)
                                        {
                                            drafts.written = snapshot;
                                        }
                                    });
                                    let _ = autosave_status
                                        .try_set(AutoSaveStatus::SavedDraft { saved_at });
                                } else {
                                    let _ = autosave_status
                                        .try_set(AutoSaveStatus::StorageUnavailable);
                                    if !warned_unsupported_draft.try_get_value().unwrap_or(true) {
                                        if let Some(DecodedDraft::UnsupportedVersion(version)) =
                                            load_form_draft::<serde::de::IgnoredAny>(&key)
                                        {
                                            let _ = warned_unsupported_draft.try_set_value(true);
                                            toaster.warning(
                                                "Draft not saved",
                                                format!(
                                                    "A stored draft uses unsupported schema v{version} and was left intact. Save your changes manually."
                                                ),
                                            );
                                        }
                                    }
                                }
                            }
                            AutoSaveDecision::Commit => {
                                let _ = needs_autosave.try_set_value(false);
                                let expected_gen = current_source_generation();
                                if expected_gen != open_gen {
                                    let message = if expected_gen.source_epoch
                                        != open_gen.source_epoch
                                    {
                                        if open_gen.revision == expected_gen.revision {
                                            query_client.with_value(QueryClient::invalidate_all);
                                        }
                                        "Data source changed — reopen this record from the updated list before saving."
                                    } else {
                                        "List refreshed — review and save manually."
                                    };
                                    let _ = autosave_status
                                        .try_set(AutoSaveStatus::Error(message.to_string()));
                                    return;
                                }
                                let epoch = expected_gen.source_epoch;
                                if in_flight_edits
                                    .try_with_value(|edits| edits.contains(&id_for_autosave, epoch))
                                    .unwrap_or(true)
                                {
                                    let _ = autosave_status.try_set(AutoSaveStatus::Error(
                                        "Another update is in progress for this record."
                                            .to_string(),
                                    ));
                                    return;
                                }
                                let Some(snapshot) =
                                    form_for_autosave.values.try_get_untracked()
                                else {
                                    return;
                                };
                                in_flight_edits.update_value(|edits| {
                                    edits.insert(id_for_autosave.clone(), epoch);
                                });
                                let (written_draft, restored_draft) = active_drawer_drafts
                                    .try_with_value(|slot| {
                                        slot.as_ref()
                                            .filter(|drafts| drafts.session_id == session_id)
                                            .map(|drafts| {
                                                (drafts.written.clone(), drafts.restored.clone())
                                            })
                                    })
                                    .flatten()
                                    .unwrap_or((None, None));
                                let previous = data
                                    .try_with_untracked(|rows| {
                                        rows.iter()
                                            .find(|row| row.record_id() == id_for_autosave)
                                            .cloned()
                                    })
                                    .flatten();
                                let my_seq = next_mutation_seq();
                                if previous.is_some() {
                                    reserve_undo(expected_gen, my_seq);
                                }
                                let _ = auto_saving.try_set(true);
                                let _ = in_flight_snapshot.try_set(Some(snapshot.clone()));
                                let _ = autosave_status.try_set(AutoSaveStatus::Saving);

                                let actor = auth.current_or_viewer();
                                let key = draft_key.get_value();
                                let id_for_task = id_for_autosave.clone();
                                let provider = provider.get_value();
                                let query_client = query_client.get_value();
                                let form_for_task = form_for_autosave.clone();
                                let session_for_task = session_counter.clone();

                                leptos::task::spawn_local(async move {
                                    let result = provider
                                        .update::<T>(
                                            T::RESOURCE_NAME,
                                            &id_for_task,
                                            &snapshot,
                                        )
                                        .await;
                                    let _ = in_flight_edits.try_update_value(|edits| {
                                        edits.remove(&id_for_task, epoch);
                                    });
                                    let same_session = session_for_task.load(Ordering::SeqCst)
                                        == session_id;
                                    if same_session {
                                        let _ = auto_saving.try_set(false);
                                    }
                                    let current_epoch = provider.source_epoch();
                                    let same_epoch = current_epoch == expected_gen.source_epoch;
                                    let same_source = invalidation_revision.try_get_untracked()
                                        == Some(expected_gen.revision)
                                        && same_epoch;

                                    match result {
                                        Ok(saved) => {
                                            let audit_message = if same_epoch {
                                                format!(
                                                    "Autosaved {} #{}",
                                                    T::RESOURCE_LABEL,
                                                    id_for_task
                                                )
                                            } else {
                                                format!(
                                                    "Autosave for {} #{} accepted after data source epoch changed ({} -> {}); active store may differ",
                                                    T::RESOURCE_LABEL,
                                                    id_for_task,
                                                    expected_gen.source_epoch,
                                                    current_epoch
                                                )
                                            };
                                            audit.log(
                                                &actor,
                                                AuditAction::Update,
                                                T::RESOURCE_NAME,
                                                id_for_task.to_string(),
                                                audit_message,
                                                AuditStatus::Committed,
                                            );
                                            if same_source {
                                                let _ = set_data.try_update(|rows| {
                                                    if let Some(position) = rows.iter().position(
                                                        |row| row.record_id() == id_for_task,
                                                    ) {
                                                        rows[position] = saved.clone();
                                                    }
                                                });
                                                query_client.patch_record_in_epoch(
                                                    T::RESOURCE_NAME,
                                                    &saved,
                                                    epoch,
                                                );
                                                let undo_cmd = previous.map(|before| {
                                                    let diffs =
                                                        compute_record_diff(&before, &saved);
                                                    if !diffs.is_empty() {
                                                        if let Some(sequence) =
                                                            revision_seq.try_get_untracked()
                                                        {
                                                            let _ = revision_seq
                                                                .try_set(sequence + 1);
                                                            let _ = revisions.try_update(|list| {
                                                                list.insert(
                                                                    0,
                                                                    (
                                                                        expected_gen.source_epoch,
                                                                        RecordRevision::new(
                                                                            sequence,
                                                                            id_for_task.clone(),
                                                                            actor.name.clone(),
                                                                            actor.role.as_str(),
                                                                            format!(
                                                                                "Autosaved {} #{}",
                                                                                T::RESOURCE_LABEL,
                                                                                id_for_task
                                                                            ),
                                                                            diffs,
                                                                            saved.clone(),
                                                                        ),
                                                                    ),
                                                                );
                                                            });
                                                        }
                                                    }
                                                    UndoCommand {
                                                        label: format!(
                                                            "Autosave {} #{}",
                                                            T::RESOURCE_LABEL,
                                                            id_for_task
                                                        ),
                                                        before_rows: vec![before],
                                                        after_rows: vec![saved.clone()],
                                                        affected_ids: vec![id_for_task.clone()],
                                                    }
                                                });
                                                if let Some(cmd) = undo_cmd {
                                                    settle_undo(
                                                        expected_gen,
                                                        my_seq,
                                                        true,
                                                        Some(cmd),
                                                    );
                                                }
                                            } else {
                                                if previous.is_some() {
                                                    settle_undo(expected_gen, my_seq, false, None);
                                                }
                                                if same_epoch {
                                                    // Same backing store accepted the write after
                                                    // a cache invalidation — invalidate the
                                                    // resource cache and refresh if still mounted.
                                                    query_client
                                                        .invalidate_resource(T::RESOURCE_NAME);
                                                    if data_generation
                                                        .try_get_untracked()
                                                        .is_some()
                                                    {
                                                        refetch.dispatch(());
                                                    }
                                                }
                                            }
                                            if same_epoch {
                                                clear_matching_drafts(
                                                    &key,
                                                    &[
                                                        Some(&snapshot),
                                                        Some(&saved),
                                                        written_draft.as_ref(),
                                                        restored_draft.as_ref(),
                                                    ],
                                                );
                                                let _ = active_drawer_drafts.try_update_value(
                                                    |slot| {
                                                        if let Some(drafts) = slot.as_mut().filter(
                                                            |drafts| {
                                                                drafts.session_id == session_id
                                                            },
                                                        ) {
                                                            if drafts.written == written_draft {
                                                                drafts.written = None;
                                                            }
                                                            if drafts.restored == restored_draft {
                                                                drafts.restored = None;
                                                            }
                                                        }
                                                    },
                                                );
                                                if same_session {
                                                    // Advance baseline to the submitted form snapshot
                                                    // rather than `saved` so server-populated fields
                                                    // cannot keep `is_dirty` stuck true. Clear
                                                    // `in_flight_snapshot` afterwards so `active_dirty`
                                                    // cannot briefly drop on `A -> B -> A`.
                                                    form_for_task.mark_clean(snapshot);
                                                    let _ = in_flight_snapshot.try_set(None);
                                                    if is_dirty
                                                        .try_get_untracked()
                                                        .unwrap_or(false)
                                                    {
                                                        let _ = autosave_status
                                                            .try_set(AutoSaveStatus::Dirty);
                                                        let _ = schedule_tick.try_update(|tick| {
                                                            *tick = tick.wrapping_add(1);
                                                        });
                                                    } else {
                                                        let saved_at =
                                                            admin_core::auth::timestamp_now();
                                                        let _ = autosave_status.try_set(
                                                            AutoSaveStatus::Saved { saved_at },
                                                        );
                                                    }
                                                }
                                            } else if same_session {
                                                let _ = in_flight_snapshot.try_set(None);
                                                let _ = autosave_status.try_set(
                                                    AutoSaveStatus::Error(
                                                        "Data source changed while saving — reopen this record from the updated list to check its state."
                                                            .to_string(),
                                                    ),
                                                );
                                            }
                                        }
                                        Err(error) => {
                                            if previous.is_some() {
                                                settle_undo(
                                                    expected_gen,
                                                    my_seq,
                                                    same_source,
                                                    None,
                                                );
                                            }
                                            let status = if error.is_unauthorized() {
                                                AuditStatus::Denied
                                            } else {
                                                AuditStatus::RolledBack
                                            };
                                            audit.log(
                                                &actor,
                                                AuditAction::Update,
                                                T::RESOURCE_NAME,
                                                id_for_task.to_string(),
                                                format!("Autosave failed: {error}"),
                                                status,
                                            );
                                            if same_session {
                                                let _ = in_flight_snapshot.try_set(None);
                                                if is_dirty.try_get_untracked().unwrap_or(false) {
                                                    let _ = autosave_status.try_set(
                                                        AutoSaveStatus::Error(error.to_string()),
                                                    );
                                                } else {
                                                    let _ =
                                                        autosave_status.try_set(AutoSaveStatus::Idle);
                                                }
                                            }
                                        }
                                    }
                                });
                            }
                        }
                    });

                    let debounce_for_retry = debounce_gen.clone();
                    let retry_autosave = Callback::new(move |_| {
                        if any_prompt_open_untracked() {
                            return;
                        }
                        debounce_for_retry.fetch_add(1, Ordering::SeqCst);
                        let _ = run_autosave.try_run(());
                    });

                    let debounce_for_effect = debounce_gen.clone();
                    let session_for_effect = session_for_sheet.get_value();
                    let values_signal = form.values;
                    let values_rev = Memo::new(move |prev: Option<&u64>| {
                        values_signal.track();
                        prev.map_or(0, |count| count.wrapping_add(1))
                    });
                    Effect::new(move |prev: Option<AutoSaveInputs>| {
                        let inputs = AutoSaveInputs {
                            values_rev: values_rev.get(),
                            is_dirty: is_dirty.get(),
                            can_edit: can_edit.get(),
                            schedule_tick: schedule_tick.get(),
                            prompt_open: any_prompt_open(),
                        };
                        let saving_now = auto_saving.try_get_untracked().unwrap_or(false);
                        let restored_at = just_restored_at
                            .try_update_value(Option::take)
                            .flatten();

                        let became_clean =
                            prev.is_some_and(|prior| prior.is_dirty) && !inputs.is_dirty;
                        if became_clean
                            && autosave_config.mode != AutoSaveMode::Off
                            && !saving_now
                        {
                            if let Some(last_written) = active_drawer_drafts
                                .try_update_value(|slot| {
                                    slot.as_mut()
                                        .filter(|drafts| drafts.session_id == session_id)
                                        .and_then(|drafts| drafts.written.take())
                                })
                                .flatten()
                            {
                                let _ = clear_form_draft_if_matches(
                                    &draft_key.get_value(),
                                    &last_written,
                                );
                            }
                        }

                        if inputs.is_dirty
                            && pending_draft.try_with_untracked(Option::is_some) == Some(true)
                        {
                            let _ = pending_draft.try_set(None);
                        }

                        let only_prompt_toggled = inputs.only_prompt_toggled(prev);
                        if !only_prompt_toggled {
                            if let Some(next_status) = autosave_status
                                .try_with_untracked(|current| {
                                    next_status_on_change(
                                        current,
                                        autosave_config.mode,
                                        inputs.is_dirty,
                                        saving_now,
                                        restored_at.as_deref(),
                                    )
                                })
                                .flatten()
                            {
                                let _ = autosave_status.try_set(next_status);
                            }
                        }

                        let token = debounce_for_effect
                            .fetch_add(1, Ordering::SeqCst)
                            .wrapping_add(1);
                        let skip_restored_draft =
                            restored_at.is_some() && autosave_config.mode == AutoSaveMode::Draft;
                        let prev_needs = needs_autosave.try_get_value().unwrap_or(false);
                        let next_needs = next_needs_autosave(
                            prev_needs,
                            autosave_config.mode,
                            inputs,
                            only_prompt_toggled,
                            saving_now,
                            skip_restored_draft,
                        );
                        let _ = needs_autosave.try_set_value(next_needs);
                        if inputs.prompt_open || !inputs.can_edit || saving_now || !next_needs {
                            return inputs;
                        }

                        let delay_ms = autosave_config.effective_debounce_ms();
                        let debounce_counter = debounce_for_effect.clone();
                        let active_session = session_for_effect.clone();
                        leptos::task::spawn_local(async move {
                            TimeoutFuture::new(delay_ms).await;
                            if debounce_counter.load(Ordering::SeqCst) == token
                                && active_session.load(Ordering::SeqCst) == session_id
                            {
                                let _ = run_autosave.try_run(());
                            }
                        });
                        inputs
                    });

                    let form_for_restore = form.clone();

                    view! {
                        <div class="space-y-5">
                            <div class="flex flex-wrap items-center justify-between gap-2">
                                <div class="flex flex-wrap items-center gap-2">
                                    <Badge variant=BadgeVariant::Info>
                                        {format!("{} #{}", T::RESOURCE_LABEL, record_id)}
                                    </Badge>
                                    <AutoSaveIndicator
                                        status=Signal::derive(move || autosave_status.get())
                                        on_retry=retry_autosave
                                    />
                                </div>
                                <div class="flex items-center rounded-lg border border-zinc-200 bg-zinc-100 p-0.5 text-xs dark:border-zinc-800 dark:bg-zinc-900">
                                    {["resource.tab_fields", "resource.tab_history"]
                                        .into_iter()
                                        .enumerate()
                                        .map(|(index, key)| {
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
                                                    {move || i18n.t(key)}
                                                </button>
                                            }
                                        })
                                        .collect_view()}
                                </div>
                            </div>

                            {move || {
                                let form_for_restore = form_for_restore.clone();
                                pending_draft.get().map(|envelope| {
                                    let saved_at = envelope.saved_at.trim().to_string();
                                    let message = if saved_at.is_empty() {
                                        "Unsaved draft found. Restore it or discard to keep the current record."
                                            .to_string()
                                    } else {
                                        format!(
                                            "Unsaved draft found (saved at {saved_at}). Restore it or discard to keep the current record."
                                        )
                                    };
                                    let restored_value = StoredValue::new(envelope.value);
                                    let restored_at = StoredValue::new(envelope.saved_at);
                                    view! {
                                        <div
                                            role="region"
                                            aria-label="Recovered draft"
                                            class="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-sky-500/30 bg-sky-500/10 px-3 py-2.5 text-xs text-sky-900 dark:text-sky-200"
                                        >
                                            <span class="min-w-0 flex-1">{message}</span>
                                            <div class="flex items-center gap-1.5">
                                                <Button
                                                    variant=ButtonVariant::Ghost
                                                    size=ButtonSize::Sm
                                                    on_click=Callback::new(move |_| {
                                                        let key = draft_key.get_value();
                                                        let displayed = restored_value.get_value();
                                                        if clear_form_draft_if_matches(
                                                            &key, &displayed,
                                                        ) {
                                                            pending_draft.set(None);
                                                            return;
                                                        }
                                                        match load_form_draft::<T>(&key) {
                                                            Some(DecodedDraft::Loaded(
                                                                replacement,
                                                            )) => {
                                                                if replacement.value == displayed {
                                                                    toaster.warning(
                                                                        "Could not discard draft",
                                                                        "Browser storage could not be cleared.",
                                                                    );
                                                                } else {
                                                                    pending_draft
                                                                        .set(Some(replacement));
                                                                    toaster.info(
                                                                        "Newer draft detected",
                                                                        "A newer draft was saved in another tab — review before discarding.",
                                                                    );
                                                                }
                                                            }
                                                            Some(
                                                                DecodedDraft::UnsupportedVersion(
                                                                    version,
                                                                ),
                                                            ) => {
                                                                pending_draft.set(None);
                                                                if !warned_unsupported_draft
                                                                    .try_get_value()
                                                                    .unwrap_or(true)
                                                                {
                                                                    let _ = warned_unsupported_draft
                                                                        .try_set_value(true);
                                                                    toaster.warning(
                                                                        "Draft skipped",
                                                                        format!(
                                                                            "A stored draft uses unsupported schema v{version} and was left intact. New edits will not be saved as a local draft — save manually."
                                                                        ),
                                                                    );
                                                                }
                                                            }
                                                            Some(DecodedDraft::Invalid) => {
                                                                clear_form_draft(&key);
                                                                pending_draft.set(None);
                                                            }
                                                            None => {
                                                                pending_draft.set(None);
                                                            }
                                                        }
                                                    })
                                                >
                                                    "Discard"
                                                </Button>
                                                <Button
                                                    variant=ButtonVariant::Outline
                                                    size=ButtonSize::Sm
                                                    on_click=Callback::new(move |_| {
                                                        let value = restored_value.get_value();
                                                        pending_draft.set(None);
                                                        drawer_tab.set(0);
                                                        let _ = active_drawer_drafts
                                                            .try_update_value(|slot| {
                                                                if let Some(drafts) = slot
                                                                    .as_mut()
                                                                    .filter(|drafts| {
                                                                        drafts.session_id
                                                                            == session_id
                                                                    })
                                                                {
                                                                    drafts.restored =
                                                                        Some(value.clone());
                                                                }
                                                            });
                                                        just_restored_at.set_value(Some(
                                                            restored_at.get_value(),
                                                        ));
                                                        form_for_restore.replace_values(value);
                                                    })
                                                >
                                                    "Restore"
                                                </Button>
                                            </div>
                                        </div>
                                    }
                                })
                            }}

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
                                                if is_submitting.get_untracked()
                                                    || auto_saving.get_untracked()
                                                {
                                                    return;
                                                }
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

                                            <div class="flex items-center justify-between gap-2 border-t border-zinc-100 pt-5 dark:border-zinc-900">
                                                <div>
                                                    {T::supports_soft_delete().then(|| {
                                                        view! {
                                                            <Show when=move || can_delete.get()>
                                                                <Button
                                                                    variant=ButtonVariant::Destructive
                                                                    size=ButtonSize::Sm
                                                                    title="Move this record to the recycle bin (save or discard unsaved edits first)".to_string()
                                                                    disabled=bool_signal(move || {
                                                                        is_dirty.get()
                                                                            || is_submitting.get()
                                                                            || auto_saving.get()
                                                                            || !rows_match_current_source.get()
                                                                    })
                                                                    on_click=Callback::new(move |_| {
                                                                        if is_dirty.get_untracked()
                                                                            || is_submitting.get_untracked()
                                                                            || auto_saving.get_untracked()
                                                                        {
                                                                            return;
                                                                        }
                                                                        if open_gen != current_source_generation() {
                                                                            toaster.warning(
                                                                                "Delete cancelled",
                                                                                "The data source changed — reopen this record first.",
                                                                            );
                                                                            return;
                                                                        }
                                                                        pending_delete.set(Some(PendingDelete::Single {
                                                                            session_id,
                                                                            generation: open_gen,
                                                                            id: record_for_delete.get_value(),
                                                                        }));
                                                                    })
                                                                >
                                                                    {move || format!("🗑 {}", i18n.t("action.move_to_bin"))}
                                                                </Button>
                                                            </Show>
                                                        }
                                                    })}
                                                </div>
                                                <div class="flex items-center gap-2">
                                                    <Button
                                                        variant=ButtonVariant::Outline
                                                        size=ButtonSize::Sm
                                                        on_click=close_drawer
                                                    >
                                                        {move || i18n.t("action.cancel")}
                                                    </Button>
                                                    <Button
                                                        variant=ButtonVariant::Primary
                                                        size=ButtonSize::Sm
                                                        kind="submit"
                                                        disabled=bool_signal(move || {
                                                            is_submitting.get() || auto_saving.get()
                                                        })
                                                    >
                                                        {move || {
                                                            if is_submitting.get() || auto_saving.get() {
                                                                i18n.t("action.saving")
                                                            } else {
                                                                i18n.t("action.save_changes")
                                                            }
                                                        }}
                                                    </Button>
                                                </div>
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
                                            .filter_map(|(rev_epoch, revision)| {
                                                (rev_epoch == open_gen.source_epoch
                                                    && revision.record_id == target)
                                                    .then_some(revision)
                                            })
                                            .collect::<Vec<_>>()
                                    });

                                    view! {
                                        <div>
                                            {admin_ui::revision_timeline::<T>(
                                                history,
                                                Callback::new(move |revision: RecordRevision<T>| {
                                                    restore_revision
                                                        .run((revision.snapshot_after, open_gen));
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

            {T::supports_soft_delete().then(|| {
                view! {
                    <RecycleBinDrawer<T>
                        is_open=Signal::derive(move || trash_open.get())
                        on_close=Callback::new(move |_| {
                            trash_open.set(false);
                            pending_purge.set(None);
                            trash_fetch_seq.with_value(|seq| {
                                seq.fetch_add(1, Ordering::SeqCst);
                            });
                            trash_search_seq.with_value(|seq| {
                                seq.fetch_add(1, Ordering::SeqCst);
                            });
                            trash_generation.set(None);
                            trash_rows.set(Vec::new());
                            trash_total.set(0);
                            trash_unavailable_ids.set(HashSet::new());
                            trash_unavailable_fetch_tokens.set(HashMap::new());
                            trash_loading.set(false);
                        })
                        rows=Signal::derive(move || trash_rows.get())
                        total=Signal::derive(move || trash_total.get())
                        query=Signal::derive(move || trash_query.get())
                        on_query_change=on_trash_query_change
                        loading=Signal::derive(move || trash_loading.get())
                        error=Signal::derive(move || trash_error.get())
                        busy_ids=Signal::derive(move || trash_busy_ids.get())
                        unavailable_ids=Signal::derive(move || trash_unavailable_ids.get())
                        can_manage=can_delete
                        actions_blocked=Signal::derive(move || {
                            let _ = invalidation_revision.get();
                            let _ = data_generation.get();
                            if trash_loading.get() {
                                Some("Refreshing recycle bin…")
                            } else if trash_generation.get() == Some(current_source_generation()) {
                                None
                            } else {
                                Some("Recycle bin is out of date — refresh before modifying.")
                            }
                        })
                        on_refresh=fetch_trash
                        on_restore=on_restore_record
                        on_purge=on_request_purge
                        on_purge_all=on_request_purge_all
                    />
                }
            })}

            <ConfirmDialog
                is_open=Signal::derive(move || pending_delete.with(Option::is_some))
                title=move || {
                    let resource = T::RESOURCE_LABEL.to_ascii_lowercase();
                    if T::supports_soft_delete() {
                        i18n.tf("trash.confirm_move_title", &[("resource", &resource)])
                    } else {
                        i18n.tf("trash.confirm_delete_title", &[("resource", &resource)])
                    }
                }
                description=Signal::derive(move || {
                    let count = pending_delete
                        .with(|entry| entry.as_ref().map_or(0, PendingDelete::count));
                    let noun = if count == 1 { "record" } else { "records" };
                    let label = T::RESOURCE_LABEL.to_ascii_lowercase();
                    if T::supports_soft_delete() {
                        format!(
                            "Moves {count} {noun} from {label} to the recycle bin. You can restore them later or press ⌘Z to undo."
                        )
                    } else {
                        format!(
                            "This permanently removes {count} selected {noun} from {label} and cannot be undone."
                        )
                    }
                })
                confirm_label=move || {
                    if T::supports_soft_delete() {
                        i18n.t("action.move_to_bin")
                    } else {
                        i18n.t("action.delete")
                    }
                }
                cancel_label=move || i18n.t("action.cancel")
                destructive=true
                on_cancel=on_cancel_bulk_delete
                on_confirm=on_confirm_bulk_delete
            />

            {T::supports_soft_delete().then(|| {
                view! {
                    <ConfirmDialog
                        is_open=Signal::derive(move || pending_purge.with(Option::is_some))
                        title=move || i18n.t("trash.confirm_purge_title")
                        description=Signal::derive(move || {
                            pending_purge.with(|entry| match entry {
                                Some(PendingPurge::Single { id, .. }) => {
                                    let id = id.to_string();
                                    let resource = T::RESOURCE_LABEL.to_ascii_lowercase();
                                    i18n.tf(
                                        "trash.confirm_purge_single",
                                        &[("id", &id), ("resource", &resource)],
                                    )
                                }
                                Some(PendingPurge::Many { ids, scope, .. }) => {
                                    let count = ids.len();
                                    let count_str = i18n.format_count(count as u64);
                                    let key = match (*scope, count) {
                                        (RecycleBinPurgeScope::CurrentPage, 1) => {
                                            "trash.confirm_purge_page_one"
                                        }
                                        (RecycleBinPurgeScope::CurrentPage, _) => {
                                            "trash.confirm_purge_page"
                                        }
                                        (RecycleBinPurgeScope::CurrentSearch, 1) => {
                                            "trash.confirm_purge_search_one"
                                        }
                                        (RecycleBinPurgeScope::CurrentSearch, _) => {
                                            "trash.confirm_purge_search"
                                        }
                                        (RecycleBinPurgeScope::AllRecycleBin, 1) => {
                                            "trash.confirm_purge_many_one"
                                        }
                                        (RecycleBinPurgeScope::AllRecycleBin, _) => {
                                            "trash.confirm_purge_many"
                                        }
                                    };
                                    i18n.tf(key, &[("count", &count_str)])
                                }
                                None => String::new(),
                            })
                        })
                        confirm_label=move || i18n.t("action.permanently_delete")
                        cancel_label=move || i18n.t("action.cancel")
                        destructive=true
                        on_cancel=on_cancel_purge
                        on_confirm=on_confirm_purge
                    />
                }
            })}

            <UnsavedChangesDialog
                guard=drawer_guard
                description="You have unsaved edits in this form. Discard them and continue?"
                confirm_label="Discard changes"
                cancel_label="Keep editing"
            />

            <div class="pt-2 text-center font-mono text-[10px] text-zinc-400">
                "Double-click a cell to edit • ⌘K commands • ⌘Z undo • ⌘⇧Z redo"
            </div>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::{
        can_start_calendar_drag, classify_loaded_draft, current_read_confirms_deleted,
        definite_failed_id, epoch_drift_needs_invalidation, is_dirty_or_diverged,
        is_newer_fetch_token, next_needs_autosave, next_status_on_change,
        purge_failure_invalidates_snapshot, purge_ids_are_current, purge_request_is_current,
        recycle_bin_list_params, recycle_bin_list_params_with_id_field, resolve_restore_generation,
        retain_revalidated_unavailable_ids, AutoSaveInputs, InFlightEdits, ListGeneration,
        LoadedDraftAction, PendingDrawerAction, PendingPurge, PendingUndoQueue, ViewMode,
    };
    use admin_forms::{AutoSaveMode, AutoSaveStatus};
    use admin_ui::{RecycleBinPurgeScope, RecycleBinQuery};
    use std::collections::{HashMap, HashSet};

    #[test]
    fn autosave_status_transitions_preserve_saved_and_in_flight_states() {
        let saved = AutoSaveStatus::Saved {
            saved_at: "12:00:00 UTC".into(),
        };
        let draft = AutoSaveStatus::SavedDraft {
            saved_at: "11:59:00 UTC".into(),
        };

        // Clean forms keep Idle / Saved / active Saving, and clear transient flags.
        assert_eq!(
            next_status_on_change(
                &AutoSaveStatus::Idle,
                AutoSaveMode::Draft,
                false,
                false,
                None
            ),
            None
        );
        assert_eq!(
            next_status_on_change(&saved, AutoSaveMode::AutoCommit, false, false, None),
            None
        );
        assert_eq!(
            next_status_on_change(
                &AutoSaveStatus::Saving,
                AutoSaveMode::AutoCommit,
                false,
                true,
                None,
            ),
            None
        );
        for transient in [
            AutoSaveStatus::Dirty,
            AutoSaveStatus::Invalid,
            AutoSaveStatus::StorageUnavailable,
            AutoSaveStatus::Error("boom".into()),
            draft.clone(),
        ] {
            assert_eq!(
                next_status_on_change(&transient, AutoSaveMode::Draft, false, false, None),
                Some(AutoSaveStatus::Idle)
            );
        }

        // Dirty while auto-saving leaves `Saving` visible until settled.
        assert_eq!(
            next_status_on_change(
                &AutoSaveStatus::Saving,
                AutoSaveMode::AutoCommit,
                true,
                true,
                None,
            ),
            None
        );

        // Restoring a draft preserves `SavedDraft` in Draft mode, but marks Dirty in AutoCommit/Off.
        assert_eq!(
            next_status_on_change(
                &AutoSaveStatus::Idle,
                AutoSaveMode::Draft,
                true,
                false,
                Some("11:59:00 UTC"),
            ),
            Some(draft.clone())
        );
        assert_eq!(
            next_status_on_change(
                &AutoSaveStatus::Idle,
                AutoSaveMode::AutoCommit,
                true,
                false,
                Some("11:59:00 UTC"),
            ),
            Some(AutoSaveStatus::Dirty)
        );
        assert_eq!(
            next_status_on_change(
                &AutoSaveStatus::Idle,
                AutoSaveMode::Off,
                true,
                false,
                Some("11:59:00 UTC"),
            ),
            Some(AutoSaveStatus::Dirty)
        );

        // Subsequent edits move SavedDraft/Error/Idle back to Dirty; already-Dirty is a no-op.
        assert_eq!(
            next_status_on_change(&draft, AutoSaveMode::Draft, true, false, None),
            Some(AutoSaveStatus::Dirty)
        );
        assert_eq!(
            next_status_on_change(
                &AutoSaveStatus::Dirty,
                AutoSaveMode::Draft,
                true,
                false,
                None,
            ),
            None
        );

        assert_eq!(
            classify_loaded_draft(&"draft", &"current", false),
            LoadedDraftAction::Offer
        );
        assert_eq!(
            classify_loaded_draft(&"draft", &"current", true),
            LoadedDraftAction::Offer
        );
        assert_eq!(
            classify_loaded_draft(&"same", &"same", false),
            LoadedDraftAction::ClearMatching
        );
        assert_eq!(
            classify_loaded_draft(&"same", &"same", true),
            LoadedDraftAction::KeepHidden
        );
    }

    #[test]
    fn dirty_guard_detects_revert_while_autocommit_is_in_flight() {
        // Baseline A, edited to B (in flight), reverted back to A: `is_dirty`
        // is false relative to baseline A, yet values diverge from B.
        assert!(is_dirty_or_diverged(false, &"A", Some(&"B")));
        // Still equal to the in-flight snapshot and not dirty.
        assert!(!is_dirty_or_diverged(false, &"B", Some(&"B")));
        // Dirty relative to baseline even if snapshot matches or is absent.
        assert!(is_dirty_or_diverged(true, &"B", Some(&"B")));
        assert!(is_dirty_or_diverged(true, &"B", None));
        assert!(!is_dirty_or_diverged(false, &"A", None));
    }

    #[test]
    fn autosave_prompt_toggle_pauses_without_spurious_resave() {
        let base = AutoSaveInputs {
            values_rev: 1,
            is_dirty: true,
            can_edit: true,
            schedule_tick: 0,
            prompt_open: false,
        };
        let opened = AutoSaveInputs {
            prompt_open: true,
            ..base
        };
        let edited_while_open = AutoSaveInputs {
            values_rev: 2,
            ..opened
        };
        assert!(opened.only_prompt_toggled(Some(base)));
        assert!(!opened.only_prompt_toggled(None));
        assert!(!edited_while_open.only_prompt_toggled(Some(opened)));

        // Unsaved pending edit stays queued across prompt open -> cancel.
        assert!(next_needs_autosave(
            false,
            AutoSaveMode::AutoCommit,
            base,
            false,
            false,
            false
        ));
        assert!(next_needs_autosave(
            true,
            AutoSaveMode::AutoCommit,
            opened,
            true,
            false,
            false
        ));
        assert!(next_needs_autosave(
            true,
            AutoSaveMode::AutoCommit,
            base,
            true,
            false,
            false
        ));
        // Already-saved draft (prev_needs = false) stays false when prompt closes.
        assert!(!next_needs_autosave(
            false,
            AutoSaveMode::Draft,
            base,
            true,
            false,
            false
        ));
        // Clean, Off mode, or restored draft resets needs_autosave.
        let clean = AutoSaveInputs {
            is_dirty: false,
            ..base
        };
        assert!(!next_needs_autosave(
            true,
            AutoSaveMode::Draft,
            clean,
            false,
            false,
            false
        ));
        assert!(!next_needs_autosave(
            true,
            AutoSaveMode::Off,
            base,
            false,
            false,
            false
        ));
        assert!(!next_needs_autosave(
            true,
            AutoSaveMode::Draft,
            base,
            false,
            false,
            true
        ));
        // While saving, keep previous flag untouched until settlement bumps schedule_tick.
        assert!(!next_needs_autosave(
            false,
            AutoSaveMode::AutoCommit,
            base,
            false,
            true,
            false
        ));
    }

    #[test]
    fn pending_drawer_action_exposes_captured_generation() {
        let generation = ListGeneration {
            source_epoch: 2,
            revision: 7,
        };
        assert_eq!(PendingDrawerAction::<i32>::Close.source_generation(), None);
        assert_eq!(
            PendingDrawerAction::<i32>::Open {
                record_id: admin_core::RecordId::Number(1),
                generation,
            }
            .source_generation(),
            Some(generation)
        );
        assert_eq!(
            PendingDrawerAction::Restore {
                snapshot: 2,
                generation,
            }
            .source_generation(),
            Some(generation)
        );
    }

    #[test]
    fn recycle_bin_params_use_requested_page_size_and_optional_search() {
        let query = RecycleBinQuery::default().with_search("alpha").with_page(3);
        let params = recycle_bin_list_params(&query);
        assert_eq!(params.pagination.page, 3);
        assert_eq!(params.pagination.per_page, 100);
        assert_eq!(params.sort_chain(), vec![admin_core::Sort::asc("id")]);
        let custom_id = recycle_bin_list_params_with_id_field(&query, "sku");
        assert_eq!(custom_id.sort_chain(), vec![admin_core::Sort::asc("sku")]);
        assert_eq!(params.filter.search.as_deref(), Some("alpha"));
        assert!(params
            .filter
            .fields
            .contains_key(admin_core::querying::TRASH_FILTER_KEY));

        let empty_search = recycle_bin_list_params(&RecycleBinQuery::default().with_search("  "));
        assert!(empty_search.filter.search.is_none());
        assert_eq!(empty_search.pagination.page, 1);
    }

    #[test]
    fn pending_purge_guards_reject_source_query_snapshot_and_id_changes() {
        let generation = ListGeneration {
            source_epoch: 2,
            revision: 7,
        };
        let query = RecycleBinQuery::default().with_page(2);
        let ids = vec![
            admin_core::RecordId::Number(1),
            admin_core::RecordId::Number(2),
        ];
        let query_generation = 11;
        let snapshot_token = 23;
        let request = PendingPurge::Many {
            generation,
            query_generation,
            query: query.clone(),
            snapshot_token,
            ids: ids.clone(),
            scope: RecycleBinPurgeScope::CurrentPage,
        };
        assert!(purge_request_is_current(
            &request,
            generation,
            query_generation,
            &query,
            snapshot_token,
        ));
        assert!(!purge_request_is_current(
            &request,
            ListGeneration {
                source_epoch: 3,
                revision: 7,
            },
            query_generation,
            &query,
            snapshot_token,
        ));
        assert!(!purge_request_is_current(
            &request,
            generation,
            query_generation,
            &query.clone().with_page(3),
            snapshot_token,
        ));
        assert!(!purge_request_is_current(
            &request,
            generation,
            query_generation,
            &query.clone().with_search("alpha"),
            snapshot_token,
        ));
        assert!(!purge_request_is_current(
            &request,
            generation,
            query_generation + 1,
            &query,
            snapshot_token,
        ));
        assert!(!purge_request_is_current(
            &request,
            generation,
            query_generation,
            &query,
            snapshot_token + 1,
        ));

        // A late failure must not invalidate or refresh a newer snapshot.
        assert!(purge_failure_invalidates_snapshot(
            &request,
            generation,
            generation,
            query_generation,
            &query,
            snapshot_token,
            snapshot_token,
        ));
        assert!(!purge_failure_invalidates_snapshot(
            &request,
            generation,
            generation,
            query_generation,
            &query,
            snapshot_token + 1,
            snapshot_token,
        ));
        // A newer list read owns the snapshot even before it publishes.
        assert!(!purge_failure_invalidates_snapshot(
            &request,
            generation,
            generation,
            query_generation,
            &query,
            snapshot_token,
            snapshot_token + 1,
        ));
        assert!(!purge_failure_invalidates_snapshot(
            &request,
            generation,
            generation,
            query_generation,
            &query.clone().with_page(3),
            snapshot_token,
            snapshot_token,
        ));
        assert!(!purge_failure_invalidates_snapshot(
            &request,
            generation,
            ListGeneration {
                source_epoch: 2,
                revision: 8,
            },
            query_generation,
            &query,
            snapshot_token,
            snapshot_token,
        ));

        assert!(purge_ids_are_current(false, &ids, &ids));
        assert!(!purge_ids_are_current(false, &ids[..1], &ids));
        assert!(!purge_ids_are_current(
            false,
            &[ids[0].clone(), admin_core::RecordId::Number(3)],
            &ids,
        ));
        assert!(purge_ids_are_current(true, &ids, &ids[..1]));
        assert!(!purge_ids_are_current(false, &ids, &[]));
    }

    #[test]
    fn epoch_recovery_preserves_an_already_revalidated_drawer_snapshot() {
        let old = ListGeneration {
            source_epoch: 1,
            revision: 7,
        };
        let new = ListGeneration {
            source_epoch: 2,
            revision: 7,
        };

        assert!(epoch_drift_needs_invalidation(old, Some(new), Some(old)));
        assert!(epoch_drift_needs_invalidation(old, Some(new), None));
        assert!(!epoch_drift_needs_invalidation(old, Some(new), Some(new)));
        assert!(!epoch_drift_needs_invalidation(old, Some(old), Some(old)));
        assert!(!epoch_drift_needs_invalidation(
            old,
            Some(ListGeneration {
                source_epoch: 2,
                revision: 8,
            }),
            None,
        ));
    }

    #[test]
    fn definite_failures_survive_replacement_queries_and_require_exact_ids() {
        use admin_core::{DataError, RecordId};

        let expected = ListGeneration {
            source_epoch: 2,
            revision: 7,
        };
        let string_id = RecordId::String("1".into());
        let requested = [string_id.clone()];

        // There is deliberately no loaded-generation or loaded-ID guard here:
        // replacement queries must not erase definite single-row evidence.
        for error in [
            DataError::NotFound("missing".into()),
            DataError::Conflict("active".into()),
        ] {
            assert_eq!(
                definite_failed_id(true, &error, expected, Some(expected), &requested),
                Some(string_id.clone())
            );
        }
        assert!(definite_failed_id(
            true,
            &DataError::Network("offline".into()),
            expected,
            Some(expected),
            &requested,
        )
        .is_none());
        assert!(definite_failed_id(
            false,
            &DataError::NotFound("missing".into()),
            expected,
            Some(expected),
            &requested,
        )
        .is_none());
        assert!(definite_failed_id(
            true,
            &DataError::NotFound("missing".into()),
            expected,
            Some(expected),
            &[],
        )
        .is_none());
        assert!(definite_failed_id(
            true,
            &DataError::NotFound("missing".into()),
            expected,
            Some(expected),
            &[string_id.clone(), RecordId::Number(2)],
        )
        .is_none());

        // A source epoch or revision switch is not the same source.
        assert!(definite_failed_id(
            true,
            &DataError::NotFound("missing".into()),
            ListGeneration {
                source_epoch: 1,
                revision: 7,
            },
            Some(expected),
            &requested,
        )
        .is_none());
        assert!(definite_failed_id(
            true,
            &DataError::NotFound("missing".into()),
            expected,
            Some(ListGeneration {
                source_epoch: 2,
                revision: 8,
            }),
            &requested,
        )
        .is_none());

        // Current-read reconciliation does not coerce numeric and string IDs.
        assert!(current_read_confirms_deleted(&string_id, &string_id, true));
        assert!(!current_read_confirms_deleted(
            &RecordId::Number(1),
            &string_id,
            true,
        ));
        assert!(!current_read_confirms_deleted(
            &string_id, &string_id, false
        ));
    }

    #[test]
    fn unavailable_revalidation_is_per_typed_id_and_requires_a_deleted_row() {
        use admin_core::RecordId;

        let string_id = RecordId::String("1".into());
        let numeric_id = RecordId::Number(1);
        let markers = HashMap::from([(string_id.clone(), 1), (numeric_id.clone(), 2)]);

        // A read after both failures can revalidate both exact IDs.
        let mut blocked = HashSet::from([string_id.clone(), numeric_id.clone()]);
        let revalidated = HashSet::from([string_id.clone(), numeric_id.clone()]);
        retain_revalidated_unavailable_ids(&mut blocked, &markers, 3, &revalidated);
        assert!(blocked.is_empty());

        // A read at Y's failure token is too old for Y, but is newer than X's
        // failure and therefore re-enables only X.
        let mut blocked = HashSet::from([string_id.clone(), numeric_id.clone()]);
        retain_revalidated_unavailable_ids(&mut blocked, &markers, 2, &revalidated);
        assert_eq!(blocked, HashSet::from([numeric_id.clone()]));

        // Numeric and string IDs remain distinct, and an ID omitted from the
        // page (missing) or not known soft-deleted is never re-enabled.
        let mut blocked = HashSet::from([string_id.clone(), numeric_id.clone()]);
        retain_revalidated_unavailable_ids(
            &mut blocked,
            &markers,
            3,
            &HashSet::from([numeric_id.clone()]),
        );
        assert_eq!(blocked, HashSet::from([string_id]));
    }

    #[test]
    fn purge_confirmation_overlap_and_fetch_tokens_are_stale_safe() {
        use admin_core::RecordId;

        let generation = ListGeneration {
            source_epoch: 1,
            revision: 1,
        };
        let query = RecycleBinQuery::default();
        let first = RecordId::Number(1);
        let second = RecordId::Number(2);
        let single = PendingPurge::Single {
            generation,
            query_generation: 1,
            query: query.clone(),
            snapshot_token: 1,
            id: first.clone(),
        };
        let many = PendingPurge::Many {
            generation,
            query_generation: 1,
            query,
            snapshot_token: 1,
            ids: vec![second.clone()],
            scope: RecycleBinPurgeScope::CurrentPage,
        };
        assert!(single.overlaps(std::slice::from_ref(&first)));
        assert!(!single.overlaps(std::slice::from_ref(&second)));
        assert!(many.overlaps(&[first.clone(), second.clone()]));
        assert!(!many.overlaps(&[first]));

        assert!(is_newer_fetch_token(11, 10));
        assert!(!is_newer_fetch_token(10, 11));
        assert!(is_newer_fetch_token(0, u64::MAX));
        assert!(!is_newer_fetch_token(u64::MAX, 0));
    }

    #[test]
    fn restore_generation_allows_same_epoch_refresh_and_rejects_epoch_switch() {
        let refreshed = ListGeneration {
            source_epoch: 1,
            revision: 9,
        };
        assert_eq!(resolve_restore_generation(1, refreshed), Some(refreshed));
        let switched = ListGeneration {
            source_epoch: 2,
            revision: 1,
        };
        assert_eq!(resolve_restore_generation(1, switched), None);
    }

    #[test]
    fn bulk_in_flight_reservation_is_atomic_per_epoch_and_releases_cleanly() {
        use admin_core::RecordId;

        let mut in_flight = InFlightEdits::default();
        let batch_a = [
            RecordId::Number(1),
            RecordId::Number(2),
            RecordId::Number(1),
        ];
        let batch_overlap = [RecordId::Number(2), RecordId::String("three".into())];

        let keys_a = in_flight
            .try_reserve_all(&batch_a, 0)
            .expect("empty set should accept reservation");
        assert_eq!(keys_a.len(), 2);

        // Overlapping batch in same epoch fails without partially inserting "three".
        assert!(in_flight.try_reserve_all(&batch_overlap, 0).is_none());
        assert!(!in_flight.contains(&RecordId::String("three".into()), 0));

        // Different epoch is independent.
        let keys_other_epoch = in_flight
            .try_reserve_all(&batch_overlap, 1)
            .expect("different epoch should not collide");
        assert_eq!(keys_other_epoch.len(), 2);

        // Releasing epoch-0 batch frees #1 and #2, prunes epoch 0, and keeps epoch 1 intact.
        in_flight.release_all(&keys_a, 0);
        assert!(!in_flight.by_epoch.contains_key(&0));
        assert!(in_flight.contains(&RecordId::Number(2), 1));
        assert!(in_flight.try_reserve_all(&batch_overlap, 0).is_some());
    }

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
