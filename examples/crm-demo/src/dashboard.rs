//! Data-driven CRM dashboard wiring `admin-dashboard::DashboardOverview` to
//! real server-side / fallback aggregates via `DataProvider::aggregate`.

use admin_core::{
    mask_sensitive_value, AggregateBucket, AggregateQuery, AggregateResult, DataProvider,
    DataProviderExt, EnterprisePolicy, FieldPermission, GetListParams, Role, SharedProvider, Sort,
    TimeBucket,
};
use admin_dashboard::{
    format_currency, format_thousands, ActivityTone, ChartColor, DashboardActivityItem,
    DashboardData, DashboardDistribution, DashboardKpi, DashboardOverview, DashboardSeries,
    DashboardSeriesPoint, DistributionSegment,
};
use admin_leptos::AuthController;
use admin_query::QueryClient;
use admin_rest::ResilientDataProvider;
use crm_shared::Order;
use gloo_timers::future::TimeoutFuture;
use leptos::prelude::*;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

static DASHBOARD_REQUEST_SEQ: AtomicU64 = AtomicU64::new(0);

const SERIES_MONTHS: usize = 12;
const RECENT_ORDER_LIMIT: u64 = 5;
const MAX_EPOCH_RETRIES: usize = 2;
const DASHBOARD_TIMEOUT_MS: u32 = 15_000;

fn project_order_field(role: &Role, field: &str, raw: &str) -> String {
    match <Order as EnterprisePolicy<Order>>::field_permission(role, field) {
        FieldPermission::Hidden => "—".to_string(),
        FieldPermission::Masked => mask_sensitive_value(raw),
        FieldPermission::ReadOnly | FieldPermission::ReadWrite => raw.to_string(),
    }
}

fn build_distribution_segments<F>(agg: &AggregateResult, style: F) -> Vec<DistributionSegment>
where
    F: Fn(&str) -> (String, &'static str),
{
    let mut owned: Vec<(String, u64, &'static str)> = agg
        .groups
        .iter()
        .map(|bucket| {
            let (label, color) = style(&bucket.key);
            (label, bucket.count, color)
        })
        .collect();
    if agg.groups_truncated > 0 {
        let shown: u64 = agg
            .groups
            .iter()
            .fold(0u64, |acc, b| acc.saturating_add(b.count));
        let remaining = agg.total.saturating_sub(shown);
        if remaining > 0 {
            owned.push((
                format!("Other ({} groups)", format_thousands(agg.groups_truncated)),
                remaining,
                "bg-zinc-400 dark:bg-zinc-600",
            ));
        }
    }
    let refs: Vec<(&str, u64, &str)> = owned
        .iter()
        .map(|(label, count, color)| (label.as_str(), *count, *color))
        .collect();
    DistributionSegment::proportional(&refs)
}

fn peak_bucket_label(series: &[AggregateBucket]) -> Option<String> {
    let mut best: Option<(&str, f64)> = None;
    for bucket in series {
        if bucket.count == 0 {
            continue;
        }
        if let Some(value) = bucket.sum.filter(|v| v.is_finite()) {
            match best {
                Some((_, current)) if value <= current => {}
                _ => best = Some((bucket.key.as_str(), value)),
            }
        }
    }
    best.map(|(label, value)| format!("peak {} in {label}", format_currency(value, true)))
}

fn build_dashboard_data(
    customers: &AggregateResult,
    products: &AggregateResult,
    orders: &AggregateResult,
    recent_orders: &[Order],
    is_live: bool,
    role: Role,
) -> DashboardData {
    let order_value_display = orders
        .sum
        .filter(|v| v.is_finite())
        .map(|v| format_currency(v, true))
        .unwrap_or_else(|| "No data".to_string());
    let order_value_subtitle = if orders.total == 0 {
        "No active orders".to_string()
    } else if orders.sum_count == orders.total {
        format!(
            "{} across {} orders",
            orders
                .sum
                .map(|v| format_currency(v, false))
                .unwrap_or_else(|| "No data".to_string()),
            format_thousands(orders.total)
        )
    } else {
        format!(
            "{} of {} order amounts parsed",
            format_thousands(orders.sum_count),
            format_thousands(orders.total)
        )
    };

    let has_measured_series = orders
        .series
        .iter()
        .any(|bucket| bucket.count > 0 && bucket.sum.is_some_and(f64::is_finite));

    let revenue_sparkline: Vec<f64> = if has_measured_series {
        orders
            .series
            .iter()
            .map(|bucket| bucket.sum.unwrap_or(f64::NAN))
            .collect()
    } else {
        Vec::new()
    };
    let order_count_sparkline: Vec<f64> = orders
        .series
        .iter()
        .map(|bucket| bucket.count as f64)
        .collect();

    let product_subtitle = match products.sum.filter(|v| v.is_finite()) {
        Some(total_price) => format!(
            "Unit price sum {} · no date field",
            format_currency(total_price, true)
        ),
        None if products.total == 0 => "No active products".to_string(),
        None => "No parseable prices · no date field".to_string(),
    };

    let kpis = vec![
        DashboardKpi {
            title: "Total order value".to_string(),
            value: order_value_display,
            subtitle: order_value_subtitle,
            delta: None,
            is_positive: true,
            sparkline: revenue_sparkline,
            sparkline_empty_label: Some("No data".to_string()),
            color: ChartColor::Emerald,
        },
        DashboardKpi {
            title: "Customers".to_string(),
            value: format_thousands(customers.total),
            subtitle: "Active records · no date field".to_string(),
            delta: None,
            is_positive: true,
            sparkline: Vec::new(),
            sparkline_empty_label: Some("No trend".to_string()),
            color: ChartColor::Sky,
        },
        DashboardKpi {
            title: "Orders".to_string(),
            value: format_thousands(orders.total),
            subtitle: if orders.series.is_empty() {
                "No dated orders".to_string()
            } else {
                format!("Trailing {} monthly buckets", orders.series.len())
            },
            delta: None,
            is_positive: true,
            sparkline: order_count_sparkline,
            sparkline_empty_label: Some("No data".to_string()),
            color: ChartColor::Violet,
        },
        DashboardKpi {
            title: "Products".to_string(),
            value: format_thousands(products.total),
            subtitle: product_subtitle,
            delta: None,
            is_positive: true,
            sparkline: Vec::new(),
            sparkline_empty_label: Some("No trend".to_string()),
            color: ChartColor::Zinc,
        },
    ];

    let series_points: Vec<DashboardSeriesPoint> = if has_measured_series {
        orders
            .series
            .iter()
            .map(|bucket| DashboardSeriesPoint {
                label: bucket.key.clone(),
                value: bucket.sum.unwrap_or(f64::NAN),
            })
            .collect()
    } else {
        Vec::new()
    };

    let mut series_subtitle = if orders.series.is_empty() {
        "Summed from Order.total_amount by Order.placed_on.".to_string()
    } else {
        format!(
            "Monthly sum of Order.total_amount ({}–{}).",
            orders.series[0].key,
            orders.series[orders.series.len() - 1].key
        )
    };
    if orders.unparsed_dates > 0 {
        series_subtitle.push_str(&format!(
            " {} active order(s) without valid dates excluded.",
            format_thousands(orders.unparsed_dates)
        ));
    }

    let badge = if is_live {
        ("Live backend".to_string(), true)
    } else {
        ("Offline fallback".to_string(), false)
    };

    let primary_series = Some(DashboardSeries {
        title: "Order revenue by month".to_string(),
        subtitle: series_subtitle,
        badge: Some(badge),
        points: series_points,
        peak_label: if has_measured_series {
            peak_bucket_label(&orders.series)
        } else {
            None
        },
        color: ChartColor::Emerald,
        empty_label: if orders.total == 0 {
            "No active orders to plot.".to_string()
        } else if orders.sum_count == 0 {
            "No parseable order amounts available.".to_string()
        } else if orders.series.is_empty() {
            "No orders with valid placement dates.".to_string()
        } else {
            "No dated orders have parseable amounts.".to_string()
        },
    });

    let recent_items: Vec<DashboardActivityItem> = recent_orders
        .iter()
        .map(|order| {
            let customer = project_order_field(&role, "customer_name", &order.customer_name);
            let placed_on = project_order_field(&role, "placed_on", &order.placed_on);
            let amount = project_order_field(&role, "total_amount", &order.total_amount);
            let tone = match order.status.as_str() {
                "Active" => ActivityTone::Positive,
                "Pending" => ActivityTone::Warning,
                "Inactive" => ActivityTone::Muted,
                _ => ActivityTone::Neutral,
            };
            DashboardActivityItem {
                title: format!("Order #{}", format_thousands(order.id)),
                subtitle: if placed_on.trim().is_empty() {
                    customer
                } else {
                    format!("{customer} • {placed_on}")
                },
                value: amount,
                tone,
            }
        })
        .collect();

    let customer_segments = build_distribution_segments(customers, |raw| match raw {
        "Active" => ("Active".to_string(), "bg-emerald-500"),
        "Pending" => ("Pending".to_string(), "bg-amber-500"),
        "Inactive" => ("Inactive".to_string(), "bg-zinc-400 dark:bg-zinc-600"),
        "" => ("(empty)".to_string(), "bg-zinc-300 dark:bg-zinc-700"),
        other => (other.to_string(), "bg-sky-500"),
    });
    let order_segments = build_distribution_segments(orders, |raw| match raw {
        "Active" => ("Delivered".to_string(), "bg-sky-500"),
        "Pending" => ("Processing".to_string(), "bg-violet-500"),
        "Inactive" => ("Cancelled".to_string(), "bg-rose-500"),
        "" => ("(empty)".to_string(), "bg-zinc-300 dark:bg-zinc-700"),
        other => (other.to_string(), "bg-zinc-400 dark:bg-zinc-600"),
    });

    let distributions = vec![
        DashboardDistribution {
            title: "Customer account status".to_string(),
            total_label: format!("{} active records", format_thousands(customers.total)),
            segments: customer_segments,
            empty_label: Some("No active customers.".to_string()),
        },
        DashboardDistribution {
            title: "Order fulfillment pipeline".to_string(),
            total_label: format!("{} active orders", format_thousands(orders.total)),
            segments: order_segments,
            empty_label: Some("No active orders.".to_string()),
        },
    ];

    let status_note = if !is_live {
        Some(
            "Showing aggregates from the smaller in-memory offline fallback dataset while the Axum backend is unreachable."
                .to_string(),
        )
    } else {
        None
    };

    DashboardData {
        title: Some("Workspace overview".to_string()),
        subtitle: Some("Real-time aggregates computed from active backend records.".to_string()),
        primary_actions: vec![
            (
                format!("Manage {} customers →", format_thousands(customers.total)),
                "customers".to_string(),
                false,
            ),
            (
                "View order pipeline →".to_string(),
                "orders".to_string(),
                true,
            ),
        ],
        kpis,
        primary_series,
        recent_items_title: "Recent orders".to_string(),
        recent_items_meta: "Latest by date".to_string(),
        recent_items,
        recent_items_empty: "No active orders yet.".to_string(),
        recent_items_cta: Some((
            format!("View all {} orders →", format_thousands(orders.total)),
            "orders".to_string(),
        )),
        distributions,
        status_note,
        loading: false,
        error: None,
    }
}

#[component]
pub fn CrmDashboard(on_jump_resource: Callback<String>) -> impl IntoView {
    let provider = expect_context::<SharedProvider>();
    let query_client = expect_context::<QueryClient>();
    let resilient = expect_context::<Arc<ResilientDataProvider>>();
    let auth = expect_context::<AuthController>();

    let data = RwSignal::new(DashboardData {
        loading: true,
        ..Default::default()
    });
    let retry_tick = RwSignal::new(0u64);
    let live_signal = resilient.live();

    Effect::new(move |_| {
        let _rev = query_client.invalidation_revision.get();
        let _cust_rev = query_client.resource_revision("customers");
        let _prod_rev = query_client.resource_revision("products");
        let _ord_rev = query_client.resource_revision("orders");
        let _user = auth.user.get().map(|u| u.id);
        let role = auth.role.get();
        let is_live = live_signal.get();
        let _retry = retry_tick.get();

        let token = DASHBOARD_REQUEST_SEQ
            .fetch_add(1, Ordering::SeqCst)
            .wrapping_add(1);
        let finished = Arc::new(AtomicBool::new(false));
        let _ = data.try_update(|snapshot| {
            // Keep existing numbers visible during background refreshes unless
            // we have not loaded yet or are recovering from an error.
            if snapshot.kpis.is_empty() || snapshot.error.is_some() {
                snapshot.loading = true;
                snapshot.error = None;
            }
        });

        // Bound the batch so a stalled request that accepts the connection
        // without finishing cannot trap the dashboard on its loading skeleton.
        // (`RestDataProvider` / `gloo-net` does not expose `AbortSignal` hooks
        // yet, so advancing `DASHBOARD_REQUEST_SEQ` ensures any late response
        // from this stalled batch is discarded.)
        let finished_for_timer = finished.clone();
        leptos::task::spawn_local(async move {
            TimeoutFuture::new(DASHBOARD_TIMEOUT_MS).await;
            if !finished_for_timer.swap(true, Ordering::SeqCst)
                && DASHBOARD_REQUEST_SEQ
                    .compare_exchange(
                        token,
                        token.wrapping_add(1),
                        Ordering::SeqCst,
                        Ordering::SeqCst,
                    )
                    .is_ok()
            {
                let _ = data.try_set(DashboardData {
                    loading: false,
                    error: Some(format!(
                        "Loading dashboard aggregates timed out after {} seconds. Please retry.",
                        DASHBOARD_TIMEOUT_MS / 1_000
                    )),
                    ..Default::default()
                });
            }
        });

        let provider = provider.clone();
        let resilient = resilient.clone();
        leptos::task::spawn_local(async move {
            let customers_query = AggregateQuery::default().with_group_by("status");
            let products_query = AggregateQuery::default().with_sum_field("price");
            let orders_query = AggregateQuery::default()
                .with_group_by("status")
                .with_time_series("placed_on", TimeBucket::Month)
                .with_sum_field("total_amount")
                .with_limit(SERIES_MONTHS);
            let recent_params = GetListParams::new(1, RECENT_ORDER_LIMIT)
                .with_sorts(vec![Sort::desc("placed_on"), Sort::desc("id")]);

            for _attempt in 0..MAX_EPOCH_RETRIES {
                if DASHBOARD_REQUEST_SEQ.load(Ordering::SeqCst) != token {
                    finished.store(true, Ordering::SeqCst);
                    return;
                }
                let start_epoch = provider.source_epoch();
                let attempt_live = resilient.live().get_untracked();

                let batch: Result<_, admin_core::DataError> = async {
                    let customers = provider
                        .aggregate("customers", customers_query.clone())
                        .await?;
                    let products = provider
                        .aggregate("products", products_query.clone())
                        .await?;
                    let orders = provider.aggregate("orders", orders_query.clone()).await?;
                    let recent = provider
                        .get_list::<Order>("orders", recent_params.clone())
                        .await?;
                    Ok((customers, products, orders, recent))
                }
                .await;

                if DASHBOARD_REQUEST_SEQ.load(Ordering::SeqCst) != token {
                    finished.store(true, Ordering::SeqCst);
                    return;
                }
                if provider.source_epoch() != start_epoch {
                    // If `live` also flipped, the Effect above re-runs
                    // automatically; otherwise retry once against the new
                    // backend/profile generation so we never mix snapshots.
                    if resilient.live().get_untracked() != is_live {
                        finished.store(true, Ordering::SeqCst);
                        return;
                    }
                    continue;
                }

                if finished.swap(true, Ordering::SeqCst)
                    || DASHBOARD_REQUEST_SEQ.load(Ordering::SeqCst) != token
                {
                    return;
                }
                match batch {
                    Ok((customers, products, orders, recent)) => {
                        let snapshot = build_dashboard_data(
                            &customers,
                            &products,
                            &orders,
                            &recent.data,
                            attempt_live,
                            role,
                        );
                        let _ = data.try_set(snapshot);
                    }
                    Err(error) => {
                        let _ = data.try_set(DashboardData {
                            loading: false,
                            error: Some(error.message()),
                            ..Default::default()
                        });
                    }
                }
                return;
            }

            if !finished.swap(true, Ordering::SeqCst)
                && DASHBOARD_REQUEST_SEQ.load(Ordering::SeqCst) == token
            {
                let _ = data.try_set(DashboardData {
                    loading: false,
                    error: Some(
                        "Backend connection switched while loading aggregates. Please retry."
                            .to_string(),
                    ),
                    ..Default::default()
                });
            }
        });
    });

    let on_retry = Callback::new(move |_| {
        let _ = retry_tick.try_update(|tick| *tick = tick.saturating_add(1));
    });

    view! {
        <DashboardOverview
            on_jump_resource=on_jump_resource
            data=Signal::derive(move || data.get())
            on_retry=on_retry
        />
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_dashboard_data_handles_empty_workspace_honestly() {
        let empty = AggregateResult::default();
        let data = build_dashboard_data(&empty, &empty, &empty, &[], true, Role::Admin);
        assert_eq!(data.kpis.len(), 4);
        assert_eq!(data.kpis[0].value, "No data");
        assert_eq!(data.kpis[1].value, "0");
        assert_eq!(data.kpis[2].value, "0");
        assert_eq!(data.kpis[3].value, "0");
        assert!(data.kpis.iter().all(|kpi| kpi.delta.is_none()));
        assert!(data.kpis.iter().all(|kpi| kpi.sparkline.is_empty()));
        assert!(data.primary_series.as_ref().unwrap().points.is_empty());
        assert!(data.recent_items.is_empty());
        assert!(data.status_note.is_none());
    }

    #[test]
    fn build_dashboard_data_maps_fulfillment_truncation_and_offline_badge() {
        let customers = AggregateResult {
            total: 100,
            groups: vec![AggregateBucket {
                key: "Active".into(),
                count: 60,
                sum: None,
            }],
            groups_truncated: 2,
            ..Default::default()
        };
        let products = AggregateResult {
            total: 5,
            sum: Some(500.0),
            sum_count: 5,
            ..Default::default()
        };
        let orders = AggregateResult {
            total: 3,
            sum: Some(1_500.0),
            sum_count: 3,
            groups: vec![
                AggregateBucket {
                    key: "Active".into(),
                    count: 2,
                    sum: Some(1_000.0),
                },
                AggregateBucket {
                    key: "Pending".into(),
                    count: 1,
                    sum: Some(500.0),
                },
            ],
            series: vec![
                AggregateBucket {
                    key: "2026-11".into(),
                    count: 1,
                    sum: Some(500.0),
                },
                AggregateBucket {
                    key: "2026-12".into(),
                    count: 2,
                    sum: Some(1_000.0),
                },
            ],
            unparsed_dates: 1,
            ..Default::default()
        };
        let recent = vec![Order {
            id: 500_001,
            customer_name: "Customer 000001".into(),
            customer_id: 1,
            total_amount: "$500.00".into(),
            status: "Pending".into(),
            placed_on: "2026-12-14".into(),
            deleted_at: String::new(),
        }];

        let data =
            build_dashboard_data(&customers, &products, &orders, &recent, false, Role::Admin);
        assert!(data.status_note.is_some());
        let series = data.primary_series.unwrap();
        assert_eq!(series.badge, Some(("Offline fallback".into(), false)));
        assert_eq!(series.peak_label, Some("peak $1.0k in 2026-12".into()));
        assert!(series
            .subtitle
            .contains("1 active order(s) without valid dates"));

        // Customer distribution includes an "Other" remainder so percentages sum to 100%.
        let cust_segments = &data.distributions[0].segments;
        assert_eq!(cust_segments.len(), 2);
        assert_eq!(cust_segments[1].count, 40);
        let pct_sum: f64 = cust_segments.iter().map(|s| s.percentage).sum();
        assert!((pct_sum - 100.0).abs() < 0.001);

        // Order statuses use the human-readable labels from Order's select metadata.
        let order_segments = &data.distributions[1].segments;
        assert_eq!(order_segments[0].label, "Delivered");
        assert_eq!(order_segments[1].label, "Processing");
        assert_eq!(data.recent_items[0].tone, ActivityTone::Warning);
    }

    #[test]
    fn revenue_series_requires_measured_nonempty_bucket_and_ignores_gap_for_peak() {
        let empty = AggregateResult::default();
        // Jan & Mar have unparseable amounts, an undated row gives sum_count = 1,
        // and Feb is a zero-filled gap. Must NOT fabricate "peak $0 in 2026-02".
        let orders = AggregateResult {
            total: 3,
            sum: Some(100.0),
            sum_count: 1,
            unparsed_dates: 1,
            series: vec![
                AggregateBucket {
                    key: "2026-01".into(),
                    count: 1,
                    sum: None,
                },
                AggregateBucket {
                    key: "2026-02".into(),
                    count: 0,
                    sum: Some(0.0),
                },
                AggregateBucket {
                    key: "2026-03".into(),
                    count: 1,
                    sum: None,
                },
            ],
            ..Default::default()
        };
        let data = build_dashboard_data(&empty, &empty, &orders, &[], true, Role::Admin);
        assert!(data.kpis[0].sparkline.is_empty());
        let series = data.primary_series.unwrap();
        assert!(series.points.is_empty());
        assert_eq!(series.peak_label, None);
        assert_eq!(
            series.empty_label,
            "No dated orders have parseable amounts."
        );

        // Once a measured nonempty bucket exists, keep zero-filled gaps in the
        // series while computing peak strictly across nonempty buckets.
        let refunds = AggregateResult {
            total: 2,
            sum: Some(-700.0),
            sum_count: 2,
            series: vec![
                AggregateBucket {
                    key: "2026-01".into(),
                    count: 1,
                    sum: Some(-500.0),
                },
                AggregateBucket {
                    key: "2026-02".into(),
                    count: 0,
                    sum: Some(0.0),
                },
                AggregateBucket {
                    key: "2026-03".into(),
                    count: 1,
                    sum: Some(-200.0),
                },
            ],
            ..Default::default()
        };
        let refund_data = build_dashboard_data(&empty, &empty, &refunds, &[], true, Role::Admin);
        assert_eq!(refund_data.kpis[0].sparkline, vec![-500.0, 0.0, -200.0]);
        let refund_series = refund_data.primary_series.unwrap();
        assert_eq!(refund_series.points.len(), 3);
        assert_eq!(
            refund_series.peak_label,
            Some("peak -$200 in 2026-03".into())
        );
    }
}
