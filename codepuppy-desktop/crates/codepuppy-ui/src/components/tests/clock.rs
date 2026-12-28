//! The words that say how long something goes on: they go on by the second while the window is seen, and nothing
//! is made again for them.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::*;

const TURN: &str = "test/turn";
const TURN_CLOCK: &str = "test/turn:clock";
const STEP_CLOCK: &str = "test/runs:clock";
/// 2026-01-15T00:00:00.400Z, in milliseconds.
const NOW: i64 = 1_768_435_200_400;

/// A window that counts how often it is drawn.
struct Timed {
    nodes: Vec<Node>,
    drawn: Rc<Cell<usize>>,
    slots: NativeSlots,
}

fn timed_view(window: &Timed, cx: &mut Cx<Timed>) -> El {
    window.drawn.set(window.drawn.get() + 1);
    window.slots.redrawn(cx.unix_ms());
    let theme = DesktopTheme::for_env(ThemeChoice::Light, cx.env(), 14);
    let catalog = I18nCatalog::new(Locale::ZhCn);
    let parts = WindowParts { selected: None, slots: Some(&window.slots) };
    let context = RenderContext { catalog: &catalog, theme: &theme };
    let page = Node::from(Stack::column("test/page").gap(12).children(window.nodes.clone()));
    render_node_in(&page, context, parts, |_: &mut Timed, _| {})
}

/// A window with `nodes` at [`NOW`], and how often it was drawn.
fn timed(nodes: Vec<Node>) -> (Runtime<Timed>, Rc<Cell<usize>>) {
    let drawn = Rc::new(Cell::new(0));
    let window = Timed { nodes, drawn: Rc::clone(&drawn), slots: NativeSlots::default() };
    let mut rt = Runtime::new(window, timed_view, WINDOW, Env::new(false, 2.0));
    // Its check of what only paints draws the window once more.
    rt.check_live_only(false);
    rt.set_wall_time(at(NOW));
    rt.poll = Some(|window, _, tx| {
        window.slots.go_on(tx);
        false
    });
    rt.frame(0.0);
    (rt, drawn)
}

fn at(millis: i64) -> SystemTime {
    UNIX_EPOCH + Duration::from_millis(millis.unsigned_abs())
}

fn says(rt: &Runtime<Timed>, key: &str) -> Option<String> {
    rt.elements().into_iter().find(|info| info.key.as_deref() == Some(key)).and_then(|info| info.text)
}

/// How many seconds until the window is woken.
fn wakes(rt: &Runtime<Timed>) -> Option<f64> {
    rt.wake_deadline().map(|at| ((at - rt.clock) * 1000.0).round() / 1000.0)
}

/// A turn that began 44 seconds ago and a call in it that began 10.2 seconds ago.
fn goes_on() -> TurnSteps {
    let runs = TurnStep::new("test/runs").verb(text("运行")).object("bun test").state(TurnStepState::Running);
    let runs = runs.since(Some(NOW - 10_200)).end(vec![text("运行中").into()]);
    let now = StepsNow::Doing {
        words: text("正在运行命令").into(), object: None, step: Some(text("第 2 步").into())
    };
    let turn = TurnSteps::new(TURN, text("已处理 2 步")).running(now, text("正在生成"));
    turn.since(Some(NOW - 44_000)).steps(nodes![runs])
}

/// Finding ⑦: a second that passes makes nothing again, here or anywhere else.
#[test]
fn a_second_that_passes_is_seen_without_the_window_being_drawn_again() {
    let (mut rt, drawn) = timed(nodes![goes_on()]);
    assert_eq!(says(&rt, TURN_CLOCK).as_deref(), Some("第 2 步 · 0:43"), "whole seconds that are over");
    assert_eq!(says(&rt, STEP_CLOCK).as_deref(), Some("运行中"), "a while is not worth a word");
    assert_eq!(wakes(&rt), Some(0.6), "the next second of the clock on the wall");
    let (before, commits) = (drawn.get(), rt.stats.commits);
    let mut seen = Vec::new();
    for _ in 0..17 {
        rt.frame(wakes(&rt).unwrap());
        seen.push((says(&rt, TURN_CLOCK).unwrap(), says(&rt, STEP_CLOCK).unwrap()));
        assert_eq!(wakes(&rt), Some(1.0));
    }
    let of = |turn: &str, step: &str| (text(turn), text(step));
    assert_eq!(seen[0], of("第 2 步 · 0:44", "已等 0:10"));
    assert_eq!(seen[16], of("第 2 步 · 1:00", "已等 0:26"));
    assert_eq!((drawn.get(), rt.stats.commits), (before, commits), "nothing was made again");
}

#[test]
fn a_clock_goes_on_after_the_window_was_drawn_for_something_else_and_ends_with_what_it_times() {
    let (mut rt, _) = timed(nodes![goes_on()]);
    rt.frame(0.6);
    // Half a second later the page has one more thing.
    rt.frame(0.5);
    rt.update(|window, _| window.nodes.push(Text::new("test/more", text("还有")).into()));
    rt.frame(0.0);
    assert_eq!(says(&rt, TURN_CLOCK).as_deref(), Some("第 2 步 · 0:44"));
    assert_eq!(wakes(&rt), Some(0.5), "still the next whole second");
    rt.frame(0.5);
    assert_eq!(says(&rt, TURN_CLOCK).as_deref(), Some("第 2 步 · 0:45"));
    let over = TurnSteps::new(TURN, text("已处理 2 步")).took(text("46 秒"));
    rt.update(|window, _| window.nodes = nodes![over.steps(nodes![TurnStep::new("test/runs").verb(text("运行"))])]);
    rt.frame(0.0);
    rt.frame(0.0);
    assert_eq!((says(&rt, TURN_CLOCK), wakes(&rt)), (None, None), "nothing goes on any more");
}

#[test]
fn a_window_nobody_sees_is_not_woken_for_its_clock_and_is_right_when_it_is_seen_again() {
    let (mut rt, _) = timed(nodes![goes_on()]);
    rt.set_live_visible(false);
    rt.frame(0.0);
    assert_eq!(wakes(&rt), None);
    rt.frame(100.0);
    assert_eq!(wakes(&rt), None);
    rt.set_live_visible(true);
    rt.frame(0.0);
    assert_eq!(says(&rt, TURN_CLOCK).as_deref(), Some("第 2 步 · 2:23"));
    assert_eq!(wakes(&rt), Some(0.6));
}

#[test]
fn a_window_in_which_nothing_goes_on_has_no_clock() {
    let still = TurnStep::new("test/runs").verb(text("运行")).since(Some(NOW - 60_000));
    let waits =
        StepsNow::Waiting { words: text("等待你的决定").into(), hint: text("到审批窗口里选择").into() };
    let waits = TurnSteps::new(TURN, text("已处理 2 步")).running(waits, text("等待你的决定"));
    let waits = waits.since(Some(NOW - 60_000)).steps(nodes![still]);
    let (rt, _) = timed(nodes![waits, ChatStatus::new("test/status", text("等你批准")).waiting()]);
    assert_eq!((says(&rt, TURN_CLOCK), says(&rt, STEP_CLOCK), wakes(&rt)), (None, None, None));
}

#[test]
fn what_a_chat_is_at_is_heard_once_and_seen_with_its_time() {
    let status = ChatStatus::new("test/status", Message::ConversationReplies).since(Some(NOW - 65_000));
    let (mut rt, _) = timed(nodes![Stack::row("test/row").children(nodes![status])]);
    assert_eq!(says(&rt, "test/status:clock").as_deref(), Some("1 分 4 秒"));
    let label = |rt: &Runtime<Timed>| {
        let nodes = rt.accessibility_tree().nodes.into_iter().map(|(_, node)| node);
        let found = nodes.filter(|node| node.author_id() == Some("test/status")).map(|node| {
            assert_eq!(node.role(), A11yRole::Status);
            node.label().map(str::to_owned)
        });
        found.collect::<Vec<_>>()
    };
    assert_eq!(label(&rt), [Some(text("正在回复"))]);
    rt.frame(0.6);
    assert_eq!(says(&rt, "test/status:clock").as_deref(), Some("1 分 5 秒"));
    assert_eq!(label(&rt), [Some(text("正在回复"))], "a reader is not told of every second");
    let [.., height] = rt.elements().into_iter().find(|info| info.key.as_deref() == Some("test/status")).unwrap().rect;
    assert!((height - 24.0).abs() < 0.1, "{height}");
}

#[test]
fn what_is_waited_for_is_heard_once_and_seen_with_its_time() {
    let notice = ComposerNotice::new("test/late", Message::ComposerEngineRestarting).busy();
    let notice = notice.since(Some(NOW - 12_000)).action("test/anew", Message::ComposerEngineRestart, GO);
    let (mut rt, _) = timed(nodes![notice]);
    let heard = |rt: &Runtime<Timed>| -> Vec<String> {
        let nodes = rt.accessibility_tree().nodes.into_iter().map(|(_, node)| node);
        nodes.filter_map(|node| node.label().or(node.value()).map(str::to_owned)).collect()
    };
    assert_eq!(says(&rt, "test/late:clock").as_deref(), Some("（已等待 11 秒）"));
    let first = heard(&rt);
    assert!(first.iter().any(|heard| heard == "引擎正在重启 重启引擎"), "the notice and its button: {first:?}");
    rt.frame(0.6);
    assert_eq!(says(&rt, "test/late:clock").as_deref(), Some("（已等待 12 秒）"));
    assert_eq!(heard(&rt), first, "a reader is not told of every second");
    assert!(!first.iter().any(|heard| heard.contains("已等待")), "{first:?}");
}

/// Folded, a turn says how much it was and how long it took or takes.
#[test]
fn the_line_over_the_steps_says_how_long_the_turn_took() {
    let over = TurnSteps::new(TURN, text("已处理 3 步")).failed(text("1 步没成功")).took(text("5 秒"));
    let mut rt = window(nodes![over.steps(nodes![TurnStep::new("test/runs").verb(text("运行"))])]);
    assert_eq!(read(&rt, TURN).label(), Some("已处理 3 步 1 步没成功 5 秒"));
    show(&mut rt, nodes![goes_on().answering(true)]);
    assert_eq!(read(&rt, TURN).label(), Some("已处理 2 步"));
    assert!(element(&rt, TURN_CLOCK).text.is_some_and(|time| time.contains(':') && !time.contains("步")));
}

#[test]
fn the_foot_of_an_answer_says_who_gave_it_and_copies_it() {
    let foot = AnswerFoot::new("test/foot", "好的").provider(Some(text("deepseek"))).agent(text("自动"));
    let foot = foot.model(text("DeepSeek V4 Flash")).used(text("用量 2.4万"));
    let mut rt = window(nodes![foot.kept(Some((text("高").into(), text("缓存命中 72%").into())))]);
    let words: Vec<String> = rt.elements().into_iter().filter_map(|info| info.text).collect();
    assert_eq!(words, ["D", "自动", "DeepSeek V4 Flash", "高", "用量 2.4万"]);
    assert_eq!(read(&rt, "test/foot:kept").label(), Some("缓存命中 72%"), "what the word stands for");
    assert_eq!(stops(&mut rt), ["test/foot:kept", "test/foot:copy"]);
}
