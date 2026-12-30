//! Gutter rows placed from the editor's laid-out line boxes.

/// One visible editor row, in the same pixel space as the gutter.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RowSlot {
    /// Zero-based buffer line.
    pub line: usize,
    /// Top of the row, relative to the gutter.
    pub top: f32,
    /// Full laid-out height, including soft wraps.
    pub height: f32,
    /// Height of the first visual line, where the mark is drawn.
    pub mark_height: f32,
}

/// Convert an editor row box into gutter-local coordinates.
///
/// `row_top` and `gutter_top` are window coordinates from the last paint.
pub fn slot_from_row(
    line: usize,
    row_top: f32,
    row_height: f32,
    gutter_top: f32,
    line_height: f32,
) -> RowSlot {
    let mark_height = if line_height > 0.0 {
        line_height.min(row_height.max(0.0))
    } else {
        row_height.max(0.0)
    };
    RowSlot {
        line,
        top: row_top - gutter_top,
        height: row_height.max(0.0),
        mark_height,
    }
}

/// Buffer line under `y`, using the same boxes the marks were drawn from.
pub fn line_at(slots: &[RowSlot], y: f32) -> Option<usize> {
    slots
        .iter()
        .find(|slot| y >= slot.top && y < slot.top + slot.height)
        .map(|slot| slot.line)
}

/// The old fixed-row placement. Kept for the regression test only.
#[cfg(test)]
pub fn fixed_row_line(y: f32, line_height: f32, scroll: f32) -> Option<usize> {
    if line_height <= 0.0 {
        return None;
    }
    let line = ((y + scroll) / line_height).floor();
    (line >= 0.0).then_some(line as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn laid_out(padding: f32, line_height: f32, scroll: f32, lines: usize) -> Vec<RowSlot> {
        (0..lines)
            .map(|line| {
                slot_from_row(
                    line,
                    padding + line as f32 * line_height - scroll,
                    line_height,
                    0.0,
                    line_height,
                )
            })
            .collect()
    }

    #[test]
    fn marks_follow_padding_line_height_and_scroll() {
        // A Windows-style layout: 8px inset and a 24px row. The old gutter used
        // a 20px row and no inset, so the run mark for line 9 landed on line 8.
        let slots = laid_out(8.0, 24.0, 0.0, 12);
        let main = slots[8];
        assert_eq!(main.line, 8);
        assert_eq!(main.top, 8.0 + 8.0 * 24.0);
        let click = main.top + main.mark_height / 2.0;
        assert_eq!(line_at(&slots, click), Some(8));

        let old = fixed_row_line(click, 20.0, 0.0);
        assert_ne!(old, Some(8), "fixed 20px rows miss the laid-out line");

        let scrolled = laid_out(8.0, 24.0, 48.0, 12);
        let line_nine = scrolled[8];
        assert_eq!(
            line_at(&scrolled, line_nine.top + 4.0),
            Some(8),
            "scroll must move hit testing with the row"
        );
    }

    #[test]
    fn a_larger_display_scale_keeps_the_same_line() {
        let slots = laid_out(12.0, 36.0, 0.0, 10);
        let row = slots[8];
        assert_eq!(line_at(&slots, row.top + 18.0), Some(8));
        assert_eq!(line_at(&slots, row.top - 1.0), Some(7));
    }

    #[test]
    fn a_wrapped_row_still_hits_its_buffer_line() {
        let slot = slot_from_row(3, 40.0, 48.0, 10.0, 24.0);
        assert_eq!(slot.top, 30.0);
        assert_eq!(slot.mark_height, 24.0);
        assert_eq!(line_at(&[slot], 30.0 + 40.0), Some(3));
    }
}
