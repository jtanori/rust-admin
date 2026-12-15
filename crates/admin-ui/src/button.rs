use leptos::prelude::*;

use crate::utils::FOCUS_RING;

#[derive(Default, Copy, Clone, PartialEq, Eq)]
pub enum ButtonVariant {
    #[default]
    Primary,
    Secondary,
    Outline,
    Ghost,
    Destructive,
    Link,
}

#[derive(Default, Copy, Clone, PartialEq, Eq)]
pub enum ButtonSize {
    Sm,
    #[default]
    Md,
    Lg,
    Icon,
}

#[component]
pub fn Button(
    #[prop(optional, default = ButtonVariant::Primary)] variant: ButtonVariant,
    #[prop(optional, default = ButtonSize::Md)] size: ButtonSize,
    #[prop(into, optional)] class: String,
    #[prop(into, optional)] on_click: Option<Callback<()>>,
    #[prop(into, optional)] disabled: Option<Signal<bool>>,
    #[prop(into, optional)] title: Option<String>,
    #[prop(optional, default = "button")] kind: &'static str,
    #[prop(optional)] node_ref: NodeRef<leptos::html::Button>,
    children: Children,
) -> impl IntoView {
    let base = format!(
        "inline-flex items-center justify-center gap-1.5 rounded-md font-medium transition-colors select-none cursor-pointer disabled:pointer-events-none disabled:opacity-50 {FOCUS_RING}"
    );

    let variant_classes = match variant {
        ButtonVariant::Primary => {
            "bg-zinc-900 text-zinc-50 shadow-xs hover:bg-zinc-800 dark:bg-zinc-50 dark:text-zinc-900 dark:hover:bg-zinc-200"
        }
        ButtonVariant::Secondary => {
            "bg-zinc-100 text-zinc-900 hover:bg-zinc-200 dark:bg-zinc-800 dark:text-zinc-50 dark:hover:bg-zinc-700"
        }
        ButtonVariant::Outline => {
            "border border-zinc-200 bg-white text-zinc-900 hover:bg-zinc-100 dark:border-zinc-800 dark:bg-transparent dark:text-zinc-100 dark:hover:bg-zinc-800"
        }
        ButtonVariant::Ghost => {
            "text-zinc-900 hover:bg-zinc-100 dark:text-zinc-100 dark:hover:bg-zinc-800"
        }
        ButtonVariant::Destructive => "bg-rose-600 text-white hover:bg-rose-700 shadow-xs",
        ButtonVariant::Link => "text-zinc-900 underline underline-offset-4 hover:text-zinc-600 dark:text-zinc-100",
    };

    let size_classes = match size {
        ButtonSize::Sm => "h-8 px-3 text-xs",
        ButtonSize::Md => "h-9 px-4 text-sm",
        ButtonSize::Lg => "h-10 px-5 text-sm",
        ButtonSize::Icon => "h-8 w-8 p-0",
    };

    let full_class = format!("{base} {variant_classes} {size_classes} {class}");
    let disabled_signal =
        Signal::derive(move || disabled.map(|signal| signal.get()).unwrap_or(false));

    view! {
        <button
            node_ref=node_ref
            type=kind
            class=full_class
            title=title
            disabled=disabled_signal
            on:click=move |_| {
                if disabled_signal.get() {
                    return;
                }
                if let Some(handler) = on_click {
                    handler.run(());
                }
            }
        >
            {children()}
        </button>
    }
}
