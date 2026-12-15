//! Drag-and-drop Kanban board driven entirely by `#[admin(select = "...")]`
//! metadata.

use admin_core::{AdminResource, RecordId};
use leptos::prelude::*;

/// Generic Kanban board. Kept as a plain function so it can be instantiated
/// with a concrete type inside the generic `ResourcePage<T>` route.
pub fn kanban_board<T: AdminResource>(
    rows: Signal<Vec<T>>,
    group_by_field: Signal<String>,
    sum_field: Option<&'static str>,
    can_edit: Signal<bool>,
    on_move_card: Callback<(RecordId, String, String)>,
    on_select_record: Callback<T>,
) -> impl IntoView {
    let (dragged_id, set_dragged_id) = signal(Option::<RecordId>::None);
    let (drag_over, set_drag_over) = signal(Option::<String>::None);

    let select_meta = T::editable_select_fields();
    let columns = T::columns();
    let title_key = columns.get(1).map(|column| column.key).unwrap_or("id");
    let subtitle_key = columns.get(2).map(|column| column.key);

    view! {
        <div class="flex h-[calc(100vh-16rem)] gap-4 overflow-x-auto pb-4 select-none">
            {move || {
                let active_field = group_by_field.get();
                let options = select_meta
                    .iter()
                    .find(|meta| meta.key == active_field)
                    .map(|meta| meta.options.clone())
                    .unwrap_or_default();

                let all_rows = rows.get();

                options
                    .into_iter()
                    .map(|column_value| {
                        let column_label = column_value.to_string();
                        let label_for_over = column_label.clone();
                        let label_for_drop = column_label.clone();
                        let label_for_style = column_label.clone();
                        let field_for_drop = active_field.clone();

                        let cards: Vec<T> = all_rows
                            .iter()
                            .filter(|row| row.field_value(&active_field) == column_label)
                            .cloned()
                            .collect();

                        let card_count = cards.len();
                        let column_sum: Option<f64> = sum_field.map(|field| {
                            cards
                                .iter()
                                .filter_map(|row| {
                                    row.field_value(field)
                                        .trim_start_matches(['$', '#'])
                                        .replace(',', "")
                                        .parse::<f64>()
                                        .ok()
                                })
                                .sum()
                        });

                        view! {
                            <div
                                class=move || {
                                    let base = "flex w-72 flex-shrink-0 flex-col rounded-xl border bg-zinc-100/60 transition-colors dark:bg-zinc-900/60";
                                    if drag_over.get().as_deref() == Some(label_for_style.as_str()) {
                                        format!("{base} border-indigo-500 bg-indigo-50 dark:bg-indigo-950/20")
                                    } else {
                                        format!("{base} border-zinc-200 dark:border-zinc-800/90")
                                    }
                                }
                                on:dragover=move |event: web_sys::DragEvent| {
                                    event.prevent_default();
                                    set_drag_over.set(Some(label_for_over.clone()));
                                }
                                on:dragleave=move |_| set_drag_over.set(None)
                                on:drop=move |event: web_sys::DragEvent| {
                                    event.prevent_default();
                                    set_drag_over.set(None);
                                    if !can_edit.get_untracked() {
                                        return;
                                    }
                                    if let Some(id) = dragged_id.get_untracked() {
                                        on_move_card.run((id, field_for_drop.clone(), label_for_drop.clone()));
                                        set_dragged_id.set(None);
                                    }
                                }
                            >
                                <div class="flex items-center justify-between border-b border-zinc-200 p-3 dark:border-zinc-800/80">
                                    <div class="flex items-center gap-2">
                                        <span class="h-2 w-2 rounded-full bg-indigo-400"></span>
                                        <h3 class="text-xs font-semibold tracking-wide text-zinc-900 dark:text-zinc-100">
                                            {column_label.clone()}
                                        </h3>
                                        <span class="rounded bg-zinc-200 px-1.5 py-0.5 font-mono text-[10px] text-zinc-600 dark:bg-zinc-800 dark:text-zinc-400">
                                            {card_count}
                                        </span>
                                    </div>
                                    {column_sum.map(|total| view! {
                                        <span class="font-mono text-xs font-medium text-emerald-600 dark:text-emerald-400">
                                            {format!("${total:.0}")}
                                        </span>
                                    })}
                                </div>

                                <div class="flex flex-1 flex-col gap-2 overflow-y-auto p-2.5">
                                    {cards
                                        .into_iter()
                                        .map(|card| {
                                            let id = card.record_id();
                                            let id_for_drag = id.clone();
                                            let title = card.field_value(title_key);
                                            let subtitle = subtitle_key.map(|key| card.field_value(key));
                                            let metric = sum_field.map(|key| card.field_value(key));
                                            let card_for_click = card.clone();

                                            view! {
                                                <div
                                                    draggable=move || if can_edit.get() { "true" } else { "false" }
                                                    on:dragstart=move |event: web_sys::DragEvent| {
                                                        if let Some(data_transfer) = event.data_transfer() {
                                                            let _ = data_transfer.set_data("text/plain", &id_for_drag.to_string());
                                                        }
                                                        set_dragged_id.set(Some(id_for_drag.clone()));
                                                    }
                                                    on:click=move |_| on_select_record.run(card_for_click.clone())
                                                    class="group flex cursor-grab flex-col gap-1.5 rounded-lg border border-zinc-200 bg-white p-3 shadow-xs transition-all hover:border-zinc-300 active:cursor-grabbing dark:border-zinc-800/90 dark:bg-zinc-950/90 dark:hover:border-zinc-700"
                                                >
                                                    <div class="flex items-center justify-between">
                                                        <span class="font-mono text-[10px] text-zinc-500">
                                                            {format!("#{id}")}
                                                        </span>
                                                        {metric.map(|metric| view! {
                                                            <span class="font-mono text-xs font-semibold text-zinc-700 dark:text-zinc-200">
                                                                {format!("${metric}")}
                                                            </span>
                                                        })}
                                                    </div>

                                                    <div class="line-clamp-2 text-xs font-medium text-zinc-900 transition-colors group-hover:text-indigo-600 dark:text-zinc-100 dark:group-hover:text-indigo-400">
                                                        {title}
                                                    </div>

                                                    {subtitle.map(|subtitle| view! {
                                                        <div class="truncate text-[11px] text-zinc-400">
                                                            {subtitle}
                                                        </div>
                                                    })}
                                                </div>
                                            }
                                        })
                                        .collect_view()}
                                </div>
                            </div>
                        }
                    })
                    .collect_view()
            }}
        </div>
    }
}
