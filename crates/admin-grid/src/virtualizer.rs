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
///
/// `detail` is `Some((row_index, height_px))` while that row is expanded with
/// an inline detail row underneath it. The extra height is added to the
/// content **once** — to the bottom spacer when the detail sits above the
/// window, and to the top spacer when it sits below — so the sum of
/// `top_spacer + mounted rows + detail + bottom_spacer` always equals the
/// real content height and scroll offsets stay honest while expanded.
pub fn calculate_virtual_window(
    total_items: usize,
    scroll_top: f64,
    viewport_height: f64,
    row_height: f64,
    overscan: usize,
    detail: Option<(usize, f64)>,
) -> VirtualMetrics {
    if total_items == 0 || row_height <= 0.0 {
        return VirtualMetrics::default();
    }

    // Ignore a detail row pointing outside the dataset or with no height.
    let detail = detail
        .filter(|(index, height)| *index < total_items && *height > 0.0)
        .map(|(index, height)| (index as u64, height));
    let detail_height = detail.map_or(0.0, |(_, height)| height);

    // Offset of row `index` from the top of the content, including the detail
    // row when it sits strictly above `index`.
    let offset_of = |index: usize| -> f64 {
        let base = index as f64 * row_height;
        match detail {
            Some((detail_index, height)) if detail_index < index as u64 => base + height,
            _ => base,
        }
    };

    // Which row's top edge is at or above `scroll_top`, honouring the strip
    // the detail row occupies (scrolling through it must not skip the row it
    // belongs to).
    let scroll_top = scroll_top.max(0.0);
    let raw_start = match detail {
        Some((detail_index, height)) => {
            let detail_bottom = offset_of(detail_index as usize) + row_height + height;
            if scroll_top < detail_bottom {
                (scroll_top / row_height).floor().min(detail_index as f64) as usize
            } else {
                ((scroll_top - height) / row_height).floor() as usize
            }
        }
        None => (scroll_top / row_height).floor() as usize,
    };

    let start_index = raw_start.saturating_sub(overscan).min(total_items);

    // Mount far enough that the *content* offset of the window end reaches
    // the viewport bottom. Counting rows from `raw_start` alone is not enough
    // while a detail row is open: the strip shifts every row below it down,
    // so the last visible rows would otherwise be left unmounted (blank
    // spacer at the bottom of the viewport).
    let viewport_bottom = scroll_top + viewport_height;
    let cover_end = match detail {
        Some((detail_index, height)) => {
            // offset(detail_index + 1): the first row below the detail strip.
            let below_detail = (detail_index as f64 + 1.0) * row_height + height;
            if viewport_bottom <= below_detail {
                // Bottom lands at or above the strip: a plain row count,
                // never past the row that owns the detail.
                ((viewport_bottom / row_height).ceil() as usize).min(detail_index as usize + 1)
            } else {
                // Past the strip: subtract its height before counting rows.
                ((viewport_bottom - height) / row_height).ceil() as usize
            }
        }
        None => (viewport_bottom / row_height).ceil() as usize,
    };
    let end_index = (cover_end + overscan).min(total_items).max(start_index);

    let total_height = total_items as f64 * row_height + detail_height;
    let bottom = (total_height - offset_of(end_index)).max(0.0);

    VirtualMetrics {
        start_index,
        end_index,
        top_spacer_px: offset_of(start_index),
        bottom_spacer_px: bottom,
        visible_count: end_index.saturating_sub(start_index),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_dataset_has_no_window() {
        let metrics = calculate_virtual_window(0, 0.0, 560.0, 48.0, 6, None);
        assert_eq!(metrics, VirtualMetrics::default());
    }

    #[test]
    fn first_viewport_is_bounded_by_overscan() {
        let metrics = calculate_virtual_window(100_000, 0.0, 560.0, 48.0, 6, None);
        assert_eq!(metrics.start_index, 0);
        assert_eq!(metrics.top_spacer_px, 0.0);
        // ceil(560/48) = 12 visible rows + 6 overscan
        assert_eq!(metrics.end_index, 18);
        assert_eq!(metrics.visible_count, 18);
        assert_eq!(metrics.bottom_spacer_px, (100_000 - 18) as f64 * 48.0);
    }

    #[test]
    fn middle_scroll_offsets_spacers_correctly() {
        let metrics = calculate_virtual_window(100_000, 48.0 * 1_000.0, 560.0, 48.0, 6, None);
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
        let metrics = calculate_virtual_window(100, 48.0 * 10_000.0, 560.0, 48.0, 6, None);
        assert_eq!(metrics.start_index, 100);
        assert_eq!(metrics.end_index, 100);
        assert_eq!(metrics.visible_count, 0);
        assert_eq!(metrics.bottom_spacer_px, 0.0);
    }

    #[test]
    fn small_datasets_render_everything() {
        let metrics = calculate_virtual_window(5, 0.0, 560.0, 48.0, 6, None);
        assert_eq!(metrics.start_index, 0);
        assert_eq!(metrics.end_index, 5);
        assert_eq!(metrics.visible_count, 5);
    }

    /// The invariant every detail-row test checks: spacer + mounted rows +
    /// mounted detail height must equal the real content height, or the
    /// scrollbar lies while a row is expanded.
    fn assert_height_invariant(
        total_items: usize,
        row_height: f64,
        detail: Option<(usize, f64)>,
        metrics: &VirtualMetrics,
    ) {
        let detail_height = detail.map_or(0.0, |(_, height)| height);
        let detail_mounted = detail
            .map(|(index, _)| index >= metrics.start_index && index < metrics.end_index)
            .unwrap_or(false);
        let mounted_detail = if detail_mounted { detail_height } else { 0.0 };
        let mounted = (metrics.end_index - metrics.start_index) as f64 * row_height;
        let content = total_items as f64 * row_height + detail_height;
        assert!(
            (metrics.top_spacer_px + mounted + mounted_detail + metrics.bottom_spacer_px - content)
                .abs()
                < 1e-6,
            "spacers must account for the detail row: top={} bottom={} content={content}",
            metrics.top_spacer_px,
            metrics.bottom_spacer_px,
        );
    }

    #[test]
    fn detail_row_above_the_window_is_counted_in_the_top_spacer() {
        // Rows 0..100, expanded row 10 with a 120px detail, scrolled far past it.
        let row_height = 48.0;
        let detail = Some((10usize, 120.0f64));
        let metrics =
            calculate_virtual_window(100, row_height * 50.0, 560.0, row_height, 6, detail);
        // Scrolling 2400px lands 47.5 rows in; with the 120px detail strip
        // above, the inverse puts row 47 at the top, overscan pulls the
        // window back to 41, and the top spacer counts every row plus the
        // detail that sits above it.
        assert_eq!(metrics.start_index, 41);
        assert_eq!(metrics.top_spacer_px, 41.0 * row_height + 120.0);
        assert_height_invariant(100, row_height, detail, &metrics);
    }

    #[test]
    fn detail_row_below_the_window_is_counted_in_the_bottom_spacer() {
        let row_height = 48.0;
        let detail = Some((80usize, 120.0f64));
        let metrics = calculate_virtual_window(100, 0.0, 560.0, row_height, 6, detail);
        // Nothing above: top spacer is exactly the rows. The detail lives in
        // the unmounted bottom region, so the bottom spacer carries both the
        // remaining rows and the 120px that will appear once row 80 mounts.
        assert_eq!(metrics.top_spacer_px, 0.0);
        assert_eq!(
            metrics.bottom_spacer_px,
            (100 - metrics.end_index) as f64 * row_height + 120.0
        );
        assert_height_invariant(100, row_height, detail, &metrics);
    }

    #[test]
    fn detail_row_inside_the_window_keeps_spacers_consistent() {
        let row_height = 48.0;
        let detail = Some((3usize, 120.0f64));
        let metrics = calculate_virtual_window(100, 0.0, 560.0, row_height, 6, detail);
        // Top unchanged (detail sits below the window start); the bottom
        // spacer is measured from the *content* offset of the window end,
        // which already includes the 120px the mounted detail will occupy.
        assert_eq!(metrics.top_spacer_px, 0.0);
        assert_eq!(
            metrics.bottom_spacer_px,
            (100 - metrics.end_index) as f64 * row_height
        );
        assert_height_invariant(100, row_height, detail, &metrics);
    }

    #[test]
    fn scrolling_through_the_detail_strip_does_not_skip_the_expanded_row() {
        let row_height = 48.0;
        let detail = Some((10usize, 120.0f64));
        // Row 10 occupies 480..528; its detail strip is 528..648.
        // Landing inside the strip must still mount row 10, not row 11.
        let metrics = calculate_virtual_window(100, 560.0, 560.0, row_height, 0, detail);
        assert_eq!(metrics.start_index, 10);

        // Just past the strip the window advances to row 11 and the top
        // spacer absorbs the detail height.
        let past = calculate_virtual_window(100, 648.0, 560.0, row_height, 0, detail);
        assert_eq!(past.start_index, 11);
        assert_eq!(past.top_spacer_px, 11.0 * row_height + 120.0);
        assert_height_invariant(100, row_height, detail, &past);
    }

    #[test]
    fn detail_at_top_still_mounts_rows_touching_the_viewport_bottom() {
        // Regression: with the detail row pinned to index 0, a plain
        // row-count end left rows whose content offset was still below the
        // viewport bottom unmounted — a blank spacer while row N was visible.
        let row_h = 64.0;
        let viewport = 540.0;
        let scroll = 183.0;
        let metrics = calculate_virtual_window(10, scroll, viewport, row_h, 0, Some((0, 120.0)));

        assert_eq!(
            metrics.end_index, 10,
            "row 9 starts at 696px, the viewport bottom is 723px"
        );
        let offset_of =
            |index: usize| -> f64 { index as f64 * row_h + if 0 < index { 120.0 } else { 0.0 } };
        assert!(
            offset_of(metrics.end_index) >= scroll + viewport,
            "window end must reach the viewport bottom"
        );
        assert_eq!(metrics.start_index, 0);
        assert_eq!(metrics.visible_count, 10);
    }

    #[test]
    fn out_of_range_or_zero_height_detail_is_ignored() {
        let metrics = calculate_virtual_window(
            10,
            0.0,
            560.0,
            48.0,
            6,
            Some((10usize, 120.0)), // index == len → outside the dataset
        );
        assert_eq!(
            metrics,
            calculate_virtual_window(10, 0.0, 560.0, 48.0, 6, None)
        );

        let metrics = calculate_virtual_window(
            10,
            0.0,
            560.0,
            48.0,
            6,
            Some((3usize, 0.0)), // zero height → nothing to account for
        );
        assert_eq!(
            metrics,
            calculate_virtual_window(10, 0.0, 560.0, 48.0, 6, None)
        );
    }
}
