//! Pure windowing math: which rows are mounted, and how tall are the spacers.

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VirtualMetrics {
    pub start_index: usize,
    pub end_index: usize,
    pub top_spacer_px: f64,
    pub bottom_spacer_px: f64,
    pub visible_count: usize,
}

impl Default for VirtualMetrics {
    fn default() -> Self {
        Self {
            start_index: 0,
            end_index: 0,
            top_spacer_px: 0.0,
            bottom_spacer_px: 0.0,
            visible_count: 0,
        }
    }
}

/// Computes the mounted row window for a scroll offset.
///
/// Only `visible_rows + 2 * overscan` `<tr>` elements ever exist in the DOM.
pub fn calculate_virtual_window(
    total_items: usize,
    scroll_top: f64,
    viewport_height: f64,
    row_height: f64,
    overscan: usize,
) -> VirtualMetrics {
    if total_items == 0 || row_height <= 0.0 {
        return VirtualMetrics::default();
    }

    let raw_start = (scroll_top.max(0.0) / row_height).floor() as usize;
    let visible_rows = (viewport_height / row_height).ceil().max(1.0) as usize;

    let start_index = raw_start.saturating_sub(overscan).min(total_items);
    let end_index = (raw_start + visible_rows + overscan).min(total_items);

    VirtualMetrics {
        start_index,
        end_index,
        top_spacer_px: start_index as f64 * row_height,
        bottom_spacer_px: total_items.saturating_sub(end_index) as f64 * row_height,
        visible_count: end_index.saturating_sub(start_index),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_dataset_has_no_window() {
        let metrics = calculate_virtual_window(0, 0.0, 560.0, 48.0, 6);
        assert_eq!(metrics, VirtualMetrics::default());
    }

    #[test]
    fn first_viewport_is_bounded_by_overscan() {
        let metrics = calculate_virtual_window(100_000, 0.0, 560.0, 48.0, 6);
        assert_eq!(metrics.start_index, 0);
        assert_eq!(metrics.top_spacer_px, 0.0);
        // ceil(560/48) = 12 visible rows + 6 overscan
        assert_eq!(metrics.end_index, 18);
        assert_eq!(metrics.visible_count, 18);
        assert_eq!(metrics.bottom_spacer_px, (100_000 - 18) as f64 * 48.0);
    }

    #[test]
    fn middle_scroll_offsets_spacers_correctly() {
        let metrics = calculate_virtual_window(100_000, 48.0 * 1_000.0, 560.0, 48.0, 6);
        assert_eq!(metrics.start_index, 994);
        assert_eq!(metrics.end_index, 1_018);
        assert_eq!(metrics.top_spacer_px, 994.0 * 48.0);
        assert_eq!(
            metrics.bottom_spacer_px,
            (100_000usize.saturating_sub(1_018)) as f64 * 48.0
        );
    }

    #[test]
    fn scrolling_past_the_end_clamps() {
        let metrics = calculate_virtual_window(100, 48.0 * 10_000.0, 560.0, 48.0, 6);
        assert_eq!(metrics.start_index, 100);
        assert_eq!(metrics.end_index, 100);
        assert_eq!(metrics.visible_count, 0);
        assert_eq!(metrics.bottom_spacer_px, 0.0);
    }

    #[test]
    fn small_datasets_render_everything() {
        let metrics = calculate_virtual_window(5, 0.0, 560.0, 48.0, 6);
        assert_eq!(metrics.start_index, 0);
        assert_eq!(metrics.end_index, 5);
        assert_eq!(metrics.visible_count, 5);
    }
}
