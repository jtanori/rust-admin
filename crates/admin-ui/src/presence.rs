//! Collaborative presence indicators.

use admin_core::RecordLock;
use leptos::prelude::*;

#[component]
pub fn RowLockBadge(
    #[prop(into)] lock: Signal<Option<RecordLock>>,
    #[prop(into)] current_user_id: Signal<String>,
) -> impl IntoView {
    view! {
        {move || match lock.get() {
            Some(lock) if lock.holder_id != current_user_id.get() => {
                let holder_name = lock.holder_name.clone();
                let holder_role = lock.holder_role.clone();
                let title = format!("Locked by {holder_name} ({holder_role})");
                view! {
                    <span
                        class="inline-flex animate-pulse items-center gap-1.5 rounded-full border border-amber-500/30 bg-amber-500/15 px-2 py-0.5 text-[11px] font-medium text-amber-600 dark:text-amber-300"
                        title=title
                    >
                        <span>"🔒"</span>
                        <span>{holder_name}</span>
                    </span>
                }.into_any()
            }
            Some(_) => view! {
                <span class="inline-flex items-center gap-1 rounded-full border border-indigo-500/30 bg-indigo-500/15 px-2 py-0.5 font-mono text-[10px] text-indigo-600 dark:text-indigo-300">
                    "✎ Editing (You)"
                </span>
            }.into_any(),
            None => view! { <span class="hidden" /> }.into_any(),
        }}
    }
}
