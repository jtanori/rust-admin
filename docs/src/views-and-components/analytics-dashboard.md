# Analytics dashboard

`admin-dashboard` renders charts with SVG paths computed in Rust — no Chart.js, no
D3, no canvas. All charts and overview widgets are strictly **data-driven**: they
never invent placeholder arrays, deltas, or transactions, and empty or unavailable
series render explicit empty states.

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

1. `min`/`max` fold over finite values in the slice; a flat series uses a range of
   `1.0` to avoid division by zero, and non-finite values (`NaN`, `inf`) are
   skipped so they break the path instead of emitting invalid SVG coordinates.
2. Each finite point becomes `x = i * width / (n - 1)` and
   `y = height - padding - normalized * usable_height`.
3. Each contiguous area segment closes to the bottom baseline.

The SVG y-axis grows downwards, so larger values produce smaller `y` — the unit
test `monotonic_series_descends_in_svg_space` pins that behaviour.

## Area chart

```rust
<AreaChart
    data=revenue_trend
    height=210.0
    color=ChartColor::Emerald
    gradient_id="rev-gradient"
    empty_label="No orders with valid placement dates."
/>
```

* `viewBox` + `preserveAspectRatio="none"` makes it responsive without JS resize
  observers.
* The fill is an SVG `linearGradient` from 30% opacity to 0%.
* `stroke-linecap="round"` keeps the line crisp at any width.
* When `data` is empty (or contains only non-finite values), `AreaChart` renders
  a dashed placeholder showing `empty_label` (default `"No data available"`).

## Sparklines

```rust
<Sparkline data=order_counts color=ChartColor::Sky empty_label="No trend" />
```

A 120×36 path with no fill, embedded in KPI cards. Padding is 4 px so the stroke
is never clipped. Empty series render `empty_label` instead of a blank box.

## KPI cards

```rust
<KpiCard
    title="Orders"
    value="50,000"
    subtitle="Trailing 12 monthly buckets"
    sparkline_data=order_counts
    color=ChartColor::Violet
/>
```

`delta_percentage` is optional — omit it whenever no verified period-over-period
comparison exists. When provided (non-empty), the badge switches between emerald
`↗` and rose `↘` based on `is_positive`.

## Distribution bars

```rust
let segments = DistributionSegment::proportional(&[
    ("Delivered",  16_666, "bg-sky-500"),
    ("Processing", 16_667, "bg-violet-500"),
    ("Cancelled",  16_667, "bg-rose-500"),
]);

<DistributionBar
    title="Order fulfillment pipeline"
    total_label="50,000 active orders"
    segments=segments
    empty_label="No active orders."
/>
```

`proportional` computes percentages from raw counts (handling zero totals safely).
When `segments` is empty or sums to zero, `DistributionBar` renders `empty_label`.

## The overview page

```rust
<DashboardOverview
    on_jump_resource=Callback::new(move |resource: String| set_active.set(resource))
    data=dashboard_signal
    on_retry=retry_callback
/>
```

`DashboardData::default()` produces an empty snapshot with no fabricated metrics,
series, distributions, or recent rows. `DashboardOverview` handles:

1. Loading skeleton (`loading: true`) and error banner with optional `on_retry`.
2. KPI cards (`kpis`) with optional verified deltas and sparklines.
3. Primary area chart (`primary_series`) with x-axis labels derived strictly from
   the supplied `DashboardSeriesPoint` labels.
4. Recent records column (`recent_items`) with an explicit empty state.
5. Grouped distribution bars (`distributions`).

## Server-side and provider aggregates

Every resource mounted by `AdminAxumRouter` exposes:

```text
GET /api/{resource}/_meta/aggregate?group_by=status&date_field=placed_on&bucket=month&sum_field=total_amount&limit=12
```

* Mounted under `/_meta/aggregate` (two segments) so records with string IDs
  such as `"aggregate"` remain addressable at `/api/{resource}/:id`.
* Excludes soft-deleted records (`TrashFilter::ActiveOnly`).
* Validates `group_by`, `date_field`, and `sum_field` against `T::columns()`,
  rejects `Masked`/`Hidden` fields via `EnterprisePolicy::field_permission`, and
  requires authentication in session mode.
* Emits the existing per-resource `x-admin-backend-generation` header (just like
  `list`, `get_many`, and `get_one`). The header alone does not prevent a direct
  HTTP client from combining responses across a backend swap: clients making
  multiple requests to the **same resource** should compare
  `x-admin-backend-generation` across those responses and discard or retry on
  mismatch (`RestDataProvider` advances `source_epoch()` when a previously
  observed resource's generation changes). Because each resource tracks its own
  generation token independently, comparing tokens from *different* resources
  will not match and cannot establish cross-resource consistency across a
  profile switch; router-wide atomic profile activation, a cross-resource
  profile generation header, router-scoped SSE invalidation, and
  generation-guarded writes are tracked separately in issue `#63`.
* Returns contiguous trailing `day`, `week` (Monday-anchored), or `month` buckets
  (default `30`, capped at `366`), top `50` groups sorted by count descending with
  `groups_truncated` for any remainder, and `unparsed_dates` for skipped rows.
* Exposed through `DataProvider::aggregate` (`RestDataProvider`,
  `ResilientDataProvider`, `LifecycleDataProvider`, `MemoryDataProvider`) and
  `StorageBackend::aggregate` (`InMemoryBackend`, `SqlBackend`,
  `SwitchableBackend`).

In `crm-demo`, `CrmDashboard` (`examples/crm-demo/src/dashboard.rs`) calls
`DataProvider::aggregate` for `customers`, `products`, and `orders` plus
`get_list::<Order>` for the five most recent active orders. Resources without a
date column (`customers`, `products`) explicitly display `"No trend"` rather than
an illustrative sparkline.

---

Next: [RBAC & ABAC policies →](../enterprise/rbac-and-abac-policies.md)
