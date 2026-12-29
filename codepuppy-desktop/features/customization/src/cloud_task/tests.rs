//! The form drawn on its own, without the page of an ability: what it asks for, what it says and what a press
//! on it means.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use codepuppy_ui::host::{A11yNode, Cx, El, Env, Runtime, col};
use codepuppy_ui::{DesktopTheme, I18nCatalog, Locale, RenderContext, ThemeChoice, render_node};

use super::*;

struct Window {
    tasks: Vec<CloudTaskView>,
    pressed: Vec<UiIntent>,
}

fn window_view(window: &Window, cx: &mut Cx<Window>) -> El {
    let theme = DesktopTheme::for_env(ThemeChoice::Light, cx.env(), 14);
    let catalog = I18nCatalog::new(Locale::ZhCn);
    let mut first = 0;
    col().w_full().px(24.0).py(24.0).gap(24.0).children(window.tasks.iter().enumerate().map(|(index, task)| {
        let form = view(index, first, task);
        first += task.fields.len();
        render_node(&form, RenderContext { catalog: &catalog, theme: &theme }, |window: &mut Window, intent| {
            window.pressed.push(intent);
        })
    }))
}

fn drawn(tasks: Vec<CloudTaskView>) -> Runtime<Window> {
    let window = Window { tasks, pressed: Vec::new() };
    let mut rt = Runtime::new(window, window_view, (720.0, 1600.0), Env::new(false, 2.0));
    rt.frame(0.0);
    rt
}

fn find(rt: &Runtime<Window>, key: &str) -> Option<A11yNode> {
    let nodes = rt.accessibility_tree().nodes.into_iter().map(|(_, node)| node);
    nodes.into_iter().find(|node| node.author_id() == Some(key))
}

/// Everything that is read, in its order.
fn words(rt: &Runtime<Window>) -> String {
    let nodes = rt.accessibility_tree().nodes.into_iter().map(|(_, node)| node);
    let said =
        nodes.flat_map(|node| [node.label(), node.value(), node.description()].map(|own| own.map(str::to_owned)));
    said.flatten().collect::<Vec<_>>().join("\n")
}

fn tap(rt: &mut Runtime<Window>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} is not drawn"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
}

/// What a press on `key` asks for.
fn press(rt: &mut Runtime<Window>, key: &str) -> Option<CloudTaskAction> {
    let before = rt.state.pressed.len();
    tap(rt, key);
    let pressed = rt.state.pressed.get(before).copied()?;
    action(&rt.state.tasks, pressed)
}

fn task_id(entry: &str) -> CloudTaskId {
    CloudTaskId { package: String::from("pkg"), entry: entry.to_owned() }
}

fn req(id: &str) -> RequestId {
    RequestId::new(id).unwrap()
}

fn field(name: &str, label: &str, is_required: bool, control: CloudTaskControl) -> CloudTaskField {
    CloudTaskField {
        name: name.to_owned(),
        label: label.to_owned().into(),
        help: Some(format!("{label}的说明")),
        is_required,
        control,
    }
}

fn research() -> CloudTaskView {
    let question = CloudTaskControl::Text { value: String::from("内存安全"), rows: 6 };
    CloudTaskView {
        id: Some(task_id("research")),
        fields: vec![field("question", "调研问题", true, question)],
        ..CloudTaskView::default()
    }
}

/// The described form (`packages/ui-mac/test-fixtures/catalog-v2/cloud-form.json`).
fn analysis() -> CloudTaskView {
    let options = || [("table", "表格"), ("chart", "图表")].map(|(v, l)| (v.to_owned(), l.to_owned())).to_vec();
    let choice = |chosen, may_be_none| CloudTaskControl::Choice { options: options(), chosen, may_be_none };
    CloudTaskView {
        id: Some(task_id("analysis")),
        name: Some(String::from("数据分析").into()),
        sends: vec![String::from("你填写的内容")],
        fields: vec![
            field("title", "标题", false, CloudTaskControl::Line(String::new())),
            field("format", "形式", true, choice(Some(1), false)),
            field("lang", "语言", false, choice(None, true)),
        ],
        waits_for: Some(String::from("请先填写「标题」")),
        ..CloudTaskView::default()
    }
}

#[test]
fn the_form_stands_without_the_page_of_its_ability_and_says_what_it_starts() {
    let mut rt = drawn(vec![research(), analysis()]);
    assert_eq!(press(&mut rt, "cloud-task/start#0"), Some(CloudTaskAction::Start(task_id("research"))));
    assert_eq!(press(&mut rt, "cloud-task/start#1"), None, "something is still to be filled in");
    let said = words(&rt);
    for part in ["发送云端任务", "调研问题", "数据分析", "发送到云端的内容", "你填写的内容", "标题的说明"]
    {
        assert!(said.contains(part), "{part} is missing in {said}");
    }
    // The fields of all the forms are counted on.
    assert_eq!(cloud_task_field("cloud-task/field-01"), Some(1));
    let mut choose = |field: usize, item: usize| {
        let key = cloud_task_input(field);
        tap(&mut rt, key);
        rt.frame(1.0);
        press(&mut rt, &format!("{key}#{item}"))
    };
    assert_eq!(
        choose(2, 0),
        Some(CloudTaskAction::Choose {
            task: task_id("analysis"),
            field: String::from("format"),
            value: Some(String::from("table")),
        })
    );
    assert_eq!(
        choose(3, 0),
        Some(CloudTaskAction::Choose { task: task_id("analysis"), field: String::from("lang"), value: None })
    );
    assert_eq!(
        choose(3, 2),
        Some(CloudTaskAction::Choose {
            task: task_id("analysis"),
            field: String::from("lang"),
            value: Some(String::from("chart")),
        })
    );
}

/// A review of code has nothing to fill in: its button says what goes out, and beside it stands which changes went.
#[test]
fn a_review_says_what_it_sends_and_which_changes_these_are() {
    let review = CloudTaskView {
        id: Some(task_id("review")),
        start: Some(Message::CloudReviewStart),
        works_on: Some(String::from("审查范围: 未提交的改动")),
        ..CloudTaskView::default()
    };
    let mut rt = drawn(vec![review.clone()]);
    let said = words(&rt);
    assert!(said.contains("发送 Git 代码改动") && said.contains("审查范围: 未提交的改动"), "{said}");
    assert!(!said.contains("发起任务"), "{said}");
    assert_eq!(press(&mut rt, "cloud-task/start#0"), Some(CloudTaskAction::Start(task_id("review"))));
    let mut rt = drawn(vec![CloudTaskView { step: CloudTaskStep::Sending, ..review }]);
    assert!(words(&rt).contains("正在发送…"));
    assert_eq!(press(&mut rt, "cloud-task/start#0"), None);
}

/// Files of a project go as well as its changes. What was found in them is read before they leave, with every file in
/// a list, and then they go or nothing does.
#[test]
fn a_review_takes_files_and_asks_before_what_may_have_to_be_protected_leaves() {
    let files = [("src/main.rs", "1.2 KB", false), ("config/.env", "14 B", true)];
    let file = |(path, size, is_flagged): (&str, &str, bool)| CloudFileView {
        path: path.to_owned(),
        size: size.to_owned(),
        is_flagged,
    };
    let review = CloudTaskView {
        id: Some(task_id("review")),
        start: Some(Message::CloudReviewStart),
        takes_files: true,
        ..CloudTaskView::default()
    };
    let mut rt = drawn(vec![research(), review.clone()]);
    let said = words(&rt);
    assert!(said.contains("只读取和发送你明确选择的文件") && said.contains("发送 Git 代码改动"), "{said}");
    assert_eq!(press(&mut rt, "cloud-task/files#1"), Some(CloudTaskAction::Pick(task_id("review"))));
    assert_eq!(press(&mut rt, "cloud-task/start#1"), Some(CloudTaskAction::Start(task_id("review"))));

    let found = ["1 个文件可能含有邮箱或电话号码", "1 个文件位于存放凭据或其它受保护内容的路径"];
    let asks = CloudFilesView {
        found: found.map(str::to_owned).to_vec(),
        count: String::from("2 个文件，共 1.2 KB"),
        files: files.map(file).to_vec(),
    };
    let asked = CloudTaskView { asks: Some(asks), ..review.clone() };
    for (key, action) in [
        ("cloud-task/files-agree#1", CloudTaskAction::Agree(task_id("review"))),
        ("cloud-task/files-decline#1", CloudTaskAction::Decline(task_id("review"))),
    ] {
        let mut rt = drawn(vec![research(), asked.clone()]);
        rt.frame(1.0);
        let said = words(&rt);
        for part in found.into_iter().chain(["同意仅对上面列出的文件有效", "2 个文件，共 1.2 KB", "不用于训练"])
        {
            assert!(said.contains(part), "{part} is missing in {said}");
        }
        // Folded at first, and as it was left the next time.
        if key == "cloud-task/files-agree#1" {
            assert!(!said.contains("config/.env"), "{said}");
            tap(&mut rt, "cloud-task/1:files-list:fold");
            rt.frame(1.0);
        }
        let said = words(&rt);
        assert!(said.contains("config/.env") && said.contains("14 B") && said.contains("含隐私信息"), "{said}");
        assert_eq!(press(&mut rt, key), Some(action));
    }

    let mut rt = drawn(vec![CloudTaskView { step: CloudTaskStep::Sending, ..review }]);
    assert!(words(&rt).contains("正在发送…"));
    assert_eq!([press(&mut rt, "cloud-task/files#0"), press(&mut rt, "cloud-task/start#0")], [None, None]);
}

/// The fields are counted through all the forms. A form that goes leaves another field under the same key.
#[test]
fn a_field_is_found_again_where_it_stands_after_another_form_went() {
    use crate::{NumberedField, ViewProps};
    let page = |cloud_tasks| ViewProps { cloud_tasks, ..ViewProps::default() };
    let (both, last) = (page(vec![research(), analysis()]), page(vec![analysis()]));
    let title = both.field_at("cloud-task/field-01").unwrap();
    assert_eq!(title, NumberedField::Task(task_id("analysis"), String::from("title")));
    assert_eq!(
        [&both, &last].map(|page| page.key_of(&title)),
        ["cloud-task/field-01", "cloud-task/field-00"].map(Some)
    );
    assert_eq!(page(vec![research()]).key_of(&title), None);
    assert_eq!(both.field_at("customization/search"), None);
}

#[test]
fn what_the_platform_says_before_the_task_gives_way_to_what_became_of_it() {
    let refused = CloudTaskFailure { words: Message::CloudTaskWallet.into(), way: Some(CloudTaskWay::TopUp) };
    let hold = Some(String::from("预留 ¥4.75"));
    let task = CloudTaskView {
        account: vec![
            (Message::CloudTaskBalance, Some(String::from("¥0.10").into())),
            (Message::AccountWeekQuota, None),
        ],
        verdict: Some(CloudTaskVerdict { refused: Some(refused), hold: hold.clone() }),
        ..research()
    };
    let mut rt = drawn(vec![task.clone()]);
    let said = words(&rt);
    for part in ["你的账户", "¥0.10", "…", "现在发不了", "请先充值", "预留 ¥4.75"] {
        assert!(said.contains(part), "{part} is missing in {said}");
    }
    let way = CloudTaskAction::GoOn { task: Some(task_id("research")), request: None, way: CloudTaskWay::TopUp };
    assert_eq!(press(&mut rt, "cloud-task/0:verdict-way"), Some(way));
    assert_eq!(
        press(&mut rt, "cloud-task/start#0"),
        Some(CloudTaskAction::Start(task_id("research"))),
        "a hint and no lock"
    );

    let taken = CloudTaskView { verdict: Some(CloudTaskVerdict { refused: None, hold }), ..task.clone() };
    assert!(words(&drawn(vec![taken])).contains("现在可以发起"));

    let failure = CloudTaskFailure { words: Message::CloudTaskSignInFirst.into(), way: Some(CloudTaskWay::SignIn) };
    let mut rt = drawn(vec![CloudTaskView { verdict: None, failure: Some(failure), ..task.clone() }]);
    let way = CloudTaskAction::GoOn { task: Some(task_id("research")), request: None, way: CloudTaskWay::SignIn };
    assert_eq!(press(&mut rt, "cloud-task/0:failure-way"), Some(way));

    let disk_full = CloudTaskFailure { words: Message::WorkspaceDiskFull.into(), way: Some(CloudTaskWay::Retry) };
    let mut rt = drawn(vec![CloudTaskView {
        request: Some(req("req_1")),
        step: CloudTaskStep::Done {
            folder: String::from("/work/.codepuppy/runs/job_1"),
            answer: Some(String::from("# 结论")),
            files: vec![String::from("report.md")],
            is_copied: false,
        },
        verdict: None,
        failure: Some(disk_full),
        ..task
    }]);
    assert_eq!(
        rt.state.tasks[0].failure.as_ref().map(|f| &f.words),
        Some(&ChoiceLabel::from(Message::WorkspaceDiskFull))
    );
    assert_eq!(press(&mut rt, "cloud-task/start#0"), Some(CloudTaskAction::Start(task_id("research"))));
    assert_eq!(
        press(&mut rt, "cloud-task/0:failure-way"),
        Some(CloudTaskAction::GoOn {
            task: Some(task_id("research")),
            request: Some(req("req_1")),
            way: CloudTaskWay::Retry,
        })
    );

    for (gate, said) in [(CloudTaskGate::SignedOut, "请先登录平台账号"), (CloudTaskGate::Recovering, "正在恢复")]
    {
        let mut rt = drawn(vec![CloudTaskView { gate, ..research() }]);
        assert_eq!(press(&mut rt, "cloud-task/start#0"), None);
        assert!(words(&rt).contains(said), "{gate:?}");
    }
}

#[test]
fn a_task_that_runs_can_be_stopped_once_and_one_that_is_done_shows_what_it_made() {
    let running = |cancel| CloudTaskView {
        request: Some(req("req_1")),
        step: CloudTaskStep::Running { said: Message::CloudTaskProgress, cancel },
        verdict: Some(CloudTaskVerdict { refused: None, hold: None }),
        ..research()
    };
    let mut rt = drawn(vec![running(CloudTaskCancel::No)]);
    let said = words(&rt);
    assert!(said.contains("云端执行中…") && said.contains("正在等待任务进度更新…"), "{said}");
    assert!(!said.contains("现在可以发起"), "{said}");
    assert_eq!(press(&mut rt, "cloud-task/start#0"), None);
    assert_eq!(
        press(&mut rt, "cloud-task/cancel#0"),
        Some(CloudTaskAction::Cancel { task: Some(task_id("research")), request: req("req_1") })
    );
    assert_eq!(press(&mut drawn(vec![running(CloudTaskCancel::Asked)]), "cloud-task/cancel#0"), None);
    let rt = drawn(vec![running(CloudTaskCancel::Stopping)]);
    assert!(find(&rt, "cloud-task/cancel#0").is_none() && words(&rt).contains("等待云端确认"));

    let done = CloudTaskStep::Done {
        folder: String::from("/work/.codepuppy/runs/job_1"),
        answer: Some(String::from("# 结论")),
        files: vec![String::from("artifacts/report.md"), String::from("artifacts/table.csv")],
        is_copied: false,
    };
    let mut rt = drawn(vec![research(), CloudTaskView { request: Some(req("req_2")), step: done, ..research() }]);
    let said = words(&rt);
    for part in ["已完成", "/work/.codepuppy/runs/job_1", "# 结论", "发起任务"] {
        assert!(said.contains(part), "{part} is missing in {said}");
    }
    assert_eq!(
        press(&mut rt, "cloud-task/copy#1"),
        Some(CloudTaskAction::CopyAnswer { task: Some(task_id("research")), request: req("req_2") })
    );
    let second = CloudTaskAction::OpenFile { request: req("req_2"), file: String::from("artifacts/table.csv") };
    assert_eq!(press(&mut rt, "cloud-task/file#1001"), Some(second));
}
