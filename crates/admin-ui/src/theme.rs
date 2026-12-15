//! Light / dark theme switching on the root `<html>` element.

pub const DARK_CLASS: &str = "dark";

/// Toggles the `dark` class on `<html>` and returns the new state.
pub fn toggle_dark_mode() -> bool {
    let Some(window) = web_sys::window() else {
        return false;
    };
    let Some(document) = window.document() else {
        return false;
    };
    let Some(root) = document.document_element() else {
        return false;
    };

    let class_list = root.class_list();
    let _ = class_list.toggle(DARK_CLASS);
    class_list.contains(DARK_CLASS)
}

/// Forces a theme.
pub fn set_dark_mode(enabled: bool) {
    let Some(window) = web_sys::window() else {
        return;
    };
    let Some(document) = window.document() else {
        return;
    };
    let Some(root) = document.document_element() else {
        return;
    };

    let class_list = root.class_list();
    let _ = if enabled {
        class_list.add(&js_sys::Array::of1(&wasm_bindgen::JsValue::from_str(
            DARK_CLASS,
        )))
    } else {
        class_list.remove(&js_sys::Array::of1(&wasm_bindgen::JsValue::from_str(
            DARK_CLASS,
        )))
    };
}

pub fn is_dark_mode() -> bool {
    web_sys::window()
        .and_then(|window| window.document())
        .and_then(|document| document.document_element())
        .map(|root| root.class_list().contains(DARK_CLASS))
        .unwrap_or(false)
}
