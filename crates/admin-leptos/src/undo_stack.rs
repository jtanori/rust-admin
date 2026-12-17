//! Time-travel undo/redo with inverse compensating mutations.
//!
//! Unlike React-Admin's timer-based "undo window", Rust-Admin commits
//! immediately and keeps reversible snapshots, so `⌘Z` works minutes later.

use admin_core::trash::is_soft_deleted;
use admin_core::{
    AdminResource, BatchDeleteRequest, DataError, DataProviderExt, RecordId, SharedProvider,
};
use leptos::prelude::*;
use serde::{de::DeserializeOwned, Serialize};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

/// Result of attempting to apply the next undo or redo entry when callers
/// enforce an in-flight write reservation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum UndoApplyOutcome {
    Empty,
    Blocked,
    Applied(String),
}

/// Compensating operation class inferred from comparing the source and target
/// snapshots of an [`UndoCommand`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UndoTransition {
    Update,
    SoftDelete,
    Restore,
}

#[derive(Clone)]
pub struct UndoCommand<T> {
    pub label: String,
    pub before_rows: Vec<T>,
    pub after_rows: Vec<T>,
    pub affected_ids: Vec<RecordId>,
}

#[derive(Clone)]
pub struct UndoRedoController<T: Clone + Send + Sync + 'static> {
    pub undo_stack: RwSignal<Vec<UndoCommand<T>>>,
    pub redo_stack: RwSignal<Vec<UndoCommand<T>>>,
    pub limit: usize,
    /// Identifies the currently in-flight asynchronous trash (`SoftDelete` or
    /// `Restore`) transfer along with its affected record IDs so subsequent
    /// undo/redo actions wait in order and pruning an unrelated record does not
    /// discard this transfer's inverse entry.
    pending_transfer: RwSignal<Option<(u64, HashSet<RecordId>)>>,
    next_transfer_id: Arc<AtomicU64>,
    /// Monotonically incremented whenever history is branched, cleared, or
    /// pruned so a late-finishing trash transfer cannot push a stale command
    /// into a newer history timeline.
    history_version: Arc<AtomicU64>,
}

impl<T: Clone + Send + Sync + 'static> Default for UndoRedoController<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: Clone + Send + Sync + 'static> UndoRedoController<T> {
    pub fn new() -> Self {
        Self {
            undo_stack: RwSignal::new(Vec::new()),
            redo_stack: RwSignal::new(Vec::new()),
            limit: 20,
            pending_transfer: RwSignal::new(None),
            next_transfer_id: Arc::new(AtomicU64::new(1)),
            history_version: Arc::new(AtomicU64::new(0)),
        }
    }

    pub fn push(&self, command: UndoCommand<T>) {
        // Branching history invalidates any in-flight trash transfer's right to
        // publish onto the new redo/undo stack and unblocks fresh edits (while
        // per-record in-flight reservations still guard the same row).
        self.history_version.fetch_add(1, Ordering::SeqCst);
        let _ = self.pending_transfer.try_set(None);
        self.redo_stack.update(Vec::clear);
        self.undo_stack.update(|stack| {
            stack.push(command);
            if stack.len() > self.limit {
                stack.remove(0);
            }
        });
    }

    pub fn can_undo(&self) -> bool {
        self.pending_transfer.with(Option::is_none)
            && self.undo_stack.with(|stack| !stack.is_empty())
    }

    pub fn can_redo(&self) -> bool {
        self.pending_transfer.with(Option::is_none)
            && self.redo_stack.with(|stack| !stack.is_empty())
    }

    /// Drops both undo and redo history (for example when the backing data
    /// source changes, so compensating updates cannot target a different store).
    pub fn clear(&self) {
        self.history_version.fetch_add(1, Ordering::SeqCst);
        let _ = self.pending_transfer.try_set(None);
        let _ = self.undo_stack.try_update(Vec::clear);
        let _ = self.redo_stack.try_update(Vec::clear);
    }

    /// Drops any undo or redo entry referencing at least one record in `ids`
    /// (for example after those records are permanently purged).
    pub fn drop_entries_touching(&self, ids: &HashSet<RecordId>) {
        if ids.is_empty() {
            return;
        }
        let hits_pending = self
            .pending_transfer
            .try_with_untracked(|slot| {
                slot.as_ref()
                    .is_some_and(|(_, pending_ids)| pending_ids.iter().any(|id| ids.contains(id)))
            })
            .unwrap_or(false);
        if hits_pending {
            self.history_version.fetch_add(1, Ordering::SeqCst);
        }
        let retain = |stack: &mut Vec<UndoCommand<T>>| {
            stack.retain(|command| !command.affected_ids.iter().any(|id| ids.contains(id)));
        };
        let _ = self.undo_stack.try_update(retain);
        let _ = self.redo_stack.try_update(retain);
    }
}

pub(crate) struct UndoApplyCallbacks<FGen, FCommit, FFail, FSettle> {
    pub is_same_generation: FGen,
    pub on_committed: FCommit,
    pub on_failed: FFail,
    pub on_settled: FSettle,
}

impl<T> UndoRedoController<T>
where
    T: AdminResource + Serialize + DeserializeOwned,
{
    pub(crate) fn peek_next_transition(&self, redo: bool) -> Option<(UndoTransition, String)> {
        let source_stack = if redo {
            &self.redo_stack
        } else {
            &self.undo_stack
        };
        source_stack
            .try_with_untracked(|stack| {
                let command = stack.last()?;
                let (from_rows, to_rows) = if redo {
                    (&command.before_rows, &command.after_rows)
                } else {
                    (&command.after_rows, &command.before_rows)
                };
                Some((
                    classify_transition(from_rows, to_rows),
                    command.label.clone(),
                ))
            })
            .flatten()
    }

    pub(crate) fn try_apply_if_unblocked<FGen, FCommit, FFail, FSettle>(
        &self,
        redo: bool,
        rows: WriteSignal<Vec<T>>,
        provider: SharedProvider,
        expected_epoch: u64,
        try_reserve: impl FnOnce(&[RecordId]) -> bool,
        callbacks: UndoApplyCallbacks<FGen, FCommit, FFail, FSettle>,
    ) -> UndoApplyOutcome
    where
        FGen: Fn() -> bool + 'static,
        FCommit: Fn(UndoTransition, usize, usize, &str) + Clone + 'static,
        FFail: Fn(UndoTransition, Vec<RecordId>, DataError, &str) + Clone + 'static,
        FSettle: Fn(RecordId) + Clone + 'static,
    {
        if self
            .pending_transfer
            .try_with_untracked(Option::is_some)
            .unwrap_or(false)
        {
            return UndoApplyOutcome::Blocked;
        }
        let UndoApplyCallbacks {
            is_same_generation,
            on_committed,
            on_failed,
            on_settled,
        } = callbacks;
        let (source_stack, target_stack) = if redo {
            (self.redo_stack, self.undo_stack)
        } else {
            (self.undo_stack, self.redo_stack)
        };
        let Some(ids) = source_stack
            .try_with_untracked(|stack| {
                let command = stack.last()?;
                let updates = if redo {
                    &command.after_rows
                } else {
                    &command.before_rows
                };
                Some(
                    updates
                        .iter()
                        .map(AdminResource::record_id)
                        .collect::<Vec<_>>(),
                )
            })
            .flatten()
        else {
            return UndoApplyOutcome::Empty;
        };

        if !try_reserve(&ids) {
            return UndoApplyOutcome::Blocked;
        }

        let mut counts = count_ids(&ids);
        let Some(command) = source_stack.try_update(Vec::pop).flatten() else {
            for (id, _) in counts.drain() {
                on_settled(id);
            }
            return UndoApplyOutcome::Empty;
        };
        let label = command.label.clone();
        let (from_rows, updates) = if redo {
            (&command.before_rows, &command.after_rows)
        } else {
            (&command.after_rows, &command.before_rows)
        };
        let transition = classify_transition(from_rows, updates);

        match transition {
            UndoTransition::Update => {
                apply_rows(&rows, updates);

                let remaining = Rc::new(RefCell::new(counts));
                for record in updates {
                    let provider = provider.clone();
                    let record = record.clone();
                    let id = record.record_id();
                    let on_committed = on_committed.clone();
                    let on_settled = on_settled.clone();
                    let remaining = remaining.clone();
                    let label = label.clone();
                    leptos::task::spawn_local(async move {
                        if provider
                            .update::<T>(T::RESOURCE_NAME, &id, &record)
                            .await
                            .is_ok()
                        {
                            on_committed(UndoTransition::Update, 1, 1, &label);
                        }
                        if decrement_remaining(&mut remaining.borrow_mut(), &id) {
                            on_settled(id);
                        }
                    });
                }

                let _ = target_stack.try_update(|stack| stack.push(command));
            }
            UndoTransition::SoftDelete | UndoTransition::Restore => {
                let dedup_ids = deduplicate_ids(&ids);
                let requested = dedup_ids.len();
                let label_for_task = label.clone();
                let all_ids_to_settle: Vec<RecordId> = counts.into_keys().collect();
                let transfer_id = self.next_transfer_id.fetch_add(1, Ordering::SeqCst);
                let start_version = self.history_version.load(Ordering::SeqCst);
                let history_version = self.history_version.clone();
                let pending_transfer = self.pending_transfer;
                let pending_ids: HashSet<RecordId> = dedup_ids.iter().cloned().collect();
                let _ = pending_transfer.try_set(Some((transfer_id, pending_ids)));
                leptos::task::spawn_local(async move {
                    let result = match transition {
                        UndoTransition::SoftDelete => {
                            if dedup_ids.len() == 1 {
                                provider
                                    .delete_in_epoch(
                                        T::RESOURCE_NAME,
                                        &dedup_ids[0],
                                        expected_epoch,
                                    )
                                    .await
                                    .map(|()| 1usize)
                            } else {
                                provider
                                    .delete_many_in_epoch(
                                        T::RESOURCE_NAME,
                                        &BatchDeleteRequest {
                                            ids: dedup_ids.clone(),
                                        },
                                        expected_epoch,
                                    )
                                    .await
                            }
                        }
                        UndoTransition::Restore => {
                            if dedup_ids.len() == 1 {
                                provider
                                    .restore_in_epoch::<T>(
                                        T::RESOURCE_NAME,
                                        &dedup_ids[0],
                                        expected_epoch,
                                    )
                                    .await
                                    .map(|_| 1usize)
                            } else {
                                provider
                                    .restore_many_in_epoch(
                                        T::RESOURCE_NAME,
                                        &dedup_ids,
                                        expected_epoch,
                                    )
                                    .await
                            }
                        }
                        UndoTransition::Update => unreachable!(),
                    };

                    let _ = pending_transfer.try_update(|slot| {
                        if slot.as_ref().is_some_and(|(id, _)| *id == transfer_id) {
                            *slot = None;
                        }
                    });
                    for id in all_ids_to_settle {
                        on_settled(id);
                    }

                    let same_history = history_version.load(Ordering::SeqCst) == start_version
                        && provider.source_epoch() == expected_epoch
                        && is_same_generation();

                    match result {
                        Ok(applied) => {
                            // Responses are count-only for batch trash writes:
                            // only remove rows locally and push the inverse
                            // command onto the target stack when every target
                            // succeeded, so a partial result never hides an
                            // unchanged row or lets redo flip a row another
                            // admin already moved. `on_committed` still fires
                            // to log and refetch authoritative state.
                            if same_history && should_transfer_command(applied, requested) {
                                if transition == UndoTransition::SoftDelete {
                                    let target_rows = if redo {
                                        &command.after_rows
                                    } else {
                                        &command.before_rows
                                    };
                                    apply_rows(&rows, target_rows);
                                }
                                let _ = target_stack.try_update(|stack| stack.push(command));
                            }
                            on_committed(transition, applied, requested, &label_for_task);
                        }
                        Err(error) => {
                            // Preserve a single-record command on the source
                            // stack when the server rejected it without writing
                            // (e.g. chaos 500 / 403) and the history timeline
                            // is still intact. Batch commands are not requeued
                            // because custom providers using the default
                            // sequential `DataProvider` loops may have applied
                            // a prefix before failing; `on_failed` refetches.
                            if same_history
                                && requested == 1
                                && matches!(
                                    error,
                                    DataError::Unauthorized(_)
                                        | DataError::Custom(_)
                                        | DataError::Serialization(_)
                                )
                            {
                                let _ = source_stack.try_update(|stack| stack.push(command));
                            }
                            on_failed(transition, dedup_ids, error, &label_for_task);
                        }
                    }
                });
            }
        }

        UndoApplyOutcome::Applied(label)
    }

    /// Restores the pre-mutation rows locally and pushes compensating updates.
    ///
    /// `on_committed` runs after each compensating write that the provider
    /// accepts, so caches keyed on the resource revision (reference
    /// sub-tables) revalidate against the restored rows — not against the
    /// pre-write store a fetch during the window would have read.
    pub fn undo(
        &self,
        rows: WriteSignal<Vec<T>>,
        provider: SharedProvider,
        on_committed: impl Fn() + Clone + 'static,
    ) -> Option<String> {
        let epoch = provider.source_epoch();
        match self.try_apply_if_unblocked(
            false,
            rows,
            provider,
            epoch,
            |_| true,
            UndoApplyCallbacks {
                is_same_generation: || true,
                on_committed: move |_: UndoTransition, _: usize, _: usize, _: &str| on_committed(),
                on_failed: |_: UndoTransition, _: Vec<RecordId>, _: DataError, _: &str| {},
                on_settled: |_| {},
            },
        ) {
            UndoApplyOutcome::Applied(label) => Some(label),
            UndoApplyOutcome::Empty | UndoApplyOutcome::Blocked => None,
        }
    }

    /// Re-applies the mutation and pushes the forward update.
    ///
    /// Like [`Self::undo`], `on_committed` fires per accepted compensating
    /// write so revision-keyed caches follow the store.
    pub fn redo(
        &self,
        rows: WriteSignal<Vec<T>>,
        provider: SharedProvider,
        on_committed: impl Fn() + Clone + 'static,
    ) -> Option<String> {
        let epoch = provider.source_epoch();
        match self.try_apply_if_unblocked(
            true,
            rows,
            provider,
            epoch,
            |_| true,
            UndoApplyCallbacks {
                is_same_generation: || true,
                on_committed: move |_: UndoTransition, _: usize, _: usize, _: &str| on_committed(),
                on_failed: |_: UndoTransition, _: Vec<RecordId>, _: DataError, _: &str| {},
                on_settled: |_| {},
            },
        ) {
            UndoApplyOutcome::Applied(label) => Some(label),
            UndoApplyOutcome::Empty | UndoApplyOutcome::Blocked => None,
        }
    }
}

pub(crate) fn classify_transition<T: AdminResource>(
    from_rows: &[T],
    to_rows: &[T],
) -> UndoTransition {
    if !T::supports_soft_delete() || to_rows.is_empty() || from_rows.len() != to_rows.len() {
        return UndoTransition::Update;
    }
    let from_all_active = from_rows.iter().all(|row| !is_soft_deleted(row));
    let from_all_deleted = from_rows.iter().all(is_soft_deleted);
    let to_all_active = to_rows.iter().all(|row| !is_soft_deleted(row));
    let to_all_deleted = to_rows.iter().all(is_soft_deleted);
    if from_all_active && to_all_deleted {
        UndoTransition::SoftDelete
    } else if from_all_deleted && to_all_active {
        UndoTransition::Restore
    } else {
        UndoTransition::Update
    }
}

fn deduplicate_ids(ids: &[RecordId]) -> Vec<RecordId> {
    let mut seen = HashSet::with_capacity(ids.len());
    ids.iter()
        .filter(|id| seen.insert((*id).clone()))
        .cloned()
        .collect()
}

fn count_ids(ids: &[RecordId]) -> HashMap<RecordId, usize> {
    let mut counts = HashMap::new();
    for id in ids {
        *counts.entry(id.clone()).or_insert(0) += 1;
    }
    counts
}

fn decrement_remaining(remaining: &mut HashMap<RecordId, usize>, id: &RecordId) -> bool {
    match remaining.get_mut(id) {
        Some(count) if *count > 1 => {
            *count -= 1;
            false
        }
        Some(_) => {
            remaining.remove(id);
            true
        }
        None => false,
    }
}

fn should_transfer_command(applied: usize, requested: usize) -> bool {
    applied > 0 && applied == requested
}

/// Replaces matching rows by id, appending any rows that are missing — or
/// removing soft-deleted rows when `T` supports soft delete so they do not
/// reappear in the active table.
fn apply_rows<T: AdminResource>(rows: &WriteSignal<Vec<T>>, replacement: &[T]) {
    if replacement.is_empty() {
        return;
    }

    let _ = rows.try_update(|current| apply_rows_in_place(current, replacement));
}

fn apply_rows_in_place<T: AdminResource>(current: &mut Vec<T>, replacement: &[T]) {
    if replacement.is_empty() {
        return;
    }

    // Resolve each candidate's final disposition (last entry wins for duplicate
    // IDs) so removals happen in a single O(N) `retain` pass and bulk upserts
    // run in O(N + M) instead of repeated linear scans.
    let mut to_remove: HashSet<RecordId> = HashSet::new();
    let mut to_upsert: Vec<&T> = Vec::new();
    for candidate in replacement {
        let id = candidate.record_id();
        if T::supports_soft_delete() && is_soft_deleted(candidate) {
            to_remove.insert(id);
        } else {
            to_remove.remove(&id);
            to_upsert.push(candidate);
        }
    }

    if !to_remove.is_empty() {
        current.retain(|row| !to_remove.contains(&row.record_id()));
    }
    if !to_remove.is_empty() {
        to_upsert.retain(|candidate| !to_remove.contains(&candidate.record_id()));
    }
    if to_upsert.is_empty() {
        return;
    }

    if to_upsert.len() == 1 {
        let candidate = to_upsert[0];
        let id = candidate.record_id();
        match current.iter().position(|row| row.record_id() == id) {
            Some(position) => current[position] = candidate.clone(),
            None => current.push(candidate.clone()),
        }
        return;
    }

    let mut index: HashMap<RecordId, usize> = HashMap::with_capacity(current.len());
    for (position, row) in current.iter().enumerate() {
        index.insert(row.record_id(), position);
    }
    for candidate in to_upsert {
        let id = candidate.record_id();
        match index.get(&id).copied() {
            Some(position) => current[position] = candidate.clone(),
            None => {
                let position = current.len();
                current.push(candidate.clone());
                index.insert(id, position);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        apply_rows_in_place, classify_transition, count_ids, decrement_remaining, deduplicate_ids,
        should_transfer_command, UndoCommand, UndoRedoController, UndoTransition,
    };
    use admin_core::{AdminResource, ColumnDef, RecordId};
    use leptos::prelude::{GetUntracked, Set};
    use std::sync::atomic::Ordering;

    #[derive(Clone)]
    struct SoftRow {
        id: u64,
        deleted_at: String,
    }

    impl AdminResource for SoftRow {
        const RESOURCE_NAME: &'static str = "soft";
        const RESOURCE_LABEL: &'static str = "Soft";
        const RESOURCE_ICON: &'static str = "▤";

        fn record_id(&self) -> RecordId {
            RecordId::Number(self.id)
        }

        fn columns() -> Vec<ColumnDef> {
            Vec::new()
        }

        fn field_value(&self, key: &str) -> String {
            match key {
                "id" => self.id.to_string(),
                "deleted_at" => self.deleted_at.clone(),
                _ => String::new(),
            }
        }

        fn supports_soft_delete() -> bool {
            true
        }
    }

    #[test]
    fn duplicate_row_ids_settle_only_once_after_last_write() {
        let a = RecordId::Number(1);
        let b = RecordId::String("x".into());
        let mut counts = count_ids(&[a.clone(), b.clone(), a.clone()]);
        assert!(!decrement_remaining(&mut counts, &a));
        assert!(decrement_remaining(&mut counts, &b));
        assert!(decrement_remaining(&mut counts, &a));
        assert!(!decrement_remaining(&mut counts, &a));
        assert!(counts.is_empty());
        assert_eq!(
            deduplicate_ids(&[a.clone(), b.clone(), a]),
            vec![RecordId::Number(1), b]
        );
    }

    #[test]
    fn classify_transition_distinguishes_soft_delete_restore_and_update() {
        let active = vec![SoftRow {
            id: 1,
            deleted_at: String::new(),
        }];
        let deleted = vec![SoftRow {
            id: 1,
            deleted_at: "2026-12-15T00:00:00Z".into(),
        }];
        assert_eq!(
            classify_transition(&active, &deleted),
            UndoTransition::SoftDelete
        );
        assert_eq!(
            classify_transition(&deleted, &active),
            UndoTransition::Restore
        );
        assert_eq!(
            classify_transition(&active, &active),
            UndoTransition::Update
        );
        assert_eq!(
            classify_transition(&deleted, &deleted),
            UndoTransition::Update
        );
    }

    #[test]
    fn should_transfer_command_requires_full_non_empty_match() {
        assert!(!should_transfer_command(0, 0));
        assert!(!should_transfer_command(0, 2));
        assert!(!should_transfer_command(1, 2));
        assert!(should_transfer_command(1, 1));
        assert!(should_transfer_command(2, 2));
    }

    #[test]
    fn apply_rows_in_place_removes_soft_deleted_in_one_pass_and_upserts() {
        let mut rows = vec![
            SoftRow {
                id: 1,
                deleted_at: String::new(),
            },
            SoftRow {
                id: 2,
                deleted_at: String::new(),
            },
            SoftRow {
                id: 3,
                deleted_at: String::new(),
            },
        ];
        let replacements = vec![
            SoftRow {
                id: 1,
                deleted_at: "2026-12-15T00:00:00Z".into(),
            },
            // Active then deleted for id 3 -> last wins (removed).
            SoftRow {
                id: 3,
                deleted_at: String::new(),
            },
            SoftRow {
                id: 3,
                deleted_at: "2026-12-15T00:00:00Z".into(),
            },
            SoftRow {
                id: 4,
                deleted_at: String::new(),
            },
        ];
        apply_rows_in_place(&mut rows, &replacements);
        let ids: Vec<u64> = rows.iter().map(|r| r.id).collect();
        assert_eq!(ids, vec![2, 4]);
    }

    #[test]
    fn pending_transfer_and_history_version_guard_undo_controller() {
        let owner = leptos::prelude::Owner::new();
        owner.set();
        let controller = UndoRedoController::<SoftRow>::new();
        let make_cmd = |id| UndoCommand {
            label: format!("edit {id}"),
            before_rows: vec![SoftRow {
                id,
                deleted_at: String::new(),
            }],
            after_rows: vec![SoftRow {
                id,
                deleted_at: String::new(),
            }],
            affected_ids: vec![RecordId::Number(id)],
        };
        controller.push(make_cmd(1));
        let v1 = controller.history_version.load(Ordering::SeqCst);
        assert!(controller.can_undo());

        // Simulating an in-flight trash transfer disables undo/redo until settled.
        let pending_a: std::collections::HashSet<RecordId> = [RecordId::Number(10)].into();
        controller.pending_transfer.set(Some((42, pending_a)));
        assert!(!controller.can_undo());
        assert!(!controller.can_redo());

        // Pruning an unrelated purged row does NOT invalidate the pending transfer.
        controller.drop_entries_touching(&[RecordId::Number(99)].into());
        assert_eq!(controller.history_version.load(Ordering::SeqCst), v1);

        // Pruning a row touched by the pending transfer DOES bump history_version.
        controller.drop_entries_touching(&[RecordId::Number(10)].into());
        let v_pruned = controller.history_version.load(Ordering::SeqCst);
        assert!(v_pruned > v1);

        // Pushing a new edit branches history and clears the old transfer block.
        controller.push(make_cmd(2));
        assert!(controller.history_version.load(Ordering::SeqCst) > v_pruned);
        assert!(controller.can_undo());

        // `clear` also bumps history_version and unblocks pending transfers.
        let v2 = controller.history_version.load(Ordering::SeqCst);
        controller
            .pending_transfer
            .set(Some((43, [RecordId::Number(20)].into())));
        controller.clear();
        assert!(controller.history_version.load(Ordering::SeqCst) > v2);
        assert_eq!(controller.pending_transfer.get_untracked(), None);
        assert!(!controller.can_undo());
    }
}
