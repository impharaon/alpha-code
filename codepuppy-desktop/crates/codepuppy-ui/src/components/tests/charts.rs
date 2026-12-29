//! Charts in an answer: what is drawn of the numbers, what the pointer over them and a reader find, what the
//! buttons of the frame do, and what stands there when a block is no chart.

use rune::clipboard;

use super::*;

const ANSWER: &str = "test/answer";
const CHART: &str = "test/answer:block0";

fn page(source: &str) -> Vec<Node> {
    nodes![Markdown::new(ANSWER, format!("```chart\n{source}\n```")).opens("test/figures").export("test/tables")]
}

fn chart(kind: &str, series: &str) -> String {
    format!(r#"{{"type":"{kind}","title":"收支","unit":"元","labels":["一月","二月","三月"],"series":[{series}]}}"#)
}

const EARNED: &str = r#"{"name":"收入","values":[1200,-400,800]}"#;
const SPENT: &str = r#"{"name":"支出","values":[300,300,300]}"#;

fn drawn(rt: &Runtime<Window>) -> Vec<String> {
    rt.elements().into_iter().filter_map(|info| info.text).collect()
}

fn column(index: usize) -> String {
    format!("{CHART}:at{index}")
}

fn labels(rt: &Runtime<Window>) -> Vec<String> {
    (0..3).map(|index| element(rt, &column(index)).label.unwrap_or_default()).collect()
}

/// The bars over the label at `index`: their left end, top, width and height in the chart.
fn bars(rt: &Runtime<Window>, index: usize) -> Vec<[f32; 4]> {
    let [left, over, width, height] = element(rt, &column(index)).rect;
    let is_in =
        |[x, y, w, h]: [f32; 4]| x > left && x + w < left + width && y >= over - 0.6 && y + h <= over + height + 0.6;
    let all = rt.elements().into_iter().filter(|info| info.key.is_none() && info.text.is_none());
    all.map(|info| info.rect).filter(|rect| is_in(*rect) && rect[3] > 1.5).collect()
}

fn is_near(one: f32, other: f32) -> bool {
    (one - other).abs() < 0.8
}

#[test]
fn bars_stand_on_nought_and_go_down_below_it() {
    let rt = window(page(&chart("bar", &format!("{EARNED},{SPENT}"))));
    assert_eq!(element(&rt, CHART).role, "figure");
    assert_eq!(element(&rt, CHART).label.as_deref(), Some("收支"));
    let words = drawn(&rt);
    // The axis, the names, the last number of each row and by how much that is more.
    for wanted in ["-500", "0", "500", "1,000", "1,500", "一月", "三月", "收入", "800元", "1,200", "支出", "300元"]
    {
        assert!(words.iter().any(|words| words == wanted), "no {wanted} in {words:?}");
    }
    let named = |label: &str| rt.elements().iter().filter(|info| info.label.as_deref() == Some(label)).count();
    assert_eq!([named("比上一个点高 1,200"), named("比上一个点高 0")], [1, 0], "what stays says nothing");
    assert_eq!(
        labels(&rt),
        ["一月:收入 1,200元,支出 300元", "二月:收入 -400元,支出 300元", "三月:收入 800元,支出 300元"]
    );

    let [first, second] = [bars(&rt, 0), bars(&rt, 1)];
    assert_eq!([first.len(), second.len()], [2, 2], "{first:?} {second:?}");
    let nought = first[0][1] + first[0][3];
    assert!(is_near(first[1][1] + first[1][3], nought), "both stand on one line");
    assert!(is_near(first[0][3], 4.0 * first[1][3]), "as high as their numbers: {first:?}");
    assert!(is_near(second[0][1], nought) && second[0][3] > 10.0, "what is below nought hangs: {second:?}");
    assert!(is_near(first[0][3], 3.0 * second[0][3]), "{first:?} {second:?}");
}

#[test]
fn the_pointer_over_bars_shows_their_numbers_and_leaves_the_others_behind() {
    let mut rt = window(page(&chart("bar", &format!("{EARNED},{SPENT}"))));
    let before = drawn(&rt).len();
    let [x, y, width, height] = element(&rt, &column(1)).rect;
    rt.pointer_move(x + width / 2.0, y + height / 2.0);
    settle(&mut rt);
    let words = drawn(&rt);
    assert_eq!(words.len(), before + 2, "{words:?}");
    assert!(words.iter().any(|words| words == "-400元"), "{words:?}");
    rt.pointer_move(2.0, 2.0);
    settle(&mut rt);
    assert_eq!(drawn(&rt).len(), before);

    // Over a line there is nothing to point at.
    let mut rt = window(page(&chart("line", EARNED)));
    let before = drawn(&rt).len();
    let [x, y, width, height] = element(&rt, &column(1)).rect;
    rt.pointer_move(x + width / 2.0, y + height / 2.0);
    settle(&mut rt);
    assert_eq!(drawn(&rt).len(), before);
    assert_eq!(labels(&rt), ["一月:1,200元", "二月:-400元", "三月:800元"]);
}

#[test]
fn a_ring_says_what_its_parts_come_to_and_names_each() {
    let source = r#"{"type":"donut","labels":["甲","乙","丙"],"series":[{"name":"份额","values":[1,0,3]}]}"#;
    let rt = window(page(source));
    assert_eq!(element(&rt, CHART).label.as_deref(), Some("图表"));
    let words = drawn(&rt);
    for wanted in ["甲", "乙", "丙", "4"] {
        assert!(words.iter().any(|words| words == wanted), "no {wanted} in {words:?}");
    }
    let read = rt.elements().into_iter().filter_map(|info| info.label).collect::<Vec<_>>();
    for wanted in ["甲:1", "乙:0", "丙:3"] {
        assert!(read.iter().any(|label| label == wanted), "no {wanted} in {read:?}");
    }
}

#[test]
fn the_frame_makes_the_chart_larger_and_copies_saves_and_opens_it() {
    let source = chart("area", EARNED);
    let mut rt = window(page(&source));
    let button = |part: &str| format!("{CHART}:{part}");
    let clipboard = clipboard::memory();
    rt.use_clipboard(&clipboard);
    let wide = |rt: &Runtime<Window>| element(rt, &column(0)).rect[2];
    let (own, frame) = (wide(&rt), element(&rt, CHART).rect[2]);
    assert!(is_near(frame, 752.0), "as wide as the answer: {frame}");
    for part in ["larger", "larger"] {
        press_at(&mut rt, &button(part));
    }
    assert!(is_near(wide(&rt), 1.5 * own), "{} of {own}", wide(&rt));
    assert!(is_near(element(&rt, CHART).rect[2], frame), "what is too wide scrolls in the frame");
    assert!(drawn(&rt).iter().any(|words| words == "150%"));
    press_at(&mut rt, &button("actual"));
    assert!(is_near(wide(&rt), own));
    for _ in 0..4 {
        press_at(&mut rt, &button("smaller"));
    }
    assert!(is_near(wide(&rt), own / 2.0), "no smaller than half");

    let read = ["缩小", "恢复原始大小", "放大", "下载数据", "复制源码", "在预览中打开"];
    let named = ["smaller", "actual", "larger", "save", "copy", "open"].map(|part| element(&rt, &button(part)).label);
    assert_eq!(named.map(Option::unwrap_or_default), read.map(text));

    press_at(&mut rt, &button("copy"));
    assert_eq!(clipboard.text().as_deref().map(String::as_str), Some(&*source));
    press_at(&mut rt, &button("save"));
    press_at(&mut rt, &button("open"));
    assert_eq!(sent(&mut rt), [choose("test/tables", 0), choose("test/figures", 0)]);
    let words = format!("```chart\n{source}\n```");
    let (name, file) = markdown_table(&words, 0, &I18nCatalog::new(Locale::ZhCn)).expect("a file");
    assert_eq!(name, "收支.csv");
    assert_eq!(file, "\u{feff}项目,收入\r\n一月,1200\r\n二月,-400\r\n三月,800");
    // A title is no name of a file, and no way to one.
    for (title, named) in [(r"../2025/26:\n赚?", "_2025_26__赚_.csv"), (" ... ", "图表.csv")] {
        let words = words.replace("收支", title);
        let (name, _) = markdown_table(&words, 0, &I18nCatalog::new(Locale::ZhCn)).expect("a file");
        assert_eq!(name, named);
    }
}

#[test]
fn a_block_that_is_no_chart_yet_or_none_at_all_is_its_source() {
    let source = chart("bar", EARNED);
    let written = |is_streaming| nodes![Markdown::new(ANSWER, format!("```chart\n{source}")).streaming(is_streaming)];
    let mut rt = window(written(true));
    assert!(shown(&rt, &column(0)).is_none(), "more of it may come");
    show(&mut rt, written(false));
    assert!(shown(&rt, &column(0)).is_some());

    show(&mut rt, page(r#"{"type":"pie"}"#));
    let words = drawn(&rt);
    for wanted in [r#"{"type":"pie"}"#, "图表无法显示", "type 必须是 bar / line / area / donut 之一"] {
        assert!(words.iter().any(|words| words == wanted), "no {wanted} in {words:?}");
    }
    assert!(shown(&rt, &column(0)).is_none());
}
