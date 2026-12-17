use leptos::prelude::*;

use crate::overview::format_thousands;

#[derive(Clone, Debug, PartialEq)]
pub struct DistributionSegment {
    pub label: String,
    pub count: u64,
    pub percentage: f64,
    pub color_class: String,
}

fn clamp_percentage(value: f64) -> f64 {
    if value.is_finite() {
        value.clamp(0.0, 100.0)
    } else {
        0.0
    }
}

impl DistributionSegment {
    pub fn new(
        label: impl Into<String>,
        count: u64,
        percentage: f64,
        color_class: impl Into<String>,
    ) -> Self {
        Self {
            label: label.into(),
            count,
            percentage: clamp_percentage(percentage),
            color_class: color_class.into(),
        }
    }

    /// Builds proportional segments from raw counts without saturating `u64`
    /// sums on large totals.
    pub fn proportional(entries: &[(&str, u64, &str)]) -> Vec<DistributionSegment> {
        let total: u128 = entries.iter().map(|(_, count, _)| u128::from(*count)).sum();
        entries
            .iter()
            .map(|(label, count, color)| {
                let percentage = if total == 0 {
                    0.0
                } else {
                    (*count as f64 / total as f64) * 100.0
                };
                DistributionSegment::new(*label, *count, percentage, *color)
            })
            .collect()
    }
}

#[component]
pub fn DistributionBar(
    #[prop(into)] title: String,
    #[prop(into)] total_label: String,
    #[prop(into)] segments: Vec<DistributionSegment>,
    #[prop(into, optional)] empty_label: Option<String>,
) -> impl IntoView {
    let normalized: Vec<DistributionSegment> = segments
        .into_iter()
        .map(|mut segment| {
            segment.percentage = clamp_percentage(segment.percentage);
            segment
        })
        .collect();
    let has_data = normalized.iter().any(|segment| segment.count > 0);
    let empty_text = empty_label.unwrap_or_else(|| "No data available".to_string());

    view! {
        <div class="space-y-4 rounded-xl border border-zinc-200 bg-white p-5 shadow-xs dark:border-zinc-800 dark:bg-zinc-950">
            <div class="flex items-center justify-between gap-2">
                <span class="text-sm font-bold text-zinc-900 dark:text-zinc-50">{title}</span>
                <span class="font-mono text-xs text-zinc-400">{total_label}</span>
            </div>

            {if !has_data {
                view! {
                    <div
                        class="rounded-lg border border-dashed border-zinc-200 px-3 py-4 text-center text-xs text-zinc-400 dark:border-zinc-800"
                        role="status"
                    >
                        {empty_text}
                    </div>
                }
                .into_any()
            } else {
                view! {
                    <div class="space-y-4">
                        <div class="flex h-2.5 w-full overflow-hidden rounded-full bg-zinc-100 dark:bg-zinc-900">
                            {normalized
                                .iter()
                                .map(|segment| {
                                    let width = segment.percentage;
                                    view! {
                                        <div
                                            class=format!(
                                                "h-full transition-all duration-300 {}",
                                                segment.color_class
                                            )
                                            style=format!("width: {width:.2}%;")
                                            title=format!(
                                                "{}: {} ({width:.1}%)",
                                                segment.label,
                                                format_thousands(segment.count)
                                            )
                                        ></div>
                                    }
                                })
                                .collect_view()}
                        </div>

                        <div class="flex flex-wrap items-center gap-4 pt-1">
                            {normalized
                                .into_iter()
                                .map(|segment| {
                                    view! {
                                        <div class="flex items-center gap-2 text-xs">
                                            <span class=format!(
                                                "h-2 w-2 rounded-full {}",
                                                segment.color_class
                                            )></span>
                                            <span class="font-medium text-zinc-600 dark:text-zinc-400">
                                                {segment.label}
                                            </span>
                                            <span class="font-mono text-[11px] text-zinc-400">
                                                {format_thousands(segment.count)}
                                                " ("
                                                {format!("{:.1}%", segment.percentage)}
                                                ")"
                                            </span>
                                        </div>
                                    }
                                })
                                .collect_view()}
                        </div>
                    </div>
                }
                .into_any()
            }}
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentages_are_proportional() {
        let segments = DistributionSegment::proportional(&[
            ("Active", 75, "bg-emerald-500"),
            ("Pending", 25, "bg-amber-500"),
        ]);

        assert!((segments[0].percentage - 75.0).abs() < 0.001);
        assert!((segments[1].percentage - 25.0).abs() < 0.001);
    }

    #[test]
    fn empty_totals_do_not_divide_by_zero() {
        let segments = DistributionSegment::proportional(&[("None", 0, "bg-zinc-500")]);
        assert_eq!(segments[0].percentage, 0.0);
    }

    #[test]
    fn new_clamps_non_finite_and_out_of_range_percentages() {
        assert_eq!(
            DistributionSegment::new("NaN", 1, f64::NAN, "bg-zinc-500").percentage,
            0.0
        );
        assert_eq!(
            DistributionSegment::new("High", 1, 150.0, "bg-zinc-500").percentage,
            100.0
        );
        assert_eq!(
            DistributionSegment::new("Low", 1, -10.0, "bg-zinc-500").percentage,
            0.0
        );
        assert_eq!(clamp_percentage(150.0), 100.0);
        assert_eq!(clamp_percentage(f64::NAN), 0.0);
    }

    #[test]
    fn proportional_does_not_saturate_u64_totals() {
        let segments = DistributionSegment::proportional(&[
            ("A", u64::MAX, "bg-emerald-500"),
            ("B", u64::MAX, "bg-amber-500"),
        ]);
        assert!((segments[0].percentage - 50.0).abs() < 0.001);
        assert!((segments[1].percentage - 50.0).abs() < 0.001);
    }
}
