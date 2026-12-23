//! How the structure of a document is set in the plain lines of its pages: a rule under a heading, and
//! the cells of a table under each other. A letter of Chinese, Japanese or Korean takes two places, as it
//! does in a font of fixed width.

/// Places a cell may take before it no longer widens its column.
const WIDEST_COLUMN: usize = 32;
/// Places the rule under a heading takes at most.
const LONGEST_RULE: usize = 40;

/// Places `text` takes in a font of fixed width.
fn width(text: &str) -> usize {
    let is_wide = |letter: char| {
        matches!(u32::from(letter),
            0x1100..=0x115f | 0x2e80..=0xa4cf | 0xac00..=0xd7a3 | 0xf900..=0xfaff | 0xfe30..=0xfe6f
            | 0xff00..=0xff60 | 0xffe0..=0xffe6 | 0x1f300..=0x1faff | 0x20000..=0x3fffd)
    };
    text.chars().filter(|letter| !letter.is_control()).map(|letter| if is_wide(letter) { 2 } else { 1 }).sum()
}

/// The line under `heading`.
pub(super) fn rule(heading: &str) -> String {
    "─".repeat(width(heading).min(LONGEST_RULE))
}

/// The cells of a row: tabs are between them, and those after the last that says something are none.
fn cells(row: &str) -> impl Iterator<Item = &str> {
    row.trim_end().split('\t').map(str::trim)
}

/// `rows`, a line each with tabs between the cells, as lines whose cells stand under each other. When
/// that takes more than `room` bytes the cells are only kept apart.
pub(super) fn table(rows: &str, room: usize) -> String {
    let mut widths: Vec<usize> = Vec::new();
    for row in rows.lines() {
        for (column, cell) in cells(row).enumerate() {
            let taken = width(cell).min(WIDEST_COLUMN);
            match widths.get_mut(column) {
                Some(widest) => *widest = taken.max(*widest),
                None => widths.push(taken),
            }
        }
    }
    set(rows, &widths, room).or_else(|| set(rows, &[], usize::MAX)).unwrap_or_default()
}

/// The rows with every cell but the last of its row as wide as `widths` says; `None` past `room` bytes.
fn set(rows: &str, widths: &[usize], room: usize) -> Option<String> {
    let mut lines = String::with_capacity(rows.len());
    for row in rows.lines() {
        // The places the cell before this one leaves empty.
        let mut left = 0;
        for (column, cell) in cells(row).enumerate() {
            if column > 0 {
                lines.extend(std::iter::repeat_n(' ', left));
                lines.push_str(" │ ");
            }
            lines.push_str(cell);
            left = widths.get(column).map_or(0, |widest| widest.saturating_sub(width(cell)));
        }
        lines.push('\n');
        if lines.len() > room {
            return None;
        }
    }
    Some(lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cells_of_a_column_stand_under_each_other_in_every_script() {
        let rows = "Item\tCost\t\n电脑 <1>\t1299.5\t\tTRUE\n\n\tonly\n";
        let laid_out = "Item     │ Cost\n电脑 <1> │ 1299.5 │  │ TRUE\n\n         │ only\n";
        assert_eq!(table(rows, 1000), laid_out);
        for line in laid_out.lines().filter(|line| !line.is_empty()) {
            let before = line.split('│').next().unwrap_or_default();
            assert_eq!(width(before), 9, "{line}");
        }
        assert_eq!((rule("季度 1"), rule(&"长".repeat(100)).chars().count()), ("─".repeat(6), LONGEST_RULE));
    }

    #[test]
    fn a_long_cell_or_a_large_table_does_not_grow_with_what_is_beside_it() {
        let long = "x".repeat(500);
        let laid_out = table(&format!("{long}\ta\nb\tc\n"), 10_000);
        assert_eq!(laid_out, format!("{long} │ a\nb{} │ c\n", " ".repeat(WIDEST_COLUMN - 1)));
        // Too large to be padded, it still says which cell is which.
        let rows = format!("{}\n{}", "wide enough\tb", "a\tb\n".repeat(1000));
        assert_eq!(table(&rows, 9_000), format!("wide enough │ b\n{}", "a │ b\n".repeat(1000)));
    }
}
