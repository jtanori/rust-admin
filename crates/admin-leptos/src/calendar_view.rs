//! Month calendar view.
//!
//! The calendar buckets records by their **real** date field: the resource
//! declares one with `#[admin(calendar = "field")]`, and `CivilDate::parse`
//! validates each value. Rows whose date is missing or unparseable are counted
//! and shown separately — they are never dropped, and no row is placed on a day
//! derived from its index.
//!
//! The grid itself (leap years, month lengths, Monday-based weeks) comes from
//! `admin_core::calendar`, which is unit-tested against known dates.

use admin_core::calendar::{month_grid, CivilDate, MonthGrid};
use admin_core::AdminResource;
use leptos::prelude::*;
use std::collections::BTreeMap;

/// Records shown inside one day cell before the "+N more" summary appears.
const CHIPS_PER_DAY: usize = 3;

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
    let total = date.year * 12 + (date.month as i32 - 1) + delta;
    let year = total.div_euclid(12);
    let month = total.rem_euclid(12) as u32 + 1;
    CivilDate {
        year,
        month,
        day: 1,
    }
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

#[allow(clippy::too_many_lines)]
pub fn calendar_view<T: AdminResource>(
    data: Signal<Vec<T>>,
    date_field: &'static str,
    on_open_record: Callback<T>,
) -> impl IntoView {
    let anchor = RwSignal::new(today());

    let grid: Signal<MonthGrid> = Signal::derive(move || month_grid(anchor.get()));

    // One pass over the rows per dataset change: parse once, bucket all dates
    // once, and count undated rows without cloning them. Depends only on
    // `data`, so stepping between months never re-parses or clones rows.
    let indexed: Signal<(BTreeMap<CivilDate, Vec<T>>, usize)> = Signal::derive(move || {
        data.with(|rows| {
            let mut buckets: BTreeMap<CivilDate, Vec<T>> = BTreeMap::new();
            let mut undated = 0usize;
            for row in rows {
                match CivilDate::parse(&row.field_value(date_field)) {
                    Ok(date) => buckets.entry(date).or_default().push(row.clone()),
                    Err(_) => undated += 1,
                }
            }
            (buckets, undated)
        })
    });

    let undated: Signal<usize> = Signal::derive(move || indexed.with(|(_, count)| *count));

    view! {
        <div class="space-y-2">
            <div class="flex flex-wrap items-center justify-between gap-2">
                <div class="flex items-center gap-1">
                    <button
                        type="button"
                        class="cursor-pointer rounded-md border border-zinc-200 px-2 py-1 text-xs font-medium text-zinc-600 hover:text-zinc-900 dark:border-zinc-800 dark:text-zinc-300 dark:hover:text-zinc-50"
                        title="Previous month"
                        on:click=move |_| anchor.update(|date| *date = shift_month(*date, -1))
                    >
                        "‹"
                    </button>
                    <button
                        type="button"
                        class="cursor-pointer rounded-md border border-zinc-200 px-2 py-1 text-xs font-medium text-zinc-600 hover:text-zinc-900 dark:border-zinc-800 dark:text-zinc-300 dark:hover:text-zinc-50"
                        on:click=move |_| anchor.set(today())
                    >
                        "Today"
                    </button>
                    <button
                        type="button"
                        class="cursor-pointer rounded-md border border-zinc-200 px-2 py-1 text-xs font-medium text-zinc-600 hover:text-zinc-900 dark:border-zinc-800 dark:text-zinc-300 dark:hover:text-zinc-50"
                        title="Next month"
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
                        let total = data.with(Vec::len);
                        let dated = total.saturating_sub(undated.get());
                        if undated.get() == 0 {
                            format!("{dated} records on {date_field}")
                        } else {
                            format!("{dated} dated · {} without a valid date", undated.get())
                        }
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
                        indexed.with(|(buckets, _)| {
                            grid.weeks
                                .into_iter()
                                .flatten()
                                .map(|cell| {
                                    let date = cell.date;
                                    let (count, visible) = match buckets.get(&date) {
                                        Some(records) => (
                                            records.len(),
                                            records
                                                .iter()
                                                .take(CHIPS_PER_DAY)
                                                .cloned()
                                                .collect::<Vec<T>>(),
                                        ),
                                        None => (0, Vec::new()),
                                    };
                                    let hidden = count.saturating_sub(CHIPS_PER_DAY);
                                    let is_today = date == current_day;
                                    view! {
                                        <div class=move || {
                                            let base = "min-h-28 space-y-1 p-1.5 align-top text-xs";
                                            if cell.in_focus_month {
                                                format!("{base} bg-white dark:bg-zinc-950")
                                            } else {
                                                format!("{base} bg-zinc-50/60 text-zinc-400 dark:bg-zinc-900/40")
                                            }
                                        }>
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
                                                let title = chip_label(&record, date_field);
                                                let tooltip = title.clone();
                                                view! {
                                                    <button
                                                        type="button"
                                                        class="block w-full cursor-pointer truncate rounded border border-indigo-500/20 bg-indigo-500/5 px-1.5 py-0.5 text-left text-[11px] text-zinc-700 hover:border-indigo-500/40 hover:bg-indigo-500/10 dark:text-zinc-200"
                                                        title=tooltip
                                                        on:click=move |_| on_open_record.run(record.clone())
                                                    >
                                                        {title}
                                                    </button>
                                                }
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
                let count = undated.get();
                (count > 0).then(|| view! {
                    <p class="rounded-md border border-amber-500/30 bg-amber-500/10 px-2 py-1 text-[11px] text-amber-700 dark:text-amber-300">
                        {format!(
                            "{count} row(s) have no parseable '{date_field}' date and are not shown on the calendar. \
                             They are still in the grid view — nothing was dropped.",
                        )}
                    </p>
                })
            }}
        </div>
    }
}
