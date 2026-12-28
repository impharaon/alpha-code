//! What stands over the composer: a question with its answers, and a line with a way back.

use codepuppy_contracts::session::{PlannedTask, TaskState};

use super::super::item::item_key;
use super::*;

const PICKS: &str = "test/picks";
const LEAVE: UiIntent = UiIntent::Command("test.leave");

fn pills(picked: [bool; 3]) -> OptionPills {
    let options = [Item::new(text("预发")).detail(text("给同事看")), Item::new(text("正式")), Item::new(text("都要"))];
    OptionPills::new(PICKS, text("部署到哪里"), options, picked.to_vec())
}

fn card(answers: Vec<Node>) -> QuestionCard {
    let part = QuestionPart::new("test/part", text("部署到哪里"), answers).kicker(text("发版")).help(text("先选一个"));
    let submit = Button::new("test/submit", text("提交")).press(GO);
    let dismiss = Button::new("test/dismiss", text("暂不回答")).press(LEAVE);
    QuestionCard::new("test/card", text("发版"), nodes![part]).submit(submit).dismiss(dismiss)
}

#[test]
fn one_answer_is_picked_with_the_arrow_keys_and_several_one_by_one() {
    let mut rt = window(nodes![card(nodes![pills([false, true, false])])]);
    let group = read(&rt, PICKS);
    assert_eq!((group.role(), group.label()), (A11yRole::RadioGroup, Some("部署到哪里")));
    let answers = [0, 1, 2].map(|index| read(&rt, &item_key(PICKS, index)));
    assert_eq!(answers.each_ref().map(|answer| answer.role()), [A11yRole::RadioButton; 3]);
    let picked = answers.each_ref().map(|answer| answer.toggled());
    assert_eq!(picked, [Some(Toggled::False), Some(Toggled::True), Some(Toggled::False)]);
    assert_eq!(answers[0].description(), Some("给同事看"), "what an answer means is read");
    let on = [item_key(PICKS, 1), text("test/submit"), text("test/dismiss")];
    assert_eq!(stops(&mut rt), on, "Tab comes to the picked one, then on");
    focus(&mut rt, &item_key(PICKS, 1));
    press_key(&mut rt, Key::Right);
    press_key(&mut rt, Key::Enter);
    assert_eq!(sent(&mut rt).last(), Some(&choose(PICKS, 2)));

    show(&mut rt, nodes![card(nodes![pills([true, true, false]).multiple(true)])]);
    assert_eq!(read(&rt, PICKS).role(), A11yRole::Group);
    assert_eq!(read(&rt, &item_key(PICKS, 0)).role(), A11yRole::CheckBox);
    sent(&mut rt);
    press_at(&mut rt, &item_key(PICKS, 0));
    assert_eq!(sent(&mut rt), vec![choose(PICKS, 0)], "a press takes it back too");

    show(&mut rt, nodes![card(nodes![pills([false; 3]).enabled(false)])]);
    assert!(read(&rt, &item_key(PICKS, 2)).is_disabled());
    press_at(&mut rt, &item_key(PICKS, 2));
    assert_eq!(sent(&mut rt), vec![]);
}

#[test]
fn a_question_is_read_as_a_group_and_a_long_one_keeps_its_buttons_in_view() {
    let rt = window(nodes![card(Vec::new()).error("test/error", text("没有送出"))]);
    assert_eq!((read(&rt, "test/card").role(), read(&rt, "test/card").label()), (A11yRole::Group, Some("发版")));
    let part = read(&rt, "test/part");
    assert_eq!((part.role(), part.label()), (A11yRole::Group, Some("部署到哪里")));
    let drawn = |words: &str| rt.elements().iter().any(|info| info.text.as_deref() == Some(words));
    assert!(drawn("发版") && drawn("部署到哪里") && drawn("先选一个"));
    assert_eq!(read(&rt, "test/error").role(), A11yRole::Alert);

    let parts = (0..12).map(|index| {
        let answer = TextField::new(format!("test/field-{index}"), text("值"), "");
        QuestionPart::new(format!("test/part-{index}"), text("一项"), nodes![answer]).into()
    });
    let submit = Button::new("test/submit", text("提交")).press(GO);
    let long = QuestionCard::new("test/card", text("发版"), parts.collect()).submit(submit);
    let mut rt = window(nodes![long]);
    let [_, top, _, height] = element(&rt, "test/card").rect;
    let submit = element(&rt, "test/submit").rect;
    assert!(height < 420.0 && submit[1] + submit[3] <= top + height, "{height} {submit:?}");
    let (x, y) = rt.find("test/part-1").expect("the second part");
    rt.wheel(x, y, -2000.0);
    settle(&mut rt);
    let [_, last, _, _] = element(&rt, "test/field-11").rect;
    assert!(last > top && last < submit[1], "it scrolls over them: {last}");
    press_at(&mut rt, "test/submit");
    assert_eq!(sent(&mut rt), vec![GO]);
}

#[test]
fn a_question_is_sent_or_left_with_its_two_buttons() {
    let mut rt = window(nodes![card(Vec::new())]);
    let [submit, dismiss] = ["test/submit", "test/dismiss"].map(|key| element(&rt, key).rect);
    assert!((submit[3] - 30.0).abs() < 0.6 && (dismiss[0] - submit[0] - submit[2] - 8.0).abs() < 0.6, "{submit:?}");
    press_at(&mut rt, "test/submit");
    focus(&mut rt, "test/dismiss");
    press_key(&mut rt, Key::Enter);
    assert_eq!(sent(&mut rt), vec![GO, LEAVE]);

    let part = QuestionPart::new("test/part", text("部署到哪里"), Vec::new());
    let submit = Button::new("test/submit", text("提交")).press(GO);
    let unanswered = QuestionCard::new("test/card", text("发版"), nodes![part]);
    show(&mut rt, nodes![unanswered.clone().submit(submit.clone().enabled(false))]);
    assert!(read(&rt, "test/submit").is_disabled(), "nothing is sent before there is an answer");
    press_at(&mut rt, "test/submit");
    show(&mut rt, nodes![unanswered.submit(submit.busy(true))]);
    press_at(&mut rt, "test/submit");
    assert_eq!(sent(&mut rt), vec![], "nor twice");
}

#[test]
fn a_line_about_the_chat_has_its_way_back_at_its_end() {
    let back = Button::ghost("test/back", text("撤销回退")).sm().press(GO);
    let line = DockLine::new("test/line", text("已回退到检查点")).detail("test/more", text("会丢弃 2 条")).action(back);
    let mut rt = window(nodes![line]);
    assert_eq!(read(&rt, "test/line").role(), A11yRole::Status);
    assert_eq!(element(&rt, "test/more").text.as_deref(), Some("会丢弃 2 条"));
    let [line, back] = ["test/line", "test/back"].map(|key| element(&rt, key).rect);
    assert!((line[0] + line[2] - back[0] - back[2] - 12.0).abs() < 1.5, "{line:?} {back:?}");
    press_at(&mut rt, "test/back");
    assert_eq!(sent(&mut rt), vec![GO]);
}

#[test]
fn a_list_of_tasks_says_how_far_it_is_and_what_each_is_at() {
    let task = |words: &str, state| PlannedTask { words: words.to_owned(), state };
    let states = [TaskState::Done, TaskState::Now, TaskState::Waits, TaskState::Dropped];
    let tasks = states.map(|state| task(&format!("{state:?}"), state)).to_vec();
    let mut rt = window(nodes![TaskList::new("test/tasks", tasks)]);
    let card = read(&rt, "test/tasks");
    assert_eq!((card.role(), card.label()), (A11yRole::Group, Some("任务清单")));
    assert!(rt.elements().iter().any(|info| info.text.as_deref() == Some("2 / 4")));
    let said = [0, 1, 2, 3].map(|index| read(&rt, &format!("test/tasks:{index}")).description().map(str::to_owned));
    assert_eq!(said, ["已完成", "进行中", "等待中", "已取消"].map(|words| Some(words.to_owned())));
    let height = |rt: &Runtime<Window>| element(rt, "test/tasks").rect[3];
    let few = height(&rt);
    let many = (0..40).map(|index| task(&format!("第 {index} 项"), TaskState::Waits)).collect();
    show(&mut rt, nodes![TaskList::new("test/tasks", many)]);
    assert!(height(&rt) > few && height(&rt) < 230.0, "the composer stays in view: {}", height(&rt));
}
