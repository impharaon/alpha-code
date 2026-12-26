//! The fields text is typed in.

use super::*;

const COMMIT: UiIntent = UiIntent::Command("sample.commit");
const SUBMIT: UiIntent = UiIntent::Command("sample.submit");

fn field(value: &str) -> TextField {
    TextField::new("test/field", text("名称"), text(value)).commit("sample.commit").submit("sample.submit")
}

fn after() -> Node {
    Button::new("test/after", text("保存")).press("sample.go").into()
}

#[test]
fn return_settles_the_value_and_submits_it_and_leaving_only_settles_it() {
    let mut rt = window(vec![field("每日汇总").into(), after()]);
    press_key(&mut rt, Key::Tab);
    assert_eq!(focused(&rt).as_deref(), Some("test/field"));
    assert_eq!(sent(&mut rt), []);
    press_key(&mut rt, Key::Enter);
    assert_eq!(sent(&mut rt), [COMMIT, SUBMIT]);
    press_key(&mut rt, Key::Tab);
    assert_eq!(focused(&rt).as_deref(), Some("test/after"));
    assert_eq!(sent(&mut rt), [COMMIT]);
}

#[test]
fn return_belongs_to_the_input_method_while_it_composes() {
    let mut composing = Node::from(field("每日"));
    composing.show_composition("test/field", "hui");
    let mut rt = window(vec![composing]);
    assert_eq!(element(&rt, "test/field:preedit").text.as_deref(), Some("hui"));
    assert_eq!(read(&rt, "test/field").value(), Some("每日"), "what is composed is not a value yet");
    press_key(&mut rt, Key::Tab);
    press_key(&mut rt, Key::Enter);
    assert_eq!(sent(&mut rt), []);
}

#[test]
fn a_field_says_its_name_its_value_and_what_is_wrong_with_it() {
    let rt = window(nodes![
        field("每日汇总").error(text("已经有同名的任务")).hint(text("不会显示")).required(),
        TextField::new("test/hint", text("地址"), text("")).hint(text("可以不填")).placeholder(text("https://")),
        TextField::new("test/off", text("名称"), text("旧")).enabled(false),
        TextField::new("test/read", text("名称"), text("旧")).read_only(true),
    ]);
    let wrong = read(&rt, "test/field");
    assert_eq!((wrong.role(), wrong.label(), wrong.value()), (A11yRole::TextInput, Some("名称"), Some("每日汇总")));
    assert_eq!(wrong.description(), Some("已经有同名的任务"));
    assert!(wrong.invalid().is_some() && wrong.is_required());
    assert!(!rt.elements().iter().any(|info| info.text.as_deref() == Some("不会显示")), "the error takes its place");
    let hint = read(&rt, "test/hint");
    assert_eq!((hint.description(), hint.value()), (Some("可以不填"), Some("")));
    assert_eq!(element(&rt, "test/hint:text").text.as_deref(), Some("https://"));
    assert!(read(&rt, "test/off").is_disabled());
    assert!(read(&rt, "test/read").is_read_only());
}

#[test]
fn the_caret_and_the_two_lines_around_the_field_show_only_while_it_has_the_keyboard() {
    let mut rt = window(vec![field("每日汇总").into(), after()]);
    let at_rest = rt.instances().len();
    press_at(&mut rt, "test/field");
    assert_eq!(focused(&rt).as_deref(), Some("test/field"), "a press brings the keyboard");
    rt.pointer_move(0.0, 0.0);
    settle(&mut rt);
    assert_eq!(rt.instances().len(), at_rest + 3);
    rt.update(|_: &mut Window, tx| tx.focus("test/after", false));
    settle(&mut rt);
    assert_eq!(rt.instances().len(), at_rest);
}

/// What is typed takes the place of the placeholder: the caret stands before it, and behind a text.
#[test]
fn the_caret_stands_where_the_next_letter_lands() {
    let empty = || TextField::new("test/field", text("地址"), text("")).placeholder(text("https://"));
    for (shows, is_behind) in [(empty(), false), (field("每日汇总"), true)] {
        let rt = window(nodes![shows]);
        let [left, _, width, _] = element(&rt, "test/field:text").rect;
        let caret = element(&rt, "test/field:caret").rect[0];
        let place = if is_behind { left + width } else { left };
        assert!((caret - place).abs() < 1.0, "the caret at {caret}, the letter at {place}");
    }
}

#[test]
fn a_search_field_is_emptied_by_its_button_only_while_it_has_text() {
    let search = |value: &str| {
        SearchField::new("test/search", text("搜索模型"), text(value)).clear("sample.go").submit("sample.submit")
    };
    let mut rt = window(nodes![search("claude")]);
    let clear = clear_key("test/search");
    assert_eq!(read(&rt, &clear).label(), Some("清除"));
    press_at(&mut rt, &clear);
    assert_eq!(sent(&mut rt), [GO]);
    focus(&mut rt, "test/search");
    press_key(&mut rt, Key::Enter);
    assert_eq!(sent(&mut rt), [SUBMIT]);
    show(&mut rt, nodes![search("")]);
    assert!(shown(&rt, &clear).is_none());
    assert_eq!(element(&rt, "test/search:text").text.as_deref(), Some("搜索模型"));
}

#[test]
fn a_text_area_grows_and_keeps_return_for_a_new_line() {
    let area = |value: &str| TextArea::new("test/area", text("说明"), text(value)).commit("sample.commit").most(20);
    let mut rt = window(vec![area("一行").into(), after()]);
    let low = element(&rt, "test/area:frame").rect[3];
    assert!(low >= 72.0, "three lines at least: {low}");
    press_key(&mut rt, Key::Tab);
    press_key(&mut rt, Key::Enter);
    assert_eq!(sent(&mut rt), []);
    press_key(&mut rt, Key::Tab);
    assert_eq!(sent(&mut rt), [COMMIT]);
    show(&mut rt, vec![area(&"一行\n".repeat(8)).into(), after()]);
    assert!(element(&rt, "test/area:frame").rect[3] > low * 1.5);
    assert!(rt.elements().iter().any(|info| info.text.as_deref() == Some("24 / 20")));
}

#[test]
fn a_name_is_changed_where_it_stands() {
    let name = |is_editing| {
        InlineEdit::new("test/name", text("对话名称"), text("整理发票"))
            .editing(is_editing)
            .press("sample.go")
            .commit("sample.commit")
            .cancel("sample.cancel")
    };
    let mut rt = window(vec![name(false).into(), after()]);
    let button = read(&rt, "test/name");
    assert_eq!((button.role(), button.label()), (A11yRole::Button, Some("对话名称:整理发票")));
    press_at(&mut rt, "test/name");
    focus(&mut rt, "test/name");
    press_key(&mut rt, Key::Enter);
    press_key(&mut rt, Key::Function(2));
    assert_eq!(sent(&mut rt), [GO, GO, GO]);
    show(&mut rt, vec![name(true).into(), after()]);
    assert_eq!(focused(&rt).as_deref(), Some("test/name"), "the keyboard is in it at once");
    assert_eq!(read(&rt, "test/name").role(), A11yRole::TextInput);
    press_key(&mut rt, Key::Enter);
    assert_eq!(sent(&mut rt), [COMMIT]);
    press_key(&mut rt, Key::Escape);
    assert_eq!(sent(&mut rt), [UiIntent::Command("sample.cancel")]);
    press_key(&mut rt, Key::Tab);
    assert_eq!(sent(&mut rt), [COMMIT]);
}

#[test]
fn a_composition_shows_in_the_field_it_is_typed_in_wherever_that_is() {
    let mut page = Node::Column {
        key: "test/page",
        children: vec![
            Stack::row("test/row").child(field("a")).into(),
            Node::Textbox { key: "test/box", message: "conversation.composer.label", value: text("b"), preedit: None },
            Node::Section {
                key: "test/section",
                title_message: "settings.title",
                children: vec![Node::TextInput {
                    key: "test/input",
                    label_message: "settings.title",
                    value: text("c"),
                    placeholder_message: "settings.title",
                    editable: true,
                }],
            },
        ],
    };
    page.show_composition("test/field", "ni");
    page.show_composition("test/box", "hao");
    page.show_composition("test/input", "ma");
    assert_eq!(page.component::<TextField>("test/field").and_then(|field| field.preedit.as_deref()), Some("ni"));
    let composing = |node: Option<&Node>, words: &str| matches!(node, Some(Node::Textbox { preedit: Some(preedit), .. }) if preedit == words);
    assert!(composing(page.find("test/box"), "hao"));
    assert!(composing(page.find("test/input"), "ma"));
}
