//! Shared real-time wire contract for the SSE delta stream.

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DeltaKind {
    Created,
    Updated,
    Deleted,
}

/// A row-level change broadcast by `admin-axum` and consumed by the WASM client.
///
/// The JSON shape is flat so the browser only needs one `serde_json::from_str`:
///
/// ```json
/// { "resource": "customers", "type": "Updated", "id": "42", "payload": { … } }
/// ```
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EntityDelta {
    pub resource: String,
    #[serde(rename = "type")]
    pub kind: DeltaKind,
    pub id: Option<String>,
    pub payload: Option<Value>,
}

impl EntityDelta {
    pub fn updated(resource: impl Into<String>, id: impl Into<String>, payload: Value) -> Self {
        Self {
            resource: resource.into(),
            kind: DeltaKind::Updated,
            id: Some(id.into()),
            payload: Some(payload),
        }
    }

    pub fn deleted(resource: impl Into<String>, id: impl Into<String>) -> Self {
        Self {
            resource: resource.into(),
            kind: DeltaKind::Deleted,
            id: Some(id.into()),
            payload: None,
        }
    }

    pub fn created(resource: impl Into<String>, id: impl Into<String>, payload: Value) -> Self {
        Self {
            resource: resource.into(),
            kind: DeltaKind::Created,
            id: Some(id.into()),
            payload: Some(payload),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_shape_is_flat() {
        let delta = EntityDelta::updated("customers", "42", serde_json::json!({ "id": 42 }));
        let json = serde_json::to_value(&delta).unwrap();

        assert_eq!(json["resource"], "customers");
        assert_eq!(json["type"], "Updated");
        assert_eq!(json["id"], "42");
        assert_eq!(json["payload"]["id"], 42);
    }

    #[test]
    fn round_trips_through_json() {
        let delta = EntityDelta::deleted("orders", "7");
        let raw = serde_json::to_string(&delta).unwrap();
        let parsed: EntityDelta = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed.kind, DeltaKind::Deleted);
        assert_eq!(parsed.id.as_deref(), Some("7"));
    }
}
