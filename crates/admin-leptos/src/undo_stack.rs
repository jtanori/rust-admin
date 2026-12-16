//! Time-travel undo/redo with inverse compensating mutations.
//!
//! Unlike React-Admin's timer-based "undo window", Rust-Admin commits
//! immediately and keeps reversible snapshots, so `⌘Z` works minutes later.

use admin_core::{AdminResource, DataProviderExt, RecordId, SharedProvider};
use leptos::prelude::*;
use serde::{de::DeserializeOwned, Serialize};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

/// Result of attempting to apply the next undo or redo entry when callers
/// enforce an in-flight write reservation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum UndoApplyOutcome {
    Empty,
    Blocked,
    Applied(String),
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
}

impl<T> UndoRedoController<T>
where
    T: AdminResource + Serialize + DeserializeOwned,
{
    pub(crate) fn try_apply_if_unblocked(
        &self,
        redo: bool,
        rows: WriteSignal<Vec<T>>,
        provider: SharedProvider,
        try_reserve: impl FnOnce(&[RecordId]) -> bool,
        on_committed: impl Fn() + Clone + 'static,
        on_settled: impl Fn(RecordId) + Clone + 'static,
    ) -> UndoApplyOutcome {
        let (source_stack, target_stack) = if redo {
            (&self.redo_stack, &self.undo_stack)
        } else {
            (&self.undo_stack, &self.redo_stack)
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
        let updates = if redo {
            &command.after_rows
        } else {
            &command.before_rows
        };

        apply_rows(&rows, updates);

        let remaining = Rc::new(RefCell::new(counts));
        for record in updates {
            let provider = provider.clone();
            let record = record.clone();
            let id = record.record_id();
            let on_committed = on_committed.clone();
            let on_settled = on_settled.clone();
            let remaining = remaining.clone();
            leptos::task::spawn_local(async move {
                if provider
                    .update::<T>(T::RESOURCE_NAME, &id, &record)
                    .await
                    .is_ok()
                {
                    on_committed();
                }
                if decrement_remaining(&mut remaining.borrow_mut(), &id) {
                    on_settled(id);
                }
            });
        }

        let _ = target_stack.try_update(|stack| stack.push(command));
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
        match self.try_apply_if_unblocked(false, rows, provider, |_| true, on_committed, |_| {}) {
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
        match self.try_apply_if_unblocked(true, rows, provider, |_| true, on_committed, |_| {}) {
            UndoApplyOutcome::Applied(label) => Some(label),
            UndoApplyOutcome::Empty | UndoApplyOutcome::Blocked => None,
        }
    }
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

/// Replaces matching rows by id, appending any rows that are missing.
fn apply_rows<T: AdminResource>(rows: &WriteSignal<Vec<T>>, replacement: &[T]) {
    if replacement.is_empty() {
        return;
    }

    rows.update(|current| {
        for candidate in replacement {
            let id = candidate.record_id();
            match current.iter().position(|row| row.record_id() == id) {
                Some(position) => current[position] = candidate.clone(),
                None => current.push(candidate.clone()),
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::{count_ids, decrement_remaining};
    use admin_core::RecordId;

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
    }
}
