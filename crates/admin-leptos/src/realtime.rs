//! Live SSE delta subscription.

use admin_core::AdminResource;
use futures::{channel::mpsc, StreamExt};
use leptos::prelude::*;
use serde_json::Value;
use std::sync::{Arc, Mutex, PoisonError};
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
    cancel: mpsc::UnboundedSender<StreamEvent>,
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
    let cancel = sender.clone();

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
        cancel,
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

#[derive(Default)]
struct FeedState {
    generation: u64,
    active: Option<mpsc::UnboundedSender<StreamEvent>>,
}

/// Coordinates exclusive ownership of the active [`LiveFeed`] stream across
/// reconnects and disconnects.
#[derive(Clone, Default)]
struct FeedControl {
    inner: Arc<Mutex<FeedState>>,
}

impl FeedControl {
    fn advance(&self) -> u64 {
        let (ticket, previous) = {
            let mut state = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
            state.generation = state.generation.wrapping_add(1);
            (state.generation, state.active.take())
        };
        if let Some(sender) = previous {
            sender.close_channel();
        }
        ticket
    }

    fn register(&self, ticket: u64, sender: mpsc::UnboundedSender<StreamEvent>) -> bool {
        let mut state = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if state.generation != ticket {
            return false;
        }
        state.active = Some(sender);
        true
    }

    fn is_current(&self, ticket: u64) -> bool {
        let state = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        state.generation == ticket
    }

    fn finish(&self, ticket: u64) -> bool {
        let mut state = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if state.generation != ticket {
            return false;
        }
        state.active = None;
        true
    }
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
    /// Counts `Lagged` frames — moments where the stream dropped deltas that
    /// are never replayed. Subscribers that cache data (query cache,
    /// reference sub-tables) must resync when this changes.
    pub lagged: RwSignal<u64>,
    control: StoredValue<FeedControl>,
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
            lagged: RwSignal::new(0),
            control: StoredValue::new(FeedControl::default()),
        }
    }

    /// Opens the stream, cancelling and closing any previously active stream
    /// first.
    ///
    /// In session mode, call this after sign-in (or again once login or
    /// bootstrap completes), because browsers do not retry `EventSource` after
    /// a `401` response.
    pub fn connect(&self, base_url: String) {
        let Some(control) = self.control.try_get_value() else {
            return;
        };
        let ticket = control.advance();
        let _ = self.connected.try_set(false);
        let _ = self.latest.try_set(None);

        let url = format!("{}/events/live-stream", base_url.trim_end_matches('/'));
        let latest = self.latest;
        let seq = self.seq;
        let connected = self.connected;
        let lagged = self.lagged;

        leptos::task::spawn_local(async move {
            if !control.is_current(ticket) {
                return;
            }
            let Some(mut stream) = open_delta_stream(&url, true) else {
                return;
            };
            if !control.register(ticket, stream.cancel.clone()) {
                return;
            }

            while let Some(event) = stream.receiver.next().await {
                if !control.is_current(ticket) {
                    break;
                }
                match event {
                    StreamEvent::Open => {
                        let _ = connected.try_set(true);
                    }
                    StreamEvent::Connecting => {
                        let _ = connected.try_set(false);
                    }
                    StreamEvent::Delta(raw) => {
                        if let Ok(delta) = serde_json::from_str::<admin_core::EntityDelta>(&raw) {
                            if latest.try_set(Some(delta)).is_none() {
                                seq.update(|tick| *tick += 1);
                            }
                        } else {
                            // `{"type":"Lagged","skipped":N}`: deltas were
                            // dropped and will never arrive — bump the lag
                            // counter so subscribers resync from scratch.
                            let is_lagged = serde_json::from_str::<serde_json::Value>(&raw)
                                .map(|value| {
                                    value.get("type").and_then(Value::as_str) == Some("Lagged")
                                })
                                .unwrap_or(false);
                            if is_lagged {
                                lagged.update(|count| *count += 1);
                            }
                        }
                    }
                }
            }

            if control.finish(ticket) {
                let _ = connected.try_set(false);
            }
        });
    }

    /// Cancels and closes the active stream, if any.
    pub fn disconnect(&self) {
        if let Some(control) = self.control.try_get_value() {
            control.advance();
        }
        let _ = self.connected.try_set(false);
        let _ = self.latest.try_set(None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn advance_closes_previous_stream_even_with_cloned_sender() {
        let control = FeedControl::default();
        let first = control.advance();
        let (sender, mut receiver) = mpsc::unbounded();
        let _closure_clone = sender.clone();
        assert!(control.register(first, sender));
        assert!(control.is_current(first));

        let second = control.advance();
        assert_ne!(first, second);
        assert!(!control.is_current(first));
        assert!(control.is_current(second));
        let next = futures::executor::block_on(receiver.next());
        assert!(next.is_none());
    }

    #[test]
    fn stale_ticket_cannot_register_or_finish_newer_stream() {
        let control = FeedControl::default();
        let first = control.advance();
        let second = control.advance();

        let (stale_tx, _stale_rx) = mpsc::unbounded();
        assert!(!control.register(first, stale_tx));

        let (active_tx, mut active_rx) = mpsc::unbounded();
        assert!(control.register(second, active_tx.clone()));
        assert!(!control.finish(first));
        assert!(!active_tx.is_closed());

        assert!(control.finish(second));
        assert!(!active_tx.is_closed());
        drop(active_tx);
        let next = futures::executor::block_on(active_rx.next());
        assert!(next.is_none());
    }
}
