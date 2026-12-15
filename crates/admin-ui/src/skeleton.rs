//! Shimmering loading placeholders shared across grids, forms and dashboards.
//!
//! Layout skeletons size themselves from caller-supplied counts and pixel row
//! heights using inline CSS grid tracks so they match real column geometry
//! without relying on dynamically assembled Tailwind class names.

use leptos::prelude::*;

use crate::utils::cx;

const MAX_SKELETON_COLUMNS: usize = 32;
const MAX_SKELETON_ROWS: usize = 50;
const MIN_ROW_HEIGHT_PX: f64 = 24.0;
const MAX_ROW_HEIGHT_PX: f64 = 128.0;
const DEFAULT_ROW_HEIGHT_PX: f64 = 48.0;

/// Clamps a requested skeleton element count to `1..=max`.
pub fn clamp_skeleton_count(count: usize, max: usize) -> usize {
    count.clamp(1, max.max(1))
}

/// Sanitises a requested row height in pixels for CSS `height`.
pub fn sanitize_row_height_px(height: f64) -> f64 {
    if height.is_finite() {
        height.clamp(MIN_ROW_HEIGHT_PX, MAX_ROW_HEIGHT_PX)
    } else {
        DEFAULT_ROW_HEIGHT_PX
    }
}

/// Returns a deterministic Tailwind width class for a skeleton grid cell so
/// adjacent rows read like real text rather than uniform stripes.
pub fn skeleton_cell_width(row: usize, col: usize) -> &'static str {
    if col == 0 {
        return "w-12";
    }
    match (row + col) % 4 {
        0 => "w-3/4",
        1 => "w-1/2",
        2 => "w-5/6",
        _ => "w-2/3",
    }
}

/// Base pulsing placeholder block.
#[component]
pub fn Skeleton(
    #[prop(optional, into)] class: String,
    #[prop(optional, into)] style: Option<String>,
) -> impl IntoView {
    let classes = cx(&[
        "animate-pulse rounded-md bg-zinc-200/80 dark:bg-zinc-800/80",
        &class,
    ]);
    view! { <div class=classes style=style aria-hidden="true" /> }
}

/// Thin viewport-top progress bar for initial loads and background SWR
/// revalidation.
#[component]
pub fn TopLoadingBar(#[prop(into)] active: Signal<bool>) -> impl IntoView {
    view! {
        {move || {
            active.get().then(|| {
                view! {
                    <div
                        class="pointer-events-none fixed inset-x-0 top-0 z-50 h-0.5 overflow-hidden bg-indigo-500/20"
                        role="progressbar"
                        aria-label="Loading"
                    >
                        <div class="h-full w-full animate-pulse bg-indigo-500" />
                    </div>
                }
            })
        }}
    }
}

/// Data-grid placeholder matching the visible column count and row height.
#[component]
pub fn GridSkeleton(
    #[prop(default = 6)] columns: usize,
    #[prop(default = 10)] rows: usize,
    #[prop(default = DEFAULT_ROW_HEIGHT_PX)] row_height_px: f64,
) -> impl IntoView {
    let cols = clamp_skeleton_count(columns, MAX_SKELETON_COLUMNS);
    let row_count = clamp_skeleton_count(rows, MAX_SKELETON_ROWS);
    let height = sanitize_row_height_px(row_height_px);
    let grid_style = format!("grid-template-columns: repeat({cols}, minmax(0, 1fr));");
    let row_style = format!("{grid_style} height: {height:.0}px;");

    view! {
        <div
            class="w-full overflow-hidden rounded-xl border border-zinc-200 bg-white dark:border-zinc-800 dark:bg-zinc-950"
            role="status"
            aria-busy="true"
            aria-label="Loading records"
        >
            <div
                class="grid items-center gap-4 border-b border-zinc-200 bg-zinc-50 px-4 py-3 dark:border-zinc-800 dark:bg-zinc-900/70"
                style=grid_style
            >
                {(0..cols)
                    .map(|_| view! { <Skeleton class="h-3.5 w-20" /> })
                    .collect_view()}
            </div>

            <div class="divide-y divide-zinc-100 dark:divide-zinc-900">
                {(0..row_count)
                    .map(|row| {
                        let style = row_style.clone();
                        view! {
                            <div class="grid items-center gap-4 px-4" style=style>
                                {(0..cols)
                                    .map(|col| {
                                        let width = skeleton_cell_width(row, col);
                                        view! { <Skeleton class=format!("h-3.5 {width}") /> }
                                    })
                                    .collect_view()}
                            </div>
                        }
                    })
                    .collect_view()}
            </div>
        </div>
    }
}

/// Form placeholder matching stacked label/input rows and a footer action bar.
#[component]
pub fn FormSkeleton(#[prop(default = 5)] fields: usize) -> impl IntoView {
    let field_count = clamp_skeleton_count(fields, MAX_SKELETON_COLUMNS);

    view! {
        <div
            class="flex flex-col gap-5 py-4"
            role="status"
            aria-busy="true"
            aria-label="Loading form"
        >
            {(0..field_count)
                .map(|_| {
                    view! {
                        <div class="flex flex-col gap-2">
                            <Skeleton class="h-3.5 w-28" />
                            <Skeleton class="h-9 w-full rounded-lg" />
                        </div>
                    }
                })
                .collect_view()}
            <div class="flex items-center justify-end gap-2 border-t border-zinc-100 pt-4 dark:border-zinc-900">
                <Skeleton class="h-8 w-20 rounded-md" />
                <Skeleton class="h-8 w-28 rounded-md" />
            </div>
        </div>
    }
}

/// Dashboard placeholder matching the KPI card strip and two-column chart row.
#[component]
pub fn DashboardSkeleton(#[prop(default = 4)] cards: usize) -> impl IntoView {
    let card_count = clamp_skeleton_count(cards, 12);

    view! {
        <div
            class="mx-auto max-w-7xl space-y-6 p-8"
            role="status"
            aria-busy="true"
            aria-label="Loading dashboard"
        >
            <div class="space-y-2">
                <Skeleton class="h-6 w-48" />
                <Skeleton class="h-3.5 w-72" />
            </div>

            <div class="grid grid-cols-1 gap-4 sm:grid-cols-2 lg:grid-cols-4">
                {(0..card_count)
                    .map(|_| {
                        view! {
                            <div class="space-y-3 rounded-xl border border-zinc-200 bg-white p-5 dark:border-zinc-800 dark:bg-zinc-950">
                                <Skeleton class="h-3 w-24" />
                                <Skeleton class="h-7 w-32" />
                                <Skeleton class="h-3 w-20" />
                            </div>
                        }
                    })
                    .collect_view()}
            </div>

            <div class="grid grid-cols-1 gap-4 lg:grid-cols-2">
                <div class="space-y-4 rounded-xl border border-zinc-200 bg-white p-5 dark:border-zinc-800 dark:bg-zinc-950">
                    <Skeleton class="h-4 w-36" />
                    <Skeleton class="h-48 w-full rounded-lg" />
                </div>
                <div class="space-y-4 rounded-xl border border-zinc-200 bg-white p-5 dark:border-zinc-800 dark:bg-zinc-950">
                    <Skeleton class="h-4 w-40" />
                    <Skeleton class="h-4 w-full" />
                    <Skeleton class="h-3 w-5/6" />
                    <Skeleton class="h-3 w-2/3" />
                    <Skeleton class="h-3 w-3/4" />
                </div>
            </div>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamp_skeleton_count_enforces_bounds() {
        assert_eq!(clamp_skeleton_count(0, 32), 1);
        assert_eq!(clamp_skeleton_count(6, 32), 6);
        assert_eq!(clamp_skeleton_count(99, 32), 32);
        assert_eq!(clamp_skeleton_count(0, 0), 1);
    }

    #[test]
    fn sanitize_row_height_handles_extremes_and_non_finite() {
        assert_eq!(sanitize_row_height_px(10.0), MIN_ROW_HEIGHT_PX);
        assert_eq!(sanitize_row_height_px(48.0), 48.0);
        assert_eq!(sanitize_row_height_px(500.0), MAX_ROW_HEIGHT_PX);
        assert_eq!(sanitize_row_height_px(f64::NAN), DEFAULT_ROW_HEIGHT_PX);
        assert_eq!(sanitize_row_height_px(f64::INFINITY), DEFAULT_ROW_HEIGHT_PX);
    }

    #[test]
    fn skeleton_cell_width_keeps_id_column_narrow() {
        assert_eq!(skeleton_cell_width(0, 0), "w-12");
        assert_eq!(skeleton_cell_width(7, 0), "w-12");
        assert_ne!(skeleton_cell_width(0, 1), skeleton_cell_width(0, 2));
    }
}
