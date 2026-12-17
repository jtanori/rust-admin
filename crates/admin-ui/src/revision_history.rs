//! Git-style revision timeline with one-click point-in-time revert.

use admin_core::{AdminResource, RecordRevision};
use leptos::prelude::*;

pub fn revision_timeline<T: AdminResource>(
    revisions: Signal<Vec<RecordRevision<T>>>,
    on_revert: Callback<RecordRevision<T>>,
) -> impl IntoView {
    let i18n = crate::i18n::use_i18n();
    view! {
        <div class="flex flex-col gap-4 py-3">
            <div class="flex items-center justify-between border-b border-zinc-200 pb-2 dark:border-zinc-800">
                <h4 class="text-xs font-semibold uppercase tracking-wider text-zinc-500 dark:text-zinc-400">
                    {move || i18n.t("revisions.title")}
                </h4>
                <span class="font-mono text-[11px] text-zinc-500">
                    {move || {
                        let count = i18n.format_count(revisions.with(Vec::len) as u64);
                        i18n.tf("revisions.versions", &[("count", &count)])
                    }}
                </span>
            </div>

            {move || {
                let list = revisions.get();
                if list.is_empty() {
                    return view! {
                        <div class="rounded-lg border border-dashed border-zinc-200 py-6 text-center text-xs text-zinc-500 dark:border-zinc-800">
                            "No revisions recorded for this record yet. Edit any field to generate a diff."
                        </div>
                    }.into_any();
                }

                view! {
                    <div class="relative flex flex-col gap-4 border-l border-zinc-200 pl-4 dark:border-zinc-800">
                        {list
                            .into_iter()
                            .map(|revision| {
                                let revision_for_revert = revision.clone();
                                let revision_id = revision.revision_id;
                                view! {
                                    <div class="relative flex flex-col gap-2 rounded-lg border border-zinc-200 bg-zinc-50/70 p-3 dark:border-zinc-800 dark:bg-zinc-900/70">
                                        <div class="flex items-center justify-between gap-2">
                                            <div class="flex items-center gap-2">
                                                <span class="rounded border border-indigo-500/30 bg-indigo-500/20 px-1.5 py-0.5 font-mono text-[10px] text-indigo-600 dark:text-indigo-300">
                                                    {format!("v{revision_id}")}
                                                </span>
                                                <span class="text-xs font-medium text-zinc-800 dark:text-zinc-200">
                                                    {revision.author_name.clone()}
                                                </span>
                                                <span class="text-[10px] text-zinc-500">{revision.timestamp.clone()}</span>
                                            </div>

                                            <button
                                                type="button"
                                                class="cursor-pointer rounded bg-zinc-200 px-2 py-1 text-[11px] font-medium text-zinc-700 transition-colors hover:bg-indigo-600 hover:text-white dark:bg-zinc-800 dark:text-zinc-200"
                                                on:click=move |_| on_revert.run(revision_for_revert.clone())
                                            >
                                                {move || {
                                                    let version = revision_id.to_string();
                                                    format!("↺ {}", i18n.tf("action.revert_to_version", &[("version", &version)]))
                                                }}
                                            </button>
                                        </div>

                                        <p class="text-xs text-zinc-500 dark:text-zinc-400">{revision.message.clone()}</p>

                                        <div class="mt-1 flex flex-col gap-1">
                                            {revision
                                                .diffs
                                                .into_iter()
                                                .map(|diff| {
                                                    view! {
                                                        <div class="grid grid-cols-12 items-center gap-1 rounded border border-zinc-200/80 bg-white/70 px-2 py-1 font-mono text-[11px] dark:border-zinc-800/80 dark:bg-zinc-950/80">
                                                            <span class="col-span-4 truncate font-sans font-medium text-zinc-500 dark:text-zinc-400">
                                                                {diff.field_label}
                                                            </span>
                                                            <span class="col-span-4 truncate pr-2 text-rose-500 line-through dark:text-rose-400">
                                                                {if diff.old_value.is_empty() { "(empty)".to_string() } else { diff.old_value }}
                                                            </span>
                                                            <span class="col-span-4 truncate text-emerald-600 dark:text-emerald-400">
                                                                "→ " {diff.new_value}
                                                            </span>
                                                        </div>
                                                    }
                                                })
                                                .collect_view()}
                                        </div>
                                    </div>
                                }
                            })
                            .collect_view()}
                    </div>
                }.into_any()
            }}
        </div>
    }
}
