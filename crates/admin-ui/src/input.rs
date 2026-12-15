use leptos::prelude::*;

use crate::utils::FOCUS_RING;

#[component]
pub fn Input(
    #[prop(into, optional)] value: Option<Signal<String>>,
    #[prop(into, optional)] on_input: Option<Callback<String>>,
    #[prop(into, optional)] on_blur: Option<Callback<()>>,
    #[prop(into, optional)] on_keydown: Option<Callback<web_sys::KeyboardEvent>>,
    #[prop(into, optional)] placeholder: Option<String>,
    #[prop(into, optional)] input_type: Option<String>,
    #[prop(into, optional)] has_error: Option<Signal<bool>>,
    #[prop(into, optional)] id: Option<String>,
    #[prop(into, optional)] class: String,
    #[prop(into, optional)] disabled: Option<Signal<bool>>,
    #[prop(optional)] readonly: bool,
) -> impl IntoView {
    let base = format!(
        "flex h-9 w-full rounded-md border bg-white px-3 py-1 text-sm shadow-xs transition-colors file:border-0 file:bg-transparent file:text-sm file:font-medium placeholder:text-zinc-400 disabled:cursor-not-allowed disabled:opacity-50 dark:bg-zinc-950 {FOCUS_RING}"
    );

    let has_error_for_class = has_error;
    let class_for_input = class.clone();

    view! {
        <input
            id=id
            type=input_type.unwrap_or_else(|| "text".to_string())
            class=move || {
                let border = if has_error_for_class.map(|signal| signal.get()).unwrap_or(false) {
                    "border-rose-500 text-rose-900 placeholder:text-rose-300 focus-visible:ring-rose-500 dark:text-rose-100"
                } else {
                    "border-zinc-200 text-zinc-900 dark:border-zinc-800 dark:text-zinc-50"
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
    #[prop(into, optional)] placeholder: Option<String>,
    #[prop(into, optional)] rows: Option<u32>,
    #[prop(into, optional)] class: String,
) -> impl IntoView {
    view! {
        <textarea
            rows=rows.unwrap_or(3)
            class=format!(
                "flex w-full rounded-md border border-zinc-200 bg-white px-3 py-2 text-sm shadow-xs placeholder:text-zinc-400 dark:border-zinc-800 dark:bg-zinc-950 dark:text-zinc-50 {FOCUS_RING} {class}"
            )
            placeholder=placeholder.unwrap_or_default()
            prop:value=move || value.map(|signal| signal.get()).unwrap_or_default()
            on:input=move |event| {
                if let Some(handler) = on_input {
                    handler.run(event_target_value(&event));
                }
            }
        ></textarea>
    }
}
