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
        }
    }

    pub fn push(&self, command: UndoCommand<T>) {
        self.redo_stack.update(Vec::clear);
        self.undo_stack.update(|stack| {
            stack.push(command);
            if stack.len() > self.limit {
                stack.remove(0);
            }
        });
    }

    pub fn can_undo(&self) -> bool {
        self.undo_stack.with(|stack| !stack.is_empty())
    }

    pub fn can_redo(&self) -> bool {
        self.redo_stack.with(|stack| !stack.is_empty())
    }

    /// Drops both undo and redo history (for example when the backing data
    /// source changes, so compensating updates cannot target a different store).
    pub fn clear(&self) {
        let _ = self.undo_stack.try_update(Vec::clear);
        let _ = self.redo_stack.try_update(Vec::clear);
    }

    /// Drops any undo or redo entry referencing at least one record in `ids`
    /// (for example after those records are permanently purged).
    pub fn drop_entries_touching(&self, ids: &HashSet<RecordId>) {
        if ids.is_empty() {
            return;
        }
        let retain = |stack: &mut Vec<UndoCommand<T>>| {
            stack.retain(|command| !command.affected_ids.iter().any(|id| ids.contains(id)));
        };
        let _ = self.undo_stack.try_update(retain);
        let _ = self.redo_stack.try_update(retain);
    }
}

pub(crate) struct UndoApplyCallbacks<FCommit, FFail, FSettle> {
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

    pub(crate) fn try_apply_if_unblocked<FCommit, FFail, FSettle>(
        &self,
        redo: bool,
        rows: WriteSignal<Vec<T>>,
        provider: SharedProvider,
        expected_epoch: u64,
        try_reserve: impl FnOnce(&[RecordId]) -> bool,
        callbacks: UndoApplyCallbacks<FCommit, FFail, FSettle>,
    ) -> UndoApplyOutcome
    where
        FCommit: Fn(UndoTransition, usize, usize, &str) + Clone + 'static,
        FFail: Fn(UndoTransition, Vec<RecordId>, DataError, &str) + Clone + 'static,
        FSettle: Fn(RecordId) + Clone + 'static,
    {
        let UndoApplyCallbacks {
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

                    for id in all_ids_to_settle {
                        on_settled(id);
                    }

                    match result {
                        Ok(applied) => {
                            if provider.source_epoch() == expected_epoch {
                                if transition == UndoTransition::SoftDelete {
                                    let target_rows = if redo {
                                        &command.after_rows
                                    } else {
                                        &command.before_rows
                                    };
                                    apply_rows(&rows, target_rows);
                                }
                                if applied > 0 {
                                    let _ = target_stack.try_update(|stack| stack.push(command));
                                }
                            }
                            on_committed(transition, applied, requested, &label_for_task);
                        }
                        Err(error) => {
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

/// Replaces matching rows by id, appending any rows that are missing — or
/// removing soft-deleted rows when `T` supports soft delete so they do not
/// reappear in the active table.
fn apply_rows<T: AdminResource>(rows: &WriteSignal<Vec<T>>, replacement: &[T]) {
    if replacement.is_empty() {
        return;
    }

    let _ = rows.try_update(|current| {
        for candidate in replacement {
            let id = candidate.record_id();
            if T::supports_soft_delete() && is_soft_deleted(candidate) {
                current.retain(|row| row.record_id() != id);
                continue;
            }
            match current.iter().position(|row| row.record_id() == id) {
                Some(position) => current[position] = candidate.clone(),
                None => current.push(candidate.clone()),
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::{
        classify_transition, count_ids, decrement_remaining, deduplicate_ids, UndoTransition,
    };
    use admin_core::{AdminResource, ColumnDef, RecordId};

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
}
