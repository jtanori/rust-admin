//! Virtualized hierarchical tree grid built on DFS-flattened rows.

use admin_core::{HierarchicalResource, RecordId};
use admin_ui::{Badge, BadgeVariant, Button, ButtonSize, ButtonVariant};
use leptos::prelude::*;
use std::collections::HashSet;
use wasm_bindgen::JsCast;

use crate::selection::SelectionController;
use crate::virtualizer::calculate_virtual_window;

#[allow(clippy::too_many_arguments)]
pub fn virtual_tree_grid<T: HierarchicalResource>(
    rows: Signal<Vec<T>>,
    selection: SelectionController,
    on_edit_row: Callback<T>,
    expanded: RwSignal<HashSet<RecordId>>,
    loading: Signal<bool>,
    viewport_height: f64,
    row_height: f64,
    overscan: usize,
) -> impl IntoView {
    let (scroll_top, set_scroll_top) = signal(0.0f64);
    let columns = T::columns();
    let col_span = columns.len() + 2;

    let flattened = Signal::derive(move || {
        let expanded_ids = expanded.get();
        admin_core::flatten_visible_tree(&rows.get(), &expanded_ids)
    });

    let metrics = Memo::new(move |_| {
        calculate_virtual_window(
            flattened.with(Vec::len),
            scroll_top.get(),
            viewport_height,
            row_height,
            overscan,
            // Tree rows expand into child rows, not an inline detail row.
            None,
        )
    });

    let toggle_expanded = move |id: RecordId| {
        expanded.update(|set| {
            if !set.remove(&id) {
                set.insert(id);
            }
        });
    };

    let i18n = admin_ui::use_i18n();
    view! {
        <div class="relative overflow-hidden rounded-md border border-zinc-200 bg-white shadow-xs dark:border-zinc-800 dark:bg-zinc-950">
            <div class="flex items-center justify-between border-b border-zinc-800 bg-zinc-900 px-4 py-2 font-mono text-xs text-zinc-100">
                <div class="flex items-center gap-6">
                    <span>
                        {move || format!("{}: ", i18n.t("grid.tree_nodes"))}
                        <strong class="text-emerald-400">
                            {move || i18n.format_count(rows.with(Vec::len) as u64)}
                        </strong>
                    </span>
                    <span>
                        {move || format!("{}: ", i18n.t("grid.visible"))}
                        <strong class="text-amber-400">
                            {move || i18n.format_count(flattened.with(Vec::len) as u64)}
                        </strong>
                    </span>
                </div>
                <button
                    type="button"
                    class="cursor-pointer text-xs text-zinc-400 underline hover:text-white"
                    on:click=move |_| expanded.update(|set| set.clear())
                >
                    {move || i18n.t("action.collapse_all")}
                </button>
            </div>

            <div
                class="relative w-full overflow-y-auto"
                style=format!("height: {viewport_height}px;")
                on:scroll=move |event| {
                    if let Some(target) = event.target() {
                        if let Ok(element) = target.dyn_into::<web_sys::Element>() {
                            set_scroll_top.set(element.scroll_top() as f64);
                        }
                    }
                }
            >
                <table class="w-full border-collapse text-left text-sm">
                    <thead class="sticky top-0 z-20 select-none border-b border-zinc-200 bg-zinc-50 text-[11px] font-semibold uppercase tracking-wider text-zinc-500 dark:border-zinc-800 dark:bg-zinc-900">
                        <tr>
                            <th class="w-10 p-3"></th>
                            {columns
                                .iter()
                                .map(|column| view! { <th class="p-3">{column.label}</th> })
                                .collect_view()}
                            <th class="w-28 p-3 text-right">{move || i18n.t("grid.actions")}</th>
                        </tr>
                    </thead>

                    <tbody class="divide-y divide-zinc-100 dark:divide-zinc-900">
                        {move || {
                            let window = metrics.get();
                            if window.top_spacer_px > 0.0 {
                                view! {
                                    <tr style=format!("height: {}px;", window.top_spacer_px)>
                                        <td colspan=col_span class="p-0"></td>
                                    </tr>
                                }.into_any()
                            } else {
                                view! { <tr class="hidden"></tr> }.into_any()
                            }
                        }}

                        {move || {
                            let window = metrics.get();
                            let all = flattened.get();
                            let start = window.start_index.min(all.len());
                            let end = window.end_index.min(all.len());
                            let slice = all[start..end].to_vec();
                            let is_loading = loading.get();

                            if slice.is_empty() {
                                return view! {
                                    <tr>
                                        <td colspan=col_span class="p-10 text-center text-zinc-400">
                                            {if is_loading {
                                                view! {
                                                    <span class="animate-pulse text-indigo-500 dark:text-indigo-400">
                                                        {move || i18n.t("grid.loading_records")}
                                                    </span>
                                                }.into_any()
                                            } else {
                                                view! { <span>{move || i18n.t("grid.empty_tree")}</span> }.into_any()
                                            }}
                                        </td>
                                    </tr>
                                }.into_any();
                            }

                            slice
                                .into_iter()
                                .map(|node| {
                                    let depth_px = node.indent_px(16.0);
                                    let has_children = node.has_children;
                                    let is_expanded = node.is_expanded;
                                    let child_count = node.child_count;
                                    let record = node.record;
                                    let id = record.record_id();
                                    let id_for_toggle = id.clone();
                                    let id_for_check = id.clone();
                                    let record_for_edit = record.clone();

                                    view! {
                                        <tr
                                            style=format!("height: {row_height}px;")
                                            class="group transition-colors hover:bg-zinc-50/80 dark:hover:bg-zinc-900/50"
                                        >
                                            <td class="px-2 text-center">
                                                <div class="flex items-center" style=format!("padding-left: {depth_px}px;")>
                                                    {if has_children {
                                                        view! {
                                                            <button
                                                                type="button"
                                                                class="mr-1 flex h-4 w-4 cursor-pointer items-center justify-center rounded text-[10px] text-zinc-500 hover:bg-zinc-200 dark:hover:bg-zinc-800"
                                                                on:click=move |_| toggle_expanded(id_for_toggle.clone())
                                                            >
                                                                {if is_expanded { "▾" } else { "▸" }}
                                                            </button>
                                                        }.into_any()
                                                    } else {
                                                        view! { <span class="mr-1 inline-block h-4 w-4"></span> }.into_any()
                                                    }}
                                                    <admin_ui::Checkbox
                                                        checked=crate::selection::row_selected(selection, id_for_check.clone())
                                                        on_change=Callback::new(move |_| selection.toggle(id_for_check.clone()))
                                                    />
                                                </div>
                                            </td>
                                            {columns
                                                .iter()
                                                .map(|column| {
                                                    let value = record.field_value(column.key);
                                                    if column.is_badge {
                                                        let variant = BadgeVariant::for_status(&value);
                                                        view! {
                                                            <td class="px-3">
                                                                <Badge variant=variant>{value}</Badge>
                                                            </td>
                                                        }.into_any()
                                                    } else if column.key == "name" {
                                                        view! {
                                                            <td class="truncate px-3 font-medium text-zinc-900 dark:text-zinc-100">
                                                                {value}
                                                                {if has_children {
                                                                    view! {
                                                                        <span class="ml-1.5 font-mono text-[10px] text-zinc-400">
                                                                            {format!("({child_count})")}
                                                                        </span>
                                                                    }.into_any()
                                                                } else {
                                                                    view! { <span /> }.into_any()
                                                                }}
                                                            </td>
                                                        }.into_any()
                                                    } else {
                                                        view! {
                                                            <td class="truncate px-3 text-zinc-600 dark:text-zinc-400">{value}</td>
                                                        }.into_any()
                                                    }
                                                })
                                                .collect_view()}
                                            <td class="px-3 text-right">
                                                <Button
                                                    variant=ButtonVariant::Ghost
                                                    size=ButtonSize::Sm
                                                    class="!h-7 !px-2 !text-xs".to_string()
                                                    on_click=Callback::new(move |_| on_edit_row.run(record_for_edit.clone()))
                                                >
                                                    {move || i18n.t("action.quick_edit")}
                                                </Button>
                                            </td>
                                        </tr>
                                    }
                                })
                                .collect_view()
                                .into_any()
                        }}

                        {move || {
                            let window = metrics.get();
                            if window.bottom_spacer_px > 0.0 {
                                view! {
                                    <tr style=format!("height: {}px;", window.bottom_spacer_px)>
                                        <td colspan=col_span class="p-0"></td>
                                    </tr>
                                }.into_any()
                            } else {
                                view! { <tr class="hidden"></tr> }.into_any()
                            }
                        }}
                    </tbody>
                </table>
            </div>
        </div>
    }
}
