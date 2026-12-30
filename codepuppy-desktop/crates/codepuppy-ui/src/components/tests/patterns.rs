//! What a page is put together from: settings, forms, notices, lists to pick from, steps, questions of the
//! engine and the head of a page.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;
use crate::theme::Tone;

fn palette() -> &'static Palette {
    DesktopTheme::for_env(ThemeChoice::Light, Env::new(false, 2.0), 14).palette
}

fn labels_of(rt: &Runtime<Window>, role: A11yRole) -> Vec<String> {
    let nodes = rt.accessibility_tree().nodes;
    let named = nodes.iter().filter(|(_, node)| node.role() == role);
    named.map(|(_, node)| node.label().unwrap_or_default().to_owned()).collect()
}

/// Everything that is written on the page. What is read with the words on it is there twice in a row.
fn words(rt: &Runtime<Window>) -> Vec<String> {
    let mut words: Vec<String> = rt.elements().into_iter().filter_map(|info| info.text).collect();
    words.dedup();
    words
}

// ── settings ────────────────────────────────────────────────────────────────────────

fn sync(status: SaveStatus) -> SettingRow {
    let row = SettingRow::switch("test/sync", text("云端同步"), true, "sample.go");
    row.description(text("在另一台电脑上接着用")).status(status).retry("sample.retry")
}

#[test]
fn a_setting_is_named_and_explained_by_its_row() {
    let group = |status| SettingGroup::new("test/data", text("数据")).children(nodes![sync(status)]);
    let mut rt = window(nodes![group(SaveStatus::Idle)]);
    assert_eq!((read(&rt, "test/data").role(), read(&rt, "test/data").label()), (A11yRole::Region, Some("数据")));
    let row = read(&rt, "test/sync:row");
    assert_eq!((row.role(), row.label()), (A11yRole::Group, Some("云端同步")));
    let switch = read(&rt, "test/sync");
    assert_eq!(
        (switch.role(), switch.label(), switch.toggled()),
        (A11yRole::Switch, Some("云端同步"), Some(Toggled::True))
    );
    assert_eq!(switch.description(), Some("在另一台电脑上接着用"));
    press_at(&mut rt, "test/sync");
    assert_eq!(sent(&mut rt), [GO]);
}

#[test]
fn a_setting_says_how_its_last_change_went() {
    let mut rt = window(nodes![sync(SaveStatus::Idle)]);
    let said = |rt: &Runtime<Window>| {
        let states = ["正在保存", "已保存", "保存失败", "没有网络"].map(str::to_owned);
        words(rt).into_iter().filter(|word| states.contains(word)).collect::<Vec<_>>()
    };
    assert_eq!((said(&rt), shown(&rt, "test/sync:row:retry").is_some()), (vec![], false));
    show(&mut rt, nodes![sync(SaveStatus::Saving)]);
    assert_eq!((said(&rt), shown(&rt, "test/sync:row:retry").is_some()), (vec![text("正在保存")], false));
    show(&mut rt, nodes![sync(SaveStatus::Saved)]);
    assert_eq!(said(&rt), ["已保存"]);
    let marked = palette().danger.surface.color();
    assert_ne!(element(&rt, "test/sync:row").fill, marked);
    show(&mut rt, nodes![sync(SaveStatus::Error)]);
    assert_eq!(said(&rt), ["保存失败"], "without a reason");
    show(&mut rt, nodes![sync(SaveStatus::Error).error(text("没有网络"))]);
    assert_eq!(said(&rt), ["没有网络"]);
    assert_eq!(element(&rt, "test/sync:row").fill, marked);
    press_at(&mut rt, "test/sync:row:retry");
    assert_eq!(sent(&mut rt), [UiIntent::Command("sample.retry")]);
}

// ── forms ───────────────────────────────────────────────────────────────────────────

#[test]
fn a_form_is_handed_over_once_and_says_why_it_was_not_taken() {
    let form = || {
        let fields = nodes![TextField::new("test/name", text("名称"), String::new())];
        Form::new("test/form", fields).submit("sample.go").cancel("sample.leave").submit_label(text("保存"))
    };
    let mut rt = window(nodes![form()]);
    assert_eq!(read(&rt, "test/form").role(), A11yRole::Form);
    assert_eq!(stops(&mut rt), ["test/name", "test/form:cancel", "test/form:submit"]);
    let [cancel, submit] = ["test/form:cancel", "test/form:submit"].map(|key| element(&rt, key).rect);
    assert!(cancel[0] + cancel[2] <= submit[0], "the main button is the last at the right");
    press_at(&mut rt, "test/form:cancel");
    press_at(&mut rt, "test/form:submit");
    assert_eq!(sent(&mut rt), [UiIntent::Command("sample.leave"), GO]);

    show(&mut rt, nodes![form().busy(true)]);
    assert!(read(&rt, "test/form:submit").is_busy());
    press_at(&mut rt, "test/form:submit");
    press_at(&mut rt, "test/form:cancel");
    assert_eq!(sent(&mut rt), [], "while it is handed over");

    focus(&mut rt, "test/form:submit");
    show(&mut rt, nodes![form().error(text("名称已经有了"))]);
    assert_eq!(focused(&rt).as_deref(), Some("test/form:submit"), "the keyboard stays where it was");
    assert_eq!(read(&rt, "test/form:error").role(), A11yRole::Alert);
    assert!(words(&rt).contains(&text("名称已经有了")));
}

#[test]
fn a_control_without_words_of_its_own_gets_them_from_its_field() {
    let field = || {
        let control = Segmented::new("test/when", text("重复"), [text("每天"), text("每周")], 0);
        FormField::new("test/field", text("重复"), control).required().hint(text("按这台电脑的时间"))
    };
    let mut rt = window(nodes![field()]);
    let read_field = read(&rt, "test/field");
    assert_eq!((read_field.label(), read_field.description()), (Some("重复"), Some("按这台电脑的时间")));
    assert_eq!(words(&rt)[..2], [text("重复"), text("*")]);
    show(&mut rt, nodes![field().error(text("选一个"))]);
    assert_eq!(read(&rt, "test/field").description(), Some("选一个"));
    assert_eq!(labels_of(&rt, A11yRole::Alert), ["选一个"]);
    assert!(!words(&rt).contains(&text("按这台电脑的时间")), "what is wrong takes the place of the hint");
}

// ── notices ─────────────────────────────────────────────────────────────────────────

#[test]
fn only_a_failure_interrupts_the_reader() {
    let tones = [Tone::Neutral, Tone::Info, Tone::Success, Tone::Warning, Tone::Danger];
    let notices = tones.iter().map(|tone| InlineNotice::new(format!("test/{tone:?}"), *tone, text("说明")).into());
    let mut rt = window(notices.collect());
    let roles = tones.map(|tone| read(&rt, &format!("test/{tone:?}")).role());
    let (status, alert) = (A11yRole::Status, A11yRole::Alert);
    assert_eq!(roles, [status, status, status, status, alert]);
    show(
        &mut rt,
        nodes![
            Banner::new("test/offline", Tone::Warning, text("离线")),
            Banner::new("test/expired", Tone::Danger, text("登录已过期")),
        ],
    );
    assert_eq!(["test/offline", "test/expired"].map(|key| read(&rt, key).role()), [status, alert]);
}

#[test]
fn a_notice_is_called_by_its_first_line_and_nothing_is_read_twice() {
    let rt = window(nodes![
        InlineNotice::new("test/titled", Tone::Danger, text("请检查网络")).title(text("没有加载出来")),
        InlineNotice::new("test/plain", Tone::Info, text("下一个对话开始生效")),
        Banner::new("test/offline", Tone::Warning, text("离线")),
        Banner::new("test/unused", Tone::Warning, text("没有生效")).detail(text("格式有误")),
    ]);
    let keys = ["test/titled", "test/plain", "test/offline", "test/unused"];
    let names = keys.map(|key| read(&rt, key).label().map(str::to_owned));
    let expected = ["没有加载出来", "下一个对话开始生效", "离线", "没有生效"];
    assert_eq!(names, expected.map(|name| Some(name.to_owned())));
    let nodes = rt.accessibility_tree().nodes;
    let times = |words: &str| {
        let is_said = |node: &&A11yNode| node.label() == Some(words) || node.value() == Some(words);
        nodes.iter().map(|(_, node)| node).filter(is_said).count()
    };
    let said = ["没有加载出来", "请检查网络", "下一个对话开始生效", "离线", "没有生效", "格式有误"].map(times);
    assert_eq!(said, [1; 6]);
}

#[test]
fn a_page_that_waits_shows_the_phase_it_is_in() {
    let page = |phase| nodes![async_boundary("test/models", phase, || nodes![Badge::new("test/ready", text("好了"))])];
    let mut rt = window(page(Phase::Loading));
    assert!(read(&rt, "test/models:loading").is_busy());
    show(&mut rt, page(Phase::Failed(text("读取失败").into(), Some(GO))));
    assert_eq!(read(&rt, "test/models:failed").role(), A11yRole::Alert);
    press_at(&mut rt, "test/models:retry");
    assert_eq!(sent(&mut rt), [GO]);
    show(&mut rt, page(Phase::Failed(text("不支持").into(), None)));
    assert!(shown(&rt, "test/models:retry").is_none(), "nothing asks again");
    show(&mut rt, page(Phase::Empty(EmptyState::new("test/none", text("还没有模型")))));
    assert_eq!(read(&rt, "test/none").label(), Some("还没有模型"));
    assert!(shown(&rt, "test/ready").is_none());
    show(&mut rt, page(Phase::Ready));
    assert!(shown(&rt, "test/ready").is_some());
}

#[test]
fn a_chip_is_on_or_off_and_one_that_adds_is_neither() {
    let chip = |is_on| FilterChip::new("test/local", text("本机"), is_on).press("sample.go");
    let vendor = FilterChip::new("test/vendor", text("厂商"), false).value(text("全部"));
    let mut rt = window(nodes![FilterBar::new(
        "test/filters",
        text("筛选"),
        nodes![
            chip(false),
            FilterChip::new("test/add", text("添加筛选"), false).dashed().press("sample.add"),
            Popover::new(vendor).children(nodes![Text::new("test/vendors", text("没有别的厂商"))]),
        ]
    )]);
    assert_eq!((read(&rt, "test/filters").role(), read(&rt, "test/filters").label()), (A11yRole::Group, Some("筛选")));
    assert_eq!(read(&rt, "test/local").toggled(), Some(Toggled::False));
    assert_eq!(read(&rt, "test/add").toggled(), None);
    assert_eq!(read(&rt, "test/vendor").label(), Some("厂商 全部"));
    assert_eq!(stops(&mut rt), ["test/local", "test/add", "test/vendor"]);
    focus(&mut rt, "test/vendor");
    press_key(&mut rt, Key::Enter);
    assert!(shown(&rt, "test/vendors").is_some(), "a chip opens what one picks its value from");
    press_key(&mut rt, Key::Escape);
    press_at(&mut rt, "test/local");
    assert_eq!(sent(&mut rt), [GO]);
    show(&mut rt, nodes![chip(true)]);
    assert_eq!(read(&rt, "test/local").toggled(), Some(Toggled::True));
}

// ── things to pick from ─────────────────────────────────────────────────────────────

#[test]
fn a_row_opens_all_over_but_for_its_buttons() {
    let row = DirectoryRow::new("test/github", text("GitHub"))
        .description(text("读写仓库"))
        .open("sample.open")
        .actions(nodes![Switch::bare("test/github-on", text("GitHub"), true).press("sample.go")]);
    let mut rt = window(nodes![CatalogCard::new("test/catalog", text("连接器"), nodes![row])]);
    assert_eq!(
        (read(&rt, "test/catalog").role(), read(&rt, "test/github").role()),
        (A11yRole::List, A11yRole::ListItem)
    );
    let opens = read(&rt, &open_key("test/github"));
    assert_eq!(
        (opens.role(), opens.label(), opens.description()),
        (A11yRole::Button, Some("GitHub"), Some("读写仓库"))
    );
    assert_eq!(stops(&mut rt), ["test/github:open", "test/github-on"]);
    focus(&mut rt, "test/github-on");
    press_key(&mut rt, Key::Enter);
    let open = UiIntent::Command("sample.open");
    assert_eq!(sent(&mut rt), [GO], "the keyboard is on the switch");
    focus(&mut rt, &open_key("test/github"));
    press_key(&mut rt, Key::Enter);
    press_key(&mut rt, space());
    assert_eq!(sent(&mut rt), [open, open]);

    let [left, top, width, height] = element(&rt, "test/github").rect;
    press_point(&mut rt, left + 3.0, top + 3.0);
    press_point(&mut rt, left + width - 3.0, top + height - 3.0);
    assert_eq!(sent(&mut rt), [open, open], "from corner to corner");
    press_at(&mut rt, "test/github-on");
    assert_eq!(sent(&mut rt), [GO], "its switch is pressed by itself");
}

/// What a search finds can be thousands: a row is made once it comes into view, and is pressed and read as any other.
#[test]
fn of_five_thousand_things_to_pick_from_those_in_view_are_made() {
    const COUNT: usize = 4_999;
    let asked = Arc::new(AtomicUsize::new(0));
    let page = |count: usize| {
        let asked = Arc::clone(&asked);
        let rows = Rows::new(count, move |at| {
            asked.fetch_add(1, Ordering::Relaxed);
            let add = Button::new(format!("test/{at}:add"), text("安装")).press(choose("test/found", at));
            DirectoryRow::new(format!("test/{at}"), format!("第 {at} 个")).actions(nodes![add]).into()
        });
        let list = CatalogCard::of_rows("test/found", text("搜索结果"), rows);
        nodes![Stack::column("test/view").scrolls_at(520).child(list)]
    };
    let mut rt = window(page(COUNT));
    assert_eq!((read(&rt, "test/found").role(), read(&rt, "test/found").label()), (A11yRole::List, Some("搜索结果")));
    let asked = asked.load(Ordering::Relaxed);
    assert!((14..200).contains(&asked), "{asked} rows");
    let place = |rt: &Runtime<Window>, at: usize| element(rt, &format!("test/{at}")).rect;
    // Two beside each other, as wide as each other and in the order of the list.
    let [first, second, third] = [0, 1, 2].map(|at| place(&rt, at));
    assert_eq!((first[1], first[2], first[3]), (second[1], second[2], 64.0));
    assert!(second[0] >= first[0] + first[2] && third[1] >= first[1] + 64.0 && third[0] == first[0], "{third:?}");
    // The tree of the system counts places from 0.
    let row = read(&rt, "test/2");
    assert_eq!((row.role(), row.label(), row.position_in_set()), (A11yRole::ListItem, Some("第 2 个"), Some(2)));
    press_at(&mut rt, "test/2:add");
    assert_eq!(sent(&mut rt), [choose("test/found", 2)]);
    // One that is alone on the last line has its half of it.
    let mut rt = window(page(3));
    let [first, last] = [0, 2].map(|at| place(&rt, at));
    assert_eq!((last[0], last[2]), (first[0], first[2]));
    show(&mut rt, page(1));
    assert!(shown(&rt, "test/2").is_none() && shown(&rt, "test/0").is_some());
}

/// Where the room is short the name ends before its badges, on its one line, as in the released client: whether it could be
/// broken or not.
#[test]
fn the_name_of_a_row_gives_way_to_the_badges_after_it() {
    let shown = |name: &str| {
        let mark = StatusMark::new("test/wiki:status", Status::Error).label(text("连接失败"));
        let row = DirectoryRow::new("test/wiki", text(name)).badge(nodes![mark]);
        let rt = window(nodes![Stack::column("test/narrow").width(180).children(nodes![row])]);
        let words = rt.elements().into_iter().find(|info| info.text.as_deref() == Some(name));
        (words.expect("the name is drawn"), element(&rt, "test/wiki:status").rect, element(&rt, "test/wiki").rect)
    };
    let (short, ..) = shown("Wiki");
    assert!(!short.text_cut);
    for name in ["the-wiki-of-the-company-with-a-long-name", "TheWikiOfTheCompanyWithALongName"] {
        let (long, [mark, _, wide, _], [left, _, width, _]) = shown(name);
        let drawn = long.text_size.expect("it is a text")[0].max(long.rect[2]);
        assert!(drawn > 0.0 && long.rect[0] + drawn <= mark, "{name}: {drawn} from {} on, {mark}", long.rect[0]);
        assert_eq!((long.rect[3], long.text_cut), (short.rect[3], true), "{name}");
        assert!(mark + wide <= left + width, "the badge is in the row");
    }
}

#[test]
fn a_row_that_says_what_is_wrong_stands_out() {
    let ink = |is_in_trouble| {
        let row = DirectoryRow::new("test/wiki", text("Wiki")).description(text("未能启动"));
        let rt = window(nodes![row.in_trouble(is_in_trouble)]);
        let line = rt.elements().into_iter().find(|info| info.text.as_deref() == Some("未能启动"));
        line.and_then(|line| line.text_color)
    };
    assert_eq!([false, true].map(ink), [palette().text_muted, palette().text_secondary].map(|ink| Some(ink.color())));
}

#[test]
fn names_and_values_stand_side_by_side() {
    let mut rt = window(nodes![
        KeyValueCard::new("test/numbers").item(text("用时"), text("1 分")).item_with(
            text("成功"),
            text("12 / 14"),
            nodes![Badge::new("test/badge", text("好"))]
        ),
        KeyValueList::new("test/facts").item(text("内核"), text("2.6.7")).item(text("构建"), text("arm64")),
    ]);
    assert_eq!(words(&rt), ["用时", "1 分", "成功", "12 / 14", "好", "内核", "2.6.7", "构建", "arm64"]);
    let at = |rt: &Runtime<Window>, words: &str| {
        let found = rt.elements().into_iter().find(|info| info.text.as_deref() == Some(words));
        found.unwrap_or_else(|| panic!("{words}")).rect
    };
    let half = element(&rt, "test/numbers").rect;
    assert!(at(&rt, "成功")[0] > half[0] + half[2] / 2.0, "the second cell has the second half");
    let names = [at(&rt, "内核"), at(&rt, "构建")];
    let values = [at(&rt, "2.6.7"), at(&rt, "arm64")];
    assert_eq!((names[0][0], values[0][0]), (names[1][0], values[1][0]), "in two columns");
    assert!(values[0][0] > names[0][0] + names[0][2] && values[1][1] > values[0][1]);
    show(
        &mut rt,
        nodes![KeyValueCard::new("test/numbers").columns(1).item(text("甲"), text("1")).item(text("乙"), text("2"))],
    );
    assert_eq!(at(&rt, "甲")[0], at(&rt, "乙")[0], "one column");
}

// ── steps ───────────────────────────────────────────────────────────────────────────

#[test]
fn steps_are_folded_until_the_user_looks_at_them() {
    let steps = || {
        vec![
            ProcessStep::new(text("读取"), StepState::Done).code("main.rs").time(text("0.2 秒")),
            ProcessStep::new(text("运行"), StepState::Running).code("cargo test"),
            ProcessStep::new(text("整理"), StepState::Pending),
        ]
    };
    let row = |summary: &str| nodes![StepProcessRow::new("test/steps", text(summary), steps())];
    let mut rt = window(row("2 步"));
    let fold = fold_key("test/steps");
    let line = read(&rt, &fold);
    assert_eq!((line.role(), line.label(), line.is_expanded()), (A11yRole::Button, Some("2 步"), Some(false)));
    assert_eq!(labels_of(&rt, A11yRole::ListItem), Vec::<String>::new());
    press_at(&mut rt, &fold);
    assert_eq!(read(&rt, &fold).is_expanded(), Some(true));
    let read_steps = ["已完成: 读取 main.rs 0.2 秒", "进行中: 运行 cargo test", "等待中: 整理"];
    assert_eq!(labels_of(&rt, A11yRole::ListItem), read_steps);
    show(&mut rt, row("3 步"));
    assert_eq!(read(&rt, &fold).is_expanded(), Some(true), "it stays as the user left it");
    focus(&mut rt, &fold);
    press_key(&mut rt, space());
    assert_eq!(read(&rt, &fold).is_expanded(), Some(false));
    assert_eq!(sent(&mut rt), [], "the page has nothing to do with it");
}

#[test]
fn a_group_shows_its_nodes_unfolded_only() {
    let group = |key: &'static str| {
        CollapsibleGroup::new(key, text("诊断"))
            .note(text("本机"))
            .children(nodes![Button::new(format!("{key}-copy"), text("复制")).press("sample.go")])
    };
    let mut rt = window(nodes![group("test/folded"), group("test/open").open_at_first()]);
    assert_eq!(["test/folded-copy", "test/open-copy"].map(|key| shown(&rt, key).is_some()), [false, true]);
    press_at(&mut rt, &fold_key("test/folded"));
    press_at(&mut rt, &fold_key("test/open"));
    assert_eq!(["test/folded-copy", "test/open-copy"].map(|key| shown(&rt, key).is_some()), [true, false]);
    press_at(&mut rt, "test/folded-copy");
    assert_eq!(sent(&mut rt), [GO]);
}

// ── questions of the engine ─────────────────────────────────────────────────────────

const ANSWERS: [UiIntent; 3] =
    [UiIntent::Command("sample.deny"), UiIntent::Command("sample.once"), UiIntent::Command("sample.always")];

fn question() -> ApprovalDockCard {
    let target = "cargo test -p codepuppy-ui --locked --offline -- --nocapture and a very long name ".repeat(4);
    ApprovalDockCard::new("test/ask", text("运行命令"))
        .risk(Risk::High)
        .children(nodes![ApprovalTarget::new("test/target", target)])
        .deny("sample.deny")
        .allow_once("sample.once")
}

#[test]
fn a_question_has_its_answers_in_one_order_and_shows_the_whole_target() {
    let mut rt = window(nodes![question().allow_always("sample.always")]);
    let card = read(&rt, "test/ask");
    assert_eq!((card.role(), card.label(), card.is_modal()), (A11yRole::Region, Some("运行命令"), false));
    assert_eq!(read(&rt, "test/ask:risk").label(), Some("高风险"));
    let keys = ["test/ask:deny", "test/ask:allow-once", "test/ask:allow-always"];
    assert_eq!(stops(&mut rt), keys);
    keys.iter().for_each(|key| press_at(&mut rt, key));
    assert_eq!(sent(&mut rt), ANSWERS);
    let [_, _, width, height] = element(&rt, "test/ask").rect;
    let target =
        rt.elements().into_iter().find(|info| info.text.as_deref().is_some_and(|text| text.starts_with("cargo")));
    let target = target.expect("the target").rect;
    assert!(target[2] <= width && target[3] > 40.0 && target[3] < height, "on more than one line: {target:?}");

    show(&mut rt, nodes![question()]);
    assert!(shown(&rt, "test/ask:allow-always").is_none(), "what has to be asked every time");
}

#[test]
fn a_question_waits_for_the_answer_that_is_on_its_way() {
    let card = |pending| question().allow_always("sample.always").pending(pending);
    let mut rt = window(nodes![card(Pending::One(ApprovalDecision::AllowOnce))]);
    let state = |rt: &Runtime<Window>, part: &str| {
        let button = read(rt, &format!("test/ask:{part}"));
        (button.is_busy(), button.is_disabled())
    };
    assert_eq!(["deny", "allow-once", "allow-always"].map(|part| state(&rt, part).0), [false, true, false]);
    for part in ["deny", "allow-once", "allow-always"] {
        press_at(&mut rt, &format!("test/ask:{part}"));
    }
    assert_eq!(sent(&mut rt), []);
    show(&mut rt, nodes![card(Pending::All)]);
    press_at(&mut rt, "test/ask:deny");
    assert_eq!((sent(&mut rt), state(&rt, "deny").1), (vec![], true));
    show(&mut rt, nodes![card(Pending::None).hold(ApprovalDecision::AllowOnce, true)]);
    press_at(&mut rt, "test/ask:allow-once");
    press_at(&mut rt, "test/ask:deny");
    assert_eq!(sent(&mut rt), [ANSWERS[0]], "one that cannot be given yet");
}

#[test]
fn a_question_takes_the_keyboard_only_where_it_was_called_for() {
    let mut rt = window(nodes![TextField::new("test/draft", text("草稿"), String::new())]);
    focus(&mut rt, "test/draft");
    show(&mut rt, nodes![TextField::new("test/draft", text("草稿"), String::new()), question()]);
    assert_eq!(focused(&rt).as_deref(), Some("test/draft"), "the user goes on writing");
    let rt = window(nodes![question().first()]);
    assert_eq!(focused(&rt).as_deref(), Some("test/ask:allow-once"));
}

// ── pages ───────────────────────────────────────────────────────────────────────────

#[test]
fn a_page_says_where_it_is_and_leads_back() {
    let mut rt = window(nodes![
        PageScaffold::new("test/task", text("每日摘要"))
            .breadcrumb(nodes![Breadcrumb::new("test/path").to(text("自动化"), "sample.go").here(text("每日摘要"))])
            .actions(nodes![Button::primary("test/run", text("立即运行")).press("sample.run")])
            .children(nodes![Text::new("test/about", text("每天九点"))]),
    ]);
    assert_eq!((read(&rt, "test/path").role(), read(&rt, "test/path").label()), (A11yRole::Navigation, Some("位置")));
    assert_eq!(labels_of(&rt, A11yRole::Link), ["自动化"], "where one is leads nowhere");
    assert_eq!(words(&rt), ["自动化", "每日摘要", "立即运行", "每天九点"]);
    assert_eq!(stops(&mut rt), ["test/path#0", "test/run"]);
    press_at(&mut rt, "test/path#0");
    assert_eq!(sent(&mut rt), [GO]);
    let heading =
        rt.accessibility_tree().nodes.into_iter().map(|(_, node)| node).find(|node| node.role() == A11yRole::Heading);
    assert_eq!(heading.and_then(|node| node.level()), Some(0), "the first level");
    let run = element(&rt, "test/run").rect;
    assert!((run[0] + run[2] - (WINDOW.0 - 24.0)).abs() < 0.5, "the buttons are at the right: {run:?}");

    show(&mut rt, nodes![PageScaffold::new("test/general", text("通用")).centered()]);
    let [left, _, width, _] = element(&rt, "test/general").rect;
    assert_eq!((left, width), ((WINDOW.0 - 720.0) / 2.0, 720.0));
}
