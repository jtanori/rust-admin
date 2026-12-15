//! Persistent saved views + the Linear-style filter bar.

use admin_core::SavedViewPreset;
use leptos::prelude::*;

use crate::input::Input;

fn local_storage() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok().flatten()
}

pub fn load_saved_views(storage_key: &str) -> Vec<SavedViewPreset> {
    let Some(storage) = local_storage() else {
        return SavedViewPreset::default_presets();
    };

    match storage.get_item(storage_key) {
        Ok(Some(raw)) => serde_json::from_str::<Vec<SavedViewPreset>>(&raw)
            .unwrap_or_else(|_| SavedViewPreset::default_presets()),
        _ => SavedViewPreset::default_presets(),
    }
}

pub fn persist_saved_views(storage_key: &str, views: &[SavedViewPreset]) {
    if let (Some(storage), Ok(json)) = (local_storage(), serde_json::to_string(views)) {
        let _ = storage.set_item(storage_key, &json);
    }
}

#[component]
pub fn SavedViewsBar(
    #[prop(into)] views: Signal<Vec<SavedViewPreset>>,
    #[prop(into)] active_query: Signal<String>,
    on_select_query: Callback<String>,
    on_save_current_view: Callback<String>,
    #[prop(into, optional)] on_delete_view: Option<Callback<String>>,
) -> impl IntoView {
    let (naming, set_naming) = signal(false);
    let (new_name, set_new_name) = signal(String::new());

    view! {
        <div class="flex flex-wrap items-center justify-between gap-2 border-b border-zinc-200 py-2 dark:border-zinc-800/80">
            <div class="flex items-center gap-1.5 overflow-x-auto">
                <button
                    type="button"
                    class=move || {
                        let base = "cursor-pointer whitespace-nowrap rounded-md px-2.5 py-1 text-xs font-medium transition-colors";
                        if active_query.get().trim().is_empty() {
                            format!("{base} border border-zinc-300 bg-zinc-100 text-zinc-900 dark:border-zinc-700 dark:bg-zinc-800 dark:text-white")
                        } else {
                            format!("{base} text-zinc-500 hover:bg-zinc-100 hover:text-zinc-900 dark:text-zinc-400 dark:hover:bg-zinc-900 dark:hover:text-zinc-200")
                        }
                    }
                    on:click=move |_| on_select_query.run(String::new())
                >
                    "All Records"
                </button>

                {move || {
                    views
                        .get()
                        .into_iter()
                        .map(|preset| {
                            let query = preset.query_dsl.clone();
                            let query_check = preset.query_dsl.clone();
                            let id = preset.id.clone();
                            view! {
                                <div class="flex items-center">
                                    <button
                                        type="button"
                                        class=move || {
                                            let base = "flex cursor-pointer items-center gap-1.5 whitespace-nowrap rounded-md px-2.5 py-1 text-xs font-medium transition-colors";
                                            if active_query.get().trim() == query_check.trim() {
                                                format!("{base} border border-indigo-500/40 bg-indigo-500/15 text-indigo-600 dark:text-indigo-300")
                                            } else {
                                                format!("{base} border border-transparent text-zinc-500 hover:bg-zinc-100 hover:text-zinc-900 dark:text-zinc-400 dark:hover:bg-zinc-900 dark:hover:text-zinc-200")
                                            }
                                        }
                                        on:click=move |_| on_select_query.run(query.clone())
                                    >
                                        <span>{preset.name.clone()}</span>
                                        {(!preset.query_dsl.is_empty()).then(|| view! {
                                            <span class="font-mono text-[10px] opacity-60">{preset.query_dsl.clone()}</span>
                                        })}
                                    </button>
                                    {on_delete_view.map(|delete| {
                                        let id = id.clone();
                                        view! {
                                            <button
                                                type="button"
                                                class="ml-0.5 cursor-pointer px-1 text-[10px] text-zinc-400 hover:text-rose-500"
                                                title="Delete view"
                                                on:click=move |_| delete.run(id.clone())
                                            >
                                                "✕"
                                            </button>
                                        }
                                    })}
                                </div>
                            }
                        })
                        .collect_view()
                }}
            </div>

            <div class="flex items-center gap-2">
                {move || {
                    if naming.get() {
                        view! {
                            <div class="flex items-center gap-1.5">
                                <Input
                                    placeholder="Preset name…".to_string()
                                    value=Signal::derive(move || new_name.get())
                                    on_input=Callback::new(move |value| set_new_name.set(value))
                                    class="!h-7 !w-40 !text-xs".to_string()
                                />
                                <button
                                    type="button"
                                    class="h-7 cursor-pointer rounded bg-indigo-600 px-2.5 text-xs font-medium text-white hover:bg-indigo-500"
                                    on:click=move |_| {
                                        let name = new_name.get_untracked();
                                        if !name.trim().is_empty() {
                                            on_save_current_view.run(name);
                                            set_new_name.set(String::new());
                                            set_naming.set(false);
                                        }
                                    }
                                >
                                    "Save"
                                </button>
                                <button
                                    type="button"
                                    class="h-7 cursor-pointer rounded px-2 text-xs text-zinc-400 hover:text-zinc-700 dark:hover:text-zinc-200"
                                    on:click=move |_| set_naming.set(false)
                                >
                                    "Cancel"
                                </button>
                            </div>
                        }.into_any()
                    } else if !active_query.get().trim().is_empty() {
                        view! {
                            <button
                                type="button"
                                class="h-7 cursor-pointer rounded-md border border-zinc-200 bg-zinc-50 px-2.5 text-xs font-medium text-indigo-600 transition-colors hover:bg-zinc-100 dark:border-zinc-800 dark:bg-zinc-900 dark:text-indigo-400 dark:hover:bg-zinc-800"
                                on:click=move |_| set_naming.set(true)
                            >
                                "+ Save Current View"
                            </button>
                        }.into_any()
                    } else {
                        view! { <span class="hidden" /> }.into_any()
                    }
                }}
            </div>
        </div>
    }
}
