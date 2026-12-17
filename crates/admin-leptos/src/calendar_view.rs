//! Month calendar view with drag-and-drop rescheduling.
//!
//! The calendar buckets records by their **real** date field: the resource
//! declares one with `#[admin(calendar = "field")]`, and `CivilDate::parse`
//! validates each value. Rows whose date is missing or unparseable are counted
//! and surfaced separately — they are never dropped, and no row is placed on a
//! day derived from its index.
//!
//! When the user can edit and the calendar column is not `readonly`, both dated
//! and undated chips can be dragged onto any day cell to reschedule via
//! `on_reschedule` (matching `kanban_board`'s `(id, field, value)` callback).
//!
//! The grid itself (leap years, month lengths, Monday-based weeks) comes from
//! `admin_core::calendar`, which is unit-tested against known dates.

use admin_core::calendar::{month_grid, CivilDate, MonthGrid};
use admin_core::{AdminResource, RecordId};
use leptos::prelude::*;
use std::collections::BTreeMap;
use std::sync::Arc;
use wasm_bindgen::JsCast;

/// Records shown inside one day cell before the "+N more" summary appears.
const CHIPS_PER_DAY: usize = 3;

/// Undated records rendered as clickable/draggable chips before "+N more".
const MAX_UNDATED_CHIPS: usize = 20;

/// Lowercase MIME tag placed on `DataTransfer` during a calendar chip drag so
/// external drops (such as files) cannot match stale drag state if the source
/// chip unmounted before `dragend`.
const DRAG_MIME: &str = "application/x-rust-admin-record-id";

const MIN_YEAR_MONTH: i32 = 12; // 0001-01
const MAX_YEAR_MONTH: i32 = 9999 * 12 + 11; // 9999-12

/// Wrapper allowing a `Memo` to cache an `Arc<T>` without requiring `T: PartialEq`.
/// `Memo` only invokes `eq` after recomputing on a dependency change, so
/// returning `false` always notifies subscribers when `data` updates while
/// keeping month navigation and multi-reader reads strictly cached.
struct AlwaysNotify<T>(Arc<T>);

impl<T> Clone for AlwaysNotify<T> {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

impl<T> PartialEq for AlwaysNotify<T> {
    fn eq(&self, _other: &Self) -> bool {
        false
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Bucket<T> {
    total: usize,
    visible: Vec<T>,
}

impl<T> Default for Bucket<T> {
    fn default() -> Self {
        Self {
            total: 0,
            visible: Vec::new(),
        }
    }
}

impl<T: Clone> Bucket<T> {
    fn push(&mut self, item: &T, limit: usize) {
        self.total += 1;
        if self.visible.len() < limit {
            self.visible.push(item.clone());
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct CalendarIndex<T> {
    days: BTreeMap<CivilDate, Bucket<T>>,
    undated: Bucket<T>,
    total_rows: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct DraggedRecord {
    id: RecordId,
    raw_date: String,
}

/// Today's date on this machine, used only to choose the initial month.
fn today() -> CivilDate {
    let now = js_sys::Date::new_0();
    CivilDate::new(
        now.get_full_year() as i32,
        now.get_month() + 1,
        now.get_date(),
    )
    .unwrap_or(CivilDate {
        year: 2026,
        month: 1,
        day: 1,
    })
}

fn shift_month(date: CivilDate, delta: i32) -> CivilDate {
    let total =
        (date.year * 12 + (date.month as i32 - 1) + delta).clamp(MIN_YEAR_MONTH, MAX_YEAR_MONTH);
    let year = total.div_euclid(12);
    let month = total.rem_euclid(12) as u32 + 1;
    CivilDate {
        year,
        month,
        day: 1,
    }
}

/// Returns `true` when `date_field` appears in `T::columns()` and is writable.
///
/// Matches `#[derive(AdminResource)]`, which omits `set_field_value` arms for
/// `readonly`, `hidden`, and `id` fields.
fn is_date_field_editable<T: AdminResource>(date_field: &str) -> bool {
    T::columns()
        .iter()
        .any(|column| column.key == date_field && !column.readonly)
}

/// Buckets `rows` into calendar days and undated records while cloning at most
/// `chips_per_day` rows per day and `max_undated` undated rows.
fn bucket_records<T: AdminResource>(
    rows: &[T],
    date_field: &str,
    chips_per_day: usize,
    max_undated: usize,
) -> CalendarIndex<T> {
    let mut days: BTreeMap<CivilDate, Bucket<T>> = BTreeMap::new();
    let mut undated = Bucket::default();
    for row in rows {
        match CivilDate::parse(&row.field_value(date_field)) {
            Ok(date) => days.entry(date).or_default().push(row, chips_per_day),
            Err(_) => undated.push(row, max_undated),
        }
    }
    CalendarIndex {
        days,
        undated,
        total_rows: rows.len(),
    }
}

/// Computes the replacement date string when dropping a record onto `target`.
///
/// Returns `None` when `existing` already parses to `target` (same-day drop is
/// a no-op). Preserves a non-empty trailing time component (such as
/// `T10:30:00Z` or ` 10:30:00`) when `existing` parses as a valid date;
/// otherwise returns canonical ISO-8601 `YYYY-MM-DD`.
fn reschedule_value(existing: &str, target: CivilDate) -> Option<String> {
    let trimmed = existing.trim();
    if let Ok(current) = CivilDate::parse(trimmed) {
        if current == target {
            return None;
        }
        if let Some(split_at) = trimmed.find(['T', ' ']) {
            let suffix = &trimmed[split_at..];
            if suffix.len() > 1 {
                return Some(format!("{}{suffix}", target.to_iso()));
            }
        }
    }
    Some(target.to_iso())
}

/// Verifies that the dragged record is still present in `rows` with the same
/// date value observed at drag start before producing the rescheduled value.
fn resolve_drop_value<T: AdminResource>(
    rows: &[T],
    dragged_id: &RecordId,
    expected_raw: &str,
    date_field: &str,
    target: CivilDate,
) -> Option<String> {
    let current_row = rows.iter().find(|row| row.record_id() == *dragged_id)?;
    let current_raw = current_row.field_value(date_field);
    if current_raw != expected_raw {
        return None;
    }
    reschedule_value(&current_raw, target)
}

/// The record's title in a day cell: the first non-empty column that is not the
/// calendar field, so the chip says something more useful than the id.
fn chip_label<T: AdminResource>(record: &T, date_field: &str) -> String {
    for column in T::columns() {
        if column.key == date_field || column.key == "id" {
            continue;
        }
        let value = record.field_value(column.key);
        if !value.trim().is_empty() {
            return value;
        }
    }
    record.record_id().to_string()
}

/// Returns `true` when a `dragleave` moved outside `current_target` (ignoring
/// transitions into descendant elements such as a day's chips).
fn left_current_target(event: &web_sys::DragEvent) -> bool {
    let Some(current) = event
        .current_target()
        .and_then(|target| target.dyn_into::<web_sys::Node>().ok())
    else {
        return true;
    };
    let Some(related) = event
        .related_target()
        .and_then(|target| target.dyn_into::<web_sys::Node>().ok())
    else {
        return true;
    };
    !current.contains(Some(&related))
}

fn has_record_drag(event: &web_sys::DragEvent) -> bool {
    event.data_transfer().is_some_and(|data_transfer| {
        data_transfer
            .types()
            .iter()
            .any(|kind| kind.as_string().as_deref() == Some(DRAG_MIME))
    })
}

fn render_chip<T: AdminResource>(
    record: T,
    date_field: &'static str,
    can_reschedule: Signal<bool>,
    dragged: RwSignal<Option<DraggedRecord>>,
    drag_over: RwSignal<Option<CivilDate>>,
    on_open_record: Callback<T>,
    base_class: &'static str,
) -> impl IntoView {
    let title = chip_label(&record, date_field);
    let id_for_drag = record.record_id();
    let raw_for_drag = record.field_value(date_field);
    let tooltip_title = title.clone();

    view! {
        <button
            type="button"
            draggable=move || if can_reschedule.get() { "true" } else { "false" }
            class=move || {
                if can_reschedule.get() {
                    format!("{base_class} cursor-grab active:cursor-grabbing")
                } else {
                    format!("{base_class} cursor-pointer")
                }
            }
            title=move || {
                if can_reschedule.get() {
                    format!("{tooltip_title} (drag to reschedule)")
                } else {
                    tooltip_title.clone()
                }
            }
            on:dragstart=move |event: web_sys::DragEvent| {
                if !can_reschedule.get_untracked() {
                    event.prevent_default();
                    return;
                }
                if let Some(data_transfer) = event.data_transfer() {
                    let encoded_id = id_for_drag.to_string();
                    data_transfer.set_effect_allowed("move");
                    let _ = data_transfer.set_data(DRAG_MIME, &encoded_id);
                    let _ = data_transfer.set_data("text/plain", &encoded_id);
                }
                dragged.set(Some(DraggedRecord {
                    id: id_for_drag.clone(),
                    raw_date: raw_for_drag.clone(),
                }));
            }
            on:dragend=move |_| {
                dragged.set(None);
                drag_over.set(None);
            }
            on:click=move |_| on_open_record.run(record.clone())
        >
            {title}
        </button>
    }
}

#[allow(clippy::too_many_lines)]
pub fn calendar_view<T: AdminResource>(
    data: Signal<Vec<T>>,
    date_field: &'static str,
    can_edit: Signal<bool>,
    on_reschedule: Callback<(RecordId, String, String)>,
    on_open_record: Callback<T>,
) -> impl IntoView {
    let anchor = RwSignal::new(today());
    let dragged = RwSignal::new(Option::<DraggedRecord>::None);
    let drag_over = RwSignal::new(Option::<CivilDate>::None);

    let field_editable = is_date_field_editable::<T>(date_field);
    let can_reschedule = Signal::derive(move || field_editable && can_edit.get());

    Effect::new(move |_| {
        if !can_reschedule.get() {
            dragged.set(None);
            drag_over.set(None);
        }
    });

    let grid: Signal<MonthGrid> = Signal::derive(move || month_grid(anchor.get()));

    // One cached pass over the rows per dataset change: parse once, keep only
    // the visible slice per day and for undated rows, and preserve exact
    // totals. Stepping between months reads the cached index without scanning.
    let indexed = Memo::new(move |_| {
        AlwaysNotify(Arc::new(data.with(|rows| {
            bucket_records(rows, date_field, CHIPS_PER_DAY, MAX_UNDATED_CHIPS)
        })))
    });

    let day_chip_class = "block w-full truncate rounded border border-indigo-500/20 bg-indigo-500/5 px-1.5 py-0.5 text-left text-[11px] text-zinc-700 hover:border-indigo-500/40 hover:bg-indigo-500/10 dark:text-zinc-200";
    let undated_chip_class = "max-w-48 truncate rounded border border-amber-500/30 bg-white/80 px-2 py-0.5 text-left text-[11px] text-amber-900 hover:border-amber-500/60 hover:bg-white dark:bg-zinc-900/70 dark:text-amber-200 dark:hover:bg-zinc-900";

    let i18n = admin_ui::use_i18n();
    view! {
        <div class="space-y-2">
            <div class="flex flex-wrap items-center justify-between gap-2">
                <div class="flex items-center gap-1">
                    <button
                        type="button"
                        aria-label=move || i18n.t("action.previous_month")
                        class="cursor-pointer rounded-md border border-zinc-200 px-2 py-1 text-xs font-medium text-zinc-600 hover:text-zinc-900 dark:border-zinc-800 dark:text-zinc-300 dark:hover:text-zinc-50"
                        title=move || i18n.t("action.previous_month")
                        on:click=move |_| anchor.update(|date| *date = shift_month(*date, -1))
                    >
                        "‹"
                    </button>
                    <button
                        type="button"
                        class="cursor-pointer rounded-md border border-zinc-200 px-2 py-1 text-xs font-medium text-zinc-600 hover:text-zinc-900 dark:border-zinc-800 dark:text-zinc-300 dark:hover:text-zinc-50"
                        on:click=move |_| anchor.set(today())
                    >
                        {move || i18n.t("action.today")}
                    </button>
                    <button
                        type="button"
                        aria-label=move || i18n.t("action.next_month")
                        class="cursor-pointer rounded-md border border-zinc-200 px-2 py-1 text-xs font-medium text-zinc-600 hover:text-zinc-900 dark:border-zinc-800 dark:text-zinc-300 dark:hover:text-zinc-50"
                        title=move || i18n.t("action.next_month")
                        on:click=move |_| anchor.update(|date| *date = shift_month(*date, 1))
                    >
                        "›"
                    </button>
                </div>

                <h2 class="text-sm font-semibold text-zinc-900 dark:text-zinc-50">
                    {move || grid.get().label}
                </h2>

                <span class="text-[11px] text-zinc-500">
                    {move || {
                        indexed.with(|cached| {
                            let idx = &cached.0;
                            let undated = idx.undated.total;
                            let dated = idx.total_rows.saturating_sub(undated);
                            if undated == 0 {
                                format!("{dated} records on {date_field}")
                            } else {
                                format!("{dated} dated · {undated} without a valid date")
                            }
                        })
                    }}
                </span>
            </div>

            <div class="overflow-hidden rounded-lg border border-zinc-200 dark:border-zinc-800">
                <div class="grid grid-cols-7 border-b border-zinc-200 bg-zinc-50 text-[11px] font-semibold uppercase tracking-wider text-zinc-500 dark:border-zinc-800 dark:bg-zinc-900">
                    {["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]
                        .into_iter()
                        .map(|label| view! { <div class="px-2 py-1.5 text-center">{label}</div> })
                        .collect_view()}
                </div>

                <div class="grid grid-cols-7 gap-px bg-zinc-200 dark:bg-zinc-800">
                    {move || {
                        let grid = grid.get();
                        let current_day = today();
                        indexed.with(|cached| {
                            let buckets = &cached.0.days;
                            grid.weeks
                                .into_iter()
                                .flatten()
                                .map(|cell| {
                                    let date = cell.date;
                                    let iso = date.to_iso();
                                    let (count, visible) = match buckets.get(&date) {
                                        Some(bucket) => (bucket.total, bucket.visible.clone()),
                                        None => (0, Vec::new()),
                                    };
                                    let hidden = count.saturating_sub(visible.len());
                                    let is_today = date == current_day;
                                    view! {
                                        <div
                                            data-date=iso.clone()
                                            aria-label=iso
                                            class=move || {
                                                let base = "min-h-28 space-y-1 p-1.5 align-top text-xs transition-colors";
                                                if drag_over.get() == Some(date) {
                                                    format!("{base} bg-indigo-50/70 ring-2 ring-inset ring-indigo-500 dark:bg-indigo-950/30")
                                                } else if cell.in_focus_month {
                                                    format!("{base} bg-white dark:bg-zinc-950")
                                                } else {
                                                    format!("{base} bg-zinc-50/60 text-zinc-400 dark:bg-zinc-900/40")
                                                }
                                            }
                                            on:dragover=move |event: web_sys::DragEvent| {
                                                if !can_reschedule.get_untracked() {
                                                    return;
                                                }
                                                if !has_record_drag(&event) {
                                                    if dragged.with_untracked(Option::is_some) {
                                                        dragged.set(None);
                                                        drag_over.set(None);
                                                    }
                                                    return;
                                                }
                                                let accepts = dragged.with_untracked(|item| {
                                                    item.as_ref().is_some_and(|entry| {
                                                        reschedule_value(&entry.raw_date, date)
                                                            .is_some()
                                                    })
                                                });
                                                if !accepts {
                                                    return;
                                                }
                                                event.prevent_default();
                                                if let Some(data_transfer) = event.data_transfer() {
                                                    data_transfer.set_drop_effect("move");
                                                }
                                                if drag_over.get_untracked() != Some(date) {
                                                    drag_over.set(Some(date));
                                                }
                                            }
                                            on:dragleave=move |event: web_sys::DragEvent| {
                                                if drag_over.get_untracked() == Some(date)
                                                    && left_current_target(&event)
                                                {
                                                    drag_over.set(None);
                                                }
                                            }
                                            on:drop=move |event: web_sys::DragEvent| {
                                                if !can_reschedule.get_untracked()
                                                    || !has_record_drag(&event)
                                                    || dragged.with_untracked(Option::is_none)
                                                {
                                                    dragged.set(None);
                                                    drag_over.set(None);
                                                    return;
                                                }
                                                event.prevent_default();
                                                drag_over.set(None);
                                                let Some(item) =
                                                    dragged.try_update(Option::take).flatten()
                                                else {
                                                    return;
                                                };
                                                let transferred = event
                                                    .data_transfer()
                                                    .and_then(|dt| dt.get_data(DRAG_MIME).ok());
                                                if transferred.as_deref()
                                                    != Some(item.id.to_string().as_str())
                                                {
                                                    return;
                                                }
                                                let next = data.with_untracked(|rows| {
                                                    resolve_drop_value(
                                                        rows,
                                                        &item.id,
                                                        &item.raw_date,
                                                        date_field,
                                                        date,
                                                    )
                                                });
                                                if let Some(next_value) = next {
                                                    on_reschedule.run((
                                                        item.id,
                                                        date_field.to_string(),
                                                        next_value,
                                                    ));
                                                }
                                            }
                                        >
                                            <div class="flex items-center justify-between">
                                                <span class=move || {
                                                    if is_today {
                                                        "inline-flex h-5 w-5 items-center justify-center rounded-full bg-indigo-500 font-semibold text-white"
                                                    } else if cell.in_focus_month {
                                                        "font-medium text-zinc-700 dark:text-zinc-200"
                                                    } else {
                                                        "font-medium text-zinc-400 dark:text-zinc-600"
                                                    }
                                                }>
                                                    {date.day}
                                                </span>
                                                {(count > 0).then(|| view! {
                                                    <span class="rounded bg-zinc-100 px-1 font-mono text-[10px] text-zinc-500 dark:bg-zinc-800 dark:text-zinc-400">
                                                        {count}
                                                    </span>
                                                })}
                                            </div>

                                            {visible
                                                .into_iter()
                                                .map(|record| {
                                                    render_chip(
                                                        record,
                                                        date_field,
                                                        can_reschedule,
                                                        dragged,
                                                        drag_over,
                                                        on_open_record,
                                                        day_chip_class,
                                                    )
                                                })
                                                .collect_view()}

                                            {(hidden > 0).then(|| view! {
                                                <p class="pl-1 text-[10px] text-zinc-400">
                                                    {format!("+{hidden} more")}
                                                </p>
                                            })}
                                        </div>
                                    }
                                })
                                .collect_view()
                        })
                    }}
                </div>
            </div>

            {move || {
                let (count, visible) = indexed.with(|cached| {
                    let undated = &cached.0.undated;
                    (undated.total, undated.visible.clone())
                });
                let hidden = count.saturating_sub(visible.len());
                (count > 0).then(|| {
                    view! {
                        <div class="space-y-1.5 rounded-md border border-amber-500/30 bg-amber-500/10 px-2.5 py-2 text-[11px] text-amber-800 dark:text-amber-300">
                            <p>
                                {move || {
                                    let hint = if can_reschedule.get() {
                                        " Drag any item onto a day cell to schedule it, or switch to the grid view."
                                    } else {
                                        " They are still in the grid view — nothing was dropped."
                                    };
                                    format!(
                                        "{count} row(s) have no parseable '{date_field}' date and are not shown on the calendar.{hint}"
                                    )
                                }}
                            </p>
                            <div class="flex flex-wrap items-center gap-1">
                                {visible
                                    .into_iter()
                                    .map(|record| {
                                        render_chip(
                                            record,
                                            date_field,
                                            can_reschedule,
                                            dragged,
                                            drag_over,
                                            on_open_record,
                                            undated_chip_class,
                                        )
                                    })
                                    .collect_view()}
                                {(hidden > 0).then(|| view! {
                                    <span class="px-1 text-[10px] text-amber-700/80 dark:text-amber-300/80">
                                        {format!("+{hidden} more")}
                                    </span>
                                })}
                            </div>
                        </div>
                    }
                })
            }}
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use admin_core::ColumnDef;

    #[derive(Clone, Debug, PartialEq, Eq)]
    struct SampleEvent {
        id: u64,
        title: String,
        scheduled_on: String,
        locked_on: String,
    }

    impl AdminResource for SampleEvent {
        const RESOURCE_NAME: &'static str = "events";
        const RESOURCE_LABEL: &'static str = "Events";
        const RESOURCE_ICON: &'static str = "C";

        fn record_id(&self) -> RecordId {
            RecordId::Number(self.id)
        }

        fn columns() -> Vec<ColumnDef> {
            vec![
                ColumnDef {
                    key: "id",
                    label: "ID",
                    sortable: true,
                    searchable: false,
                    is_badge: false,
                    readonly: true,
                },
                ColumnDef {
                    key: "scheduled_on",
                    label: "Scheduled",
                    sortable: true,
                    searchable: false,
                    is_badge: false,
                    readonly: false,
                },
                ColumnDef {
                    key: "title",
                    label: "Title",
                    sortable: true,
                    searchable: true,
                    is_badge: false,
                    readonly: false,
                },
                ColumnDef {
                    key: "locked_on",
                    label: "Locked",
                    sortable: true,
                    searchable: false,
                    is_badge: false,
                    readonly: true,
                },
            ]
        }

        fn calendar_field() -> Option<&'static str> {
            Some("scheduled_on")
        }

        fn field_value(&self, key: &str) -> String {
            match key {
                "id" => self.id.to_string(),
                "title" => self.title.clone(),
                "scheduled_on" => self.scheduled_on.clone(),
                "locked_on" => self.locked_on.clone(),
                _ => String::new(),
            }
        }
    }

    fn event(id: u64, title: &str, scheduled_on: &str) -> SampleEvent {
        SampleEvent {
            id,
            title: title.to_string(),
            scheduled_on: scheduled_on.to_string(),
            locked_on: scheduled_on.to_string(),
        }
    }

    #[test]
    fn shift_month_wraps_years_and_clamps_bounds() {
        let jan = CivilDate::new(2026, 1, 31).unwrap();
        assert_eq!(shift_month(jan, -1), CivilDate::new(2025, 12, 1).unwrap());
        let dec = CivilDate::new(2026, 12, 15).unwrap();
        assert_eq!(shift_month(dec, 1), CivilDate::new(2027, 1, 1).unwrap());
        assert_eq!(
            shift_month(CivilDate::new(1, 1, 1).unwrap(), -1),
            CivilDate::new(1, 1, 1).unwrap()
        );
        assert_eq!(
            shift_month(CivilDate::new(9999, 12, 31).unwrap(), 1),
            CivilDate::new(9999, 12, 1).unwrap()
        );
    }

    #[test]
    fn reschedule_value_handles_same_day_timestamps_and_undated() {
        let target = CivilDate::new(2026, 3, 10).unwrap();
        assert_eq!(
            reschedule_value("2026-03-04", target),
            Some("2026-03-10".to_string())
        );
        assert_eq!(reschedule_value("2026-03-10", target), None);
        assert_eq!(reschedule_value("2026/3/10", target), None);
        assert_eq!(reschedule_value("2026-03-10T09:15:00Z", target), None);
        assert_eq!(
            reschedule_value("2026-03-04T09:15:00Z", target),
            Some("2026-03-10T09:15:00Z".to_string())
        );
        assert_eq!(
            reschedule_value("2026-03-04 09:15:00", target),
            Some("2026-03-10 09:15:00".to_string())
        );
        assert_eq!(
            reschedule_value("2026-03-04T", target),
            Some("2026-03-10".to_string())
        );
        assert_eq!(reschedule_value("", target), Some("2026-03-10".to_string()));
        assert_eq!(
            reschedule_value("TBD soon", target),
            Some("2026-03-10".to_string())
        );
    }

    #[test]
    fn date_field_editability_respects_readonly_and_missing_columns() {
        assert!(is_date_field_editable::<SampleEvent>("scheduled_on"));
        assert!(!is_date_field_editable::<SampleEvent>("locked_on"));
        assert!(!is_date_field_editable::<SampleEvent>("id"));
        assert!(!is_date_field_editable::<SampleEvent>("hidden_or_missing"));
    }

    #[test]
    fn bucket_records_caps_visible_rows_and_preserves_exact_counts() {
        let rows = vec![
            event(1, "A", "2026-12-10"),
            event(2, "B", "2026-12-10T08:00:00Z"),
            event(3, "C", "2026-12-10"),
            event(4, "D", "2026-12-10"),
            event(5, "U1", ""),
            event(6, "U2", "not-a-date"),
            event(7, "U3", "2026-02-30"),
        ];
        let index = bucket_records(&rows, "scheduled_on", 2, 2);
        let day = CivilDate::new(2026, 12, 10).unwrap();
        assert_eq!(index.total_rows, 7);
        assert_eq!(index.days[&day].total, 4);
        assert_eq!(index.days[&day].visible.len(), 2);
        assert_eq!(index.undated.total, 3);
        assert_eq!(index.undated.visible.len(), 2);
        assert_eq!(index.undated.visible[0].id, 5);
        assert_eq!(index.undated.visible[1].id, 6);
    }

    #[test]
    fn resolve_drop_value_rejects_missing_or_stale_records() {
        let rows = vec![event(1, "Launch", "2026-12-10"), event(2, "Unset", "")];
        let target = CivilDate::new(2026, 12, 15).unwrap();
        assert_eq!(
            resolve_drop_value(
                &rows,
                &RecordId::Number(1),
                "2026-12-10",
                "scheduled_on",
                target
            ),
            Some("2026-12-15".to_string())
        );
        // Same-day drop is a no-op.
        assert_eq!(
            resolve_drop_value(
                &rows,
                &RecordId::Number(1),
                "2026-12-10",
                "scheduled_on",
                CivilDate::new(2026, 12, 10).unwrap(),
            ),
            None
        );
        // Concurrent update changed the row's date since dragstart.
        assert_eq!(
            resolve_drop_value(
                &rows,
                &RecordId::Number(1),
                "2026-12-09",
                "scheduled_on",
                target
            ),
            None
        );
        // Row vanished (deleted or replaced by another filter/source).
        assert_eq!(
            resolve_drop_value(
                &rows,
                &RecordId::Number(99),
                "2026-12-10",
                "scheduled_on",
                target
            ),
            None
        );
        // Undated row can be scheduled onto a day.
        assert_eq!(
            resolve_drop_value(&rows, &RecordId::Number(2), "", "scheduled_on", target),
            Some("2026-12-15".to_string())
        );
    }

    #[test]
    fn chip_label_skips_id_and_date_field_and_falls_back_to_id() {
        let named = event(7, "Quarterly review", "2026-12-10");
        assert_eq!(chip_label(&named, "scheduled_on"), "Quarterly review");

        let blank = SampleEvent {
            id: 42,
            title: "   ".to_string(),
            scheduled_on: "2026-12-10".to_string(),
            locked_on: String::new(),
        };
        assert_eq!(chip_label(&blank, "scheduled_on"), "42");
    }
}
