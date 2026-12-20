//! The 100k-row virtual data grid with sticky headers, bulk selection and
//! spreadsheet-grade inline editing.

use admin_core::aggregation::{aggregate, AggregationKind};
use admin_core::config::{ColumnLayout, GridDensity};
use admin_core::querying::MAX_SORT_CHAIN;
use admin_core::{
    AdminResource, ColumnDef, EnterprisePolicy, FieldPermission, FieldType, RecordId, Role, Sort,
    SortOrder,
};
use admin_ui::{Badge, BadgeVariant, Button, ButtonSize, ButtonVariant, Checkbox};
use leptos::prelude::*;
use std::collections::{HashMap, HashSet};
use wasm_bindgen::JsCast;

use crate::editing::{
    classify_commit, field_type_for, find_editable_cell, is_inline_editable, resolve_field_types,
    CellEditErrorKind, CellSaveAttempt, CellSaveRequest, CommitClassification, Direction,
    InlineEditingModel,
};
use crate::selection::SelectionController;
use crate::virtualizer::calculate_virtual_window;

#[derive(Clone, Debug, PartialEq, Eq)]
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

/// Width of the two fixed leading cells (expand `w-6` + select `w-10`);
/// pinned-column left offsets are measured from their right edge.
const LEADING_COLUMNS_PX: u32 = 24 + 40;

/// Assumed width for pinned columns that carry no explicit resize yet.
/// The column menu applies it when pinning so sticky offsets are exact.
pub const PINNED_DEFAULT_WIDTH_PX: u32 = 160;

/// Resize-handle clamp range, in pixels.
const COLUMN_MIN_WIDTH_PX: u32 = 64;
const COLUMN_MAX_WIDTH_PX: u32 = 720;

/// In-flight header resize: the column being dragged, plus the pointer's
/// starting position and the cell's starting width.
#[derive(Clone, Copy, Debug)]
struct ResizeDrag {
    key: &'static str,
    start_x: i32,
    start_width: i32,
}

/// Resolves a persisted [`ColumnLayout`] into the grid's display order:
/// pinned keys first (the sticky prefix), then the persisted order, then
/// any column the layout has not seen yet (new resource fields). Unknown
/// keys in the layout are ignored.
fn order_columns<T: AdminResource>(layout: &ColumnLayout) -> Vec<ColumnDef> {
    let defaults = T::columns();
    let mut ordered = Vec::with_capacity(defaults.len());
    let mut placed: HashSet<&'static str> = HashSet::new();
    for key in layout.pinned.iter().chain(layout.order.iter()) {
        if placed.contains(key.as_str()) {
            continue;
        }
        if let Some(column) = defaults.iter().find(|column| column.key == key) {
            placed.insert(column.key);
            ordered.push(column.clone());
        }
    }
    for column in defaults {
        if !placed.contains(column.key) {
            ordered.push(column);
        }
    }
    ordered
}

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

/// Computes the next sort chain for a header click.
///
/// * Plain click: replaces the chain with this column — cycling the sole
///   sorted column through asc → desc → off.
/// * `additive` (Shift+click): toggles this column *within* the chain —
///   append, advance asc → desc, remove — leaving other keys untouched, so
///   secondary sort keys survive.
fn next_sort_chain(current: &[Sort], key: &str, additive: bool) -> Vec<Sort> {
    let position = current.iter().position(|sort| sort.field == key);
    if additive {
        return match position {
            None => {
                // The server rejects chains past MAX_SORT_CHAIN (HTTP 400,
                // published as OpenAPI maxItems); refuse to grow past it so
                // the grid never sends a request it would refuse — an error
                // response would replace the grid and remove the very
                // headers the user needs to shorten the chain again.
                if current.len() >= MAX_SORT_CHAIN {
                    return current.to_vec();
                }
                let mut next = current.to_vec();
                next.push(Sort::asc(key));
                next
            }
            Some(index) => {
                let mut next = current.to_vec();
                match next[index].order {
                    SortOrder::Asc => next[index].order = SortOrder::Desc,
                    SortOrder::Desc => {
                        next.remove(index);
                    }
                }
                next
            }
        };
    }
    match position {
        // Plain click on the only sorted column cycles it: asc → desc → off.
        Some(_) if current.len() == 1 => match current[0].order {
            SortOrder::Asc => vec![Sort {
                field: key.to_string(),
                order: SortOrder::Desc,
            }],
            SortOrder::Desc => Vec::new(),
        },
        // Any other plain click replaces the whole chain with this column.
        _ => vec![Sort::asc(key)],
    }
}

#[allow(clippy::too_many_arguments)]
// Each visible row is cloned into its own set of `'static` view closures; the
// clone is what lets the window borrow the dataset immutably while handlers own
// their record.
#[allow(clippy::redundant_iter_cloned)]
pub fn virtual_data_grid<T: AdminResource>(
    data: Signal<Vec<T>>,
    sorts: Signal<Vec<Sort>>,
    on_sorts_change: Callback<Vec<Sort>>,
    on_edit_row: Callback<T>,
    can_edit: Signal<bool>,
    loading: Signal<bool>,
    role: Signal<Role>,
    selection: SelectionController,
    on_cell_save: Callback<CellSaveRequest>,
    viewport_height: f64,
    row_height: f64,
    overscan: usize,
    // Per-column footer aggregations (`None` kinds are skipped).
    aggregations: Signal<HashMap<String, AggregationKind>>,
    // Column keys the user has hidden through the column picker.
    hidden_columns: Signal<HashSet<String>>,
    // Persisted column layout: display order, pinned-to-left keys and
    // explicit pixel widths (drag-resized headers). `RwSignal` because the
    // resize handle writes widths while dragging.
    column_layout: RwSignal<ColumnLayout>,
    // Row density; `Standard` keeps the `row_height` argument.
    density: Signal<GridDensity>,
    // Optional custom renderer for the expanded row detail; `None` renders
    // the default RBAC-masked field summary.
    detail_renderer: Option<DetailRenderer<T>>,
) -> impl IntoView {
    let (scroll_top, set_scroll_top) = signal(0.0f64);
    // Every colspan counts VISIBLE columns: hiding one must shrink the
    // spacers, empty state and detail row or the table misaligns.
    let col_span = Memo::new(move |_| {
        let hidden = hidden_columns.get();
        T::columns()
            .iter()
            .filter(|column| !hidden.contains(column.key))
            .count()
            + 3
    });
    let detail_span = Memo::new(move |_| col_span.get().saturating_sub(1));
    // Display order for headers, cells, footers and the detail field list.
    let ordered_columns = Memo::new(move |_| order_columns::<T>(&column_layout.get()));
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
    let is_pinned = move |key: &'static str| {
        column_layout.with(|layout| layout.pinned.iter().any(|pinned| pinned == key))
    };
    // Sticky left offsets for the pinned prefix: the fixed leading cells
    // plus every visible column before the pin. Computed once per layout or
    // visibility change — one walk of the display order — instead of once
    // per pinned cell per render (during a resize drag every width write
    // would otherwise rebuild the whole order for every pinned cell).
    let pinned_offsets = Memo::new(move |_| {
        let layout = column_layout.get();
        let hidden = hidden_columns.get();
        let display = order_columns::<T>(&layout);
        let mut offsets = HashMap::new();
        let mut left = LEADING_COLUMNS_PX;
        for column in &display {
            if layout.pinned.iter().any(|pinned| pinned == column.key) {
                offsets.insert(column.key, left);
            }
            if hidden.contains(column.key) {
                continue;
            }
            left += layout
                .widths
                .get(column.key)
                .copied()
                .unwrap_or(PINNED_DEFAULT_WIDTH_PX);
        }
        offsets
    });
    // Per-cell reader: a memo lookup only — no order rebuild, no clone.
    let pinned_offset = move |key: &'static str| -> Option<u32> {
        pinned_offsets.with(|offsets| offsets.get(key).copied())
    };
    // Inline style for a column's cells: explicit width when the header has
    // been resized, and sticky-left positioning when pinned.
    let column_style = move |key: &'static str, header: bool| -> String {
        let pinned = is_pinned(key);
        // Pinned cells always carry an explicit width — a stored resize or
        // the pinned default — so the rendered box matches the sticky `left`
        // offsets, which are measured from exactly those numbers.
        let width = column_layout.with(|layout| match layout.widths.get(key) {
            Some(width) => Some(*width),
            None if pinned => Some(PINNED_DEFAULT_WIDTH_PX),
            None => None,
        });
        let mut style = String::new();
        if let Some(width) = width {
            style.push_str(&format!(
                "width: {width}px; min-width: {width}px; max-width: {width}px; "
            ));
        }
        if pinned {
            // Auto table layout treats width hints on cells as advisory, so
            // clip the content too: a long value must not outgrow the stored
            // width and slide under the next sticky column.
            style.push_str("overflow: hidden; text-overflow: ellipsis; white-space: nowrap; ");
        }
        if let Some(left) = pinned_offset(key) {
            let z_index = if header { 30 } else { 10 };
            style.push_str(&format!(
                "position: sticky; left: {left}px; z-index: {z_index}; "
            ));
        }
        style
    };
    let select_fields = T::editable_select_fields();
    let field_types = StoredValue::new(resolve_field_types::<T>());

    let editing_model = RwSignal::new(InlineEditingModel::default());
    let resize_drag = RwSignal::new(Option::<ResizeDrag>::None);

    let begin_edit_cell = Callback::new(
        move |(cell, draft_override): (ActiveCell, Option<String>)| -> bool {
            if !can_edit.get_untracked() {
                return false;
            }
            let current_role = role.get_untracked();
            let Some(column) = T::columns()
                .into_iter()
                .find(|column| column.key == cell.column)
            else {
                return false;
            };
            if column.readonly {
                return false;
            }
            let field_type = field_types.with_value(|types| field_type_for(types, cell.column));
            if !is_inline_editable(field_type) {
                return false;
            }
            if <T as EnterprisePolicy<T>>::field_permission(&current_role, cell.column)
                != FieldPermission::ReadWrite
            {
                return false;
            }
            let row = data.with_untracked(|rows| {
                rows.iter()
                    .find(|row| row.record_id() == cell.record_id)
                    .cloned()
            });
            let Some(row) = row else {
                return false;
            };
            if <T as EnterprisePolicy<T>>::can_mutate_row(&current_role, &row).is_err() {
                return false;
            }
            let base_value = row.field_value(cell.column);
            editing_model.update(|model| {
                if let Some(draft) = draft_override {
                    model.start_edit_with_draft(cell, base_value, draft, field_type);
                } else {
                    model.start_edit(cell, base_value, field_type);
                }
            });
            true
        },
    );

    let dispatch_save = Callback::new(move |attempt: CellSaveAttempt| {
        let cell_for_complete = attempt.cell.clone();
        let cell_for_fallback = cell_for_complete.clone();
        let token = attempt.token;
        let complete = Callback::new(move |result: Result<(), String>| {
            let _ = editing_model.try_update(|model| {
                model.complete_save(&cell_for_complete, token, result);
            });
        });
        let request = CellSaveRequest {
            record_id: attempt.cell.record_id.clone(),
            column: attempt.cell.column,
            value: attempt.draft.clone(),
            previous_value: attempt.previous_value.clone(),
            complete,
        };
        if on_cell_save.try_run(request).is_none() {
            let _ = editing_model.try_update(|model| {
                model.complete_save(
                    &cell_for_fallback,
                    token,
                    Err("Grid is no longer available".to_string()),
                );
            });
        }
    });

    let navigate_from = Callback::new(move |(from_cell, direction): (ActiveCell, Direction)| {
        let current_role = role.get_untracked();
        let editable = can_edit.get_untracked();
        let target = data.with_untracked(|rows| {
            ordered_columns.with(|ordered| {
                hidden_columns.with(|hidden| {
                    find_editable_cell::<T>(
                        rows,
                        ordered,
                        hidden,
                        &current_role,
                        &from_cell,
                        direction,
                        editable,
                    )
                })
            })
        });
        if let Some(target) = target {
            begin_edit_cell.run((target, None));
        }
    });

    let commit_session = Callback::new(
        move |(expected_cell, generation, direction): (ActiveCell, u64, Option<Direction>)| {
            let Some(session) = editing_model.with_untracked(|model| {
                model
                    .session()
                    .filter(|session| {
                        session.generation == generation && session.cell == expected_cell
                    })
                    .cloned()
            }) else {
                return;
            };
            let row = data.with_untracked(|rows| {
                rows.iter()
                    .find(|row| row.record_id() == expected_cell.record_id)
                    .cloned()
            });
            let Some(row) = row else {
                editing_model.update(|model| {
                    model.set_stale_error(
                        generation,
                        format!("Record #{} is no longer available", expected_cell.record_id),
                    );
                });
                return;
            };
            let current_value = row.field_value(expected_cell.column);
            let has_changed = session.draft != session.base_value;
            match classify_commit(has_changed, true, &current_value, &session.base_value, true) {
                CommitClassification::Stale => {
                    editing_model.update(|model| {
                        model.set_stale_error(
                            generation,
                            "This record changed externally. Retry to save against the latest value.",
                        );
                    });
                    return;
                }
                CommitClassification::Unchanged => {
                    editing_model.update(|model| {
                        model.cancel_edit(generation);
                    });
                }
                CommitClassification::Valid => {
                    if let Err(message) =
                        T::validate_field_value(&row, expected_cell.column, &session.draft)
                    {
                        editing_model.update(|model| {
                            model.set_validation_error(generation, message);
                        });
                        return;
                    }
                    let mut attempt = None;
                    editing_model.update(|model| {
                        attempt = model.begin_save(generation);
                    });
                    let Some(attempt) = attempt else {
                        return;
                    };
                    dispatch_save.run(attempt);
                }
            }
            if let Some(direction) = direction {
                navigate_from.run((expected_cell, direction));
            }
        },
    );

    let retry_stale_session =
        Callback::new(move |(expected_cell, generation): (ActiveCell, u64)| {
            let Some(session) = editing_model.with_untracked(|model| {
                model
                    .session()
                    .filter(|session| {
                        session.generation == generation && session.cell == expected_cell
                    })
                    .cloned()
            }) else {
                return;
            };
            let row = data.with_untracked(|rows| {
                rows.iter()
                    .find(|row| row.record_id() == expected_cell.record_id)
                    .cloned()
            });
            let Some(row) = row else {
                editing_model.update(|model| {
                    model.set_stale_error(
                        generation,
                        format!("Record #{} is no longer available", expected_cell.record_id),
                    );
                });
                return;
            };
            let current_value = row.field_value(expected_cell.column);
            editing_model.update(|model| {
                model.rebase_session(generation, current_value);
            });
            if let Err(message) =
                T::validate_field_value(&row, expected_cell.column, &session.draft)
            {
                editing_model.update(|model| {
                    model.set_validation_error(generation, message);
                });
                return;
            }
            let mut attempt = None;
            editing_model.update(|model| {
                attempt = model.begin_save(generation);
            });
            if let Some(attempt) = attempt {
                dispatch_save.run(attempt);
            }
        });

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

    let handle_sort = move |key: &'static str, sortable: bool, additive: bool| {
        if !sortable {
            return;
        }
        on_sorts_change.run(next_sort_chain(&sorts.get(), key, additive));
    };

    let i18n = admin_ui::use_i18n();
    view! {
        <div class="relative overflow-hidden rounded-md border border-zinc-200 bg-white shadow-xs dark:border-zinc-800 dark:bg-zinc-950">
            <div class="flex flex-wrap items-center justify-between gap-3 border-b border-zinc-800 bg-zinc-900 px-4 py-2 font-mono text-xs text-zinc-100">
                <div class="flex items-center gap-6">
                    <span>
                        {move || format!("{} ", i18n.t("grid.total_rows"))}
                        <strong class="text-emerald-400">
                            {move || i18n.format_count(data.with(Vec::len) as u64)}
                        </strong>
                    </span>
                    <span>
                        {move || format!("{} ", i18n.t("grid.dom_rows"))}
                        <strong class="text-amber-400">
                            {move || i18n.format_count(metrics.get().visible_count as u64)}
                        </strong>
                    </span>
                    <span>
                        {move || format!("{} ", i18n.t("grid.window"))}
                        <span class="text-zinc-400">
                            {move || {
                                let metrics = metrics.get();
                                format!(
                                    "{}..{}",
                                    i18n.format_count(metrics.start_index as u64),
                                    i18n.format_count(metrics.end_index as u64)
                                )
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
                                    <span class="font-semibold text-sky-400">
                                        {i18n.format_count(count as u64)} " " {i18n.t("grid.selected_suffix")}
                                    </span>
                                    <button
                                        type="button"
                                        class="cursor-pointer text-xs text-zinc-400 underline hover:text-white"
                                        on:click=move |_| selection.clear()
                                    >
                                        {i18n.t("action.clear")}
                                    </button>
                                </span>
                            }.into_any()
                        } else if loading.get() {
                            view! {
                                <span class="animate-pulse text-sky-400">
                                    {i18n.t("grid.loading_records")}
                                </span>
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
                            <th class="sticky left-0 z-30 w-6 p-1 text-center"></th>
                            <th class="sticky left-6 z-30 w-10 p-3 text-center">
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
                            {move || ordered_columns
                                .get()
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
                                                    let mut classes =
                                                        format!("relative p-3 transition-colors {cursor}");
                                                    if is_pinned(key) {
                                                        classes
                                                            .push_str(" bg-zinc-50 dark:bg-zinc-900");
                                                    }
                                                    classes
                                                }
                                            }
                                            style=move || column_style(key, true)
                                            title=if sortable {
                                                "Click to sort · Shift+click to add a secondary sort"
                                            } else {
                                                ""
                                            }
                                            on:click=move |event: web_sys::MouseEvent| {
                                                handle_sort(key, sortable, event.shift_key())
                                            }
                                        >
                                            <div class="flex items-center gap-1">
                                                <span>{label}</span>
                                                {move || {
                                                    let chain = sorts.get();
                                                    match chain
                                                        .iter()
                                                        .position(|sort| sort.field == key)
                                                    {
                                                        Some(index) => {
                                                            let arrow = if chain[index].order
                                                                == SortOrder::Desc
                                                            {
                                                                "↓"
                                                            } else {
                                                                "↑"
                                                            };
                                                            // Numbered badges show the
                                                            // priority when several keys
                                                            // are active.
                                                            let priority = if chain.len() > 1 {
                                                                format!("{}", index + 1)
                                                            } else {
                                                                String::new()
                                                            };
                                                            view! {
                                                                <span class="flex items-center gap-0.5 text-zinc-900 dark:text-zinc-100">
                                                                    <span>{arrow}</span>
                                                                    {if priority.is_empty() {
                                                                        view! { <span /> }.into_any()
                                                                    } else {
                                                                        view! {
                                                                            <span class="rounded bg-indigo-500 px-1 text-[9px] font-bold leading-4 text-white">
                                                                                {priority}
                                                                            </span>
                                                                        }
                                                                        .into_any()
                                                                    }}
                                                                </span>
                                                            }
                                                            .into_any()
                                                        }
                                                        None if sortable => view! {
                                                            <span class="text-zinc-300 dark:text-zinc-700">"↕"</span>
                                                        }
                                                        .into_any(),
                                                        _ => view! { <span /> }.into_any(),
                                                    }
                                                }}
                                            </div>
                                            <span
                                                class="absolute inset-y-0 right-0 w-1.5 cursor-col-resize touch-none hover:bg-indigo-500/70"
                                                title=move || i18n.t("grid.resize_hint")
                                                on:click=move |event: web_sys::MouseEvent| {
                                                    event.stop_propagation()
                                                }
                                                on:pointerdown=move |event: web_sys::PointerEvent| {
                                                    event.stop_propagation();
                                                    event.prevent_default();
                                                    let start_x = event.client_x();
                                                    let start_width = event
                                                        .target()
                                                        .and_then(|target| {
                                                            target.dyn_into::<web_sys::Element>().ok()
                                                        })
                                                        .and_then(|element| {
                                                            element.closest("th").ok().flatten()
                                                        })
                                                        .and_then(|header| {
                                                            header.dyn_into::<web_sys::HtmlElement>().ok()
                                                        })
                                                        .map(|header| header.offset_width())
                                                        .unwrap_or_default();
                                                    if start_width > 0 {
                                                        resize_drag.set(Some(ResizeDrag {
                                                            key,
                                                            start_x,
                                                            start_width,
                                                        }));
                                                    }
                                                    if let Some(target) = event.target() {
                                                        if let Ok(element) =
                                                            target.dyn_into::<web_sys::Element>()
                                                        {
                                                            let _ = element.set_pointer_capture(
                                                                event.pointer_id(),
                                                            );
                                                        }
                                                    }
                                                }
                                                on:pointermove=move |event: web_sys::PointerEvent| {
                                                    if let Some(drag) = resize_drag.get_untracked() {
                                                        if drag.key == key {
                                                            let width = (drag.start_width
                                                                + event.client_x()
                                                                - drag.start_x)
                                                                .clamp(
                                                                    COLUMN_MIN_WIDTH_PX as i32,
                                                                    COLUMN_MAX_WIDTH_PX as i32,
                                                                )
                                                                as u32;
                                                            column_layout.update(|layout| {
                                                                layout
                                                                    .widths
                                                                    .insert(key.to_string(), width);
                                                            });
                                                        }
                                                    }
                                                }
                                                on:pointerup=move |_event: web_sys::PointerEvent| {
                                                    resize_drag.set(None)
                                                }
                                                on:pointercancel=move |_event: web_sys::PointerEvent| {
                                                    resize_drag.set(None)
                                                }
                                            />
                                        </th>
                                    }
                                })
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
                                        <td colspan=col_span.get() class="border-0 p-0"></td>
                                    </tr>
                                }.into_any()
                            } else {
                                view! { <tr class="hidden"></tr> }.into_any()
                            }
                        }}

                        {move || {
                            let window = metrics.get();
                            let cols = ordered_columns.get();
                            let current_role = role.get();
                            let is_loading = loading.get();

                            data.with(|rows| {
                                if rows.is_empty() {
                                    return view! {
                                        <tr>
                                            <td colspan=col_span.get() class="p-12 text-center text-zinc-400">
                                                {if is_loading {
                                                    view! {
                                                        <span class="inline-flex animate-pulse items-center gap-2 text-indigo-500 dark:text-indigo-400">
                                                            <span class="inline-block h-2 w-2 rounded-full bg-indigo-500"></span>
                                                            {i18n.t("grid.loading_records")}
                                                        </span>
                                                    }.into_any()
                                                } else {
                                                    view! { <span>{i18n.t("grid.empty_matching")}</span> }.into_any()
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
                                                <td class="sticky left-0 z-10 bg-white p-1 text-center dark:bg-zinc-950">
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
                                                <td class="sticky left-6 z-10 bg-white px-3 text-center dark:bg-zinc-950">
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
                                                        let field_type = field_types.with_value(|types| {
                                                            field_type_for(types, key)
                                                        });
                                                        let cell_identity = ActiveCell {
                                                            record_id: id_for_cell.clone(),
                                                            column: key,
                                                        };
                                                        let cell_for_dblclick = cell_identity.clone();
                                                        let model_key: (RecordId, &'static str) =
                                                            (id_for_cell.clone(), key);
                                                        let editing_key = Memo::new({
                                                            let cell_identity = cell_identity.clone();
                                                            move |_| {
                                                                editing_model.with(|model| {
                                                                    model
                                                                        .session()
                                                                        .filter(|session| {
                                                                            session.cell == cell_identity
                                                                        })
                                                                        .map(|session| {
                                                                            (session.cell.clone(), session.generation)
                                                                        })
                                                                })
                                                            }
                                                        });
                                                        let pending_memo = Memo::new({
                                                            let model_key = model_key.clone();
                                                            move |_| {
                                                                editing_model.with(|model| {
                                                                    model.is_pending(&model_key)
                                                                })
                                                            }
                                                        });
                                                        let cell_error_memo = Memo::new({
                                                            let model_key = model_key.clone();
                                                            move |_| {
                                                                editing_model.with(|model| {
                                                                    model.error_for(&model_key).cloned()
                                                                })
                                                            }
                                                        });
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
                                                                    } else {
                                                                        let mut classes = if density
                                                                            .get()
                                                                            == GridDensity::Compact
                                                                        {
                                                                            "relative max-w-[18rem] px-2 py-0.5 text-xs text-zinc-700 dark:text-zinc-300"
                                                                                .to_string()
                                                                        } else {
                                                                            "relative max-w-[18rem] px-3 text-zinc-700 dark:text-zinc-300"
                                                                                .to_string()
                                                                        };
                                                                        if is_pinned(key) {
                                                                            classes.push_str(
                                                                                " bg-white dark:bg-zinc-950",
                                                                            );
                                                                        }
                                                                        if editing_key.get().is_some()
                                                                            || cell_error_memo.get().is_some()
                                                                        {
                                                                            classes.push_str(" overflow-visible");
                                                                        } else {
                                                                            classes.push_str(" truncate");
                                                                        }
                                                                        classes
                                                                    }
                                                                }
                                                                style=move || column_style(key, false)
                                                                on:dblclick=move |_| {
                                                                    begin_edit_cell.run((cell_for_dblclick.clone(), None));
                                                                }
                                                            >
                                                                {move || {
                                                                    if let Some((cell, generation)) = editing_key.get() {
                                                                        let editor_error_id = format!(
                                                                            "grid-cell-error-{}-{key}",
                                                                            cell.record_id
                                                                        );
                                                                        let editor_error_id_for_attr = editor_error_id.clone();
                                                                        let editor_error_id_for_alert = editor_error_id.clone();
                                                                        let cell_for_keydown = cell.clone();
                                                                        let cell_for_blur = cell.clone();
                                                                        let cell_for_select_commit = cell.clone();
                                                                        let cell_for_select_keydown = cell.clone();
                                                                        let cell_for_error_retry = cell.clone();
                                                                        let session_has_error = move || {
                                                                            editing_model.with(|model| {
                                                                                model
                                                                                    .session()
                                                                                    .filter(|session| session.generation == generation)
                                                                                    .and_then(|session| session.error.as_ref())
                                                                                    .is_some()
                                                                            })
                                                                        };
                                                                        let draft_value = move || {
                                                                            editing_model.with(|model| {
                                                                                model
                                                                                    .session()
                                                                                    .filter(|session| session.generation == generation)
                                                                                    .map(|session| session.draft.clone())
                                                                                    .unwrap_or_default()
                                                                            })
                                                                        };
                                                                        let uses_select = matches!(
                                                                            field_type,
                                                                            FieldType::Boolean
                                                                                | FieldType::NullableBoolean
                                                                                | FieldType::Select
                                                                        );
                                                                        let editor_input_class = move || {
                                                                            if session_has_error() {
                                                                                "h-7 w-full rounded border border-rose-500 bg-white px-2 font-mono text-xs text-zinc-900 ring-2 ring-rose-500/30 focus:outline-none dark:bg-zinc-900 dark:text-white"
                                                                            } else {
                                                                                "h-7 w-full rounded border border-indigo-500 bg-white px-2 font-mono text-xs text-zinc-900 ring-2 ring-indigo-500/30 focus:outline-none dark:bg-zinc-900 dark:text-white"
                                                                            }
                                                                        };
                                                                        let editor_select_class = move || {
                                                                            if session_has_error() {
                                                                                "h-7 w-full rounded border border-rose-500 bg-white px-1 text-xs text-zinc-900 ring-2 ring-rose-500/30 focus:outline-none dark:bg-zinc-900 dark:text-white"
                                                                            } else {
                                                                                "h-7 w-full rounded border border-indigo-500 bg-white px-1 text-xs text-zinc-900 focus:outline-none dark:bg-zinc-900 dark:text-white"
                                                                            }
                                                                        };
                                                                        let error_view = move || {
                                                                            let error = editing_model.with(|model| {
                                                                                model
                                                                                    .session()
                                                                                    .filter(|session| session.generation == generation)
                                                                                    .and_then(|session| session.error.clone())
                                                                            });
                                                                            error.map(|error| {
                                                                                let is_stale = error.kind
                                                                                    == CellEditErrorKind::Stale;
                                                                                let retry_cell = cell_for_error_retry.clone();
                                                                                view! {
                                                                                    <div
                                                                                        id=editor_error_id_for_alert.clone()
                                                                                        role="alert"
                                                                                        class="absolute left-0 top-full z-50 mt-1 w-64 rounded-md border border-rose-300 bg-white p-2 text-xs shadow-lg dark:border-rose-800 dark:bg-zinc-900"
                                                                                    >
                                                                                        <p class="text-rose-700 dark:text-rose-300">
                                                                                            {error.message}
                                                                                        </p>
                                                                                        {is_stale.then(|| view! {
                                                                                            <button
                                                                                                type="button"
                                                                                                class="mt-2 rounded border border-zinc-300 px-2 py-0.5 text-[11px] dark:border-zinc-700"
                                                                                                on:mousedown=move |ev: web_sys::MouseEvent| ev.prevent_default()
                                                                                                on:click=move |_| {
                                                                                                    retry_stale_session.run((retry_cell.clone(), generation));
                                                                                                }
                                                                                            >
                                                                                                "Retry"
                                                                                            </button>
                                                                                        })}
                                                                                    </div>
                                                                                }
                                                                            })
                                                                        };

                                                                        let editor = if uses_select {
                                                                            let select_options: Vec<(&'static str, &'static str)> =
                                                                                match field_type {
                                                                                    FieldType::Boolean => vec![
                                                                                        ("true", "true"),
                                                                                        ("false", "false"),
                                                                                    ],
                                                                                    FieldType::NullableBoolean => vec![
                                                                                        ("", "—"),
                                                                                        ("true", "true"),
                                                                                        ("false", "false"),
                                                                                    ],
                                                                                    _ => options
                                                                                        .iter()
                                                                                        .map(|option| (*option, *option))
                                                                                        .collect(),
                                                                                };
                                                                            let option_views = select_options
                                                                                .into_iter()
                                                                                .map(|(value, label)| {
                                                                                    view! {
                                                                                        <option
                                                                                            value=value
                                                                                            selected=move || draft_value() == value
                                                                                        >
                                                                                            {label}
                                                                                        </option>
                                                                                    }
                                                                                })
                                                                                .collect_view();
                                                                            view! {
                                                                                <select
                                                                                    autofocus=true
                                                                                    class=editor_select_class
                                                                                    prop:value=draft_value
                                                                                    aria-invalid=move || session_has_error().then_some("true")
                                                                                    aria-describedby=move || {
                                                                                        session_has_error()
                                                                                            .then(|| editor_error_id_for_attr.clone())
                                                                                    }
                                                                                    on:change=move |event| {
                                                                                        let value = event_target_value(&event);
                                                                                        editing_model.update(|model| {
                                                                                            model.set_draft(generation, value);
                                                                                        });
                                                                                        commit_session.run((
                                                                                            cell_for_select_commit.clone(),
                                                                                            generation,
                                                                                            None,
                                                                                        ));
                                                                                    }
                                                                                    on:keydown=move |event| {
                                                                                        match event.key().as_str() {
                                                                                            "Escape" => {
                                                                                                event.prevent_default();
                                                                                                editing_model.update(|model| {
                                                                                                    model.cancel_edit(generation);
                                                                                                });
                                                                                            }
                                                                                            "Tab" => {
                                                                                                event.prevent_default();
                                                                                                let direction = if event.shift_key() {
                                                                                                    Direction::Left
                                                                                                } else {
                                                                                                    Direction::Right
                                                                                                };
                                                                                                commit_session.run((
                                                                                                    cell_for_select_keydown.clone(),
                                                                                                    generation,
                                                                                                    Some(direction),
                                                                                                ));
                                                                                            }
                                                                                            "Enter" => {
                                                                                                event.prevent_default();
                                                                                                commit_session.run((
                                                                                                    cell_for_select_keydown.clone(),
                                                                                                    generation,
                                                                                                    Some(Direction::Down),
                                                                                                ));
                                                                                            }
                                                                                            _ => {}
                                                                                        }
                                                                                    }
                                                                                >
                                                                                    {option_views}
                                                                                </select>
                                                                            }
                                                                            .into_any()
                                                                        } else {
                                                                            let input_type = match field_type {
                                                                                FieldType::Email => "email",
                                                                                FieldType::Number => "number",
                                                                                FieldType::Date => "date",
                                                                                _ => "text",
                                                                            };
                                                                            let step_attr = move || {
                                                                                (field_type == FieldType::Number)
                                                                                    .then_some("any")
                                                                            };
                                                                            view! {
                                                                                <input
                                                                                    type=input_type
                                                                                    step=step_attr
                                                                                    autofocus=true
                                                                                    class=editor_input_class
                                                                                    prop:value=draft_value
                                                                                    aria-invalid=move || session_has_error().then_some("true")
                                                                                    aria-describedby=move || {
                                                                                        session_has_error()
                                                                                            .then(|| editor_error_id_for_attr.clone())
                                                                                    }
                                                                                    on:input=move |event| {
                                                                                        let value = event_target_value(&event);
                                                                                        editing_model.update(|model| {
                                                                                            model.set_draft(generation, value);
                                                                                        });
                                                                                    }
                                                                                    on:keydown=move |event| {
                                                                                        match event.key().as_str() {
                                                                                            "Enter" => {
                                                                                                event.prevent_default();
                                                                                                commit_session.run((
                                                                                                    cell_for_keydown.clone(),
                                                                                                    generation,
                                                                                                    Some(Direction::Down),
                                                                                                ));
                                                                                            }
                                                                                            "Tab" => {
                                                                                                event.prevent_default();
                                                                                                let direction = if event.shift_key() {
                                                                                                    Direction::Left
                                                                                                } else {
                                                                                                    Direction::Right
                                                                                                };
                                                                                                commit_session.run((
                                                                                                    cell_for_keydown.clone(),
                                                                                                    generation,
                                                                                                    Some(direction),
                                                                                                ));
                                                                                            }
                                                                                            "ArrowUp" => {
                                                                                                event.prevent_default();
                                                                                                commit_session.run((
                                                                                                    cell_for_keydown.clone(),
                                                                                                    generation,
                                                                                                    Some(Direction::Up),
                                                                                                ));
                                                                                            }
                                                                                            "ArrowDown" => {
                                                                                                event.prevent_default();
                                                                                                commit_session.run((
                                                                                                    cell_for_keydown.clone(),
                                                                                                    generation,
                                                                                                    Some(Direction::Down),
                                                                                                ));
                                                                                            }
                                                                                            "Escape" => {
                                                                                                event.prevent_default();
                                                                                                editing_model.update(|model| {
                                                                                                    model.cancel_edit(generation);
                                                                                                });
                                                                                            }
                                                                                            _ => {}
                                                                                        }
                                                                                    }
                                                                                    on:blur=move |_| {
                                                                                        commit_session.run((
                                                                                            cell_for_blur.clone(),
                                                                                            generation,
                                                                                            None,
                                                                                        ));
                                                                                    }
                                                                                />
                                                                            }
                                                                            .into_any()
                                                                        };

                                                                        view! {
                                                                            <div class="relative w-full">
                                                                                {editor}
                                                                                {error_view}
                                                                            </div>
                                                                        }
                                                                        .into_any()
                                                                    } else {
                                                                        let pending = pending_memo.get();
                                                                        let error = cell_error_memo.get();
                                                                        let display = match permission {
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
                                                                        };
                                                                        let pending_view = pending.then(|| {
                                                                            view! {
                                                                                <span
                                                                                    class="inline-block h-2 w-2 shrink-0 animate-pulse rounded-full bg-indigo-500"
                                                                                    title="Saving…"
                                                                                ></span>
                                                                            }
                                                                        });
                                                                        let error_view = error.map(|error| {
                                                                            let error_message = error.message;
                                                                            let error_title = error_message.clone();
                                                                            let draft = error.draft;
                                                                            let draft_display = format!("Draft: {draft}");
                                                                            let draft_title = draft_display.clone();
                                                                            let retry_draft = draft;
                                                                            let cell_retry = cell_identity.clone();
                                                                            let dismiss_key = model_key.clone();
                                                                            view! {
                                                                                <span
                                                                                    class="shrink-0 font-bold text-rose-600"
                                                                                    title=error_title
                                                                                >
                                                                                    "!"
                                                                                </span>
                                                                                <div
                                                                                    role="alert"
                                                                                    class="absolute left-0 top-full z-50 mt-1 w-64 rounded-md border border-rose-300 bg-white p-2 text-xs shadow-lg dark:border-rose-800 dark:bg-zinc-900"
                                                                                >
                                                                                    <p class="font-medium text-rose-700 dark:text-rose-300">
                                                                                        {error_message}
                                                                                    </p>
                                                                                    <p
                                                                                        class="mt-1 truncate font-mono text-[11px] text-zinc-500"
                                                                                        title=draft_title
                                                                                    >
                                                                                        {draft_display}
                                                                                    </p>
                                                                                    <div class="mt-2 flex items-center gap-2">
                                                                                        <button
                                                                                            type="button"
                                                                                            class="rounded border border-zinc-300 px-2 py-0.5 text-[11px] dark:border-zinc-700"
                                                                                            on:mousedown=move |ev: web_sys::MouseEvent| ev.prevent_default()
                                                                                            on:click=move |_| {
                                                                                                begin_edit_cell.run((
                                                                                                    cell_retry.clone(),
                                                                                                    Some(retry_draft.clone()),
                                                                                                ));
                                                                                            }
                                                                                        >
                                                                                            "Retry"
                                                                                        </button>
                                                                                        <button
                                                                                            type="button"
                                                                                            class="rounded border border-zinc-300 px-2 py-0.5 text-[11px] dark:border-zinc-700"
                                                                                            on:click=move |_| {
                                                                                                editing_model.update(|model| {
                                                                                                    model.dismiss_error(&dismiss_key);
                                                                                                });
                                                                                            }
                                                                                        >
                                                                                            "Dismiss"
                                                                                        </button>
                                                                                    </div>
                                                                                </div>
                                                                            }
                                                                        });
                                                                        view! {
                                                                            <div class="relative flex w-full items-center gap-1 overflow-visible">
                                                                                <span class=move || {
                                                                                    if pending_memo.get() {
                                                                                        "min-w-0 flex-1 truncate opacity-60"
                                                                                    } else {
                                                                                        "min-w-0 flex-1 truncate"
                                                                                    }
                                                                                }>
                                                                                    {display}
                                                                                </span>
                                                                                {pending_view}
                                                                                {error_view}
                                                                            </div>
                                                                        }
                                                                        .into_any()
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
                                                        {move || i18n.t("action.quick_edit")}
                                                    </Button>
                                                </td>
                                            </tr>

                                            {move || {
                                                let detail = row_for_detail.clone();
                                                is_expanded.get().then(|| {
                                                    let fields = ordered_columns
                                                        .get()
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
                                                            <td colspan=detail_span.get() class="px-3 py-3">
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
                                        <td colspan=col_span.get() class="border-0 p-0"></td>
                                    </tr>
                                }.into_any()
                            } else {
                                view! { <tr class="hidden"></tr> }.into_any()
                            }
                        }}
                    </tbody>

                    <tfoot class="sticky bottom-0 z-20 border-t border-zinc-200 bg-zinc-50/95 text-xs font-medium text-zinc-600 backdrop-blur dark:border-zinc-800 dark:bg-zinc-900/95 dark:text-zinc-300">
                        <tr>
                            <td class="sticky left-0 z-10"></td>
                            <td class="sticky left-6 z-10 px-3 py-2"></td>
                            {move || ordered_columns
                                .get()
                                .iter()
                                .map(|column| {
                                    let key = column.key;
                                    view! {
                                        <td
                                            class=move || {
                                                if is_hidden(key) {
                                                    "hidden".to_string()
                                                } else {
                                                    let mut classes = "px-3 py-2".to_string();
                                                    if is_pinned(key) {
                                                        classes.push_str(
                                                            " bg-zinc-50/95 dark:bg-zinc-900/95",
                                                        );
                                                    }
                                                    classes
                                                }
                                            }
                                            style=move || column_style(key, false)
                                        >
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
                                                            <span class="text-[10px] uppercase tracking-wide text-zinc-400">
                                                                {admin_ui::aggregation_label(&i18n, kind)}
                                                            </span>
                                                            <span class="font-mono text-zinc-900 dark:text-zinc-100">{value.display()}</span>
                                                        </span>
                                                    }.into_any(),
                                                    None => view! {
                                                        <span
                                                            class="text-[10px] text-zinc-400"
                                                            title=i18n.t("grid.no_aggregate_values")
                                                        >
                                                            {admin_ui::aggregation_label(&i18n, kind)} " —"
                                                        </span>
                                                    }.into_any(),
                                                }
                                            }}
                                        </td>
                                    }
                                })
                                .collect_view()}
                            <td class="px-3 py-2 text-right text-[10px] uppercase tracking-wide text-zinc-400">
                                {move || i18n.t("grid.aggregates")}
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

#[cfg(test)]
mod tests {
    use super::*;
    use admin_core::resource::ColumnDef;

    #[derive(Clone)]
    struct TestResource;

    impl AdminResource for TestResource {
        const RESOURCE_NAME: &'static str = "test";
        const RESOURCE_LABEL: &'static str = "Test";
        const RESOURCE_ICON: &'static str = "T";

        fn record_id(&self) -> RecordId {
            RecordId::Number(0)
        }

        fn field_value(&self, _key: &str) -> String {
            String::new()
        }

        fn columns() -> Vec<ColumnDef> {
            ["id", "name", "status"]
                .into_iter()
                .map(|key| ColumnDef {
                    key: Box::leak(key.to_string().into_boxed_str()),
                    label: "",
                    sortable: true,
                    searchable: false,
                    is_badge: false,
                    readonly: false,
                })
                .collect()
        }
    }

    #[test]
    fn order_columns_pins_first_then_layout_then_new_columns() {
        // A resource with columns id, name, status (Item-like order below is
        // not assumed — the test resource defines its own order).
        let layout = ColumnLayout {
            order: vec!["status".into(), "id".into(), "ghost".into()],
            pinned: vec!["name".into()],
            widths: HashMap::new(),
        };
        let ordered = order_columns::<TestResource>(&layout)
            .into_iter()
            .map(|column| column.key)
            .collect::<Vec<_>>();
        // Pinned prefix first, then the persisted order (unknown key
        // dropped), then columns the layout has never seen.
        assert_eq!(ordered, vec!["name", "status", "id"]);
    }

    #[test]
    fn plain_click_cycles_and_replaces() {
        // Nothing → this column asc.
        assert_eq!(next_sort_chain(&[], "name", false), vec![Sort::asc("name")]);
        // Sole column cycles asc → desc → off.
        let asc = vec![Sort::asc("name")];
        assert_eq!(
            next_sort_chain(&asc, "name", false),
            vec![Sort::desc("name")]
        );
        let desc = vec![Sort::desc("name")];
        assert_eq!(next_sort_chain(&desc, "name", false), Vec::<Sort>::new());
        // A different column replaces the chain entirely.
        let multi = vec![Sort::asc("name"), Sort::desc("id")];
        assert_eq!(
            next_sort_chain(&multi, "status", false),
            vec![Sort::asc("status")]
        );
        // Plain click on a column already in a multi-chain collapses to it.
        assert_eq!(
            next_sort_chain(&multi, "name", false),
            vec![Sort::asc("name")]
        );
    }

    #[test]
    fn shift_click_builds_and_toggles_priority_chain() {
        // Append as secondary key, then advance it, then remove it.
        let step1 = next_sort_chain(&[Sort::asc("status")], "id", true);
        assert_eq!(step1, vec![Sort::asc("status"), Sort::asc("id")]);
        let step2 = next_sort_chain(&step1, "id", true);
        assert_eq!(step2, vec![Sort::asc("status"), Sort::desc("id")]);
        let step3 = next_sort_chain(&step2, "id", true);
        assert_eq!(step3, vec![Sort::asc("status")]);
        // Primary keys can be appended to as well.
        let extended = next_sort_chain(&[], "status", true);
        let extended = next_sort_chain(&extended, "name", true);
        let extended = next_sort_chain(&extended, "id", true);
        assert_eq!(
            extended,
            vec![Sort::asc("status"), Sort::asc("name"), Sort::asc("id")]
        );
        // Plain click on a different key still resets the whole chain.
        assert_eq!(
            next_sort_chain(&extended, "name", false),
            vec![Sort::asc("name")]
        );
    }

    #[test]
    fn next_sort_chain_refuses_to_grow_past_the_published_bound() {
        let full = (0..MAX_SORT_CHAIN)
            .map(|index| Sort::asc(format!("f{index}")))
            .collect::<Vec<_>>();

        // A new Shift+click at the bound is a no-op: the server would
        // answer HTTP 400, and an error page would remove the headers the
        // user needs to shorten the chain again.
        assert_eq!(next_sort_chain(&full, "extra", true).len(), MAX_SORT_CHAIN);

        // Keys already in the chain still cycle at the bound.
        let toggled = next_sort_chain(&full, "f0", true);
        assert_eq!(toggled[0].order, SortOrder::Desc);
        assert_eq!(toggled.len(), MAX_SORT_CHAIN);
    }
}
