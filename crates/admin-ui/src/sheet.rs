use leptos::prelude::*;

/// A right-hand slide-over drawer (shadcn `Sheet`).
///
/// Children are `ChildrenFn` because the panel re-renders whenever `is_open`
/// changes.
#[component]
pub fn Sheet(
    #[prop(into)] is_open: Signal<bool>,
    on_close: Callback<()>,
    #[prop(into)] title: String,
    #[prop(into, optional)] description: Option<String>,
    #[prop(into, optional)] width_class: Option<String>,
    children: ChildrenFn,
) -> impl IntoView {
    let width = width_class.unwrap_or_else(|| "max-w-xl".to_string());
    let close_on_escape = on_close;

    view! {
        {move || {
            if !is_open.get() {
                return view! { <span class="hidden" /> }.into_any();
            }

            let body = children.clone();
            let title = title.clone();
            let description = description.clone();
            let width = width.clone();

            view! {
                <div class="fixed inset-0 z-50 flex justify-end">
                    <div
                        class="animate-in fade-in fixed inset-0 bg-black/40 backdrop-blur-[2px]"
                        on:click=move |_| close_on_escape.run(())
                    ></div>

                    <div class=format!(
                        "animate-in slide-in-from-right relative z-50 flex h-full w-full {width} flex-col border-l border-zinc-200 bg-white shadow-2xl dark:border-zinc-800 dark:bg-zinc-950"
                    )>
                        <div class="flex items-start justify-between gap-4 border-b border-zinc-100 px-6 py-4 dark:border-zinc-900">
                            <div>
                                <h3 class="text-base font-bold tracking-tight text-zinc-900 dark:text-zinc-50">
                                    {title}
                                </h3>
                                {description.map(|description| view! {
                                    <p class="mt-0.5 text-xs text-zinc-500">{description}</p>
                                })}
                            </div>
                            <button
                                type="button"
                                class="cursor-pointer rounded-md p-1.5 text-zinc-400 transition-colors hover:bg-zinc-100 hover:text-zinc-700 dark:hover:bg-zinc-900 dark:hover:text-zinc-200"
                                title="Close (Esc)"
                                on:click=move |_| close_on_escape.run(())
                            >
                                "✕"
                            </button>
                        </div>

                        <div class="flex-1 overflow-y-auto px-6 py-4">
                            {body()}
                        </div>
                    </div>
                </div>
            }.into_any()
        }}
    }
}

/// A centered modal dialog.
#[component]
pub fn Dialog(
    #[prop(into)] is_open: Signal<bool>,
    on_close: Callback<()>,
    #[prop(into)] title: String,
    #[prop(into, optional)] description: Option<String>,
    children: ChildrenFn,
) -> impl IntoView {
    view! {
        {move || {
            if !is_open.get() {
                return view! { <span class="hidden" /> }.into_any();
            }

            let body = children.clone();
            let title = title.clone();
            let description = description.clone();

            view! {
                <div class="fixed inset-0 z-50 flex items-center justify-center p-4">
                    <div
                        class="animate-in fade-in fixed inset-0 bg-black/45 backdrop-blur-[2px]"
                        on:click=move |_| on_close.run(())
                    ></div>
                    <div class="animate-in zoom-in-95 relative z-50 w-full max-w-lg rounded-xl border border-zinc-200 bg-white p-6 shadow-2xl dark:border-zinc-800 dark:bg-zinc-950">
                        <div class="mb-4 flex items-start justify-between gap-4">
                            <div>
                                <h3 class="text-base font-bold tracking-tight">{title}</h3>
                                {description.map(|description| view! {
                                    <p class="mt-0.5 text-xs text-zinc-500">{description}</p>
                                })}
                            </div>
                            <button
                                type="button"
                                class="cursor-pointer rounded-md p-1 text-zinc-400 hover:bg-zinc-100 hover:text-zinc-700 dark:hover:bg-zinc-900"
                                on:click=move |_| on_close.run(())
                            >
                                "✕"
                            </button>
                        </div>
                        {body()}
                    </div>
                </div>
            }.into_any()
        }}
    }
}
