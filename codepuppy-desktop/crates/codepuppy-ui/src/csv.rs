//! A table as a CSV file (RFC 4180) a spreadsheet opens with a double click.

/// One field of a row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CsvField {
    /// Words. Those a spreadsheet would take for a formula it is kept from calculating.
    Words(String),
    /// A number, written as it is.
    Number(String),
}

impl CsvField {
    fn written(&self) -> String {
        let words = match self {
            Self::Number(number) => return number.clone(),
            Self::Words(words) => words,
        };
        let is_formula = words.starts_with(['=', '+', '-', '@', '\t', '\r']);
        let words = if is_formula { format!("'{words}") } else { words.clone() };
        if words.contains([',', '"', '\r', '\n']) { format!("\"{}\"", words.replace('"', "\"\"")) } else { words }
    }
}

/// The content of the file: `heads`, then a line for each of `rows`. The mark at its start says that it is
/// UTF-8, or a spreadsheet reads Chinese as noise.
pub fn csv_file(heads: impl IntoIterator<Item = String>, rows: impl IntoIterator<Item = Vec<CsvField>>) -> String {
    let heads = heads.into_iter().map(CsvField::Words).collect();
    let line = |fields: Vec<CsvField>| fields.iter().map(CsvField::written).collect::<Vec<_>>().join(",");
    let lines: Vec<String> = std::iter::once(heads).chain(rows).map(line).collect();
    format!("\u{feff}{}", lines.join("\r\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The cases of the released client (`design-system.test.ts`, 「CSV」).
    #[test]
    fn a_field_is_quoted_where_it_has_to_be_and_no_formula_is_calculated() {
        let words = |words: &str| CsvField::Words(words.to_owned());
        let rows = [
            vec![words("a,b"), CsvField::Number(String::from("-1.5"))],
            vec![words("说\"好\""), words("=1+1")],
            vec![words("第一行\n第二行"), words("-3")],
        ];
        let file = csv_file(["名字", "数"].map(str::to_owned), rows);
        assert_eq!(file, "\u{feff}名字,数\r\n\"a,b\",-1.5\r\n\"说\"\"好\"\"\",'=1+1\r\n\"第一行\n第二行\",'-3");
    }
}
