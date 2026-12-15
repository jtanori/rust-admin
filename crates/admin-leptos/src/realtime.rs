//! Live SSE delta subscription.

use admin_core::AdminResource;
use futures::StreamExt;
use gloo_net::eventsource::futures::EventSource;
use leptos::prelude::*;
use serde_json::Value;

/// Patches local rows from the `/api/events/live-stream` SSE feed.
///
/// Events are internally tagged: `{ "type": "Updated", "payload": {…} }`.
pub fn use_realtime_sync<T>(base_url: String, rows: WriteSignal<Vec<T>>)
where
    T: AdminResource + serde::de::DeserializeOwned,
{
    let resource = T::RESOURCE_NAME;
    let url = format!("{}/events/live-stream", base_url.trim_end_matches('/'));

    leptos::task::spawn_local(async move {
        let Ok(mut source) = EventSource::new(&url) else {
            return;
        };
        let Ok(mut stream) = source.subscribe("delta") else {
            return;
        };

        while let Some(Ok((_event, message))) = stream.next().await {
            let Some(raw) = message.data().as_string() else {
                continue;
            };
            let Ok(value) = serde_json::from_str::<Value>(&raw) else {
                continue;
            };

            if value.get("resource").and_then(Value::as_str) != Some(resource) {
                continue;
            }

            match value.get("type").and_then(Value::as_str) {
                Some("Updated") | Some("Created") => {
                    let Some(payload) = value.get("payload").cloned() else {
                        continue;
                    };
                    if let Ok(updated) = serde_json::from_value::<T>(payload) {
                        let id = updated.record_id();
                        rows.update(|items| {
                            match items.iter().position(|item| item.record_id() == id) {
                                Some(position) => items[position] = updated,
                                None => items.insert(0, updated),
                            }
                        });
                    }
                }
                Some("Deleted") => {
                    if let Some(id) = value.get("id").and_then(Value::as_str) {
                        rows.update(|items| {
                            items.retain(|item| item.record_id().to_string() != id)
                        });
                    }
                }
                _ => {}
            }
        }
    });
}

/// A single long-lived SSE subscription shared by the whole app.
///
/// Resource pages react to `seq` changes and patch their own rows from
/// `latest`, so no per-page connection is ever opened.
#[derive(Clone, Copy)]
pub struct LiveFeed {
    pub latest: RwSignal<Option<admin_core::EntityDelta>>,
    pub seq: RwSignal<u64>,
    pub connected: RwSignal<bool>,
}

impl Default for LiveFeed {
    fn default() -> Self {
        Self::new()
    }
}

impl LiveFeed {
    pub fn new() -> Self {
        Self {
            latest: RwSignal::new(None),
            seq: RwSignal::new(0),
            connected: RwSignal::new(false),
        }
    }

    /// Opens the stream. Safe to call once from the application root.
    pub fn connect(&self, base_url: String) {
        let url = format!("{}/events/live-stream", base_url.trim_end_matches('/'));
        let latest = self.latest;
        let seq = self.seq;
        let connected = self.connected;

        leptos::task::spawn_local(async move {
            let Ok(mut source) = EventSource::new(&url) else {
                return;
            };
            let Ok(mut stream) = source.subscribe("delta") else {
                return;
            };

            connected.set(true);

            while let Some(Ok((_event, message))) = stream.next().await {
                let Some(raw) = message.data().as_string() else {
                    continue;
                };
                if let Ok(delta) = serde_json::from_str::<admin_core::EntityDelta>(&raw) {
                    latest.set(Some(delta));
                    seq.update(|tick| *tick += 1);
                }
            }

            connected.set(false);
        });
    }
}
