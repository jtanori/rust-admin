use leptos::prelude::*;

#[component]
pub fn Label(
    #[prop(into, optional)] id: Option<String>,
    #[prop(into, optional)] class: String,
    #[prop(into, optional)] for_id: Option<String>,
    children: Children,
) -> impl IntoView {
    view! {
        <label
            id=id
            for=for_id
            class=format!(
                "text-[11px] font-semibold uppercase tracking-wider text-zinc-600 dark:text-zinc-400 select-none {class}"
            )
        >
            {children()}
        </label>
    }
}
