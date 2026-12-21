//! Reactive internationalization controller, context helpers, and
//! [`LocalesMenuButton`] switcher wrapping [`admin_core::i18n`].
//!
//! Provide a single [`I18nController`] near the root of the application (via
//! [`I18nController::provide`], [`provide_i18n`], or [`I18nProvider`]):
//!
//! ```ignore
//! use admin_ui::{provide_i18n, I18nController};
//!
//! let i18n = provide_i18n(I18nController::from_preferences());
//! ```
//!
//! Changes update the reactive [`I18nController::locale`] signal, sync
//! `<html lang="...">` on `wasm32`, and persist `WorkspacePreferences.locale`
//! under `rust-admin:preferences:v1` without overwriting unrelated preference
//! fields. On non-WASM targets (SSR / native unit tests) DOM and storage
//! helpers are safe no-ops rather than calling `web_sys::window()` and
//! panicking.

use std::sync::Arc;

use admin_core::aggregation::AggregationKind;
use admin_core::calendar::CivilDate;
use admin_core::config::GridDensity;
use admin_core::i18n::{interpolate, resolve_translation, Locale, TranslationOverrides};
use leptos::prelude::*;
use std::collections::HashSet;

use crate::input::next_control_id;
use crate::reference::next_highlighted_index;
use crate::utils::FOCUS_RING;

/// Deduplicates `locales` while preserving their order. Falls back to
/// `vec![fallback]` when the result would otherwise be empty.
pub(crate) fn normalize_locales(locales: Vec<Locale>, fallback: Locale) -> Vec<Locale> {
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(locales.len());
    for locale in locales {
        if seen.insert(locale) {
            out.push(locale);
        }
    }
    if out.is_empty() {
        out.push(fallback);
    }
    out
}

/// Resolves which locales a switcher menu should offer, intersecting any
/// caller-supplied `requested` subset with the controller's `available` list so
/// the menu never displays an unselectable option.
pub(crate) fn filter_menu_locales(
    requested: Option<Vec<Locale>>,
    available: &[Locale],
    current: Locale,
) -> Vec<Locale> {
    let allowed = normalize_locales(available.to_vec(), current);
    let Some(requested) = requested else {
        return allowed;
    };
    let filtered: Vec<Locale> = normalize_locales(requested, current)
        .into_iter()
        .filter(|locale| allowed.contains(locale))
        .collect();
    if filtered.is_empty() {
        allowed
    } else {
        filtered
    }
}

/// Loads the saved locale from `WorkspacePreferences.locale` on `wasm32`,
/// accepting canonical BCP-47 IDs or language subtags and defaulting to
/// [`Locale::EnUs`]. Returns [`Locale::EnUs`] on non-WASM targets.
pub fn load_persisted_locale() -> Locale {
    #[cfg(target_arch = "wasm32")]
    {
        let preferences = crate::preferences::load_preferences();
        Locale::from_id_or_language(&preferences.locale).unwrap_or_default()
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        Locale::default()
    }
}

/// Writes `locale` into `WorkspacePreferences.locale`, re-reading storage first
/// so unrelated preferences (`dark_mode`, `accent_color`, `density`, column
/// layouts) saved by other views are preserved. Returns `true` if persisted,
/// `false` when storage is unavailable (or on non-WASM targets).
pub fn persist_locale(locale: Locale) -> bool {
    #[cfg(target_arch = "wasm32")]
    {
        // Build on the fresh base and mark the locale like any other edit:
        // a pending field another tab rejected survives this write, and the
        // language change itself is owned for retry if the write fails.
        let base = crate::preferences::commit_base();
        let mut next = base.clone();
        next.locale = locale.id().to_string();
        crate::preferences::mark_pending(&base, &next);
        crate::preferences::persist_preferences(&next)
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = locale;
        false
    }
}

/// Reads `WorkspacePreferences.locale` directly from `localStorage`, returning
/// `None` when storage is unavailable, unreadable, corrupt, or holds an
/// unrecognized locale tag (so a read failure is never mistaken for confirmed
/// [`Locale::EnUs`]). Returns `Some(Locale::default())` when storage is readable
/// and the preferences key has not been written yet.
#[cfg(target_arch = "wasm32")]
fn read_persisted_locale_if_readable() -> Option<Locale> {
    let storage = web_sys::window()?.local_storage().ok().flatten()?;
    match storage.get_item(crate::preferences::PREFERENCES_KEY) {
        Ok(Some(raw)) => {
            let prefs: admin_core::WorkspacePreferences = serde_json::from_str(&raw).ok()?;
            Locale::from_id_or_language(&prefs.locale)
        }
        Ok(None) => Some(Locale::default()),
        Err(_) => None,
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn read_persisted_locale_if_readable() -> Option<Locale> {
    None
}

#[cfg(target_arch = "wasm32")]
fn persisted_matches_storage(locale: Locale) -> bool {
    read_persisted_locale_if_readable() == Some(locale)
}

#[cfg(not(target_arch = "wasm32"))]
fn persisted_matches_storage(_locale: Locale) -> bool {
    true
}

/// Sets `lang="<bcp-47>"` on `document.documentElement` on `wasm32`. Returns
/// `false` when no DOM is available (such as native unit tests).
pub fn apply_document_lang(locale: Locale) -> bool {
    #[cfg(target_arch = "wasm32")]
    {
        web_sys::window()
            .and_then(|window| window.document())
            .and_then(|document| document.document_element())
            .and_then(|root| root.set_attribute("lang", locale.id()).ok())
            .is_some()
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = locale;
        false
    }
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn focus_element_by_id(id: &str) {
    use wasm_bindgen::JsCast;

    if let Some(element) = web_sys::window()
        .and_then(|window| window.document())
        .and_then(|document| document.get_element_by_id(id))
        .and_then(|element| element.dyn_into::<web_sys::HtmlElement>().ok())
    {
        let _ = element.focus();
    }
}

#[cfg(target_arch = "wasm32")]
fn has_higher_overlay_outside(wrapper_id: &str) -> bool {
    const DIALOG_SELECTOR: &str = r#"[data-dialog-open="true"]"#;
    let Some(document) = web_sys::window().and_then(|win| win.document()) else {
        return false;
    };
    let Some(wrapper) = document.get_element_by_id(wrapper_id) else {
        return false;
    };
    let wrapper_node: &web_sys::Node = wrapper.as_ref();
    let is_external = |selector: &str| {
        document
            .query_selector(selector)
            .ok()
            .flatten()
            .is_some_and(|overlay| !overlay.contains(Some(wrapper_node)))
    };
    if is_external(r#"[data-command-palette="open"]"#)
        || is_external(r#"[role="alertdialog"][aria-modal="true"]"#)
    {
        return true;
    }
    if let Ok(Some(enclosing)) = wrapper.closest(DIALOG_SELECTOR) {
        // Yield to a nested modal dialog inside the same enclosing dialog that
        // does not wrap this menu.
        if let Ok(Some(nested)) = enclosing.query_selector(DIALOG_SELECTOR) {
            if !nested.contains(Some(wrapper_node)) {
                return true;
            }
        }
        // Yield to any sibling/later-subtree modal dialog painted after the
        // enclosing dialog (walked read-only without requiring `web_sys::NodeList`).
        let mut cursor = Some(enclosing);
        while let Some(element) = cursor {
            let mut sibling = element.next_element_sibling();
            while let Some(next) = sibling {
                let has_dialog = next.matches(DIALOG_SELECTOR).unwrap_or(false)
                    || next
                        .query_selector(DIALOG_SELECTOR)
                        .ok()
                        .flatten()
                        .is_some();
                if has_dialog && !next.contains(Some(wrapper_node)) {
                    return true;
                }
                sibling = next.next_element_sibling();
            }
            cursor = element.parent_element();
        }
        false
    } else {
        is_external(DIALOG_SELECTOR)
    }
}

#[cfg(target_arch = "wasm32")]
struct WindowListenerGuard(Option<WindowListenerHandle>);

#[cfg(target_arch = "wasm32")]
impl Drop for WindowListenerGuard {
    fn drop(&mut self) {
        if let Some(handle) = self.0.take() {
            handle.remove();
        }
    }
}

/// Reactive internationalization controller shared via Leptos context.
///
/// Mirrors [`crate::ToastController`]: `Copy`, lightweight, and safe to capture
/// inside reactive closures without cloning heap data.
#[derive(Clone, Copy)]
pub struct I18nController {
    /// Reactive active locale.
    pub locale: ReadSignal<Locale>,
    set_locale: WriteSignal<Locale>,
    available: StoredValue<Vec<Locale>>,
    overrides: StoredValue<Arc<TranslationOverrides>>,
    persist: bool,
    persisted_locale: StoredValue<Option<Locale>>,
    storage_ok: ReadSignal<bool>,
    set_storage_ok: WriteSignal<bool>,
}

impl Default for I18nController {
    fn default() -> Self {
        Self::new()
    }
}

impl I18nController {
    /// Creates a controller initialized to [`Locale::EnUs`] with all five
    /// built-in locales enabled and persistence turned on.
    pub fn new() -> Self {
        Self::with_locale(Locale::default())
    }

    /// Creates a controller initialized to `initial` with persistence turned on.
    pub fn with_locale(initial: Locale) -> Self {
        let (locale, set_locale) = signal(initial);
        let (storage_ok, set_storage_ok) = signal(true);
        Self {
            locale,
            set_locale,
            available: StoredValue::new(Locale::ALL.to_vec()),
            overrides: StoredValue::new(Arc::new(TranslationOverrides::new())),
            persist: true,
            persisted_locale: StoredValue::new(None),
            storage_ok,
            set_storage_ok,
        }
    }

    /// Creates a controller initialized from `WorkspacePreferences.locale` (or
    /// [`Locale::EnUs`] when unset/unknown) and applies `<html lang>`.
    ///
    /// Marks the initial locale as persisted only when browser storage was
    /// readable and confirmed the value (so a transient read error is never
    /// mistaken for a persisted [`Locale::EnUs`]).
    pub fn from_preferences() -> Self {
        let confirmed = read_persisted_locale_if_readable();
        let initial = confirmed.unwrap_or_default();
        apply_document_lang(initial);
        let controller = Self::with_locale(initial);
        controller.persisted_locale.set_value(confirmed);
        controller
    }

    /// Disables `localStorage` persistence when switching locales (useful for
    /// isolated tests or embedded previews).
    pub fn without_persistence(mut self) -> Self {
        self.persist = false;
        self
    }

    /// Restricts selectable locales to `locales` (deduplicated, preserving
    /// order; falls back to `[Locale::EnUs]` if empty). If the current locale
    /// is outside the restricted list, snaps immediately to the first entry.
    pub fn with_available_locales(self, locales: Vec<Locale>) -> Self {
        let normalized = normalize_locales(locales, Locale::EnUs);
        let current = self.locale.get_untracked();
        if !normalized.contains(&current) {
            let snapped = normalized[0];
            self.set_locale.set(snapped);
            apply_document_lang(snapped);
        }
        self.available.set_value(normalized);
        self
    }

    /// Registers optional host translation overrides resolved with the
    /// locale-first precedence documented on [`resolve_translation`].
    pub fn with_overrides(self, overrides: TranslationOverrides) -> Self {
        self.overrides.set_value(Arc::new(overrides));
        self
    }

    /// Provides this controller in the current Leptos reactive context and
    /// syncs `<html lang>` to its initial locale.
    pub fn provide(self) -> Self {
        apply_document_lang(self.locale.get_untracked());
        provide_context(self);
        self
    }

    /// Whether [`Self::set_locale`] writes to `WorkspacePreferences`.
    pub fn persists(&self) -> bool {
        self.persist
    }

    /// Signal reporting whether the most recent persisted write succeeded.
    pub fn storage_ok(&self) -> ReadSignal<bool> {
        self.storage_ok
    }

    /// Returns `true` when persistence is disabled, or when the current locale
    /// matches the last locale confirmed saved and the most recent write
    /// succeeded.
    pub fn is_current_persisted(&self) -> bool {
        !self.persist
            || (self.storage_ok.get_untracked()
                && self.persisted_locale.get_value() == Some(self.locale.get_untracked()))
    }

    /// Records the outcome of an external `WorkspacePreferences` save (for
    /// example from [`crate::settings_panel()`]) so a failed locale save lets a
    /// subsequent header selection retry persistence without forcing duplicate
    /// writes after successful saves.
    pub fn mark_persisted(&self, locale: Locale, saved: bool) {
        if !self.persist {
            return;
        }
        self.set_storage_ok.set(saved);
        if saved {
            self.persisted_locale.set_value(Some(locale));
        } else if self.persisted_locale.get_value() == Some(locale) {
            self.persisted_locale.set_value(None);
        }
    }

    /// Reactive read of the active locale.
    pub fn current(&self) -> Locale {
        self.locale.get()
    }

    /// Non-tracking read of the active locale.
    pub fn current_untracked(&self) -> Locale {
        self.locale.get_untracked()
    }

    /// Returns the ordered list of selectable locales.
    pub fn available(&self) -> Vec<Locale> {
        self.available.get_value()
    }

    /// Returns `true` when `locale` is enabled on this controller.
    pub fn is_available(&self, locale: Locale) -> bool {
        self.available.with_value(|list| list.contains(&locale))
    }

    /// Switches to `next`, updating `<html lang>` and persisting to
    /// `WorkspacePreferences` when enabled.
    ///
    /// Returns `false` if `next` is not in [`Self::available`] or if
    /// persistence is enabled and `localStorage` rejected the write. When
    /// persistence fails, the in-memory reactive locale still updates so the
    /// user sees the chosen language for the current session.
    pub fn set_locale(&self, next: Locale) -> bool {
        if !self.is_available(next) {
            return false;
        }
        let changed = self.locale.get_untracked() != next;
        if changed {
            self.set_locale.set(next);
            apply_document_lang(next);
        }
        if !self.persist {
            return true;
        }
        if self.storage_ok.get_untracked()
            && self.persisted_locale.get_value() == Some(next)
            && persisted_matches_storage(next)
        {
            return true;
        }
        let saved = persist_locale(next);
        self.mark_persisted(next, saved);
        saved
    }

    /// Updates the reactive locale and `<html lang>` without writing to
    /// `localStorage` (for example when the settings panel has already saved
    /// the full `WorkspacePreferences` record).
    pub fn set_locale_ephemeral(&self, next: Locale) -> bool {
        if !self.is_available(next) {
            return false;
        }
        if self.locale.get_untracked() != next {
            self.set_locale.set(next);
            apply_document_lang(next);
        }
        true
    }

    /// Parses `id` (canonical BCP-47 ID or language subtag) and delegates to
    /// [`Self::set_locale`].
    pub fn set_locale_id(&self, id: &str) -> bool {
        match Locale::from_id_or_language(id) {
            Some(locale) => self.set_locale(locale),
            None => false,
        }
    }

    /// Translates `key` for an explicit `locale`, including registered
    /// overrides.
    pub fn t_for(&self, locale: Locale, key: &str) -> String {
        self.overrides.with_value(|overrides| {
            let map = (!overrides.is_empty()).then_some(overrides.as_ref());
            resolve_translation(locale, key, map).to_string()
        })
    }

    /// Translates `key` for an explicit `locale` and substitutes `{name}`
    /// placeholders in a single pass.
    pub fn tf_for(&self, locale: Locale, key: &str, args: &[(&str, &str)]) -> String {
        interpolate(&self.t_for(locale, key), args)
    }

    /// Reactively translates `key` using the active locale.
    pub fn t(&self, key: &str) -> String {
        self.t_for(self.locale.get(), key)
    }

    /// Non-tracking translation lookup (for event handlers and toasts).
    pub fn t_untracked(&self, key: &str) -> String {
        self.t_for(self.locale.get_untracked(), key)
    }

    /// Reactively translates `key` and substitutes `{name}` placeholders in a
    /// single pass.
    pub fn tf(&self, key: &str, args: &[(&str, &str)]) -> String {
        interpolate(&self.t(key), args)
    }

    /// Non-tracking translation + single-pass interpolation.
    pub fn tf_untracked(&self, key: &str, args: &[(&str, &str)]) -> String {
        interpolate(&self.t_untracked(key), args)
    }

    /// Reactively formats a floating-point number for the active locale.
    pub fn format_number(&self, value: f64, fraction_digits: usize) -> String {
        self.locale.get().format_number(value, fraction_digits)
    }

    /// Reactively formats a signed integer for the active locale without `f64`
    /// rounding.
    pub fn format_integer(&self, value: i64) -> String {
        self.locale.get().format_integer(value)
    }

    /// Reactively formats an unsigned count for the active locale without `f64`
    /// rounding.
    pub fn format_count(&self, value: u64) -> String {
        self.locale.get().format_count(value)
    }

    /// Reactively formats a [`CivilDate`] in the active locale's field order.
    pub fn format_date(&self, date: CivilDate) -> String {
        self.locale.get().format_date(date)
    }
}

/// Provides `controller` in Leptos context and syncs `<html lang>`.
pub fn provide_i18n(controller: I18nController) -> I18nController {
    controller.provide()
}

/// Returns the [`I18nController`] from Leptos context, or `None` if no provider
/// is mounted above the caller.
pub fn try_use_i18n() -> Option<I18nController> {
    use_context::<I18nController>()
}

/// Returns the [`I18nController`] from Leptos context, falling back to an
/// unpersisted [`Locale::EnUs`] instance when mounted standalone without a
/// provider.
///
/// Always call this once during component setup (not inside a reactive closure)
/// so standalone callers do not allocate a new signal on every recomputation.
pub fn use_i18n() -> I18nController {
    try_use_i18n().unwrap_or_else(|| I18nController::new().without_persistence())
}

/// Declarative context provider for [`I18nController`].
#[component]
pub fn I18nProvider(
    #[prop(optional)] controller: Option<I18nController>,
    children: Children,
) -> impl IntoView {
    let controller = controller.unwrap_or_else(I18nController::from_preferences);
    controller.provide();
    children()
}

/// Localized label for a [`GridDensity`] variant (tracks the active locale).
pub fn density_label(i18n: &I18nController, density: GridDensity) -> String {
    let key = match density {
        GridDensity::Compact => "density.compact",
        GridDensity::Standard => "density.standard",
        GridDensity::Comfortable => "density.comfortable",
    };
    i18n.t(key)
}

/// Localized label for an [`AggregationKind`] variant (tracks the active
/// locale).
pub fn aggregation_label(i18n: &I18nController, kind: AggregationKind) -> String {
    let key = match kind {
        AggregationKind::None => "agg.none",
        AggregationKind::Count => "agg.count",
        AggregationKind::Sum => "agg.sum",
        AggregationKind::Average => "agg.average",
        AggregationKind::Min => "agg.min",
        AggregationKind::Max => "agg.max",
        AggregationKind::Median => "agg.median",
        AggregationKind::Unique => "agg.unique",
    };
    i18n.t(key)
}

/// Compact dropdown menu button for switching the active workspace locale.
///
/// Follows the WAI-ARIA menu button pattern (`aria-haspopup="menu"`,
/// `role="menuitemradio"`, `ArrowUp`/`ArrowDown`/`Home`/`End`/`Escape`/`Tab`,
/// outside-click dismissal, and focus restoration to the trigger on keyboard
/// close or selection). Styled with the semantic `--ra-*` Tailwind tokens.
#[component]
pub fn LocalesMenuButton(
    /// Optional subset of locales to display (intersected with the active
    /// [`I18nController`]'s available list).
    #[prop(optional)]
    locales: Option<Vec<Locale>>,
    /// When `true`, displays the active locale's full native name inside the
    /// trigger button instead of the compact two-letter code (`EN`).
    #[prop(optional, default = false)]
    show_label: bool,
    /// Aligns the dropdown menu to the left edge of the trigger instead of the
    /// right edge.
    #[prop(optional, default = false)]
    align_left: bool,
    /// Called when the user selects a different locale.
    #[prop(into, optional)]
    on_change: Option<Callback<Locale>>,
    /// Called when persistence is enabled and `localStorage` fails to store the
    /// chosen locale.
    #[prop(into, optional)]
    on_storage_error: Option<Callback<()>>,
    /// Extra utility classes appended to the outer wrapper.
    #[prop(into, optional)]
    class: String,
) -> impl IntoView {
    let i18n = use_i18n();
    let options = StoredValue::new(filter_menu_locales(
        locales,
        &i18n.available(),
        i18n.current_untracked(),
    ));

    let (open, set_open) = signal(false);
    let (highlighted, set_highlighted) = signal(0usize);
    let trigger_ref = NodeRef::<leptos::html::Button>::new();

    let base_id = StoredValue::new(next_control_id("locales-menu"));
    let wrapper_id = StoredValue::new(format!("{}-wrap", base_id.get_value()));
    let menu_id = StoredValue::new(format!("{}-list", base_id.get_value()));

    let item_id = move |index: usize| format!("{}-item-{index}", base_id.get_value());

    let focus_item = move |index: usize| {
        #[cfg(target_arch = "wasm32")]
        focus_element_by_id(&item_id(index));
        #[cfg(not(target_arch = "wasm32"))]
        let _ = index;
    };

    let focus_trigger = move || {
        #[cfg(target_arch = "wasm32")]
        if let Some(button) = trigger_ref.get_untracked() {
            let _ = button.focus();
        }
    };

    let open_at = move |index: usize| {
        let len = options.with_value(Vec::len);
        if len == 0 {
            return;
        }
        let target = index.min(len - 1);
        set_highlighted.set(target);
        set_open.set(true);
        #[cfg(target_arch = "wasm32")]
        request_animation_frame(move || {
            if open.try_get_untracked() == Some(true) {
                focus_item(target);
            }
        });
    };

    let active_index = move || {
        let current = i18n.current_untracked();
        options.with_value(|list| list.iter().position(|item| *item == current).unwrap_or(0))
    };

    let select_locale = move |chosen: Locale| {
        let previous = i18n.current_untracked();
        set_open.set(false);
        focus_trigger();
        if chosen == previous
            && i18n.is_current_persisted()
            && (!i18n.persists() || persisted_matches_storage(chosen))
        {
            return;
        }
        let saved = i18n.set_locale(chosen);
        if i18n.current_untracked() == chosen {
            if chosen != previous {
                if let Some(cb) = on_change {
                    cb.run(chosen);
                }
            }
            if !saved && i18n.persists() {
                if let Some(cb) = on_storage_error {
                    cb.run(());
                }
            }
        }
    };

    // Outside-click dismissal on `wasm32` while the menu is open.
    #[cfg(target_arch = "wasm32")]
    {
        use wasm_bindgen::JsCast;

        let active_guard = StoredValue::new_local(Option::<WindowListenerGuard>::None);
        Effect::new(move |was_open: Option<bool>| {
            let was_open = was_open.unwrap_or(false);
            let is_open = open.get();
            if is_open && !was_open {
                let target_wrapper_id = wrapper_id.get_value();
                let handle = window_event_listener_untyped("pointerdown", move |event| {
                    if open.try_get_untracked() != Some(true) {
                        return;
                    }
                    let inside = web_sys::window()
                        .and_then(|win| win.document())
                        .and_then(|doc| doc.get_element_by_id(&target_wrapper_id))
                        .zip(
                            event
                                .target()
                                .and_then(|target| target.dyn_into::<web_sys::Node>().ok()),
                        )
                        .is_some_and(|(container, node)| container.contains(Some(&node)));
                    if !inside {
                        let _ = set_open.try_set(false);
                    }
                });
                if let Some(mut slot) = active_guard.try_write_value() {
                    *slot = Some(WindowListenerGuard(Some(handle)));
                }
            } else if !is_open && was_open {
                if let Some(mut slot) = active_guard.try_write_value() {
                    *slot = None;
                }
            }
            is_open
        });
    }

    let menu_alignment = if align_left { "left-0" } else { "right-0" };

    view! {
        <div
            id=wrapper_id.get_value()
            class=format!("relative inline-block {class}")
            on:keydown=move |event: web_sys::KeyboardEvent| {
                if event.is_composing() || event.default_prevented() {
                    return;
                }
                let is_open = open.get_untracked();
                if !is_open {
                    return;
                }
                #[cfg(target_arch = "wasm32")]
                if has_higher_overlay_outside(&wrapper_id.get_value()) {
                    return;
                }
                let len = options.with_value(Vec::len);
                match event.key().as_str() {
                    "Escape" => {
                        event.prevent_default();
                        event.stop_propagation();
                        set_open.set(false);
                        focus_trigger();
                    }
                    "ArrowDown" => {
                        event.prevent_default();
                        if let Some(next) = next_highlighted_index(Some(highlighted.get_untracked()), len, 1) {
                            set_highlighted.set(next);
                            focus_item(next);
                        }
                    }
                    "ArrowUp" => {
                        event.prevent_default();
                        if let Some(next) = next_highlighted_index(Some(highlighted.get_untracked()), len, -1) {
                            set_highlighted.set(next);
                            focus_item(next);
                        }
                    }
                    "Home" => {
                        event.prevent_default();
                        if len > 0 {
                            set_highlighted.set(0);
                            focus_item(0);
                        }
                    }
                    "End" => {
                        event.prevent_default();
                        if len > 0 {
                            set_highlighted.set(len - 1);
                            focus_item(len - 1);
                        }
                    }
                    "Tab" => {
                        set_open.set(false);
                    }
                    _ => {}
                }
            }
        >
            <button
                node_ref=trigger_ref
                type="button"
                aria-haspopup="menu"
                aria-expanded=move || if open.get() { "true" } else { "false" }
                aria-controls=menu_id.get_value()
                aria-label=move || {
                    format!(
                        "{}: {}",
                        i18n.t("shell.switch_language"),
                        i18n.current().label()
                    )
                }
                title=move || i18n.current().label()
                class=format!(
                    "inline-flex h-8 cursor-pointer items-center gap-1.5 rounded-[var(--ra-radius)] border border-line bg-panel px-2.5 text-xs font-medium text-ink transition-colors hover:bg-line/40 {FOCUS_RING}"
                )
                on:click=move |_| {
                    if open.get_untracked() {
                        set_open.set(false);
                    } else {
                        open_at(active_index());
                    }
                }
                on:keydown=move |event: web_sys::KeyboardEvent| {
                    if event.is_composing() || open.get_untracked() {
                        return;
                    }
                    match event.key().as_str() {
                        "ArrowDown" => {
                            event.prevent_default();
                            open_at(active_index());
                        }
                        "ArrowUp" => {
                            event.prevent_default();
                            let last = options.with_value(Vec::len).saturating_sub(1);
                            open_at(last);
                        }
                        _ => {}
                    }
                }
            >
                <span aria-hidden="true" class="text-[11px] text-subtle">"🌐"</span>
                <span class=if show_label { "max-w-28 truncate" } else { "font-mono text-[11px]" }>
                    {move || {
                        let current = i18n.current();
                        if show_label { current.label() } else { current.short_code() }
                    }}
                </span>
                <span aria-hidden="true" class="text-[10px] text-subtle">"▾"</span>
            </button>

            <div
                id=menu_id.get_value()
                role="menu"
                aria-orientation="vertical"
                aria-label=move || i18n.t("shell.language")
                class=move || {
                    if open.get() {
                        format!(
                            "absolute {menu_alignment} z-40 mt-1.5 min-w-44 rounded-[var(--ra-radius)] border border-line bg-panel p-1 text-xs text-ink shadow-lg"
                        )
                    } else {
                        "hidden".to_string()
                    }
                }
            >
                {options
                    .get_value()
                    .into_iter()
                    .enumerate()
                    .map(|(index, locale)| {
                        let is_selected = move || i18n.current() == locale;
                        let is_highlighted = move || highlighted.get() == index;
                        view! {
                            <button
                                id=item_id(index)
                                type="button"
                                role="menuitemradio"
                                lang=locale.id()
                                aria-checked=move || if is_selected() { "true" } else { "false" }
                                tabindex=move || if is_highlighted() { "0" } else { "-1" }
                                class=move || {
                                    let tone = if is_selected() {
                                        "bg-accent/10 font-medium text-accent"
                                    } else {
                                        "text-ink hover:bg-line/40"
                                    };
                                    format!(
                                        "flex w-full cursor-pointer items-center justify-between gap-3 rounded px-2.5 py-1.5 text-left transition-colors {tone} {FOCUS_RING}"
                                    )
                                }
                                on:mouseenter=move |_| set_highlighted.set(index)
                                on:click=move |_| select_locale(locale)
                            >
                                <span class="flex items-center gap-2">
                                    <span class="w-5 font-mono text-[10px] text-subtle">
                                        {locale.short_code()}
                                    </span>
                                    <span>{locale.label()}</span>
                                </span>
                                <span aria-hidden="true" class="w-3 text-right text-[11px]">
                                    {move || if is_selected() { "✓" } else { "" }}
                                </span>
                            </button>
                        }
                    })
                    .collect_view()}
            </div>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn normalize_locales_deduplicates_and_handles_empty() {
        assert_eq!(
            normalize_locales(
                vec![Locale::FrFr, Locale::EnUs, Locale::FrFr, Locale::JaJp],
                Locale::EnUs,
            ),
            vec![Locale::FrFr, Locale::EnUs, Locale::JaJp]
        );
        assert_eq!(
            normalize_locales(Vec::new(), Locale::DeDe),
            vec![Locale::DeDe]
        );
    }

    #[test]
    fn filter_menu_locales_intersects_with_available() {
        let available = [Locale::EnUs, Locale::EsEs, Locale::FrFr];
        assert_eq!(
            filter_menu_locales(None, &available, Locale::EnUs),
            vec![Locale::EnUs, Locale::EsEs, Locale::FrFr]
        );
        assert_eq!(
            filter_menu_locales(
                Some(vec![Locale::DeDe, Locale::EsEs, Locale::EsEs]),
                &available,
                Locale::EnUs,
            ),
            vec![Locale::EsEs]
        );
        // Disjoint subset falls back to controller's available list.
        assert_eq!(
            filter_menu_locales(Some(vec![Locale::JaJp]), &available, Locale::EnUs),
            vec![Locale::EnUs, Locale::EsEs, Locale::FrFr]
        );
    }

    #[test]
    fn controller_switches_locales_honors_restrictions_and_overrides() {
        let owner = Owner::new();
        owner.with(|| {
            assert!(try_use_i18n().is_none());
            // Standalone fallback does not panic and stays unpersisted EnUs.
            let standalone = use_i18n();
            assert_eq!(standalone.current_untracked(), Locale::EnUs);
            assert!(!standalone.persists());

            let mut overrides = TranslationOverrides::new();
            overrides.insert(
                Locale::EnUs,
                HashMap::from([("crm.tagline".to_string(), "Hello CRM".to_string())]),
            );

            let controller = I18nController::with_locale(Locale::JaJp)
                .without_persistence()
                .with_available_locales(vec![Locale::EnUs, Locale::DeDe])
                .with_overrides(overrides)
                .provide();

            // Initial JaJp was outside available list, so it snapped to EnUs.
            assert_eq!(controller.current_untracked(), Locale::EnUs);
            assert!(try_use_i18n().is_some());

            // Disallowed locale is rejected without mutating state.
            assert!(!controller.set_locale(Locale::FrFr));
            assert!(!controller.set_locale_ephemeral(Locale::FrFr));
            assert_eq!(controller.current_untracked(), Locale::EnUs);

            // Allowed locale switches and resolves translations + formatting.
            assert!(controller.set_locale_id("de_DE"));
            assert_eq!(controller.current_untracked(), Locale::DeDe);
            assert_eq!(controller.t_untracked("action.save"), "Speichern");
            assert_eq!(controller.t_untracked("crm.tagline"), "Hello CRM");
            assert_eq!(
                controller.tf_untracked("action.purge_shown", &[("count", "4")]),
                "4 angezeigte löschen"
            );
            assert_eq!(controller.format_count(12_345), "12.345");
            assert_eq!(controller.format_number(9.5, 2), "9,50");

            // Invalid locale ID is rejected.
            assert!(!controller.set_locale_id("xx-YY"));
            assert_eq!(controller.current_untracked(), Locale::DeDe);
        });
    }

    #[test]
    fn persistence_helpers_are_safe_no_ops_on_native() {
        assert_eq!(load_persisted_locale(), Locale::EnUs);
        assert!(!apply_document_lang(Locale::FrFr));
        assert!(!persist_locale(Locale::FrFr));

        let owner = Owner::new();
        owner.with(|| {
            // Even when persistence fails (native / private mode), the session
            // locale updates and `storage_ok` records `false`.
            let controller = I18nController::new();
            assert!(!controller.set_locale(Locale::EsEs));
            assert_eq!(controller.current_untracked(), Locale::EsEs);
            assert!(!controller.storage_ok().get_untracked());
            assert!(!controller.is_current_persisted());
        });
    }

    #[test]
    fn mark_persisted_tracks_external_saves_and_retries() {
        let owner = Owner::new();
        owner.with(|| {
            // An explicit initial locale is not assumed to match storage yet,
            // so `set_locale(DeDe)` attempts a write instead of skipping it.
            let explicit = I18nController::with_locale(Locale::DeDe);
            assert!(!explicit.is_current_persisted());
            assert!(explicit.set_locale_ephemeral(Locale::EnUs));
            assert!(!explicit.set_locale(Locale::DeDe));
            assert!(!explicit.storage_ok().get_untracked());

            // On native (and on wasm32 when storage is unreadable),
            // `from_preferences()` falls back to `EnUs` without assuming it is
            // already persisted until a save is confirmed.
            let controller = I18nController::from_preferences();
            assert_eq!(controller.current_untracked(), Locale::EnUs);
            assert!(!controller.is_current_persisted());
            controller.mark_persisted(Locale::EnUs, true);
            assert!(controller.is_current_persisted());

            // Ephemeral switch (e.g. SettingsPanel before saving) leaves the
            // current locale unpersisted until `mark_persisted(..., true)`.
            assert!(controller.set_locale_ephemeral(Locale::DeDe));
            assert!(!controller.is_current_persisted());

            // External save failure flips `storage_ok` to false so a later
            // `set_locale(DeDe)` retries instead of treating it as a no-op.
            // (On native `persist_locale` returns `false`, confirming a retry.)
            controller.mark_persisted(Locale::DeDe, false);
            assert!(!controller.storage_ok().get_untracked());
            assert!(!controller.is_current_persisted());
            assert!(!controller.set_locale(Locale::DeDe));

            // External save success restores `storage_ok` and suppresses a
            // duplicate write when re-selecting the active locale.
            controller.mark_persisted(Locale::DeDe, true);
            assert!(controller.storage_ok().get_untracked());
            assert!(controller.is_current_persisted());
            assert!(controller.set_locale(Locale::DeDe));

            // A subsequent failure on the same locale invalidates it again.
            controller.mark_persisted(Locale::DeDe, false);
            assert!(!controller.storage_ok().get_untracked());
            assert!(!controller.is_current_persisted());

            // Unpersisted controllers ignore external persistence markers.
            let preview = I18nController::with_locale(Locale::EnUs).without_persistence();
            preview.mark_persisted(Locale::EnUs, false);
            assert!(preview.storage_ok().get_untracked());
            assert!(preview.is_current_persisted());
        });
    }
}
