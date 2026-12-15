use leptos::prelude::*;

#[derive(Clone, PartialEq)]
pub struct DistributionSegment {
    pub label: String,
    pub count: u64,
    pub percentage: f64,
    pub color_class: String,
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
            percentage,
            color_class: color_class.into(),
        }
    }

    /// Builds proportional segments from raw counts.
    pub fn proportional(entries: &[(&str, u64, &str)]) -> Vec<DistributionSegment> {
        let total: u64 = entries.iter().map(|(_, count, _)| *count).sum();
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
) -> impl IntoView {
    view! {
        <div class="space-y-4 rounded-xl border border-zinc-200 bg-white p-5 shadow-xs dark:border-zinc-800 dark:bg-zinc-950">
            <div class="flex items-center justify-between gap-2">
                <span class="text-sm font-bold text-zinc-900 dark:text-zinc-50">{title}</span>
                <span class="font-mono text-xs text-zinc-400">{total_label}</span>
            </div>

            <div class="flex h-2.5 w-full overflow-hidden rounded-full bg-zinc-100 dark:bg-zinc-900">
                {segments
                    .iter()
                    .map(|segment| {
                        view! {
                            <div
                                class=format!("h-full transition-all duration-300 {}", segment.color_class)
                                style=format!("width: {:.2}%;", segment.percentage)
                                title=format!(
                                    "{}: {} ({:.1}%)",
                                    segment.label, segment.count, segment.percentage
                                )
                            ></div>
                        }
                    })
                    .collect_view()}
            </div>

            <div class="flex flex-wrap items-center gap-4 pt-1">
                {segments
                    .into_iter()
                    .map(|segment| {
                        view! {
                            <div class="flex items-center gap-2 text-xs">
                                <span class=format!("h-2 w-2 rounded-full {}", segment.color_class)></span>
                                <span class="font-medium text-zinc-600 dark:text-zinc-400">
                                    {segment.label}
                                </span>
                                <span class="font-mono text-[11px] text-zinc-400">
                                    {segment.count} " (" {format!("{:.1}%", segment.percentage)} ")"
                                </span>
                            </div>
                        }
                    })
                    .collect_view()}
            </div>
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
}
