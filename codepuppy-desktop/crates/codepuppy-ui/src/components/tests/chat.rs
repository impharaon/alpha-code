//! The page of a chat: where it stands while it grows and is read, and what stands in it.

use std::ops::Range;

use codepuppy_contracts::session::{
    AnsweredQuestion, ChangedRow, Excerpt, FileFate, LineChange, SentComment, StepFile,
};
use rune::clipboard;

use super::*;
use crate::theme::Tone;
use crate::{BrandName, approval_part_key};

const CHAT: &str = "test/chat";
const LOG: &str = "test/chat:log";
const JUMP: &str = "test/chat:log:jump";
const TEXT: &str = "test/text";
const ASK: &str = "test/ask";
const TURNS: &str = "test/turns";
const LATEST: &str = "sample.latest";

/// A window with a chat of many turns that gives its page only those around the one it was told.
struct Chat {
    id: &'static str,
    total: usize,
    around: Option<usize>,
    /// Lines of the last answer.
    lines: usize,
    is_first: bool,
    is_elsewhere: bool,
    /// The engine waits for an answer.
    is_asked: bool,
    told: Vec<UiIntent>,
    slots: NativeSlots,
}

impl Chat {
    fn turns(&self) -> Range<usize> {
        match self.around {
            Some(turn) => turn.saturating_sub(8)..(turn + 14).min(self.total),
            None => self.total.saturating_sub(14)..self.total,
        }
    }

    fn turn(&self, turn: usize) -> Node {
        let lines = if turn + 1 == self.total { self.lines } else { 1 + turn % 6 };
        let answer = vec!["一行回答。"; lines].join("\n\n");
        let question = QuestionBubble::new(format!("test/question-{turn}"), format!("第 {turn} 个问题"));
        let answer = Text::new(format!("test/answer-{turn}"), answer);
        Stack::column(turn_key(turn)).gap(16).children(nodes![question, answer]).into()
    }

    fn page(&self) -> Node {
        let composer = ComposerSurface::new(TEXT, text("输入消息"), "写到一半");
        if self.is_elsewhere {
            return Text::new("test/other", text("另一页")).into();
        }
        if self.is_first {
            return ChatPage::first(CHAT, text("我们要处理什么？")).composer(nodes![composer]).into();
        }
        let turns = self.turns();
        let ask = || ApprovalDockCard::new(ASK, text("运行命令")).deny(GO).allow_once(GO).first().into();
        ChatPage::chat(CHAT, self.id, text("对话记录"))
            .cards(self.is_asked.then(ask).into_iter().collect())
            .more(turns.start > 0, turns.end < self.total)
            .around(TURNS)
            .latest(LATEST)
            .newest(Some(turn_key(self.total - 1)))
            .turns(turns.map(|turn| self.turn(turn)).collect())
            .composer(nodes![composer])
            .into()
    }

    fn take(&mut self, intent: UiIntent) {
        self.told.push(intent);
        match intent {
            UiIntent::Choose { listbox: TURNS, index } => self.around = Some(self.turns().start + index),
            UiIntent::Command(LATEST) => self.around = None,
            _ => {}
        }
    }
}

fn turn_key(turn: usize) -> String {
    format!("test/turn-{turn}")
}

fn chat_view(chat: &Chat, cx: &mut Cx<Chat>) -> El {
    let theme = DesktopTheme::for_env(ThemeChoice::Light, cx.env(), 14);
    let catalog = I18nCatalog::new(Locale::ZhCn);
    let parts = WindowParts { selected: None, slots: Some(&chat.slots) };
    let context = RenderContext { catalog: &catalog, theme: &theme };
    let page = chat.page();
    assert_eq!(page.validate(), Ok(()));
    let shown = render_node_in(&page, context, parts, Chat::take);
    theme.dress(cx);
    rune::el().w_full().h_full().child(shown).child(overlay_layer())
}

fn chat(total: usize) -> Runtime<Chat> {
    let (told, slots) = (Vec::new(), NativeSlots::default());
    let [is_first, is_elsewhere, is_asked] = [false; 3];
    let chat = Chat { id: "one", total, around: None, lines: 3, is_first, is_elsewhere, is_asked, told, slots };
    let mut rt = Runtime::new(chat, chat_view, WINDOW, Env::new(false, 2.0));
    let [family, features] = PINGFANG;
    rt.set_family_features(family, features);
    rt.set_wheel_glide(false);
    rest(&mut rt);
    rt
}

/// A second, in which a page that glides arrives. `settle_all` would take one to its end that was scrolled up.
fn rest(rt: &mut Runtime<Chat>) {
    (0..60).for_each(|_| _ = rt.frame(1.0 / 60.0));
}

fn change(rt: &mut Runtime<Chat>, change: impl FnOnce(&mut Chat)) {
    rt.update(|chat: &mut Chat, _| change(chat));
    rest(rt);
}

fn place(rt: &Runtime<Chat>, key: &str) -> Option<[f32; 4]> {
    rt.elements().into_iter().find(|info| info.key.as_deref() == Some(key)).map(|info| info.rect)
}

/// The turn that is first in the messages, and where it stands.
fn first_shown(rt: &Runtime<Chat>) -> (usize, f32) {
    let [_, top, ..] = place(rt, LOG).expect("the messages");
    let turn = rt.state.turns().find_map(|turn| {
        let [_, y, _, height] = place(rt, &turn_key(turn))?;
        (y + height > top + 1.0).then_some((turn, y))
    });
    turn.expect("a turn in view")
}

/// How far the end of the last turn is over the lower edge of the messages.
fn over_the_end(rt: &Runtime<Chat>) -> f32 {
    let [_, top, _, height] = place(rt, LOG).expect("the messages");
    let [_, y, _, turn] = place(rt, &turn_key(rt.state.total - 1)).expect("the last turn");
    top + height - y - turn
}

/// Turns the wheel over the messages: up with positive points.
fn wheel(rt: &mut Runtime<Chat>, points: f32) {
    let [x, y, width, height] = place(rt, LOG).expect("the messages");
    rt.wheel(x + width / 2.0, y + height / 2.0, points);
    (0..3).for_each(|_| _ = rt.frame(1.0 / 60.0));
}

fn press(rt: &mut Runtime<Chat>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} not drawn"));
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rest(rt);
}

fn assert_near(is: f32, should: f32, what: &str) {
    assert!((is - should).abs() < 1.0, "{what}: {is} instead of {should}");
}

#[test]
fn a_chat_opens_at_its_end_and_follows_what_is_written_there() {
    let mut rt = chat(60);
    assert_near(over_the_end(&rt), 56.0, "the last turn stands over the end");
    assert!(place(&rt, JUMP).is_none());
    for lines in [6, 14, 40] {
        change(&mut rt, |chat| chat.lines = lines);
        assert_near(over_the_end(&rt), 56.0, "it still does");
    }
    assert_eq!(rt.state.told, [], "nothing to ask for");
}

#[test]
fn a_reader_who_went_up_stays_where_he_is_until_he_goes_to_the_end() {
    let mut rt = chat(60);
    wheel(&mut rt, 300.0);
    assert!(place(&rt, JUMP).is_some(), "a way back");
    let before = first_shown(&rt);
    for lines in [8, 30] {
        change(&mut rt, |chat| chat.lines = lines);
        assert_eq!(first_shown(&rt).0, before.0);
        assert_near(first_shown(&rt).1, before.1, "the answer grows under him");
    }
    press(&mut rt, JUMP);
    assert_near(over_the_end(&rt), 56.0, "at the end again");
    assert!(place(&rt, JUMP).is_none());
    change(&mut rt, |chat| chat.lines = 50);
    assert_near(over_the_end(&rt), 56.0, "and it follows");

    wheel(&mut rt, 30.0);
    assert_near(over_the_end(&rt), 26.0, "a little over the end");
    assert!(place(&rt, JUMP).is_none(), "is not away");
    change(&mut rt, |chat| chat.lines = 60);
    assert_near(over_the_end(&rt), 56.0, "is at the end");
}

#[test]
fn a_long_chat_goes_by_without_a_jump_up_to_its_first_turn_and_back() {
    let mut rt = chat(80);
    let mut steps = 0;
    while first_shown(&rt) != (0, 28.0) {
        let (turn, before) = first_shown(&rt);
        wheel(&mut rt, 120.0);
        let Some([_, after, ..]) = place(&rt, &turn_key(turn)) else { panic!("turn {turn} went away") };
        let (first, y) = first_shown(&rt);
        assert!((after - before - 120.0).abs() < 1.0 || (first, y) == (0, 28.0), "{turn}: {before} to {after}");
        steps += 1;
        assert!(steps < 2000, "stuck at {first}");
    }
    assert!(rt.state.around.is_some() && rt.state.told.len() < steps / 3, "{} asked", rt.state.told.len());

    while place(&rt, JUMP).is_some() {
        let (turn, before) = first_shown(&rt);
        wheel(&mut rt, -120.0);
        let is_end = place(&rt, JUMP).is_none();
        let after = place(&rt, &turn_key(turn)).map(|[_, y, ..]| y);
        assert!(
            is_end || after.is_none_or(|after| (before - after - 120.0).abs() < 1.0),
            "{turn}: {before} to {after:?}"
        );
        steps += 1;
        assert!(steps < 4000, "stuck at {turn}");
    }
    assert_eq!((rt.state.around, rt.state.told.last()), (None, Some(&UiIntent::Command(LATEST))));
    wheel(&mut rt, -400.0);
    assert_near(over_the_end(&rt), 56.0, "at the end");
}

#[test]
fn a_chat_is_found_where_it_was_left_and_another_one_at_its_end() {
    let mut rt = chat(60);
    wheel(&mut rt, 700.0);
    let left = first_shown(&rt);
    change(&mut rt, |chat| chat.is_elsewhere = true);
    assert!(place(&rt, LOG).is_none());
    change(&mut rt, |chat| chat.is_elsewhere = false);
    assert_eq!(first_shown(&rt).0, left.0);
    assert_near(first_shown(&rt).1, left.1, "as it was left");
    assert!(place(&rt, JUMP).is_some());

    change(&mut rt, |chat| (chat.id, chat.around) = ("two", None));
    assert_near(over_the_end(&rt), 56.0, "another chat begins at its end");
    assert!(place(&rt, JUMP).is_none());
}

#[test]
fn a_new_question_goes_to_the_end() {
    let mut rt = chat(60);
    wheel(&mut rt, 900.0);
    assert!(place(&rt, JUMP).is_some());
    change(&mut rt, |chat| chat.total += 1);
    assert_near(over_the_end(&rt), 56.0, "the question is seen");
    assert!(place(&rt, JUMP).is_none());
}

#[test]
fn the_composer_stays_when_the_first_page_becomes_a_chat() {
    let mut rt = chat(1);
    change(&mut rt, |chat| chat.is_first = true);
    let heading = rt.accessibility_tree().nodes.into_iter().find(|(_, node)| node.role() == A11yRole::Heading);
    let heading = heading.map(|(_, node)| node).expect("the greeting");
    assert_eq!((heading.label(), heading.level()), (Some("我们要处理什么？"), Some(0)), "the first level");
    rt.update(|_: &mut Chat, tx| tx.focus(TEXT, true));
    rest(&mut rt);
    let has_focus = |rt: &Runtime<Chat>| {
        let focused = rt.elements().into_iter().find(|info| info.focused);
        focused.and_then(|info| info.key)
    };
    assert_eq!(has_focus(&rt).as_deref(), Some(TEXT));
    let [_, before, ..] = place(&rt, TEXT).expect("the text");
    change(&mut rt, |chat| chat.is_first = false);
    let [_, after, ..] = place(&rt, TEXT).expect("the text");
    assert!(after > before + 200.0, "it went down");
    assert_eq!(has_focus(&rt).as_deref(), Some(TEXT), "with the keyboard");
    let log = rt.accessibility_tree().nodes.into_iter().find(|(_, node)| node.author_id() == Some(LOG));
    let log = log.map(|(_, node)| node).expect("the messages");
    assert_eq!((log.role(), log.label()), (A11yRole::Log, Some("对话记录")));
}

#[test]
fn a_card_stands_over_the_composer_with_the_whole_of_its_shadow() {
    let mut rt = chat(3);
    change(&mut rt, |chat| chat.is_asked = true);
    let places = [ASK, "test/chat:cards", "test/text:place"].map(|key| place(&rt, key).expect("it is drawn"));
    let [ask, scrolls, composer] = places.map(|[x, y, width, height]| [x, y, x + width, y + height]);
    let room = [ask[0] - scrolls[0], ask[1] - scrolls[1], scrolls[2] - ask[2], scrolls[3] - ask[3]];
    assert!(room.iter().all(|room| *room >= 8.0), "what scrolls cuts it off: {room:?}");
    assert_near(composer[1] - ask[3], 8.0, "over the composer");
    assert_near(ask[0], composer[0], "as wide as it");
    let focused = rt.elements().into_iter().find(|info| info.focused).and_then(|info| info.key);
    assert_eq!(focused, Some(approval_part_key(ASK, "allow-once")), "the keyboard is on the usual answer");
}

fn step(key: &'static str, verb: &str, object: &str) -> TurnStep {
    TurnStep::new(key).icon(StepIcon::Read).verb(text(verb)).object(object)
}

fn handled(steps: Vec<Node>) -> TurnSteps {
    TurnSteps::new("test/steps", text("已处理 3 步")).failed(text("1 步没成功")).steps(steps)
}

#[test]
fn the_steps_of_a_turn_open_from_one_line_and_each_step_to_what_there_is_to_know() {
    let ran = StepDetail::Command { line: text("bun test"), wrote: "3 pass\n1 fail".into() };
    let output = vec![ran, StepDetail::Error("exited with code 1".into())];
    let failed =
        step("test/run", "运行", "bun  test\n--all").state(TurnStepState::Failed).end(vec![text("没成功").into()]);
    let group = step("test/group", "读取 2 个文件", "")
        .steps(nodes![step("test/a", "读取", "a.ts"), step("test/b", "读取", "b.ts")]);
    let steps = nodes![group, failed.detail(output), step("test/plain", "搜索", "")];
    let mut rt = window(nodes![handled(steps)]);
    let line = read(&rt, "test/steps");
    assert_eq!((line.role(), line.label()), (A11yRole::Button, Some("已处理 3 步 1 步没成功")));
    assert_eq!((line.is_expanded(), shown(&rt, "test/run").is_none()), (Some(false), true));

    assert_eq!(stops(&mut rt), ["test/steps"]);
    focus(&mut rt, "test/steps");
    press_key(&mut rt, Key::Enter);
    assert_eq!(read(&rt, "test/steps").is_expanded(), Some(true));
    let run = read(&rt, "test/run");
    assert_eq!((run.label(), run.is_expanded()), (Some("运行 bun test --all 没成功"), Some(false)));
    assert!(read(&rt, "test/plain").is_expanded().is_none(), "nothing behind it");
    assert_eq!(stops(&mut rt), ["test/group", "test/run", "test/steps"], "from the line on");

    press_at(&mut rt, "test/run");
    press_at(&mut rt, "test/group");
    let words: Vec<_> = rt.elements().into_iter().filter_map(|info| info.text).collect();
    for shown in ["$ bun test\n3 pass\n1 fail", "exited with code 1", "a.ts", "b.ts"] {
        assert!(words.iter().any(|words| words == shown), "{shown} in {words:?}");
    }
    press_at(&mut rt, "test/steps");
    assert!(shown(&rt, "test/run").is_none());
    press_at(&mut rt, "test/steps");
    assert_eq!(read(&rt, "test/run").is_expanded(), Some(true), "as they were left");
    assert_eq!(sent(&mut rt), []);
}

/// What is too long shows its beginning, says so and has the rest behind a button; an error can be copied.
#[test]
fn a_long_output_shows_the_rest_when_it_is_asked_for() {
    let long = |is_cut| Excerpt { all: "第一行\n第二行\n第三行".into(), first: "第一行".len(), is_cut };
    let details = |is_cut| vec![StepDetail::Command { line: text("ls"), wrote: long(is_cut) }];
    let words = |rt: &Runtime<Window>| rt.elements().into_iter().filter_map(|info| info.text).collect::<Vec<_>>();
    let has = |rt: &Runtime<Window>, wanted: &str| words(rt).iter().any(|words| words == wanted);
    for is_cut in [false, true] {
        let mut rt = window(nodes![handled(nodes![step("test/run", "运行", "ls").detail(details(is_cut))])]);
        press_at(&mut rt, "test/steps");
        press_at(&mut rt, "test/run");
        assert!(has(&rt, "$ ls\n第一行") && has(&rt, "内容过长，已截断展示"), "{:?}", words(&rt));
        assert_eq!(read(&rt, "test/run:detail-0:all").label(), Some("显示更多"));
        press_at(&mut rt, "test/run:detail-0:all");
        assert!(has(&rt, "$ ls\n第一行\n第二行\n第三行") && shown(&rt, "test/run:detail-0:all").is_none());
        assert_eq!(has(&rt, "内容过长，已截断展示"), is_cut, "there was more than anybody kept");
    }
    let failed = step("test/run", "读取", "a.ts").detail(vec![StepDetail::Error("File not found: a.ts".into())]);
    let mut rt = window(nodes![handled(nodes![failed])]);
    press_at(&mut rt, "test/steps");
    press_at(&mut rt, "test/run");
    assert!(has(&rt, "工具执行失败") && has(&rt, "File not found: a.ts"));
    assert_eq!(read(&rt, "test/run:detail-0:copy").label(), Some("复制错误信息"));
}

/// What was changed stands line by line with the numbers beside it. Of very many lines only those in view are made.
#[test]
fn a_change_shows_its_lines_and_files_what_became_of_them() {
    let line = |number: u32| {
        let change = if number == 2 { LineChange::Added } else { LineChange::Same };
        let old = (number != 2).then_some(number);
        ChangedRow::Line { change, old, new: Some(number), text: format!("line {number}").into() }
    };
    let rows = |count: u32, first| Excerpt { all: (1..=count).map(line).collect(), first, is_cut: false };
    let words = |rt: &Runtime<Window>| rt.elements().into_iter().filter_map(|info| info.text).collect::<Vec<_>>();
    let open = |details: Vec<StepDetail>| {
        let step = step("test/run", "编辑", "a.ts").changed(Some((3, 1))).detail(details);
        let mut rt = window(nodes![handled(nodes![step])]);
        press_at(&mut rt, "test/steps");
        assert_eq!(read(&rt, "test/run").label(), Some("编辑 a.ts +3 −1"));
        press_at(&mut rt, "test/run");
        rt
    };
    let mut rt = open(vec![StepDetail::Change(rows(1_000, 3))]);
    let shown: Vec<_> = words(&rt).into_iter().filter(|words| words.starts_with("line ")).collect();
    assert_eq!(shown, ["line 1", "line 2", "line 3"]);
    assert!(words(&rt).iter().any(|words| words == "+"));
    press_at(&mut rt, "test/run:detail-0:all");
    let made = words(&rt).into_iter().filter(|words| words.starts_with("line ")).count();
    assert!((10..200).contains(&made), "{made}");

    let file = |path: &str, fate| StepFile { path: path.to_owned(), fate };
    let files = [file("src/new.ts", Some((FileFate::Added, 5, 0))), file("old.ts", Some((FileFate::Deleted, 0, 2)))];
    let written = StepDetail::Written { path: text("doc/a.md"), text: "# A".into(), lines: 1 };
    let rt = open(vec![StepDetail::Files(Excerpt { all: files.into(), first: 2, is_cut: false }), written]);
    for wanted in ["src/new.ts", "新增", "+5", "old.ts", "删除", "−2", "doc/a.md", "写入", "# A", "全文 1 行"]
    {
        assert!(words(&rt).iter().any(|words| words == wanted), "{wanted} in {:?}", words(&rt));
    }
}

/// What the user chose is told apart also for who does not see it.
#[test]
fn an_answered_question_shows_its_options_and_which_were_chosen() {
    let asked = AnsweredQuestion {
        question: text("哪一天？"),
        options: vec![(text("周一"), false), (text("周五"), true)],
        own: vec![text("晚上也行")],
    };
    let step = step("test/run", "问了你", "哪一天？").detail(vec![StepDetail::Answers([asked].into())]);
    let mut rt = window(nodes![handled(nodes![step])]);
    press_at(&mut rt, "test/steps");
    press_at(&mut rt, "test/run");
    for words in ["哪一天？", "周一", "周五", "晚上也行"] {
        assert!(rt.elements().iter().any(|info| info.text.as_deref() == Some(words)), "{words}");
    }
    let is_said = |words: &str| rt.elements().iter().any(|info| info.label.as_deref() == Some(words));
    assert!(is_said("你选了 周五") && is_said("你选了 晚上也行") && !is_said("你选了 周一"));
}

#[test]
fn a_picture_shows_two_lines_of_its_description_and_what_else_is_known_when_asked() {
    let (card, long) = ("test/picture", "一只在雨里奔跑的橘猫，背后是傍晚的霓虹灯街道，".repeat(8));
    let picture = Picture { width: 2, height: 1, rgba: vec![255; 8].into() };
    let button = Button::new("test/save", text("另存为…")).sm().press(GO);
    let shown_place = PictureTray::Shown { picture, name: text("查看图片：橘猫").into(), press: GO };
    let details = vec![(text("文件").into(), text("assets/cat.png").into())];
    let node = PictureCard::new(card, text("生成图片"), long.clone()).place(shown_place);
    let node = node.measures(Some(text("1024 × 768"))).actions(nodes![button]).details(details);
    let mut rt = window(nodes![node]);
    let words = |rt: &Runtime<_>| rt.elements().into_iter().filter_map(|info| info.text).collect::<Vec<String>>();
    let says = |rt: &Runtime<_>, part: &str| words(rt).iter().any(|words| words == part);
    let place = read(&rt, "test/picture:picture");
    assert_eq!((place.role(), place.label()), (A11yRole::Button, Some("查看图片：橘猫")));
    assert!(says(&rt, "1024 × 768") && !says(&rt, "assets/cat.png") && !says(&rt, &long), "{:?}", words(&rt));
    assert!(words(&rt).iter().any(|words| words.starts_with("一只在雨里") && words.ends_with('…')), "{:?}", words(&rt));

    press_at(&mut rt, "test/picture:prompt");
    press_at(&mut rt, "test/picture:details");
    assert!(says(&rt, &long) && says(&rt, "assets/cat.png"), "{:?}", words(&rt));
    assert_eq!(sent(&mut rt), []);
    press_at(&mut rt, "test/picture:picture");
    press_at(&mut rt, "test/save");
    assert_eq!(sent(&mut rt), [GO, GO]);

    // A short description has nothing to unfold, and one that is made says since when.
    let made = PictureCard::new(card, text("生成图片"), "橘猫").state(PictureSign::Live, text("正在生成"));
    show(&mut rt, nodes![made.since(Some(1)).place(PictureTray::Empty(None)).hint(text("好了会显示在这里"))]);
    assert!(says(&rt, "橘猫") && says(&rt, "正在生成") && says(&rt, "好了会显示在这里"), "{:?}", words(&rt));
    let gone = ["test/picture:prompt", "test/picture:details", "test/picture:picture"];
    assert!(gone.iter().all(|key| shown(&rt, key).is_none()));
}

#[test]
fn a_page_that_keeps_a_step_open_is_told_of_a_press() {
    let kept = |is_open| {
        let step = step("test/run", "运行", "bun test").detail(vec![StepDetail::Output(text("$ bun test"))]);
        nodes![handled(nodes![step.open(is_open, GO)])]
    };
    let mut rt = window(kept(false));
    press_at(&mut rt, "test/steps");
    press_at(&mut rt, "test/run");
    assert_eq!((sent(&mut rt), read(&rt, "test/run").is_expanded()), (vec![GO], Some(false)));
    show(&mut rt, kept(true));
    assert_eq!(read(&rt, "test/run").is_expanded(), Some(true));
}

#[test]
fn a_running_turn_shows_what_is_done_now_and_folds_when_the_answer_begins() {
    let done = ["test/s0", "test/s1", "test/s2", "test/s3"].map(|key| step(key, "读取", key));
    let now = step("test/now", "运行", "bun test").state(TurnStepState::Running).end(vec![text("运行中").into()]);
    let steps = || done.iter().cloned().map(Node::from).chain([now.clone().into()]).collect::<Vec<_>>();
    let running = |is_answering| {
        let (words, step) = (text("正在运行命令").into(), Some(text("第 5 步").into()));
        let now = StepsNow::Doing { words, object: None, step };
        let turn = TurnSteps::new("test/steps", text("已处理 5 步")).running(now, text("正在生成"));
        turn.answering(is_answering).steps(steps())
    };
    let mut rt = window(nodes![running(false)]);
    assert_eq!(read(&rt, "test/steps").label(), Some("正在运行命令 第 5 步"));
    let status = read(&rt, "test/steps:status");
    assert_eq!((status.role(), status.label()), (A11yRole::Status, Some("正在生成")));
    let is_shown = |rt: &Runtime<Window>| {
        ["test/s0", "test/s1", "test/s2", "test/s3", "test/now"].map(|key| shown(rt, key).is_some())
    };
    assert_eq!(is_shown(&rt), [false, false, true, true, true]);
    assert_eq!(read(&rt, "test/steps:all").label(), Some("前面还有 2 步"));
    press_at(&mut rt, "test/steps:all");
    assert_eq!((is_shown(&rt), shown(&rt, "test/steps:all").is_none()), ([true; 5], true));

    show(&mut rt, nodes![running(true)]);
    let line = read(&rt, "test/steps");
    assert_eq!((line.is_expanded(), line.label(), is_shown(&rt)), (Some(false), Some("已处理 5 步"), [false; 5]));
}

/// The first steps leave the list while the user is on a later one, with the keyboard or the pointer.
#[test]
fn the_user_stays_on_a_step_while_the_list_moves_on() {
    let running = |count: usize| {
        let steps = ["test/s0", "test/s1", "test/s2", "test/s3"][..count].iter().map(|key| {
            let read = step(key, "读取", key).detail(vec![StepDetail::Output(text("内容"))]);
            read.into()
        });
        let now = StepsNow::Doing { words: text("正在读取").into(), object: None, step: None };
        TurnSteps::new("test/steps", text("已处理")).running(now, text("正在生成")).steps(steps.collect())
    };
    let mut rt = window(nodes![running(3)]);
    focus(&mut rt, "test/s2");
    let (x, y) = rt.find("test/s2").unwrap();
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    show(&mut rt, nodes![running(4)]);
    assert!(shown(&rt, "test/s1").is_none(), "the list is one further");
    assert_eq!(focused(&rt).as_deref(), Some("test/s2"));
    let (x, y) = rt.find("test/s2").unwrap();
    rt.pointer_move(x, y);
    rt.pointer_up(x, y);
    settle(&mut rt);
    assert_eq!(read(&rt, "test/s2").is_expanded(), Some(true));
}

#[test]
fn a_turn_that_waits_for_the_user_says_so_also_when_it_is_folded() {
    let now =
        StepsNow::Waiting { words: text("等待你的决定").into(), hint: text("到审批窗口里选择").into() };
    let waits = step("test/now", "运行", "bun test").state(TurnStepState::Waiting);
    let steps = TurnSteps::new("test/steps", text("已处理 1 步")).running(now, text("等待你的决定"));
    let mut rt = window(nodes![steps.steps(nodes![waits])]);
    for is_open in [true, false] {
        let line = read(&rt, "test/steps");
        assert_eq!((line.label(), line.is_expanded()), (Some("等待你的决定 到审批窗口里选择"), Some(is_open)));
        press_at(&mut rt, "test/steps");
    }
}

#[test]
fn a_question_is_copied_and_edited_from_the_line_that_shows_under_the_pointer() {
    let question = QuestionBubble::new("test/question", "把计划表\n加上状态").meta(text("自动 · 14:32"));
    let mut rt = window(nodes![question.edit("test/edit", text("编辑重发"), GO)]);
    let clipboard = clipboard::memory();
    rt.use_clipboard(&clipboard);
    assert_eq!(read(&rt, "test/question").role(), A11yRole::Article);
    assert_eq!(stops(&mut rt), ["test/question:copy", "test/edit"]);
    press_at(&mut rt, "test/question:copy");
    assert_eq!(clipboard.text().as_deref().map(String::as_str), Some("把计划表\n加上状态"));
    press_at(&mut rt, "test/edit");
    assert_eq!(sent(&mut rt), [GO]);
}

/// A picture stands before the other files, whole and never larger than it is; of one alone more is seen.
#[test]
fn the_pictures_of_a_question_are_seen_whole() {
    let attached = |at: usize, place, size: (u32, u32)| {
        let attached = AttachedPicture::new(format!("test/picture-{at}"), "首页.png").place(place);
        let attached = attached.picture(picture(size.0, size.1), size);
        Node::from(attached.open(format!("test/open-{at}"), text("看大图：首页.png"), ("test/large", at)))
    };
    let question = |pictures| {
        let file = AttachmentChip::new("test/file", "说明.pdf").sent();
        nodes![QuestionBubble::new("test/question", "看一下").pictures(pictures).files(nodes![file])]
    };
    let size = |rt: &Runtime<Window>, at: usize| {
        let [.., width, height] = element(rt, &format!("test/open-{at}")).rect;
        (width - 2.0, height - 2.0)
    };
    let mut rt = window(question(vec![attached(0, PicturePlace::Alone, (1600, 800))]));
    assert_eq!(size(&rt, 0), (240.0, 120.0));
    let [_, top, _, height] = element(&rt, "test/open-0").rect;
    assert!(element(&rt, "test/file").rect[1] >= top + height + 6.0, "the other files are under it");

    let several = [(1600, 800), (300, 1200), (40, 24)];
    let several = several.into_iter().enumerate().map(|(at, size)| attached(at, PicturePlace::Among, size));
    show(&mut rt, question(several.collect()));
    assert_eq!([0, 1, 2].map(|at| size(&rt, at)), [(104.0, 52.0), (26.0, 104.0), (40.0, 24.0)]);
    press_at(&mut rt, "test/open-1");
    assert_eq!(sent(&mut rt), [choose("test/large", 1)]);
}

/// What became of a file stands on it, with what helps.
#[test]
fn a_file_of_a_question_says_what_became_of_it() {
    let file = |file: AttachmentChip| nodes![QuestionBubble::new("test/question", "看一下").files(nodes![file.sent()])];
    let new = || AttachmentChip::new("test/file", "说明.pdf").size(Some(text("48 KB")));
    let mut rt = window(file(new().mark(Some(Tone::Success)).detail(text("已读取"))));
    assert_eq!(read(&rt, "test/file").description(), Some("已读取 · 48 KB"));
    let words = |rt: &Runtime<Window>| {
        let words = rt.elements().into_iter().filter_map(|info| info.text.map(|text| text.to_string()));
        words.filter(|words| ["已读取", "·", "48 KB", "重新读取"].contains(&words.as_str())).collect::<Vec<_>>()
    };
    assert_eq!(words(&rt), ["已读取", "·", "48 KB"], "what became of it comes first");
    let under_its_name = |rt: &Runtime<Window>, words: &str| {
        let shown = rt.elements();
        let top = |words: &str| shown.iter().find(|info| info.text.as_deref() == Some(words)).unwrap().rect[1];
        top(words) - top("说明.pdf")
    };
    let one_line = under_its_name(&rt, "已读取");

    let failed = |why| new().state(AttachmentState::Failed).mark(Some(Tone::Danger)).detail(text(why));
    let long = "读取失败：本机读取工具没有启动，重新打开后再试一次，或者换一种格式";
    show(&mut rt, file(failed(long)));
    let several = under_its_name(&rt, long);
    assert!((several - one_line).abs() < 1.0, "{several} {one_line}: the mark stands before them, not over them");

    show(&mut rt, file(failed("读取失败").size(None).way("test/again", text("重新读取"), GO)));
    assert_eq!(read(&rt, "test/again").label(), Some("重新读取 说明.pdf"), "which file is read again");
    focus(&mut rt, "test/again");
    press_key(&mut rt, Key::Enter);
    press_at(&mut rt, "test/again");
    assert_eq!(sent(&mut rt), [GO, GO]);
}

/// A question that called something says what and what was said to it. What was made of that shows once its line is
/// pressed, and one that has nothing more to show is no button.
#[test]
fn a_question_says_what_it_called_and_opens_to_what_was_made_of_it() {
    let call = |look, name: &str, said: &str| Some(QuestionCall { look, name: name.to_owned(), said: said.to_owned() });
    let question = |key: &'static str, made: &str, call| QuestionBubble::new(key, made).call(call);
    let mut rt = window(nodes![
        question("test/ran", "Deploy the site:\nto staging", call(CallLook::Command, "deploy", "to\nstaging")),
        question("test/skill", "", call(CallLook::Skill, "pdf", "")),
        question("test/prompt", "Ask", call(CallLook::Connector, "docs:ask", "")),
    ]);
    let clipboard = clipboard::memory();
    rt.use_clipboard(&clipboard);
    let heard = |rt: &Runtime<_>, key: &str| {
        let line = read(rt, key);
        (line.role(), line.label().map(str::to_owned), line.is_expanded())
    };
    let words = |words: &str| Some(words.to_owned());
    let ran = |is_open| (A11yRole::Button, words("运行命令 · deploy to staging, 查看展开提示词"), Some(is_open));
    assert_eq!(heard(&rt, "test/ran:call"), ran(false));
    assert_eq!(heard(&rt, "test/skill:call"), (A11yRole::Group, words("运行技能 · pdf"), None));
    assert_eq!(
        heard(&rt, "test/prompt:call"),
        (A11yRole::Button, words("MCP · docs:ask, 查看展开提示词"), Some(false))
    );
    let shows = |rt: &Runtime<_>| rt.elements().iter().any(|info| info.key.as_deref() == Some("test/ran:body"));
    assert!(!shows(&rt));
    press_at(&mut rt, "test/ran:call");
    assert!(shows(&rt) && heard(&rt, "test/ran:call") == ran(true));
    press_at(&mut rt, "test/ran:copy");
    assert_eq!(clipboard.text().as_deref().map(String::as_str), Some("Deploy the site:\nto staging"));
    press_at(&mut rt, "test/ran:call");
    assert!(!shows(&rt));
}

/// The comments that went with a question are there as they were written, and are copied with it.
#[test]
fn a_question_says_what_was_written_on_lines_of_the_changes() {
    let card = |at: u32, line: &str, note: &str| {
        let comment = SentComment {
            path: "src/deep/a.ts".to_owned(),
            line: at,
            text: line.to_owned(),
            note: note.to_owned(),
            is_outdated: at == 7,
        };
        CommentCard::new(format!("test/comment-{at}"), comment)
    };
    let cards = || nodes![card(42, "  const s = `x`;", "第一行\n第二行"), card(7, "", "为什么？")];
    let question = |words: &str| {
        QuestionBubble::new("test/question", words).comments(text("2 条审查评论"), cards()).meta(text("14:32"))
    };
    let mut rt = window(nodes![question("看一下")]);
    let list = read(&rt, "test/question:comments");
    assert_eq!((list.role(), list.label()), (A11yRole::List, Some("2 条审查评论")));
    let [first, second] = ["test/comment-42", "test/comment-7"].map(|key| read(&rt, key));
    assert_eq!(
        (first.role(), first.label(), first.description()),
        (A11yRole::ListItem, Some("src/deep/a.ts:42"), None)
    );
    assert_eq!((second.label(), second.description()), (Some("src/deep/a.ts:7"), Some("旧版本")));
    let shown: Vec<String> = rt.elements().iter().filter_map(|info| info.text.as_deref().map(str::to_owned)).collect();
    for words in ["a.ts:42", "const s = `x`;", "第一行\n第二行", "a.ts:7", "旧版本", "为什么？", "看一下"]
    {
        assert!(shown.iter().any(|text| text == words), "{words}: {shown:?}");
    }

    let clipboard = clipboard::memory();
    rt.use_clipboard(&clipboard);
    let comments = "src/deep/a.ts:42\n第一行\n第二行\n\nsrc/deep/a.ts:7\n为什么？";
    for (words, copied) in [("看一下", format!("看一下\n\n{comments}")), ("", comments.to_owned())] {
        show(&mut rt, nodes![question(words)]);
        press_at(&mut rt, "test/question:copy");
        assert_eq!(clipboard.text().as_deref(), Some(&copied));
    }
}

/// `cards/hub-install-card.tsx` of the released client: a reader hears what was done with which extension and how it
/// is now, and the buttons on it are pressed from the keyboard too.
#[test]
fn an_extension_the_assistant_installed_says_how_it_is_and_what_can_be_done() {
    let key = |part: &str| format!("test/installed{part}");
    let state = StatusMark::new(key("/state"), Status::Warning).label(text("需要登录")).pill();
    let card = ExtensionCard::new(key(""), IconName::Package, text("安装扩展"), "GitHub")
        .about(text("连接器 · 12 个工具"))
        .meta(nodes![StatusMark::new(key("/dot"), Status::Warning).label(text("需要登录")).only()])
        .lead(nodes![Glyph::new(key("/mark"), BrandName::Github).framed(LogoSize::Small)])
        .state(nodes![state])
        .actions(nodes![
            Button::new(key("/help"), text("登录")).xs().press(GO),
            Button::ghost(key("/show"), text("在定制中心查看")).xs().press("sample.open"),
        ]);
    let asks = ExtensionCard::new("test/asks", IconName::Package, text("安装扩展"), "GitHub");
    let asks = asks.title(text("等待你允许安装『GitHub』")).lines(vec![text("来源：定制中心").into()]);
    let mut rt = window(nodes![card, asks]);
    let heard = |rt: &Runtime<Window>, key: &str| read(rt, key).label().unwrap_or_default().to_owned();
    assert_eq!(read(&rt, "test/installed").role(), A11yRole::Status);
    assert_eq!(heard(&rt, "test/installed"), "安装扩展\nGitHub\n连接器 · 12 个工具");
    assert_eq!(heard(&rt, "test/asks"), "安装扩展\n等待你允许安装『GitHub』\n来源：定制中心");
    assert_eq!(stops(&mut rt), ["test/installed/help", "test/installed/show"]);
    for key in ["test/installed/help", "test/installed/show"] {
        focus(&mut rt, key);
        press_key(&mut rt, Key::Enter);
    }
    assert_eq!(sent(&mut rt), [GO, UiIntent::Command("sample.open")]);
}

/// The measures are those of `.a-media-row` and `.a-media-thumb` in `cards.css`.
#[test]
fn a_file_that_was_handed_over_stands_with_its_picture_and_opens() {
    let seen = ProducedFile::new("test/seen", "chart.png").label("打开 chart.png");
    let seen = seen.handed("PNG", Some(picture(320, 200))).press(("test/files", 1));
    let gone = ProducedFile::new("test/gone", "report.pdf").handed("PDF", None);
    let mut rt = window(nodes![seen, gone]);
    for words in ["chart.png", "PNG", "report.pdf", "PDF"] {
        assert!(rt.elements().iter().any(|info| info.text.as_deref() == Some(words)), "{words}");
    }
    let height = |key: &str| element(&rt, key).rect[3];
    assert_eq!((height("test/seen"), height("test/gone")), (68.0, 68.0), "as high as its picture, seen or not");
    assert_eq!(read(&rt, "test/seen").label(), Some("打开 chart.png"));
    assert_eq!(stops(&mut rt), ["test/seen"]);
    press_at(&mut rt, "test/seen");
    assert_eq!(sent(&mut rt), [choose("test/files", 1)]);
}

#[test]
fn what_a_turn_ended_with_is_said_with_its_way_on() {
    let failed = TurnNotice::new("test/failed", TurnEnd::Failed, text("这轮回复没有完成"));
    let failed = failed.detail(text("余额或会员不足")).way("test/recharge", text("充值"), GO);
    let empty = TurnNotice::new("test/empty", TurnEnd::Empty, text("模型没有返回内容"));
    let empty = empty.way("test/again", text("修改后再试"), "sample.again");
    let kept = Markdown::new("test/kept", "计划表在 `src/billing`");
    let compacted = CompactionNote::new("test/compacted", text("上下文已压缩"), text("保留要点"), Some(kept));
    let file =
        ProducedFile::new("test/file", "对比.pdf").label("打开 docs/对比.pdf").size("48 KB").press("sample.open");
    let gone = ProducedFile::new("test/gone", "旧.md").lines((0, 12));
    let mut rt = window(nodes![failed, empty, compacted, file, gone]);
    assert_eq!(read(&rt, "test/file").label(), Some("打开 docs/对比.pdf"));
    for words in ["对比.pdf", "48 KB", "旧.md", "−12"] {
        assert!(rt.elements().iter().any(|info| info.text.as_deref() == Some(words)), "{words}");
    }
    assert_eq!(read(&rt, "test/failed").role(), A11yRole::Alert);
    assert_eq!(read(&rt, "test/empty").role(), A11yRole::Status);
    assert_eq!(read(&rt, "test/compacted").is_expanded(), Some(false));
    assert_eq!(stops(&mut rt), ["test/recharge", "test/again", "test/compacted", "test/file"]);
    for key in ["test/recharge", "test/again", "test/file"] {
        focus(&mut rt, key);
        press_key(&mut rt, Key::Enter);
    }
    assert_eq!(sent(&mut rt), [GO, UiIntent::Command("sample.again"), UiIntent::Command("sample.open")]);
    press_at(&mut rt, "test/compacted");
    assert_eq!(read(&rt, "test/compacted").is_expanded(), Some(true));
    assert!(rt.elements().iter().any(|info| info.text.as_deref().is_some_and(|text| text.contains("src/billing"))));
}
