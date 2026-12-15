//! Vector math for area charts and sparklines.
//!
//! `compute_svg_paths` projects `&[f64]` into SVG path commands in a handful of
//! microseconds, with no charting library involved.

use leptos::prelude::*;

#[derive(Default, Copy, Clone, PartialEq, Eq)]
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

/// Returns `(line_path, area_path)` in SVG coordinates.
pub fn compute_svg_paths(data: &[f64], width: f64, height: f64, padding: f64) -> (String, String) {
    if data.is_empty() || width <= 0.0 || height <= 0.0 {
        return (String::new(), String::new());
    }

    let min = data.iter().copied().fold(f64::INFINITY, f64::min);
    let max = data.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let range = if (max - min).abs() < f64::EPSILON {
        1.0
    } else {
        max - min
    };

    let usable_height = (height - padding * 2.0).max(0.0);
    let step_x = if data.len() > 1 {
        width / (data.len() - 1) as f64
    } else {
        width
    };

    let mut line = String::with_capacity(data.len() * 24);
    let mut last_x = 0.0;

    for (index, value) in data.iter().enumerate() {
        let x = index as f64 * step_x;
        let normalized = (value - min) / range;
        let y = height - padding - normalized * usable_height;

        if index == 0 {
            line.push_str(&format!("M {x:.2} {y:.2} "));
        } else {
            line.push_str(&format!("L {x:.2} {y:.2} "));
        }
        last_x = x;
    }

    let area = format!(
        "{} L {:.2} {:.2} L 0.00 {:.2} Z",
        line.trim(),
        last_x,
        height,
        height
    );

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
) -> impl IntoView {
    let (line_path, area_path) = compute_svg_paths(&data, width, height, 12.0);
    let (stop_top, stop_bottom) = color.fill_stops();
    let stroke = color.stroke_hex();
    let fill = format!("url(#{gradient_id})");

    view! {
        <div class=format!("w-full overflow-hidden {class}")>
            <svg
                viewBox=format!("0 0 {width} {height}")
                class="h-auto w-full overflow-visible select-none"
                preserveAspectRatio="none"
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
            </svg>
        </div>
    }
}

#[component]
pub fn Sparkline(
    #[prop(into)] data: Vec<f64>,
    #[prop(default = 120.0)] width: f64,
    #[prop(default = 36.0)] height: f64,
    #[prop(default = ChartColor::Emerald)] color: ChartColor,
) -> impl IntoView {
    let (line_path, _) = compute_svg_paths(&data, width, height, 4.0);
    let stroke = color.stroke_hex();

    view! {
        <svg
            viewBox=format!("0 0 {width} {height}")
            class="h-7 w-24 overflow-visible select-none"
            preserveAspectRatio="none"
        >
            <path
                d=line_path
                fill="none"
                stroke=stroke
                stroke-width="1.8"
                stroke-linecap="round"
                stroke-linejoin="round"
            />
        </svg>
    }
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
    fn gradient_ids_are_stable_and_unique() {
        assert_eq!(gradient_id("rev", 0), "rev-0");
        assert_ne!(gradient_id("rev", 0), gradient_id("rev", 1));
    }
}
