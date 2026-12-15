//! Light / dark theme switching and `--ra-*` token application on the root
//! `<html>` element.
//!
//! [`admin_core::theme::Theme`] is the single source of truth for the accent /
//! radius / font-scale values; this module writes them onto
//! `document.documentElement.style` so every component that reads the semantic
//! tokens (`var(--ra-accent)`, or the Tailwind colours mapped to them) follows
//! the configured theme.

use admin_core::theme::{Accent, Theme};
use admin_core::WorkspacePreferences;

pub const DARK_CLASS: &str = "dark";

fn document_root() -> Option<web_sys::HtmlElement> {
    use wasm_bindgen::JsCast;

    web_sys::window()?
        .document()?
        .document_element()?
        .dyn_into::<web_sys::HtmlElement>()
        .ok()
}

/// Toggles the `dark` class on `<html>` and returns the new state. The choice
/// is persisted into [`WorkspacePreferences`] so a reload keeps the theme.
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
    let enabled = class_list.contains(DARK_CLASS);

    let mut preferences = crate::preferences::load_preferences();
    preferences.dark_mode = enabled;
    let _ = crate::preferences::persist_preferences(&preferences);
    enabled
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

/// The [`Theme`] a workspace's stored preferences describe. Unknown accent ids
/// fall back to the default accent rather than breaking the page.
pub fn theme_for_preferences(preferences: &WorkspacePreferences) -> Theme {
    Theme {
        accent: Accent::from_id(&preferences.accent_color).unwrap_or_default(),
        ..Theme::default()
    }
}

/// Writes every `--ra-*` variable from `theme` onto the document root, so
/// accent, radius and font scale apply live. Returns `false` when there is no
/// DOM to write to (native tests) or a property could not be set.
pub fn apply_theme(theme: &Theme) -> bool {
    apply_variables(theme.variable_pairs())
}

/// Writes only the accent colour family (`--ra-accent`, `--ra-accent-hover`,
/// `--ra-accent-fg`), leaving radius and font scale to the stylesheet.
pub fn apply_accent(accent: Accent) -> bool {
    let (accent_color, hover, fg) = accent.palette();
    apply_variables(vec![
        ("--ra-accent", accent_color.to_string()),
        ("--ra-accent-hover", hover.to_string()),
        ("--ra-accent-fg", fg.to_string()),
    ])
}

/// Applies the persisted workspace preferences (dark mode + `--ra-*` tokens).
/// Call once at startup so a reload restores the theme the user chose.
pub fn apply_preferences(preferences: &WorkspacePreferences) {
    set_dark_mode(preferences.dark_mode);
    apply_theme(&theme_for_preferences(preferences));
}

fn apply_variables<I>(variables: I) -> bool
where
    I: IntoIterator<Item = (&'static str, String)>,
{
    let Some(root) = document_root() else {
        return false;
    };
    let style = root.style();
    let mut applied = true;
    for (name, value) in variables {
        if style.set_property(name, &value).is_err() {
            applied = false;
        }
    }
    applied
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preferences_map_to_a_theme_and_fall_back_on_unknown_accents() {
        let preferences = WorkspacePreferences {
            accent_color: "emerald".to_string(),
            ..WorkspacePreferences::default()
        };
        assert_eq!(theme_for_preferences(&preferences).accent, Accent::Emerald);

        let unknown = WorkspacePreferences {
            accent_color: "chartreuse".to_string(),
            ..WorkspacePreferences::default()
        };
        assert_eq!(theme_for_preferences(&unknown).accent, Accent::Indigo);
    }
}
