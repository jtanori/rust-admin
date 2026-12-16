use leptos::prelude::*;

#[component]
pub fn FormItem(#[prop(into, optional)] class: String, children: Children) -> impl IntoView {
    view! {
        <div class=format!("flex flex-col space-y-1.5 {class}")>
            {children()}
        </div>
    }
}

#[component]
pub fn FormMessage(
    #[prop(into)] error: Signal<Option<String>>,
    #[prop(into, optional)] id: Option<String>,
) -> impl IntoView {
    view! {
        {move || {
            let id = id.clone();
            error.get().map(|message| {
                view! {
                    <p
                        id=id
                        class="animate-in fade-in text-[11px] font-medium text-rose-500 dark:text-rose-400"
                    >
                        {message}
                    </p>
                }
            })
        }}
    }
}

#[component]
pub fn FormDescription(children: Children) -> impl IntoView {
    view! {
        <p class="text-[11px] text-zinc-400">{children()}</p>
    }
}

#[component]
pub fn FormSection(
    #[prop(into)] title: String,
    #[prop(into, optional)] description: Option<String>,
    children: Children,
) -> impl IntoView {
    view! {
        <div class="space-y-3 rounded-lg border border-zinc-200 p-4 dark:border-zinc-800">
            <div>
                <h4 class="text-xs font-semibold uppercase tracking-wider text-zinc-700 dark:text-zinc-300">
                    {title}
                </h4>
                {description.map(|description| view! {
                    <p class="mt-0.5 text-[11px] text-zinc-400">{description}</p>
                })}
            </div>
            {children()}
        </div>
    }
}
