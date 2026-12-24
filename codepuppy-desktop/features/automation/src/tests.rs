//! The list and the pages of the automations rendered headlessly, and what their presses mean.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use codepuppy_contracts::entities::{AutomationId, AutomationRunId, CloudJobId};
use codepuppy_ui::components::{SaveStatus, menu_item_key};
use codepuppy_ui::host::{Cx, El, ElementInfo, Env, Key, KeyEvent, Mods, Runtime};
use codepuppy_ui::{
    ChoiceLabel, DesktopTheme, I18nCatalog, IconName, Locale, Node, RenderContext, ThemeChoice, Tone, UiIntent,
    render_node,
};

use super::*;

fn id(value: &str) -> AutomationId {
    AutomationId::new(value).unwrap()
}

fn run_id(value: &str) -> AutomationRunId {
    AutomationRunId::new(value).unwrap()
}

fn choice(offered: &[&str], chosen: usize) -> ChoiceView {
    ChoiceView { offered: offered.iter().map(|words| (*words).to_owned()).collect(), chosen: Some(chosen) }
}

fn row(name: &str, status: Status, is_in_cloud: bool) -> TaskRow {
    let (id, detail) = (id(name), String::from("明天 09:00"));
    TaskRow { id, name: name.to_owned(), detail, status, is_in_cloud, is_shown: name == "daily" }
}

fn side() -> SideView {
    SideView {
        list: SideList::Tasks(vec![row("daily", Status::Success, false), row("weekly", Status::Idle, true)]),
        paused: Some(Toggle::default()),
        filter: TaskFilter::All,
        counts: [2, 1, 1],
        login: Some(Toggle::default()),
        login_waits: false,
    }
}

fn settings() -> SettingsView {
    SettingsView {
        plan: PlanView {
            repeat: choice(&["每天", "每周", "每月", "每隔一段时间"], 1),
            weekday: Some(choice(&["周一", "周二"], 0)),
            day: Some(choice(&["1 日", "2 日"], 1)),
            every: Some(choice(&["15 分钟", "1 小时"], 1)),
            clock: Some(choice(&["09:00", "09:30"], 0)),
        },
        in_cloud: false,
        is_signed_in: true,
        project: Some(String::from("shop")),
        notify: true,
        limit: Some(choice(&["5 分钟", "10 分钟"], 1)),
        rows: Vec::new(),
    }
}

fn run(value: &str, status: Status, word: Message) -> RunView {
    let is_running = status == Status::Running;
    RunView {
        run: RunRef::Here(run_id(value)),
        started: String::from("今天 09:00"),
        time: String::from("02:14"),
        result: String::from("合并了三个请求"),
        cloud_jobs: Vec::new(),
        is_running,
        has_result: status == Status::Success,
        has_chat: !is_running,
        standing: Standing { status, word },
    }
}

fn task(tab: DetailTab) -> TaskView {
    TaskView {
        id: id("daily"),
        name: String::from("每日站会摘要"),
        is_in_cloud: false,
        state: TaskState::Waiting,
        schedule: String::from("每天 09:00"),
        enabled: Toggle { is_on: true, is_busy: false },
        is_starting: false,
        remark: None,
        next_run: String::from("明天 09:00"),
        succeeded: Some(String::from("1 / 2")),
        average: Some(String::from("2 分 14 秒")),
        tab,
        runs: RunsView {
            rows: vec![
                run("run_2", Status::Success, Message::AutomationRunSucceeded),
                run("run_1", Status::Error, Message::AutomationRunFailed),
            ],
            counts: Some(String::from("已结束 2 次")),
            is_cut: true,
        },
        content: ContentView { name: String::from("每日站会摘要"), prompt: String::from("汇总") },
        settings: settings(),
    }
}

fn new(reading: Reading) -> NewView {
    NewView {
        sentence: String::from("每天早上 9 点，汇总"),
        reading,
        templates: vec![(String::from("每日站会摘要"), IconName::Message), (String::from("周报"), IconName::Globe)],
        template: Some(0),
        settings: SettingsView { limit: None, ..settings() },
        upcoming: vec![String::from("12 月 23 日 周三 09:00")],
        asks_clock: false,
        failure: None,
        is_busy: false,
    }
}

fn on(page: PageView) -> ViewProps {
    ViewProps { part: Part::Page, side: side(), page }
}

/// The list left of the page of `props`.
fn beside(props: &ViewProps) -> Node {
    view(&ViewProps { part: Part::Side, ..props.clone() })
}

fn shows(task: TaskView) -> ViewProps {
    on(PageView::Task(Box::new(task)))
}

struct Window {
    node: Node,
    intents: Vec<UiIntent>,
}

fn window_view(window: &Window, cx: &mut Cx<Window>) -> El {
    let theme = DesktopTheme::for_env(ThemeChoice::Light, cx.env(), 14);
    let catalog = I18nCatalog::new(Locale::ZhCn);
    render_node(&window.node, RenderContext { catalog: &catalog, theme: &theme }, |w: &mut Window, intent| {
        w.intents.push(intent);
    })
}

fn runtime(node: Node) -> Runtime<Window> {
    let window = Window { node, intents: Vec::new() };
    let mut rt = Runtime::new(window, window_view, (900.0, 1600.0), Env::new(false, 2.0));
    rt.frame(0.0);
    rt
}

fn element(rt: &Runtime<Window>, key: &str) -> Option<ElementInfo> {
    rt.elements().into_iter().find(|info| info.key.as_deref() == Some(key))
}

fn text(rt: &Runtime<Window>, key: &str) -> Option<String> {
    element(rt, key).and_then(|info| info.text)
}

fn press(rt: &mut Runtime<Window>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} is not drawn"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
    rt.settle_all();
    rt.frame(0.0);
}

/// What the presses so far mean on the page of `props`.
fn meant(rt: &mut Runtime<Window>, props: &ViewProps) -> Vec<FeatureAction> {
    std::mem::take(&mut rt.state.intents)
        .into_iter()
        .map(|intent| intent_action(props, intent).unwrap_or_else(|| panic!("{intent:?} means nothing")))
        .collect()
}

/// Presses `key` of what is drawn from `props`, on the page or in the sidebar.
fn pressed(props: &ViewProps, key: &str) -> Vec<FeatureAction> {
    let drawn = [view(props), beside(props)].into_iter().find(|node| runtime(node.clone()).find(key).is_some());
    let mut rt = runtime(drawn.unwrap_or_else(|| panic!("{key} is not drawn")));
    press(&mut rt, key);
    meant(&mut rt, props)
}

#[test]
fn every_state_is_well_formed_and_has_words_in_both_languages() {
    let cloud = SettingsView { in_cloud: true, is_signed_in: false, project: None, ..settings() };
    let failed = |row| RowState { row, status: SaveStatus::Error, why: Some(Message::AutomationNameBlank.into()) };
    let mut pages = vec![PageView::Loading, PageView::Unreadable, PageView::New(Box::default())];
    pages.extend(TaskFilter::ALL.map(PageView::NoneHere));
    let readings = [
        Reading::Nothing,
        Reading::Heard(String::from("已识别为 每天 09:00")),
        Reading::NoSuchTime(String::from("未识别的时刻")),
        Reading::NoTime { is_asked: false },
        Reading::NoTime { is_asked: true },
    ];
    pages.extend(readings.map(|reading| PageView::New(Box::new(new(reading)))));
    pages.push(PageView::New(Box::new(NewView {
        asks_clock: true,
        failure: Some(Message::AutomationPromptBlank.into()),
        settings: cloud.clone(),
        ..new(Reading::Nothing)
    })));
    let running =
        |is_stopping| TaskState::Running { run: run_id("run_2"), time: String::from("运行中 02:14"), is_stopping };
    for tab in DetailTab::ALL {
        for state in [TaskState::Waiting, TaskState::Paused, running(false), running(true)] {
            let settings = SettingsView {
                rows: [Row::When, Row::Place, Row::Name, Row::Prompt].map(failed).to_vec(),
                ..if tab == DetailTab::Runs { cloud.clone() } else { settings() }
            };
            let remark = Some(Remark { tone: Tone::Warning, words: Message::AutomationWakesRefused });
            let job = CloudJobView {
                words: String::from("job_1 · 3/5"),
                standing: Some(Standing { status: Status::Running, word: Message::AutomationRunRunning }),
            };
            let mut task = TaskView { state, settings, remark, is_in_cloud: tab == DetailTab::Runs, ..task(tab) };
            task.runs.rows[0].cloud_jobs = vec![job.clone(), CloudJobView { standing: None, ..job }];
            pages.push(PageView::Task(Box::new(task)));
        }
        let never = TaskView { succeeded: None, average: None, runs: RunsView::default(), ..task(tab) };
        pages.push(PageView::Task(Box::new(never)));
    }
    let mut sides = vec![side(), SideView { login_waits: true, ..side() }];
    let lists = [SideList::Loading, SideList::Unreadable, SideList::Tasks(Vec::new())];
    sides.extend(lists.map(|list| SideView { list, paused: None, login: None, ..side() }));
    let drawn = pages.into_iter().map(|page| view(&on(page)));
    let drawn = drawn.chain(sides.into_iter().map(|side| beside(&ViewProps { side, ..on(PageView::Loading) })));
    for tree in drawn {
        assert_eq!(tree.validate(), Ok(()));
        for locale in Locale::ALL {
            assert_eq!(I18nCatalog::new(locale).missing_keys(&tree), Vec::<&str>::new(), "{locale:?}");
        }
        runtime(tree);
    }
}

#[test]
fn the_list_names_every_automation_with_what_is_next_and_goes_to_the_one_pressed() {
    let props = on(PageView::Loading);
    let rt = runtime(beside(&props));
    let words = ["automation/task#0:name", "automation/task#0:detail"].map(|key| text(&rt, key).unwrap());
    assert_eq!(words, ["daily", "明天 09:00"]);
    let cloud = |index: usize| element(&rt, &format!("automation/task#{index}:cloud")).is_some();
    assert_eq!((cloud(0), cloud(1)), (false, true));

    assert_eq!(pressed(&props, "automation/task#1"), [FeatureAction::Select(id("weekly"))]);
    assert_eq!(pressed(&props, "automation/filter#2"), [FeatureAction::Filter(TaskFilter::Cloud)]);
    assert_eq!(pressed(&props, "automation/new"), [FeatureAction::StartNew]);
    assert_eq!(pressed(&props, "automation/login"), [FeatureAction::SetLogin(true)]);
    assert_eq!(pressed(&props, "automation/pause-all"), [FeatureAction::SetPaused(true)]);

    let is_on = Some(Toggle { is_on: true, is_busy: false });
    let side = SideView { paused: is_on, login: is_on, login_waits: true, ..side() };
    let props = ViewProps { side, ..on(PageView::NoneHere(TaskFilter::Cloud)) };
    assert_eq!(pressed(&props, "automation/pause-all"), [FeatureAction::SetPaused(false)]);
    assert_eq!(pressed(&props, "automation/login"), [FeatureAction::SetLogin(false)]);
    assert_eq!(pressed(&props, "automation/login-allow"), [FeatureAction::AllowLogin]);
    assert_eq!(pressed(&props, "automation/none-all"), [FeatureAction::Filter(TaskFilter::All)]);
    assert_eq!(pressed(&props, "automation/none-new"), [FeatureAction::StartNew]);
}

#[test]
fn a_control_whose_press_is_on_its_way_takes_no_second_one() {
    let busy = Toggle { is_on: true, is_busy: true };
    let side = SideView { paused: Some(busy), login: Some(busy), ..side() };
    let task = TaskView { enabled: busy, is_starting: true, ..task(DetailTab::Runs) };
    let props = ViewProps { side, ..on(PageView::Task(Box::new(task))) };
    for key in ["automation/pause-all", "automation/login", "automation/enabled", "automation/run-now"] {
        assert_eq!(pressed(&props, key), [], "{key}");
    }
    let props = on(PageView::New(Box::new(NewView { is_busy: true, ..new(Reading::Nothing) })));
    assert_eq!(pressed(&props, "automation/new-create"), []);
}

#[test]
fn the_page_of_an_automation_switches_runs_and_removes_it() {
    let props = shows(task(DetailTab::Runs));
    let daily = || id("daily");
    let off = FeatureAction::SetEnabled { id: daily(), enabled: false };
    assert_eq!(pressed(&props, "automation/enabled"), [off]);
    assert_eq!(pressed(&props, "automation/run-now"), [FeatureAction::RunNow(daily())]);
    assert_eq!(pressed(&props, "automation/tab#2"), [FeatureAction::ShowTab(DetailTab::Settings)]);
    assert_eq!(pressed(&props, "automation/all-runs"), [FeatureAction::ShowAllRuns]);
    let command = UiIntent::Command("automation.run-now");
    assert_eq!(intent_action(&props, command), Some(FeatureAction::RunNow(daily())), "from the menu bar too");
    assert_eq!(intent_action(&on(PageView::Loading), command), None);

    let mut rt = runtime(view(&props));
    press(&mut rt, "automation/more");
    press(&mut rt, &menu_item_key("automation/more", 0));
    assert_eq!(meant(&mut rt, &props), [FeatureAction::Delete(daily())]);

    // While it runs there is a way to stop it where there was one to start it.
    let state = TaskState::Running { run: run_id("run_3"), time: String::from("运行中 00:04"), is_stopping: false };
    let props = shows(TaskView { state, ..task(DetailTab::Runs) });
    let rt = runtime(view(&props));
    assert_eq!(text(&rt, "automation/state").as_deref(), Some("运行中 00:04"));
    assert!(rt.find("automation/run-now").is_none());
    assert_eq!(pressed(&props, "automation/stop-run"), [FeatureAction::CancelRun(run_id("run_3"))]);
}

#[test]
fn a_run_of_the_table_offers_what_can_be_done_with_it() {
    let mut shown = task(DetailTab::Runs);
    shown.runs.rows.insert(0, run("run_3", Status::Running, Message::AutomationRunRunning));
    shown.state =
        TaskState::Running { run: run_id("run_3"), time: String::from("运行中 00:04"), is_stopping: false };
    let cloud = RunView {
        run: RunRef::InCloud(CloudJobId::new("job_1").unwrap()),
        has_chat: false,
        ..run("run_0", Status::Success, Message::AutomationRunSucceeded)
    };
    shown.runs.rows.push(cloud);
    let props = shows(shown);
    let from_menu = |row: usize, entry: usize| {
        let mut rt = runtime(view(&props));
        let menu = format!("automation/run-{row}-menu");
        press(&mut rt, &menu);
        press(&mut rt, &menu_item_key(&menu, entry));
        meant(&mut rt, &props)
    };
    assert_eq!(from_menu(0, 0), [FeatureAction::CancelRun(run_id("run_3"))]);
    assert_eq!(from_menu(1, 0), [FeatureAction::OpenRunChat(run_id("run_2"))]);
    assert_eq!(pressed(&props, "automation/result#1"), [FeatureAction::ShowResult(RunRef::Here(run_id("run_2")))]);
    let made = RunRef::InCloud(CloudJobId::new("job_1").unwrap());
    assert_eq!(pressed(&props, "automation/result#3"), [FeatureAction::ShowResult(made)]);
    let rt = runtime(view(&props));
    assert!(rt.find("automation/result#0").is_none() && rt.find("automation/result#2").is_none());
    assert_eq!(from_menu(1, 2), [], "one run at a time");

    // The list that stayed open is that of the next page too.
    let props = shows(task(DetailTab::Runs));
    let mut rt = runtime(view(&props));
    press(&mut rt, &menu_item_key("automation/run-1-menu", 2));
    assert_eq!(meant(&mut rt, &props), [FeatureAction::RunNow(id("daily"))]);
}

#[test]
fn the_texts_are_saved_when_the_keyboard_leaves_them_and_the_name_by_return_too() {
    let props = shows(task(DetailTab::Content));
    let mut rt = runtime(view(&props));
    press(&mut rt, TextInput::Prompt.key());
    press(&mut rt, TextInput::Name.key());
    assert_eq!(meant(&mut rt, &props), [FeatureAction::SavePrompt(id("daily"))]);
    rt.key(KeyEvent { key: Key::Enter, mods: Mods::NONE });
    rt.frame(1.0 / 60.0);
    assert_eq!(meant(&mut rt, &props), [FeatureAction::SaveName(id("daily"))]);
    assert_eq!(TextInput::ALL.map(TextInput::is_multiline), [true, false, true]);
    assert_eq!(TextInput::ALL.map(|input| TextInput::from_key(input.key())), TextInput::ALL.map(Some));
}

#[test]
fn a_setting_is_chosen_the_same_way_for_a_new_automation_and_for_one_there_is() {
    let made = shows(task(DetailTab::Settings));
    let fresh = on(PageView::New(Box::new(new(Reading::Nothing))));
    let presses = [
        ("automation/repeat", Some(3), Setting::When(PlanPart::Repeat, 3)),
        ("automation/weekday", Some(1), Setting::When(PlanPart::Weekday, 1)),
        ("automation/month-day", Some(0), Setting::When(PlanPart::Day, 0)),
        ("automation/every", Some(0), Setting::When(PlanPart::Every, 0)),
        ("automation/clock", Some(1), Setting::When(PlanPart::Clock, 1)),
        ("automation/place#1", None, Setting::InCloud(true)),
        ("automation/project", None, Setting::Project),
        ("automation/notify", None, Setting::Notify(false)),
    ];
    for (props, id) in [(&made, Some(id("daily"))), (&fresh, None)] {
        for (key, option, setting) in presses {
            let mut rt = runtime(view(props));
            press(&mut rt, key);
            if let Some(option) = option {
                press(&mut rt, &format!("{key}#{option}"));
            }
            assert_eq!(meant(&mut rt, props), [FeatureAction::Set { id: id.clone(), setting }], "{key}");
        }
    }
    assert!(runtime(view(&fresh)).find("automation/limit").is_none(), "a new one is not asked that");
    let mut rt = runtime(view(&made));
    press(&mut rt, "automation/limit");
    press(&mut rt, "automation/limit#0");
    let setting = Setting::Limit(0);
    assert_eq!(meant(&mut rt, &made), [FeatureAction::Set { id: Some(id("daily")), setting }]);
}

#[test]
fn a_row_says_why_it_was_not_saved_and_tries_again() {
    let why: ChoiceLabel = Message::AutomationCloudTooTight.into();
    let rows = vec![RowState { row: Row::When, status: SaveStatus::Error, why: Some(why) }];
    let props = shows(TaskView { settings: SettingsView { rows, ..settings() }, ..task(DetailTab::Settings) });
    let rt = runtime(view(&props));
    let why = I18nCatalog::new(Locale::ZhCn).text(Message::AutomationCloudTooTight);
    assert!(rt.elements().iter().any(|info| info.text.as_deref() == Some(why)));
    let again = UiIntent::Choose { listbox: "automation/save-again", index: Row::When as usize };
    let action = FeatureAction::SaveAgain { id: id("daily"), row: Row::When };
    assert_eq!(intent_action(&props, again), Some(action));
}

#[test]
fn what_runs_in_the_cloud_needs_an_account_and_notifies_nobody_here() {
    let cloud = SettingsView { in_cloud: true, is_signed_in: false, ..settings() };
    let props = shows(TaskView { settings: cloud.clone(), ..task(DetailTab::Settings) });
    assert_eq!(pressed(&props, "automation/sign-in"), [FeatureAction::SignIn]);
    let rt = runtime(view(&props));
    assert!(rt.find("automation/notify").is_none() && rt.find("automation/limit").is_none());
    let settings = SettingsView { is_signed_in: true, ..cloud };
    let rt = runtime(view(&shows(TaskView { settings, ..task(DetailTab::Settings) })));
    assert!(rt.find("automation/sign-in").is_none());
}

#[test]
fn a_new_automation_waits_for_a_time_of_the_day_and_a_model_is_only_asked_by_a_press() {
    let waits = on(PageView::New(Box::new(NewView { asks_clock: true, ..new(Reading::Nothing) })));
    assert_eq!(pressed(&waits, "automation/new-create"), []);
    assert_eq!(pressed(&waits, "automation/new-cancel"), [FeatureAction::CancelNew]);
    assert_eq!(pressed(&waits, "automation/template#1"), [FeatureAction::UseTemplate(1)]);

    let props = on(PageView::New(Box::new(new(Reading::NoTime { is_asked: false }))));
    assert_eq!(pressed(&props, "automation/ask-model"), [FeatureAction::AskModel]);
    assert_eq!(pressed(&props, "automation/new-create"), [FeatureAction::Create], "every day at nine then");
    let props = on(PageView::New(Box::new(new(Reading::NoTime { is_asked: true }))));
    assert_eq!(pressed(&props, "automation/ask-model"), [], "it is being asked");
    let props = on(PageView::New(Box::new(new(Reading::Heard(String::from("已识别为 每天 09:00"))))));
    assert!(runtime(view(&props)).find("automation/ask-model").is_none());
}
