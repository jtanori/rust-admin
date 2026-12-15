//! O(1) bulk selection across arbitrarily large datasets.

use admin_core::RecordId;
use leptos::prelude::*;
use std::collections::HashSet;

#[derive(Clone, Copy)]
pub struct SelectionController {
    pub selected: ReadSignal<HashSet<RecordId>>,
    set_selected: WriteSignal<HashSet<RecordId>>,
}

impl Default for SelectionController {
    fn default() -> Self {
        Self::new()
    }
}

impl SelectionController {
    pub fn new() -> Self {
        let (selected, set_selected) = signal(HashSet::<RecordId>::new());
        Self {
            selected,
            set_selected,
        }
    }

    pub fn is_selected(&self, id: &RecordId) -> bool {
        self.selected.with(|set| set.contains(id))
    }

    pub fn toggle(&self, id: RecordId) {
        self.set_selected.update(|set| {
            if !set.remove(&id) {
                set.insert(id);
            }
        });
    }

    pub fn select_all(&self, ids: Vec<RecordId>) {
        self.set_selected.set(ids.into_iter().collect());
    }

    pub fn clear(&self) {
        self.set_selected.update(|set| set.clear());
    }

    pub fn count(&self) -> usize {
        self.selected.with(HashSet::len)
    }

    pub fn snapshot(&self) -> HashSet<RecordId> {
        self.selected.get_untracked()
    }

    pub fn restore(&self, snapshot: HashSet<RecordId>) {
        self.set_selected.set(snapshot);
    }

    pub fn ids(&self) -> Vec<RecordId> {
        self.selected.with(|set| set.iter().cloned().collect())
    }
}

/// Reactive "is this row checked?" signal for a single row.
pub fn row_selected(selection: SelectionController, id: RecordId) -> Signal<bool> {
    Signal::derive(move || selection.is_selected(&id))
}

/// Reactive "are all visible rows checked?" signal for the header checkbox.
pub fn all_selected<T: admin_core::AdminResource>(
    data: Signal<Vec<T>>,
    selection: SelectionController,
) -> Signal<bool> {
    Signal::derive(move || {
        let total = data.with(Vec::len);
        total > 0 && selection.count() == total
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggling_is_idempotent_per_record() {
        let owner = Owner::new();
        owner.set();

        let controller = SelectionController::new();
        controller.toggle(RecordId::Number(1));
        assert!(controller.is_selected(&RecordId::Number(1)));
        assert_eq!(controller.count(), 1);

        controller.toggle(RecordId::Number(1));
        assert!(!controller.is_selected(&RecordId::Number(1)));
        assert_eq!(controller.count(), 0);
    }

    #[test]
    fn select_all_replaces_the_selection() {
        let owner = Owner::new();
        owner.set();

        let controller = SelectionController::new();
        controller.toggle(RecordId::Number(99));
        controller.select_all(vec![RecordId::Number(1), RecordId::Number(2)]);
        assert_eq!(controller.count(), 2);
        assert!(!controller.is_selected(&RecordId::Number(99)));
    }
}
