//! Pure inline-edit contracts, keyboard traversal and reducer state shared by
//! the virtual grid. Everything here is DOM-free so the editing lifecycle can
//! be tested without a browser.

use admin_core::{
    AdminResource, ColumnDef, EnterprisePolicy, FieldPermission, FieldType, RecordId, Role,
};
use leptos::prelude::Callback;
use std::collections::{HashMap, HashSet};

use crate::data_grid::ActiveCell;

/// Identifies one editable grid cell.
pub type CellKey = (RecordId, &'static str);

/// Save request emitted by the grid for one validated commit.
#[derive(Clone)]
pub struct CellSaveRequest {
    pub record_id: RecordId,
    pub column: &'static str,
    pub value: String,
    pub previous_value: String,
    /// Must be invoked exactly once by the host with the provider outcome.
    pub complete: Callback<Result<(), String>>,
}

/// Lifecycle marker for an open inline session. The grid closes the editor
/// optimistically when a save starts, so pending work lives in
/// [`InlineEditingModel::pending_for`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditStatus {
    Editing,
    Saving { token: u64 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CellEditErrorKind {
    Validation,
    Save,
    Stale,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CellEditError {
    pub message: String,
    pub kind: CellEditErrorKind,
}

/// One open editor session. `base_value` is the row snapshot captured when the
/// session started (or last rebased by a stale retry); `draft` is user input.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InlineEditSession {
    pub cell: ActiveCell,
    pub draft: String,
    pub base_value: String,
    pub field_type: FieldType,
    pub error: Option<CellEditError>,
    pub status: EditStatus,
    /// Monotonic session id used to ignore stale blur/key events.
    pub generation: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingCellSave {
    pub token: u64,
    pub draft: String,
    pub base_value: String,
}

/// A failed save that outlives the closed editor, retaining the draft for
/// retry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CellError {
    pub message: String,
    pub draft: String,
    pub kind: CellEditErrorKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CellSaveAttempt {
    pub cell: ActiveCell,
    pub draft: String,
    pub previous_value: String,
    pub token: u64,
    pub generation: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CompletionOutcome {
    Ignored,
    Completed {
        cell: ActiveCell,
        draft: String,
        token: u64,
    },
    Failed {
        cell: ActiveCell,
        message: String,
        draft: String,
        token: u64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommitClassification {
    Valid,
    Unchanged,
    Stale,
}

/// Classifies a commit against the current row snapshot.
///
/// A save only proceeds when the row still exists, its field value still
/// matches the session's base snapshot, and the draft has not been superseded.
/// An unchanged draft closes without a provider call; a vanished/changed row
/// or stale draft surfaces a retryable `Stale` error instead.
pub fn classify_commit(
    has_draft_changed: bool,
    row_exists: bool,
    current_value: &str,
    base_value: &str,
    draft_unchanged_since_dispatch: bool,
) -> CommitClassification {
    if !row_exists || current_value != base_value || !draft_unchanged_since_dispatch {
        CommitClassification::Stale
    } else if !has_draft_changed {
        CommitClassification::Unchanged
    } else {
        CommitClassification::Valid
    }
}

/// Whether a field type can be edited inline in the grid. Structured lists and
/// unknown types stay readonly inline (they remain available in the edit sheet).
pub fn is_inline_editable(field_type: FieldType) -> bool {
    matches!(
        field_type,
        FieldType::Text
            | FieldType::Email
            | FieldType::Number
            | FieldType::Boolean
            | FieldType::NullableBoolean
            | FieldType::Date
            | FieldType::Select
            | FieldType::Reference
    )
}

/// Resolves field types from generated metadata, falling back to
/// `editable_select_fields()` and then [`FieldType::Text`] for hand-written
/// resources that do not override `field_types()`.
pub fn resolve_field_types<T: AdminResource>() -> HashMap<&'static str, FieldType> {
    let mut types: HashMap<&'static str, FieldType> = T::field_types()
        .into_iter()
        .map(|meta| (meta.key, meta.field_type))
        .collect();
    for select in T::editable_select_fields() {
        types.entry(select.key).or_insert(FieldType::Select);
    }
    for column in T::columns() {
        types.entry(column.key).or_insert(FieldType::Text);
    }
    types
}

/// Field type lookup with the same fallback chain for an already resolved map.
pub fn field_type_for(
    field_types: &HashMap<&'static str, FieldType>,
    key: &'static str,
) -> FieldType {
    field_types.get(key).copied().unwrap_or(FieldType::Text)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

fn column_editable<T: AdminResource>(
    column: &ColumnDef,
    hidden_columns: &HashSet<String>,
    field_types: &HashMap<&'static str, FieldType>,
    role: &Role,
) -> bool {
    !column.readonly
        && !hidden_columns.contains(column.key)
        && is_inline_editable(field_type_for(field_types, column.key))
        && <T as EnterprisePolicy<T>>::field_permission(role, column.key)
            == FieldPermission::ReadWrite
}

/// Finds the next editable target cell in `direction`.
///
/// Horizontal traversal (`Left`/`Right`) walks display order across the current
/// row and wraps to the adjacent row when crossing an edge; vertical traversal
/// (`Up`/`Down`) stays in the same column. Hidden columns, readonly columns,
/// non-inline field types, non-ReadWrite fields, rows failing
/// `can_mutate_row`, and all traversal when `can_edit` is false are skipped.
/// Traversal stops (returns `None`) at the top/bottom edges.
pub fn find_editable_cell<T: AdminResource>(
    data: &[T],
    ordered_columns: &[ColumnDef],
    hidden_columns: &HashSet<String>,
    role: &Role,
    current: &ActiveCell,
    direction: Direction,
    can_edit: bool,
) -> Option<ActiveCell> {
    if !can_edit {
        return None;
    }
    let field_types = resolve_field_types::<T>();
    let current_row_index = data
        .iter()
        .position(|row| row.record_id() == current.record_id)?;
    let row_editable =
        |index: usize| <T as EnterprisePolicy<T>>::can_mutate_row(role, &data[index]).is_ok();
    let column_is_editable =
        |column: &ColumnDef| column_editable::<T>(column, hidden_columns, &field_types, role);

    match direction {
        Direction::Up | Direction::Down => {
            let column = ordered_columns
                .iter()
                .find(|column| column.key == current.column)?;
            if !column_is_editable(column) {
                return None;
            }
            let mut index = current_row_index;
            loop {
                index = match direction {
                    Direction::Up => index.checked_sub(1)?,
                    Direction::Down => {
                        index += 1;
                        if index >= data.len() {
                            return None;
                        }
                        index
                    }
                    _ => unreachable!(),
                };
                if row_editable(index) {
                    return Some(ActiveCell {
                        record_id: data[index].record_id(),
                        column: current.column,
                    });
                }
            }
        }
        Direction::Left | Direction::Right => {
            let editable_columns: Vec<&ColumnDef> = ordered_columns
                .iter()
                .filter(|column| column_is_editable(column))
                .collect();
            if editable_columns.is_empty() {
                return None;
            }
            let current_position = ordered_columns
                .iter()
                .position(|column| column.key == current.column)?;

            if row_editable(current_row_index) {
                match direction {
                    Direction::Right => {
                        for column in ordered_columns.iter().skip(current_position + 1) {
                            if column_is_editable(column) {
                                return Some(ActiveCell {
                                    record_id: data[current_row_index].record_id(),
                                    column: column.key,
                                });
                            }
                        }
                    }
                    Direction::Left => {
                        for column in ordered_columns.iter().take(current_position).rev() {
                            if column_is_editable(column) {
                                return Some(ActiveCell {
                                    record_id: data[current_row_index].record_id(),
                                    column: column.key,
                                });
                            }
                        }
                    }
                    _ => {}
                }
            }

            let mut row_index = current_row_index;
            loop {
                row_index = match direction {
                    Direction::Right => {
                        row_index += 1;
                        if row_index >= data.len() {
                            return None;
                        }
                        row_index
                    }
                    Direction::Left => {
                        if row_index == 0 {
                            return None;
                        }
                        row_index - 1
                    }
                    _ => unreachable!(),
                };
                if !row_editable(row_index) {
                    continue;
                }
                let column = match direction {
                    Direction::Right => editable_columns.first()?,
                    Direction::Left => editable_columns.last()?,
                    _ => unreachable!(),
                };
                return Some(ActiveCell {
                    record_id: data[row_index].record_id(),
                    column: column.key,
                });
            }
        }
    }
}

/// Grid-owned editing reducer: one open session plus pending/error maps keyed
/// by cell. Tokens and generations make late completions and blur events
/// harmless.
#[derive(Clone, Debug, Default)]
pub struct InlineEditingModel {
    session: Option<InlineEditSession>,
    pending: HashMap<CellKey, PendingCellSave>,
    errors: HashMap<CellKey, CellError>,
    next_token: u64,
    session_generation: u64,
}

impl InlineEditingModel {
    pub fn session(&self) -> Option<&InlineEditSession> {
        self.session.as_ref()
    }

    pub fn pending_for(&self, cell: &CellKey) -> Option<&PendingCellSave> {
        self.pending.get(cell)
    }

    pub fn is_pending(&self, cell: &CellKey) -> bool {
        self.pending.contains_key(cell)
    }

    pub fn error_for(&self, cell: &CellKey) -> Option<&CellError> {
        self.errors.get(cell)
    }

    fn cell_key(cell: &ActiveCell) -> CellKey {
        (cell.record_id.clone(), cell.column)
    }

    /// Opens an editor prefilled with the row's current value.
    pub fn start_edit(
        &mut self,
        cell: ActiveCell,
        base_value: String,
        field_type: FieldType,
    ) -> u64 {
        let draft = base_value.clone();
        self.start_edit_with_draft(cell, base_value, draft, field_type)
    }

    /// Opens an editor with a preserved draft (save-error retry).
    pub fn start_edit_with_draft(
        &mut self,
        cell: ActiveCell,
        base_value: String,
        draft: String,
        field_type: FieldType,
    ) -> u64 {
        self.session_generation += 1;
        let generation = self.session_generation;
        self.errors.remove(&Self::cell_key(&cell));
        self.session = Some(InlineEditSession {
            cell,
            draft,
            base_value,
            field_type,
            error: None,
            status: EditStatus::Editing,
            generation,
        });
        generation
    }

    /// Updates the draft when the generation still owns the open session and
    /// clears any transient validation/stale error.
    pub fn set_draft(&mut self, generation: u64, draft: String) -> bool {
        let Some(session) = self.session.as_mut() else {
            return false;
        };
        if session.generation != generation {
            return false;
        }
        session.draft = draft;
        session.error = None;
        true
    }

    pub fn set_validation_error(&mut self, generation: u64, message: impl Into<String>) -> bool {
        self.set_session_error(generation, message, CellEditErrorKind::Validation)
    }

    pub fn set_stale_error(&mut self, generation: u64, message: impl Into<String>) -> bool {
        self.set_session_error(generation, message, CellEditErrorKind::Stale)
    }

    fn set_session_error(
        &mut self,
        generation: u64,
        message: impl Into<String>,
        kind: CellEditErrorKind,
    ) -> bool {
        let Some(session) = self.session.as_mut() else {
            return false;
        };
        if session.generation != generation {
            return false;
        }
        session.error = Some(CellEditError {
            message: message.into(),
            kind,
        });
        true
    }

    /// Re-snapshots the base value after a stale retry and clears the stale
    /// error.
    pub fn rebase_session(&mut self, generation: u64, base_value: String) -> bool {
        let Some(session) = self.session.as_mut() else {
            return false;
        };
        if session.generation != generation {
            return false;
        }
        session.base_value = base_value;
        session.error = None;
        true
    }

    /// Cancels the open session (Escape) without touching pending saves.
    pub fn cancel_edit(&mut self, generation: u64) -> bool {
        if self
            .session
            .as_ref()
            .is_some_and(|session| session.generation == generation)
        {
            self.session = None;
            true
        } else {
            false
        }
    }

    /// Accepts a validated commit: closes the editor optimistically, stores
    /// the pending token and returns the request payload. Calling it twice for
    /// the same session (blur after Enter) returns `None`.
    pub fn begin_save(&mut self, generation: u64) -> Option<CellSaveAttempt> {
        if self
            .session
            .as_ref()
            .is_none_or(|session| session.generation != generation)
        {
            return None;
        }
        let session = self.session.take()?;
        self.next_token += 1;
        let token = self.next_token;
        let key = Self::cell_key(&session.cell);
        self.errors.remove(&key);
        self.pending.insert(
            key,
            PendingCellSave {
                token,
                draft: session.draft.clone(),
                base_value: session.base_value.clone(),
            },
        );
        Some(CellSaveAttempt {
            cell: session.cell,
            draft: session.draft,
            previous_value: session.base_value,
            token,
            generation: session.generation,
        })
    }

    /// Applies one save completion. Duplicate completions and completions for
    /// superseded tokens are ignored; a save error is retained as a cell error
    /// without clobbering a newer open session.
    pub fn complete_save(
        &mut self,
        cell: &ActiveCell,
        token: u64,
        result: Result<(), String>,
    ) -> CompletionOutcome {
        let key = Self::cell_key(cell);
        let Some(pending) = self.pending.get(&key) else {
            return CompletionOutcome::Ignored;
        };
        if pending.token != token {
            return CompletionOutcome::Ignored;
        }
        let pending = self.pending.remove(&key).expect("checked pending entry");
        match result {
            Ok(()) => {
                self.errors.remove(&key);
                CompletionOutcome::Completed {
                    cell: cell.clone(),
                    draft: pending.draft,
                    token,
                }
            }
            Err(message) => {
                let draft = pending.draft;
                self.errors.insert(
                    key,
                    CellError {
                        message: message.clone(),
                        draft: draft.clone(),
                        kind: CellEditErrorKind::Save,
                    },
                );
                CompletionOutcome::Failed {
                    cell: cell.clone(),
                    message,
                    draft,
                    token,
                }
            }
        }
    }

    /// Removes a save-error popover.
    pub fn dismiss_error(&mut self, cell: &CellKey) -> Option<CellError> {
        self.errors.remove(cell)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use admin_core::{ColumnDef, FieldType, RecordId, Role};
    use std::collections::HashSet;

    fn cell(id: u64, column: &'static str) -> ActiveCell {
        ActiveCell {
            record_id: RecordId::Number(id),
            column,
        }
    }

    #[derive(Clone)]
    struct Row {
        id: u64,
        name: String,
        email: String,
        status: String,
        secret: String,
        tags: String,
    }

    impl AdminResource for Row {
        const RESOURCE_NAME: &'static str = "rows";
        const RESOURCE_LABEL: &'static str = "Rows";
        const RESOURCE_ICON: &'static str = "R";

        fn record_id(&self) -> RecordId {
            RecordId::Number(self.id)
        }

        fn field_value(&self, key: &str) -> String {
            match key {
                "id" => self.id.to_string(),
                "name" => self.name.clone(),
                "email" => self.email.clone(),
                "status" => self.status.clone(),
                "secret" => self.secret.clone(),
                "tags" => self.tags.clone(),
                _ => String::new(),
            }
        }

        fn set_field_value(&mut self, key: &str, value: &str) -> bool {
            match key {
                "name" => {
                    self.name = value.to_string();
                    true
                }
                "status" => {
                    self.status = value.to_string();
                    true
                }
                _ => false,
            }
        }

        fn columns() -> Vec<ColumnDef> {
            vec![
                ColumnDef {
                    key: "id",
                    label: "ID",
                    sortable: true,
                    searchable: false,
                    is_badge: false,
                    readonly: true,
                },
                ColumnDef {
                    key: "name",
                    label: "Name",
                    sortable: true,
                    searchable: true,
                    is_badge: false,
                    readonly: false,
                },
                ColumnDef {
                    key: "email",
                    label: "Email",
                    sortable: false,
                    searchable: true,
                    is_badge: false,
                    readonly: false,
                },
                ColumnDef {
                    key: "status",
                    label: "Status",
                    sortable: false,
                    searchable: false,
                    is_badge: true,
                    readonly: false,
                },
                ColumnDef {
                    key: "secret",
                    label: "Secret",
                    sortable: false,
                    searchable: false,
                    is_badge: false,
                    readonly: false,
                },
                ColumnDef {
                    key: "tags",
                    label: "Tags",
                    sortable: false,
                    searchable: false,
                    is_badge: false,
                    readonly: false,
                },
            ]
        }

        fn field_types() -> Vec<admin_core::FieldTypeMeta> {
            vec![
                admin_core::FieldTypeMeta {
                    key: "id",
                    field_type: FieldType::Number,
                },
                admin_core::FieldTypeMeta {
                    key: "name",
                    field_type: FieldType::Text,
                },
                admin_core::FieldTypeMeta {
                    key: "email",
                    field_type: FieldType::Email,
                },
                admin_core::FieldTypeMeta {
                    key: "status",
                    field_type: FieldType::Select,
                },
                admin_core::FieldTypeMeta {
                    key: "secret",
                    field_type: FieldType::Text,
                },
                admin_core::FieldTypeMeta {
                    key: "tags",
                    field_type: FieldType::StringList,
                },
            ]
        }
    }

    fn rows() -> Vec<Row> {
        vec![
            Row {
                id: 1,
                name: "Ada".into(),
                email: "ada@acme.io".into(),
                status: "active".into(),
                secret: "x".into(),
                tags: "a".into(),
            },
            Row {
                id: 2,
                name: "Locked".into(),
                email: "locked@acme.io".into(),
                status: "locked".into(),
                secret: "y".into(),
                tags: "b".into(),
            },
            Row {
                id: 3,
                name: "Grace".into(),
                email: "grace@acme.io".into(),
                status: "active".into(),
                secret: "z".into(),
                tags: "c".into(),
            },
        ]
    }

    fn hidden(keys: &[&str]) -> HashSet<String> {
        keys.iter().map(|key| key.to_string()).collect()
    }

    #[test]
    fn classify_commit_handles_unchanged_stale_and_valid() {
        assert_eq!(
            classify_commit(false, true, "a", "a", true),
            CommitClassification::Unchanged
        );
        assert_eq!(
            classify_commit(true, true, "a", "a", true),
            CommitClassification::Valid
        );
        assert_eq!(
            classify_commit(true, false, "a", "a", true),
            CommitClassification::Stale
        );
        assert_eq!(
            classify_commit(true, true, "changed", "a", true),
            CommitClassification::Stale
        );
        assert_eq!(
            classify_commit(true, true, "a", "a", false),
            CommitClassification::Stale
        );
    }

    #[test]
    fn inline_editable_types_exclude_structured_lists_and_unknowns() {
        for editable in [
            FieldType::Text,
            FieldType::Email,
            FieldType::Number,
            FieldType::Boolean,
            FieldType::NullableBoolean,
            FieldType::Date,
            FieldType::Select,
            FieldType::Reference,
        ] {
            assert!(
                is_inline_editable(editable),
                "{editable:?} should be editable"
            );
        }
        assert!(!is_inline_editable(FieldType::StringList));
        assert!(!is_inline_editable(FieldType::Unsupported));
    }

    #[test]
    fn failed_save_rolls_back_the_visible_cell_and_retains_the_draft() {
        let mut model = InlineEditingModel::default();
        let target = cell(1, "name");
        let generation = model.start_edit(target.clone(), "Ada".into(), FieldType::Text);
        model.set_draft(generation, "Unsaved draft".into());
        let attempt = model.begin_save(generation).expect("save attempt");

        // The optimistic editor closes immediately, so the cell renders the
        // row's previous value while the request is pending.
        assert!(model.session().is_none());
        let key = (RecordId::Number(1), "name");
        assert!(model.is_pending(&key));

        let outcome = model.complete_save(&target, attempt.token, Err("server down".into()));
        assert!(matches!(outcome, CompletionOutcome::Failed { .. }));
        assert!(!model.is_pending(&key));
        let error = model.error_for(&key).expect("retryable error");
        assert_eq!(error.draft, "Unsaved draft");
        assert_eq!(error.message, "server down");
        assert!(model.session().is_none());
    }

    #[test]
    fn resolve_field_types_falls_back_to_select_and_text() {
        let types = resolve_field_types::<Row>();
        assert_eq!(types.get("email"), Some(&FieldType::Email));
        assert_eq!(types.get("status"), Some(&FieldType::Select));
        assert_eq!(types.get("tags"), Some(&FieldType::StringList));
        assert_eq!(field_type_for(&types, "missing"), FieldType::Text);
    }

    #[test]
    fn traversal_skips_readonly_hidden_permission_blocked_and_unsupported_cells() {
        let data = rows();
        let columns = Row::columns();
        let hidden = hidden(&["secret"]);
        let admin = Role::Admin;

        // Right from name skips nothing until email; tags (StringList) is skipped.
        assert_eq!(
            find_editable_cell(
                &data,
                &columns,
                &hidden,
                &admin,
                &cell(1, "name"),
                Direction::Right,
                true
            ),
            Some(cell(1, "email"))
        );
        assert_eq!(
            find_editable_cell(
                &data,
                &columns,
                &hidden,
                &admin,
                &cell(1, "status"),
                Direction::Right,
                true
            ),
            // tags is unsupported inline, so Right wraps to the next editable row.
            Some(cell(2, "name"))
        );
        // Hidden column skipped.
        assert_eq!(
            find_editable_cell(
                &data,
                &columns,
                &hidden,
                &admin,
                &cell(1, "email"),
                Direction::Right,
                true
            ),
            Some(cell(1, "status"))
        );
        // Left from first editable column wraps to previous row's last editable cell.
        assert_eq!(
            find_editable_cell(
                &data,
                &columns,
                &hidden,
                &admin,
                &cell(2, "name"),
                Direction::Left,
                true
            ),
            Some(cell(1, "status"))
        );
        // Edges stop.
        assert_eq!(
            find_editable_cell(
                &data,
                &columns,
                &hidden,
                &admin,
                &cell(1, "name"),
                Direction::Left,
                true
            ),
            None
        );
        assert_eq!(
            find_editable_cell(
                &data,
                &columns,
                &hidden,
                &admin,
                &cell(3, "status"),
                Direction::Right,
                true
            ),
            None
        );

        // Editor role: id is ReadOnly (also readonly column); locked row blocks
        // traversal vertically and wraps horizontally past it.
        let editor = Role::Editor;
        assert_eq!(
            find_editable_cell(
                &data,
                &columns,
                &hidden,
                &editor,
                &cell(1, "email"),
                Direction::Up,
                true
            ),
            None
        );
        assert_eq!(
            find_editable_cell(
                &data,
                &columns,
                &hidden,
                &editor,
                &cell(1, "name"),
                Direction::Down,
                true
            ),
            Some(cell(3, "name"))
        );
        assert_eq!(
            find_editable_cell(
                &data,
                &columns,
                &hidden,
                &editor,
                &cell(1, "status"),
                Direction::Right,
                true
            ),
            Some(cell(3, "name"))
        );

        // Viewer has no writable fields; disabled can_edit never traverses.
        assert_eq!(
            find_editable_cell(
                &data,
                &columns,
                &hidden,
                &Role::Viewer,
                &cell(1, "name"),
                Direction::Right,
                true
            ),
            None
        );
        assert_eq!(
            find_editable_cell(
                &data,
                &columns,
                &hidden,
                &admin,
                &cell(1, "name"),
                Direction::Right,
                false
            ),
            None
        );
    }

    #[test]
    fn session_lifecycle_validates_saves_and_completes() {
        let mut model = InlineEditingModel::default();
        let target = cell(1, "name");
        let generation = model.start_edit(target.clone(), "Ada".into(), FieldType::Text);
        assert_eq!(model.session().unwrap().draft, "Ada");
        assert!(model.set_draft(generation, "Ada L.".into()));
        assert!(model.set_validation_error(generation, "Name is invalid"));
        assert_eq!(
            model.session().unwrap().error,
            Some(CellEditError {
                message: "Name is invalid".into(),
                kind: CellEditErrorKind::Validation,
            })
        );
        // Editing clears the validation error.
        assert!(model.set_draft(generation, "Ada Lovelace".into()));
        assert!(model.session().unwrap().error.is_none());

        let attempt = model.begin_save(generation).expect("save attempt");
        assert_eq!(attempt.draft, "Ada Lovelace");
        assert_eq!(attempt.previous_value, "Ada");
        assert!(model.session().is_none());
        let key = (RecordId::Number(1), "name");
        assert!(model.is_pending(&key));
        assert_eq!(model.pending_for(&key).unwrap().token, attempt.token);

        // Blur after Enter: the session is consumed, so no second save.
        assert!(model.begin_save(generation).is_none());

        let outcome = model.complete_save(&target, attempt.token, Ok(()));
        assert!(matches!(outcome, CompletionOutcome::Completed { .. }));
        assert!(!model.is_pending(&key));
        assert!(model.error_for(&key).is_none());

        // Duplicate completion ignored.
        assert_eq!(
            model.complete_save(&target, attempt.token, Ok(())),
            CompletionOutcome::Ignored
        );
    }

    #[test]
    fn save_failure_retains_draft_and_ignores_stale_tokens() {
        let mut model = InlineEditingModel::default();
        let target = cell(1, "name");
        let generation = model.start_edit(target.clone(), "Ada".into(), FieldType::Text);
        model.set_draft(generation, "Broken".into());
        let first = model.begin_save(generation).unwrap();

        // Newer save on the same cell supersedes the token.
        let generation2 = model.start_edit(target.clone(), "Ada".into(), FieldType::Text);
        model.set_draft(generation2, "Newer".into());
        let second = model.begin_save(generation2).unwrap();
        assert_ne!(first.token, second.token);

        // Old completion is stale and must not remove the newer pending entry
        // or store its error.
        assert_eq!(
            model.complete_save(&target, first.token, Err("old failure".into())),
            CompletionOutcome::Ignored
        );
        let key = (RecordId::Number(1), "name");
        assert!(model.is_pending(&key));
        assert!(model.error_for(&key).is_none());

        let outcome = model.complete_save(&target, second.token, Err("server down".into()));
        assert!(matches!(outcome, CompletionOutcome::Failed { .. }));
        assert!(!model.is_pending(&key));
        let error = model.error_for(&key).expect("cell error retained");
        assert_eq!(error.message, "server down");
        assert_eq!(error.draft, "Newer");
        assert_eq!(error.kind, CellEditErrorKind::Save);

        // Retry opens with the preserved draft; starting an edit clears the error.
        let retry_generation = model.start_edit_with_draft(
            target.clone(),
            "Ada".into(),
            error.draft.clone(),
            FieldType::Text,
        );
        assert_eq!(model.session().unwrap().draft, "Newer");
        assert!(model.error_for(&key).is_none());
        assert!(model.cancel_edit(retry_generation));
        assert!(model.session().is_none());
    }

    #[test]
    fn late_completion_does_not_clobber_a_newer_open_session() {
        let mut model = InlineEditingModel::default();
        let target = cell(1, "name");
        let generation = model.start_edit(target.clone(), "Ada".into(), FieldType::Text);
        model.set_draft(generation, "Committed".into());
        let attempt = model.begin_save(generation).unwrap();

        let newer_generation = model.start_edit(target.clone(), "Ada".into(), FieldType::Text);
        model.set_draft(newer_generation, "Still editing".into());

        let outcome = model.complete_save(&target, attempt.token, Err("failed".into()));
        assert!(matches!(outcome, CompletionOutcome::Failed { .. }));
        let session = model.session().expect("newer session preserved");
        assert_eq!(session.generation, newer_generation);
        assert_eq!(session.draft, "Still editing");
        assert!(session.error.is_none());
    }

    #[test]
    fn cancel_and_stale_retry_behave_predictably() {
        let mut model = InlineEditingModel::default();
        let target = cell(2, "status");
        let generation = model.start_edit(target.clone(), "active".into(), FieldType::Select);
        assert!(!model.cancel_edit(generation + 1));
        assert!(model.set_draft(generation, "locked".into()));
        assert!(model.set_stale_error(generation, "This record changed externally"));
        assert_eq!(
            model.session().unwrap().error.as_ref().unwrap().kind,
            CellEditErrorKind::Stale
        );
        assert!(model.rebase_session(generation, "locked".into()));
        let session = model.session().unwrap();
        assert_eq!(session.base_value, "locked");
        assert!(session.error.is_none());
        assert!(model.cancel_edit(generation));
        assert!(model.session().is_none());
        assert!(!model.cancel_edit(generation));
    }
}
