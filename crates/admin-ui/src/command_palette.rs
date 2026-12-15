//! Keyboard-first command palette (`⌘K` / `Ctrl+K`).

use leptos::prelude::*;

use crate::utils::{is_command_key, WindowKeyListener};

#[derive(Clone, PartialEq, Eq)]
pub struct CommandItem {
    pub id: String,
    pub label: String,
    pub category: String,
    pub shortcut: Option<String>,
}

impl CommandItem {
    pub fn new(
        id: impl Into<String>,
        label: impl Into<String>,
        category: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            category: category.into(),
            shortcut: None,
        }
    }

    pub fn shortcut(mut self, shortcut: impl Into<String>) -> Self {
        self.shortcut = Some(shortcut.into());
        self
    }
}

fn has_open_alert_dialog() -> bool {
    web_sys::window()
        .and_then(|win| win.document())
        .and_then(|doc| {
            doc.query_selector(r#"[role="alertdialog"][aria-modal="true"]"#)
                .ok()
        })
        .flatten()
        .is_some()
}

#[component]
pub fn CommandPalette(
    #[prop(into)] is_open: Signal<bool>,
    set_open: WriteSignal<bool>,
    #[prop(into)] items: Vec<CommandItem>,
    on_select: Callback<String>,
) -> impl IntoView {
    let (query, set_query) = signal(String::new());
    let (selected_idx, set_selected_idx) = signal(0usize);

    let items_for_filter = items.clone();
    let filtered = Memo::new(move |_| {
        let needle = query.get().to_lowercase();
        if needle.trim().is_empty() {
            return items_for_filter.clone();
        }
        items_for_filter
            .iter()
            .filter(|item| {
                item.label.to_lowercase().contains(&needle)
                    || item.category.to_lowercase().contains(&needle)
                    || item.id.to_lowercase().contains(&needle)
            })
            .cloned()
            .collect::<Vec<_>>()
    });

    Effect::new(move |_| {
        query.track();
        set_selected_idx.set(0);
    });

    Effect::new(move |_| {
        if is_open.get() {
            set_query.set(String::new());
        }
    });

    let listener = WindowKeyListener::new(move |event: web_sys::KeyboardEvent| {
        let key = event.key();
        let command = is_command_key(&event);

        if command && (key.eq_ignore_ascii_case("k")) {
            if !is_open.get_untracked() && has_open_alert_dialog() {
                return;
            }
            event.prevent_default();
            set_open.update(|open| *open = !*open);
            return;
        }

        if !is_open.get_untracked() {
            return;
        }

        match key.as_str() {
            "Escape" => {
                event.prevent_default();
                set_open.set(false);
            }
            "ArrowDown" => {
                event.prevent_default();
                let len = filtered.with(Vec::len);
                if len > 0 {
                    set_selected_idx.update(|idx| *idx = (*idx + 1) % len);
                }
            }
            "ArrowUp" => {
                event.prevent_default();
                let len = filtered.with(Vec::len);
                if len > 0 {
                    set_selected_idx.update(|idx| {
                        *idx = if *idx == 0 { len - 1 } else { *idx - 1 };
                    });
                }
            }
            "Enter" => {
                event.prevent_default();
                let current = selected_idx.get_untracked();
                if let Some(item) = filtered.with(|list| list.get(current).cloned()) {
                    set_open.set(false);
                    on_select.run(item.id);
                }
            }
            _ => {}
        }
    });

    // The listener lives for the lifetime of the page: the palette is mounted
    // once at the application root, and `on_cleanup` requires `Send + Sync`
    // which a `wasm_bindgen::Closure` cannot satisfy.
    std::mem::forget(listener);

    view! {
        {move || {
            if !is_open.get() {
                return view! { <span class="hidden" /> }.into_any();
            }

            let results = filtered.get();

            view! {
                <div
                    data-command-palette="open"
                    class="fixed inset-0 z-[70] flex items-start justify-center pt-24"
                >
                    <div
                        class="animate-in fade-in fixed inset-0 bg-black/50 backdrop-blur-sm"
                        on:click=move |_| set_open.set(false)
                    ></div>

                    <div class="animate-in zoom-in-95 relative z-50 w-full max-w-lg overflow-hidden rounded-xl border border-zinc-200 bg-white shadow-2xl dark:border-zinc-800 dark:bg-zinc-950">
                        <div class="flex items-center gap-3 border-b border-zinc-200 px-4 py-3 dark:border-zinc-800">
                            <span class="text-sm text-zinc-400">"⌕"</span>
                            <input
                                type="text"
                                autofocus=true
                                placeholder="Type a command or jump to a resource…"
                                class="w-full bg-transparent text-sm text-zinc-900 placeholder:text-zinc-400 focus:outline-none dark:text-zinc-50"
                                prop:value=move || query.get()
                                on:input=move |event| set_query.set(event_target_value(&event))
                            />
                            <kbd class="hidden rounded border border-zinc-200 bg-zinc-100 px-1.5 py-0.5 text-[10px] font-mono text-zinc-500 sm:inline-block dark:border-zinc-800 dark:bg-zinc-900">
                                "ESC"
                            </kbd>
                        </div>

                        <div class="max-h-80 space-y-0.5 overflow-y-auto p-2">
                            {if results.is_empty() {
                                view! {
                                    <div class="py-8 text-center text-xs text-zinc-400">
                                        "No matching commands found."
                                    </div>
                                }.into_any()
                            } else {
                                results
                                    .into_iter()
                                    .enumerate()
                                    .map(|(idx, item)| {
                                        let item_id = item.id.clone();
                                        let active = move || selected_idx.get() == idx;
                                        view! {
                                            <button
                                                type="button"
                                                class=move || format!(
                                                    "flex w-full cursor-pointer items-center justify-between rounded-lg px-3 py-2 text-left text-sm transition-colors {}",
                                                    if active() {
                                                        "bg-zinc-900 text-white dark:bg-zinc-100 dark:text-zinc-900"
                                                    } else {
                                                        "text-zinc-700 hover:bg-zinc-100 dark:text-zinc-300 dark:hover:bg-zinc-900"
                                                    },
                                                )
                                                on:mouseenter=move |_| set_selected_idx.set(idx)
                                                on:click=move |_| {
                                                    set_open.set(false);
                                                    on_select.run(item_id.clone());
                                                }
                                            >
                                                <span class="flex items-center gap-2.5">
                                                    <span class="rounded bg-zinc-200/60 px-1.5 py-0.5 text-[10px] font-mono uppercase tracking-wider text-zinc-500 dark:bg-zinc-800 dark:text-zinc-400">
                                                        {item.category}
                                                    </span>
                                                    <span class="font-medium">{item.label}</span>
                                                </span>
                                                {item.shortcut.map(|shortcut| view! {
                                                    <kbd class="font-mono text-xs opacity-60">{shortcut}</kbd>
                                                })}
                                            </button>
                                        }
                                    })
                                    .collect_view()
                                    .into_any()
                            }}
                        </div>

                        <div class="flex items-center justify-between border-t border-zinc-100 bg-zinc-50/60 px-4 py-2 text-[11px] text-zinc-400 dark:border-zinc-900 dark:bg-zinc-900/40">
                            <div class="flex items-center gap-3">
                                <span>"↑↓ Navigate"</span>
                                <span>"↵ Select"</span>
                                <span>"ESC Close"</span>
                            </div>
                            <span class="font-mono">"RustAdmin Command"</span>
                        </div>
                    </div>
                </div>
            }.into_any()
        }}
    }
}
