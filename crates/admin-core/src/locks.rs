//! Collaborative record locks (presence).

use crate::types::RecordId;
use serde::{Deserialize, Serialize};

/// A lease held by one editor over one record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordLock {
    pub resource: String,
    pub record_id: RecordId,
    pub holder_id: String,
    pub holder_name: String,
    pub holder_role: String,
    pub acquired_at_ms: u64,
}

impl RecordLock {
    pub fn new(
        resource: impl Into<String>,
        record_id: RecordId,
        holder_id: impl Into<String>,
        holder_name: impl Into<String>,
        holder_role: impl Into<String>,
        acquired_at_ms: u64,
    ) -> Self {
        Self {
            resource: resource.into(),
            record_id,
            holder_id: holder_id.into(),
            holder_name: holder_name.into(),
            holder_role: holder_role.into(),
            acquired_at_ms,
        }
    }

    /// Stable map key: `resource:id`.
    pub fn key(&self) -> String {
        format!("{}:{}", self.resource, self.record_id)
    }
}

/// In-memory lock registry keyed by `resource:id`.
pub type LockMap = std::collections::HashMap<String, RecordLock>;

pub fn lock_key(resource: &str, id: &RecordId) -> String {
    format!("{resource}:{id}")
}
