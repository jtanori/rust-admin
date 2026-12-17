//! Tabbed multi-locale text input ([`TranslatableFieldTabs`]) for editing
//! `BTreeMap<Locale, String>` record fields.
//!
//! Styled with the semantic `--ra-*` Tailwind tokens (`panel`, `line`, `ink`,
//! `subtle`, `accent`, `positive`, `danger`) and implemented with the WAI-ARIA
//! tabs pattern (`role="tablist"`, `role="tab"`, `role="tabpanel"`,
//! `ArrowLeft`/`ArrowRight`/`Home`/`End` navigation, and per-locale `lang`
//! attributes).
//!
//! For records that store translations as a JSON string keyed by BCP-47 IDs
//! (e.g. `{"en-US":"Widget","es-ES":"Artículo"}`), convert using
//! [`admin_core::i18n::parse_localized_json`] and
//! [`admin_core::i18n::serialize_localized_json`].

use std::collections::{BTreeMap, HashSet};

use admin_core::i18n::Locale;
use leptos::prelude::*;

#[cfg(target_arch = "wasm32")]
use crate::i18n::focus_element_by_id;
use crate::i18n::{normalize_locales, use_i18n};
use crate::input::next_control_id;
use crate::reference::next_highlighted_index;
use crate::utils::FOCUS_RING;

/// Picks the initial active tab: `preferred` if present in `locales`, otherwise
/// the active workspace locale `current` if present, otherwise `locales[0]`.
pub(crate) fn resolve_initial_locale(
    locales: &[Locale],
    preferred: Option<Locale>,
    current: Locale,
) -> Locale {
    if let Some(locale) = preferred {
        if locales.contains(&locale) {
            return locale;
        }
    }
    if locales.contains(&current) {
        return current;
    }
    locales.first().copied().unwrap_or(Locale::EnUs)
}

/// Returns `true` when `values` contains non-whitespace text for `locale`.
pub fn is_locale_filled(values: &BTreeMap<Locale, String>, locale: Locale) -> bool {
    values
        .get(&locale)
        .is_some_and(|text| !text.trim().is_empty())
}

/// Counts how many entries in `locales` have a non-whitespace value.
pub fn count_filled_locales(values: &BTreeMap<Locale, String>, locales: &[Locale]) -> usize {
    locales
        .iter()
        .filter(|locale| is_locale_filled(values, **locale))
        .count()
}

/// Returns a copy of `current` with `locale` set to `value`, removing the entry
/// when `value` is completely empty (preserving whitespace while the user is
/// mid-sentence).
pub fn update_localized_value(
    current: &BTreeMap<Locale, String>,
    locale: Locale,
    value: String,
) -> BTreeMap<Locale, String> {
    let mut next = current.clone();
    if value.is_empty() {
        next.remove(&locale);
    } else {
        next.insert(locale, value);
    }
    next
}

/// Returns `(default_locale, text)` when `active` is currently empty and the
/// distinct `default_locale` (which must belong to `locales`) holds
/// non-whitespace text that can be copied over.
pub(crate) fn copy_source_locale(
    values: &BTreeMap<Locale, String>,
    active: Locale,
    default_locale: Locale,
    locales: &[Locale],
) -> Option<(Locale, String)> {
    if active == default_locale
        || !locales.contains(&default_locale)
        || is_locale_filled(values, active)
    {
        return None;
    }
    let source = values.get(&default_locale)?;
    (!source.trim().is_empty()).then(|| (default_locale, source.clone()))
}

/// Tabbed editor for a multi-locale string field (`BTreeMap<Locale, String>`).
///
/// Supports both single-line (`<input>`) and multi-line (`multiline = true`,
/// `<textarea>`) editing, per-locale completion indicators, required-locale
/// markers, and a one-click "Copy from {default}" helper when the active tab is
/// empty.
#[component]
#[allow(clippy::too_many_lines)]
pub fn TranslatableFieldTabs(
    /// Current translation values keyed by [`Locale`].
    #[prop(into)]
    values: Signal<BTreeMap<Locale, String>>,
    /// Emitted with the updated map whenever a locale value changes.
    #[prop(into)]
    on_change: Callback<BTreeMap<Locale, String>>,
    /// Ordered list of locale tabs to show. Defaults to the active
    /// [`crate::I18nController`]'s available locales (all 5 built-in locales).
    #[prop(optional)]
    locales: Option<Vec<Locale>>,
    /// Optional externally controlled active tab signal. When omitted, tab
    /// selection is managed internally.
    #[prop(optional)]
    active_locale: Option<RwSignal<Locale>>,
    /// Fallback locale used for initial selection and the "Copy from" shortcut.
    /// Defaults to [`Locale::EnUs`] when present in `locales`, else the first
    /// locale tab.
    #[prop(optional)]
    default_locale: Option<Locale>,
    /// Locales displayed with a required `*` indicator and danger dot while
    /// empty.
    #[prop(optional)]
    required_locales: Option<Vec<Locale>>,
    /// Render a `<textarea>` instead of `<input type="text">`.
    #[prop(optional, default = false)]
    multiline: bool,
    /// Row count when `multiline` is `true`.
    #[prop(optional, default = 3)]
    rows: u32,
    /// Optional visible label rendered above the tablist and linked to the
    /// active text input.
    #[prop(into, optional)]
    label: Option<TextProp>,
    /// Optional static/reactive placeholder overriding the default localized
    /// `"Enter {locale} value…"` hint.
    #[prop(into, optional)]
    placeholder: Option<TextProp>,
    /// Optional base DOM ID. Auto-generated when omitted so `label`/`tab`/
    /// `tabpanel` references stay unique across multiple instances.
    #[prop(into, optional)]
    id: Option<String>,
    /// Accessible label for the input when `label` is omitted.
    #[prop(into, optional)]
    aria_label: Option<TextProp>,
    /// Space-separated IDs describing the input (for example a `FormMessage`).
    #[prop(into, optional)]
    described_by: Option<String>,
    /// Highlights the input border with the danger token when `true`.
    #[prop(into, optional)]
    has_error: Option<Signal<bool>>,
    /// Disables editing and copy actions when `true` (tabs remain browsable so
    /// users can still inspect existing translations).
    #[prop(into, optional)]
    disabled: Option<Signal<bool>>,
    /// Marks the input read-only and hides the copy action while keeping tabs
    /// browsable.
    #[prop(optional, default = false)]
    readonly: bool,
    /// Invoked when the active input loses focus.
    #[prop(into, optional)]
    on_blur: Option<Callback<()>>,
    /// Extra utility classes appended to the outer container.
    #[prop(into, optional)]
    class: String,
) -> impl IntoView {
    let i18n = use_i18n();
    let tab_locales = StoredValue::new(normalize_locales(
        locales.unwrap_or_else(|| i18n.available()),
        Locale::EnUs,
    ));
    let fallback_locale = tab_locales.with_value(|list| {
        default_locale
            .filter(|locale| list.contains(locale))
            .or_else(|| list.contains(&Locale::EnUs).then_some(Locale::EnUs))
            .unwrap_or(list[0])
    });
    let initial = tab_locales
        .with_value(|list| resolve_initial_locale(list, default_locale, i18n.current_untracked()));
    let active_signal = active_locale.unwrap_or_else(|| RwSignal::new(initial));
    let required: StoredValue<HashSet<Locale>> =
        StoredValue::new(required_locales.unwrap_or_default().into_iter().collect());

    let effective_active = Signal::derive(move || {
        let candidate = active_signal.get();
        tab_locales.with_value(|list| {
            if list.contains(&candidate) {
                candidate
            } else {
                list[0]
            }
        })
    });

    let base_id = StoredValue::new(id.unwrap_or_else(|| next_control_id("translatable")));
    let input_id = StoredValue::new(format!("{}-input", base_id.get_value()));
    let panel_id = StoredValue::new(format!("{}-panel", base_id.get_value()));
    let tab_id = move |locale: Locale| format!("{}-tab-{}", base_id.get_value(), locale.id());

    let is_disabled = Signal::derive(move || disabled.map(|signal| signal.get()).unwrap_or(false));
    let is_error = Signal::derive(move || has_error.map(|signal| signal.get()).unwrap_or(false));

    let label = StoredValue::new(label);
    let placeholder = StoredValue::new(placeholder);
    let aria_label = StoredValue::new(aria_label);
    let described_by = StoredValue::new(described_by);

    let active_placeholder = move || {
        placeholder.with_value(|custom| match custom {
            Some(prop) => prop.get().to_string(),
            None => i18n.tf(
                "translatable.placeholder",
                &[("locale", effective_active.get().label())],
            ),
        })
    };

    let active_value = move || {
        let locale = effective_active.get();
        values.with(|map| map.get(&locale).cloned().unwrap_or_default())
    };

    let handle_input = move |next_text: String| {
        if is_disabled.get_untracked() || readonly {
            return;
        }
        let locale = effective_active.get_untracked();
        let updated = values.with_untracked(|map| update_localized_value(map, locale, next_text));
        on_change.run(updated);
    };

    let input_border_class = move || {
        if is_error.get() {
            "border-danger text-danger placeholder:text-danger/60 focus-visible:ring-danger"
        } else {
            "border-line text-ink"
        }
    };

    let input_aria_label = move || {
        let locale = effective_active.get();
        aria_label.with_value(|custom| match custom {
            Some(prop) => Some(format!("{} ({})", prop.get(), locale.label())),
            None => label.with_value(|lbl| {
                lbl.as_ref()
                    .map(|prop| format!("{} ({})", prop.get(), locale.label()))
            }),
        })
    };

    let input_described_by = move || described_by.with_value(|ids| ids.clone());
    let is_active_required =
        move || required.with_value(|set| set.contains(&effective_active.get()));

    view! {
        <div class=format!("flex flex-col gap-1.5 {class}")>
            <div class="flex flex-wrap items-center justify-between gap-2">
                {if label.with_value(Option::is_some) {
                    view! {
                        <label
                            for=input_id.get_value()
                            class="text-xs font-medium leading-none text-ink"
                        >
                            {move || {
                                label.with_value(|lbl| {
                                    lbl.as_ref()
                                        .map(|prop| prop.get().to_string())
                                        .unwrap_or_default()
                                })
                            }}
                        </label>
                    }
                    .into_any()
                } else {
                    view! { <span /> }.into_any()
                }}

                <div class="flex items-center gap-2 text-[11px] text-subtle">
                    {move || {
                        if is_disabled.get() || readonly {
                            return None;
                        }
                        let active = effective_active.get();
                        let source = values.with(|map| {
                            tab_locales.with_value(|list| {
                                copy_source_locale(map, active, fallback_locale, list)
                            })
                        })?;
                        let (source_locale, source_text) = source;
                        let button_text = i18n.tf(
                            "translatable.copy_from",
                            &[("locale", source_locale.short_code())],
                        );
                        Some(view! {
                            <button
                                type="button"
                                class=format!(
                                    "cursor-pointer rounded px-1.5 py-0.5 text-[11px] font-medium text-accent transition-colors hover:bg-accent/10 {FOCUS_RING}"
                                )
                                on:click=move |_| {
                                    let updated = values.with_untracked(|map| {
                                        update_localized_value(map, active, source_text.clone())
                                    });
                                    on_change.run(updated);
                                }
                            >
                                {button_text}
                            </button>
                        })
                    }}
                    <span class="font-mono">
                        {move || {
                            let (filled, total) = values.with(|map| {
                                tab_locales.with_value(|list| {
                                    (count_filled_locales(map, list), list.len())
                                })
                            });
                            format!("{filled}/{total}")
                        }}
                    </span>
                </div>
            </div>

            <div class="overflow-hidden rounded-[var(--ra-radius)] border border-line bg-panel">
                <div
                    role="tablist"
                    aria-label=move || {
                        label.with_value(|lbl| {
                            lbl.as_ref()
                                .map(|prop| prop.get().to_string())
                                .unwrap_or_else(|| i18n.t("translatable.tablist_label"))
                        })
                    }
                    class="flex flex-wrap items-center gap-0.5 border-b border-line bg-surface/60 px-1.5 pt-1"
                    on:keydown=move |event: web_sys::KeyboardEvent| {
                        if event.is_composing() {
                            return;
                        }
                        let current = effective_active.get_untracked();
                        let next_locale = tab_locales.with_value(|list| {
                            let len = list.len();
                            if len == 0 {
                                return None;
                            }
                            let idx = list.iter().position(|item| *item == current).unwrap_or(0);
                            let target = match event.key().as_str() {
                                "ArrowRight" => next_highlighted_index(Some(idx), len, 1),
                                "ArrowLeft" => next_highlighted_index(Some(idx), len, -1),
                                "Home" => Some(0),
                                "End" => Some(len - 1),
                                _ => None,
                            }?;
                            Some(list[target])
                        });
                        if let Some(target) = next_locale {
                            event.prevent_default();
                            active_signal.set(target);
                            #[cfg(target_arch = "wasm32")]
                            focus_element_by_id(&tab_id(target));
                        }
                    }
                >
                    {tab_locales
                        .get_value()
                        .into_iter()
                        .map(|locale| {
                            let is_selected = move || effective_active.get() == locale;
                            let is_required = required.with_value(|set| set.contains(&locale));
                            let is_filled = move || values.with(|map| is_locale_filled(map, locale));
                            view! {
                                <button
                                    id=tab_id(locale)
                                    type="button"
                                    role="tab"
                                    lang=locale.id()
                                    title=locale.label()
                                    aria-selected=move || if is_selected() { "true" } else { "false" }
                                    aria-controls=panel_id.get_value()
                                    tabindex=move || if is_selected() { "0" } else { "-1" }
                                    class=move || {
                                        let tone = if is_selected() {
                                            "border-accent bg-panel font-semibold text-ink"
                                        } else {
                                            "border-transparent text-subtle hover:text-ink"
                                        };
                                        format!(
                                            "inline-flex cursor-pointer items-center gap-1.5 rounded-t border-b-2 px-2.5 py-1.5 text-xs transition-colors {tone} {FOCUS_RING}"
                                        )
                                    }
                                    on:click=move |_| active_signal.set(locale)
                                >
                                    <span
                                        aria-hidden="true"
                                        class=move || {
                                            if is_filled() {
                                                "h-1.5 w-1.5 rounded-full bg-positive"
                                            } else if is_required {
                                                "h-1.5 w-1.5 rounded-full bg-danger"
                                            } else {
                                                "h-1.5 w-1.5 rounded-full bg-line"
                                            }
                                        }
                                    />
                                    <span class="font-mono text-[11px]">{locale.short_code()}</span>
                                    <span class="hidden sm:inline">{locale.label()}</span>
                                    {is_required.then(|| {
                                        view! {
                                            <span aria-hidden="true" class="text-danger">"*"</span>
                                        }
                                    })}
                                </button>
                            }
                        })
                        .collect_view()}
                </div>

                <div
                    id=panel_id.get_value()
                    role="tabpanel"
                    aria-labelledby=move || tab_id(effective_active.get())
                    class="p-2"
                >
                    {if multiline {
                        view! {
                            <textarea
                                id=input_id.get_value()
                                rows=rows.max(1)
                                lang=move || effective_active.get().id()
                                aria-label=input_aria_label
                                aria-required=move || is_active_required().then_some("true")
                                aria-invalid=move || is_error.get().then_some("true")
                                aria-describedby=input_described_by
                                placeholder=active_placeholder
                                disabled=is_disabled
                                readonly=readonly
                                class=move || format!(
                                    "flex w-full rounded-md border bg-panel px-3 py-2 text-sm shadow-xs transition-colors placeholder:text-subtle disabled:cursor-not-allowed disabled:opacity-50 {} {FOCUS_RING}",
                                    input_border_class()
                                )
                                prop:value=active_value
                                on:input=move |event| handle_input(event_target_value(&event))
                                on:blur=move |_| {
                                    if let Some(handler) = on_blur {
                                        handler.run(());
                                    }
                                }
                            ></textarea>
                        }
                        .into_any()
                    } else {
                        view! {
                            <input
                                id=input_id.get_value()
                                type="text"
                                lang=move || effective_active.get().id()
                                aria-label=input_aria_label
                                aria-required=move || is_active_required().then_some("true")
                                aria-invalid=move || is_error.get().then_some("true")
                                aria-describedby=input_described_by
                                placeholder=active_placeholder
                                disabled=is_disabled
                                readonly=readonly
                                class=move || format!(
                                    "flex h-9 w-full rounded-md border bg-panel px-3 py-1 text-sm shadow-xs transition-colors placeholder:text-subtle disabled:cursor-not-allowed disabled:opacity-50 {} {FOCUS_RING}",
                                    input_border_class()
                                )
                                prop:value=active_value
                                on:input=move |event| handle_input(event_target_value(&event))
                                on:blur=move |_| {
                                    if let Some(handler) = on_blur {
                                        handler.run(());
                                    }
                                }
                            />
                        }
                        .into_any()
                    }}
                </div>
            </div>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_initial_locale_prefers_default_then_current_then_first() {
        let tabs = [Locale::DeDe, Locale::FrFr, Locale::JaJp];
        assert_eq!(
            resolve_initial_locale(&tabs, Some(Locale::FrFr), Locale::DeDe),
            Locale::FrFr
        );
        // Preferred outside tabs falls back to active workspace locale.
        assert_eq!(
            resolve_initial_locale(&tabs, Some(Locale::EnUs), Locale::JaJp),
            Locale::JaJp
        );
        // Both outside tabs fall back to the first tab.
        assert_eq!(
            resolve_initial_locale(&tabs, Some(Locale::EnUs), Locale::EsEs),
            Locale::DeDe
        );
        assert_eq!(
            resolve_initial_locale(&[], None, Locale::EsEs),
            Locale::EnUs
        );
    }

    #[test]
    fn update_and_count_localized_values() {
        let mut map = BTreeMap::new();
        map = update_localized_value(&map, Locale::EnUs, "Widget".into());
        map = update_localized_value(&map, Locale::EsEs, "   ".into());
        assert_eq!(map.get(&Locale::EnUs).map(String::as_str), Some("Widget"));
        // Whitespace is preserved while typing, but does not count as filled.
        assert_eq!(map.get(&Locale::EsEs).map(String::as_str), Some("   "));
        assert!(is_locale_filled(&map, Locale::EnUs));
        assert!(!is_locale_filled(&map, Locale::EsEs));
        assert_eq!(count_filled_locales(&map, &Locale::ALL), 1);

        // Clearing to empty removes the key without touching siblings.
        map = update_localized_value(&map, Locale::EsEs, String::new());
        assert!(!map.contains_key(&Locale::EsEs));
        assert_eq!(map.len(), 1);
    }

    #[test]
    fn copy_source_only_offers_filled_distinct_default_locale() {
        let tabs = [Locale::EnUs, Locale::DeDe, Locale::FrFr];
        let mut map = BTreeMap::new();
        assert_eq!(
            copy_source_locale(&map, Locale::DeDe, Locale::EnUs, &tabs),
            None
        );

        map.insert(Locale::EnUs, "Widget".into());
        assert_eq!(
            copy_source_locale(&map, Locale::DeDe, Locale::EnUs, &tabs),
            Some((Locale::EnUs, "Widget".into()))
        );
        // Never offers copying onto itself.
        assert_eq!(
            copy_source_locale(&map, Locale::EnUs, Locale::EnUs, &tabs),
            None
        );
        // Never offers overwriting an already-filled active tab.
        map.insert(Locale::DeDe, "Bauteil".into());
        assert_eq!(
            copy_source_locale(&map, Locale::DeDe, Locale::EnUs, &tabs),
            None
        );
        // Ignores a default locale outside the configured tab list.
        map.remove(&Locale::DeDe);
        assert_eq!(
            copy_source_locale(&map, Locale::DeDe, Locale::JaJp, &tabs),
            None
        );
    }
}
