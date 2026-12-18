use leptos::prelude::*;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::utils::FOCUS_RING;

static CONTROL_ID_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Generates a unique, process-wide DOM element ID using `prefix`.
pub fn next_control_id(prefix: &str) -> String {
    format!(
        "{prefix}-{}",
        CONTROL_ID_COUNTER.fetch_add(1, Ordering::Relaxed)
    )
}

#[component]
pub fn Input(
    #[prop(into, optional)] value: Option<Signal<String>>,
    #[prop(into, optional)] on_input: Option<Callback<String>>,
    #[prop(into, optional)] on_blur: Option<Callback<()>>,
    #[prop(into, optional)] on_keydown: Option<Callback<web_sys::KeyboardEvent>>,
    #[prop(into, optional)] placeholder: Option<String>,
    #[prop(into, optional)] input_type: Option<String>,
    #[prop(into, optional)] step: Option<String>,
    #[prop(into, optional)] has_error: Option<Signal<bool>>,
    #[prop(into, optional)] id: Option<String>,
    #[prop(into, optional)] aria_label: Option<Signal<String>>,
    #[prop(into, optional)] described_by: Option<String>,
    #[prop(into, optional)] class: String,
    #[prop(into, optional)] disabled: Option<Signal<bool>>,
    #[prop(optional)] readonly: bool,
) -> impl IntoView {
    let base = format!(
        "flex h-9 w-full rounded-[var(--ra-radius)] border bg-panel px-3 py-1 text-sm shadow-xs transition-colors file:border-0 file:bg-transparent file:text-sm file:font-medium placeholder:text-subtle disabled:cursor-not-allowed disabled:opacity-50 {FOCUS_RING}"
    );

    let has_error_for_class = has_error;
    let class_for_input = class.clone();

    view! {
        <input
            id=id
            type=input_type.unwrap_or_else(|| "text".to_string())
            step=step
            aria-label=move || aria_label.map(|signal| signal.get())
            aria-invalid=move || {
                has_error
                    .map(|signal| signal.get())
                    .unwrap_or(false)
                    .then_some("true")
            }
            aria-describedby=move || {
                has_error
                    .map(|signal| signal.get())
                    .unwrap_or(false)
                    .then(|| described_by.clone())
                    .flatten()
            }
            class=move || {
                let border = if has_error_for_class.map(|signal| signal.get()).unwrap_or(false) {
                    "border-danger text-danger-text placeholder:text-danger/60 focus-visible:ring-danger"
                } else {
                    "border-line text-ink"
                };
                format!("{base} {border} {class_for_input}")
            }
            placeholder=placeholder.unwrap_or_default()
            prop:value=move || value.map(|signal| signal.get()).unwrap_or_default()
            disabled=move || disabled.map(|signal| signal.get()).unwrap_or(false)
            readonly=readonly
            on:input=move |event| {
                if let Some(handler) = on_input {
                    handler.run(event_target_value(&event));
                }
            }
            on:blur=move |_| {
                if let Some(handler) = on_blur {
                    handler.run(());
                }
            }
            on:keydown=move |event| {
                if let Some(handler) = on_keydown {
                    handler.run(event);
                }
            }
        />
    }
}

#[component]
pub fn Textarea(
    #[prop(into, optional)] value: Option<Signal<String>>,
    #[prop(into, optional)] on_input: Option<Callback<String>>,
    #[prop(into, optional)] on_blur: Option<Callback<()>>,
    #[prop(into, optional)] placeholder: Option<String>,
    #[prop(into, optional)] rows: Option<u32>,
    #[prop(into, optional)] has_error: Option<Signal<bool>>,
    #[prop(into, optional)] id: Option<String>,
    #[prop(into, optional)] described_by: Option<String>,
    #[prop(into, optional)] class: String,
) -> impl IntoView {
    let base = format!(
        "flex w-full rounded-[var(--ra-radius)] border bg-panel px-3 py-2 text-sm shadow-xs placeholder:text-subtle {FOCUS_RING}"
    );
    let has_error_for_class = has_error;
    let class_for_textarea = class.clone();
    view! {
        <textarea
            id=id
            rows=rows.unwrap_or(3)
            aria-invalid=move || {
                has_error
                    .map(|signal| signal.get())
                    .unwrap_or(false)
                    .then_some("true")
            }
            aria-describedby=move || {
                has_error
                    .map(|signal| signal.get())
                    .unwrap_or(false)
                    .then(|| described_by.clone())
                    .flatten()
            }
            class=move || {
                let border = if has_error_for_class.map(|signal| signal.get()).unwrap_or(false) {
                    "border-danger text-danger-text placeholder:text-danger/60 focus-visible:ring-danger"
                } else {
                    "border-line text-ink"
                };
                format!("{base} {border} {class_for_textarea}")
            }
            placeholder=placeholder.unwrap_or_default()
            prop:value=move || value.map(|signal| signal.get()).unwrap_or_default()
            on:input=move |event| {
                if let Some(handler) = on_input {
                    handler.run(event_target_value(&event));
                }
            }
            on:blur=move |_| {
                if let Some(handler) = on_blur {
                    handler.run(());
                }
            }
        ></textarea>
    }
}

/// Parses a loose boolean/nullable string (`""`, `"null"`, `"none"`, `"unset"`
/// → `None`; `"true"`, `"1"`, `"yes"`, `"on"` → `Some(true)`; `"false"`, `"0"`,
/// `"no"`, `"off"` → `Some(false)`).
pub fn parse_nullable_bool(raw: &str) -> Result<Option<bool>, &'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "" | "null" | "none" | "unset" => Ok(None),
        "true" | "1" | "yes" | "on" => Ok(Some(true)),
        "false" | "0" | "no" | "off" => Ok(Some(false)),
        _ => Err("expected a boolean or empty value"),
    }
}

/// Normalizes a 3- or 6-digit hex color string (with or without a leading `#`)
/// to lowercase `#rrggbb`.
pub fn normalize_hex_color(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let hex = trimmed.strip_prefix('#').unwrap_or(trimmed);
    if !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    match hex.len() {
        3 => {
            let mut out = String::with_capacity(7);
            out.push('#');
            for byte in hex.bytes() {
                let ch = byte.to_ascii_lowercase() as char;
                out.push(ch);
                out.push(ch);
            }
            Some(out)
        }
        6 => Some(format!("#{}", hex.to_ascii_lowercase())),
        _ => None,
    }
}

/// Accessible boolean toggle switch (`role="switch"`).
#[component]
pub fn Switch(
    #[prop(into, optional)] checked: Option<Signal<bool>>,
    #[prop(into, optional)] on_change: Option<Callback<bool>>,
    #[prop(into, optional)] on_blur: Option<Callback<()>>,
    #[prop(into, optional)] label: Option<String>,
    #[prop(into, optional)] aria_label: Option<String>,
    #[prop(into, optional)] id: Option<String>,
    #[prop(into, optional)] described_by: Option<String>,
    #[prop(into, optional)] has_error: Option<Signal<bool>>,
    #[prop(into, optional)] disabled: Option<Signal<bool>>,
    #[prop(into, optional)] class: String,
) -> impl IntoView {
    let is_checked = move || checked.map(|signal| signal.get()).unwrap_or(false);
    let is_disabled = move || disabled.map(|signal| signal.get()).unwrap_or(false);
    let button_id = if label.is_some() {
        Some(id.unwrap_or_else(|| next_control_id("ra-switch")))
    } else {
        id
    };
    let label_for = button_id.clone();

    view! {
        <div class=format!("inline-flex items-center gap-2.5 {class}")>
            <button
                id=button_id
                type="button"
                role="switch"
                aria-checked=move || if is_checked() { "true" } else { "false" }
                aria-invalid=move || {
                    has_error
                        .map(|signal| signal.get())
                        .unwrap_or(false)
                        .then_some("true")
                }
                aria-describedby=move || {
                    has_error
                        .map(|signal| signal.get())
                        .unwrap_or(false)
                        .then(|| described_by.clone())
                        .flatten()
                }
                aria-label=aria_label
                disabled=is_disabled
                class=move || {
                    let track = if is_checked() {
                        "bg-accent"
                    } else {
                        "bg-line"
                    };
                    format!(
                        "relative inline-flex h-5 w-9 shrink-0 cursor-pointer items-center rounded-full border-2 border-transparent transition-colors disabled:cursor-not-allowed disabled:opacity-50 {track} {FOCUS_RING}"
                    )
                }
                on:click=move |_| {
                    if disabled.map(|signal| signal.get_untracked()).unwrap_or(false) {
                        return;
                    }
                    if let Some(handler) = on_change {
                        let current = checked.map(|signal| signal.get_untracked()).unwrap_or(false);
                        handler.run(!current);
                    }
                }
                on:blur=move |_| {
                    if let Some(handler) = on_blur {
                        handler.run(());
                    }
                }
            >
                <span class=move || {
                    let offset = if is_checked() {
                        "translate-x-4"
                    } else {
                        "translate-x-0"
                    };
                    format!(
                        "pointer-events-none block h-4 w-4 rounded-full bg-white shadow-sm transition-transform {offset}"
                    )
                }></span>
            </button>
            {label.map(|text| view! {
                <label
                    for=label_for
                    class="cursor-pointer select-none text-sm text-ink"
                >
                    {text}
                </label>
            })}
        </div>
    }
}

/// Tri-state segmented control for `Option<bool>` (`None` / `Some(true)` / `Some(false)`).
#[component]
pub fn NullableBooleanInput(
    #[prop(into, optional)] value: Option<Signal<Option<bool>>>,
    #[prop(into, optional)] on_change: Option<Callback<Option<bool>>>,
    #[prop(into, optional)] on_blur: Option<Callback<()>>,
    #[prop(into, optional)] any_label: Option<String>,
    #[prop(into, optional)] true_label: Option<String>,
    #[prop(into, optional)] false_label: Option<String>,
    #[prop(into, optional)] aria_label: Option<String>,
    #[prop(into, optional)] aria_labelledby: Option<String>,
    #[prop(into, optional)] described_by: Option<String>,
    #[prop(into, optional)] id: Option<String>,
    #[prop(into, optional)] has_error: Option<Signal<bool>>,
    #[prop(into, optional)] disabled: Option<Signal<bool>>,
    #[prop(into, optional)] class: String,
) -> impl IntoView {
    let options = [
        (None, any_label.unwrap_or_else(|| "Unset".to_string())),
        (Some(true), true_label.unwrap_or_else(|| "Yes".to_string())),
        (Some(false), false_label.unwrap_or_else(|| "No".to_string())),
    ];
    let is_disabled = move || disabled.map(|signal| signal.get()).unwrap_or(false);
    let fallback_aria_label = if aria_labelledby.is_some() {
        aria_label
    } else {
        Some(aria_label.unwrap_or_else(|| "Nullable boolean choice".to_string()))
    };

    view! {
        <div
            id=id
            role="group"
            aria-label=fallback_aria_label
            aria-labelledby=aria_labelledby
            aria-invalid=move || {
                has_error
                    .map(|signal| signal.get())
                    .unwrap_or(false)
                    .then_some("true")
            }
            aria-describedby=move || {
                has_error
                    .map(|signal| signal.get())
                    .unwrap_or(false)
                    .then(|| described_by.clone())
                    .flatten()
            }
            class=move || {
                let border = if has_error.map(|signal| signal.get()).unwrap_or(false) {
                    "border-danger"
                } else {
                    "border-line"
                };
                format!(
                    "inline-flex h-9 w-full overflow-hidden rounded-[var(--ra-radius)] border bg-surface p-0.5 text-xs {border} {class}"
                )
            }
        >
            {options
                .into_iter()
                .map(|(candidate, text)| {
                    view! {
                        <button
                            type="button"
                            disabled=is_disabled
                            aria-pressed=move || {
                                let active = value
                                    .map(|signal| signal.get() == candidate)
                                    .unwrap_or(candidate.is_none());
                                if active { "true" } else { "false" }
                            }
                            class=move || {
                                let active = value
                                    .map(|signal| signal.get() == candidate)
                                    .unwrap_or(candidate.is_none());
                                let state = if active {
                                    "bg-panel font-medium text-ink shadow-sm"
                                } else {
                                    "text-subtle hover:text-ink"
                                };
                                format!(
                                    "flex-1 cursor-pointer rounded px-2.5 transition-colors disabled:cursor-not-allowed disabled:opacity-50 {state} {FOCUS_RING}"
                                )
                            }
                            on:click=move |_| {
                                if disabled.map(|signal| signal.get_untracked()).unwrap_or(false) {
                                    return;
                                }
                                if let Some(handler) = on_change {
                                    handler.run(candidate);
                                }
                            }
                            on:blur=move |_| {
                                if let Some(handler) = on_blur {
                                    handler.run(());
                                }
                            }
                        >
                            {text}
                        </button>
                    }
                })
                .collect_view()}
        </div>
    }
}

#[allow(clippy::too_many_arguments)]
fn temporal_input(
    kind: &'static str,
    clear_aria_label: &'static str,
    value: Option<Signal<String>>,
    on_change: Option<Callback<String>>,
    on_blur: Option<Callback<()>>,
    min: Option<String>,
    max: Option<String>,
    step: Option<String>,
    clearable: bool,
    has_error: Option<Signal<bool>>,
    id: Option<String>,
    described_by: Option<String>,
    disabled: Option<Signal<bool>>,
    readonly: bool,
    class: String,
) -> impl IntoView {
    let is_disabled = move || disabled.map(|signal| signal.get()).unwrap_or(false);
    let can_clear = move || {
        clearable
            && !readonly
            && !is_disabled()
            && value.is_some_and(|signal| signal.with(|raw| !raw.is_empty()))
    };

    view! {
        <div class=format!("flex items-center gap-1.5 {class}")>
            <input
                id=id
                type=kind
                min=min
                max=max
                step=step
                aria-invalid=move || {
                    has_error
                        .map(|signal| signal.get())
                        .unwrap_or(false)
                        .then_some("true")
                }
                aria-describedby=move || {
                    has_error
                        .map(|signal| signal.get())
                        .unwrap_or(false)
                        .then(|| described_by.clone())
                        .flatten()
                }
                prop:value=move || value.map(|signal| signal.get()).unwrap_or_default()
                disabled=is_disabled
                readonly=readonly
                class=move || {
                    let border = if has_error.map(|signal| signal.get()).unwrap_or(false) {
                        "border-danger text-danger-text focus-visible:ring-danger"
                    } else {
                        "border-line text-ink"
                    };
                    format!(
                        "flex h-9 w-full rounded-[var(--ra-radius)] border bg-panel px-3 py-1 text-sm shadow-sm transition-colors disabled:cursor-not-allowed disabled:opacity-50 {border} {FOCUS_RING}"
                    )
                }
                on:input=move |event| {
                    if let Some(handler) = on_change {
                        handler.run(event_target_value(&event));
                    }
                }
                on:blur=move |_| {
                    if let Some(handler) = on_blur {
                        handler.run(());
                    }
                }
            />
            {move || {
                can_clear().then(|| view! {
                    <button
                        type="button"
                        aria-label=clear_aria_label
                        title="Clear"
                        class=format!(
                            "flex h-9 w-8 shrink-0 cursor-pointer items-center justify-center rounded-[var(--ra-radius)] border border-line text-xs text-subtle hover:text-ink {FOCUS_RING}"
                        )
                        on:click=move |_| {
                            if let Some(handler) = on_change {
                                handler.run(String::new());
                            }
                        }
                    >
                        "×"
                    </button>
                })
            }}
        </div>
    }
}

/// Native ISO date picker (`YYYY-MM-DD`).
#[component]
pub fn DatePicker(
    #[prop(into, optional)] value: Option<Signal<String>>,
    #[prop(into, optional)] on_change: Option<Callback<String>>,
    #[prop(into, optional)] on_blur: Option<Callback<()>>,
    #[prop(into, optional)] min: Option<String>,
    #[prop(into, optional)] max: Option<String>,
    #[prop(default = true)] clearable: bool,
    #[prop(into, optional)] has_error: Option<Signal<bool>>,
    #[prop(into, optional)] id: Option<String>,
    #[prop(into, optional)] described_by: Option<String>,
    #[prop(into, optional)] disabled: Option<Signal<bool>>,
    #[prop(optional)] readonly: bool,
    #[prop(into, optional)] class: String,
) -> impl IntoView {
    temporal_input(
        "date",
        "Clear date",
        value,
        on_change,
        on_blur,
        min,
        max,
        None,
        clearable,
        has_error,
        id,
        described_by,
        disabled,
        readonly,
        class,
    )
}

/// Native time picker (`HH:MM` or `HH:MM:SS`).
#[component]
pub fn TimePicker(
    #[prop(into, optional)] value: Option<Signal<String>>,
    #[prop(into, optional)] on_change: Option<Callback<String>>,
    #[prop(into, optional)] on_blur: Option<Callback<()>>,
    #[prop(into, optional)] min: Option<String>,
    #[prop(into, optional)] max: Option<String>,
    #[prop(into, optional)] step: Option<String>,
    #[prop(default = true)] clearable: bool,
    #[prop(into, optional)] has_error: Option<Signal<bool>>,
    #[prop(into, optional)] id: Option<String>,
    #[prop(into, optional)] described_by: Option<String>,
    #[prop(into, optional)] disabled: Option<Signal<bool>>,
    #[prop(optional)] readonly: bool,
    #[prop(into, optional)] class: String,
) -> impl IntoView {
    temporal_input(
        "time",
        "Clear time",
        value,
        on_change,
        on_blur,
        min,
        max,
        step,
        clearable,
        has_error,
        id,
        described_by,
        disabled,
        readonly,
        class,
    )
}

/// Native local date-and-time picker (`YYYY-MM-DDTHH:MM` or `YYYY-MM-DDTHH:MM:SS`).
#[component]
pub fn DateTimePicker(
    #[prop(into, optional)] value: Option<Signal<String>>,
    #[prop(into, optional)] on_change: Option<Callback<String>>,
    #[prop(into, optional)] on_blur: Option<Callback<()>>,
    #[prop(into, optional)] min: Option<String>,
    #[prop(into, optional)] max: Option<String>,
    #[prop(into, optional)] step: Option<String>,
    #[prop(default = true)] clearable: bool,
    #[prop(into, optional)] has_error: Option<Signal<bool>>,
    #[prop(into, optional)] id: Option<String>,
    #[prop(into, optional)] described_by: Option<String>,
    #[prop(into, optional)] disabled: Option<Signal<bool>>,
    #[prop(optional)] readonly: bool,
    #[prop(into, optional)] class: String,
) -> impl IntoView {
    temporal_input(
        "datetime-local",
        "Clear date and time",
        value,
        on_change,
        on_blur,
        min,
        max,
        step,
        clearable,
        has_error,
        id,
        described_by,
        disabled,
        readonly,
        class,
    )
}

/// Synchronized native color swatch and hex text input (`#rrggbb`).
///
/// While typing an incomplete hex string, the text draft is preserved locally
/// and `on_change` is emitted once it parses via [`normalize_hex_color`] (or
/// when cleared with `clearable = true`). Invalid drafts revert to the last
/// external value on blur.
#[component]
pub fn ColorPicker(
    #[prop(into, optional)] value: Option<Signal<String>>,
    #[prop(into, optional)] on_change: Option<Callback<String>>,
    #[prop(into, optional)] on_blur: Option<Callback<()>>,
    #[prop(into, optional)] presets: Option<Vec<String>>,
    #[prop(default = true)] clearable: bool,
    #[prop(into, optional)] placeholder: Option<String>,
    #[prop(into, optional)] has_error: Option<Signal<bool>>,
    #[prop(into, optional)] id: Option<String>,
    #[prop(into, optional)] described_by: Option<String>,
    #[prop(into, optional)] disabled: Option<Signal<bool>>,
    #[prop(into, optional)] class: String,
) -> impl IntoView {
    let initial = value
        .map(|signal| signal.get_untracked())
        .unwrap_or_default();
    let draft = RwSignal::new(initial);
    let is_disabled = move || disabled.map(|signal| signal.get()).unwrap_or(false);
    let draft_error_id = StoredValue::new(id.as_ref().map_or_else(
        || next_control_id("ra-color-err"),
        |base| format!("{base}-hex-error"),
    ));
    let invalid_draft = Memo::new(move |_| {
        draft.with(|current| !current.trim().is_empty() && normalize_hex_color(current).is_none())
    });

    Effect::new(move |_| {
        if let Some(signal) = value {
            let external = signal.get();
            let matches_draft = draft.with_untracked(|current| {
                current == &external
                    || normalize_hex_color(&external).is_some_and(|norm| {
                        normalize_hex_color(current).as_deref() == Some(norm.as_str())
                    })
            });
            if !matches_draft {
                draft.set(external);
            }
        }
    });

    let swatch_value =
        move || normalize_hex_color(&draft.get()).unwrap_or_else(|| "#000000".to_string());
    let can_clear =
        move || clearable && !is_disabled() && draft.with(|current| !current.trim().is_empty());

    let preset_swatches: Vec<String> = presets
        .unwrap_or_default()
        .into_iter()
        .filter_map(|raw| normalize_hex_color(&raw))
        .collect();

    view! {
        <div class=format!("flex flex-col gap-1.5 {class}")>
            <div class="flex items-center gap-2">
                <input
                    type="color"
                    aria-label="Choose color"
                    disabled=is_disabled
                    prop:value=swatch_value
                    class=format!(
                        "h-9 w-10 shrink-0 cursor-pointer rounded-[var(--ra-radius)] border border-line bg-panel p-0.5 disabled:cursor-not-allowed disabled:opacity-50 {FOCUS_RING}"
                    )
                    on:input=move |event| {
                        let picked = event_target_value(&event);
                        if let Some(normalized) = normalize_hex_color(&picked) {
                            draft.set(normalized.clone());
                            if let Some(handler) = on_change {
                                handler.run(normalized);
                            }
                        }
                    }
                />
                <input
                    id=id
                    type="text"
                    placeholder=placeholder.unwrap_or_else(|| "#6366f1".to_string())
                    disabled=is_disabled
                    aria-invalid=move || {
                        (has_error.map(|signal| signal.get()).unwrap_or(false)
                            || invalid_draft.get())
                        .then_some("true")
                    }
                    aria-describedby=move || {
                        let mut ids = Vec::new();
                        if has_error.map(|signal| signal.get()).unwrap_or(false) {
                            if let Some(ext) = described_by.as_ref() {
                                ids.push(ext.as_str());
                            }
                        }
                        let local_id = draft_error_id.get_value();
                        if invalid_draft.get() {
                            ids.push(local_id.as_str());
                        }
                        (!ids.is_empty()).then(|| ids.join(" "))
                    }
                    prop:value=move || draft.get()
                    class=move || {
                        let border = if has_error.map(|signal| signal.get()).unwrap_or(false)
                            || invalid_draft.get()
                        {
                            "border-danger text-danger-text focus-visible:ring-danger"
                        } else {
                            "border-line text-ink"
                        };
                        format!(
                            "flex h-9 w-full rounded-[var(--ra-radius)] border bg-panel px-3 py-1 font-mono text-sm shadow-sm transition-colors placeholder:text-subtle disabled:cursor-not-allowed disabled:opacity-50 {border} {FOCUS_RING}"
                        )
                    }
                    on:input=move |event| {
                        let raw = event_target_value(&event);
                        if let Some(normalized) = normalize_hex_color(&raw) {
                            draft.set(raw);
                            if let Some(handler) = on_change {
                                handler.run(normalized);
                            }
                        } else {
                            let is_empty = raw.trim().is_empty();
                            draft.set(raw);
                            if is_empty && clearable {
                                if let Some(handler) = on_change {
                                    handler.run(String::new());
                                }
                            }
                        }
                    }
                    on:blur=move |_| {
                        let current = draft.get_untracked();
                        if let Some(normalized) = normalize_hex_color(&current) {
                            draft.set(normalized);
                        } else if !current.trim().is_empty() || !clearable {
                            let fallback =
                                value.map(|signal| signal.get_untracked()).unwrap_or_default();
                            draft.set(fallback);
                        }
                        if let Some(handler) = on_blur {
                            handler.run(());
                        }
                    }
                />
                {move || {
                    can_clear().then(|| view! {
                        <button
                            type="button"
                            aria-label="Clear color"
                            title="Clear"
                            class=format!(
                                "flex h-9 w-8 shrink-0 cursor-pointer items-center justify-center rounded-[var(--ra-radius)] border border-line text-xs text-subtle hover:text-ink {FOCUS_RING}"
                            )
                            on:click=move |_| {
                                draft.set(String::new());
                                if let Some(handler) = on_change {
                                    handler.run(String::new());
                                }
                            }
                        >
                            "×"
                        </button>
                    })
                }}
            </div>

            {move || {
                invalid_draft.get().then(|| {
                    view! {
                        <p
                            id=draft_error_id.get_value()
                            class="text-[11px] font-medium text-danger-text"
                        >
                            "Enter a 3- or 6-digit hex color (e.g. #6366f1)."
                        </p>
                    }
                })
            }}

            {(!preset_swatches.is_empty()).then(|| view! {
                <div class="flex flex-wrap gap-1.5">
                    {preset_swatches
                        .into_iter()
                        .map(|swatch| {
                            let for_style = swatch.clone();
                            let for_label = format!("Select color {swatch}");
                            view! {
                                <button
                                    type="button"
                                    aria-label=for_label
                                    title=swatch.clone()
                                    disabled=is_disabled
                                    style=format!("background-color: {for_style};")
                                    class=format!(
                                        "h-5 w-5 cursor-pointer rounded border border-black/15 transition-transform hover:scale-110 disabled:cursor-not-allowed disabled:opacity-40 dark:border-white/20 {FOCUS_RING}"
                                    )
                                    on:click=move |_| {
                                        draft.set(swatch.clone());
                                        if let Some(handler) = on_change {
                                            handler.run(swatch.clone());
                                        }
                                    }
                                ></button>
                            }
                        })
                        .collect_view()}
                </div>
            })}
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::{normalize_hex_color, parse_nullable_bool};

    #[test]
    fn parse_nullable_bool_accepts_known_tokens() {
        for raw in ["", "  ", "null", "NONE", "Unset"] {
            assert_eq!(parse_nullable_bool(raw), Ok(None), "raw={raw:?}");
        }
        for raw in ["true", "TRUE", "1", "yes", "on"] {
            assert_eq!(parse_nullable_bool(raw), Ok(Some(true)), "raw={raw:?}");
        }
        for raw in ["false", "False", "0", "no", "off"] {
            assert_eq!(parse_nullable_bool(raw), Ok(Some(false)), "raw={raw:?}");
        }
        assert!(parse_nullable_bool("maybe").is_err());
    }

    #[test]
    fn normalize_hex_color_expands_short_and_rejects_invalid() {
        assert_eq!(normalize_hex_color("#ABC"), Some("#aabbcc".to_string()));
        assert_eq!(normalize_hex_color("f0a"), Some("#ff00aa".to_string()));
        assert_eq!(
            normalize_hex_color("  #6366F1 "),
            Some("#6366f1".to_string())
        );
        assert_eq!(normalize_hex_color("00ff88"), Some("#00ff88".to_string()));
        assert_eq!(normalize_hex_color(""), None);
        assert_eq!(normalize_hex_color("#12"), None);
        assert_eq!(normalize_hex_color("#1234"), None);
        assert_eq!(normalize_hex_color("#1234567"), None);
        assert_eq!(normalize_hex_color("#gggggg"), None);
    }
}
