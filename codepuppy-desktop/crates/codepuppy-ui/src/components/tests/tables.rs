//! Rows of facts: their columns, their order, and how a screen reader finds them.

use super::*;

const BILLS: &str = "test/bills";

fn bills() -> DataTable {
    let columns = [
        DataColumn::new(text("说明")).sortable(),
        DataColumn::new(text("金额")).end().sortable(),
        DataColumn::new(String::new()).end(),
    ];
    let undo = |key: &'static str| DataCell::nodes(nodes![Button::ghost(key, text("撤销")).xs().press("sample.go")]);
    DataTable::new(BILLS, text("账单"), columns)
        .row([DataCell::new(text("第 10 次充值")), DataCell::new(text("¥ 20.00")).sort_by(2000), undo("test/undo-a")])
        .row([DataCell::new(text("第 2 次充值")), DataCell::new(text("¥ 100.00")).sort_by(10_000), undo("test/undo-b")])
        .row([DataCell::new(text("赠送")), DataCell::default(), DataCell::default()])
        .row([DataCell::new(text("一次很长很长很长的对话")), DataCell::new(text("-¥ 0.42")).sort_by(-42)])
}

fn cell(row: usize, column: usize) -> String {
    format!("{BILLS}#{row}:cell{column}")
}

/// The rows of the table from top to bottom.
fn rows(rt: &Runtime<Window>) -> Vec<usize> {
    let mut rows: Vec<usize> = (0..4).collect();
    rows.sort_by(|one, other| {
        let [one, other] = [one, other].map(|row| element(rt, &format!("{BILLS}#{row}")).rect[1]);
        one.total_cmp(&other)
    });
    rows
}

#[test]
fn a_column_is_as_wide_in_every_row_as_its_widest_cell_needs() {
    let rt = window(nodes![bills()]);
    let left = |key: String| element(&rt, &key).rect[0];
    let right = |key: String| {
        let [x, _, width, _] = element(&rt, &key).rect;
        x + width
    };
    // The words of a head and of a cell are 12 points from the sides of their column.
    let named = left(format!("{BILLS}:head0")) - 12.0;
    let ended = right(format!("{BILLS}:head1")) + 12.0;

    for row in 0..4 {
        assert!((left(cell(row, 0)) - named).abs() < 0.6, "row {row} starts at {}, not {named}", left(cell(row, 0)));
        assert!((right(cell(row, 1)) - ended).abs() < 0.6, "row {row} ends at {}, not {ended}", right(cell(row, 1)));
    }
    // The room that is left is shared out: the table is as wide as the page.
    let [x, _, width, _] = element(&rt, &format!("{BILLS}#0")).rect;
    assert!((x + width - (WINDOW.0 - 24.0)).abs() < 1.5, "{x} + {width}");
    let long = element(&rt, &format!("{BILLS}#3:words0")).rect;
    assert!(long[0] + long[2] <= left(cell(0, 1)), "the longest words have their room: {long:?}");
}

/// Where the page says how wide the columns are, nothing that stands in them changes that.
#[test]
fn a_column_with_a_width_keeps_it_and_the_others_have_what_is_left() {
    for result in ["已完成".to_owned(), "一次运行说了很多".repeat(40)] {
        let columns = [
            DataColumn::new(text("时间")).wide(112),
            DataColumn::new(text("结果")),
            DataColumn::new(String::new()).end().wide(124),
        ];
        let more = Button::ghost("test/more", text("查看结果")).xs().press("sample.go");
        let table = DataTable::new(BILLS, text("运行记录"), columns);
        let rt = window(nodes![table.row([
            DataCell::new(text("今天 09:00")),
            DataCell::new(result),
            DataCell::nodes(nodes![more]),
        ])]);
        let [started, said, act] = [0, 1, 2].map(|column| element(&rt, &cell(0, column)).rect);
        assert_eq!([started[2], act[2]], [112.0, 124.0]);
        let [x, _, whole, _] = element(&rt, &format!("{BILLS}#0")).rect;
        assert!((said[2] - (whole - 236.0)).abs() < 0.5, "{said:?} of {whole}");
        assert!(x + whole <= WINDOW.0 - 24.0 + 0.5, "the table is as wide as the page: {x} + {whole}");
        let words = element(&rt, &format!("{BILLS}#0:words1")).rect;
        assert!(words[0] + words[2] <= act[0] - 11.5, "long words end where their column does: {words:?}");
        let button = element(&rt, "test/more").rect;
        assert!((button[0] + button[2] - (act[0] + act[2] - 12.0)).abs() < 0.5, "{button:?} in {act:?}");
    }

    // One whose words need more has it.
    let columns = [DataColumn::new(text("时间")).wide(40), DataColumn::new(text("结果"))];
    let table = DataTable::new(BILLS, text("运行记录"), columns);
    let rt = window(nodes![table.row([text("12 月 22 日 09:00"), text("已完成")])]);
    let [words, started] = ["words", "cell"].map(|part| element(&rt, &format!("{BILLS}#0:{part}0")).rect);
    assert!(started[2] > 100.0 && words[0] + words[2] <= started[0] + started[2] - 11.5, "{words:?} in {started:?}");
}

#[test]
fn a_press_on_a_head_sorts_up_then_down_then_as_the_page_gave_them() {
    let mut rt = window(nodes![bills()]);
    assert_eq!(rows(&rt), [0, 1, 2, 3]);
    let amount = format!("{BILLS}:head1");
    press_at(&mut rt, &amount);
    assert_eq!(rows(&rt), [3, 0, 1, 2], "by the number and not by its words; one without a number is last");
    press_at(&mut rt, &amount);
    assert_eq!(rows(&rt), [1, 0, 3, 2], "last the other way round too");
    press_at(&mut rt, &amount);
    assert_eq!(rows(&rt), [0, 1, 2, 3]);
    // Words are sorted as a person does it, and from the keyboard too.
    let name = format!("{BILLS}:head0");
    focus(&mut rt, &name);

    press_key(&mut rt, Key::Enter);
    let sorted = rows(&rt);
    let at = |row: usize| sorted.iter().position(|shown| *shown == row);
    assert!(at(1) < at(0), "第 2 次 stands before 第 10 次: {sorted:?}");
    assert!(sent(&mut rt).is_empty(), "the page need not know");
}

#[test]
fn a_table_is_read_as_one() {
    let mut rt = window(nodes![bills()]);
    let node = |rt: &Runtime<Window>, role: A11yRole| {
        let nodes = rt.accessibility_tree().nodes;
        nodes.into_iter().map(|(_, node)| node).filter(|node| node.role() == role).collect::<Vec<_>>()
    };
    let tables = node(&rt, A11yRole::Table);
    assert_eq!(tables.iter().map(A11yNode::label).collect::<Vec<_>>(), [Some("账单")]);
    assert_eq!(node(&rt, A11yRole::Row).len(), 5);
    assert_eq!(node(&rt, A11yRole::Cell).len(), 12);
    press_at(&mut rt, &format!("{BILLS}:head1"));
    let heads = node(&rt, A11yRole::ColumnHeader);
    let heads: Vec<_> = heads.iter().map(|head| (head.label().unwrap_or_default(), head.sort_direction())).collect();
    assert_eq!(heads.len(), 3);
    assert_eq!((heads[0].1, heads[1].0, heads[1].1.is_some()), (None, "金额", true));
}

#[test]
fn a_table_wider_than_its_page_scrolls_and_keeps_its_words() {
    let columns = (0..12).map(|_| DataColumn::new(text("一列有好几个字")));
    let table = DataTable::new(BILLS, text("账单"), columns).row((0..12).map(|_| text("每一格也都有好几个字")));
    let rt = window(nodes![table.footer(text("1 行"))]);
    let viewport = element(&rt, &format!("{BILLS}:rows")).rect;
    assert!(viewport[0] + viewport[2] <= WINDOW.0 - 24.0 + 0.5, "{viewport:?}");
    let last = element(&rt, &cell(0, 11)).rect;
    assert!(last[0] > WINDOW.0, "it is reached by scrolling: {last:?}");
    let words = element(&rt, &format!("{BILLS}#0:words11")).rect;
    assert!(words[2] > 120.0, "nothing is cut off: {words:?}");
}
