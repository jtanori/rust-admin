//! Light / dark theme switching and `--ra-*` token application on the root
//! `<html>` element.
//!
//! [`admin_core::theme::Theme`] is the single source of truth for the accent,
//! radius, font-scale and surface-preset values; this module writes them onto
//! `document.documentElement.style` so every component that reads the semantic
//! tokens (`var(--ra-accent)`, or the Tailwind colours mapped to them) follows
//! the configured theme. Color mode resolves [`admin_core::theme::ThemeMode`]:
//! light and dark are applied directly, `system` follows
//! `prefers-color-scheme` live through a media-query listener.

use admin_core::theme::{Accent, Theme, ThemeMode};
use admin_core::WorkspacePreferences;

pub const DARK_CLASS: &str = "dark";

fn document_root() -> Option<web_sys::HtmlElement> {
    // `web_sys::window()` panics on non-wasm targets ("cannot access
    // imported statics"), so native tests get an explicit None instead of
    // a panic they cannot catch.
    #[cfg(not(target_arch = "wasm32"))]
    {
        None
    }
    #[cfg(target_arch = "wasm32")]
    {
        use wasm_bindgen::JsCast;

        web_sys::window()?
            .document()?
            .document_element()?
            .dyn_into::<web_sys::HtmlElement>()
            .ok()
    }
}

/// The OS preference behind `prefers-color-scheme: dark`; `false` without a
/// DOM (native tests).
fn system_prefers_dark() -> bool {
    #[cfg(not(target_arch = "wasm32"))]
    {
        false
    }
    #[cfg(target_arch = "wasm32")]
    {
        web_sys::window()
            .and_then(|window| {
                window
                    .match_media("(prefers-color-scheme: dark)")
                    .ok()
                    .flatten()
            })
            .map(|query| query.matches())
            .unwrap_or(false)
    }
}

/// Whether dark should be active for `mode`. `System` reads the live OS
/// preference, so this must be re-evaluated whenever the mode or the OS
/// setting changes — [`apply_preferences`] does both.
pub fn resolve_dark(mode: ThemeMode) -> bool {
    match mode {
        ThemeMode::Light => false,
        ThemeMode::Dark => true,
        ThemeMode::System => system_prefers_dark(),
    }
}

/// Sets or clears the `dark` class on `<html>` without touching preferences.
fn set_dark_class(enabled: bool) {
    let Some(root) = document_root() else {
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

/// Toggles the `dark` class on `<html>` and returns the new state. The choice
/// becomes an explicit light/dark mode (leaving `system`) and is persisted
/// into [`WorkspacePreferences`] so a reload keeps the theme.
pub fn toggle_dark_mode() -> bool {
    let Some(root) = document_root() else {
        return false;
    };

    let class_list = root.class_list();
    let _ = class_list.toggle(DARK_CLASS);
    let enabled = class_list.contains(DARK_CLASS);

    // Persisted edits build from `commit_base()` alone: overlaying the
    // applied record would republish this tab's older theme over a newer
    // one another tab just saved. The applied record stays display-only
    // (watcher, export, set_dark_mode).
    let base = crate::preferences::commit_base();
    let mut preferences = base.clone();
    preferences.dark_mode = enabled;
    preferences.theme_mode = if enabled { "dark" } else { "light" }.to_string();
    crate::preferences::mark_pending(&base, &preferences);
    // A session-only accent override rides along on the DOM: toggling the
    // mode must not repaint the stored accent over it. The save payload
    // keeps the fresh stored accent — the override is display-only and
    // never persisted from here (another tab's newer preset stays
    // authoritative).
    let mut theme = preferences.theme();
    if let Some(id) = crate::preferences::accent_override() {
        if let Some(accent) = Accent::from_id(&id) {
            theme.accent = accent;
        }
    }
    apply_theme(&theme, enabled);
    crate::preferences::note_applied(preferences.theme_mode().id(), &theme);
    let _ = crate::preferences::persist_preferences(&preferences);
    enabled
}

/// Forces a theme's dark state on the DOM and rewrites the surface tokens to
/// match. Preferences are left alone; callers that persist use
/// [`apply_preferences`].
pub fn set_dark_mode(enabled: bool) {
    set_dark_class(enabled);
    // Display-only: a non-reconciling read, so painting a mode can never
    // retire a pending grid edit.
    let preferences = crate::preferences::with_applied_theme(crate::preferences::observe_base());
    let theme = preferences.theme();
    apply_theme(&theme, enabled);
    crate::preferences::note_applied(if enabled { "dark" } else { "light" }, &theme);
}

pub fn is_dark_mode() -> bool {
    document_root()
        .map(|root| root.class_list().contains(DARK_CLASS))
        .unwrap_or(false)
}

/// The [`Theme`] a workspace's stored preferences describe — accent, radius,
/// font scale and surface preset, sanitised, with unknown ids falling back to
/// the defaults rather than breaking the page.
pub fn theme_for_preferences(preferences: &WorkspacePreferences) -> Theme {
    preferences.theme()
}

/// Writes every `--ra-*` variable from `theme` onto the document root for
/// the given dark state: accent, radius, font scale and the mode's surface
/// palette. Inline custom properties outrank the stylesheet's `.dark`
/// rule, so surfaces must be rewritten whenever the mode flips.
///
/// Crate-internal on purpose: the dark state is caller-supplied here, and
/// preference-driven integrations must not have to track it —
/// [`apply_preferences`] is the public API; it resolves the mode itself
/// and keeps the class, the palette and the applied record in step.
/// Returns `false` when there is no DOM to write to (native tests) or a
/// property could not be set.
pub(crate) fn apply_theme(theme: &Theme, dark: bool) -> bool {
    apply_variables(theme.variable_pairs(dark))
}

/// Writes only the accent colour family (`--ra-accent`, `--ra-accent-hover`,
/// `--ra-accent-fg`), leaving radius and font scale to the stylesheet.
pub fn apply_accent(accent: Accent) -> bool {
    let (accent_color, hover, fg) = accent.palette();
    let applied = apply_variables(vec![
        ("--ra-accent", accent_color.to_string()),
        ("--ra-accent-hover", hover.to_string()),
        ("--ra-accent-fg", fg.to_string()),
    ]);
    if applied {
        // Keep the applied record in step: a later mode change (or the
        // OS watcher) rewrites the palette from that record and must not
        // revert this override. Session-only — an explicit
        // `apply_preferences` still replaces it wholesale.
        let (mode, mut theme) = crate::preferences::applied_theme().unwrap_or_else(|| {
            let preferences = crate::preferences::current_preferences();
            (
                preferences.theme_mode().id().to_string(),
                preferences.theme(),
            )
        });
        theme.accent = accent;
        crate::preferences::note_applied(&mode, &theme);
        crate::preferences::note_accent_override(accent.id());
    }
    applied
}

/// Applies the persisted workspace preferences: resolves the color mode
/// (light / dark / system), sets the `dark` class accordingly and writes the
/// full `--ra-*` token set. Call once at startup so a reload restores the
/// theme the user chose; also safe to call on every change. Registers the
/// `prefers-color-scheme` listener once, so `system` mode follows the OS
/// live.
pub fn apply_preferences(preferences: &WorkspacePreferences) {
    paint(preferences);
    // An explicit apply replaces any session-only accent override: the
    // saved accent is authoritative from here.
    crate::preferences::clear_accent_override();
    ensure_system_theme_watch();
}

/// Paints `preferences` — class, tokens, applied record — with no other
/// side effects: no override clearing, no listener (re)registration.
/// [`apply_preferences`] is this plus the explicit-apply semantics; the
/// `prefers-color-scheme` watcher is paint-only so an OS flip keeps a
/// session accent override alive for the next toggle.
fn paint(preferences: &WorkspacePreferences) {
    let dark = resolve_dark(preferences.theme_mode());
    set_dark_class(dark);
    let theme = preferences.theme();
    apply_theme(&theme, dark);
    crate::preferences::note_applied(preferences.theme_mode().id(), &theme);
}

/// One process-wide `prefers-color-scheme` listener: when the OS flips and
/// the stored mode is `system`, the class and tokens are re-applied. The
/// closure is forgotten on purpose — it lives as long as the page.
fn ensure_system_theme_watch() {
    // Outside wasm there is no media query to watch; keeping the whole body
    // behind the cfg (rather than an early return) avoids dead code in native
    // test builds.
    #[cfg(target_arch = "wasm32")]
    {
        use wasm_bindgen::JsCast;

        static WATCHED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if WATCHED.swap(true, std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        let Some(window) = web_sys::window() else {
            WATCHED.store(false, std::sync::atomic::Ordering::SeqCst);
            return;
        };
        let Ok(Some(query)) = window.match_media("(prefers-color-scheme: dark)") else {
            WATCHED.store(false, std::sync::atomic::Ordering::SeqCst);
            return;
        };
        let listener: wasm_bindgen::closure::Closure<dyn Fn(web_sys::Event)> =
            wasm_bindgen::closure::Closure::new(move |_event: web_sys::Event| {
                // Re-apply the record the page is actually showing: a grid
                // save can adopt a newer stored theme into the working copy
                // without painting it, and the watcher must not follow that
                // adoption (nor a stale session value).
                let preferences = crate::preferences::with_applied_theme(
                    crate::preferences::current_preferences(),
                );
                if preferences.theme_mode() == ThemeMode::System {
                    // Paint-only: an OS flip must not clear a session
                    // accent override the next toggle should keep.
                    paint(&preferences);
                }
            });
        if query
            .add_event_listener_with_callback("change", listener.as_ref().unchecked_ref())
            .is_ok()
        {
            listener.forget();
        } else {
            // Registration failed: release the latch so a later apply
            // retries instead of leaving System tracking dead for the
            // session (an OS flip would go unapplied until reload).
            WATCHED.store(false, std::sync::atomic::Ordering::SeqCst);
        }
    }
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

    #[test]
    fn preferences_carry_radius_scale_preset_and_mode_into_the_theme() {
        let preferences = WorkspacePreferences {
            theme_radius_px: 16,
            theme_font_scale_pct: 112,
            theme_preset: "material".to_string(),
            theme_mode: "dark".to_string(),
            ..WorkspacePreferences::default()
        };
        let theme = theme_for_preferences(&preferences);
        assert_eq!(theme.radius_px, 16);
        assert_eq!(theme.font_scale_pct, 112);
        assert_eq!(theme.preset.id(), "material");
        assert_eq!(preferences.theme_mode(), ThemeMode::Dark);

        // Legacy preferences (empty mode) follow the dark_mode flag.
        let legacy = WorkspacePreferences {
            dark_mode: true,
            ..WorkspacePreferences::default()
        };
        assert_eq!(legacy.theme_mode(), ThemeMode::Dark);
    }

    #[test]
    fn mode_resolution_needs_a_dom_for_system_only() {
        assert!(!resolve_dark(ThemeMode::Light));
        assert!(resolve_dark(ThemeMode::Dark));
        // Without a window (native tests) the system preference reads as
        // light instead of panicking.
        assert!(!resolve_dark(ThemeMode::System));

        // Applying with no DOM reports failure rather than pretending.
        assert!(!apply_theme(&Theme::default(), false));
    }
}
