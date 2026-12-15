//! Global keyboard chords: `⌘K`, `⌘Z`, `⌘⇧Z`.

use admin_ui::{is_command_key, WindowKeyListener};
use leptos::prelude::*;
use std::sync::Arc;
use wasm_bindgen::JsCast;

pub type ShortcutHandler = Arc<dyn Fn() + Send + Sync>;
pub type UndoHandler = Arc<dyn Fn(bool) + Send + Sync>;

#[derive(Clone, Copy)]
pub struct ShortcutController {
    pub command_palette: RwSignal<bool>,
    pub undo_handler: RwSignal<Option<UndoHandler>>,
    pub search_focus_tick: RwSignal<u32>,
}

impl Default for ShortcutController {
    fn default() -> Self {
        Self::new()
    }
}

impl ShortcutController {
    pub fn new() -> Self {
        Self {
            command_palette: RwSignal::new(false),
            undo_handler: RwSignal::new(None),
            search_focus_tick: RwSignal::new(0),
        }
    }

    pub fn set_command_palette(&self, open: bool) {
        self.command_palette.set(open);
    }

    pub fn register_undo(&self, handler: impl Fn(bool) + Send + Sync + 'static) {
        self.undo_handler.set(Some(Arc::new(handler)));
    }

    pub fn trigger_undo(&self, redo: bool) {
        if let Some(handler) = self.undo_handler.get_untracked() {
            handler(redo);
        }
    }
}

fn focus_filter_input() {
    let Some(document) = web_sys::window().and_then(|window| window.document()) else {
        return;
    };
    let Some(element) = document.get_element_by_id("resource-filter") else {
        return;
    };
    if let Ok(input) = element.dyn_into::<web_sys::HtmlElement>() {
        let _ = input.focus();
    }
}

/// Installs the app-wide keydown listener. Call once, from the application root.
pub fn install_global_shortcuts(controller: ShortcutController) {
    let listener = WindowKeyListener::new(move |event: web_sys::KeyboardEvent| {
        let key = event.key();
        let command = is_command_key(&event);

        if command && key.eq_ignore_ascii_case("k") {
            event.prevent_default();
            controller.command_palette.update(|open| *open = !*open);
            return;
        }

        if command && key.eq_ignore_ascii_case("z") {
            event.prevent_default();
            controller.trigger_undo(event.shift_key());
            return;
        }

        if key == "/" {
            let target = event
                .target()
                .and_then(|target| target.dyn_into::<web_sys::HtmlElement>().ok());

            // Only hijack "/" when the user is not already typing in a field.
            let typing = target
                .as_ref()
                .map(|element| {
                    let tag = element.tag_name().to_lowercase();
                    tag == "input" || tag == "textarea" || tag == "select"
                })
                .unwrap_or(false);

            if !typing {
                event.prevent_default();
                controller.search_focus_tick.update(|tick| *tick += 1);
                focus_filter_input();
            }
        }
    });

    // Page-lifetime listener: `on_cleanup` requires `Send + Sync`, which the
    // `wasm_bindgen::Closure` inside cannot satisfy.
    std::mem::forget(listener);
}
