//! The 100k-row virtual data grid with sticky headers, bulk selection and
//! spreadsheet-grade inline editing.

use admin_core::aggregation::{aggregate, AggregationKind};
use admin_core::config::GridDensity;
use admin_core::{
    AdminResource, EnterprisePolicy, FieldPermission, RecordId, Role, Sort, SortOrder,
};
use admin_ui::{Badge, BadgeVariant, Button, ButtonSize, ButtonVariant, Checkbox};
use leptos::prelude::*;
use std::collections::{HashMap, HashSet};
use wasm_bindgen::JsCast;

use crate::selection::SelectionController;
use crate::virtualizer::calculate_virtual_window;

#[derive(Clone, Debug, PartialEq)]
pub struct ActiveCell {
    pub record_id: RecordId,
    pub column: &'static str,
}

/// Host-supplied renderer for the grid's expanded row detail.
///
/// The grid always renders the detail `<tr>` shell (record-id header); `render`
/// fills its body — for example a master-detail child sub-table fetched
/// through `DataProvider::get_many_reference`. `height_px` is the estimated
/// height of that body, fed to the virtualizer so scroll offsets stay
/// accurate while the row is expanded.
pub struct DetailRenderer<T: 'static> {
    pub render: Callback<(T, Role), AnyView>,
    /// Estimated height of the renderer's **body** only. The grid adds
    /// [`DETAIL_SHELL_PX`] for the record-id header and cell padding, so the
    /// virtualizer sees the full detail-row height.
    pub height_px: f64,
}

// Manual impls: the derive would demand `T: Clone + Copy`, but the callback
// is already copyable — only the static lifetime is required.
impl<T: 'static> Clone for DetailRenderer<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T: 'static> Copy for DetailRenderer<T> {}

/// Height of the detail row's fixed shell: the record-id header line (20px
/// inherited line-height + 8px bottom margin) plus the `<td>`'s 24px vertical
/// padding — 52px in the demo's default typography.
const DETAIL_SHELL_PX: f64 = 52.0;

/// Estimated height of the expanded detail row: shell + body. The default
/// `<dl>` body reserves one ~34px row per column — the conservative bound,
/// since narrow viewports stack one field per row — and the mounted content
/// is padded to this estimate so it always matches the spacer. A custom
/// renderer supplies its own body estimate via [`DetailRenderer::height_px`].
/// It is an estimate on purpose — the virtualizer is pure math and never
/// measures the DOM.
fn detail_row_height<T: AdminResource>(renderer: &Option<DetailRenderer<T>>) -> f64 {
    match renderer {
        Some(renderer) => DETAIL_SHELL_PX + renderer.height_px,
        None => {
            let columns = T::columns().len().max(1) as f64;
            DETAIL_SHELL_PX + columns * 34.0
        }
    }
}

#[allow(clippy::too_many_arguments)]
// Each visible row is cloned into its own set of `'static` view closures; the
// clone is what lets the window borrow the dataset immutably while handlers own
// their record.
#[allow(clippy::redundant_iter_cloned)]
pub fn virtual_data_grid<T: AdminResource>(
    data: Signal<Vec<T>>,
    sort: Signal<Option<Sort>>,
    on_sort_change: Callback<Option<Sort>>,
    on_edit_row: Callback<T>,
    can_edit: Signal<bool>,
    loading: Signal<bool>,
    role: Signal<Role>,
    selection: SelectionController,
    on_cell_commit: Callback<(RecordId, String, String)>,
    viewport_height: f64,
    row_height: f64,
    overscan: usize,
    // Per-column footer aggregations (`None` kinds are skipped).
    aggregations: Signal<HashMap<String, AggregationKind>>,
    // Column keys the user has hidden through the column picker.
    hidden_columns: Signal<HashSet<String>>,
    // Row density; `Standard` keeps the `row_height` argument.
    density: Signal<GridDensity>,
    // Optional custom renderer for the expanded row detail; `None` renders
    // the default RBAC-masked field summary.
    detail_renderer: Option<DetailRenderer<T>>,
) -> impl IntoView {
    let (scroll_top, set_scroll_top) = signal(0.0f64);
    let columns = T::columns();
    let col_span = columns.len() + 3;
    let detail_span = col_span - 1;
    // Reserve the estimated body height on the mounted detail so a short
    // state (empty sub-table, few visible fields) occupies exactly the
    // space the virtualizer reserved — otherwise rows jump when the detail
    // leaves the window and its spacer replaces the shorter content.
    let detail_body_min_height = detail_row_height::<T>(&detail_renderer) - DETAIL_SHELL_PX;
    // Which row is expanded inline. One at a time keeps the window height
    // predictable for the virtualizer.
    let expanded = RwSignal::new(Option::<RecordId>::None);

    // Density is a real layout change: the virtualizer is re-measured with the
    // new row height, so row counts per window stay correct.
    let effective_row_height = Memo::new(move |_| {
        let selected = density.get().row_height_px();
        // `Standard` honours the host's preferred height so existing callers
        // keep their layout; the other densities are fixed by the preset.
        if density.get() == GridDensity::Standard {
            selected.max(row_height)
        } else {
            selected
        }
    });
    let is_hidden = move |key: &'static str| hidden_columns.with(|hidden| hidden.contains(key));
    let select_fields = T::editable_select_fields();

    let active_cell = RwSignal::new(Option::<ActiveCell>::None);
    let draft = RwSignal::new(String::new());

    // The expanded row's position and height: a Memo on its own so scroll
    // updates reuse the cached result instead of re-running the uncached
    // derived `data` signal (a full vector reconstruction) on every frame.
    let detail = Memo::new(move |_| {
        expanded
            .get()
            .and_then(|id| data.with(|rows| rows.iter().position(|row| row.record_id() == id)))
            .map(|index| (index, detail_row_height::<T>(&detail_renderer)))
    });

    let metrics = Memo::new(move |_| {
        // The expanded row's detail adds real height to the content: feed its
        // position and estimated height to the windowing math so spacers and
        // scroll offsets stay correct while it is open.
        calculate_virtual_window(
            data.with(Vec::len),
            scroll_top.get(),
            viewport_height,
            effective_row_height.get(),
            overscan,
            detail.get(),
        )
    });

    let handle_sort = move |key: &'static str, sortable: bool| {
        if !sortable {
            return;
        }
        let next = match sort.get() {
            Some(current) if current.field == key && current.order == SortOrder::Asc => {
                Some(Sort {
                    field: key.to_string(),
                    order: SortOrder::Desc,
                })
            }
            Some(current) if current.field == key && current.order == SortOrder::Desc => None,
            _ => Some(Sort {
                field: key.to_string(),
                order: SortOrder::Asc,
            }),
        };
        on_sort_change.run(next);
    };

    let commit_cell = move || {
        if let Some(active) = active_cell.get_untracked() {
            let value = draft.get_untracked();
            active_cell.set(None);
            on_cell_commit.run((active.record_id, active.column.to_string(), value));
        }
    };

    view! {
        <div class="relative overflow-hidden rounded-md border border-zinc-200 bg-white shadow-xs dark:border-zinc-800 dark:bg-zinc-950">
            <div class="flex flex-wrap items-center justify-between gap-3 border-b border-zinc-800 bg-zinc-900 px-4 py-2 font-mono text-xs text-zinc-100">
                <div class="flex items-center gap-6">
                    <span>
                        "TOTAL ROWS: "
                        <strong class="text-emerald-400">{move || data.with(Vec::len)}</strong>
                    </span>
                    <span>
                        "DOM ROWS: "
                        <strong class="text-amber-400">{move || metrics.get().visible_count}</strong>
                    </span>
                    <span>
                        "WINDOW: "
                        <span class="text-zinc-400">
                            {move || {
                                let metrics = metrics.get();
                                format!("{}..{}", metrics.start_index, metrics.end_index)
                            }}
                        </span>
                    </span>
                </div>
                <div>
                    {move || {
                        let count = selection.count();
                        if count > 0 {
                            view! {
                                <span class="flex items-center gap-3">
                                    <span class="font-semibold text-sky-400">{count} " selected"</span>
                                    <button
                                        type="button"
                                        class="cursor-pointer text-xs text-zinc-400 underline hover:text-white"
                                        on:click=move |_| selection.clear()
                                    >
                                        "Clear"
                                    </button>
                                </span>
                            }.into_any()
                        } else if loading.get() {
                            view! {
                                <span class="animate-pulse text-sky-400">"Loading records…"</span>
                            }.into_any()
                        } else {
                            view! {
                                <span class="text-zinc-500">
                                    "virtualized scrolling · row height "
                                    {move || format!("{:.0}px", effective_row_height.get())}
                                </span>
                            }
                            .into_any()
                        }
                    }}
                </div>
            </div>

            {move || {
                loading
                    .get()
                    .then(|| view! { <div class="h-0.5 w-full animate-pulse bg-indigo-500"></div> })
            }}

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
                    <thead class="sticky top-0 z-20 select-none border-b border-zinc-200 bg-zinc-50 text-[11px] font-semibold uppercase tracking-wider text-zinc-500 shadow-2xs dark:border-zinc-800 dark:bg-zinc-900">
                        <tr>
                            <th class="w-6 p-1 text-center"></th>
                            <th class="w-10 p-3 text-center">
                                <Checkbox
                                    checked=crate::selection::all_selected(data, selection)
                                    on_change=Callback::new(move |checked| {
                                        if checked {
                                            let ids = data.with(|rows| {
                                                rows.iter().map(AdminResource::record_id).collect::<Vec<_>>()
                                            });
                                            selection.select_all(ids);
                                        } else {
                                            selection.clear();
                                        }
                                    })
                                />
                            </th>
                            {columns
                                .iter()
                                .map(|column| {
                                    let key = column.key;
                                    let label = column.label;
                                    let sortable = column.sortable;
                                    let cursor = if sortable {
                                        "cursor-pointer hover:text-zinc-900 dark:hover:text-zinc-100"
                                    } else {
                                        ""
                                    };
                                    view! {
                                        <th
                                            class=move || {
                                                if is_hidden(key) {
                                                    "hidden".to_string()
                                                } else {
                                                    format!("p-3 transition-colors {cursor}")
                                                }
                                            }
                                            on:click=move |_| handle_sort(key, sortable)
                                        >
                                            <div class="flex items-center gap-1">
                                                <span>{label}</span>
                                                {move || {
                                                    match sort.get() {
                                                        Some(current)
                                                            if current.field == key
                                                                && current.order == SortOrder::Asc =>
                                                        {
                                                            view! { <span class="text-zinc-900 dark:text-zinc-100">"↑"</span> }.into_any()
                                                        }
                                                        Some(current)
                                                            if current.field == key
                                                                && current.order == SortOrder::Desc =>
                                                        {
                                                            view! { <span class="text-zinc-900 dark:text-zinc-100">"↓"</span> }.into_any()
                                                        }
                                                        _ if sortable => view! {
                                                            <span class="text-zinc-300 dark:text-zinc-700">"↕"</span>
                                                        }.into_any(),
                                                        _ => view! { <span /> }.into_any(),
                                                    }
                                                }}
                                            </div>
                                        </th>
                                    }
                                })
                                .collect_view()}
                            <th class="w-28 p-3 text-right">"Actions"</th>
                        </tr>
                    </thead>

                    <tbody class="divide-y divide-zinc-100 dark:divide-zinc-900">
                        {move || {
                            let window = metrics.get();
                            if window.top_spacer_px > 0.0 {
                                view! {
                                    <tr style=format!("height: {}px;", window.top_spacer_px)>
                                        <td colspan=col_span class="border-0 p-0"></td>
                                    </tr>
                                }.into_any()
                            } else {
                                view! { <tr class="hidden"></tr> }.into_any()
                            }
                        }}

                        {move || {
                            let window = metrics.get();
                            let cols = T::columns();
                            let current_role = role.get();
                            let editable = can_edit.get();
                            let is_loading = loading.get();

                            data.with(|rows| {
                                if rows.is_empty() {
                                    return view! {
                                        <tr>
                                            <td colspan=col_span class="p-12 text-center text-zinc-400">
                                                {if is_loading {
                                                    view! {
                                                        <span class="inline-flex animate-pulse items-center gap-2 text-indigo-500 dark:text-indigo-400">
                                                            <span class="inline-block h-2 w-2 rounded-full bg-indigo-500"></span>
                                                            "Loading records from the data provider…"
                                                        </span>
                                                    }.into_any()
                                                } else {
                                                    view! { <span>"No matching records found."</span> }.into_any()
                                                }}
                                            </td>
                                        </tr>
                                    }.into_any();
                                }

                                let start = window.start_index.min(rows.len());
                                let end = window.end_index.min(rows.len());
                                let slice = &rows[start..end];

                                slice
                                    .iter()
                                    .cloned()
                                    .map(|row| {
                                        let id = row.record_id();
                                        let id_for_check = id.clone();
                                        let id_for_toggle = id.clone();
                                        let id_for_cell = id.clone();
                                        let row_for_edit = row.clone();
                                        let row_for_cells = row.clone();
                                        let id_for_expand = id.clone();
                                        let row_for_detail = row.clone();
                                        let is_expanded = Memo::new({
                                            let id = id_for_expand.clone();
                                            move |_| expanded.with(|current| current.as_ref() == Some(&id))
                                        });

                                        view! {
                                            <tr
                                                style=move || format!("height: {:.0}px;", effective_row_height.get())
                                                class="group transition-colors hover:bg-zinc-50/80 dark:hover:bg-zinc-900/50"
                                            >
                                                <td class="p-1 text-center">
                                                    <button
                                                        type="button"
                                                        class="cursor-pointer text-zinc-400 hover:text-zinc-900 dark:hover:text-zinc-100"
                                                        title="Show every field"
                                                        on:click=move |_| {
                                                            let id = id_for_expand.clone();
                                                            expanded.update(|current| {
                                                                if current.as_ref() == Some(&id) {
                                                                    *current = None;
                                                                } else {
                                                                    *current = Some(id);
                                                                }
                                                            });
                                                        }
                                                    >
                                                        {move || if is_expanded.get() { "▾" } else { "▸" }}
                                                    </button>
                                                </td>
                                                <td class="px-3 text-center">
                                                    <Checkbox
                                                        checked=crate::selection::row_selected(selection, id_for_check.clone())
                                                        on_change=Callback::new(move |_| selection.toggle(id_for_toggle.clone()))
                                                    />
                                                </td>
                                                {cols
                                                    .iter()
                                                    .map(|column| {
                                                        let key = column.key;
                                                        let permission = <T as EnterprisePolicy<T>>::field_permission(
                                                            &current_role,
                                                            key,
                                                        );
                                                        let raw_value = row_for_cells.field_value(key);
                                                        let is_badge = column.is_badge;
                                                        let column_label = column.label;
                                                        let row_for_dblclick = row_for_cells.clone();
                                                        let id_for_dblclick = id_for_cell.clone();
                                                        let id_for_cell_inner = id_for_cell.clone();
                                                        let raw_for_dblclick = raw_value.clone();
                                                        let options: Vec<&'static str> = select_fields
                                                            .iter()
                                                            .find(|meta| meta.key == key)
                                                            .map(|meta| meta.options.clone())
                                                            .unwrap_or_default();

                                                        view! {
                                                            <td
                                                                class=move || {
                                                                    if is_hidden(key) {
                                                                        "hidden".to_string()
                                                                    } else if density.get() == GridDensity::Compact {
                                                                        "max-w-[18rem] truncate px-2 py-0.5 text-xs text-zinc-700 dark:text-zinc-300".to_string()
                                                                    } else {
                                                                        "max-w-[18rem] truncate px-3 text-zinc-700 dark:text-zinc-300".to_string()
                                                                    }
                                                                }
                                                                on:dblclick=move |_| {
                                                                    if !editable
                                                                        || permission != FieldPermission::ReadWrite
                                                                        || <T as EnterprisePolicy<T>>::can_mutate_row(
                                                                            &current_role,
                                                                            &row_for_dblclick,
                                                                        )
                                                                        .is_err()
                                                                    {
                                                                        return;
                                                                    }
                                                                    draft.set(raw_for_dblclick.clone());
                                                                    active_cell.set(Some(ActiveCell {
                                                                        record_id: id_for_dblclick.clone(),
                                                                        column: key,
                                                                    }));
                                                                }
                                                            >
                                                                {move || {
                                                                    let editing = active_cell.with(|active| {
                                                                        active
                                                                            .as_ref()
                                                                            .map(|cell| cell.record_id == id_for_cell_inner && cell.column == key)
                                                                            .unwrap_or(false)
                                                                    });

                                                                    if editing {
                                                                        if options.is_empty() {
                                                                            view! {
                                                                                <input
                                                                                    type="text"
                                                                                    autofocus=true
                                                                                    class="h-7 w-full rounded border border-indigo-500 bg-white px-2 font-mono text-xs text-zinc-900 ring-2 ring-indigo-500/30 focus:outline-none dark:bg-zinc-900 dark:text-white"
                                                                                    prop:value=move || draft.get()
                                                                                    on:input=move |event| draft.set(event_target_value(&event))
                                                                                    on:keydown=move |event| {
                                                                                        match event.key().as_str() {
                                                                                            "Enter" | "Tab" => {
                                                                                                event.prevent_default();
                                                                                                commit_cell();
                                                                                            }
                                                                                            "Escape" => active_cell.set(None),
                                                                                            _ => {}
                                                                                        }
                                                                                    }
                                                                                    on:blur=move |_| commit_cell()
                                                                                />
                                                                            }.into_any()
                                                                        } else {
                                                                            let options_for_view = options.clone();
                                                                            view! {
                                                                                <select
                                                                                    class="h-7 w-full rounded border border-indigo-500 bg-white px-1 text-xs text-zinc-900 focus:outline-none dark:bg-zinc-900 dark:text-white"
                                                                                    on:change=move |event| {
                                                                                        draft.set(event_target_value(&event));
                                                                                        commit_cell();
                                                                                    }
                                                                                    on:keydown=move |event| {
                                                                                        if event.key() == "Escape" {
                                                                                            active_cell.set(None);
                                                                                        }
                                                                                    }
                                                                                >
                                                                                    {options_for_view
                                                                                        .into_iter()
                                                                                        .map(|option| {
                                                                                            view! { <option value=option>{option}</option> }
                                                                                        })
                                                                                        .collect_view()}
                                                                                </select>
                                                                            }.into_any()
                                                                        }
                                                                    } else {
                                                                        match permission {
                                                                            FieldPermission::Hidden => view! {
                                                                                <span class="text-xs italic text-zinc-400">"—"</span>
                                                                            }.into_any(),
                                                                            FieldPermission::Masked => view! {
                                                                                <span
                                                                                    class="select-none font-mono text-xs text-zinc-500"
                                                                                    title="Masked by field-level RBAC"
                                                                                >
                                                                                    {admin_core::rbac::mask_sensitive_value(&raw_value)}
                                                                                </span>
                                                                            }.into_any(),
                                                                            FieldPermission::ReadOnly => {
                                                                                render_cell_text(key, &raw_value, is_badge, column_label)
                                                                            }
                                                                            FieldPermission::ReadWrite => {
                                                                                render_cell_text(key, &raw_value, is_badge, column_label)
                                                                            }
                                                                        }
                                                                    }
                                                                }}
                                                            </td>
                                                        }
                                                    })
                                                    .collect_view()}
                                                <td class="px-3 text-right">
                                                    <Button
                                                        variant=ButtonVariant::Ghost
                                                        size=ButtonSize::Sm
                                                        class="!h-7 !px-2 !text-xs".to_string()
                                                        on_click=Callback::new(move |_| on_edit_row.run(row_for_edit.clone()))
                                                    >
                                                        "Quick Edit"
                                                    </Button>
                                                </td>
                                            </tr>

                                            {move || {
                                                let detail = row_for_detail.clone();
                                                is_expanded.get().then(|| {
                                                    let fields = T::columns()
                                                        .into_iter()
                                                        .map(|column| {
                                                            let raw = detail.field_value(column.key);
                                                            let display = match <T as EnterprisePolicy<T>>::field_permission(
                                                                &current_role,
                                                                column.key,
                                                            ) {
                                                                FieldPermission::Hidden => "—".to_string(),
                                                                FieldPermission::Masked => {
                                                                    admin_core::rbac::mask_sensitive_value(&raw)
                                                                }
                                                                FieldPermission::ReadOnly | FieldPermission::ReadWrite => {
                                                                    if raw.is_empty() {
                                                                        "—".to_string()
                                                                    } else {
                                                                        raw
                                                                    }
                                                                }
                                                            };
                                                            view! {
                                                                <div class="min-w-0">
                                                                    <dt class="text-[10px] font-semibold uppercase tracking-wide text-zinc-400">
                                                                        {column.label}
                                                                    </dt>
                                                                    <dd class="truncate font-mono text-xs text-zinc-700 dark:text-zinc-200">
                                                                        {display}
                                                                    </dd>
                                                                </div>
                                                            }
                                                        })
                                                        .collect_view();
                                                    // The body is either the
                                                    // host's custom renderer
                                                    // (e.g. a child sub-table)
                                                    // or the default RBAC-safe
                                                    // field summary.
                                                    let body = match &detail_renderer {
                                                        Some(renderer) => {
                                                            renderer
                                                            .render
                                                            .run((detail.clone(), current_role))
                                                        }
                                                        None => view! {
                                                            <dl class="grid gap-x-6 gap-y-2 sm:grid-cols-2 lg:grid-cols-4">
                                                                {fields}
                                                            </dl>
                                                        }
                                                        .into_any(),
                                                    };
                                                    view! {
                                                        <tr class="bg-zinc-50/70 dark:bg-zinc-900/40">
                                                            <td></td>
                                                            <td colspan=detail_span class="px-3 py-3">
                                                                <div class="mb-2 flex items-center gap-2 text-[11px] text-zinc-500">
                                                                    <span class="font-semibold uppercase tracking-wide">"Record"</span>
                                                                    <span class="font-mono">{detail.record_id().to_string()}</span>
                                                                    <span>"·"</span>
                                                                    <span>{T::RESOURCE_LABEL}</span>
                                                                </div>
                                                                <div
                                                                    style=(
                                                                        "min-height",
                                                                        format!("{detail_body_min_height}px"),
                                                                    )
                                                                >
                                                                    {body}
                                                                </div>
                                                            </td>
                                                        </tr>
                                                    }
                                                })
                                            }}
                                        }
                                    })
                                    .collect_view()
                                    .into_any()
                            })
                        }}

                        {move || {
                            let window = metrics.get();
                            if window.bottom_spacer_px > 0.0 {
                                view! {
                                    <tr style=format!("height: {}px;", window.bottom_spacer_px)>
                                        <td colspan=col_span class="border-0 p-0"></td>
                                    </tr>
                                }.into_any()
                            } else {
                                view! { <tr class="hidden"></tr> }.into_any()
                            }
                        }}
                    </tbody>

                    <tfoot class="sticky bottom-0 z-20 border-t border-zinc-200 bg-zinc-50/95 text-xs font-medium text-zinc-600 backdrop-blur dark:border-zinc-800 dark:bg-zinc-900/95 dark:text-zinc-300">
                        <tr>
                            <td></td>
                            <td class="px-3 py-2"></td>
                            {columns
                                .iter()
                                .map(|column| {
                                    let key = column.key;
                                    view! {
                                        <td class=move || {
                                            if is_hidden(key) { "hidden".to_string() } else { "px-3 py-2".to_string() }
                                        }>
                                            {move || {
                                                let kind = aggregations.with(|kinds| {
                                                    kinds.get(key).copied().unwrap_or(AggregationKind::None)
                                                });
                                                if kind == AggregationKind::None {
                                                    return view! { <span /> }.into_any();
                                                }
                                                let values: Vec<String> =
                                                    data.with(|rows| rows.iter().map(|row| row.field_value(key)).collect());
                                                match aggregate(kind, &values) {
                                                    Some(value) => view! {
                                                        <span class="flex flex-col leading-tight">
                                                            <span class="text-[10px] uppercase tracking-wide text-zinc-400">{kind.label()}</span>
                                                            <span class="font-mono text-zinc-900 dark:text-zinc-100">{value.display()}</span>
                                                        </span>
                                                    }.into_any(),
                                                    None => view! {
                                                        <span class="text-[10px] text-zinc-400" title="No values to aggregate">
                                                            {kind.label()} " —"
                                                        </span>
                                                    }.into_any(),
                                                }
                                            }}
                                        </td>
                                    }
                                })
                                .collect_view()}
                            <td class="px-3 py-2 text-right text-[10px] uppercase tracking-wide text-zinc-400">
                                "aggregates"
                            </td>
                        </tr>
                    </tfoot>
                </table>
            </div>
        </div>
    }
}

fn render_cell_text(
    key: &'static str,
    value: &str,
    is_badge: bool,
    label: &'static str,
) -> AnyView {
    let value = value.to_string();

    if is_badge {
        let variant = BadgeVariant::for_status(&value);
        return view! { <Badge variant=variant>{value}</Badge> }.into_any();
    }

    if key == "id" {
        return view! {
            <span class="font-mono text-xs text-zinc-500">"#" {value}</span>
        }
        .into_any();
    }

    view! {
        <span class="truncate" title=label>{value}</span>
    }
    .into_any()
}
