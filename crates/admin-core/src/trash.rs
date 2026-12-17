//! Soft delete & recycle-bin helpers.
//!
//! Soft deletion is modelled as a hidden `deleted_at` text field on the
//! resource: empty means active, a timestamp means "in the bin". No macro or
//! trait change is required — `field_value("deleted_at")` is enough to tell.

use crate::resource::AdminResource;
use crate::types::RecordId;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrashFilter {
    #[default]
    ActiveOnly,
    DeletedOnly,
    All,
}

impl TrashFilter {
    pub const ALL: [TrashFilter; 3] = [
        TrashFilter::ActiveOnly,
        TrashFilter::DeletedOnly,
        TrashFilter::All,
    ];

    pub fn toggle_label(&self) -> &'static str {
        match self {
            Self::ActiveOnly => "Show recycle bin",
            Self::DeletedOnly | Self::All => "Show active records",
        }
    }

    pub fn key(&self) -> &'static str {
        match self {
            Self::ActiveOnly => "active",
            Self::DeletedOnly => "deleted",
            Self::All => "all",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        match key.trim().to_ascii_lowercase().as_str() {
            "active" | "activeonly" => Some(Self::ActiveOnly),
            "deleted" | "deletedonly" => Some(Self::DeletedOnly),
            "all" => Some(Self::All),
            _ => None,
        }
    }
}

/// Determines whether a record is soft-deleted from its reflected fields.
#[inline]
pub fn is_soft_deleted<T: AdminResource>(record: &T) -> bool {
    let raw = record.field_value("deleted_at");
    !raw.trim().is_empty() && raw != "null" && raw != "0"
}

/// Marks a record as deleted in place. Returns `false` if the resource has no
/// writable `deleted_at` field.
#[inline]
pub fn soft_delete_in_place<T: AdminResource>(record: &mut T, timestamp: &str) -> bool {
    record.set_field_value("deleted_at", timestamp)
}

/// Clears the deletion marker.
#[inline]
pub fn restore_in_place<T: AdminResource>(record: &mut T) -> bool {
    record.set_field_value("deleted_at", "")
}

/// Formats a Unix-epoch timestamp (milliseconds) as RFC-3339 / ISO-8601 UTC
/// (`YYYY-MM-DDTHH:MM:SSZ`) without pulling in `chrono`.
pub fn format_utc_timestamp_ms(epoch_ms: u64) -> String {
    let total_secs = epoch_ms / 1_000;
    let days = (total_secs / 86_400) as i64;
    let secs_of_day = total_secs % 86_400;
    let (year, month, day) = crate::calendar::civil_from_days(days);
    let hour = secs_of_day / 3_600;
    let minute = (secs_of_day % 3_600) / 60;
    let second = secs_of_day % 60;
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

/// Returns the current UTC timestamp formatted as `YYYY-MM-DDTHH:MM:SSZ`,
/// suitable for populating a soft-delete `deleted_at` field.
pub fn iso_timestamp_now() -> String {
    #[cfg(target_arch = "wasm32")]
    let ms = {
        let now = js_sys::Date::now();
        if now.is_finite() && now >= 0.0 {
            now as u64
        } else {
            0
        }
    };
    #[cfg(not(target_arch = "wasm32"))]
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis().min(u128::from(u64::MAX)) as u64)
        .unwrap_or(0);
    format_utc_timestamp_ms(ms)
}

/// Permanently removes a record from a local collection.
#[inline]
pub fn permanently_purge<T: AdminResource>(records: &mut Vec<T>, id: &RecordId) {
    records.retain(|record| &record.record_id() != id);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resource::ColumnDef;

    #[derive(Clone)]
    struct Doc {
        id: u64,
        title: String,
        deleted_at: String,
    }

    impl AdminResource for Doc {
        const RESOURCE_NAME: &'static str = "docs";
        const RESOURCE_LABEL: &'static str = "Docs";
        const RESOURCE_ICON: &'static str = "▤";

        fn record_id(&self) -> RecordId {
            RecordId::Number(self.id)
        }

        fn columns() -> Vec<ColumnDef> {
            vec![ColumnDef {
                key: "title",
                label: "Title",
                sortable: true,
                searchable: true,
                is_badge: false,
                readonly: false,
            }]
        }

        fn field_value(&self, key: &str) -> String {
            match key {
                "id" => self.id.to_string(),
                "title" => self.title.clone(),
                "deleted_at" => self.deleted_at.clone(),
                _ => String::new(),
            }
        }

        fn set_field_value(&mut self, key: &str, value: &str) -> bool {
            match key {
                "title" => {
                    self.title = value.to_string();
                    true
                }
                "deleted_at" => {
                    self.deleted_at = value.to_string();
                    true
                }
                _ => false,
            }
        }
    }

    fn doc() -> Doc {
        Doc {
            id: 1,
            title: "Spec".into(),
            deleted_at: String::new(),
        }
    }

    #[test]
    fn soft_delete_restore_round_trip() {
        let mut record = doc();
        assert!(!is_soft_deleted(&record));

        assert!(soft_delete_in_place(&mut record, "2026-01-02T03:04:05Z"));
        assert!(is_soft_deleted(&record));
        assert_eq!(record.field_value("deleted_at"), "2026-01-02T03:04:05Z");

        assert!(restore_in_place(&mut record));
        assert!(!is_soft_deleted(&record));
    }

    #[test]
    fn null_and_zero_are_not_deleted_markers() {
        let mut record = doc();
        record.deleted_at = "null".into();
        assert!(!is_soft_deleted(&record));
        record.deleted_at = "0".into();
        assert!(!is_soft_deleted(&record));
    }

    #[test]
    fn purge_removes_only_the_target() {
        let mut rows = vec![doc(), Doc { id: 2, ..doc() }];
        permanently_purge(&mut rows, &RecordId::Number(1));
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, 2);
    }

    #[test]
    fn trash_filter_keys_round_trip() {
        for filter in TrashFilter::ALL {
            assert_eq!(TrashFilter::from_key(filter.key()), Some(filter));
        }
        assert_eq!(TrashFilter::default(), TrashFilter::ActiveOnly);
    }

    #[test]
    fn format_utc_timestamp_handles_epoch_and_leap_dates() {
        assert_eq!(format_utc_timestamp_ms(0), "1970-01-01T00:00:00Z");
        // 2026-01-02T03:04:05Z = 20455 days * 86400 + 3*3600 + 4*60 + 5 = 1_767_323_045 s
        assert_eq!(
            format_utc_timestamp_ms(1_767_323_045_999),
            "2026-01-02T03:04:05Z"
        );
        // 2024-02-29T23:59:59Z = 1_709_251_199 s
        assert_eq!(
            format_utc_timestamp_ms(1_709_251_199_000),
            "2024-02-29T23:59:59Z"
        );
        assert!(iso_timestamp_now().ends_with('Z'));
    }
}
