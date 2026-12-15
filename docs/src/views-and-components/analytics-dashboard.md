# Analytics dashboard

`admin-dashboard` renders charts with SVG paths computed in Rust — no Chart.js, no
D3, no canvas.

## Path math

```rust
pub fn compute_svg_paths(
    data: &[f64],
    width: f64,
    height: f64,
    padding: f64,
) -> (String, String) // (line_path, area_path)
```

Steps:

1. `min`/`max` fold over the slice; a flat series uses a range of `1.0` to avoid
   division by zero.
2. Each point becomes `x = i * width / (n - 1)` and
   `y = height - padding - normalized * usable_height`.
3. The area path repeats the line and closes to the bottom corners.

The SVG y-axis grows downwards, so larger values produce smaller `y` — the unit
test `monotonic_series_descends_in_svg_space` pins that behaviour.

## Area chart

```rust
<AreaChart
    data=revenue_trend
    height=210.0
    color=ChartColor::Emerald
    gradient_id="rev-gradient"
/>
```

* `viewBox` + `preserveAspectRatio="none"` makes it responsive without JS resize
  observers.
* The fill is an SVG `linearGradient` from 30% opacity to 0%.
* `stroke-linecap="round"` keeps the line crisp at any width.

## Sparklines

```rust
<Sparkline data=customer_growth color=ChartColor::Sky />
```

A 120×36 path with no fill, embedded in KPI cards. Padding is 4 px so the stroke
is never clipped.

## KPI cards

```rust
<KpiCard
    title="Annual run rate"
    value="$1,284,500"
    delta_percentage="+14.2%"
    is_positive=true
    subtitle="vs. $1.12M previous 30d"
    sparkline_data=revenue_trend
    color=ChartColor::Emerald
/>
```

The delta badge switches between emerald `↗` and rose `↘` based on
`is_positive`.

## Distribution bars

```rust
let segments = DistributionSegment::proportional(&[
    ("Delivered & settled", 41_200, "bg-sky-500"),
    ("Processing",           6_800, "bg-violet-500"),
    ("Refunded",             2_000, "bg-rose-500"),
]);

<DistributionBar
    title="Order fulfilment pipeline"
    total_label="50,000 transactions"
    segments=segments
/>
```

`proportional` computes percentages from raw counts (and handles a zero total).
The bar is a flex row of coloured `<div>`s with `width: N%`, plus a legend.

## The overview page

```rust
<DashboardOverview
    on_jump_resource=Callback::new(move |resource: String| set_active.set(resource))
    customer_count=100_000
    product_count=10_000
    order_count=50_000
/>
```

Sections:

1. Four KPI cards (ARR, customers, orders, exceptions) with sparklines.
2. A 14-day revenue area chart with a live badge.
3. A recent-transactions column with quick jumps to Orders.
4. Two distribution bars (customer status, fulfilment pipeline).

Every "Manage …" button is wired to the resource registry, so the dashboard is a
launchpad rather than a dead end.

## Wiring real aggregates

The demo passes counts as props. For live numbers, fetch them like any other data:

```rust
let stats = use_list::<Stats>("stats", 1);
let total = Signal::derive(move || stats.total.get());
```

Because aggregates are just another resource, they inherit SWR caching, optimistic
invalidation and the audit trail.

> **⚡ Performance note:** all chart geometry is computed once per render into owned
> `String`s. For animated data, wrap the dataset in a signal and let the chart
> re-render; a 14-point path is a few hundred microseconds.

---

Next: [RBAC & ABAC policies →](../enterprise/rbac-and-abac-policies.md)
