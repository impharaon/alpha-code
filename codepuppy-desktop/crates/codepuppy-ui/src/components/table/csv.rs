//! A table as a file, as the released client writes it (`design-system/rich/table.ts`).

/// What stands in one place of a CSV file.
#[derive(Clone, Debug, PartialEq)]
pub enum CsvCell {
    Empty,
    Number(f64),
    Words(String),
}

impl From<f64> for CsvCell {
    fn from(number: f64) -> CsvCell {
        CsvCell::Number(number)
    }
}

impl From<i64> for CsvCell {
    fn from(number: i64) -> CsvCell {
        CsvCell::Number(number as f64)
    }
}

impl From<String> for CsvCell {
    fn from(words: String) -> CsvCell {
        CsvCell::Words(words)
    }
}

impl From<&str> for CsvCell {
    fn from(words: &str) -> CsvCell {
        CsvCell::Words(words.to_owned())
    }
}

/// The content of a CSV file with these lines, the heads first (RFC 4180). It begins with the mark by which a
/// spreadsheet knows that it is UTF-8. Words that a spreadsheet would take for a formula have a `'` before them.
pub fn csv_file<Line: IntoIterator<Item = CsvCell>>(lines: impl IntoIterator<Item = Line>) -> String {
    let line = |cells: Line| cells.into_iter().map(field).collect::<Vec<_>>().join(",");
    format!("\u{feff}{}", lines.into_iter().map(line).collect::<Vec<_>>().join("\r\n"))
}

fn field(cell: CsvCell) -> String {
    let words = match cell {
        CsvCell::Number(number) if number.is_finite() => return (number + 0.0).to_string(),
        CsvCell::Number(_) | CsvCell::Empty => return String::new(),
        CsvCell::Words(words) => words,
    };
    let is_formula = words.starts_with(['=', '+', '-', '@', '\t', '\r']);
    let words = if is_formula { format!("'{words}") } else { words };
    if words.contains([',', '"', '\r', '\n']) { format!("\"{}\"", words.replace('"', "\"\"")) } else { words }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_spreadsheet_reads_what_was_shown_and_runs_nothing() {
        let field = |cell: CsvCell| csv_file([[cell]]).trim_start_matches('\u{feff}').to_owned();
        for (words, written) in [
            ("够用", "够用"),
            ("含逗号, 和 \"引号\"", "\"含逗号, 和 \"\"引号\"\"\""),
            ("两行\n文字", "\"两行\n文字\""),
            ("=1+1", "'=1+1"),
            ("-5 度", "'-5 度"),
            ("@某人", "'@某人"),
            ("+86, 400", "\"'+86, 400\""),
            ("\t=1", "'\t=1"),
            ("5-3", "5-3"),
        ] {
            assert_eq!(field(words.into()), written);
        }
        // A number is a number, also below zero.
        let numbers = [-3.0, 12500.5678, 1000.0, -0.0, 0.1 + 0.2, f64::INFINITY];
        let written = ["-3", "12500.5678", "1000", "0", "0.30000000000000004", ""];
        assert_eq!(numbers.map(|number| field(number.into())), written);
        let lines = [vec!["一".into(), "二".into()], vec![CsvCell::Empty, 2.into()]];
        assert_eq!(csv_file(lines), "\u{feff}一,二\r\n,2");
    }
}
