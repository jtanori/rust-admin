//! Data-driven executive overview built exclusively from caller-supplied
//! aggregates. Empty or unavailable series render explicit empty states rather
//! than illustrative placeholder data.

use admin_ui::{Badge, BadgeVariant, Button, ButtonSize, ButtonVariant};
use leptos::prelude::*;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::chart::{gradient_id, AreaChart, ChartColor};
use crate::distribution::{DistributionBar, DistributionSegment};
use crate::kpi_card::KpiCard;

static NEXT_DASHBOARD_GRADIENT_ID: AtomicUsize = AtomicUsize::new(0);

/// One KPI card displayed in [`DashboardOverview`].
#[derive(Clone, Debug, PartialEq)]
pub struct DashboardKpi {
    pub title: String,
    pub value: String,
    pub subtitle: String,
    /// Optional verified delta badge (omitted when `None`).
    pub delta: Option<String>,
    pub is_positive: bool,
    /// Optional sparkline points (empty renders an explicit no-trend label).
    pub sparkline: Vec<f64>,
    pub sparkline_empty_label: Option<String>,
    pub color: ChartColor,
}

/// One labeled point in a [`DashboardSeries`].
#[derive(Clone, Debug, PartialEq)]
pub struct DashboardSeriesPoint {
    pub label: String,
    pub value: f64,
}

/// Primary time-series area chart configuration for [`DashboardOverview`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DashboardSeries {
    pub title: String,
    pub subtitle: String,
    /// Optional `(label, is_live_success)` badge (omitted when `None`).
    pub badge: Option<(String, bool)>,
    pub points: Vec<DashboardSeriesPoint>,
    /// Optional suffix appended to the final x-axis label (e.g. peak value).
    pub peak_label: Option<String>,
    pub color: ChartColor,
    pub empty_label: String,
}

/// Visual emphasis for a [`DashboardActivityItem`]'s trailing value.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ActivityTone {
    #[default]
    Neutral,
    Positive,
    Warning,
    Muted,
}

/// One row in the recent-records panel of [`DashboardOverview`].
#[derive(Clone, Debug, PartialEq)]
pub struct DashboardActivityItem {
    pub title: String,
    pub subtitle: String,
    pub value: String,
    pub tone: ActivityTone,
}

/// One grouped distribution bar rendered below the main chart row.
#[derive(Clone, Debug, PartialEq)]
pub struct DashboardDistribution {
    pub title: String,
    pub total_label: String,
    pub segments: Vec<DistributionSegment>,
    pub empty_label: Option<String>,
}

/// Complete, measured dashboard snapshot consumed by [`DashboardOverview`].
///
/// `Default` represents an empty dashboard with no fabricated metrics, series,
/// distributions, or recent rows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DashboardData {
    pub title: Option<String>,
    pub subtitle: Option<String>,
    /// Header jump buttons: `(label, resource_key, is_primary)`.
    pub primary_actions: Vec<(String, String, bool)>,
    pub kpis: Vec<DashboardKpi>,
    pub primary_series: Option<DashboardSeries>,
    pub recent_items_title: String,
    pub recent_items_meta: String,
    pub recent_items: Vec<DashboardActivityItem>,
    pub recent_items_empty: String,
    /// Optional `(label, resource_key)` button below the recent-records list.
    pub recent_items_cta: Option<(String, String)>,
    pub distributions: Vec<DashboardDistribution>,
    /// Optional footer/header note (for example explaining an offline fallback
    /// or truncated group list).
    pub status_note: Option<String>,
    pub loading: bool,
    pub error: Option<String>,
}

/// Derives `(start, middle, end)` x-axis labels strictly from `points`.
pub fn axis_labels(points: &[DashboardSeriesPoint]) -> (String, Option<String>, Option<String>) {
    match points {
        [] => (String::new(), None, None),
        [only] => (only.label.clone(), None, None),
        [first, last] => (first.label.clone(), None, Some(last.label.clone())),
        many => {
            let mid = many[many.len() / 2].label.clone();
            (
                many[0].label.clone(),
                Some(mid),
                Some(many[many.len() - 1].label.clone()),
            )
        }
    }
}

#[component]
pub fn DashboardOverview(
    on_jump_resource: Callback<String>,
    #[prop(into)] data: Signal<DashboardData>,
    #[prop(into, optional)] on_retry: Option<Callback<()>>,
    #[prop(into, optional)] chart_gradient_id: Option<String>,
) -> impl IntoView {
    let resolved_gradient_id = chart_gradient_id.unwrap_or_else(|| {
        gradient_id(
            "dashboard-primary-gradient",
            NEXT_DASHBOARD_GRADIENT_ID.fetch_add(1, Ordering::Relaxed),
        )
    });
    view! {
        {move || {
            let snapshot = data.get();
            let chart_gradient_id = resolved_gradient_id.clone();
            let heading = snapshot
                .title
                .unwrap_or_else(|| "Workspace overview".to_string());
            let subtitle = snapshot
                .subtitle
                .unwrap_or_else(|| "Live aggregates computed from active workspace records.".to_string());

            view! {
                <div class="animate-in fade-in mx-auto max-w-7xl space-y-8 p-8">
                    <div class="flex flex-col justify-between gap-4 sm:flex-row sm:items-center">
                        <div>
                            <h2 class="text-2xl font-bold tracking-tight text-zinc-900 dark:text-zinc-50">
                                {heading}
                            </h2>
                            <p class="mt-0.5 text-xs text-zinc-500">{subtitle}</p>
                        </div>
                        <div class="flex flex-wrap items-center gap-2">
                            {snapshot
                                .primary_actions
                                .into_iter()
                                .map(|(label, resource, is_primary)| {
                                    let variant = if is_primary {
                                        ButtonVariant::Primary
                                    } else {
                                        ButtonVariant::Outline
                                    };
                                    view! {
                                        <Button
                                            variant=variant
                                            size=ButtonSize::Sm
                                            on_click=Callback::new(move |_| {
                                                on_jump_resource.run(resource.clone());
                                            })
                                        >
                                            {label}
                                        </Button>
                                    }
                                })
                                .collect_view()}
                        </div>
                    </div>

                    {snapshot.status_note.map(|note| {
                        view! {
                            <div class="rounded-lg border border-zinc-200 bg-zinc-50 px-3.5 py-2 text-xs text-zinc-600 dark:border-zinc-800 dark:bg-zinc-900/60 dark:text-zinc-300">
                                {note}
                            </div>
                        }
                    })}

                    {if let Some(error) = snapshot.error {
                        view! {
                            <div
                                class="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-rose-500/30 bg-rose-500/10 px-4 py-3 text-xs text-rose-700 dark:text-rose-300"
                                role="alert"
                            >
                                <span>{format!("Unable to load dashboard aggregates: {error}")}</span>
                                {on_retry.map(|retry| {
                                    view! {
                                        <Button
                                            variant=ButtonVariant::Outline
                                            size=ButtonSize::Sm
                                            on_click=Callback::new(move |_| retry.run(()))
                                        >
                                            "Retry"
                                        </Button>
                                    }
                                })}
                            </div>
                        }
                        .into_any()
                    } else if snapshot.loading {
                        view! {
                            <div class="space-y-6" role="status" aria-live="polite">
                                <div class="grid grid-cols-1 gap-4 md:grid-cols-2 lg:grid-cols-4">
                                    {(0..4)
                                        .map(|_| {
                                            view! {
                                                <div class="h-28 animate-pulse rounded-xl border border-zinc-200 bg-zinc-100/70 dark:border-zinc-800 dark:bg-zinc-900/60"></div>
                                            }
                                        })
                                        .collect_view()}
                                </div>
                                <div class="h-72 animate-pulse rounded-xl border border-zinc-200 bg-zinc-100/70 dark:border-zinc-800 dark:bg-zinc-900/60"></div>
                                <span class="sr-only">"Loading workspace aggregates"</span>
                            </div>
                        }
                        .into_any()
                    } else {
                        let kpis = snapshot.kpis;
                        let primary_series = snapshot.primary_series;
                        let recent_title = if snapshot.recent_items_title.is_empty() {
                            "Recent records".to_string()
                        } else {
                            snapshot.recent_items_title
                        };
                        let recent_meta = snapshot.recent_items_meta;
                        let recent_items = snapshot.recent_items;
                        let recent_empty = if snapshot.recent_items_empty.is_empty() {
                            "No records available.".to_string()
                        } else {
                            snapshot.recent_items_empty
                        };
                        let recent_cta = snapshot.recent_items_cta;
                        let distributions = snapshot.distributions;

                        view! {
                            <div class="space-y-8">
                                {(!kpis.is_empty()).then(|| {
                                    view! {
                                        <div class="grid grid-cols-1 gap-4 md:grid-cols-2 lg:grid-cols-4">
                                            {kpis
                                                .into_iter()
                                                .map(|kpi| {
                                                    let delta = kpi.delta.unwrap_or_default();
                                                    let empty = kpi
                                                        .sparkline_empty_label
                                                        .unwrap_or_else(|| "No data".to_string());
                                                    view! {
                                                        <KpiCard
                                                            title=kpi.title
                                                            value=kpi.value
                                                            delta_percentage=delta
                                                            is_positive=kpi.is_positive
                                                            subtitle=kpi.subtitle
                                                            sparkline_data=kpi.sparkline
                                                            sparkline_empty_label=empty
                                                            color=kpi.color
                                                        />
                                                    }
                                                })
                                                .collect_view()}
                                        </div>
                                    }
                                })}

                                <div class="grid grid-cols-1 gap-6 lg:grid-cols-3">
                                    {match primary_series {
                                        Some(series) => {
                                            let values: Vec<f64> =
                                                series.points.iter().map(|p| p.value).collect();
                                            let (start_label, mid_label, end_label) =
                                                axis_labels(&series.points);
                                            let trailing_label = match (end_label, series.peak_label) {
                                                (Some(end), Some(peak)) => format!("{end} ({peak})"),
                                                (Some(end), None) => end,
                                                (None, Some(peak)) => peak,
                                                (None, None) => String::new(),
                                            };
                                            let empty_label = if series.empty_label.is_empty() {
                                                "No time-series data available".to_string()
                                            } else {
                                                series.empty_label
                                            };
                                            let has_axis = !series.points.is_empty();
                                            let aria = series.title.clone();
                                            view! {
                                                <div class="space-y-4 rounded-xl border border-zinc-200 bg-white p-6 shadow-xs dark:border-zinc-800 dark:bg-zinc-950 lg:col-span-2">
                                                    <div class="flex flex-wrap items-center justify-between gap-2">
                                                        <div>
                                                            <h3 class="text-sm font-bold text-zinc-900 dark:text-zinc-50">
                                                                {series.title}
                                                            </h3>
                                                            <p class="text-xs text-zinc-400">{series.subtitle}</p>
                                                        </div>
                                                        {series.badge.map(|(label, is_live)| {
                                                            let variant = if is_live {
                                                                BadgeVariant::Success
                                                            } else {
                                                                BadgeVariant::Warning
                                                            };
                                                            view! {
                                                                <Badge variant=variant dot=admin_ui::always(is_live)>
                                                                    {label}
                                                                </Badge>
                                                            }
                                                        })}
                                                    </div>

                                                    <AreaChart
                                                        data=values
                                                        height=210.0
                                                        color=series.color
                                                        gradient_id=chart_gradient_id
                                                        empty_label=empty_label
                                                        aria_label=aria
                                                    />

                                                    {has_axis.then(|| {
                                                        view! {
                                                            <div class="flex items-center justify-between gap-2 border-t border-zinc-100 pt-2 font-mono text-[11px] text-zinc-400 dark:border-zinc-900">
                                                                <span>{start_label}</span>
                                                                {mid_label.map(|mid| view! { <span>{mid}</span> })}
                                                                {(!trailing_label.is_empty())
                                                                    .then(|| view! { <span>{trailing_label}</span> })}
                                                            </div>
                                                        }
                                                    })}
                                                </div>
                                            }
                                            .into_any()
                                        }
                                        None => view! {
                                            <div class="flex min-h-64 items-center justify-center rounded-xl border border-dashed border-zinc-200 bg-white p-6 text-xs text-zinc-400 dark:border-zinc-800 dark:bg-zinc-950 lg:col-span-2">
                                                "No trend series configured."
                                            </div>
                                        }
                                        .into_any(),
                                    }}

                                    <div class="flex flex-col justify-between gap-4 rounded-xl border border-zinc-200 bg-white p-6 shadow-xs dark:border-zinc-800 dark:bg-zinc-950">
                                        <div class="space-y-4">
                                            <div class="flex items-center justify-between gap-2">
                                                <h3 class="text-sm font-bold text-zinc-900 dark:text-zinc-50">
                                                    {recent_title}
                                                </h3>
                                                {(!recent_meta.is_empty()).then(|| {
                                                    view! {
                                                        <span class="font-mono text-xs text-zinc-400">
                                                            {recent_meta}
                                                        </span>
                                                    }
                                                })}
                                            </div>

                                            {if recent_items.is_empty() {
                                                view! {
                                                    <div
                                                        class="rounded-lg border border-dashed border-zinc-200 px-3 py-8 text-center text-xs text-zinc-400 dark:border-zinc-800"
                                                        role="status"
                                                    >
                                                        {recent_empty}
                                                    </div>
                                                }
                                                .into_any()
                                            } else {
                                                view! {
                                                    <div class="space-y-3">
                                                        {recent_items
                                                            .into_iter()
                                                            .map(|item| {
                                                                view! { <ActivityRow item=item /> }
                                                            })
                                                            .collect_view()}
                                                    </div>
                                                }
                                                .into_any()
                                            }}
                                        </div>

                                        {recent_cta.map(|(label, resource)| {
                                            view! {
                                                <Button
                                                    variant=ButtonVariant::Outline
                                                    size=ButtonSize::Sm
                                                    class="w-full".to_string()
                                                    on_click=Callback::new(move |_| {
                                                        on_jump_resource.run(resource.clone());
                                                    })
                                                >
                                                    {label}
                                                </Button>
                                            }
                                        })}
                                    </div>
                                </div>

                                {(!distributions.is_empty()).then(|| {
                                    view! {
                                        <div class="grid grid-cols-1 gap-6 md:grid-cols-2">
                                            {distributions
                                                .into_iter()
                                                .map(|dist| {
                                                    let empty = dist
                                                        .empty_label
                                                        .unwrap_or_else(|| "No data available".to_string());
                                                    view! {
                                                        <DistributionBar
                                                            title=dist.title
                                                            total_label=dist.total_label
                                                            segments=dist.segments
                                                            empty_label=empty
                                                        />
                                                    }
                                                })
                                                .collect_view()}
                                        </div>
                                    }
                                })}
                            </div>
                        }
                        .into_any()
                    }}
                </div>
            }
        }}
    }
}

#[component]
fn ActivityRow(item: DashboardActivityItem) -> impl IntoView {
    let value_class = match item.tone {
        ActivityTone::Positive => "font-mono font-bold text-emerald-600 dark:text-emerald-400",
        ActivityTone::Warning => "font-mono font-semibold text-amber-600 dark:text-amber-400",
        ActivityTone::Muted => "font-mono text-zinc-400 line-through",
        ActivityTone::Neutral => "font-mono font-medium text-zinc-600 dark:text-zinc-300",
    };

    view! {
        <div class="flex items-center justify-between gap-3 border-b border-zinc-100 pb-2 text-xs last:border-0 dark:border-zinc-900">
            <div class="min-w-0">
                <div class="truncate font-semibold text-zinc-800 dark:text-zinc-200">{item.title}</div>
                <div class="truncate text-[11px] text-zinc-400">{item.subtitle}</div>
            </div>
            <span class=format!("shrink-0 {value_class}")>{item.value}</span>
        </div>
    }
}

fn format_digit_groups(digits: &str) -> String {
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// Formats an unsigned integer with comma thousands separators.
pub fn format_thousands(value: u64) -> String {
    format_digit_groups(&value.to_string())
}

/// Formats a finite USD currency amount (whole dollars with thousands separators,
/// or compact `"$1.25M"` when `compact` is `true` and `|value| >= 1_000`).
///
/// Formats the rounded float directly rather than casting through `u64`, so
/// finite amounts at or above `2^64` never silently saturate at `u64::MAX`.
pub fn format_currency(value: f64, compact: bool) -> String {
    if !value.is_finite() {
        return "—".to_string();
    }
    let abs = value.abs();
    let rounded = abs.round();
    let sign = if value.is_sign_negative() && rounded > 0.0 {
        "-"
    } else {
        ""
    };
    if compact {
        if abs >= 1_000_000_000.0 {
            return format!("{sign}${:.2}B", abs / 1_000_000_000.0);
        }
        if abs >= 1_000_000.0 {
            return format!("{sign}${:.2}M", abs / 1_000_000.0);
        }
        if abs >= 1_000.0 {
            return format!("{sign}${:.1}k", abs / 1_000.0);
        }
    }
    let digits = format!("{rounded:.0}");
    format!("{sign}${}", format_digit_groups(&digits))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_dashboard_data_contains_no_fabricated_entries() {
        let data = DashboardData::default();
        assert!(data.kpis.is_empty());
        assert!(data.primary_series.is_none());
        assert!(data.recent_items.is_empty());
        assert!(data.distributions.is_empty());
        assert!(!data.loading);
        assert!(data.error.is_none());
    }

    #[test]
    fn axis_labels_reflect_only_supplied_points() {
        assert_eq!(axis_labels(&[]), (String::new(), None, None));
        let pts = |labels: &[&str]| -> Vec<DashboardSeriesPoint> {
            labels
                .iter()
                .enumerate()
                .map(|(i, l)| DashboardSeriesPoint {
                    label: (*l).to_string(),
                    value: i as f64,
                })
                .collect()
        };
        assert_eq!(
            axis_labels(&pts(&["2026-01"])),
            ("2026-01".into(), None, None)
        );
        assert_eq!(
            axis_labels(&pts(&["2026-01", "2026-02"])),
            ("2026-01".into(), None, Some("2026-02".into()))
        );
        assert_eq!(
            axis_labels(&pts(&["2026-01", "2026-02", "2026-03"])),
            (
                "2026-01".into(),
                Some("2026-02".into()),
                Some("2026-03".into())
            )
        );
    }

    #[test]
    fn formats_thousands_and_currency() {
        assert_eq!(format_thousands(0), "0");
        assert_eq!(format_thousands(999), "999");
        assert_eq!(format_thousands(1_000), "1,000");
        assert_eq!(format_thousands(100_000), "100,000");
        assert_eq!(format_thousands(1_284_500), "1,284,500");

        assert_eq!(format_currency(0.0, false), "$0");
        assert_eq!(format_currency(1_284_500.0, false), "$1,284,500");
        assert_eq!(format_currency(131_250_000.0, true), "$131.25M");
        assert_eq!(format_currency(6_347_750.0, true), "$6.35M");
        assert_eq!(format_currency(-250.0, false), "-$250");
        assert_eq!(format_currency(-0.4, false), "$0");
        assert_eq!(
            format_currency(18_446_744_073_709_551_616.0, false),
            "$18,446,744,073,709,551,616"
        );
        assert_eq!(format_currency(f64::NAN, false), "—");
    }
}
