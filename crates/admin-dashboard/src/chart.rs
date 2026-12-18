//! Vector math for area charts and sparklines.
//!
//! `compute_svg_paths` projects `&[f64]` into SVG path commands in a handful of
//! microseconds, with no charting library involved.

use leptos::prelude::*;

#[derive(Default, Copy, Clone, Debug, PartialEq, Eq)]
pub enum ChartColor {
    #[default]
    Emerald,
    Sky,
    Violet,
    Rose,
    Zinc,
    Amber,
}

impl ChartColor {
    pub fn stroke_hex(&self) -> &'static str {
        match self {
            ChartColor::Emerald => "#10b981",
            ChartColor::Sky => "#0ea5e9",
            ChartColor::Violet => "#8b5cf6",
            ChartColor::Rose => "#f43f5e",
            ChartColor::Zinc => "#71717a",
            ChartColor::Amber => "#f59e0b",
        }
    }

    pub fn fill_stops(&self) -> (&'static str, &'static str) {
        match self {
            ChartColor::Emerald => ("rgba(16,185,129,0.30)", "rgba(16,185,129,0.0)"),
            ChartColor::Sky => ("rgba(14,165,233,0.30)", "rgba(14,165,233,0.0)"),
            ChartColor::Violet => ("rgba(139,92,246,0.30)", "rgba(139,92,246,0.0)"),
            ChartColor::Rose => ("rgba(244,63,94,0.30)", "rgba(244,63,94,0.0)"),
            ChartColor::Zinc => ("rgba(113,113,122,0.30)", "rgba(113,113,122,0.0)"),
            ChartColor::Amber => ("rgba(245,158,11,0.30)", "rgba(245,158,11,0.0)"),
        }
    }
}

/// Returns `(line_path, area_path, isolated_points)` in SVG coordinates.
///
/// Non-finite values break the line and area sub-paths; single finite points
/// surrounded by gaps are returned in `isolated_points` so callers can render
/// visible markers.
fn project_series(
    data: &[f64],
    width: f64,
    height: f64,
    padding: f64,
) -> (String, String, Vec<(f64, f64)>) {
    if data.is_empty() || width <= 0.0 || height <= 0.0 || !width.is_finite() || !height.is_finite()
    {
        return (String::new(), String::new(), Vec::new());
    }

    let mut min = f64::INFINITY;
    let mut max = f64::NEG_INFINITY;
    let mut has_finite = false;
    for &value in data {
        if value.is_finite() {
            min = min.min(value);
            max = max.max(value);
            has_finite = true;
        }
    }
    if !has_finite {
        return (String::new(), String::new(), Vec::new());
    }

    let span = max - min;
    let range = if !span.is_finite() || span.abs() < f64::EPSILON {
        1.0
    } else {
        span
    };

    let safe_padding = if padding.is_finite() {
        padding.max(0.0)
    } else {
        0.0
    };
    let usable_height = (height - safe_padding * 2.0).max(0.0);
    let step_x = if data.len() > 1 {
        width / (data.len() - 1) as f64
    } else {
        width
    };

    let mut line = String::with_capacity(data.len() * 24);
    let mut area = String::with_capacity(data.len() * 24 + 48);
    let mut isolated = Vec::new();
    let mut segment_start_x: Option<f64> = None;
    let mut segment_last = (0.0, 0.0);
    let mut segment_len = 0usize;

    let close_segment = |area: &mut String,
                         isolated: &mut Vec<(f64, f64)>,
                         start_x: Option<f64>,
                         last: (f64, f64),
                         len: usize| {
        if let Some(sx) = start_x {
            if len == 1 {
                isolated.push(last);
            }
            area.push_str(&format!(
                "L {:.2} {height:.2} L {sx:.2} {height:.2} Z ",
                last.0
            ));
        }
    };

    for (index, &value) in data.iter().enumerate() {
        if !value.is_finite() {
            close_segment(
                &mut area,
                &mut isolated,
                segment_start_x.take(),
                segment_last,
                segment_len,
            );
            segment_len = 0;
            continue;
        }
        let x = index as f64 * step_x;
        let normalized = ((value - min) / range).clamp(0.0, 1.0);
        let y = height - safe_padding - normalized * usable_height;

        if segment_start_x.is_none() {
            let cmd = format!("M {x:.2} {y:.2} ");
            line.push_str(&cmd);
            area.push_str(&cmd);
            segment_start_x = Some(x);
        } else {
            let cmd = format!("L {x:.2} {y:.2} ");
            line.push_str(&cmd);
            area.push_str(&cmd);
        }
        segment_last = (x, y);
        segment_len += 1;
    }

    close_segment(
        &mut area,
        &mut isolated,
        segment_start_x,
        segment_last,
        segment_len,
    );
    let area = area.trim_end().to_string();

    (line, area, isolated)
}

/// Non-finite values (`NaN`, `inf`) are skipped and break the path instead of
/// emitting invalid SVG coordinates. Returns empty strings when no finite
/// points exist or when the viewport dimensions are non-positive.
pub fn compute_svg_paths(data: &[f64], width: f64, height: f64, padding: f64) -> (String, String) {
    let (line, area, _) = project_series(data, width, height, padding);
    (line, area)
}

/// Reusable SVG gradient id generator (avoids duplicate ids across charts).
pub fn gradient_id(prefix: &str, index: usize) -> String {
    format!("{prefix}-{index}")
}

#[component]
pub fn AreaChart(
    #[prop(into)] data: Vec<f64>,
    #[prop(default = 600.0)] width: f64,
    #[prop(default = 180.0)] height: f64,
    #[prop(default = ChartColor::Emerald)] color: ChartColor,
    #[prop(into)] gradient_id: String,
    #[prop(into, optional)] class: String,
    #[prop(into, optional)] empty_label: Option<String>,
    #[prop(into, optional)] aria_label: Option<String>,
) -> impl IntoView {
    let (line_path, area_path, isolated_points) = project_series(&data, width, height, 12.0);
    if line_path.is_empty() {
        let label = empty_label.unwrap_or_else(|| "No data available".to_string());
        let min_h = if height.is_finite() && height > 0.0 {
            height
        } else {
            180.0
        };
        return view! {
            <div
                class=format!(
                    "flex w-full items-center justify-center rounded-lg border border-dashed border-zinc-200 text-xs text-zinc-400 dark:border-zinc-800 {class}"
                )
                style=format!("min-height: {min_h:.0}px;")
                role="status"
            >
                {label}
            </div>
        }
        .into_any();
    }

    let (stop_top, stop_bottom) = color.fill_stops();
    let stroke = color.stroke_hex();
    let fill = format!("url(#{gradient_id})");

    view! {
        <div class=format!("w-full overflow-hidden {class}")>
            <svg
                viewBox=format!("0 0 {width} {height}")
                class="h-auto w-full overflow-visible select-none"
                preserveAspectRatio="none"
                role=aria_label.as_ref().map(|_| "img")
                aria-label=aria_label
            >
                <defs>
                    <linearGradient id=gradient_id x1="0" y1="0" x2="0" y2="1">
                        <stop offset="0%" stop-color=stop_top />
                        <stop offset="100%" stop-color=stop_bottom />
                    </linearGradient>
                </defs>

                <path d=area_path fill=fill />
                <path
                    d=line_path
                    fill="none"
                    stroke=stroke
                    stroke-width="2.2"
                    stroke-linecap="round"
                    stroke-linejoin="round"
                />
                {isolated_points
                    .into_iter()
                    .map(|(cx, cy)| {
                        view! {
                            <circle cx=format!("{cx:.2}") cy=format!("{cy:.2}") r="3.5" fill=stroke />
                        }
                    })
                    .collect_view()}
            </svg>
        </div>
    }
    .into_any()
}

#[component]
pub fn Sparkline(
    #[prop(into)] data: Vec<f64>,
    #[prop(default = 120.0)] width: f64,
    #[prop(default = 36.0)] height: f64,
    #[prop(default = ChartColor::Emerald)] color: ChartColor,
    #[prop(into, optional)] empty_label: Option<String>,
) -> impl IntoView {
    let (line_path, _, isolated_points) = project_series(&data, width, height, 4.0);
    if line_path.is_empty() {
        let label = empty_label.unwrap_or_else(|| "No data".to_string());
        let title = label.clone();
        return view! {
            <span
                class="inline-flex h-7 shrink-0 items-center justify-end font-mono text-[10px] text-zinc-400"
                title=title
            >
                {label}
            </span>
        }
        .into_any();
    }
    let stroke = color.stroke_hex();

    view! {
        <svg
            viewBox=format!("0 0 {width} {height}")
            class="h-7 w-24 shrink-0 overflow-visible select-none"
            preserveAspectRatio="none"
            aria-hidden="true"
        >
            <path
                d=line_path
                fill="none"
                stroke=stroke
                stroke-width="1.8"
                stroke-linecap="round"
                stroke-linejoin="round"
            />
            {isolated_points
                .into_iter()
                .map(|(cx, cy)| {
                    view! {
                        <circle cx=format!("{cx:.2}") cy=format!("{cy:.2}") r="2.0" fill=stroke />
                    }
                })
                .collect_view()}
        </svg>
    }
    .into_any()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_data_produces_empty_paths() {
        let (line, area) = compute_svg_paths(&[], 100.0, 50.0, 5.0);
        assert!(line.is_empty());
        assert!(area.is_empty());
    }

    #[test]
    fn isolated_finite_samples_emit_marker_coordinates_without_bridging_gaps() {
        let (line, _, isolated) = project_series(&[4.0, f64::NAN, 9.0], 100.0, 100.0, 10.0);
        assert_eq!(line.matches('M').count(), 2);
        assert_eq!(line.matches('L').count(), 0);
        assert_eq!(isolated.len(), 2);
        assert!((isolated[0].0 - 0.0).abs() < 0.01);
        assert!((isolated[0].1 - 90.0).abs() < 0.01);
        assert!((isolated[1].0 - 100.0).abs() < 0.01);
        assert!((isolated[1].1 - 10.0).abs() < 0.01);

        let (_, _, single_after_gap) = project_series(&[f64::NAN, 7.0], 100.0, 100.0, 10.0);
        assert_eq!(single_after_gap, vec![(100.0, 90.0)]);
    }

    #[test]
    fn single_point_is_centered_horizontally() {
        let (line, area) = compute_svg_paths(&[42.0], 100.0, 50.0, 5.0);
        assert!(line.starts_with("M 0.00"));
        assert!(area.ends_with('Z'));
    }

    #[test]
    fn monotonic_series_descends_in_svg_space() {
        // SVG y grows downwards, so larger values must produce smaller y.
        let (line, _) = compute_svg_paths(&[0.0, 10.0], 100.0, 100.0, 10.0);
        let mut parts = line.split_whitespace();
        assert_eq!(parts.next(), Some("M"));
        let _x1 = parts.next();
        let y1: f64 = parts.next().unwrap().parse().unwrap();
        assert_eq!(parts.next(), Some("L"));
        let _x2 = parts.next();
        let y2: f64 = parts.next().unwrap().parse().unwrap();
        assert!(y2 < y1);
    }

    #[test]
    fn flat_series_does_not_divide_by_zero() {
        let (line, _) = compute_svg_paths(&[5.0, 5.0, 5.0], 100.0, 40.0, 4.0);
        assert!(line.contains("M"));
        assert!(!line.contains("NaN"));
        assert!(!line.contains("inf"));
    }

    #[test]
    fn non_finite_values_are_skipped_without_poisoning_paths() {
        let (line, area) = compute_svg_paths(&[f64::NAN, f64::INFINITY], 100.0, 40.0, 4.0);
        assert!(line.is_empty());
        assert!(area.is_empty());

        let (line, area) = compute_svg_paths(&[1.0, 2.0, f64::NAN, 3.0, 4.0], 100.0, 40.0, 4.0);
        assert_eq!(line.matches('M').count(), 2);
        assert_eq!(area.matches('Z').count(), 2);
        assert!(!line.contains("NaN"));
        assert!(!area.contains("NaN"));
    }

    #[test]
    fn gradient_ids_are_stable_and_unique() {
        assert_eq!(gradient_id("rev", 0), "rev-0");
        assert_ne!(gradient_id("rev", 0), gradient_id("rev", 1));
    }
}
