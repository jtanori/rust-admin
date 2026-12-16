//! Time-travel undo/redo with inverse compensating mutations.
//!
//! Unlike React-Admin's timer-based "undo window", Rust-Admin commits
//! immediately and keeps reversible snapshots, so `⌘Z` works minutes later.

use admin_core::{AdminResource, DataProviderExt, RecordId, SharedProvider};
use leptos::prelude::*;
use serde::{de::DeserializeOwned, Serialize};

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
        let command = self.undo_stack.try_update(Vec::pop).flatten()?;
        let label = command.label.clone();

        apply_rows(&rows, &command.before_rows);

        for before in &command.before_rows {
            let provider = provider.clone();
            let record = before.clone();
            let id = record.record_id();
            let on_committed = on_committed.clone();
            leptos::task::spawn_local(async move {
                if provider
                    .update::<T>(T::RESOURCE_NAME, &id, &record)
                    .await
                    .is_ok()
                {
                    on_committed();
                }
            });
        }

        self.redo_stack.update(|stack| stack.push(command));
        Some(label)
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
        let command = self.redo_stack.try_update(Vec::pop).flatten()?;
        let label = command.label.clone();

        apply_rows(&rows, &command.after_rows);

        for after in &command.after_rows {
            let provider = provider.clone();
            let record = after.clone();
            let id = record.record_id();
            let on_committed = on_committed.clone();
            leptos::task::spawn_local(async move {
                if provider
                    .update::<T>(T::RESOURCE_NAME, &id, &record)
                    .await
                    .is_ok()
                {
                    on_committed();
                }
            });
        }

        self.undo_stack.update(|stack| stack.push(command));
        Some(label)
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
