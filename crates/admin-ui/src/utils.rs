//! Small helpers shared by every component.

use leptos::prelude::*;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::JsCast;

/// Joins class fragments, skipping empties.
pub fn cx(parts: &[&str]) -> String {
    parts
        .iter()
        .map(|part| part.trim())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Shorthand for `Signal::derive`, used across component call sites.
pub fn sig<T>(f: impl Fn() -> T + Send + Sync + 'static) -> Signal<T>
where
    T: Send + Sync + 'static,
{
    Signal::derive(f)
}

/// A constant reactive boolean.
pub fn always(value: bool) -> Signal<bool> {
    Signal::derive(move || value)
}

/// Shared focus-ring styles.
pub const FOCUS_RING: &str =
    "focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-zinc-950 dark:focus-visible:ring-zinc-300";

/// A window `keydown` listener that detaches itself on drop.
pub struct WindowKeyListener {
    window: web_sys::Window,
    closure: Closure<dyn FnMut(web_sys::Event)>,
}

impl WindowKeyListener {
    /// Registers a keydown handler. No-op on non-WASM targets.
    pub fn new(mut handler: impl FnMut(web_sys::KeyboardEvent) + 'static) -> Option<Self> {
        let window = web_sys::window()?;

        let closure = Closure::<dyn FnMut(web_sys::Event)>::new(move |event: web_sys::Event| {
            if let Ok(keyboard_event) = event.dyn_into::<web_sys::KeyboardEvent>() {
                handler(keyboard_event);
            }
        });

        window
            .add_event_listener_with_callback("keydown", closure.as_ref().unchecked_ref())
            .ok()?;

        Some(Self { window, closure })
    }
}

impl Drop for WindowKeyListener {
    fn drop(&mut self) {
        let _ = self
            .window
            .remove_event_listener_with_callback("keydown", self.closure.as_ref().unchecked_ref());
    }
}

/// Convenience: is this event the platform's command/ctrl key?
pub fn is_command_key(event: &web_sys::KeyboardEvent) -> bool {
    event.meta_key() || event.ctrl_key()
}

/// Formats a timestamp for the audit drawer.
pub fn relative_time_label() -> String {
    admin_core::auth::timestamp_now()
}
