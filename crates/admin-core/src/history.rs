//! Git-style field diffing and point-in-time revision snapshots.

use crate::resource::AdminResource;
use crate::types::RecordId;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldDiff {
    pub field_key: String,
    pub field_label: String,
    pub old_value: String,
    pub new_value: String,
}

/// A complete, revertible revision of one record.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RecordRevision<T> {
    pub revision_id: u64,
    pub record_id: RecordId,
    pub timestamp: String,
    pub author_name: String,
    pub author_role: String,
    pub message: String,
    pub diffs: Vec<FieldDiff>,
    /// Full point-in-time snapshot, enabling deterministic 0ms revert.
    pub snapshot_after: T,
}

impl<T: Clone> RecordRevision<T> {
    pub fn new(
        revision_id: u64,
        record_id: RecordId,
        author_name: impl Into<String>,
        author_role: impl Into<String>,
        message: impl Into<String>,
        diffs: Vec<FieldDiff>,
        snapshot_after: T,
    ) -> Self {
        Self {
            revision_id,
            record_id,
            timestamp: crate::auth::timestamp_now(),
            author_name: author_name.into(),
            author_role: author_role.into(),
            message: message.into(),
            diffs,
            snapshot_after,
        }
    }
}

/// Computes exact field-by-field diffs between two versions of any resource.
///
/// Uses only compile-time column reflection, so no per-struct macro code is
/// required for history support.
pub fn compute_record_diff<T: AdminResource>(before: &T, after: &T) -> Vec<FieldDiff> {
    let mut diffs = Vec::new();
    for col in T::columns() {
        let old_value = before.field_value(col.key);
        let new_value = after.field_value(col.key);
        if old_value != new_value {
            diffs.push(FieldDiff {
                field_key: col.key.to_string(),
                field_label: col.label.to_string(),
                old_value,
                new_value,
            });
        }
    }
    diffs
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resource::ColumnDef;

    #[derive(Clone, Debug, PartialEq)]
    struct Item {
        id: u64,
        name: String,
        status: String,
    }

    impl AdminResource for Item {
        const RESOURCE_NAME: &'static str = "items";
        const RESOURCE_LABEL: &'static str = "Items";
        const RESOURCE_ICON: &'static str = "▤";

        fn record_id(&self) -> RecordId {
            RecordId::Number(self.id)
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
                    key: "status",
                    label: "Status",
                    sortable: true,
                    searchable: false,
                    is_badge: true,
                    readonly: false,
                },
            ]
        }

        fn field_value(&self, key: &str) -> String {
            match key {
                "id" => self.id.to_string(),
                "name" => self.name.clone(),
                "status" => self.status.clone(),
                _ => String::new(),
            }
        }
    }

    #[test]
    fn diffs_only_changed_fields() {
        let before = Item {
            id: 1,
            name: "Old".into(),
            status: "Active".into(),
        };
        let after = Item {
            id: 1,
            name: "New".into(),
            status: "Active".into(),
        };

        let diffs = compute_record_diff(&before, &after);
        assert_eq!(diffs.len(), 1);
        assert_eq!(diffs[0].field_key, "name");
        assert_eq!(diffs[0].old_value, "Old");
        assert_eq!(diffs[0].new_value, "New");
    }
}
