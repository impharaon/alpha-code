//! Answers: where their blocks stand, what stays while they are written, what their links and buttons do, what
//! a screen reader finds in them, and what a selection over them copies.

use rune::clipboard;

use super::*;

const ANSWER: &str = "test/answer";

fn answer(words: &str) -> Vec<Node> {
    nodes![Markdown::new(ANSWER, words)]
}

fn block(index: usize) -> String {
    format!("{ANSWER}:block{index}")
}

fn link(number: usize) -> String {
    format!("{ANSWER}:link{number}")
}

/// How far each of the first `count` blocks is under the top of the answer, and how high it is.
fn places(rt: &Runtime<Window>, count: usize) -> Vec<[f32; 2]> {
    let top = element(rt, ANSWER).rect[1];
    let place = |index| {
        let [_, y, _, height] = element(rt, &block(index)).rect;
        [y - top, height]
    };
    (0..count).map(place).collect()
}

fn with_role(rt: &Runtime<Window>, role: &str) -> Vec<ElementInfo> {
    rt.elements().into_iter().filter(|info| info.role == role).collect()
}

fn is_near(one: f32, other: f32) -> bool {
    (one - other).abs() < 0.6
}

/// Lets `frames` sixtieths of a second go by.
fn wait(rt: &mut Runtime<Window>, frames: usize) {
    for _ in 0..frames {
        rt.frame(1.0 / 60.0);
    }
}

/// The places and heights are those of the released renderer at the same size of text.
#[test]
fn blocks_stand_where_the_released_client_puts_them() {
    let words = "# 标题\n\n段落\n\n- 一\n- 二\n\n> 引用\n\n```\ncode\n```\n\n| a | b |\n| --- | --- |\n| 1 | 2 |\n\n---\n\n末尾";
    let rt = window(answer(words));
    let wanted = [
        [0.0, 35.0],
        [49.0, 23.8],
        [86.8, 47.6],
        [148.4, 23.8],
        [186.2, 41.2],
        [237.4, 69.5],
        [316.9, 1.0],
        [331.9, 23.8],
    ];
    for (index, (place, wanted)) in places(&rt, wanted.len()).into_iter().zip(wanted).enumerate() {
        assert!(
            is_near(place[0], wanted[0]) && is_near(place[1], wanted[1]),
            "block {index}: {place:?}, not {wanted:?}"
        );
    }
    let height = element(&rt, ANSWER).rect[3];
    assert!(is_near(height, 365.7), "the room under the last block belongs to the answer: {height}");
}

#[test]
fn a_list_in_a_list_asks_for_no_room_and_items_apart_for_that_of_paragraphs() {
    let height = |words: &str| places(&window(answer(words)), 1)[0][1];
    let tight = height("- 一\n  - 二\n    1. 三\n- 四");
    assert!(is_near(tight, 4.0 * 23.8), "{tight}");
    let loose = height("- 一\n\n- 二");
    assert!(is_near(loose, 2.0 * 23.8 + 14.0), "{loose}");
}

#[test]
fn what_is_finished_stays_where_it_is_and_is_not_made_again_while_the_answer_grows() {
    let begun =
        "# 标题\n\n一段，有一个 [链接](a.md)。\n\n- 一\n- 二\n\n```ts\nlet a = 1\n```\n\n| a |\n| --- |\n| 1 |\n\n最后";
    let page = |words: String| {
        let answer = nodes![Markdown::new(ANSWER, words).streaming(true)];
        Node::from(Stack::column("test/page").gap(12).padding([24, 24, 24, 24]).children(answer))
    };
    let mut rt = window(nodes![Markdown::new(ANSWER, begun).streaming(true)]);
    let finished = places(&rt, 5);
    for grown in ["一", "一段**很", "一段**很长**的\n\n- 又"] {
        let page = page(format!("{begun}{grown}"));
        rt.update(|window: &mut Window, _| window.page = page);
        rt.frame(1.0 / 60.0);
        let rebuilt = rt.frame_damage().rebuilt;
        let is_rebuilt = |index: usize| rebuilt.iter().any(|path| path.contains(&format!(":block{index}")));
        assert_eq!((0..6).filter(|index| is_rebuilt(*index)).collect::<Vec<_>>(), [5], "{grown}: {rebuilt:#?}");
        assert_eq!(places(&rt, 5), finished, "{grown}");
    }
    // The end of the writing takes the cursor away and moves nothing.
    settle(&mut rt);
    let before = places(&rt, 7);
    let words = format!("{begun}一段**很长**的\n\n- 又");
    show(&mut rt, answer(&words));
    assert_eq!(places(&rt, 7), before);
}

#[test]
fn a_cursor_stands_under_the_words_only_while_they_are_written() {
    let cursor = |rt: &Runtime<Window>| rt.elements().into_iter().find(|info| info.rect[2..] == [6.0, 15.0]);
    let mut rt = window(nodes![Markdown::new(ANSWER, "写到一半").streaming(true)]);
    let [_, top, _, height] = element(&rt, &block(0)).rect;
    let place = cursor(&rt).expect("a cursor").rect;
    assert!(is_near(place[0], 24.0 + 2.0) && is_near(place[1], top + height + 10.0 + 5.0), "{place:?}");
    show(&mut rt, answer("写到一半"));
    assert_eq!(cursor(&rt).map(|info| info.rect), None);
    show(&mut rt, nodes![Markdown::new(ANSWER, "").streaming(true)]);
    assert!(cursor(&rt).is_some(), "also before the first word");
}

#[test]
fn a_press_on_a_link_sends_its_number_and_the_number_tells_its_address() {
    let words = "见 [说明](docs/说明.md)。\n\n- 或https://example.com/a，\n- 或 <me@example.com>";
    let mut rt = window(answer(words));
    press_at(&mut rt, &link(1));
    assert_eq!(sent(&mut rt), [choose(ANSWER, 1)]);
    let addresses: Vec<_> = (0..4).map(|number| markdown_link(words, number)).collect();
    let wanted = ["docs/说明.md", "https://example.com/a", "mailto:me@example.com"].map(|address| Some(text(address)));
    assert_eq!(addresses, [&wanted[..], &[None]].concat());

    // From the keyboard each is a stop, pressed with Enter or the space bar. After the last comes the first.
    assert_eq!(stops(&mut rt), [link(0), link(1), link(2)]);
    press_key(&mut rt, Key::Enter);
    press_key(&mut rt, Key::Tab);
    press_key(&mut rt, space());
    assert_eq!(sent(&mut rt), [choose(ANSWER, 0), choose(ANSWER, 1)]);
}

#[test]
fn the_button_of_code_copies_it_and_says_so_for_a_moment() {
    let button = format!("{}:copy", block(0));
    let label = |rt: &Runtime<Window>| element(rt, &button).label.unwrap_or_default();
    // As long where the system asks for less motion.
    for is_reduced in [false, true] {
        let clipboard = clipboard::memory();
        let mut rt = window(answer("```ts\nlet a = 1\n\nlet b\n```"));
        rt.set_system_reduced_motion(is_reduced);
        rt.use_clipboard(&clipboard);
        wait(&mut rt, 2);
        assert_eq!(label(&rt), "复制代码");

        let (x, y) = rt.find(&button).expect("the button");
        rt.pointer_move(x, y);
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        wait(&mut rt, 2);
        assert_eq!(clipboard.text().as_deref().map(String::as_str), Some("let a = 1\n\nlet b"));
        assert_eq!(label(&rt), "已复制");
        wait(&mut rt, 80);
        assert_eq!(label(&rt), "已复制", "after 1.4 seconds, less motion: {is_reduced}");
        wait(&mut rt, 14);
        assert_eq!(label(&rt), "复制代码", "after 1.6 seconds, less motion: {is_reduced}");
    }
}

#[test]
fn a_figure_is_opened_by_itself_once_all_of_it_is_there() {
    let table = "{\"columns\":[{\"key\":\"a\",\"label\":\"甲\"}],\"rows\":[]}";
    let words = format!("看图：\n\n```mermaid\ngraph TD\n```\n\n```rust\nfn main() {{}}\n```\n\n```DataTable\n{table}");
    let whole = format!("{words}\n```");
    let page =
        |words: &str, is_streaming| nodes![Markdown::new(ANSWER, words).streaming(is_streaming).opens("figures")];
    let button = |index: usize| format!("{}:open", block(index));
    let shown = |rt: &Runtime<Window>| -> Vec<usize> {
        let keys: Vec<_> = rt.elements().into_iter().filter_map(|info| info.key).collect();
        (0..4).filter(|index| keys.contains(&button(*index))).collect()
    };
    let mut rt = window(page(&words, true));
    assert_eq!(shown(&rt), [1], "the last one is still written, and code is read where it stands");
    for (words, is_streaming) in [(&whole, true), (&words, false)] {
        show(&mut rt, page(words, is_streaming));
        assert_eq!(shown(&rt), [1, 3], "all of it is there");
    }
    assert_eq!(element(&rt, &button(3)).label.as_deref(), Some("在预览中打开"));
    press_at(&mut rt, &button(3));
    press_at(&mut rt, &button(1));
    assert_eq!(sent(&mut rt), [choose("figures", 3), choose("figures", 1)]);
    let told: Vec<_> = (0..5).map(|number| markdown_block(&whole, number)).collect();
    let figure = |language: &str, source: &str| Some((text(language), text(source)));
    assert_eq!(told, [None, figure("mermaid", "graph TD"), None, figure("DataTable", table), None]);
    // A page that opens none has no button for it.
    show(&mut rt, answer(&whole));
    assert_eq!(shown(&rt), [0_usize; 0]);
}

#[test]
fn a_note_is_drawn_once_all_of_it_is_there_and_says_why_it_is_none() {
    let words = "```callout warning 先 备份\n请**先**看[说明](https://a.test/1)\n```\n\n再看[这里](https://a.test/2)";
    let mut rt = window(answer(words));
    let [note] = &with_role(&rt, "note")[..] else { panic!("no note") };
    // The words of a link are among those around it, and are its name.
    let drawn = |rt: &Runtime<Window>| {
        let words = rt.elements().into_iter().filter(|info| info.role != "link").filter_map(|info| info.text);
        words.collect::<Vec<_>>()
    };
    assert_eq!(drawn(&rt), ["先 备份", "请先看说明", "再看这里"]);
    assert!(with_role(&rt, "button").is_empty(), "it is no code that is copied");
    // The words of the released client: of the size of the answer, with its room above and under a paragraph.
    let [_, y, _, height] = note.rect;
    let line = 14.0 * 1.6;
    assert!(is_near(height, 10.0 + line + 14.0 + line + 10.0 + 10.0), "{height} from {y}");
    // A link in it counts among those of the answer.
    press_at(&mut rt, &link(0));
    press_at(&mut rt, &link(1));
    assert_eq!(sent(&mut rt), [choose(ANSWER, 0), choose(ANSWER, 1)]);
    let told = [0, 1, 2].map(|number| markdown_link(words, number));
    assert_eq!(told, [Some(text("https://a.test/1")), Some(text("https://a.test/2")), None]);

    // While it is written it is the text it is written as.
    let half = "```callout info\n还在写";
    let page = |is_streaming| nodes![Markdown::new(ANSWER, half).streaming(is_streaming)];
    show(&mut rt, page(true));
    assert!(with_role(&rt, "note").is_empty());
    show(&mut rt, page(false));
    assert_eq!(with_role(&rt, "note").len(), 1, "no more of it comes");

    // In a list the released client draws none, and neither inside another one.
    for words in ["- 一\n\n  ```callout\n  看\n  ```", "````callout\n看\n```callout\n里面\n```\n````"] {
        show(&mut rt, answer(words));
        assert_eq!(with_role(&rt, "button").len(), 1, "{words}");
    }
    for (words, source, reason) in [
        ("```callout loud\n看\n```", "看", "提示类型「loud」不受支持,可用:info / success / warning / error"),
        ("```callout success 好\n \n```", " ", "提示内容为空"),
    ] {
        show(&mut rt, answer(words));
        let drawn = drawn(&rt);
        assert!(drawn.iter().any(|drawn| drawn.trim() == source.trim()), "{drawn:?}");
        assert!([text("提示无法显示"), text(reason)].iter().all(|words| drawn.contains(words)), "{drawn:?}");
    }
}

#[test]
fn the_button_of_code_claims_nothing_when_the_clipboard_refuses_or_the_code_is_another() {
    let button = format!("{}:copy", block(0));
    let label = |rt: &Runtime<Window>| element(rt, &button).label.unwrap_or_default();
    let mut rt = window(answer("```\n一\n```"));
    let press = |rt: &mut Runtime<Window>| {
        let (x, y) = rt.find(&button).expect("the button");
        rt.pointer_move(x, y);
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        wait(rt, 2);
        let request = rt.take_copy_request().expect("something to copy");
        assert_eq!(request.content().text(), "一");
        request.id().expect("a copy that waits for its end")
    };
    let request = press(&mut rt);
    rt.complete_copy(request, Err(rune::CopyError::Failed(text("no"))));
    wait(&mut rt, 2);
    assert_eq!(label(&rt), "复制代码");

    let request = press(&mut rt);
    rt.complete_copy(request, Ok(()));
    wait(&mut rt, 2);
    assert_eq!(label(&rt), "已复制");
    let page = Stack::column("test/page").gap(12).padding([24, 24, 24, 24]).children(answer("```\n二\n```"));
    rt.update(|window: &mut Window, _| window.page = page.into());
    wait(&mut rt, 2);
    assert_eq!(label(&rt), "复制代码", "this code was not copied");
}

#[test]
fn a_selection_goes_over_all_blocks_and_is_copied_as_text() {
    let words = "# 标题\n\n一段 **粗** 和 `a`\n\n1. 一\n2. 二\n   - 里面\n\n> 引用\n\n```\nx\n\ty\n```\n\n| 名 | 数 |\n| --- | --- |\n| 梨 | 7 |";
    let mut rt = window(answer(words));
    let [x, y, ..] = element(&rt, &block(0)).rect;
    let cell = with_role(&rt, "cell").pop().expect("the last cell").rect;
    rt.pointer_move(x + 1.0, y + 4.0);
    rt.pointer_down(x + 1.0, y + 4.0);
    rt.pointer_move(x + 40.0, y + 200.0);
    rt.pointer_move(cell[0] + cell[2] - 2.0, cell[1] + cell[3] - 8.0);
    rt.pointer_up(cell[0] + cell[2] - 2.0, cell[1] + cell[3] - 8.0);
    let wanted = "标题\n\n一段 粗 和 a\n\n1. 一\n2. 二\n  - 里面\n\n引用\n\nx\n\ty\n\n名\t数\n梨\t7";
    assert_eq!(rt.selected_text().as_deref(), Some(wanted));
    assert_eq!(sent(&mut rt), [], "a selection presses nothing");
    let clipboard = clipboard::memory();
    rt.use_clipboard(&clipboard);
    rt.key(KeyEvent { key: Key::Command('c'), mods: Mods::CMD });
    settle(&mut rt);
    assert_eq!(clipboard.text().as_deref().map(String::as_str), Some(wanted));
}

#[test]
fn a_screen_reader_finds_headings_lists_tables_and_links() {
    let words = "## 标题\n\n1. 一\n2. [二](b.md)\n\n| 名 | 数 |\n| --- | --- |\n| 梨 | 7 |";
    let rt = window(answer(words));
    let nodes = rt.accessibility_tree().nodes;
    let of = |role: A11yRole| nodes.iter().map(|(_, node)| node).filter(move |node| node.role() == role);
    // The tree counts levels from 0.
    assert_eq!(of(A11yRole::Heading).map(A11yNode::level).collect::<Vec<_>>(), [Some(1)]);
    assert_eq!(of(A11yRole::List).count(), 1);
    let items: Vec<_> = of(A11yRole::ListItem).map(|node| (node.position_in_set(), node.size_of_set())).collect();
    assert_eq!(items.len(), 2, "{items:?}");
    assert_eq!(of(A11yRole::Link).filter_map(A11yNode::label).collect::<Vec<_>>(), ["二"]);
    assert_eq!(
        of(A11yRole::Table).map(|node| (node.row_count(), node.column_count())).collect::<Vec<_>>(),
        [(Some(2), Some(2))]
    );
    assert_eq!((of(A11yRole::Row).count(), of(A11yRole::ColumnHeader).count(), of(A11yRole::Cell).count()), (2, 2, 2));
}

#[test]
fn the_columns_of_a_table_fit_their_widest_cell_and_give_way_down_to_their_longest_word() {
    /// The left edges and widths of the cells, row by row, and the width of the frame.
    fn columns(words: &str) -> (Vec<[f32; 2]>, f32) {
        let rt = window(answer(words));
        let heads = with_role(&rt, "columnheader");
        let cells = [heads.clone(), with_role(&rt, "cell")].concat();
        let places: Vec<_> = cells.iter().map(|info| [info.rect[0], info.rect[2]]).collect();
        for (index, place) in places.iter().enumerate() {
            let head = places[index % heads.len()];
            assert!(is_near(place[0], head[0]) && is_near(place[1], head[1]), "cell {index}: {place:?}, not {head:?}");
        }
        (places[..heads.len()].to_vec(), places[..heads.len()].iter().map(|place| place[1]).sum())
    }
    let words = "| 名称 | 数 |\n| --- | --- |\n| 一个长一些的名称 | 7 |\n| 梨，也长一些 | 111111 |";
    let (small, whole) = columns(words);
    assert!(small[0][1] > small[1][1] && whole < 300.0, "{small:?}");
    // Every cell has its words on one line. Digits are of one width, a 1 as well.
    let heights = with_role(&window(answer(words)), "row").iter().map(|info| info.rect[3]).collect::<Vec<_>>();
    assert!(heights.iter().all(|height| *height < 35.0), "{heights:?}");
    let long = "很长的说明".repeat(40);
    let (given, whole) = columns(&format!("| 名称 | 说明 |\n| --- | --- |\n| 短 | {long} |"));
    assert!(is_near(whole, 752.0 - 2.0), "as wide as the answer: {given:?}");
    assert!(given[0][1] < 60.0, "the short column stays short: {given:?}");
    let word = "unbreakable".repeat(20);
    let (_, whole) = columns(&format!("| 名称 | 说明 |\n| --- | --- |\n| 短 | {word} |"));
    assert!(whole > 1000.0, "a long word keeps its column wide, and the table scrolls: {whole}");
}

/// The widths are those of the released renderer.
#[test]
fn the_columns_of_a_table_without_room_share_it_as_in_the_released_client() {
    let some = |which: &str| format!("第{which}列有很多字，写得长一些");
    let word = "verylongwordwithoutanybreakopportunityatall";
    let heads = format!("| 很宽的表 | {} | {} | {} | {word}{} |", some("二"), some("三"), some("四"), &word[..27]);
    let long = "一行很长的内容".repeat(4);
    let words = format!("{heads}\n| --- | --- | --- | --- | --- |\n| `代码` | **粗** | [链接](a.md) | {long} | 5 |");
    let rt = window(nodes![Stack::column("test/narrow").max_width(680).children(answer(&words))]);
    let given: Vec<_> = with_role(&rt, "columnheader").iter().map(|info| info.rect[2]).collect();
    let wanted = [38.9, 51.0, 51.0, 59.1, 478.0];
    assert!(given.iter().zip(wanted).all(|(given, wanted)| (given - wanted).abs() < 0.8), "{given:?}, not {wanted:?}");
}

#[test]
fn a_text_that_is_too_long_is_cut_and_says_so() {
    let long = format!("{}[末](b.md)", "字 ".repeat(30_000));
    let rt = window(nodes![Markdown::new(ANSWER, long.clone()).streaming(true)]);
    let notes: Vec<_> = with_role(&rt, "note").into_iter().filter_map(|info| info.text).collect();
    assert_eq!(notes, ["内容过长，已截断展示"]);
    assert!(rt.elements().iter().all(|info| info.rect[2..] != [6.0, 15.0]), "it does not go on");
    assert_eq!(markdown_link(&long, 0), None);
}

/// A window whose look changes. What it is sent is kept with the turn it was drawn in.
struct Changing {
    turn: usize,
    sent: Vec<usize>,
    slots: NativeSlots,
}

const TURNS: [(ThemeChoice, u32, Locale); 4] = [
    (ThemeChoice::Light, 14, Locale::ZhCn),
    (ThemeChoice::Dark, 14, Locale::ZhCn),
    (ThemeChoice::Dark, 20, Locale::ZhCn),
    (ThemeChoice::Dark, 20, Locale::EnUs),
];

fn changing(window: &Changing, cx: &mut Cx<Changing>) -> El {
    let turn = window.turn;
    let (choice, size, locale) = TURNS[turn.min(TURNS.len() - 1)];
    let theme = DesktopTheme::for_env(choice, cx.env(), size);
    let catalog = I18nCatalog::new(locale);
    let parts = WindowParts { selected: None, slots: Some(&window.slots) };
    let context = RenderContext { catalog: &catalog, theme: &theme };
    // Wider than the answer, so that each column is as wide as its words and no wider.
    let columns = (0..12).map(|at| format!("{{\"key\":\"{at}\",\"label\":\"第 {at} 列的名字\"}}")).collect::<Vec<_>>();
    let table = format!("```datatable\n{{\"columns\":[{}],\"rows\":[]}}\n```", columns.join(","));
    let answer = Markdown::new(ANSWER, format!("[链接](a.md)\n\n```\nlet a\n```\n\n{table}")).export("test/tables");
    let page = Stack::column("test/page").child(answer).into();
    let shown = render_node_in(&page, context, parts, move |window: &mut Changing, _| window.sent.push(turn));
    theme.dress(cx);
    rune::el().w_full().h_full().child(shown).child(overlay_layer())
}

/// A window that has the look of `turn` from its start.
fn in_turn(turn: usize) -> Runtime<Changing> {
    let window = Changing { turn, sent: Vec::new(), slots: NativeSlots::default() };
    Runtime::new(window, changing, WINDOW, Env::new(false, 2.0))
}

/// Where the parts of the answer are, once they stand still.
fn parts(rt: &mut Runtime<Changing>) -> Vec<(String, [f32; 4])> {
    // Not so soon after a press that two make a double one.
    rt.frame(1.0);
    rt.settle_all();
    rt.frame(0.0);
    let parts = rt.elements().into_iter().filter_map(|info| Some((info.key?, info.rect)));
    parts.filter(|(key, _)| key.starts_with(ANSWER)).collect()
}

#[test]
fn an_answer_follows_the_look_and_the_page_it_is_on() {
    let mut rt = in_turn(0);
    let mut seen = Vec::new();
    // In the last turn it looks as before, and only the way a press leaves the page is another.
    for turn in 0..=TURNS.len() {
        rt.update(|window: &mut Changing, _| window.turn = turn);
        assert_eq!(parts(&mut rt), parts(&mut in_turn(turn)), "turn {turn}");
        let all = rt.elements();
        let code = all.iter().find(|info| info.text.as_deref() == Some("let a")).expect("the code");
        let button = all.iter().find(|info| info.role == "button").expect("the button");
        let look = (code.text_color.map(|color| format!("{color:?}")), code.rect[3], button.label.clone());
        assert_eq!(seen.contains(&look), turn == TURNS.len(), "turn {turn} looks like one before: {look:?}");
        seen.push(look);
        // What was made for an earlier turn may still be there: a press on it goes where the page sends it now.
        for pressed in [link(0), format!("{}:export", block(2))] {
            let (x, y) = rt.find(&pressed).expect("the link and the button");
            rt.pointer_move(x, y);
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(0.0);
        }
    }
    assert_eq!(rt.state.sent, [0, 0, 1, 1, 2, 2, 3, 3, 4, 4]);
}
