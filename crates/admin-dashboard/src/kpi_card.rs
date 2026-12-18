use leptos::prelude::*;

use crate::chart::{ChartColor, Sparkline};

#[component]
pub fn KpiCard(
    #[prop(into)] title: String,
    #[prop(into)] value: String,
    #[prop(into, optional)] delta_percentage: Option<String>,
    #[prop(default = true)] is_positive: bool,
    #[prop(into)] subtitle: String,
    #[prop(into)] sparkline_data: Vec<f64>,
    #[prop(default = ChartColor::Emerald)] color: ChartColor,
    #[prop(into, optional)] sparkline_empty_label: Option<String>,
) -> impl IntoView {
    let (delta_class, arrow) = if is_positive {
        (
            "border-emerald-500/20 bg-emerald-500/10 text-emerald-600 dark:text-emerald-400",
            "↗",
        )
    } else {
        (
            "border-rose-500/20 bg-rose-500/10 text-rose-600 dark:text-rose-400",
            "↘",
        )
    };
    let delta = delta_percentage.filter(|text| !text.trim().is_empty());

    view! {
        <div class="space-y-3 rounded-xl border border-zinc-200 bg-white p-5 shadow-xs transition-colors hover:border-zinc-300 dark:border-zinc-800 dark:bg-zinc-950 dark:hover:border-zinc-700">
            <div class="flex items-center justify-between gap-2">
                <span class="text-[11px] font-semibold uppercase tracking-wider text-zinc-500 dark:text-zinc-400">
                    {title}
                </span>
                {delta.map(|text| {
                    view! {
                        <span class=format!(
                            "flex items-center gap-1 rounded border px-1.5 py-0.5 font-mono text-[11px] font-semibold {delta_class}"
                        )>
                            <span>{text}</span>
                            <span>{arrow}</span>
                        </span>
                    }
                })}
            </div>

            <div class="flex items-end justify-between gap-3">
                <div class="min-w-0">
                    <div class="truncate text-2xl font-bold tracking-tight text-zinc-900 dark:text-zinc-50">
                        {value}
                    </div>
                    <div class="mt-0.5 truncate font-mono text-[11px] text-zinc-400">{subtitle}</div>
                </div>
                {match sparkline_empty_label {
                    Some(empty) => view! {
                        <Sparkline data=sparkline_data color=color empty_label=empty />
                    }
                    .into_any(),
                    None => view! {
                        <Sparkline data=sparkline_data color=color />
                    }
                    .into_any(),
                }}
            </div>
        </div>
    }
}
