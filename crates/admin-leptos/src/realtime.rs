//! Live SSE delta subscription.

use admin_core::AdminResource;
use futures::{channel::mpsc, StreamExt};
use leptos::prelude::*;
use serde_json::Value;
use wasm_bindgen::{closure::Closure, JsCast, JsValue};
use web_sys::{Event, EventSource, EventSourceInit, MessageEvent};

enum StreamEvent {
    Open,
    Connecting,
    Delta(String),
}

struct DeltaStream {
    source: EventSource,
    on_open: Closure<dyn FnMut(Event)>,
    on_delta: Closure<dyn FnMut(MessageEvent)>,
    on_error: Closure<dyn FnMut(Event)>,
    receiver: mpsc::UnboundedReceiver<StreamEvent>,
}

fn attach(source: &EventSource, kind: &str, handler: &JsValue) -> Option<()> {
    let result = source.add_event_listener_with_callback(kind, handler.unchecked_ref());
    result.ok()
}

fn detach(source: &EventSource, kind: &str, handler: &JsValue) {
    let _ = source.remove_event_listener_with_callback(kind, handler.unchecked_ref());
}

impl Drop for DeltaStream {
    fn drop(&mut self) {
        detach(&self.source, "open", self.on_open.as_ref());
        detach(&self.source, "delta", self.on_delta.as_ref());
        detach(&self.source, "error", self.on_error.as_ref());
        self.source.close();
    }
}

/// Opens `/api/events/live-stream` using `web_sys::EventSource` directly so
/// `withCredentials` can be enabled on `gloo-net 0.6` (which predates
/// `EventSourceBuilder::with_credentials`).
fn open_delta_stream(url: &str, with_credentials: bool) -> Option<DeltaStream> {
    let init = EventSourceInit::new();
    init.set_with_credentials(with_credentials);
    let source = EventSource::new_with_event_source_init_dict(url, &init).ok()?;
    let (sender, receiver) = mpsc::unbounded();

    let open_tx = sender.clone();
    let on_open = Closure::<dyn FnMut(Event)>::new(move |_: Event| {
        let _ = open_tx.unbounded_send(StreamEvent::Open);
    });

    let delta_tx = sender.clone();
    let on_delta = Closure::<dyn FnMut(MessageEvent)>::new(move |message: MessageEvent| {
        if let Some(raw) = message.data().as_string() {
            let _ = delta_tx.unbounded_send(StreamEvent::Delta(raw));
        }
    });

    let error_source = source.clone();
    let on_error = Closure::<dyn FnMut(Event)>::new(move |_: Event| {
        if error_source.ready_state() == EventSource::CLOSED {
            sender.close_channel();
        } else {
            let _ = sender.unbounded_send(StreamEvent::Connecting);
        }
    });

    let stream = DeltaStream {
        source,
        on_open,
        on_delta,
        on_error,
        receiver,
    };

    attach(&stream.source, "open", stream.on_open.as_ref())?;
    attach(&stream.source, "delta", stream.on_delta.as_ref())?;
    attach(&stream.source, "error", stream.on_error.as_ref())?;

    Some(stream)
}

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
        let Some(mut stream) = open_delta_stream(&url, true) else {
            return;
        };

        while let Some(event) = stream.receiver.next().await {
            let StreamEvent::Delta(raw) = event else {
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
            let Some(mut stream) = open_delta_stream(&url, true) else {
                return;
            };

            while let Some(event) = stream.receiver.next().await {
                match event {
                    StreamEvent::Open => connected.set(true),
                    StreamEvent::Connecting => connected.set(false),
                    StreamEvent::Delta(raw) => {
                        if let Ok(delta) = serde_json::from_str::<admin_core::EntityDelta>(&raw) {
                            latest.set(Some(delta));
                            seq.update(|tick| *tick += 1);
                        }
                    }
                }
            }

            connected.set(false);
        });
    }
}
