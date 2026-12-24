//! Automation page states rendered headlessly, and their intents.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use codepuppy_contracts::entities::{AutomationId, AutomationRunId, CloudJobId};
use codepuppy_ui::host::{Cx, El, ElementInfo, Env, Runtime};
use codepuppy_ui::{DesktopTheme, I18nCatalog, Locale, Node, RenderContext, ThemeChoice, Tone, UiIntent, render_node};

use super::*;

fn id(value: &str) -> AutomationId {
    AutomationId::new(value).unwrap()
}

fn run(value: &str, badge: RunBadge) -> RunView {
    RunView { run_id: AutomationRunId::new(value).unwrap(), badge, note: None }
}

fn task(name: &str, enabled: bool, last_run: Option<RunView>) -> AutomationRowView {
    AutomationRowView {
        id: id(&format!("auto_{name}")),
        name: name.to_owned(),
        enabled,
        schedule: String::from("每天 09:00"),
        next_run: enabled.then(|| String::from("明天 09:00")),
        last_run,
    }
}

fn history_row(value: &str, badge: RunBadge, label: &str) -> RunHistoryRowView {
    RunHistoryRowView { run: run(value, badge), label: label.to_owned() }
}

/// One run of every state, newest first.
fn every_state_history() -> Vec<RunHistoryRowView> {
    vec![
        history_row("run_6", RunBadge::Pending, "12-21 09:00"),
        history_row("run_5", RunBadge::Running, "12-20 09:00"),
        history_row("run_4", RunBadge::Succeeded, "12-19 09:00"),
        history_row("run_3", RunBadge::Cancelled, "12-18 09:00"),
        history_row("run_2", RunBadge::BlockedByModeration, "12-17 09:00"),
        history_row("run_1", RunBadge::Failed, "12-16 09:00"),
    ]
}

fn props(last_run: Option<RunView>) -> ViewProps {
    ViewProps {
        automations: vec![task("每日简报", true, last_run), task("周报", false, None)],
        paused: false,
        selected: None,
        history: every_state_history(),
        cloud_jobs: Vec::new(),
        new_task: Some(new_task("", "")),
        changed_task: None,
    }
}

fn new_task(typed: &str, message: &str) -> NewTaskView {
    let schedules = vec![String::from("每小时"), String::from("每天")];
    NewTaskView { typed: typed.to_owned(), message: message.to_owned(), schedules, schedule: 0 }
}

fn cloud_job(value: &str, steps: Option<(u32, u32)>, badge: Option<RunBadge>) -> CloudJobRowView {
    CloudJobRowView { job: CloudJobId::new(value).unwrap(), steps, badge }
}

fn empty() -> ViewProps {
    ViewProps {
        automations: Vec::new(),
        paused: false,
        selected: None,
        history: Vec::new(),
        cloud_jobs: Vec::new(),
        new_task: Some(new_task("", "")),
        changed_task: None,
    }
}

fn changed(field: TaskField) -> ChangedTaskView {
    ChangedTaskView {
        id: id("auto_每日简报"),
        name: String::from("每日简报"),
        instructions: String::from("写一份简报"),
        field,
        schedules: vec![String::from("每天 09:00"), String::from("每小时")],
        schedule: 0,
    }
}

struct Window {
    node: Node,
    locale: Locale,
    intents: Vec<UiIntent>,
}

fn window_view(window: &Window, cx: &mut Cx<Window>) -> El {
    let theme = DesktopTheme::for_env(ThemeChoice::Light, cx.env(), 14);
    let catalog = I18nCatalog::new(window.locale);
    render_node(&window.node, RenderContext { catalog: &catalog, theme: &theme }, |w: &mut Window, intent| {
        w.intents.push(intent);
    })
}

fn runtime(props: &ViewProps, locale: Locale) -> Runtime<Window> {
    let window = Window { node: view(props), locale, intents: Vec::new() };
    let mut rt = Runtime::new(window, window_view, (720.0, 4000.0), Env::new(false, 2.0));
    rt.frame(0.0);
    rt
}

fn element(rt: &Runtime<Window>, key: &str) -> ElementInfo {
    rt.elements()
        .into_iter()
        .find(|info| info.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("no element {key}"))
}

fn press(rt: &mut Runtime<Window>, key: &str) -> Option<UiIntent> {
    let before = rt.state.intents.len();
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} not drawn"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
    (rt.state.intents.len() > before).then(|| rt.state.intents.last().copied()).flatten()
}

fn tone_of(tree: &Node, key: &str) -> Tone {
    match tree.find(key) {
        Some(Node::Badge { tone, .. }) => *tone,
        other => panic!("{key} is not a badge: {other:?}"),
    }
}

#[test]
fn every_state_validates_and_resolves_in_both_locales() {
    let mut many = props(None);
    many.history = (0..HISTORY_ROWS + 5)
        .map(|index| history_row(&format!("run_{index}"), RunBadge::Failed, &format!("#{index}")))
        .collect();
    many.cloud_jobs = (0..CLOUD_ROWS + 5)
        .map(|index| cloud_job(&format!("job_{index}"), Some((index as u32, 200)), Some(RunBadge::Running)))
        .collect();
    let mut cases = vec![empty(), many];
    cases.extend(RunBadge::ALL.into_iter().map(|badge| props(Some(run("run_last", badge)))));
    cases.push(ViewProps { history: Vec::new(), ..props(None) });
    cases.extend(TaskField::ALL.map(|field| ViewProps { changed_task: Some(changed(field)), ..props(None) }));
    for props in cases {
        let tree = view(&props);
        assert_eq!(tree.validate(), Ok(()), "{props:?}");
        for locale in Locale::ALL {
            assert_eq!(I18nCatalog::new(locale).missing_keys(&tree), Vec::<&str>::new(), "{locale:?}");
        }
    }
}

#[test]
fn an_empty_page_says_so() {
    let props = empty();
    let rt = runtime(&props, Locale::ZhCn);
    assert_eq!(element(&rt, "automation/title").text.as_deref(), Some("自动化"));
    let empty = element(&rt, "automation/empty");
    assert_eq!((empty.role, empty.label.as_deref()), ("status", Some("还没有自动化任务")));
    assert!(rt.find("automation/run-now").is_none());
    assert_eq!(intent_action(&props, UiIntent::Command("automation.run-now")), None);
}

#[test]
fn a_new_task_takes_what_is_typed_or_the_message_and_a_schedule_and_is_only_made_with_both() {
    // Without any instructions there is nothing to make, only a way to write them.
    let blank = ViewProps { new_task: Some(new_task("  ", " ")), ..empty() };
    let mut rt = runtime(&blank, Locale::ZhCn);
    assert!(element(&rt, "automation/new-create").disabled);
    assert_eq!(press(&mut rt, "automation/new-create"), None);
    assert_eq!(intent_action(&blank, UiIntent::Command(CREATE_COMMAND)), None);
    let write = press(&mut rt, "automation/new-write").unwrap();
    assert_eq!(intent_action(&blank, write), Some(FeatureAction::WriteInstructions));

    // What is typed here comes before the message of the chat, which shows while it is what counts.
    let running = props(Some(run("run_last", RunBadge::Running)));
    for (page, typed, message, shown) in
        [(running, "写一份晨报", "别的话", None), (empty(), " ", "写一份晨报", Some("写一份晨报"))]
    {
        let written = ViewProps { new_task: Some(new_task(typed, message)), ..page };
        assert!(matches!(
            view(&written).find(INSTRUCTIONS_INPUT_KEY),
            Some(Node::TextInput { value, editable: true, .. }) if value == typed
        ));
        let mut rt = runtime(&written, Locale::ZhCn);
        let message = rt.find("automation/new-message").and_then(|_| element(&rt, "automation/new-message").text);
        assert_eq!(message.as_deref(), shown);
        let list = element(&rt, "automation/new-schedule");
        assert_eq!((list.role, list.label.as_deref()), ("listbox", Some("运行时间")));
        let daily = press(&mut rt, "automation/new-schedule-choice#1").unwrap();
        assert_eq!(intent_action(&written, daily), Some(FeatureAction::ChooseSchedule(1)));
        let create = press(&mut rt, "automation/new-create").unwrap();
        let made = FeatureAction::Create { instructions: String::from("写一份晨报"), schedule: 0 };
        assert_eq!(intent_action(&written, create), Some(made));
    }

    // While the tasks cannot be read, none can be added to them.
    let unread = ViewProps { new_task: None, ..empty() };
    assert!(runtime(&unread, Locale::ZhCn).find("automation/new-create").is_none());
    assert_eq!(intent_action(&unread, UiIntent::Command(CREATE_COMMAND)), None);
    assert_eq!(intent_action(&unread, UiIntent::Choose { listbox: "automation/new-schedule", index: 0 }), None);
}

#[test]
fn the_selected_task_is_opened_for_changes_and_removed() {
    // Also while a run of it goes on.
    let props = props(Some(run("run_last", RunBadge::Running)));
    let mut rt = runtime(&props, Locale::ZhCn);
    for (key, label, action) in [
        ("automation/edit", "编辑", FeatureAction::Change(id("auto_每日简报"))),
        ("automation/delete", "删除", FeatureAction::Delete(id("auto_每日简报"))),
    ] {
        let button = element(&rt, key);
        assert_eq!((button.role, button.label.as_deref(), button.disabled), ("button", Some(label), false));
        let intent = press(&mut rt, key).unwrap();
        assert_eq!(intent_action(&props, intent), Some(action));
    }
    for command in [EDIT_COMMAND, DELETE_COMMAND] {
        assert_eq!(intent_action(&empty(), UiIntent::Command(command)), None, "there is no task");
    }
}

#[test]
fn a_changed_task_shows_one_text_at_a_time_and_is_saved_whole_or_left_as_it_was() {
    let chooses = |listbox, index| UiIntent::Choose { listbox, index };
    for (field, label, text) in
        [(TaskField::Name, "显示名称", "每日简报"), (TaskField::Instructions, "输入消息", "写一份简报")]
    {
        let props = ViewProps { changed_task: Some(changed(field)), ..props(None) };
        let tree = view(&props);
        assert!(matches!(
            tree.find(INSTRUCTIONS_INPUT_KEY),
            Some(Node::TextInput { value, editable: true, .. }) if value == text
        ));
        assert!(tree.find("automation/new-create").is_none(), "the one text field is taken");
        assert_eq!(intent_action(&props, UiIntent::Command(CREATE_COMMAND)), None);
        assert_eq!(intent_action(&props, chooses("automation/new-schedule", 0)), None);

        let mut rt = runtime(&props, Locale::ZhCn);
        assert_eq!(element(&rt, INSTRUCTIONS_INPUT_KEY).label.as_deref(), Some(label));
        for (key, action) in [
            ("automation/change-field-choice#0", FeatureAction::WriteField(TaskField::Name)),
            ("automation/change-field-choice#1", FeatureAction::WriteField(TaskField::Instructions)),
            ("automation/change-schedule-choice#1", FeatureAction::ChooseChangedSchedule(1)),
            ("automation/change-discard", FeatureAction::DiscardChange),
            (
                "automation/change-save",
                FeatureAction::Update {
                    id: id("auto_每日简报"),
                    name: String::from("每日简报"),
                    instructions: String::from("写一份简报"),
                    schedule: 0,
                },
            ),
        ] {
            let intent = press(&mut rt, key).unwrap_or_else(|| panic!("{key} does nothing"));
            assert_eq!(intent_action(&props, intent), Some(action));
        }
        assert_eq!(intent_action(&props, chooses("automation/change-schedule", 2)), None, "it is not on offer");
        assert_eq!(intent_action(&props, chooses("automation/change-field", 2)), None);
    }

    // Without a name or anything to do it is no task.
    let whole = changed(TaskField::Name);
    for blank in [
        ChangedTaskView { name: String::from(" "), ..whole.clone() },
        ChangedTaskView { instructions: String::new(), ..whole },
    ] {
        let props = ViewProps { changed_task: Some(blank), ..props(None) };
        let mut rt = runtime(&props, Locale::ZhCn);
        assert!(element(&rt, "automation/change-save").disabled);
        assert_eq!(press(&mut rt, "automation/change-save"), None);
        assert_eq!(intent_action(&props, UiIntent::Command(SAVE_COMMAND)), None);
    }
    for command in [SAVE_COMMAND, DISCARD_COMMAND] {
        assert_eq!(intent_action(&props(None), UiIntent::Command(command)), None, "nothing is being changed");
    }
}

#[test]
fn a_run_says_why_it_did_not_start() {
    let note = String::from("自动化任务不能以无沙盒方式运行");
    let refused = RunView { note: Some(note.clone()), ..run("run_last", RunBadge::Failed) };
    let rt = runtime(&props(Some(refused)), Locale::ZhCn);
    assert_eq!(element(&rt, "automation/last-run").label.as_deref(), Some("失败"));
    assert_eq!(element(&rt, "automation/last-run-note").text, Some(note));
    let failed = runtime(&props(Some(run("run_last", RunBadge::Failed))), Locale::ZhCn);
    assert!(failed.find("automation/last-run-note").is_none());
}

#[test]
fn the_list_names_every_task_and_choosing_selects_it() {
    let props = props(None);
    let mut rt = runtime(&props, Locale::ZhCn);
    let list = element(&rt, "automation/tasks");
    assert_eq!((list.role, list.label.as_deref()), ("listbox", Some("自动化任务")));
    let second = element(&rt, "automation/task#1");
    assert_eq!((second.role, second.label.as_deref()), ("option", Some("周报")));
    let intent = press(&mut rt, "automation/task#1").unwrap();
    assert_eq!(intent, UiIntent::Choose { listbox: "automation/tasks", index: 1 });
    assert_eq!(intent_action(&props, intent), Some(FeatureAction::Select(id("auto_周报"))));

    // The selected task is shown in detail; an unknown selection falls back to the first.
    let chosen = ViewProps { selected: Some(id("auto_周报")), ..props.clone() };
    let rt = runtime(&chosen, Locale::ZhCn);
    assert_eq!(element(&rt, "automation/name").text.as_deref(), Some("周报"));
    assert!(rt.find("automation/last-run").is_none(), "a task that never ran has no last-run badge");
    let stale = ViewProps { selected: Some(id("auto_gone")), ..props };
    assert!(matches!(view(&stale).find("automation/name"), Some(Node::Text { text, .. }) if text == "每日简报"));
}

#[test]
fn the_detail_shows_the_schedule_switch_and_last_run() {
    let props = props(Some(run("run_last", RunBadge::Succeeded)));
    let mut rt = runtime(&props, Locale::ZhCn);
    let schedule = element(&rt, "automation/schedule");
    assert_eq!((schedule.role, schedule.label.as_deref()), ("textbox", Some("运行时间")));
    assert_eq!(
        element(&rt, &codepuppy_ui::widgets::preview_text_key("automation/schedule")).text.as_deref(),
        Some("每天 09:00")
    );
    let switch = element(&rt, "automation/enabled");
    assert_eq!((switch.role, switch.label.as_deref()), ("switch", Some("启用任务")));
    assert!(matches!(view(&props).find("automation/enabled"), Some(Node::Switch { on: true, .. })));
    let last = element(&rt, "automation/last-run");
    assert_eq!((last.role, last.label.as_deref()), ("status", Some("已完成")));

    let intent = press(&mut rt, "automation/enabled").unwrap();
    assert_eq!(
        intent_action(&props, intent),
        Some(FeatureAction::SetEnabled { id: id("auto_每日简报"), enabled: false })
    );
    let off = ViewProps { selected: Some(id("auto_周报")), ..props };
    assert_eq!(
        intent_action(&off, UiIntent::Command(ENABLED_COMMAND)),
        Some(FeatureAction::SetEnabled { id: id("auto_周报"), enabled: true })
    );
}

#[test]
fn the_detail_says_when_a_task_runs_next_and_nothing_of_one_that_does_not() {
    let rt = runtime(&props(None), Locale::ZhCn);
    let next = element(&rt, "automation/next-run");
    assert_eq!((next.role, next.label.as_deref()), ("textbox", Some("下次运行")));
    let text = element(&rt, &codepuppy_ui::widgets::preview_text_key("automation/next-run")).text;
    assert_eq!(text.as_deref(), Some("明天 09:00"));
    let off = ViewProps { selected: Some(id("auto_周报")), ..props(None) };
    assert_eq!(view(&off).find("automation/next-run"), None);
}

#[test]
fn all_tasks_are_paused_and_go_on_with_one_button() {
    for (paused, label) in [(false, "全部暂停"), (true, "全部恢复")] {
        let props = ViewProps { paused, ..props(None) };
        let mut rt = runtime(&props, Locale::ZhCn);
        assert_eq!(element(&rt, "automation/pause-all").label.as_deref(), Some(label));
        let intent = press(&mut rt, "automation/pause-all").unwrap();
        assert_eq!(intent_action(&props, intent), Some(FeatureAction::SetPaused(!paused)));
    }
    assert_eq!(view(&empty()).find("automation/pause-all"), None, "there is nothing to pause");
    assert_eq!(intent_action(&empty(), UiIntent::Command(PAUSE_COMMAND)), None);
}

#[test]
fn the_last_run_badge_follows_every_state() {
    for (badge, label, tone) in [
        (RunBadge::Pending, "等待运行", Tone::Neutral),
        (RunBadge::Running, "运行中", Tone::Info),
        (RunBadge::Succeeded, "已完成", Tone::Success),
        (RunBadge::Cancelled, "已取消", Tone::Neutral),
        (RunBadge::BlockedByModeration, "未通过审核", Tone::Warning),
        (RunBadge::Failed, "失败", Tone::Danger),
    ] {
        let props = props(Some(run("run_last", badge)));
        let rt = runtime(&props, Locale::ZhCn);
        assert_eq!(element(&rt, "automation/last-run").label.as_deref(), Some(label), "{badge:?}");
        assert_eq!(tone_of(&view(&props), "automation/last-run"), tone, "{badge:?}");
    }
}

#[test]
fn run_now_and_cancel_follow_whether_a_run_is_active() {
    let idle = props(Some(run("run_last", RunBadge::Failed)));
    let mut rt = runtime(&idle, Locale::ZhCn);
    let run_now = element(&rt, "automation/run-now");
    assert_eq!((run_now.role, run_now.label.as_deref(), run_now.disabled), ("button", Some("立即运行"), false));
    assert!(element(&rt, "automation/cancel-run").disabled);
    let intent = press(&mut rt, "automation/run-now").unwrap();
    assert_eq!(intent, UiIntent::Command("automation.run-now"));
    assert_eq!(intent_action(&idle, intent), Some(FeatureAction::RunNow(id("auto_每日简报"))));
    assert_eq!(press(&mut rt, "automation/cancel-run"), None, "nothing to cancel");
    assert_eq!(intent_action(&idle, UiIntent::Command(CANCEL_RUN_COMMAND)), None);

    for badge in [RunBadge::Pending, RunBadge::Running] {
        let active = props(Some(run("run_live", badge)));
        let mut rt = runtime(&active, Locale::ZhCn);
        assert!(element(&rt, "automation/run-now").disabled, "{badge:?}");
        let cancel = element(&rt, "automation/cancel-run");
        assert_eq!((cancel.label.as_deref(), cancel.disabled), (Some("取消运行"), false));
        let intent = press(&mut rt, "automation/cancel-run").unwrap();
        assert_eq!(
            intent_action(&active, intent),
            Some(FeatureAction::CancelRun(AutomationRunId::new("run_live").unwrap()))
        );
        assert_eq!(intent_action(&active, UiIntent::Command("automation.run-now")), None, "no second start");
    }
}

#[test]
fn the_report_opens_only_for_a_finished_run_and_reruns_nothing() {
    let done = props(Some(run("run_last", RunBadge::Succeeded)));
    let mut rt = runtime(&done, Locale::ZhCn);
    let report = element(&rt, "automation/view-report");
    assert_eq!((report.label.as_deref(), report.disabled), (Some("查看报告"), false));
    let intent = press(&mut rt, "automation/view-report").unwrap();
    let action = intent_action(&done, intent).unwrap();
    assert_eq!(action, FeatureAction::OpenRunReport(AutomationRunId::new("run_last").unwrap()));
    assert!(!matches!(action, FeatureAction::RunNow(_)));
    let note = element(&rt, "automation/report-note");
    assert_eq!((note.role, note.label.as_deref()), ("status", Some("查看报告不会重新运行任务")));

    for badge in
        [RunBadge::Pending, RunBadge::Running, RunBadge::Cancelled, RunBadge::BlockedByModeration, RunBadge::Failed]
    {
        let unfinished = props(Some(run("run_last", badge)));
        let mut rt = runtime(&unfinished, Locale::ZhCn);
        assert!(element(&rt, "automation/view-report").disabled, "{badge:?}");
        assert_eq!(press(&mut rt, "automation/view-report"), None, "{badge:?}");
        assert_eq!(intent_action(&unfinished, UiIntent::Command(VIEW_REPORT_COMMAND)), None, "{badge:?}");
    }
}

#[test]
fn the_history_shows_every_run_state() {
    let props = props(None);
    let mut rt = runtime(&props, Locale::ZhCn);
    let list = element(&rt, "automation/history");
    assert_eq!((list.role, list.label.as_deref()), ("list", Some("运行记录")));
    let tree = view(&props);
    for (index, (label, status, tone)) in [
        ("12-21 09:00", "等待运行", Tone::Neutral),
        ("12-20 09:00", "运行中", Tone::Info),
        ("12-19 09:00", "已完成", Tone::Success),
        ("12-18 09:00", "已取消", Tone::Neutral),
        ("12-17 09:00", "未通过审核", Tone::Warning),
        ("12-16 09:00", "失败", Tone::Danger),
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(element(&rt, &format!("automation/run-{index}-label")).text.as_deref(), Some(label));
        let badge = element(&rt, &format!("automation/run-{index}-status"));
        assert_eq!((badge.role, badge.label.as_deref()), ("status", Some(status)), "row {index}");
        assert_eq!(tone_of(&tree, &format!("automation/run-{index}-status")), tone, "row {index}");
        let report = element(&rt, &format!("automation/run-{index}-report"));
        assert_eq!(report.disabled, status != "已完成", "row {index}");
    }

    let intent = press(&mut rt, "automation/run-2-report").unwrap();
    assert_eq!(intent, UiIntent::Command("automation.run-2.view-report"));
    assert_eq!(
        intent_action(&props, intent),
        Some(FeatureAction::OpenRunReport(AutomationRunId::new("run_4").unwrap()))
    );
    assert_eq!(press(&mut rt, "automation/run-5-report"), None, "a failed run has no report");
    assert_eq!(intent_action(&props, UiIntent::Command("automation.run-5.view-report")), None);
    assert_eq!(intent_action(&props, UiIntent::Command("automation.run-9.view-report")), None, "no such row");
}

#[test]
fn the_history_draws_every_run_the_domain_keeps() {
    let mut props = props(None);
    props.history = (0..HISTORY_ROWS)
        .map(|index| history_row(&format!("run_{index}"), RunBadge::Succeeded, &format!("#{index}")))
        .collect();
    let tree = view(&props);
    let Some(Node::VirtualList { items, total_count, .. }) = tree.find("automation/history") else { panic!() };
    assert_eq!((items.len(), *total_count), (HISTORY_ROWS, HISTORY_ROWS));
    let last = HISTORY_ROWS - 1;
    assert_eq!(
        intent_action(&props, UiIntent::Command("automation.run-99.view-report")),
        Some(FeatureAction::OpenRunReport(AutomationRunId::new(format!("run_{last}")).unwrap()))
    );
}

#[test]
fn the_cloud_jobs_of_the_last_run_show_their_progress_and_their_end() {
    let last = |badge| props(Some(run("run_last", badge)));
    assert!(runtime(&last(RunBadge::Succeeded), Locale::ZhCn).find("automation/cloud").is_none(), "none was started");

    for (state, label, tone) in [
        (RunBadge::Pending, "等待运行", Tone::Neutral),
        (RunBadge::Running, "运行中", Tone::Info),
        (RunBadge::Succeeded, "已完成", Tone::Success),
        (RunBadge::Failed, "失败", Tone::Danger),
        (RunBadge::Cancelled, "已取消", Tone::Neutral),
    ] {
        let jobs = vec![cloud_job("job_8", Some((3, 5)), Some(state)), cloud_job("job_7", None, None)];
        let props = ViewProps { cloud_jobs: jobs, ..last(RunBadge::Running) };
        let rt = runtime(&props, Locale::ZhCn);
        let group = element(&rt, "automation/cloud");
        assert_eq!((group.role, group.label.as_deref()), ("group", Some("云端执行进度")));
        assert_eq!(element(&rt, "automation/cloud-0-job").text.as_deref(), Some("job_8 · 3/5"));
        let status = element(&rt, "automation/cloud-0-status");
        assert_eq!((status.role, status.label.as_deref()), ("status", Some(label)));
        assert_eq!(tone_of(&view(&props), "automation/cloud-0-status"), tone, "{state:?}");
        // The run's own state is not the job's.
        assert_eq!(element(&rt, "automation/last-run").label.as_deref(), Some("运行中"));
        // A job nothing is known of any more is named without a state.
        assert_eq!(element(&rt, "automation/cloud-1-job").text.as_deref(), Some("job_7"));
        assert!(rt.find("automation/cloud-1-status").is_none());
    }
}

#[test]
fn english_labels_resolve() {
    let props = props(Some(run("run_last", RunBadge::Running)));
    let rt = runtime(&props, Locale::EnUs);
    assert_eq!(element(&rt, "automation/run-now").label.as_deref(), Some("Run now"));
    assert_eq!(element(&rt, "automation/cancel-run").label.as_deref(), Some("Cancel run"));
    assert_eq!(element(&rt, "automation/last-run").label.as_deref(), Some("Running"));
    assert_eq!(element(&rt, "automation/history").label.as_deref(), Some("Run history"));
}

#[test]
fn intents_from_elsewhere_do_nothing() {
    let props = props(Some(run("run_last", RunBadge::Succeeded)));
    assert_eq!(intent_action(&props, UiIntent::Command("settings.repair")), None);
    assert_eq!(intent_action(&props, UiIntent::Choose { listbox: "account/edition", index: 0 }), None);
    assert_eq!(intent_action(&props, UiIntent::Choose { listbox: "automation/tasks", index: 7 }), None);
}
