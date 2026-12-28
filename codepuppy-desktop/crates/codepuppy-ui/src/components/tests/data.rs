//! Tables in an answer: one written as data is drawn once it is there, saved as it is shown, and says what is
//! wrong with it. And what a selection over tables copies.

use rune::clipboard;

use super::*;

const ANSWER: &str = "test/answer";
const TABLES: &str = "test/tables";

/// The answer that was copied from in the released client, in its Chromium.
const WORDS: &str = r#"有空格子的表格。

| 项目 | 一月 | 二月 | 备注 |
| --- | ---: | ---: | --- |
| 收入 | 120 |  | 估算 |
| 支出 |  |  | 无 |
|  | 8 | 9 |  |

```datatable
{"columns":[{"key":"name","label":"名称"},{"key":"price","label":"价格","align":"right"},{"key":"on","label":"开放","align":"center"},{"key":"note","label":"备注","sortable":false}],"rows":[
{"name":"旗舰档","price":12500.5678,"on":false,"note":"=1+1"},
{"name":"普通档","price":1000,"on":true,"note":"含逗号, 和 \"引号\""},
{"name":"第 10 档","price":-3,"on":null,"note":"两行\n文字"},
{"name":"第 2 档","price":null,"note":"-5 度"},
{"name":"安全档","price":1000000,"on":true,"note":"@某人"},
{"name":"","price":5}]}
```

后面还有一段。
"#;

/// The key of the block `index`, and of the table in it.
fn block(index: usize) -> String {
    format!("{ANSWER}:block{index}")
}

fn answer(words: &str) -> Vec<Node> {
    nodes![Markdown::new(ANSWER, words).export(TABLES)]
}

/// The words in the table `key`, row by row as they stand under one another. The heads are not among them.
fn rows(rt: &Runtime<Window>, key: &str, columns: usize) -> Vec<Vec<String>> {
    let all = rt.elements();
    let mut rows = Vec::new();
    for row in 0.. {
        let Some(line) = all.iter().find(|info| info.key.as_deref() == Some(&format!("{key}#{row}"))) else { break };
        let cell = |at: usize| shown(rt, &format!("{key}#{row}:words{at}")).and_then(|info| info.text);
        rows.push((line.rect[1], (0..columns).map(|at| cell(at).unwrap_or_default()).collect::<Vec<_>>()));
    }
    rows.sort_by(|(one, _), (other, _)| one.total_cmp(other));
    rows.into_iter().map(|(_, cells)| cells).collect()
}

/// What stands on the clipboard after a selection from the top left of the block `from` to the end of `to`.
fn copied(rt: &mut Runtime<Window>, from: &str, to: [f32; 4]) -> (String, String) {
    let clipboard = clipboard::memory();
    rt.use_clipboard(&clipboard);
    let [x, y, ..] = element(rt, from).rect;
    rt.pointer_move(x + 1.0, y + 4.0);
    rt.pointer_down(x + 1.0, y + 4.0);
    rt.pointer_move(x + 40.0, y + 60.0);
    rt.pointer_move(to[0] + to[2] - 1.0, to[1] + to[3] - 4.0);
    rt.pointer_up(to[0] + to[2] - 1.0, to[1] + to[3] - 4.0);
    rt.key(KeyEvent { key: Key::Command('c'), mods: Mods::CMD });
    settle(rt);
    let content = clipboard.content().expect("something copied");
    (content.text().to_owned(), content.html().unwrap_or_default().to_owned())
}

#[test]
fn the_button_saves_the_table_with_its_rows_as_they_are_shown() {
    let mut rt = window(answer(WORDS));
    let key = block(2);
    let shown = rows(&rt, &key, 4);
    assert_eq!(shown[0], ["旗舰档", "12,500.568", "否", "=1+1"]);
    assert_eq!(shown[2], ["第 10 档", "-3", "", "两行 文字"]);
    let export = format!("{key}:export");
    assert_eq!(element(&rt, &export).label.as_deref(), Some("导出 CSV"));

    let catalog = I18nCatalog::new(Locale::ZhCn);
    let mut orders = Vec::new();
    for column in [None, Some(0), Some(0), Some(0), Some(1), Some(1)] {
        if let Some(column) = column {
            press_at(&mut rt, &format!("{key}:head{column}"));
        }
        press_at(&mut rt, &export);
        let [UiIntent::Choose { listbox: TABLES, index }] = sent(&mut rt)[..] else { panic!("one press") };
        let (name, file) = markdown_table(WORDS, index, &catalog).expect("a file");
        assert_eq!(name, "数据表.csv");
        assert_eq!(file.lines().next(), Some("\u{feff}名称,价格,开放,备注"));
        let names = |names: Vec<&str>| names.join(" ");
        let saved = file.split("\r\n").skip(1).map(|line| line.split(',').next().unwrap_or_default()).collect();
        let shown = rows(&rt, &key, 1);
        assert_eq!(names(saved), names(shown.iter().map(|row| row[0].as_str()).collect()));
        orders.push(names(shown.iter().map(|row| row[0].as_str()).collect()));
    }
    let written = "旗舰档 普通档 第 10 档 第 2 档 安全档 ";
    let named = ["安全档 第 2 档 第 10 档 普通档 旗舰档 ", "旗舰档 普通档 第 10 档 第 2 档 安全档 "];
    let priced = ["第 10 档  普通档 旗舰档 安全档 第 2 档", "安全档 旗舰档 普通档  第 10 档 第 2 档"];
    assert_eq!(orders, [written, named[0], named[1], written, priced[0], priced[1]]);

    // A page that does not save has no such button. No other number stands for a table.
    let rt = window(nodes![Markdown::new(ANSWER, WORDS)]);
    assert!(shown_as(&rt, "button").iter().all(|button| button.label.as_deref() != Some("导出 CSV")));
    assert_eq!([0, 1, 3, 9].map(|number| markdown_table(WORDS, number, &catalog)), [const { None }; 4]);
}

fn shown_as(rt: &Runtime<Window>, role: &str) -> Vec<ElementInfo> {
    rt.elements().into_iter().filter(|info| info.role == role).collect()
}

/// The released client gives the same but for two things: there a row that begins with an empty cell moves to
/// the left, and no empty line stands after a table.
#[test]
fn a_copied_table_keeps_its_columns_where_cells_are_empty() {
    let mut rt = window(answer(WORDS));
    let end = element(&rt, &block(3)).rect;
    let (words, html) = copied(&mut rt, &block(0), end);
    let wanted = [
        "有空格子的表格。\n",
        "项目\t一月\t二月\t备注",
        "收入\t120\t\t估算",
        "支出\t\t\t无",
        "\t8\t9\t",
        "备注",
        "旗舰档\t12,500.568\t否\t=1+1",
        "普通档\t1,000\t是\t含逗号, 和 \"引号\"",
        "第 10 档\t-3\t\t两行 文字",
        "第 2 档\t\t\t-5 度",
        "安全档\t1,000,000\t是\t@某人",
        "\t5\t\t\n",
        "后面还有一段。",
    ];
    assert_eq!(words, wanted.join("\n"));

    // In HTML, which a spreadsheet reads first, each row has all of its cells.
    let cells = |row: &str| row.matches("<td>").count() + row.matches("<th>").count();
    let counts: Vec<_> = html.split("<tr>").skip(1).map(cells).collect();
    assert_eq!(counts, [4, 4, 4, 4, 1, 4, 4, 4, 4, 4, 4], "{html}");
    assert!(html.contains("<td>支出</td><td><strong> </strong></td>"), "{html}");
}

#[test]
fn a_selection_in_a_table_copies_its_cells_and_no_marks() {
    let mut rt = window(answer(WORDS));
    let key = block(2);
    let end = element(&rt, &format!("{key}#3:words3")).rect;
    let (words, _) = copied(&mut rt, &format!("{key}#2:words0"), end);
    assert_eq!(words, "第 10 档\t-3\t\t两行 文字\n第 2 档\t\t\t-5 度");
    assert_eq!(sent(&mut rt), []);
}

#[test]
fn a_table_is_drawn_once_all_of_it_is_there() {
    let begun = "看：\n\n```datatable\n{\"columns\":[{\"key\":\"a\",\"label\":\"甲\"}],\"rows\":[{\"a\":1}]}";
    let is_table = |rt: &Runtime<Window>| shown(rt, &format!("{}#0", block(1))).is_some();
    let writing = |words: &str| nodes![Markdown::new(ANSWER, words).streaming(true)];
    let mut rt = window(writing(begun));
    let notes = |rt: &Runtime<Window>| shown_as(rt, "status").len() + shown_as(rt, "alert").len();
    assert!(!is_table(&rt) && notes(&rt) == 0, "the fence is open: it is code, and nothing is wrong with it");
    show(&mut rt, writing(&format!("{begun}\n```")));
    assert!(is_table(&rt));
    show(&mut rt, writing(begun));
    assert!(!is_table(&rt));
    // When nothing more comes, what is there is all of it.
    show(&mut rt, nodes![Markdown::new(ANSWER, begun)]);
    assert!(is_table(&rt));

    // In a list, in a quote and in another language it is code, as in the released client.
    let source = "```datatable\n{\"columns\":[{\"key\":\"a\",\"label\":\"甲\"}],\"rows\":[]}\n```";
    for words in [format!("> {}", source.replace('\n', "\n> ")), source.replace("datatable", "json")] {
        assert_eq!(shown_as(&window(answer(&words)), "table").len(), 0, "{words}");
    }
    let rt = window(answer(source));
    assert_eq!((shown_as(&rt, "columnheader").len(), shown_as(&rt, "cell").len()), (1, 0), "no rows, but its heads");
}

#[test]
fn what_is_no_table_stays_as_it_was_written_and_says_why() {
    let source = "{\"columns\":[{\"key\":\"a\",\"label\":\"甲\"}],\"rows\":[{\"b\":1}]}";
    let rt = window(answer(&format!("```datatable\n{source}\n```\n\n后面")));
    let said: Vec<_> = rt.elements().into_iter().filter_map(|info| info.text.map(|text| (text, info.rect))).collect();
    let words: Vec<_> = said.iter().map(|(text, _)| text.as_str()).collect();
    assert_eq!(words, [source, "数据表无法显示", "rows[0] 里的「b」不是已声明的列", "后面"]);
    let code = shown_as(&rt, "code")[0].rect;
    let notice = element(&rt, &format!("{}:why", block(0))).rect;
    assert!((notice[1] - code[1] - code[3] - 8.0).abs() < 0.6, "{code:?} {notice:?}");
}

/// The widths of the columns are estimated before the first frame, and measured in it.
#[test]
fn a_table_stands_still_from_its_first_frame_on() {
    let words = "```datatable\n{\"columns\":[{\"key\":\"a\",\"label\":\"一个很长的名字\"},{\"key\":\"b\",\"label\":\"乙\"}],\"rows\":[{\"a\":\"短\",\"b\":\"也短\"},{}]}\n```";
    let page = Stack::column("test/page").children(answer(words)).into();
    let window = Window { page, intents: Vec::new(), slots: NativeSlots::default() };
    let mut rt = Runtime::new(window, view, WINDOW, Env::new(false, 2.0));
    let places = |rt: &Runtime<Window>| {
        let heads = shown_as(rt, "columnheader").into_iter().map(|info| [info.rect[0], info.rect[2]]);
        heads.collect::<Vec<_>>()
    };
    rt.frame(1.0 / 60.0);
    let first = places(&rt);
    settle(&mut rt);
    let last = places(&rt);
    let moved = first.iter().zip(&last).any(|(one, other)| (one[1] - other[1]).abs() > 1.0);
    assert!(first.len() == 2 && !moved, "{first:?}, then {last:?}");
}
