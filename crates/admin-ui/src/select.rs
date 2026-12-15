use leptos::prelude::*;

use crate::utils::FOCUS_RING;

#[derive(Clone, PartialEq, Eq)]
pub struct SelectOption {
    pub value: String,
    pub label: String,
}

impl SelectOption {
    pub fn new(value: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            label: label.into(),
        }
    }

    pub fn from_options(values: &[&'static str]) -> Vec<Self> {
        values
            .iter()
            .map(|value| Self::new(*value, *value))
            .collect()
    }
}

#[component]
pub fn Select(
    #[prop(into, optional)] value: Option<Signal<String>>,
    #[prop(into, optional)] on_change: Option<Callback<String>>,
    #[prop(into, optional)] on_blur: Option<Callback<()>>,
    #[prop(into, optional)] options: Option<Vec<SelectOption>>,
    #[prop(into, optional)] has_error: Option<Signal<bool>>,
    #[prop(into, optional)] id: Option<String>,
    #[prop(into, optional)] class: String,
) -> impl IntoView {
    let base = format!(
        "flex h-9 w-full rounded-md border bg-white px-3 py-1 text-sm shadow-xs transition-colors disabled:cursor-not-allowed disabled:opacity-50 dark:bg-zinc-950 dark:text-zinc-50 {FOCUS_RING}"
    );

    let options = options.unwrap_or_default();
    let class_for_select = class.clone();
    let value_for_options = value;

    view! {
        <select
            id=id
            class=move || {
                let border = if has_error.map(|signal| signal.get()).unwrap_or(false) {
                    "border-rose-500 focus-visible:ring-rose-500 text-rose-900 dark:text-rose-100"
                } else {
                    "border-zinc-200 dark:border-zinc-800 text-zinc-900"
                };
                format!("{base} {border} {class_for_select}")
            }
            prop:value=move || value.map(|signal| signal.get()).unwrap_or_default()
            on:change=move |event| {
                if let Some(handler) = on_change {
                    handler.run(event_target_value(&event));
                }
            }
            on:blur=move |_| {
                if let Some(handler) = on_blur {
                    handler.run(());
                }
            }
        >
            {options
                .into_iter()
                .map(|option| {
                    let option_value = option.value.clone();
                    let selected_value = option_value.clone();
                    view! {
                        <option
                            value=option_value
                            selected=move || {
                                value_for_options
                                    .map(|signal| signal.get() == selected_value)
                                    .unwrap_or(false)
                            }
                        >
                            {option.label}
                        </option>
                    }
                })
                .collect_view()}
        </select>
    }
}

/// Inline checkbox with label, used by bulk selection toolbars.
#[component]
pub fn Checkbox(
    #[prop(into, optional)] checked: Option<Signal<bool>>,
    #[prop(into, optional)] on_change: Option<Callback<bool>>,
    #[prop(into, optional)] class: String,
    #[prop(into, optional)] title: Option<String>,
) -> impl IntoView {
    view! {
        <input
            type="checkbox"
            class=format!("h-3.5 w-3.5 rounded border-zinc-300 text-zinc-900 accent-zinc-900 cursor-pointer dark:border-zinc-600 {class}")
            title=title
            prop:checked=move || checked.map(|signal| signal.get()).unwrap_or(false)
            on:change=move |event| {
                if let Some(handler) = on_change {
                    handler.run(event_target_checked(&event));
                }
            }
        />
    }
}
