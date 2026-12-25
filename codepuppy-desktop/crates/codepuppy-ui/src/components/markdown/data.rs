//! A table a model wrote as data, in a fenced block: the form the released client gives it
//! (`shared/rich-block-manifest.ts`), and what is said when a block does not have it.

use std::collections::BTreeMap;

use super::json::{Fault, Json};
use crate::components::table::{DataCell, DataColumn, DataTable, SortBy, order_of};
use crate::components::{IconButton, Node};
use crate::csv::{CsvField, csv_file};
use crate::i18n::{I18nCatalog, Message, grouped_digits};
use crate::icons::IconName;
use crate::render::UiIntent;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Data {
    columns: Vec<Column>,
    rows: Vec<Vec<Cell>>,
}

#[derive(Clone, Debug, PartialEq)]
struct Column {
    label: String,
    is_end: bool,
    is_sortable: bool,
}

#[derive(Clone, Debug, PartialEq)]
enum Cell {
    Empty,
    Is(bool),
    Number(f64),
    Words(String),
}

/// Why a block is no table: a sentence, with the place and the name it speaks of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Reason {
    message: Message,
    index: usize,
    name: String,
}

impl Reason {
    fn new(message: Message) -> Reason {
        Reason::at(message, 0, "")
    }

    fn at(message: Message, index: usize, name: &str) -> Reason {
        Reason { message, index, name: name.to_owned() }
    }

    pub fn said(&self, catalog: &I18nCatalog) -> String {
        // The name last: it may have braces of its own.
        catalog.text(self.message).replace("{index}", &self.index.to_string()).replace("{name}", &self.name)
    }
}

impl From<Fault> for Reason {
    fn from(fault: Fault) -> Reason {
        Reason::at(Message::AnswerTableNotJson, fault.line, &fault.letter.to_string())
    }
}

impl Data {
    pub fn read(source: &str) -> Result<Data, Reason> {
        let value = Json::read(source)?;
        let Json::Map(entries) = &value else { return Err(Reason::new(Message::AnswerTableNotMap)) };
        if let Some(name) = entries.keys().find(|name| !matches!(name.as_str(), "columns" | "rows")) {
            return Err(Reason::at(Message::AnswerTableField, 0, name));
        }
        let Some(Json::List(heads)) = value.get("columns").filter(|heads| **heads != Json::List(Vec::new())) else {
            return Err(Reason::new(Message::AnswerTableColumns));
        };
        let mut columns = Vec::with_capacity(heads.len());
        // Which column a name stands for.
        let mut places = BTreeMap::new();
        for (index, head) in heads.iter().enumerate() {
            let (Some(Json::Words(name)), Some(Json::Words(label))) = (head.get("key"), head.get("label")) else {
                return Err(Reason::at(Message::AnswerTableColumnNeeds, index, ""));
            };
            if name.is_empty() {
                return Err(Reason::at(Message::AnswerTableColumnNeeds, index, ""));
            }
            if places.insert(name.as_str(), index).is_some() {
                return Err(Reason::at(Message::AnswerTableColumnTwice, index, name));
            }
            let is_end = match head.get("align") {
                None => false,
                Some(Json::Words(side)) if matches!(side.as_str(), "left" | "center" | "right") => side == "right",
                Some(_) => return Err(Reason::at(Message::AnswerTableAlign, index, "")),
            };
            let is_sortable = match head.get("sortable") {
                None => true,
                Some(Json::Bool(is_sortable)) => *is_sortable,
                Some(_) => return Err(Reason::at(Message::AnswerTableSortable, index, "")),
            };
            columns.push(Column { label: label.clone(), is_end, is_sortable });
        }
        let Some(Json::List(lines)) = value.get("rows") else { return Err(Reason::new(Message::AnswerTableRows)) };
        let mut rows = Vec::with_capacity(lines.len());
        for (index, line) in lines.iter().enumerate() {
            let Json::Map(entries) = line else { return Err(Reason::at(Message::AnswerTableRow, index, "")) };
            let mut row = vec![Cell::Empty; columns.len()];
            for (name, value) in entries {
                let Some(place) = places.get(name.as_str()) else {
                    return Err(Reason::at(Message::AnswerTableCell, index, name));
                };
                row[*place] = match value {
                    Json::Null => Cell::Empty,
                    Json::Bool(is) => Cell::Is(*is),
                    Json::Number(number) => Cell::Number(*number),
                    Json::Words(words) => Cell::Words(words.clone()),
                    Json::List(_) | Json::Map(_) => return Err(Reason::at(Message::AnswerTableValue, index, name)),
                };
            }
            rows.push(row);
        }
        Ok(Data { columns, rows })
    }

    /// The table, keyed `key`, with the buttons that open it by itself and that save it, for as far as something
    /// is sent for them.
    pub fn table(&self, key: &str, open: Option<UiIntent>, export: Option<UiIntent>) -> DataTable {
        let columns = self.columns.iter().map(|column| {
            let head = DataColumn::new(column.label.clone());
            let head = if column.is_end { head.end() } else { head };
            if column.is_sortable { head.sortable() } else { head }
        });
        let buttons = [
            (open, "open", IconName::Maximize, Message::AnswerOpenBlock),
            (export, "export", IconName::Download, Message::AnswerTableExport),
        ];
        let buttons = buttons.into_iter().filter_map(|(press, part, icon, name)| {
            Some(Node::from(IconButton::new(format!("{key}:{part}"), icon, name).sm().press(press?)))
        });
        let table = DataTable::new(key.to_owned(), Message::AnswerTable, columns).dense().selectable();
        let table = table.actions(buttons.collect());
        self.rows.iter().fold(table, |table, row| table.row(row.iter().map(Cell::drawn)))
    }

    /// The table as a file, its rows as they are when they are sorted by a column, from the last to the first
    /// or not.
    pub fn file(&self, sorted: Option<(usize, bool)>) -> String {
        let order = match sorted {
            Some((column, is_down)) if column < self.columns.len() => {
                let values: Vec<_> = self.rows.iter().map(|row| row[column].sort_by()).collect();
                order_of(&values, is_down)
            }
            _ => (0..self.rows.len()).collect(),
        };
        let rows = order.into_iter().map(|row| self.rows[row].iter().map(Cell::written).collect());
        csv_file(self.columns.iter().map(|column| column.label.clone()), rows)
    }
}

impl Cell {
    fn drawn(&self) -> DataCell {
        let cell = match self {
            Self::Empty => DataCell::default(),
            Self::Is(is) => DataCell::new(if *is { Message::CommonYes } else { Message::CommonNo }),
            Self::Number(number) => DataCell::new(shown(*number)),
            // A cell is one line: what parts words in it is one space.
            Self::Words(words) => {
                let words: Vec<_> = words.split([' ', '\t', '\r', '\n']).filter(|word| !word.is_empty()).collect();
                DataCell::new(words.join(" "))
            }
        };
        self.sort_by().into_iter().fold(cell, DataCell::sort_by)
    }

    fn sort_by(&self) -> Option<SortBy> {
        match self {
            Self::Empty => None,
            Self::Is(is) => Some(is.to_string().into()),
            Self::Number(number) => Some((*number).into()),
            Self::Words(words) => (!words.is_empty()).then(|| words.clone().into()),
        }
    }

    fn written(&self) -> CsvField {
        match self {
            Self::Empty => CsvField::Words(String::new()),
            Self::Is(is) => CsvField::Words(is.to_string()),
            Self::Number(number) => (*number).into(),
            Self::Words(words) => CsvField::Words(words.clone()),
        }
    }
}

/// A number as it is read: a comma between thousands, and three places after the point at most.
fn shown(number: f64) -> String {
    let sign = if number.is_sign_negative() { "-" } else { "" };
    if number.is_infinite() {
        return format!("{sign}∞");
    }
    let digits = number.abs().to_string();
    let (whole, places) = digits.split_once('.').unwrap_or((&digits, ""));
    let mut digits: Vec<u8> = whole.bytes().chain(places.bytes().chain(std::iter::repeat(b'0')).take(3)).collect();
    if places.as_bytes().get(3).is_some_and(|next| *next >= b'5') {
        // One more in the last place, and in those before it where that was a nine.
        let nines = digits.iter().rev().take_while(|digit| **digit == b'9').count();
        let end = digits.len();
        digits[end - nines..].fill(b'0');
        match (end - nines).checked_sub(1) {
            Some(last) => digits[last] += 1,
            None => digits.insert(0, b'1'),
        }
    }
    let digits = String::from_utf8_lossy(&digits);
    let (whole, places) = digits.split_at(digits.len() - 3);
    let places = places.trim_end_matches('0');
    format!("{sign}{}{}{places}", grouped_digits(whole), if places.is_empty() { "" } else { "." })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::Locale;

    /// A table with every kind of value.
    const PRICES: &str = r#"{"columns":[{"key":"name","label":"名称"},{"key":"price","label":"价格","align":"right"},{"key":"on","label":"开放","align":"center"},{"key":"note","label":"备注","sortable":false}],"rows":[
{"name":"旗舰档","price":12500.5678,"on":false,"note":"=1+1"},
{"name":"普通档","price":1000,"on":true,"note":"含逗号, 和 \"引号\""},
{"name":"第 10 档","price":-3,"on":null,"note":"两行\n文字"},
{"name":"第 2 档","price":null,"note":"-5 度"},
{"name":"安全档","price":1000000,"on":true,"note":"@某人"}]}"#;

    /// The files the released client saved for [`PRICES`]: as it was written, and sorted by the price from the
    /// highest to the lowest.
    #[test]
    fn the_file_is_the_one_the_released_client_saves() {
        let heads = "\u{feff}名称,价格,开放,备注\r\n";
        let first = "旗舰档,12500.5678,false,'=1+1\r\n";
        let second = "普通档,1000,true,\"含逗号, 和 \"\"引号\"\"\"\r\n第 10 档,-3,,\"两行\n文字\"\r\n第 2 档,,,'-5 度";
        let last = "安全档,1000000,true,'@某人";
        let data = Data::read(PRICES).unwrap();
        assert_eq!(data.file(None), format!("{heads}{first}{second}\r\n{last}"));
        assert_eq!(data.file(Some((1, true))), format!("{heads}{last}\r\n{first}{second}"));
        // By the name: as it is read.
        let sorted = data.file(Some((0, false)));
        let names: Vec<_> = sorted.split("\r\n").skip(1).filter_map(|line| line.split(',').next()).collect();
        assert_eq!(names, ["安全档", "第 2 档", "第 10 档", "普通档", "旗舰档"]);
        // A column that is not there sorts nothing.
        assert_eq!(data.file(Some((4, false))), data.file(None));
    }

    /// `toLocaleString("zh-CN")` of the released client, in its Chromium.
    #[test]
    fn a_number_is_shown_as_it_is_read() {
        for (number, words) in [
            (0.0, "0"),
            (-0.0, "-0"),
            (1000.0, "1,000"),
            (1_234_567.891, "1,234,567.891"),
            (1234.5678, "1,234.568"),
            (0.0005, "0.001"),
            (0.00049, "0"),
            (1.0005, "1.001"),
            (999.9995, "1,000"),
            (-1234.5, "-1,234.5"),
            (1e21, "1,000,000,000,000,000,000,000"),
            (1e-7, "0"),
            (0.1 + 0.2, "0.3"),
            (9_007_199_254_740_992.0, "9,007,199,254,740,992"),
            (1.005, "1.005"),
            (-0.0004, "-0"),
            (f64::NEG_INFINITY, "-∞"),
        ] {
            assert_eq!(shown(number), words, "{number}");
        }
    }

    /// The reasons of the released client, word for word.
    #[test]
    fn a_block_that_is_no_table_says_why() {
        let said = |source: &str| Data::read(source).unwrap_err().said(&I18nCatalog::new(Locale::ZhCn));
        let columns = |column: &str| said(&format!("{{\"columns\":[{column}],\"rows\":[]}}"));
        let rows = |rows: &str| said(&format!(r#"{{"columns":[{{"key":"a","label":"甲"}}],"rows":{rows}}}"#));
        assert_eq!(said("[]"), "表格定义必须是对象");
        assert_eq!(said(r#"{"title":1}"#), "未知字段「title」");
        assert_eq!(said(r#"{"rows":[]}"#), "columns 至少要有一列");
        assert_eq!(columns(""), "columns 至少要有一列");
        assert_eq!(columns(r#"{"key":"a","label":"甲"},{"key":"b"}"#), "columns[1] 需要 key 与 label");
        assert_eq!(columns(r#"{"key":"","label":"甲"}"#), "columns[0] 需要 key 与 label");
        assert_eq!(columns(r#"{"key":"a","label":"甲"},{"key":"a","label":"乙"}"#), "列 key「a」重复");
        let align = r#"{"key":"a","label":"甲","align":"top"}"#;
        assert_eq!(columns(align), "columns[0].align 必须是 left / center / right");
        assert_eq!(columns(r#"{"key":"a","label":"甲","sortable":1}"#), "columns[0].sortable 必须是布尔值");
        assert_eq!(rows("{}"), "rows 必须是列表");
        assert_eq!(rows(r#"[{"a":1},2]"#), "rows[1] 必须是对象");
        assert_eq!(rows(r#"[{"{index}":1}]"#), "rows[0] 里的「{index}」不是已声明的列");
        assert_eq!(rows(r#"[{"a":[]}]"#), "rows[0].a 只能是文字、数字、布尔或 null");
        assert_eq!(rows(r#"[{"a":1},]"#), "不是合法的 JSON:第 1 行第 54 个字读不下去");
    }
}
