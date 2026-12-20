//! Resource metadata contracts produced by `#[derive(AdminResource)]`.

use crate::types::RecordId;

/// A single grid column / form field descriptor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColumnDef {
    pub key: &'static str,
    pub label: &'static str,
    pub sortable: bool,
    pub searchable: bool,
    /// Select-backed columns render as status badges in the data grid.
    pub is_badge: bool,
    /// Read-only columns are excluded from generated forms.
    pub readonly: bool,
}

/// Known JSON wire shapes, independent of display and reference hints.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldType {
    String,
    Integer,
    Number,
    Boolean,
    RecordId,
    Array(Box<FieldType>),
    Nullable(Box<FieldType>),
}

/// Static documentation for a field with a known wire shape.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct FieldSchema {
    pub key: &'static str,
    pub label: &'static str,
    pub kind: FieldType,
    pub required: bool,
    pub readonly: bool,
    pub format: Option<&'static str>,
    pub reference: Option<&'static str>,
    pub options: Vec<&'static str>,
}

/// Metadata for a `#[admin(select = "...")]` field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectFieldMeta {
    pub key: &'static str,
    pub label: &'static str,
    pub options: Vec<&'static str>,
}

impl SelectFieldMeta {
    pub fn default_value(&self) -> Option<&'static str> {
        self.options.first().copied()
    }
}

/// Metadata for a `#[admin(reference = "...")]` foreign-key field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReferenceFieldMeta {
    pub key: &'static str,
    pub label: &'static str,
    pub target_resource: &'static str,
    /// Optional explicit display field on the target record (for example
    /// `"name"`). When `None`, pickers inspect common label keys and fall back
    /// to the record ID.
    pub label_field: Option<&'static str>,
}

/// Navigation metadata used by the app shell and command palette.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResourceMeta {
    pub name: &'static str,
    pub label: &'static str,
    pub icon: &'static str,
}

impl ResourceMeta {
    pub const fn new(name: &'static str, label: &'static str, icon: &'static str) -> Self {
        Self { name, label, icon }
    }
}

/// The contract every admin-manageable struct implements.
///
/// `Send + Sync` is required so resources can be shared with the Axum router
/// and stored inside Leptos signals without extra wrappers.
pub trait AdminResource: Sized + Clone + Send + Sync + 'static {
    const RESOURCE_NAME: &'static str;
    const RESOURCE_LABEL: &'static str;
    const RESOURCE_ICON: &'static str;

    fn meta() -> ResourceMeta {
        ResourceMeta::new(
            Self::RESOURCE_NAME,
            Self::RESOURCE_LABEL,
            Self::RESOURCE_ICON,
        )
    }

    fn record_id(&self) -> RecordId;

    /// Field backing [`Self::record_id`]. Resources with a custom identity
    /// field override this so list sorting uses the same identity contract.
    fn id_field() -> &'static str {
        "id"
    }

    fn columns() -> Vec<ColumnDef>;

    /// Known wire fields for schema generation. Unknown or hidden fields are omitted.
    fn field_schemas() -> Vec<FieldSchema> {
        Vec::new()
    }

    /// Column the calendar view buckets on, if the resource has a date.
    ///
    /// `None` means the calendar tab is hidden for this resource rather than
    /// being shown with fabricated dates.
    fn calendar_field() -> Option<&'static str> {
        None
    }

    /// String projection used by the virtual grid, CSV export and revisions.
    fn field_value(&self, key: &str) -> String;

    /// In-place field mutation used by inline editing and bulk actions.
    /// Returns `false` when the key is unknown or the value fails to parse.
    fn set_field_value(&mut self, _key: &str, _value: &str) -> bool {
        false
    }

    /// Every `#[admin(select = "...")]` field, for kanban grouping and bulk menus.
    fn editable_select_fields() -> Vec<SelectFieldMeta> {
        Vec::new()
    }

    /// Every `#[admin(reference = "...")]` foreign-key field, for relational
    /// pickers and schema inspection.
    fn reference_fields() -> Vec<ReferenceFieldMeta> {
        Vec::new()
    }

    /// Optional parent pointer for hierarchical resources (`#[admin(parent)]`).
    fn parent_id(&self) -> Option<RecordId> {
        None
    }

    /// Field used to group Kanban columns. Defaults to the first select field.
    fn kanban_group_field() -> Option<&'static str> {
        Self::editable_select_fields()
            .first()
            .map(|field| field.key)
    }

    /// Optional numeric field summed in each Kanban column header.
    fn kanban_sum_field() -> Option<&'static str> {
        None
    }

    /// Column definitions that should appear in exports / grids (all of them).
    fn visible_columns() -> Vec<ColumnDef> {
        Self::columns()
    }

    /// Whether this resource models deletion as soft-delete via a hidden
    /// `deleted_at` field (for example via `#[admin(soft_delete)]`).
    ///
    /// When `false` (the default), deletes remove records permanently and the
    /// recycle bin UI is hidden.
    fn supports_soft_delete() -> bool {
        false
    }
}

/// Helper used by generic code that only needs a record's identity.
pub fn ids_of<T: AdminResource>(rows: &[T]) -> Vec<RecordId> {
    rows.iter().map(AdminResource::record_id).collect()
}
