use leptos::prelude::*;

use crate::chart::{AreaChart, ChartColor};
use crate::distribution::{DistributionBar, DistributionSegment};
use crate::kpi_card::KpiCard;
use admin_ui::{Badge, BadgeVariant, Button, ButtonSize, ButtonVariant};

#[component]
pub fn DashboardOverview(
    on_jump_resource: Callback<String>,
    #[prop(default = 100_000u64)] customer_count: u64,
    #[prop(default = 10_000u64)] product_count: u64,
    #[prop(default = 50_000u64)] order_count: u64,
) -> impl IntoView {
    let revenue_trend = vec![
        42.0, 48.0, 45.0, 52.0, 58.0, 54.0, 63.0, 71.0, 68.0, 79.0, 85.0, 82.0, 94.0, 102.4,
    ];
    let customer_growth = vec![
        12.0, 14.0, 13.0, 18.0, 22.0, 25.0, 29.0, 31.0, 35.0, 38.0, 44.0, 49.0, 53.0, 58.0,
    ];
    let order_velocity = vec![
        88.0, 92.0, 85.0, 80.0, 95.0, 110.0, 105.0, 118.0, 122.0, 130.0, 128.0, 142.0, 138.0, 145.0,
    ];
    let incident_rate = vec![
        4.0, 3.0, 5.0, 2.0, 1.0, 0.0, 2.0, 1.0, 3.0, 1.0, 0.0, 1.0, 0.0, 0.0,
    ];

    let customer_distribution = vec![
        DistributionSegment::new(
            "Active accounts",
            (customer_count as f64 * 0.784) as u64,
            78.4,
            "bg-emerald-500",
        ),
        DistributionSegment::new(
            "Pending verification",
            (customer_count as f64 * 0.142) as u64,
            14.2,
            "bg-amber-500",
        ),
        DistributionSegment::new(
            "Suspended / inactive",
            (customer_count as f64 * 0.074) as u64,
            7.4,
            "bg-zinc-400 dark:bg-zinc-600",
        ),
    ];

    let order_fulfillment = vec![
        DistributionSegment::new(
            "Delivered & settled",
            (order_count as f64 * 0.824) as u64,
            82.4,
            "bg-sky-500",
        ),
        DistributionSegment::new(
            "Processing",
            (order_count as f64 * 0.136) as u64,
            13.6,
            "bg-violet-500",
        ),
        DistributionSegment::new(
            "Refunded / cancelled",
            (order_count as f64 * 0.04) as u64,
            4.0,
            "bg-rose-500",
        ),
    ];

    view! {
        <div class="animate-in fade-in mx-auto max-w-7xl space-y-8 p-8">
            <div class="flex flex-col justify-between gap-4 sm:flex-row sm:items-center">
                <div>
                    <h2 class="text-2xl font-bold tracking-tight text-zinc-900 dark:text-zinc-50">
                        "Executive workspace overview"
                    </h2>
                    <p class="mt-0.5 text-xs text-zinc-500">
                        "Pure-Rust SVG telemetry, ARR metrics and transaction health."
                    </p>
                </div>
                <div class="flex items-center gap-2">
                    <Button
                        variant=ButtonVariant::Outline
                        size=ButtonSize::Sm
                        on_click=Callback::new(move |_| on_jump_resource.run("customers".to_string()))
                    >
                        {format!("Manage {customer_count} customers →")}
                    </Button>
                    <Button
                        variant=ButtonVariant::Primary
                        size=ButtonSize::Sm
                        on_click=Callback::new(move |_| on_jump_resource.run("orders".to_string()))
                    >
                        "View order pipeline →"
                    </Button>
                </div>
            </div>

            <div class="grid grid-cols-1 gap-4 md:grid-cols-2 lg:grid-cols-4">
                <KpiCard
                    title="Annual run rate"
                    value="$1,284,500"
                    delta_percentage="+14.2%"
                    is_positive=true
                    subtitle="vs. $1.12M previous 30d"
                    sparkline_data=revenue_trend.clone()
                    color=ChartColor::Emerald
                />
                <KpiCard
                    title="Customer base"
                    value=format_thousands(customer_count)
                    delta_percentage="+8.4%"
                    is_positive=true
                    subtitle=format!("{customer_count} enterprise records")
                    sparkline_data=customer_growth
                    color=ChartColor::Sky
                />
                <KpiCard
                    title="Order volume"
                    value=format_thousands(order_count)
                    delta_percentage="+18.1%"
                    is_positive=true
                    subtitle=format!("Across {} product SKUs", format_thousands(product_count))
                    sparkline_data=order_velocity
                    color=ChartColor::Violet
                />
                <KpiCard
                    title="System exceptions"
                    value="0.02%"
                    delta_percentage="-0.8%"
                    is_positive=true
                    subtitle="Zero downtime recorded"
                    sparkline_data=incident_rate
                    color=ChartColor::Zinc
                />
            </div>

            <div class="grid grid-cols-1 gap-6 lg:grid-cols-3">
                <div class="space-y-4 rounded-xl border border-zinc-200 bg-white p-6 shadow-xs dark:border-zinc-800 dark:bg-zinc-950 lg:col-span-2">
                    <div class="flex items-center justify-between">
                        <div>
                            <h3 class="text-sm font-bold text-zinc-900 dark:text-zinc-50">
                                "Gross revenue velocity (trailing 14 days)"
                            </h3>
                            <p class="text-xs text-zinc-400">
                                "Pure-Rust SVG vector rendering with gradient area fill."
                            </p>
                        </div>
                        <Badge variant=BadgeVariant::Success dot=admin_ui::always(true)>
                            "Live stream"
                        </Badge>
                    </div>

                    <AreaChart
                        data=revenue_trend
                        height=210.0
                        color=ChartColor::Emerald
                        gradient_id="rev-gradient"
                    />

                    <div class="flex items-center justify-between border-t border-zinc-100 pt-2 font-mono text-[11px] text-zinc-400 dark:border-zinc-900">
                        <span>"Day 01"</span>
                        <span>"Day 07"</span>
                        <span>"Day 14 (peak $102.4k/day)"</span>
                    </div>
                </div>

                <div class="flex flex-col justify-between gap-4 rounded-xl border border-zinc-200 bg-white p-6 shadow-xs dark:border-zinc-800 dark:bg-zinc-950">
                    <div class="space-y-4">
                        <div class="flex items-center justify-between">
                            <h3 class="text-sm font-bold text-zinc-900 dark:text-zinc-50">
                                "Recent transactions"
                            </h3>
                            <span class="font-mono text-xs text-zinc-400">"real-time"</span>
                        </div>

                        <div class="space-y-3">
                            <TransactionRow
                                title="Order #549,991"
                                subtitle="Stark Industries • 4 nodes"
                                value="+$4,800.00"
                            />
                            <TransactionRow
                                title="Order #549,990"
                                subtitle="Wayne Enterprises • Security hub"
                                value="+$1,250.00"
                            />
                            <TransactionRow
                                title="Customer #099,998"
                                subtitle="Cyberdyne Systems • Tier 1 upgrade"
                                value="Active"
                            />
                            <TransactionRow
                                title="SKU #1094"
                                subtitle="AI Compute Node X0094"
                                value="Low stock (4)"
                            />
                        </div>
                    </div>

                    <Button
                        variant=ButtonVariant::Outline
                        size=ButtonSize::Sm
                        class="w-full".to_string()
                        on_click=Callback::new(move |_| on_jump_resource.run("orders".to_string()))
                    >
                        {format!("View all {} orders →", format_thousands(order_count))}
                    </Button>
                </div>
            </div>

            <div class="grid grid-cols-1 gap-6 md:grid-cols-2">
                <DistributionBar
                    title="Customer account status"
                    total_label=format!("{} registered records", format_thousands(customer_count))
                    segments=customer_distribution
                />
                <DistributionBar
                    title="Order fulfilment pipeline"
                    total_label=format!("{} transactions", format_thousands(order_count))
                    segments=order_fulfillment
                />
            </div>
        </div>
    }
}

#[component]
fn TransactionRow(
    #[prop(into)] title: String,
    #[prop(into)] subtitle: String,
    #[prop(into)] value: String,
) -> impl IntoView {
    let is_amount = value.starts_with('+');
    let is_status = value == "Active";

    view! {
        <div class="flex items-center justify-between gap-3 border-b border-zinc-100 pb-2 text-xs last:border-0 dark:border-zinc-900">
            <div class="min-w-0">
                <div class="truncate font-semibold text-zinc-800 dark:text-zinc-200">{title}</div>
                <div class="truncate text-[11px] text-zinc-400">{subtitle}</div>
            </div>
            {if is_status {
                view! { <Badge variant=BadgeVariant::Success>"Active"</Badge> }.into_any()
            } else if is_amount {
                view! {
                    <span class="font-mono font-bold text-emerald-600 dark:text-emerald-400">{value}</span>
                }.into_any()
            } else {
                view! { <span class="font-mono text-zinc-500">{value}</span> }.into_any()
            }}
        </div>
    }
}

fn format_thousands(value: u64) -> String {
    let digits = value.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_thousands_with_commas() {
        assert_eq!(format_thousands(0), "0");
        assert_eq!(format_thousands(999), "999");
        assert_eq!(format_thousands(1_000), "1,000");
        assert_eq!(format_thousands(100_000), "100,000");
        assert_eq!(format_thousands(1_284_500), "1,284,500");
    }
}
