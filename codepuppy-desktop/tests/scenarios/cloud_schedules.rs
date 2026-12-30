//! Automations the cloud starts (T11, EP-09): the Production composition behind a real headless window, against a
//! platform of the test that keeps schedules as alpha-platform does ([`entrypoints::Schedules`]). What counts is
//! what the cloud has afterwards, what the ledger says and that this computer starts none of them itself.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/entrypoints.rs"]
mod entrypoints;
#[path = "../support/wave1.rs"]
mod fixtures;
#[path = "../support/packages.rs"]
mod packages;
#[path = "../support/production.rs"]
mod production;
#[path = "../support/rail.rs"]
mod rail;
#[path = "../support/desktop.rs"]
mod support;
#[path = "../support/wave2.rs"]
mod wave2;

use std::path::PathBuf;
use std::sync::Arc;

use codepuppy_automation::{AutomationTask, ScheduleSpec};
use codepuppy_desktop::bindings::sidebar::{NEW_KEY, PAUSE_KEY, task_key};
use codepuppy_desktop::{DesktopHost, PlatformWriteHardening, Surface, WindowShell};
use codepuppy_storage::{AutomationsFileStore, resolve_data_layout};
use codepuppy_ui::Message;
use codepuppy_ui::components::menu_item_key;
use codepuppy_ui::host::{Env, Runtime};
use feature_automation::TextInput;
use feature_workspace::WorkspaceTab;
use serde_json::{Value, json};

use entrypoints::*;
use production::{account_of, poll_until};
use support::*;

/// High enough that the page of a new automation fits.
const WINDOW: (f32, f32) = (1280.0, 2000.0);
const DAY: u32 = 86_400_000;
const DAILY: &str = "每天 9 点总结昨天的新闻";
const PLACE_CLOUD: &str = "automation/place#1";
const PLACE_HERE: &str = "automation/place#0";
/// What tries to move it again when that did not work.
const AGAIN_PLACE: &str = "automation/place-row:retry";
const LIST: &str = "GET /v1/cloud/schedules";
const JOB_FILES: &str = "GET /v1/cloud/jobs/job_1/artifacts";

/// The desktop of somebody signed in, on the automations page.
fn opened_on(world: &World) -> (DesktopHost, Runtime<WindowShell>) {
    let host = world.start();
    let mut rt = opened(host.open_window(Surface::Account).headless(WINDOW, Env::new(false, 2.0)));
    settled(&mut rt);
    if host.account_snapshot().is_none_or(|account| account.account.is_none()) {
        sign_in(world, &mut rt, "account/sign-in", "acct_a");
    }
    go(&mut rt, Surface::Automations);
    (host, rt)
}

/// Every key of the page with what it says, for a failure.
fn page(rt: &Runtime<WindowShell>) -> Vec<(String, String)> {
    drawn(rt).into_iter().filter(|(key, _)| key.starts_with("automation/")).collect()
}

/// Whether the page says `words` anywhere.
fn reads(rt: &Runtime<WindowShell>, words: &str) -> bool {
    rt.elements().iter().any(|element| element.text.as_deref() == Some(words))
}

/// Writes `sentence` on the page of a new automation and makes it, in the cloud or here.
fn make(rt: &mut Runtime<WindowShell>, sentence: &str, in_cloud: bool) {
    if element(rt, TextInput::Sentence.key()).is_none() {
        press(rt, NEW_KEY);
    }
    if value(rt, TextInput::Sentence.key()).is_empty() {
        fill(rt, TextInput::Sentence.key(), sentence);
    }
    press(rt, if in_cloud { PLACE_CLOUD } else { PLACE_HERE });
    press(rt, "automation/new-create");
    settled(rt);
}

/// What the page asked for came to its end.
fn settled(rt: &mut Runtime<WindowShell>) {
    until(rt, "the end of the presses", |rt| host_of(rt).pending_background_jobs() == 0);
    until(rt, "the end of what followed", |rt| host_of(rt).pending_background_jobs() == 0);
}

fn tasks(host: &DesktopHost) -> Vec<AutomationTask> {
    host.automation_snapshot().unwrap().tasks
}

/// Where the automations are on the disk.
fn ledger(world: &World) -> PathBuf {
    let layout = resolve_data_layout(&world.root.layout()).unwrap();
    AutomationsFileStore::new(&layout, Arc::new(PlatformWriteHardening)).ledger_path()
}

fn written(world: &World) -> Value {
    serde_json::from_slice(&std::fs::read(ledger(world)).unwrap()).unwrap()
}

/// The schedule the ledger names for the first automation; `None` for one this computer starts.
fn place(world: &World) -> Option<String> {
    written(world)["tasks"][0]["cloud"]["schedule"].as_str().map(str::to_owned)
}

fn kept(world: &World) -> Vec<Value> {
    world.platform.state().schedules.kept.clone()
}

/// The lines of the changes that arrived since this was asked last.
fn changes(world: &World) -> Vec<String> {
    std::mem::take(&mut world.platform.state().schedules.changes).into_iter().map(|(line, _)| line).collect()
}

fn fates(world: &World, fates: &[Fate]) {
    world.platform.state().schedules.fates.extend(fates);
}

/// Time passes with the application open.
fn pass(world: &World, rt: &mut Runtime<WindowShell>, millis: u32) {
    world.clock.advance_millis(millis);
    host_of(rt).on_system_wake();
    settled(rt);
}

#[test]
fn an_automation_in_the_cloud_starts_there_and_never_here() {
    let world = World::new("cloud-made");
    let (host, mut rt) = opened_on(&world);
    make(&mut rt, DAILY, true);
    let there = kept(&world);
    assert_eq!(there.len(), 1, "{:?}", page(&rt));
    assert_eq!((&there[0]["cron"], &there[0]["enabled"]), (&json!("0 9 * * *"), &json!(true)));
    assert_eq!(there[0]["envelope"]["input"], json!({ "question": tasks(&host)[0].prompt }));
    assert_eq!(place(&world).as_deref(), Some("sch_1"));
    // Whatever is due, today and when the computer comes back after days.
    for _ in 0..3 {
        pass(&world, &mut rt, DAY);
    }
    host.shutdown(PATIENCE);
    drop((rt, host));
    let (host, mut rt) = opened_on(&world);
    pass(&world, &mut rt, DAY);
    assert_eq!(runs_of(&host), []);
    assert_eq!(world.engine.state().posted, Vec::<Value>::new(), "no engine was told to run it");
    assert_eq!(changes(&world), ["POST /v1/cloud/schedules"]);
    world.nothing_left_this_computer();
}

#[test]
fn a_lost_answer_makes_no_second_schedule_and_a_lost_request_none() {
    let world = World::new("cloud-lost");
    let (host, mut rt) = opened_on(&world);
    fates(&world, &[Fate::Lost, Fate::AnswerLost]);
    make(&mut rt, DAILY, true);
    assert_eq!((kept(&world).len(), tasks(&host).len()), (0, 0));
    let no_answer = said(&rt, Message::AutomationCloudNoAnswer);
    assert!(reads(&rt, &no_answer), "{:?}", page(&rt));
    assert_eq!(value(&rt, TextInput::Sentence.key()), DAILY, "what was written stays");
    make(&mut rt, DAILY, true);
    assert_eq!((kept(&world).len(), tasks(&host).len()), (1, 1), "{:?}", page(&rt));
    assert_eq!(place(&world).as_deref(), Some("sch_1"));
    assert_eq!(changes(&world), ["POST /v1/cloud/schedules"]);
}

/// The same for whatever changes one: when nobody heard the answer, the cloud is asked how it has it now.
#[test]
fn a_change_whose_answer_got_lost_is_looked_up_and_stands_on_both_sides() {
    let world = World::new("cloud-unheard");
    let (host, mut rt) = opened_on(&world);
    for sentence in [DAILY, "每周一 10 点整理周报"] {
        make(&mut rt, sentence, true);
    }
    press(&mut rt, &task_key(&tasks(&host)[0].id));
    press(&mut rt, "automation/tab#1");
    fates(&world, &[Fate::AnswerLost]);
    fill(&mut rt, TextInput::Prompt.key(), "，每条一句");
    press(&mut rt, "automation/tab#2");
    settled(&mut rt);
    let told = kept(&world)[0]["envelope"]["input"]["question"].clone();
    assert!(told.as_str().unwrap().ends_with("，每条一句"), "{told}");
    assert_eq!(told, json!(tasks(&host)[0].prompt), "{:?}", page(&rt));

    fates(&world, &[Fate::Done, Fate::AnswerLost]);
    press(&mut rt, PAUSE_KEY);
    settled(&mut rt);
    let on = kept(&world).iter().filter(|kept| kept["enabled"] == true).count();
    assert_eq!((on, host.automation_snapshot().unwrap().paused), (0, true), "{:?}", drawn(&rt));

    fates(&world, &[Fate::AnswerLost]);
    press(&mut rt, "automation/more");
    press(&mut rt, &menu_item_key("automation/more", 0));
    settled(&mut rt);
    assert_eq!((kept(&world).len(), tasks(&host).len()), (1, 1), "{:?}", drawn(&rt));
}

/// Nobody would know of a schedule whose automation could not be written.
/// Under Ruling #8, an unwritable ledger before creation prevents sending POST; if the ledger becomes
/// unwritable only after the pre-write succeeded, the created schedule is taken back immediately.
#[test]
fn a_schedule_whose_automation_cannot_be_written_is_ended_again() {
    let world = World::new("cloud-unwritten");
    let (host, mut rt) = opened_on(&world);
    let obstacle = ledger(&world).join("in the way");
    std::fs::create_dir_all(&obstacle).unwrap();
    make(&mut rt, DAILY, true);
    assert_eq!(changes(&world), Vec::<String>::new(), "Ruling #8: no POST leaves when pre-write fails");
    assert_eq!((kept(&world).len(), tasks(&host).len()), (0, 0), "{:?}", page(&rt));
    assert!(element(&rt, "automation/new-failure").is_some(), "{:?}", page(&rt));

    std::fs::remove_dir_all(ledger(&world)).unwrap();
    let gate = holds_changes(&world);
    press_only(&mut rt, "automation/new-create");
    wait_cloud(&mut rt, &gate);
    std::fs::remove_file(ledger(&world)).unwrap();
    std::fs::create_dir_all(&obstacle).unwrap();
    gate.open();
    settled(&mut rt);
    assert_eq!(changes(&world), ["POST /v1/cloud/schedules", "DELETE /v1/cloud/schedules/sch_1"]);
    assert_eq!((kept(&world).len(), tasks(&host).len()), (0, 0), "{:?}", page(&rt));
    assert!(element(&rt, "automation/new-failure").is_some(), "{:?}", page(&rt));
}

#[test]
fn a_change_the_cloud_refuses_changes_nothing_here_and_can_be_tried_again() {
    let world = World::new("cloud-changed");
    let (host, mut rt) = opened_on(&world);
    make(&mut rt, DAILY, true);
    changes(&world);
    press(&mut rt, "automation/tab#1");
    let before = tasks(&host)[0].prompt.clone();
    fates(&world, &[Fate::Refused(413, "control_envelope_too_large")]);
    fill(&mut rt, TextInput::Prompt.key(), "，每条一句");
    press(&mut rt, "automation/tab#2");
    settled(&mut rt);
    press(&mut rt, "automation/tab#1");
    assert_eq!(tasks(&host)[0].prompt, before);
    assert_eq!(kept(&world)[0]["envelope"]["input"]["question"], json!(before));
    let too_long = said(&rt, Message::AutomationCloudTooLong);
    assert!(reads(&rt, &too_long), "{:?}", page(&rt));
    // Leaving the field once more tries it again.
    press(&mut rt, TextInput::Prompt.key());
    press(&mut rt, "automation/tab#2");
    settled(&mut rt);
    let after = tasks(&host)[0].prompt.clone();
    assert!(after != before && after.ends_with("，每条一句"), "{after}: {:?}", page(&rt));
    assert_eq!(kept(&world)[0]["envelope"]["input"]["question"], json!(after));
    assert_eq!(changes(&world), ["PATCH /v1/cloud/schedules/sch_1"; 2]);
}

#[test]
fn pausing_all_turns_every_schedule_or_none() {
    let world = World::new("cloud-paused");
    let (host, mut rt) = opened_on(&world);
    for sentence in [DAILY, "每周一 10 点整理周报", "每天 20 点检查备份"] {
        make(&mut rt, sentence, true);
    }
    make(&mut rt, "每小时看一次邮件", false);
    assert_eq!((kept(&world).len(), tasks(&host).len()), (3, 4), "{:?}", page(&rt));
    // The cloud stopped the third by itself, and this computer has read that.
    world.platform.state().schedules.kept[2]["enabled"] = json!(false);
    world.platform.state().schedules.kept[2]["disabled_reason"] = json!("consecutive_failures");
    pass(&world, &mut rt, 61_000);
    changes(&world);
    let on = || kept(&world).iter().map(|kept| kept["enabled"] == true).collect::<Vec<_>>();
    let paused = || host.automation_snapshot().unwrap().paused;

    fates(&world, &[Fate::Done, Fate::Refused(429, "rate_limited")]);
    press(&mut rt, PAUSE_KEY);
    settled(&mut rt);
    assert_eq!((on(), paused()), (vec![true, true, false], false), "the first is switched back on");
    let refused = said(&rt, Message::AutomationCloudRateLimited);
    assert!(reads(&rt, &refused), "{:?}", drawn(&rt));

    press(&mut rt, PAUSE_KEY);
    settled(&mut rt);
    assert_eq!((on(), paused()), (vec![false, false, false], true));
    pass(&world, &mut rt, 2 * 3_600_000);
    assert_eq!(runs_of(&host), []);
    press(&mut rt, PAUSE_KEY);
    settled(&mut rt);
    assert_eq!((on(), paused()), (vec![true, true, false], false), "whoever has to look at one does so");
}

/// Somebody else signed in beside it since the sidebar was drawn: what they have in the cloud goes on, nothing is
/// written down for either of them, and the window shows who it is now.
#[test]
fn a_press_that_pauses_all_of_one_account_pauses_nothing_of_the_next_one() {
    let world = World::new("cloud-paused-drawn");
    let (host, mut rt) = opened_on(&world);
    make(&mut rt, DAILY, true);
    account_becomes(&world, &mut rt, "acct_b");
    settled(&mut rt);
    make(&mut rt, "每周一 10 点整理周报", true);
    account_becomes(&world, &mut rt, "acct_a");
    settled(&mut rt);
    refresh(&mut rt);
    let mut other = opened(host.open_window(Surface::Automations).headless(WINDOW, Env::new(false, 2.0)));
    account_becomes(&world, &mut other, "acct_b");
    settled(&mut other);

    let state = || {
        let on = kept(&world).iter().map(|kept| kept["enabled"] == true).collect::<Vec<_>>();
        (on, host.automation_snapshot().unwrap().paused)
    };
    let of_whom = |rt: &Runtime<WindowShell>| label_of(rt, "account/menu-button").unwrap();
    assert_ne!(of_whom(&rt), of_whom(&other), "it is drawn as it was for the one before");
    let ledger = written(&world);
    changes(&world);
    press(&mut rt, PAUSE_KEY);
    settled(&mut rt);
    let is_as_it_was = written(&world) == ledger;
    assert_eq!((state(), is_as_it_was, changes(&world)), ((vec![true, true], false), true, Vec::new()));
    assert_eq!(of_whom(&rt), of_whom(&other), "it shows whose the automations are now");
    press(&mut rt, PAUSE_KEY);
    settled(&mut rt);
    assert_eq!(state(), (vec![true, false], true), "now it is theirs");
}

#[test]
fn an_automation_moves_there_and_back_and_is_due_in_one_place() {
    let world = World::new("cloud-moved");
    let (host, mut rt) = opened_on(&world);
    make(&mut rt, DAILY, false);
    let due_here = |host: &DesktopHost| tasks(host)[0].next_due.is_some();
    assert!(due_here(&host) && place(&world).is_none());
    press(&mut rt, "automation/tab#2");
    fates(&world, &[Fate::Refused(400, "schedule_limit_reached")]);
    press(&mut rt, PLACE_CLOUD);
    settled(&mut rt);
    assert!(due_here(&host) && place(&world).is_none(), "it stays where it was");
    assert!(reads(&rt, &said(&rt, Message::AutomationCloudLimit)), "{:?}", page(&rt));
    press(&mut rt, AGAIN_PLACE);
    settled(&mut rt);
    assert!(!due_here(&host) && place(&world).is_some(), "{:?}", page(&rt));
    fates(&world, &[Fate::Lost]);
    press(&mut rt, PLACE_HERE);
    settled(&mut rt);
    assert!(!due_here(&host) && place(&world).is_some(), "it may still run there");
    press(&mut rt, AGAIN_PLACE);
    settled(&mut rt);
    assert!(due_here(&host) && place(&world).is_none() && kept(&world).is_empty());

    // Removed, it is gone there as well, or it is still here.
    press(&mut rt, PLACE_CLOUD);
    settled(&mut rt);
    fates(&world, &[Fate::Lost]);
    for left in [1, 0] {
        press(&mut rt, "automation/more");
        press(&mut rt, &menu_item_key("automation/more", 0));
        settled(&mut rt);
        assert_eq!((tasks(&host).len(), kept(&world).len()), (left, left), "{:?}", page(&rt));
    }
}

const REPORT: &[u8] = "# 今天\n三件事".as_bytes();
const ANOTHER: &[u8] = b"another of that name";
const ESCAPED: &[u8] = b"below the project all the same";

/// What ran in the cloud while nobody looked, with its files, once and only once.
/// Who pays never changes unsaid: the place says it where it is chosen, before anything moves.
#[test]
fn the_place_says_what_uses_the_quota_of_the_platform_before_a_task_moves() {
    const BOTH: &str = "Runs here and in the cloud use your platform quota.";
    const CLOUD: &str = "Cloud runs use a platform model and your platform quota.";
    const HERE_NOW: &str = "Runs use a platform model and your platform quota.";
    let says = |rt: &Runtime<WindowShell>| {
        let said =
            |words: &str| rt.elements().iter().any(|own| own.text.as_deref().is_some_and(|text| text.ends_with(words)));
        [BOTH, CLOUD, HERE_NOW].map(said)
    };
    let world = World::new("cloud-quota");
    let (host, mut rt) = opened_on(&world);
    press(&mut rt, NEW_KEY);
    assert_eq!(says(&rt), [true, false, false], "{:?}", page(&rt));
    press(&mut rt, PLACE_CLOUD);
    assert_eq!(says(&rt), [false, false, true], "{:?}", page(&rt));
    make(&mut rt, DAILY, false);
    press(&mut rt, "automation/tab#2");
    assert_eq!(says(&rt), [true, false, false], "{:?}", page(&rt));

    // A task that stays with a model the user has a key for costs nothing there, until it goes to the cloud.
    host.shutdown(PATIENCE);
    drop((rt, host));
    let mut kept_here = written(&world);
    kept_here["tasks"][0]["options"]["model"] = json!({ "providerId": "deepseek-byok", "modelId": "deepseek-chat" });
    std::fs::write(ledger(&world), kept_here.to_string()).unwrap();
    let (host, mut rt) = opened_on(&world);
    press(&mut rt, &task_key(&tasks(&host)[0].id));
    press(&mut rt, "automation/tab#2");
    assert_eq!(says(&rt), [false, true, false], "{:?}", page(&rt));
    assert!(kept(&world).is_empty(), "nothing has moved");
    press(&mut rt, PLACE_CLOUD);
    settled(&mut rt);
    assert_eq!((says(&rt), kept(&world).len()), ([false, false, true], 1), "{:?}", page(&rt));
}

#[test]
fn what_the_cloud_ran_is_on_the_page_once_with_its_files_in_the_project() {
    let world = World::new("cloud-ran");
    let (host, mut rt) = opened_on(&world);
    make(&mut rt, DAILY, true);
    let files: Vec<MadeFile> = vec![
        ("art_report", "out/report.md", REPORT),
        ("art_report_2", "report.md", ANOTHER),
        ("art_escape", "../../../../outside.md", ESCAPED),
    ];
    {
        let mut state = world.platform.state();
        state.schedules.fired.push((String::from("sch_1"), String::from("job_1"), NOW + 60_000));
        // One of a schedule nobody here knows.
        state.schedules.fired.push((String::from("sch_elsewhere"), String::from("job_2"), NOW + 60_000));
        state.schedules.files.insert(String::from("job_1"), files);
        state.jobs.insert(String::from("job_1"), json!("running"));
    }
    let ran = || written(&world)["cloudRuns"].as_array().cloned().unwrap_or_default();
    pass(&world, &mut rt, 120_000);
    assert_eq!((ran().len(), text_of(&rt, "automation/run-0-result")), (1, Some(String::from("Running now"))));
    world.platform.state().jobs.insert(String::from("job_1"), json!("completed"));
    pass(&world, &mut rt, 61_000);
    let folder = std::fs::canonicalize(&world.folder.path).unwrap();
    let below = folder.join(".codepuppy/runs/job_1/artifacts");
    let read = |name: &str| std::fs::read(below.join(name)).unwrap_or_default();
    assert_eq!(read("report.md"), REPORT, "{:?} {:?}", ran(), page(&rt));
    assert_eq!((read("art_report_2-report.md"), read("outside.md")), (ANOTHER.to_vec(), ESCAPED.to_vec()));
    assert_eq!(std::fs::read_dir(&below).unwrap().count(), 3);
    let known = ran();
    assert_eq!((known.len(), known[0]["files"].as_array().unwrap().len()), (1, 3), "{known:?}");

    // The user finds the first of them, and looking again brings nothing twice.
    press(&mut rt, "automation/result#0");
    until(&mut rt, "the file", |rt| rail::reads(rt).is_some());
    assert_eq!(rail::reads(&rt).as_deref(), std::str::from_utf8(REPORT).ok(), "{:?}", drawn(&rt));
    let is_chosen = |tab: WorkspaceTab| a11y_node(&rt, tab.key()).and_then(|node| node.is_selected());
    assert_eq!((is_chosen(WorkspaceTab::Preview), is_chosen(WorkspaceTab::Files)), (Some(true), Some(false)));
    let read_once = world.platform.count("GET /v1/cloud/artifacts/art_report/content");
    host.shutdown(PATIENCE);
    drop((rt, host));
    let (_host, mut rt) = opened_on(&world);
    pass(&world, &mut rt, 61_000);
    assert_eq!(ran(), known);
    assert_eq!((read_once, world.platform.count("GET /v1/cloud/artifacts/art_report/content")), (1, 1));
    world.nothing_left_this_computer();
}

/// The files of a run lie in the project it had then. A window in another folder goes there; once that folder is
/// gone it says so and shows no file of its own folder in the place of it.
#[test]
fn a_file_the_cloud_made_is_opened_in_its_own_project_or_not_at_all() {
    let world = World::new("cloud-ran-elsewhere");
    let here = std::fs::canonicalize(&world.folder.path).unwrap();
    let project = here.join("reports");
    let below = ".codepuppy/runs/job_1/artifacts/report.md";
    std::fs::create_dir_all(&project).unwrap();
    std::fs::create_dir_all(here.join(below).parent().unwrap()).unwrap();
    std::fs::write(here.join(below), "# 这里").unwrap();
    let (host, mut rt) = opened_on(&world);
    let go_to = |rt: &mut Runtime<WindowShell>, folder: &std::path::Path| {
        let link = format!("codepuppy://chat?directory={}", folder.to_str().unwrap().replace('/', "%2F"));
        host_of(rt).ingest_deep_link(&link).unwrap();
        until(rt, "the folder", |rt| is_in(rt, folder));
        go(rt, Surface::Automations);
    };
    go_to(&mut rt, &project);
    make(&mut rt, DAILY, true);
    {
        let mut state = world.platform.state();
        state.schedules.fired.push((String::from("sch_1"), String::from("job_1"), NOW + 60_000));
        state.schedules.files.insert(String::from("job_1"), vec![("art_report", "report.md", REPORT)]);
        state.jobs.insert(String::from("job_1"), json!("completed"));
    }
    pass(&world, &mut rt, 120_000);
    go_to(&mut rt, &here);
    let reads_file = |rt: &Runtime<WindowShell>| rail::reads(rt);
    press(&mut rt, "automation/result#0");
    until(&mut rt, "the file", |rt| reads_file(rt).is_some());
    assert_eq!(reads_file(&rt).as_deref(), std::str::from_utf8(REPORT).ok());
    assert!(is_in(&rt, &project));

    go_to(&mut rt, &here);
    std::fs::rename(&project, here.join("gone")).unwrap();
    press(&mut rt, "automation/result#0");
    until(&mut rt, "that it is gone", |rt| host_of(rt).job_error(id_of(rt)).is_some());
    host.run_due_work();
    settled(&mut rt);
    refresh(&mut rt);
    assert!(is_in(&rt, &here));
    assert_eq!(host.window(id_of(&rt)).unwrap().surface, Surface::Automations, "{:?}", reads_file(&rt));
}

fn is_in(rt: &Runtime<WindowShell>, folder: &std::path::Path) -> bool {
    host_of(rt).chat(id_of(rt)).is_some_and(|chat| std::path::Path::new(chat.directory.as_str()) == folder)
}

/// One that was ended elsewhere says so, and is made again when the user switches it on.
#[test]
fn a_schedule_the_cloud_does_not_have_any_more_says_so_and_is_made_again_on_request() {
    let world = World::new("cloud-gone");
    let (host, mut rt) = opened_on(&world);
    make(&mut rt, DAILY, true);
    world.platform.state().schedules.kept.clear();
    pass(&world, &mut rt, 61_000);
    assert!(reads(&rt, &said(&rt, Message::AutomationCloudGone)), "{:?}", drawn(&rt));
    assert_eq!(tasks(&host)[0].next_due, None, "it does not come home by itself");
    changes(&world);
    press(&mut rt, "automation/enabled");
    settled(&mut rt);
    press(&mut rt, "automation/enabled");
    settled(&mut rt);
    assert_eq!((kept(&world).len(), place(&world).unwrap()), (1, String::from("sch_2")));
    assert_eq!(changes(&world), ["POST /v1/cloud/schedules"]);
    assert!(!reads(&rt, &said(&rt, Message::AutomationCloudGone)));

    // Of whoever signs in next the cloud has none of them, which says nothing about these.
    sign_out_by_menu(&mut rt);
    settled(&mut rt);
    let asked = || world.platform.count("GET /v1/cloud/schedules");
    let before = asked();
    go(&mut rt, Surface::Automations);
    pass(&world, &mut rt, 61_000);
    assert_eq!(asked(), before, "nobody is signed in to ask for");
    assert!(place(&world).is_some() && !reads(&rt, &said(&rt, Message::AutomationCloudGone)));
}

/// Removes the automation on the page.
fn remove(rt: &mut Runtime<WindowShell>) {
    press(rt, "automation/more");
    press(rt, &menu_item_key("automation/more", 0));
    settled(rt);
}

/// The schedule goes on in the cloud of whoever made it. Under another account nothing can be done about it, and
/// nothing says that something was: the task stays and names its account, until that one ends it.
#[test]
fn a_task_in_the_cloud_of_another_account_stays_until_that_one_ends_it() {
    const WHOSE: &str = "Cloud tasks of acct_a@example.test can only be changed while signed in to that account.";
    let world = World::new("cloud-of-another");
    let (host, mut rt) = opened_on(&world);
    make(&mut rt, DAILY, true);
    make(&mut rt, "每小时看一次邮件", false);
    let ids: Vec<_> = tasks(&host).into_iter().map(|task| task.id).collect();
    account_becomes(&world, &mut rt, "acct_b");
    settled(&mut rt);
    go(&mut rt, Surface::Automations);
    pass(&world, &mut rt, 61_000);
    changes(&world);
    press(&mut rt, &task_key(&ids[0]));
    assert!(!reads(&rt, &said(&rt, Message::AutomationCloudGone)), "{:?}", page(&rt));
    remove(&mut rt);
    assert_eq!((tasks(&host).len(), kept(&world).len()), (2, 1), "{:?}", page(&rt));
    assert!(reads(&rt, WHOSE), "{:?}", page(&rt));

    // Neither is it switched off, moved or told something else.
    press(&mut rt, "automation/enabled");
    settled(&mut rt);
    press(&mut rt, "automation/tab#2");
    press(&mut rt, PLACE_HERE);
    settled(&mut rt);
    let first = || tasks(&host).into_iter().find(|task| task.id == ids[0]).unwrap();
    assert_eq!((first().enabled, first().next_due, place(&world).as_deref()), (true, None, Some("sch_1")));
    assert_eq!(changes(&world), [] as [&str; 0], "nobody is asked for what is not theirs");

    // Paused with all the others it goes on as well, which is said. What is here is paused.
    press(&mut rt, PAUSE_KEY);
    settled(&mut rt);
    assert!(host.automation_snapshot().unwrap().paused && kept(&world)[0]["enabled"] == true);
    assert!(reads(&rt, WHOSE), "{:?}", drawn(&rt));
    press(&mut rt, "automation/tab#0");
    assert_ne!(text_of(&rt, "automation/state").as_deref(), Some("Paused"), "{:?}", page(&rt));

    // Back with its own account it is ended there and gone here.
    account_becomes(&world, &mut rt, "acct_a");
    settled(&mut rt);
    go(&mut rt, Surface::Automations);
    pass(&world, &mut rt, 61_000);
    press(&mut rt, &task_key(&ids[0]));
    assert!(!reads(&rt, WHOSE), "{:?}", page(&rt));
    remove(&mut rt);
    assert_eq!((tasks(&host).len(), kept(&world).len()), (1, 0), "{:?}", page(&rt));
}

/// Another window on the settings of the first automation.
fn another_window(host: &DesktopHost) -> Runtime<WindowShell> {
    let mut rt = opened(host.open_window(Surface::Automations).headless(WINDOW, Env::new(false, 2.0)));
    settled(&mut rt);
    press(&mut rt, "automation/tab#2");
    rt
}

/// Holds the next changes the cloud is asked for until the gate opens.
fn holds_changes(world: &World) -> Arc<StepGate> {
    let gate = Arc::new(StepGate::default());
    world.platform.state().schedules.gate = Some(Arc::clone(&gate));
    gate
}

/// Pumps background receipts until the pre-write receipt sets the cloud call off and it reaches `gate`.
fn wait_cloud(rt: &mut Runtime<WindowShell>, gate: &StepGate) {
    until(rt, "the cloud change", |_| gate.entered() >= 1);
}

/// A schedule more would go on in the cloud with nobody here who knows of it.
#[test]
fn two_windows_that_move_one_automation_make_one_schedule() {
    let world = World::new("cloud-two-windows");
    let (host, mut rt) = opened_on(&world);
    make(&mut rt, DAILY, false);
    press(&mut rt, "automation/tab#2");
    let mut other = another_window(&host);
    let gate = holds_changes(&world);
    press_only(&mut rt, PLACE_CLOUD);
    wait_cloud(&mut rt, &gate);
    press_only(&mut other, PLACE_CLOUD);
    gate.open();
    settled(&mut rt);
    assert_eq!((kept(&world).len(), gate.overstayed()), (1, 0), "{:?}", changes(&world));
    for rt in [&mut rt, &mut other] {
        refresh(rt);
        assert_eq!((place(&world).as_deref(), element(rt, AGAIN_PLACE).is_some()), (Some("sch_1"), false));
    }
    press(&mut rt, "automation/more");
    press(&mut rt, &menu_item_key("automation/more", 0));
    settled(&mut rt);
    assert_eq!((kept(&world).len(), tasks(&host).len()), (0, 0), "{:?}", page(&rt));
}

/// What is chosen while an automation moves goes by where it is afterwards, whichever window says it.
#[test]
fn what_is_changed_while_an_automation_moves_reaches_the_cloud() {
    let world = World::new("cloud-changed-meanwhile");
    let (host, mut rt) = opened_on(&world);
    make(&mut rt, DAILY, false);
    press(&mut rt, "automation/tab#2");
    let mut other = another_window(&host);
    let gate = holds_changes(&world);
    press_only(&mut rt, PLACE_CLOUD);
    wait_cloud(&mut rt, &gate);
    press_only(&mut other, "automation/repeat");
    press_only(&mut other, "automation/repeat#1");
    press_only(&mut other, "automation/enabled");
    gate.open();
    settled(&mut rt);
    let there = kept(&world);
    assert_eq!((there.len(), &there[0]["cron"]), (1, &json!("0 9 * * 1-5")), "{:?}", changes(&world));
    assert_eq!(there[0]["enabled"], json!(false), "switched off, it does not go on there");
    let task = tasks(&host).remove(0);
    assert_eq!(
        (task.enabled, task.schedule.clone()),
        (false, codepuppy_automation::ScheduleSpec::cron("0 9 * * 1-5").unwrap())
    );

    // The same for a new one and the button that stops all of them.
    world.platform.state().schedules.gate = None;
    press(&mut other, NEW_KEY);
    fill(&mut other, TextInput::Sentence.key(), "每天 20 点检查备份");
    press(&mut other, PLACE_CLOUD);
    let gate = holds_changes(&world);
    press_only(&mut other, "automation/new-create");
    wait_cloud(&mut other, &gate);
    press_only(&mut rt, PAUSE_KEY);
    gate.open();
    settled(&mut rt);
    let on = kept(&world).iter().filter(|kept| kept["enabled"] == true).count();
    assert_eq!((kept(&world).len(), on), (2, 0), "{:?}", changes(&world));
    assert!(host.automation_snapshot().unwrap().paused);

    // A window that has gone holds up nobody.
    refresh(&mut other);
    press(&mut other, "automation/tab#2");
    let gate = holds_changes(&world);
    press_only(&mut other, "automation/repeat");
    press_only(&mut other, "automation/repeat#1");
    wait_cloud(&mut other, &gate);
    press_only(&mut rt, PAUSE_KEY);
    host.close_window(id_of(&other));
    gate.open();
    settled(&mut rt);
    assert_eq!(kept(&world)[1]["cron"], json!("0 20 * * 1-5"), "{:?}", changes(&world));
    assert!(!host.automation_snapshot().unwrap().paused, "{:?}", page(&rt));
}

/// `subject` signs in while the cloud still owes somebody else an answer, which nobody here waits for.
fn account_becomes(world: &World, rt: &mut Runtime<WindowShell>, subject: &str) {
    subject.clone_into(&mut world.platform.state().signing_in);
    let opened = world.browser.opened().len();
    start_sign_in(rt, OTHER_ACCOUNT);
    until(rt, "the page to sign in on", |_| world.browser.opened().len() > opened);
    let link = format!("codepuppy://auth/callback?state={}&code=code-{subject}", world.browser.last_state());
    host_of(rt).ingest_deep_link(&link).unwrap();
    until(rt, "the sign-in", |rt| account_of(host_of(rt)).as_deref() == Some(subject));
    rt.invalidate();
    rt.frame(0.0);
}

/// Who asked the cloud for `line`, in order.
fn asked_by(world: &World, line: &str) -> Vec<String> {
    let asked = world.platform.state().asked.clone();
    asked.into_iter().filter(|(known, _)| known.starts_with(line)).map(|(_, by)| by.unwrap()).collect()
}

/// What the cloud does is for the account that asked, and what is not on the record of that one does not go on.
#[test]
fn what_an_account_asked_for_is_made_for_nobody_else_and_does_not_go_on_without_it() {
    const MAKES: &str = "POST /v1/cloud/schedules";
    let world = World::new("cloud-account-left");
    let (host, mut rt) = opened_on(&world);
    make(&mut rt, DAILY, true);
    let mut other = another_window(&host);
    press(&mut rt, NEW_KEY);
    fill(&mut rt, TextInput::Sentence.key(), "每天 20 点检查备份");
    press(&mut rt, PLACE_CLOUD);

    // It waits for another change while the account leaves: the next one did not ask for it.
    let gate = holds_changes(&world);
    press_only(&mut other, PAUSE_KEY);
    wait_cloud(&mut other, &gate);
    press_only(&mut rt, "automation/new-create");
    account_becomes(&world, &mut rt, "acct_b");
    gate.open();
    assert_eq!(gate.overstayed(), 0);
    settled(&mut rt);
    assert_eq!((asked_by(&world, MAKES), tasks(&host).len()), (vec![String::from("acct_a")], 1));
    assert!(reads(&rt, &said(&rt, Message::AccountChanged)), "{:?}", page(&rt));

    // It is made while the account leaves: under I-46, account switch freezes the old operation
    // with ZERO stale-credential DELETEs and does not attach the old schedule to the new account.
    let gate = holds_changes(&world);
    press_only(&mut rt, "automation/new-create");
    wait_cloud(&mut rt, &gate);
    account_becomes(&world, &mut rt, "acct_c");
    gate.open();
    assert_eq!(gate.overstayed(), 0);
    settled(&mut rt);
    assert_eq!(asked_by(&world, MAKES), ["acct_a", "acct_b"]);
    assert_eq!(asked_by(&world, "DELETE /v1/cloud/schedules/sch_2"), Vec::<String>::new());
    assert_eq!((kept(&world).len(), tasks(&host).len()), (2, 1), "{:?}", changes(&world));
    assert!(reads(&rt, &said(&rt, Message::AccountChanged)), "{:?}", page(&rt));

    // When acct_b returns, its own new sign-in looks up the unheard schedule and takes it back,
    // leaving zero leftover schedules in the cloud.
    account_becomes(&world, &mut rt, "acct_b");
    settled(&mut rt);
    assert_eq!(
        asked_by(&world, "DELETE /v1/cloud/schedules/sch_2"),
        vec![String::from("acct_b")],
        "acct_b must remove its leftover schedule with its new sign-in on return"
    );
    assert_eq!((kept(&world).len(), tasks(&host).len()), (1, 1), "{:?}", changes(&world));
}

#[test]
fn unheard_schedule_runs_are_tidied_or_shown_when_account_returns() {
    let world = World::new("cloud-unheard-runs");
    let (host, mut rt) = opened_on(&world);
    // acct_a makes one local task we will later try to move to cloud while leaving.
    make(&mut rt, DAILY, false);
    assert_eq!((kept(&world).len(), tasks(&host).len()), (0, 1));

    // 1. Orphan schedule from an interrupted create under acct_b fires a running job before acct_b returns.
    account_becomes(&world, &mut rt, "acct_b");
    press(&mut rt, NEW_KEY);
    fill(&mut rt, TextInput::Sentence.key(), "每天 20 点检查备份");
    press(&mut rt, PLACE_CLOUD);
    let gate = holds_changes(&world);
    press_only(&mut rt, "automation/new-create");
    wait_cloud(&mut rt, &gate);
    account_becomes(&world, &mut rt, "acct_c");
    gate.open();
    assert_eq!(gate.overstayed(), 0);
    settled(&mut rt);
    assert_eq!(kept(&world).len(), 1);
    let orphan_schedule = kept(&world)[0]["id"].as_str().unwrap().to_owned();
    {
        let mut state = world.platform.state();
        state.schedules.fired.push((orphan_schedule.clone(), String::from("job_orphan_1"), NOW + 60_000));
        state.jobs.insert(String::from("job_orphan_1"), json!("running"));
    }

    // acct_b returns -> look() stops the running orphan job, waits for it to end, AND then deletes the orphan schedule.
    account_becomes(&world, &mut rt, "acct_b");
    settled(&mut rt);
    assert_eq!(
        asked_by(&world, "POST /v1/cloud/jobs/job_orphan_1/cancel"),
        vec![String::from("acct_b")],
        "running job of an unknown/orphan schedule must be cancelled instead of dropped"
    );
    world.platform.state().jobs.insert(String::from("job_orphan_1"), json!("cancelled"));
    pass(&world, &mut rt, 120_000);
    assert_eq!(
        asked_by(&world, &format!("DELETE /v1/cloud/schedules/{orphan_schedule}")),
        vec![String::from("acct_b")],
        "orphan schedule must be deleted once its cancelled job has ended"
    );
    assert_eq!(kept(&world).len(), 0, "{:?}", changes(&world));

    // 2. Existing local task whose move-to-cloud was interrupted by account switch fires a completed job:
    //    when acct_b returns, look() records/shows that run on the local task AND deletes the unwanted schedule.
    press(&mut rt, &task_key(&tasks(&host)[0].id));
    press(&mut rt, "automation/tab#2");
    let gate = holds_changes(&world);
    press_only(&mut rt, PLACE_CLOUD);
    wait_cloud(&mut rt, &gate);
    account_becomes(&world, &mut rt, "acct_c");
    gate.open();
    assert_eq!(gate.overstayed(), 0);
    settled(&mut rt);
    assert_eq!((kept(&world).len(), place(&world)), (1, None));
    let moved_schedule = kept(&world)[0]["id"].as_str().unwrap().to_owned();
    {
        let mut state = world.platform.state();
        state.schedules.fired.push((moved_schedule.clone(), String::from("job_local_1"), NOW + 120_000));
        state.jobs.insert(
            String::from("job_local_1"),
            json!({
                "kind": "research", "question": "news", "searchBackend": "native", "subQuestions": ["q"],
                "finalAnswer": "Unheard run answer.", "citations": [],
            }),
        );
    }

    account_becomes(&world, &mut rt, "acct_b");
    settled(&mut rt);
    let cloud_runs = written(&world)["cloudRuns"].as_array().cloned().unwrap_or_default();
    assert!(
        cloud_runs.iter().any(|run| run["job"] == json!("job_local_1")),
        "run fired by unheard schedule of a local task must be recorded and shown instead of dropped: {cloud_runs:?}"
    );
    assert_eq!(kept(&world).len(), 0, "unwanted cloud schedule for local task must be removed on return");
}

/// The cloud makes the next schedule, and for a while nobody hears of it: neither the answer nor what it has.
fn unheard(world: &World) {
    fates(world, &[Fate::AnswerLost]);
    world.platform.state().next.insert(LIST.to_owned(), [Fate::Done, Fate::Lost, Fate::Lost].into());
}

/// Nobody heard whether it was made, and nobody could look. The next attempt looks first and has it do what the
/// page says by then.
#[test]
fn an_attempt_nobody_heard_of_is_found_by_the_next_one() {
    let world = World::new("cloud-never-heard");
    let (host, mut rt) = opened_on(&world);
    unheard(&world);
    make(&mut rt, DAILY, true);
    assert_eq!((kept(&world).len(), tasks(&host).len()), (1, 0));
    assert!(reads(&rt, &said(&rt, Message::AutomationCloudNoAnswer)), "{:?}", page(&rt));
    fill(&mut rt, TextInput::Sentence.key(), "，每条一句");
    press(&mut rt, "automation/new-create");
    settled(&mut rt);
    assert_eq!((kept(&world).len(), tasks(&host).len()), (1, 1), "{:?}", changes(&world));
    let prompt = tasks(&host)[0].prompt.clone();
    assert!(prompt.ends_with("，每条一句"), "{prompt}");
    assert_eq!(
        (&kept(&world)[0]["envelope"]["input"]["question"], place(&world).as_deref()),
        (&json!(prompt), Some("sch_1"))
    );

    // One that is moved there, also when the application was started again in between.
    press(&mut rt, "automation/tab#2");
    press(&mut rt, PLACE_HERE);
    settled(&mut rt);
    assert_eq!((kept(&world).len(), place(&world)), (0, None));
    unheard(&world);
    press(&mut rt, PLACE_CLOUD);
    settled(&mut rt);
    assert_eq!((kept(&world).len(), place(&world)), (1, None), "{:?}", page(&rt));
    world.platform.state().next.clear();
    host.shutdown(PATIENCE);
    drop((rt, host));
    let (_host, mut rt) = opened_on(&world);
    press(&mut rt, "automation/tab#2");
    press(&mut rt, PLACE_CLOUD);
    settled(&mut rt);
    let there: Vec<_> = kept(&world).iter().map(|kept| kept["id"].as_str().unwrap().to_owned()).collect();
    assert_eq!((there.len(), place(&world)), (1, there.first().cloned()), "{:?}", changes(&world));
}

/// Whoever gives up after that has none that goes on by itself.
#[test]
fn a_schedule_nobody_heard_of_and_nobody_wants_any_more_ends() {
    let world = World::new("cloud-given-up");
    let (host, mut rt) = opened_on(&world);
    unheard(&world);
    make(&mut rt, DAILY, true);
    assert_eq!((kept(&world).len(), tasks(&host).len()), (1, 0));
    press(&mut rt, PLACE_HERE);
    press(&mut rt, "automation/new-create");
    settled(&mut rt);
    assert_eq!((tasks(&host).len(), place(&world)), (1, None));
    pass(&world, &mut rt, 120_000);
    assert_eq!((kept(&world).len(), tasks(&host).len()), (0, 1), "{:?}", changes(&world));
}

/// The user finds what a research found out, also when it made no file, after a restart, and when the project it
/// was to be saved in was not there as it ended.
#[test]
fn the_answer_of_a_run_without_files_is_opened_from_its_run() {
    for has_folder in [true, false] {
        the_answer_is_opened(has_folder);
    }
}

fn the_answer_is_opened(has_folder: bool) {
    let world = World::new(&format!("cloud-answer-{has_folder}"));
    let (host, mut rt) = opened_on(&world);
    make(&mut rt, DAILY, true);
    if !has_folder {
        std::fs::remove_dir_all(&world.folder.path).unwrap();
    }
    {
        let mut state = world.platform.state();
        state.schedules.fired.push((String::from("sch_1"), String::from("job_1"), NOW + 60_000));
        // What `researchRun` of alpha-platform `packages/gateway/src/pipelines.ts` returns (revision 47af5a3).
        let result = json!({
            "kind": "research", "question": "What is new?", "searchBackend": "native", "subQuestions": ["What?"],
            "finalAnswer": "Three things.\n\nThe first is out ([news](https://example.com/news)).",
            "citations": ["https://example.com/news", "https://example.com/more"],
        });
        state.jobs.insert(String::from("job_1"), result);
    }
    pass(&world, &mut rt, 120_000);
    assert_eq!(text_of(&rt, "automation/run-0-result").as_deref(), Some("Three things."), "{:?}", page(&rt));
    if !has_folder {
        std::fs::create_dir(&world.folder.path).unwrap();
    }
    host.shutdown(PATIENCE);
    drop((rt, host));
    let (_host, mut rt) = opened_on(&world);
    press(&mut rt, "automation/result#0");
    until(&mut rt, "the answer", |rt| rail::reads(rt).is_some());
    let read = rail::reads(&rt).unwrap();
    assert!(read.starts_with("Three things.") && read.contains("https://example.com/more"), "{read}");
    assert_eq!(read.matches("https://example.com/news").count(), 1, "{read}");
}

/// A time the cloud came and started nothing is in the history with the reason it gives, once.
#[test]
fn what_the_cloud_did_not_run_is_in_the_history_with_its_reason() {
    const REASONS: [(&str, &str); 4] = [
        ("skipped_quota", "Today’s cloud runs are used up, so this one was skipped"),
        ("skipped_overlap", "The run before it hadn’t ended, so this one was skipped"),
        ("skipped_suspended", "The account is suspended, so this one was skipped"),
        ("something_new", "The cloud skipped this run"),
    ];
    let world = World::new("cloud-passed-over");
    let (host, mut rt) = opened_on(&world);
    make(&mut rt, DAILY, true);
    {
        let mut state = world.platform.state();
        state.schedules.fired.push((String::from("sch_1"), String::from("job_1"), NOW + 60_000));
        state.jobs.insert(String::from("job_1"), json!("completed"));
        let hours = REASONS.iter().zip(1i64..);
        let passed = hours.map(|((outcome, _), hour)| (String::from("sch_1"), NOW + hour * 3_600_000, *outcome));
        state.schedules.passed_over = passed.collect();
    }
    let read = |rt: &Runtime<WindowShell>| -> Vec<String> {
        let rows = (0..).map_while(|row| text_of(rt, &format!("automation/run-{row}-result")));
        rows.collect()
    };
    let mut wanted: Vec<_> = REASONS.iter().rev().map(|(_, words)| (*words).to_owned()).collect();
    wanted.push(String::from("This run made no files"));
    pass(&world, &mut rt, DAY / 4);
    assert_eq!(read(&rt), wanted, "{:?}", page(&rt));
    assert!(reads(&rt, "1 ended, 4 skipped"), "{:?}", drawn(&rt));
    assert_eq!(text_of(&rt, "automation/ended").as_deref(), Some("1 / 1"), "they are neither done nor failed");
    host.shutdown(PATIENCE);
    drop((rt, host));
    let (_host, mut rt) = opened_on(&world);
    pass(&world, &mut rt, 61_000);
    assert_eq!(read(&rt), wanted, "{:?}", page(&rt));
}

/// Nine is nine on the wall of whoever made the task, wherever it is started from, and stays that as long as
/// nobody chooses another time.
#[test]
fn a_task_that_moves_to_the_cloud_runs_at_the_time_it_ran_at_here() {
    let world = World::new("cloud-new-york");
    world.clock.move_to_zone("America/New_York", -300);
    let (_host, mut rt) = opened_on(&world);
    make(&mut rt, DAILY, false);
    press(&mut rt, "automation/tab#2");
    press(&mut rt, PLACE_CLOUD);
    settled(&mut rt);
    let told = || (kept(&world)[0]["cron"].clone(), kept(&world)[0]["tz"].clone());
    assert_eq!(told(), (json!("0 9 * * *"), json!("America/New_York")));

    // On a journey another name moves nothing, and another time is one of the wall there.
    world.clock.move_to_zone("Europe/Paris", 60);
    pass(&world, &mut rt, 601_000);
    press(&mut rt, "automation/tab#1");
    fill(&mut rt, TextInput::Name.key(), " (news)");
    press(&mut rt, "automation/tab#2");
    settled(&mut rt);
    assert!(kept(&world)[0]["name"].as_str().unwrap().ends_with("(news)"), "{:?}", changes(&world));
    assert_eq!(told(), (json!("0 9 * * *"), json!("America/New_York")));
    press(&mut rt, "automation/clock");
    press(&mut rt, "automation/clock#0");
    settled(&mut rt);
    assert_eq!(told().1, json!("Europe/Paris"), "{:?}", told());
}

/// Every file has a name of its own, whatever the ones before it are called and on a disk that does not tell
/// upper from lower case.
#[test]
fn files_of_one_name_never_take_each_others_place() {
    let world = World::new("cloud-names");
    let (_host, mut rt) = opened_on(&world);
    make(&mut rt, DAILY, true);
    let files: Vec<MadeFile> = vec![
        ("art_1", "3-report.md", b"one"),
        ("art_2", "report.md", b"two"),
        ("art_3", "out/report.md", b"three"),
        ("art_4", "REPORT.md", b"four"),
        ("art_6", "art_5-report.md", b"six"),
        ("art_5", "report.md", b"five"),
    ];
    {
        let mut state = world.platform.state();
        state.schedules.fired.push((String::from("sch_1"), String::from("job_1"), NOW + 60_000));
        state.schedules.files.insert(String::from("job_1"), files.clone());
        state.jobs.insert(String::from("job_1"), json!("completed"));
    }
    pass(&world, &mut rt, 120_000);
    let folder = std::fs::canonicalize(&world.folder.path).unwrap();
    let saved = written(&world)["cloudRuns"][0]["files"].as_array().cloned().unwrap_or_default();
    let read = |path: &Value| std::fs::read(folder.join(path.as_str().unwrap())).unwrap_or_default();
    let read: Vec<_> = saved.iter().map(read).collect();
    assert_eq!(read, files.iter().map(|(.., bytes)| bytes.to_vec()).collect::<Vec<_>>(), "{saved:?}");
}

/// A run that began in one project ends there, whatever its automation was given meanwhile.
#[test]
fn a_run_ends_in_the_project_it_began_in() {
    let world = World::new("cloud-project-left");
    let here = std::fs::canonicalize(&world.folder.path).unwrap();
    let next = here.join("next");
    std::fs::create_dir_all(&next).unwrap();
    let (_host, mut rt) = opened_on(&world);
    make(&mut rt, DAILY, true);
    {
        let mut state = world.platform.state();
        state.schedules.fired.push((String::from("sch_1"), String::from("job_1"), NOW + 60_000));
        state.schedules.files.insert(String::from("job_1"), vec![("art_report", "report.md", REPORT)]);
        state.jobs.insert(String::from("job_1"), json!("running"));
    }
    pass(&world, &mut rt, 120_000);
    press(&mut rt, "automation/tab#2");
    press(&mut rt, "automation/project");
    until(&mut rt, "the dialog", |rt| rt.file_dialog().is_some());
    rt.resolve_file_dialog(Some(next.clone())).unwrap();
    refresh(&mut rt);
    settled(&mut rt);
    assert_eq!(written(&world)["tasks"][0]["workspaceDirectory"], json!(next.to_str().unwrap()), "{:?}", page(&rt));
    world.platform.state().jobs.insert(String::from("job_1"), json!("completed"));
    pass(&world, &mut rt, 61_000);
    let run = written(&world)["cloudRuns"][0].clone();
    let below = ".codepuppy/runs/job_1/artifacts/report.md";
    assert_eq!((&run["project"], &run["files"]), (&json!(here.to_str().unwrap()), &json!([below])), "{run}");
    assert_eq!(std::fs::read(here.join(below)).unwrap_or_default(), REPORT);
    assert!(!next.join(".codepuppy").exists());
}

/// Files nobody could fetch are no files that were never made: the page says so, and they come later.
#[test]
fn a_list_of_files_that_was_refused_is_asked_for_again() {
    let world = World::new("cloud-files-refused");
    let (_host, mut rt) = opened_on(&world);
    make(&mut rt, DAILY, true);
    {
        let mut state = world.platform.state();
        state.schedules.fired.push((String::from("sch_1"), String::from("job_1"), NOW + 60_000));
        state.schedules.files.insert(String::from("job_1"), vec![("art_report", "report.md", REPORT)]);
        state.jobs.insert(String::from("job_1"), json!("completed"));
        state.next.insert(JOB_FILES.to_owned(), [Fate::Refused(429, "rate_limited"); 2].into());
    }
    pass(&world, &mut rt, 120_000);
    let says = |rt: &Runtime<WindowShell>| text_of(rt, "automation/run-0-result").unwrap_or_default();
    assert_eq!(says(&rt), "The files could not be fetched", "{:?}", page(&rt));
    assert_eq!(text_of(&rt, "automation/run-0-status").as_deref(), Some("Succeeded"), "{:?}", page(&rt));
    press(&mut rt, "automation/fetch#0");
    settled(&mut rt);
    assert_eq!((says(&rt).as_str(), world.platform.count(JOB_FILES)), ("The files could not be fetched", 2));
    press(&mut rt, "automation/fetch#0");
    settled(&mut rt);
    assert_eq!(says(&rt), "report.md", "{:?}", page(&rt));
    assert!(element(&rt, "automation/fetch#0").is_none());
    // One file of several the same way.
    let two: Vec<MadeFile> = vec![("art_a", "a.md", REPORT), ("art_b", "b.md", ANOTHER)];
    {
        let mut state = world.platform.state();
        state.schedules.fired.push((String::from("sch_1"), String::from("job_2"), NOW + 200_000));
        state.schedules.files.insert(String::from("job_2"), two);
        state.jobs.insert(String::from("job_2"), json!("completed"));
        let content = String::from("GET /v1/cloud/artifacts/art_b/content");
        state.next.insert(content, [Fate::Refused(429, "rate_limited")].into());
    }
    pass(&world, &mut rt, 61_000);
    assert_eq!(says(&rt), "The files could not be fetched", "{:?}", page(&rt));
    pass(&world, &mut rt, 61_000);
    assert_eq!(says(&rt), "a.md, b.md", "{:?}", page(&rt));
    assert_eq!(world.platform.count("GET /v1/cloud/artifacts/art_a/content"), 1, "what is there is not fetched again");
}

/// What a run made is in the cloud of the account it ran for. Whoever else wants it is told which account has it, and
/// that one gets it, also when its automation has left the cloud since.
#[test]
fn the_files_of_a_run_are_had_by_the_account_it_ran_for() {
    const WHOSE: &str = "The files are in the cloud of acct_a@example.test. Sign in to that account to get them.";
    const LOST: &str = "The files could not be fetched";
    let world = World::new("cloud-files-of-another");
    let (host, mut rt) = opened_on(&world);
    make(&mut rt, DAILY, true);
    let id = tasks(&host).remove(0).id;
    {
        let mut state = world.platform.state();
        state.schedules.fired.push((String::from("sch_1"), String::from("job_1"), NOW + 60_000));
        state.schedules.files.insert(String::from("job_1"), vec![("art_report", "report.md", REPORT)]);
        state.jobs.insert(String::from("job_1"), json!("completed"));
        state.next.insert(JOB_FILES.to_owned(), [Fate::Refused(429, "rate_limited"); 9].into());
    }
    pass(&world, &mut rt, 120_000);
    let says = |rt: &Runtime<WindowShell>| text_of(rt, "automation/run-0-result").unwrap_or_default();
    assert_eq!(says(&rt), LOST, "{:?}", page(&rt));
    for leaves in ["acct_b", ""] {
        if leaves.is_empty() {
            sign_out_by_menu(&mut rt);
        } else {
            account_becomes(&world, &mut rt, leaves);
        }
        settled(&mut rt);
        go(&mut rt, Surface::Automations);
        press(&mut rt, &task_key(&id));
        assert!(!reads(&rt, WHOSE), "{:?}", page(&rt));
        press(&mut rt, "automation/fetch#0");
        settled(&mut rt);
        assert!(reads(&rt, WHOSE) && says(&rt) == LOST, "{leaves}: {:?}", page(&rt));
    }
    assert!(!asked_by(&world, "GET /v1/cloud/jobs/job_1").contains(&String::from("acct_b")));

    go(&mut rt, Surface::Account);
    sign_in(&world, &mut rt, "account/sign-in", "acct_a");
    go(&mut rt, Surface::Automations);
    press(&mut rt, &task_key(&id));
    press(&mut rt, "automation/tab#2");
    press(&mut rt, PLACE_HERE);
    settled(&mut rt);
    assert_eq!((kept(&world).len(), place(&world)), (0, None), "{:?}", page(&rt));
    press(&mut rt, "automation/tab#0");
    world.platform.state().next.remove(JOB_FILES);
    press(&mut rt, "automation/fetch#0");
    settled(&mut rt);
    assert_eq!(says(&rt), "report.md", "{:?}", page(&rt));
    let saved = world.folder.path.join(".codepuppy/runs/job_1/artifacts/report.md");
    assert_eq!(std::fs::read(saved).unwrap(), REPORT);
}

/// The page says when the cloud really comes: at the times of what it was sent, by the clock on the wall here.
#[test]
fn what_comes_next_is_what_the_cloud_goes_by() {
    let world = World::new("cloud-upcoming");
    // One o'clock and seven minutes on the wall here.
    world.clock.advance_millis(7 * 60_000);
    world.clock.move_to_offset(540);
    let (_host, mut rt) = opened_on(&world);
    let times = |rt: &Runtime<WindowShell>| {
        let at = |at: usize| text_of(rt, &format!("automation/upcoming-{at}")).unwrap_or_default();
        [at(0), at(1)].map(|said| said.rsplit(' ').next().unwrap().to_owned())
    };
    press(&mut rt, "automation/repeat");
    press(&mut rt, "automation/repeat#4");
    press(&mut rt, "automation/every");
    press(&mut rt, "automation/every#1");
    press(&mut rt, PLACE_HERE);
    assert_eq!(times(&rt), ["13:37", "14:07"], "from now on");
    press(&mut rt, PLACE_CLOUD);
    assert_eq!(times(&rt), ["13:30", "14:00"], "twice an hour by the clock of the cloud");
    press(&mut rt, "automation/repeat");
    press(&mut rt, "automation/repeat#0");
    assert_eq!(times(&rt), ["09:00", "09:00"], "nine there is nine here");
    press(&mut rt, PLACE_HERE);
    assert_eq!(times(&rt), ["09:00", "09:00"]);
    press(&mut rt, PLACE_CLOUD);
    fill(&mut rt, TextInput::Sentence.key(), "总结昨天的新闻");
    press(&mut rt, "automation/new-create");
    settled(&mut rt);
    assert_eq!(kept(&world)[0]["cron"], json!("0 9 * * *"), "{:?}", page(&rt));
}

struct ShutdownOnDrop(Option<DesktopHost>);

impl Drop for ShutdownOnDrop {
    fn drop(&mut self) {
        if let Some(host) = self.0.take() {
            host.shutdown(PATIENCE);
        }
    }
}

fn cancels_sent(world: &World) -> usize {
    let asked = world.platform.state().asked.clone();
    asked.into_iter().filter(|(line, _)| line.ends_with("/cancel")).count()
}

fn deletes_sent(world: &World) -> usize {
    let asked = world.platform.state().asked.clone();
    asked.into_iter().filter(|(line, _)| line.starts_with("DELETE /v1/cloud/schedules/")).count()
}

#[cfg(unix)]
#[test]
fn c3_8_pre_recorded_entry_blocks_post_when_unwritable_and_recovers_orphan_across_restart() {
    use std::os::unix::fs::PermissionsExt;

    let world = World::new("c3-8-pre-write-restart");
    let (host, mut rt) = opened_on(&world);
    let mut guard = ShutdownOnDrop(Some(host.clone()));

    // 1. If the ledger directory cannot write the pending entry first, NO POST may leave to the cloud.
    let ledger_dir = ledger(&world).parent().unwrap().to_path_buf();
    std::fs::create_dir_all(&ledger_dir).unwrap();
    std::fs::set_permissions(&ledger_dir, std::fs::Permissions::from_mode(0o555)).unwrap();
    make(&mut rt, DAILY, true);
    std::fs::set_permissions(&ledger_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    let first_counts =
        (world.engine.state().posted.len(), asked_by(&world, "POST /v1/cloud/schedules").len(), kept(&world).len());
    assert_eq!(first_counts, (0, 0, 0), "failed pre-write on disk must prevent sending POST /v1/cloud/schedules");

    // 2. When pre-write succeeds and POST is accepted in cloud while answer + follow-up list are lost,
    //    shutting down and starting a new DesktopHost process on the same folder recovers and deletes the orphan.
    unheard(&world);
    make(&mut rt, DAILY, true);
    assert_eq!((asked_by(&world, "POST /v1/cloud/schedules").len(), kept(&world).len(), tasks(&host).len()), (1, 1, 0));
    world.platform.state().next.clear();
    drop(guard.0.take());
    host.shutdown(PATIENCE);
    drop((rt, host));

    let (restarted, mut rt2) = opened_on(&world);
    let _guard2 = ShutdownOnDrop(Some(restarted.clone()));
    pass(&world, &mut rt2, 120_000);
    let (runs_started, posts, jobs_stopped, plans_left) = (
        world.engine.state().posted.len(),
        asked_by(&world, "POST /v1/cloud/schedules").len(),
        cancels_sent(&world),
        kept(&world).len(),
    );
    assert_eq!(
        (runs_started, posts, jobs_stopped, plans_left, tasks(&restarted).len()),
        (0, 1, 0, 0, 0),
        "restarted process on the same folder must clean up the pre-recorded orphan schedule"
    );
}

#[test]
fn c3_9_refused_lookup_after_lost_create_keeps_pending_entry_and_cleans_up_later() {
    let world = World::new("c3-9-lookup-refused");
    let (host, mut rt) = opened_on(&world);
    let _guard = ShutdownOnDrop(Some(host.clone()));
    fates(&world, &[Fate::AnswerLost]);
    world.platform.state().next.insert(
        LIST.to_owned(),
        [Fate::Done, Fate::Refused(429, "rate_limited"), Fate::Refused(429, "rate_limited")].into(),
    );
    make(&mut rt, DAILY, true);
    assert_eq!((asked_by(&world, "POST /v1/cloud/schedules").len(), kept(&world).len(), tasks(&host).len()), (1, 1, 0));

    // Once 429 clears, polling must still have the pending entry and delete sch_1.
    world.platform.state().next.clear();
    pass(&world, &mut rt, 120_000);
    let (runs_started, posts, jobs_stopped, plans_left) = (
        world.engine.state().posted.len(),
        asked_by(&world, "POST /v1/cloud/schedules").len(),
        cancels_sent(&world),
        kept(&world).len(),
    );
    assert_eq!(
        (runs_started, posts, jobs_stopped, plans_left),
        (0, 1, 0, 0),
        "429 refusal while looking up an unclear creation must NOT clear the pending entry"
    );
}

#[test]
fn c3_10_orphan_waits_for_accepted_cancel_and_terminal_job_before_deleting_schedule() {
    const CANCEL: &str = "POST /v1/cloud/jobs/job_orphan_10/cancel";
    const DELETE: &str = "DELETE /v1/cloud/schedules/sch_1";
    let world = World::new("c3-10-orphan-order");
    let (host, mut rt) = opened_on(&world);
    let _guard = ShutdownOnDrop(Some(host.clone()));
    unheard(&world);
    make(&mut rt, DAILY, true);
    assert_eq!(kept(&world).len(), 1);
    {
        let mut state = world.platform.state();
        state.next.clear();
        state.schedules.fired.push((String::from("sch_1"), String::from("job_orphan_10"), NOW + 60_000));
        state.jobs.insert(String::from("job_orphan_10"), json!("running"));
        state.next.insert(CANCEL.to_owned(), [Fate::Refused(429, "rate_limited")].into());
    }

    // 1. Cancel is refused with 429 -> schedule MUST NOT be deleted and entry must stay.
    pass(&world, &mut rt, 120_000);
    assert_eq!(
        (asked_by(&world, CANCEL).len(), asked_by(&world, DELETE).len(), kept(&world).len()),
        (1, 0, 1),
        "refused stop must keep the orphan schedule and pending entry"
    );

    // 2. Cancel is accepted (status becomes "cancelling", still non-terminal) -> still wait before DELETE.
    pass(&world, &mut rt, 120_000);
    assert_eq!(
        (asked_by(&world, CANCEL).len(), asked_by(&world, DELETE).len(), kept(&world).len()),
        (2, 0, 1),
        "schedule must not be deleted while cancelled orphan job is still cancelling"
    );

    // 3. Job reaches terminal "cancelled" -> now DELETE runs without sending a redundant cancel.
    world.platform.state().jobs.insert(String::from("job_orphan_10"), json!("cancelled"));
    pass(&world, &mut rt, 120_000);
    let (runs_started, posts, jobs_stopped, plans_left) = (
        world.engine.state().posted.len(),
        asked_by(&world, "POST /v1/cloud/schedules").len(),
        asked_by(&world, CANCEL).len(),
        kept(&world).len(),
    );
    assert_eq!(
        (runs_started, posts, jobs_stopped, plans_left, asked_by(&world, DELETE).len()),
        (0, 1, 2, 0, 1),
        "orphan schedule is deleted only after all its jobs have ended"
    );
}

#[test]
fn c3_11_orphan_beyond_first_page_of_fired_jobs_is_stopped_before_schedule_is_deleted() {
    const CANCEL: &str = "POST /v1/cloud/jobs/job_orphan_106/cancel";
    let world = World::new("c3-11-orphan-pagination");
    let (host, mut rt) = opened_on(&world);
    let _guard = ShutdownOnDrop(Some(host.clone()));
    make(&mut rt, DAILY, true);
    press(&mut rt, NEW_KEY);
    unheard(&world);
    make(&mut rt, "每天 20 点检查备份", true);
    assert_eq!(kept(&world).len(), 2);
    {
        let mut state = world.platform.state();
        state.next.clear();
        for idx in 1..=105 {
            let job_id = format!("job_early_{idx}");
            state.schedules.fired.push((String::from("sch_1"), job_id.clone(), NOW + idx * 1_000));
            state.jobs.insert(job_id, json!("completed"));
        }
        state.schedules.fired.push((String::from("sch_2"), String::from("job_orphan_106"), NOW + 106_000));
        state.jobs.insert(String::from("job_orphan_106"), json!("running"));
    }

    pass(&world, &mut rt, 120_000);
    assert_eq!(asked_by(&world, CANCEL).len(), 1, "must paginate past first 100 fired jobs to stop job_orphan_106");
    assert_eq!(kept(&world).len(), 2, "sch_2 stays until job_orphan_106 finishes cancelling");

    world.platform.state().jobs.insert(String::from("job_orphan_106"), json!("cancelled"));
    pass(&world, &mut rt, 120_000);
    let (runs_started, posts, jobs_stopped, plans_left) = (
        world.engine.state().posted.len(),
        asked_by(&world, "POST /v1/cloud/schedules").len(),
        asked_by(&world, CANCEL).len(),
        kept(&world).len(),
    );
    assert_eq!((runs_started, posts, jobs_stopped, plans_left), (0, 2, 1, 1));
}

#[test]
fn c3_12_schedule_and_running_job_created_on_another_machine_are_left_alone() {
    let world = World::new("c3-12-other-machine");
    let (host, mut rt) = opened_on(&world);
    let _guard = ShutdownOnDrop(Some(host.clone()));
    make(&mut rt, DAILY, true);
    {
        let mut state = world.platform.state();
        state.schedules.kept.push(json!({
            "id": "sch_other_mac",
            "name": "另一台电脑的计划",
            "cron": "0 8 * * *",
            "tz": "Asia/Shanghai",
            "envelope": {
                "schema_version": 1,
                "idempotency_key": "cp-auto_other_mac",
                "autonomy": "pipeline",
                "kind": "research",
                "input": { "question": "整理另一台电脑的报告" }
            },
            "enabled": true,
            "next_fire_at": NOW + 3_600_000,
            "last_job_id": "job_other_mac",
            "consecutive_failures": 0,
            "disabled_reason": null,
            "created_at": NOW,
            "updated_at": NOW,
            OWNER: "acct_a",
        }));
        state.schedules.fired.push((String::from("sch_other_mac"), String::from("job_other_mac"), NOW + 60_000));
        state.jobs.insert(String::from("job_other_mac"), json!("running"));
    }

    pass(&world, &mut rt, 120_000);
    let (runs_started, posts, jobs_stopped, plans_left, deletes) = (
        world.engine.state().posted.len(),
        asked_by(&world, "POST /v1/cloud/schedules").len(),
        cancels_sent(&world),
        kept(&world).len(),
        deletes_sent(&world),
    );
    assert_eq!(
        (runs_started, posts, jobs_stopped, plans_left, deletes),
        (0, 1, 0, 2, 0),
        "another machine's schedule and running job under the same account must never be stopped or deleted"
    );
}

/// Finding 1 (I-45): an automation cloud run killed after writing `answer.md` and `report.md` and
/// before committing `artifacts.json` must adopt both files on restart without saving duplicates.
#[cfg(unix)]
#[test]
fn i45_automation_crash_after_answer_and_file_before_manifest_never_duplicates() {
    use std::os::unix::fs::PermissionsExt;
    use std::process::{Child, Command, Stdio};

    const CHILD_URL: &str = "CP_AUTO_CRASH_PLATFORM_URL";
    const CHILD_ROOT: &str = "CP_AUTO_CRASH_ROOT";
    const CHILD_FOLDER: &str = "CP_AUTO_CRASH_FOLDER";

    if let (Ok(url), Ok(root_dir), Ok(folder_dir)) =
        (std::env::var(CHILD_URL), std::env::var(CHILD_ROOT), std::env::var(CHILD_FOLDER))
    {
        let root = TempRoot::borrowed(PathBuf::from(root_dir), codepuppy_contracts::layout::BuildChannel::Dev);
        let folder = TempRoot::borrowed(PathBuf::from(folder_dir), codepuppy_contracts::layout::BuildChannel::Dev);
        let world = World::among(
            root,
            folder,
            production::CountingKeys::default(),
            Platform { url, state: Arc::default() },
            ToUpstream::start(),
        );
        let (_host, mut rt) = opened_on(&world);
        make(&mut rt, DAILY, true);
        world.clock.advance_millis(120_000);
        host_of(&rt).on_system_wake();
        let deadline = std::time::Instant::now() + PATIENCE;
        while std::time::Instant::now() < deadline {
            refresh(&mut rt);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        std::process::exit(0);
    }

    struct KillOnDrop(Child);
    impl Drop for KillOnDrop {
        fn drop(&mut self) {
            self.0.kill().ok();
            self.0.wait().ok();
        }
    }

    let world = World::new("cloud-auto-crash-before-manifest");
    let folder = std::fs::canonicalize(&world.folder.path).unwrap();
    let run_dir = folder.join(".codepuppy/runs/job_1");
    let artifacts = run_dir.join("artifacts");
    let gate = Arc::new(StepGate::default());
    let third = b"third file";

    {
        let mut state = world.platform.state();
        state.signing_in = String::from("acct_a");
        state.artifact_reads = Some(Arc::clone(&gate));
        state.schedules.fired.push((String::from("sch_1"), String::from("job_1"), NOW + 60_000));
        // Finding #3: two products with the same leaf name (`report.md`), killed after the second
        // (`art_report_2-report.md`) lands on disk and before `artifacts.json` records it.
        state.schedules.files.insert(
            String::from("job_1"),
            vec![
                ("art_report", "out/report.md", REPORT),
                ("art_report_2", "report.md", ANOTHER),
                ("art_third", "third.md", third),
            ],
        );
        state.jobs.insert(
            String::from("job_1"),
            json!({
                "kind": "research", "question": "What is new?", "searchBackend": "native",
                "finalAnswer": "Three things.", "citations": [],
            }),
        );
    }

    let child = Command::new(std::env::current_exe().unwrap())
        .args(["i45_automation_crash_after_answer_and_file_before_manifest_never_duplicates", "--exact", "--nocapture"])
        .env(CHILD_URL, &world.platform.url)
        .env(CHILD_ROOT, &world.root.path)
        .env(CHILD_FOLDER, &folder)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut guard = KillOnDrop(child);

    let deadline = std::time::Instant::now() + PATIENCE;
    // Gate entry 1 = art_report download; let it commit to artifacts.json normally, then pause on art_report_2.
    while gate.entered() < 1 {
        assert!(std::time::Instant::now() < deadline, "child never reached art_report download");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    gate.release(1);
    while gate.entered() < 2 {
        assert!(std::time::Instant::now() < deadline, "child never reached art_report_2 download");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    // Block artifacts.json updates in run_dir while allowing art_report_2-report.md to land in artifacts/.
    std::fs::set_permissions(&run_dir, std::fs::Permissions::from_mode(0o555)).unwrap();
    world.platform.state().artifact_reads = None;
    gate.open();

    let aside_path = artifacts.join("art_report_2-report.md");
    while std::fs::read(&aside_path).ok().as_deref() != Some(ANOTHER) {
        assert!(std::time::Instant::now() < deadline, "child never wrote art_report_2-report.md before kill");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    // End the child process abruptly before artifacts.json could record art_report_2.
    guard.0.kill().unwrap();
    guard.0.wait().unwrap();
    std::fs::set_permissions(&run_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    let before_record: Value = serde_json::from_slice(&std::fs::read(run_dir.join("artifacts.json")).unwrap()).unwrap();
    assert!(
        before_record["artifacts"].as_array().unwrap().iter().all(|e| e["descriptor"]["id"] != "art_report_2"),
        "art_report_2 must not yet be in artifacts.json before restart"
    );

    // Restart with a fresh host and finish the unsettled automation run.
    let (host, mut rt) = opened_on(&world);
    pass(&world, &mut rt, 120_000);

    let mut names: Vec<String> =
        std::fs::read_dir(&artifacts).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
    names.sort();
    assert_eq!(
        names,
        ["answer.md", "art_report_2-report.md", "report.md", "third.md"],
        "automation restart after crash must claim art_report_2-report.md without creating art_report_2-2-report.md"
    );
    assert_eq!(std::fs::read(artifacts.join("report.md")).unwrap(), REPORT);
    assert_eq!(std::fs::read(artifacts.join("art_report_2-report.md")).unwrap(), ANOTHER);
    assert_eq!(std::fs::read(artifacts.join("third.md")).unwrap(), third);
    let record: Value = serde_json::from_slice(&std::fs::read(run_dir.join("artifacts.json")).unwrap()).unwrap();
    let recorded_paths: Vec<(&str, &str)> = record["artifacts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| (entry["descriptor"]["id"].as_str().unwrap(), entry["local"]["savedPath"].as_str().unwrap()))
        .collect();
    assert_eq!(
        recorded_paths,
        [
            ("answer", "artifacts/answer.md"),
            ("art_report", "artifacts/report.md"),
            ("art_report_2", "artifacts/art_report_2-report.md"),
            ("art_third", "artifacts/third.md"),
        ]
    );
    assert_eq!(world.platform.count("POST /v1/cloud/schedules"), 1, "schedule creation POST must happen once");
    host.shutdown(PATIENCE);
}

#[test]
fn p0_2_unopenable_project_folder_waits_for_files_names_folder_and_fetches_on_return_and_button() {
    let world = World::new("p0-2-folder-unplugged");
    let project = std::fs::canonicalize(&world.folder.path).unwrap();
    let project_str = project.to_str().unwrap().to_owned();
    let (host, mut rt) = opened_on(&world);
    let _guard = ShutdownOnDrop(Some(host.clone()));
    make(&mut rt, DAILY, true);

    // 1. Project folder is unopenable when job_1 completes: waits for files, names folder, missing == 0, shows retry.
    std::fs::remove_dir_all(&project).unwrap();
    {
        let mut state = world.platform.state();
        state.schedules.fired.push((String::from("sch_1"), String::from("job_1"), NOW + 60_000));
        state.schedules.files.insert(String::from("job_1"), vec![("art_report", "report.md", REPORT)]);
        state.jobs.insert(String::from("job_1"), json!("completed"));
    }
    pass(&world, &mut rt, 120_000);
    let result_0 = text_of(&rt, "automation/run-0-result").unwrap_or_default();
    assert!(
        result_0.contains(&project_str),
        "page must name the unopenable project folder ({project_str}), got: {result_0:?}"
    );
    assert!(
        !result_0.contains("could not be saved"),
        "unopenable folder must wait for files instead of marking them lost: {result_0:?}"
    );
    assert!(element(&rt, "automation/fetch#0").is_some(), "retry button must be drawn while waiting for folder");
    let run_0 = &written(&world)["cloudRuns"][0];
    assert_eq!((run_0["awaitsFiles"].as_bool(), run_0.get("missing")), (Some(true), None), "{run_0}");

    // Folder returns -> pressing retry button saves the file.
    std::fs::create_dir_all(&project).unwrap();
    press(&mut rt, "automation/fetch#0");
    settled(&mut rt);
    assert_eq!(text_of(&rt, "automation/run-0-result").as_deref(), Some("report.md"), "{:?}", page(&rt));
    assert!(element(&rt, "automation/fetch#0").is_none());
    assert_eq!(std::fs::read(project.join(".codepuppy/runs/job_1/artifacts/report.md")).unwrap(), REPORT);

    // 2. Folder unopenable again for job_2 -> when folder returns, next poll delivers automatically without button.
    std::fs::remove_dir_all(&project).unwrap();
    {
        let mut state = world.platform.state();
        state.schedules.fired.push((String::from("sch_1"), String::from("job_2"), NOW + 180_000));
        state.schedules.files.insert(String::from("job_2"), vec![("art_auto", "auto.md", ANOTHER)]);
        state.jobs.insert(String::from("job_2"), json!("completed"));
    }
    pass(&world, &mut rt, 61_000);
    assert!(text_of(&rt, "automation/run-0-result").unwrap_or_default().contains(&project_str));
    std::fs::create_dir_all(&project).unwrap();
    pass(&world, &mut rt, 61_000);
    assert_eq!(text_of(&rt, "automation/run-0-result").as_deref(), Some("auto.md"), "{:?}", page(&rt));
    assert_eq!(std::fs::read(project.join(".codepuppy/runs/job_2/artifacts/auto.md")).unwrap(), ANOTHER);

    // 3. Lost is ONLY what the cloud no longer has (404 NotFound).
    std::fs::remove_dir_all(&project).unwrap();
    {
        let mut state = world.platform.state();
        state.schedules.fired.push((String::from("sch_1"), String::from("job_3"), NOW + 260_000));
        state.schedules.files.insert(String::from("job_3"), vec![("art_gone", "gone.md", REPORT)]);
        state.jobs.insert(String::from("job_3"), json!("completed"));
    }
    pass(&world, &mut rt, 61_000);
    assert!(text_of(&rt, "automation/run-0-result").unwrap_or_default().contains(&project_str));
    std::fs::create_dir_all(&project).unwrap();
    world
        .platform
        .state()
        .next
        .insert(String::from("GET /v1/cloud/jobs/job_3/artifacts"), [Fate::Refused(404, "not_found")].into());
    pass(&world, &mut rt, 61_000);
    assert_eq!(text_of(&rt, "automation/run-0-result").as_deref(), Some("1 files could not be saved"));
}

fn reopen_on_automations(world: &World) -> (DesktopHost, Runtime<WindowShell>) {
    let host = world.start();
    let mut rt = opened(host.open_window(Surface::Automations).headless(WINDOW, Env::new(false, 2.0)));
    until(&mut rt, "the restored plan page", |rt| element(rt, "automation/tab#2").is_some());
    (host, rt)
}

#[test]
fn p0_1_remove_stops_active_jobs_keeps_finished_files_and_bring_home_follows_running_job() {
    let world = World::new("p0-1-remove-and-bring-home");
    let folder = std::fs::canonicalize(&world.folder.path).unwrap();
    let (host, mut rt) = opened_on(&world);
    let mut guard = ShutdownOnDrop(Some(host.clone()));
    make(&mut rt, DAILY, true);

    // Part (a): Removing a cloud plan stops active jobs, hears they ended, saves already-finished files, then deletes.
    {
        let mut state = world.platform.state();
        state.schedules.fired.push((String::from("sch_1"), String::from("job_done"), NOW + 30_000));
        state.schedules.files.insert(String::from("job_done"), vec![("art_done", "done.md", REPORT)]);
        state.jobs.insert(String::from("job_done"), json!("completed"));
        state.schedules.fired.push((String::from("sch_1"), String::from("job_running"), NOW + 60_000));
        state.jobs.insert(String::from("job_running"), json!("running"));
    }
    remove(&mut rt);
    assert_eq!(
        asked_by(&world, "POST /v1/cloud/jobs/job_running/cancel"),
        ["acct_a"],
        "removing a cloud plan must stop its running job first"
    );
    assert_eq!(
        asked_by(&world, "DELETE /v1/cloud/schedules/sch_1"),
        Vec::<String>::new(),
        "schedule must not be deleted before its stopped job has ended"
    );
    assert_eq!(tasks(&host).len(), 1, "open removal wish stays on disk until confirmed");
    assert_eq!(text_of(&rt, "automation/state").as_deref(), Some("Stopping"), "{:?}", page(&rt));
    assert_eq!(text_of(&rt, "automation/next-run").as_deref(), Some("Stopping"), "{:?}", page(&rt));
    assert_eq!(
        std::fs::read(folder.join(".codepuppy/runs/job_done/artifacts/done.md")).unwrap(),
        REPORT,
        "run that finished before removal must still deliver its files"
    );

    // Crash/restart while job_running is still cancelling: page still shows Stopping, then finishes once cancelled.
    drop(guard.0.take());
    host.shutdown(PATIENCE);
    drop((rt, host));
    let (host, mut rt) = opened_on(&world);
    guard.0 = Some(host.clone());
    assert_eq!(text_of(&rt, "automation/state").as_deref(), Some("Stopping"), "{:?}", page(&rt));
    world.platform.state().jobs.insert(String::from("job_running"), json!("cancelled"));
    pass(&world, &mut rt, 120_000);
    assert_eq!(
        (asked_by(&world, "DELETE /v1/cloud/schedules/sch_1"), kept(&world).len(), tasks(&host).len()),
        (vec![String::from("acct_a")], 0, 0)
    );

    // Part (b): Bringing a plan home persists wish across restart, does NOT stop running job, and delivers its files.
    make(&mut rt, DAILY, true);
    {
        let mut state = world.platform.state();
        state.schedules.fired.push((String::from("sch_2"), String::from("job_home"), NOW + 200_000));
        state.schedules.files.insert(String::from("job_home"), vec![("art_home", "home.md", ANOTHER)]);
        state.jobs.insert(String::from("job_home"), json!("running"));
    }
    fates(&world, &[Fate::Lost]);
    press(&mut rt, "automation/tab#2");
    press(&mut rt, PLACE_HERE);
    settled(&mut rt);

    drop(guard.0.take());
    host.shutdown(PATIENCE);
    drop((rt, host));
    let gate = holds_changes(&world);
    let (host, mut rt) = reopen_on_automations(&world);
    guard.0 = Some(host.clone());
    assert_eq!(
        text_of(&rt, "automation/place-now").as_deref(),
        Some(said(&rt, Message::AutomationPlaceLocal).as_str()),
        "{:?}",
        page(&rt)
    );
    press_only(&mut rt, "automation/tab#2");
    let chosen_place = match node(&rt, "automation/place") {
        Some(codepuppy_ui::Node::Component(codepuppy_ui::components::Component::Segmented(s))) => s.chosen,
        _ => None,
    };
    assert_eq!(
        chosen_place,
        Some(0),
        "open bring-home wish after restart must show Local selected rather than reverting to Cloud"
    );
    assert!(reads(&rt, &said(&rt, Message::CommonSaving)), "{:?}", page(&rt));
    wait_cloud(&mut rt, &gate);
    world.platform.state().schedules.gate = None;
    gate.open();
    settled(&mut rt);
    assert_eq!((kept(&world).len(), place(&world), tasks(&host)[0].next_due.is_some()), (0, None, true));
    assert_eq!(
        asked_by(&world, "POST /v1/cloud/jobs/job_home/cancel"),
        Vec::<String>::new(),
        "bringing a plan home is no removal and must not stop the job under way"
    );

    press(&mut rt, "automation/tab#0");
    world.platform.state().jobs.insert(String::from("job_home"), json!("completed"));
    pass(&world, &mut rt, 120_000);
    assert_eq!(text_of(&rt, "automation/run-0-result").as_deref(), Some("home.md"), "{:?}", page(&rt));
    assert_eq!(std::fs::read(folder.join(".codepuppy/runs/job_home/artifacts/home.md")).unwrap(), ANOTHER);
}

/// The ledger of somebody whose cloud was asked for that, with nothing heard of it.
fn asked_to_pause(paused: bool) -> Value {
    json!([{ "id": "request_pause", "account": "acct_a", "wish": { "pauseAll": paused }, "isSent": true }])
}

#[test]
fn p0_5_open_pause_wish_on_startup_shows_paused_and_settles_with_cloud() {
    let world = World::new("p0-5-pause-wish-restart");
    let (host, mut rt) = opened_on(&world);
    let mut guard = ShutdownOnDrop(Some(host.clone()));
    make(&mut rt, DAILY, true);
    make(&mut rt, "每小时看一次邮件", false);
    let local_id = tasks(&host)[1].id.clone();

    // Crash right after the cloud was asked for the pause, which is on disk while paused is still false.
    drop(guard.0.take());
    host.shutdown(PATIENCE);
    drop((rt, host));
    let mut on_disk = written(&world);
    on_disk["accepted"] = asked_to_pause(true);
    std::fs::write(ledger(&world), on_disk.to_string()).unwrap();

    let gate = holds_changes(&world);
    let (host, mut rt) = reopen_on_automations(&world);
    guard.0 = Some(host.clone());
    assert_eq!(
        text_of(&rt, "automation/state").as_deref(),
        Some("Paused"),
        "an open pause on startup must show Paused on the cloud task page right away"
    );
    assert_eq!(label_of(&rt, PAUSE_KEY).as_deref(), Some("Resume all"));
    press_only(&mut rt, &task_key(&local_id));
    assert_eq!(
        text_of(&rt, "automation/state").as_deref(),
        Some("Paused"),
        "an open pause on startup must show Paused on the local task page instead of silently holding automations still"
    );
    wait_cloud(&mut rt, &gate);
    world.platform.state().schedules.gate = None;
    gate.open();
    settled(&mut rt);
    assert_eq!(
        (
            kept(&world)[0]["enabled"].as_bool(),
            host.automation_snapshot().unwrap().paused,
            written(&world).get("accepted")
        ),
        (Some(false), true, None)
    );

    // Undoing pause (paused: true, and acct_a wants to go on) found at startup shows resuming until cloud refuses and settles back.
    drop(guard.0.take());
    host.shutdown(PATIENCE);
    drop((rt, host));
    let mut on_disk = written(&world);
    on_disk["accepted"] = asked_to_pause(false);
    std::fs::write(ledger(&world), on_disk.to_string()).unwrap();
    fates(&world, &[Fate::Refused(429, "rate_limited")]);
    let gate = holds_changes(&world);

    let (host, mut rt) = reopen_on_automations(&world);
    guard.0 = Some(host.clone());
    assert_eq!(text_of(&rt, "automation/state"), None, "open resume wish shows unpaused until cloud answers");
    assert_eq!(label_of(&rt, PAUSE_KEY).as_deref(), Some("Pause all"));
    wait_cloud(&mut rt, &gate);
    world.platform.state().schedules.gate = None;
    gate.open();
    settled(&mut rt);
    assert_eq!(text_of(&rt, "automation/state").as_deref(), Some("Paused"));
    assert_eq!(label_of(&rt, PAUSE_KEY).as_deref(), Some("Resume all"));
    assert_eq!(
        (
            kept(&world)[0]["enabled"].as_bool(),
            host.automation_snapshot().unwrap().paused,
            written(&world).get("accepted")
        ),
        (Some(false), true, None)
    );
}

#[test]
fn p0_7_open_cloud_wishes_reconcile_without_any_window() {
    let drive_headless = |host: &DesktopHost, what: &str, done: &dyn Fn() -> bool| {
        poll_until(host, what, |host| {
            host.poll_automation_schedule();
            done() && host.pending_background_jobs() == 0
        });
    };

    let world = World::new("p0-7-windowless-wishes");
    let (host, mut rt) = opened_on(&world);
    let mut guard = ShutdownOnDrop(Some(host.clone()));

    // 1. Unheard move-to-cloud leaves PendingCloudSchedule on disk; closing all windows still cleans up sch_1.
    make(&mut rt, DAILY, false);
    press(&mut rt, "automation/tab#2");
    unheard(&world);
    press(&mut rt, PLACE_CLOUD);
    settled(&mut rt);
    assert_eq!((kept(&world).len(), place(&world)), (1, None));
    world.platform.state().next.clear();
    let closed_win = id_of(&rt);
    host.close_window(closed_win);
    drop(rt);
    assert!(host.window(closed_win).is_none());
    world.clock.advance_millis(901_000);
    drive_headless(&host, "windowless orphan cleanup", &|| kept(&world).is_empty());
    assert_eq!((kept(&world).len(), tasks(&host).len()), (0, 1));

    // 2. Cloud-only plan with an open Remove wish reconciles across a windowless background start.
    let mut rt = opened(host.open_window(Surface::Automations).headless(WINDOW, Env::new(false, 2.0)));
    settled(&mut rt);
    remove(&mut rt);
    make(&mut rt, "每天 20 点检查备份", true);
    {
        let mut state = world.platform.state();
        state.schedules.fired.push((String::from("sch_2"), String::from("job_bg"), NOW + 60_000));
        state.jobs.insert(String::from("job_bg"), json!("running"));
    }
    remove(&mut rt);
    drop(guard.0.take());
    host.shutdown(PATIENCE);
    drop((rt, host));

    world.platform.state().jobs.insert(String::from("job_bg"), json!("cancelled"));
    let headless = world.start();
    let _guard_bg = ShutdownOnDrop(Some(headless.clone()));
    let plan = codepuppy_desktop::BackgroundPlan { id: String::from("bg-wishes"), revision: 1 };
    assert_eq!(headless.resume_background_schedule(&plan), codepuppy_desktop::BackgroundResume::Resumed);
    drive_headless(&headless, "windowless remove wish cleanup", &|| {
        kept(&world).is_empty() && tasks(&headless).is_empty()
    });
    assert_eq!((kept(&world).len(), tasks(&headless).len()), (0, 0));
}

#[test]
fn doubt_2_10_pause_and_queued_wishes_belong_to_originating_account_across_switch_and_restart() {
    let enabled_of = |world: &World, id: &str| {
        kept(world).into_iter().find(|k| k["id"].as_str() == Some(id)).and_then(|k| k["enabled"].as_bool())
    };
    let world = World::new("doubt-2-10-pause-account");
    let (host, mut rt) = opened_on(&world);
    let mut guard = ShutdownOnDrop(Some(host.clone()));
    make(&mut rt, DAILY, true);
    let id_a = tasks(&host)[0].id.clone();

    account_becomes(&world, &mut rt, "acct_b");
    settled(&mut rt);
    go(&mut rt, Surface::Automations);
    make(&mut rt, "每天 20 点检查备份", true);

    account_becomes(&world, &mut rt, "acct_a");
    settled(&mut rt);
    go(&mut rt, Surface::Automations);
    press(&mut rt, &task_key(&id_a));
    press(&mut rt, "automation/tab#2");
    let mut other = another_window(&host);

    // 1. Doubt #2: acct_a queues PauseAll(true) behind a slow edit on id_a, switches to acct_b, edit finishes,
    //    then app crashes and restarts as acct_b -> acct_b's schedule sch_2 stays enabled, and acct_a's wish stays for acct_a.
    let gate = holds_changes(&world);
    press_only(&mut rt, "automation/repeat");
    press_only(&mut rt, "automation/repeat#1");
    wait_cloud(&mut rt, &gate);
    press_only(&mut other, PAUSE_KEY);
    account_becomes(&world, &mut rt, "acct_b");
    world.platform.state().schedules.gate = None;
    gate.open();
    settled(&mut rt);

    drop(guard.0.take());
    drop(other);
    host.shutdown(PATIENCE);
    drop((rt, host));

    let (host, mut rt) = reopen_on_automations(&world);
    guard.0 = Some(host.clone());
    pass(&world, &mut rt, 61_000);
    let b_enabled_after_restart = enabled_of(&world, "sch_2");

    account_becomes(&world, &mut rt, "acct_a");
    settled(&mut rt);
    go(&mut rt, Surface::Automations);
    pass(&world, &mut rt, 61_000);
    let a_enabled_on_return = enabled_of(&world, "sch_1");

    // 2. Doubt #10: acct_a unpauses, then presses PauseAll(true) whose cloud PATCH succeeds after switching to acct_b.
    if host.automation_snapshot().unwrap().paused {
        press(&mut rt, PAUSE_KEY);
        settled(&mut rt);
    }
    if enabled_of(&world, "sch_1") == Some(false) {
        press(&mut rt, &task_key(&id_a));
        press(&mut rt, "automation/enabled");
        settled(&mut rt);
    }
    let gate = holds_changes(&world);
    press_only(&mut rt, PAUSE_KEY);
    wait_cloud(&mut rt, &gate);
    account_becomes(&world, &mut rt, "acct_b");
    world.platform.state().schedules.gate = None;
    gate.open();
    settled(&mut rt);
    let b_untouched_while_a_inflight = (enabled_of(&world, "sch_2"), host.automation_snapshot().unwrap().paused);

    account_becomes(&world, &mut rt, "acct_a");
    settled(&mut rt);
    go(&mut rt, Surface::Automations);
    pass(&world, &mut rt, 61_000);
    let a_settled_after_inflight_ok = (enabled_of(&world, "sch_1"), host.automation_snapshot().unwrap().paused);

    assert_eq!(
        (b_enabled_after_restart, a_enabled_on_return, b_untouched_while_a_inflight, a_settled_after_inflight_ok),
        (Some(true), Some(false), (Some(true), false), (Some(false), true)),
    );
}

/// What is accepted is owed to its account, also when the application dies before its turn came, and when somebody
/// else is signed in as its turn comes.
#[test]
fn what_waited_for_its_turn_is_done_for_its_account_after_a_crash_and_after_another_account() {
    let world = World::new("cloud-owed-after-a-crash");
    let (host, mut rt) = opened_on(&world);
    let mut guard = ShutdownOnDrop(Some(host.clone()));
    make(&mut rt, DAILY, true);
    press(&mut rt, "automation/tab#2");
    let mut other = another_window(&host);
    let stands = |world: &World, host: &DesktopHost| {
        let there = kept(world).remove(0);
        let task = tasks(host).remove(0);
        let ScheduleSpec::Cron { expr } = &task.schedule else { panic!("{task:?}") };
        let (cron, here) = (there["cron"].as_str().unwrap().to_owned(), expr.expression().to_owned());
        (cron, here, there["enabled"] == true, task.enabled, host.automation_snapshot().unwrap().paused)
    };

    // Its account leaves while a switch-off waits behind an edit the cloud has not answered yet.
    let gate = holds_changes(&world);
    press_only(&mut rt, "automation/repeat");
    press_only(&mut rt, "automation/repeat#1");
    wait_cloud(&mut rt, &gate);
    press_only(&mut other, "automation/enabled");
    account_becomes(&world, &mut rt, "acct_b");
    world.platform.state().schedules.gate = None;
    gate.open();
    settled(&mut rt);
    assert_eq!(gate.overstayed(), 0);
    let asked_by_b = asked_by(&world, "PATCH /v1/cloud/schedules").iter().filter(|by| *by == "acct_b").count();
    assert_eq!((asked_by_b, stands(&world, &host).2), (0, true), "nobody else asks for it");
    account_becomes(&world, &mut rt, "acct_a");
    settled(&mut rt);
    pass(&world, &mut rt, 61_000);
    let after_another_account = stands(&world, &host);

    // The next ones the application dies upon: the pause waits, the edit is on its way, somebody else signed in.
    settled(&mut other);
    if !after_another_account.3 {
        press(&mut other, "automation/enabled");
        settled(&mut other);
    }
    go(&mut rt, Surface::Automations);
    let gate = holds_changes(&world);
    press_only(&mut rt, "automation/repeat");
    press_only(&mut rt, "automation/repeat#0");
    wait_cloud(&mut rt, &gate);
    press_only(&mut other, PAUSE_KEY);
    account_becomes(&world, &mut rt, "acct_b");
    let as_it_died = std::fs::read(ledger(&world)).unwrap();
    world.platform.state().schedules.gate = None;
    gate.open();
    settled(&mut rt);
    drop(guard.0.take());
    drop(other);
    host.shutdown(PATIENCE);
    drop((rt, host));
    std::fs::write(ledger(&world), as_it_died).unwrap();

    let (host, mut rt) = reopen_on_automations(&world);
    guard.0 = Some(host.clone());
    pass(&world, &mut rt, 61_000);
    let under_another = stands(&world, &host).2;
    account_becomes(&world, &mut rt, "acct_a");
    settled(&mut rt);
    pass(&world, &mut rt, 61_000);
    let after_the_crash = stands(&world, &host);

    let (workdays, daily) = (String::from("0 9 * * 1-5"), String::from("0 9 * * *"));
    assert_eq!(
        (after_another_account, under_another, after_the_crash, written(&world).get("accepted")),
        ((workdays.clone(), workdays, false, false, false), true, (daily.clone(), daily, false, true, true), None,),
        "{:?}",
        changes(&world)
    );
}

/// The cloud of one account may have it, and nobody heard. What another account wants of it then is kept and done by
/// itself once that is known: until then no other cloud starts it, and neither does this computer.
#[test]
fn while_one_cloud_may_have_an_automation_nobody_else_starts_it() {
    let world = World::new("cloud-maybe-there");
    let (host, mut rt) = opened_on(&world);
    let _guard = ShutdownOnDrop(Some(host.clone()));
    make(&mut rt, DAILY, false);
    press(&mut rt, "automation/tab#2");
    unheard(&world);
    press(&mut rt, PLACE_CLOUD);
    settled(&mut rt);
    let whose = || kept(&world).iter().map(|kept| kept[OWNER].as_str().unwrap().to_owned()).collect::<Vec<_>>();
    assert_eq!((whose(), place(&world)), (vec![String::from("acct_a")], None), "{:?}", page(&rt));

    account_becomes(&world, &mut rt, "acct_b");
    settled(&mut rt);
    press(&mut rt, &task_key(&tasks(&host)[0].id));
    press(&mut rt, "automation/tab#2");
    press(&mut rt, AGAIN_PLACE);
    settled(&mut rt);
    let refused = element(&rt, AGAIN_PLACE).is_some() || reads(&rt, &said(&rt, Message::AccountChanged));
    pass(&world, &mut rt, DAY);
    assert_eq!(
        (whose(), runs_of(&host), refused),
        (vec![String::from("acct_a")], Vec::new(), false),
        "{:?}",
        page(&rt)
    );

    // Its account takes away what nobody there wants any more, and the wish of the other one has its turn.
    account_becomes(&world, &mut rt, "acct_a");
    settled(&mut rt);
    assert_eq!((whose(), place(&world)), (Vec::new(), None), "{:?}", changes(&world));
    account_becomes(&world, &mut rt, "acct_b");
    settled(&mut rt);
    let there: Vec<_> = kept(&world).iter().map(|kept| kept["id"].as_str().unwrap().to_owned()).collect();
    assert_eq!((whose(), place(&world)), (vec![String::from("acct_b")], there.first().cloned()), "{:?}", page(&rt));
    assert_eq!((runs_of(&host), written(&world).get("accepted")), (Vec::new(), None));
}

/// What nobody but this computer has to do about a change needs no account and no cloud. The application ended before it
/// was done, and at the next start the disk takes nothing for a while.
#[cfg(unix)]
#[test]
fn what_was_changed_here_is_done_once_the_disk_takes_it() {
    use std::os::unix::fs::PermissionsExt;

    let world = World::new("cloud-none-signed-in");
    let host = world.start();
    let mut rt = opened(host.open_window(Surface::Automations).headless(WINDOW, Env::new(false, 2.0)));
    settled(&mut rt);
    for sentence in [DAILY, "每周一 10 点整理周报", "每天 20 点检查备份"] {
        make(&mut rt, sentence, false);
    }
    let ids: Vec<_> = tasks(&host).into_iter().map(|task| task.id).collect();
    host.shutdown(PATIENCE);
    drop((rt, host));
    let mut left = written(&world);
    left["accepted"] = json!([
        { "id": "req_off", "wish": { "turn": { "id": ids[0], "enabled": false } } },
        { "id": "req_named", "wish": { "save": { "id": ids[1], "change": { "name": "周报" } } } },
        { "id": "req_gone", "wish": { "remove": ids[2] } },
        { "id": "req_paused", "wish": { "pauseAll": true } },
    ]);
    std::fs::write(ledger(&world), serde_json::to_vec(&left).unwrap()).unwrap();
    let folder = ledger(&world).parent().unwrap().to_owned();
    let takes = |mode| std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(mode)).unwrap();

    takes(0o500);
    let (host, mut rt) = reopen_on_automations(&world);
    let _guard = ShutdownOnDrop(Some(host.clone()));
    settled(&mut rt);
    let stand = || {
        let known = host.automation_snapshot().unwrap();
        let of = |id| known.tasks.iter().find(|task| &task.id == id).map(|task| (task.name.clone(), task.enabled));
        (of(&ids[0]).map(|(_, on)| on), of(&ids[1]).map(|(name, _)| name), of(&ids[2]).is_some(), known.paused)
    };
    let before = stand();
    takes(0o700);
    assert_eq!((before.0, before.2, before.3), (Some(true), true, false), "nothing of it could be written");
    for _ in 0..2 {
        pass(&world, &mut rt, 31_000);
    }
    let owed = written(&world).get("accepted").cloned();
    assert_eq!((stand(), owed), ((Some(false), Some(String::from("周报")), false, true), None));
}

/// Whoever switches an automation off stops what waits of it for themselves, as whoever pauses all of them does.
#[test]
fn switching_one_off_ends_no_waiting_run_of_another_account() {
    let world = World::new("cloud-off-for-one");
    let (host, mut rt) = opened_on(&world);
    let _guard = ShutdownOnDrop(Some(host.clone()));
    for sentence in [DAILY, "每周一 10 点整理周报"] {
        make(&mut rt, sentence, false);
    }
    let ids: Vec<_> = tasks(&host).into_iter().map(|task| task.id).collect();
    account_becomes(&world, &mut rt, "acct_b");
    settled(&mut rt);
    for id in &ids {
        press(&mut rt, &task_key(id));
        press(&mut rt, "automation/run-now");
        settled(&mut rt);
    }
    let waits = || runs_of(&host).iter().map(|run| run.phase.is_waiting()).collect::<Vec<_>>();
    assert_eq!(waits(), [false, true], "{:?}", runs_of(&host));

    account_becomes(&world, &mut rt, "acct_a");
    settled(&mut rt);
    press(&mut rt, &task_key(&ids[1]));
    press(&mut rt, "automation/enabled");
    settled(&mut rt);
    let phase = written(&world)["runs"][1]["phase"].clone();
    assert_eq!((tasks(&host)[1].enabled, waits()[1]), (false, true), "{phase}");
}

/// The cloud did it, and the application died before it heard so. What it is told again is what was asked for then, also
/// when the computer is somewhere else by now.
#[test]
fn an_edit_is_told_again_as_it_was_asked_for() {
    let world = World::new("cloud-edit-again");
    world.clock.move_to_zone("Asia/Shanghai", 480);
    let (host, mut rt) = opened_on(&world);
    let mut guard = ShutdownOnDrop(Some(host.clone()));
    make(&mut rt, DAILY, true);
    press(&mut rt, "automation/tab#2");
    let gate = holds_changes(&world);
    press_only(&mut rt, "automation/repeat");
    press_only(&mut rt, "automation/repeat#1");
    wait_cloud(&mut rt, &gate);
    let as_it_died = std::fs::read(ledger(&world)).unwrap();
    world.platform.state().schedules.gate = None;
    gate.open();
    settled(&mut rt);
    drop(guard.0.take());
    host.shutdown(PATIENCE);
    drop((rt, host));
    std::fs::write(ledger(&world), as_it_died).unwrap();

    world.clock.move_to_zone("America/New_York", -300);
    let (host, mut rt) = reopen_on_automations(&world);
    guard.0 = Some(host.clone());
    settled(&mut rt);
    pass(&world, &mut rt, 61_000);
    let told: Vec<_> = {
        let changes = world.platform.state().schedules.changes.clone();
        changes.into_iter().filter(|(line, _)| line.starts_with("PATCH ")).map(|(_, body)| body).collect()
    };
    assert_eq!((told.len(), &told[0], &told[0]["tz"]), (2, &told[1], &json!("Asia/Shanghai")));
    let there = kept(&world).remove(0);
    assert_eq!((&there["cron"], &there["tz"]), (&json!("0 9 * * 1-5"), &json!("Asia/Shanghai")));
    assert_eq!(
        (tasks(&host)[0].schedule.clone(), written(&world).get("accepted")),
        (ScheduleSpec::cron("0 9 * * 1-5").unwrap(), None,)
    );
}

/// The platform only drops a job that ended, days after that. Whether it was done nobody can say then, so it is not told
/// as one that failed.
#[test]
fn a_run_the_cloud_does_not_have_any_more_is_not_said_to_have_failed() {
    let world = World::new("cloud-run-gone");
    let (host, mut rt) = opened_on(&world);
    let _guard = ShutdownOnDrop(Some(host));
    make(&mut rt, DAILY, true);
    {
        let mut state = world.platform.state();
        state.schedules.fired.push((String::from("sch_1"), String::from("job_1"), NOW + 60_000));
        state.jobs.insert(String::from("job_1"), json!("running"));
    }
    pass(&world, &mut rt, 120_000);
    assert_eq!(text_of(&rt, "automation/run-0-result").as_deref(), Some("Running now"));
    world.platform.state().schedules.fired.clear();
    let status = "GET /v1/cloud/jobs/job_1";
    world.platform.state().next.insert(status.into(), [Fate::Refused(404, "not_found")].into());
    pass(&world, &mut rt, 61_000);
    let asked = world.platform.count(status);
    let ended = written(&world)["cloudRuns"][0]["state"].clone();
    let says = text_of(&rt, "automation/run-0-result");
    assert_eq!((says, ended), (Some(said(&rt, Message::CloudTaskGone)), json!("gone")), "{:?}", page(&rt));
    pass(&world, &mut rt, 61_000);
    assert_eq!(world.platform.count(status), asked, "there is nothing more to be heard of it");
}

#[test]
fn doubt_167_first_file_list_404_keeps_paid_run_unsettled_and_fetches_file_on_recovery() {
    let world = World::new("doubt-167-first-list-404");
    let folder = std::fs::canonicalize(&world.folder.path).unwrap();
    let (host, mut rt) = opened_on(&world);
    let _guard = ShutdownOnDrop(Some(host.clone()));
    make(&mut rt, DAILY, true);
    {
        let mut state = world.platform.state();
        state.schedules.fired.push((String::from("sch_1"), String::from("job_167"), NOW + 60_000));
        state.schedules.files.insert(String::from("job_167"), vec![("art_167", "report.md", REPORT)]);
        state.jobs.insert(String::from("job_167"), json!("completed"));
        state
            .next
            .insert(String::from("GET /v1/cloud/jobs/job_167/artifacts"), [Fate::Refused(404, "not_found")].into());
    }
    pass(&world, &mut rt, 120_000);
    let first_look_says = text_of(&rt, "automation/run-0-result");
    let has_retry_button = element(&rt, "automation/fetch#0").is_some();

    pass(&world, &mut rt, 61_000);
    let recovered_says = text_of(&rt, "automation/run-0-result");
    let saved_bytes_match =
        std::fs::read(folder.join(".codepuppy/runs/job_167/artifacts/report.md")).ok().as_deref() == Some(REPORT);

    assert_eq!(
        (first_look_says.as_deref(), has_retry_button, recovered_says.as_deref(), saved_bytes_match),
        (Some("The files could not be fetched"), true, Some("report.md"), true),
    );
}

#[test]
fn doubt_86_unsettled_paid_run_survives_105_later_runs_and_lookback_window_and_delivers_on_folder_return() {
    let world = World::new("doubt-86-unsettled-history");
    let base = std::fs::canonicalize(&world.folder.path).unwrap();
    let offline_drive = base.join("offline-drive");
    let online_drive = base.join("online-drive");
    std::fs::create_dir_all(&offline_drive).unwrap();
    std::fs::create_dir_all(&online_drive).unwrap();

    let (host, mut rt) = opened_on(&world);
    let _guard = ShutdownOnDrop(Some(host.clone()));
    make(&mut rt, "每小时看一次邮件", true);
    make(&mut rt, "每日备份巡检", true);
    // Select the first plan ("每小时看一次邮件", `sch_1`) to configure its project folder.
    press(&mut rt, &task_key(&tasks(&host)[0].id));

    let set_project = |rt: &mut Runtime<WindowShell>, dir: &std::path::Path| {
        press(rt, "automation/tab#2");
        press(rt, "automation/project");
        until(rt, "the dialog", |rt| rt.file_dialog().is_some());
        rt.resolve_file_dialog(Some(dir.to_path_buf())).unwrap();
        refresh(rt);
        settled(rt);
        press(rt, "automation/tab#0");
    };
    set_project(&mut rt, &offline_drive);

    // J0 completes while its project drive is unplugged.
    std::fs::remove_dir_all(&offline_drive).unwrap();
    let t0 = NOW + 60_000;
    {
        let mut state = world.platform.state();
        state.schedules.fired.push((String::from("sch_1"), String::from("job_0"), t0));
        state.schedules.files.insert(String::from("job_0"), vec![("art_0", "paid_first.md", REPORT)]);
        state.jobs.insert(String::from("job_0"), json!("completed"));
    }
    pass(&world, &mut rt, 120_000);

    // Switch project to online_drive; 105 subsequent paid runs complete and settle over 8 days (> 7-day lookback).
    set_project(&mut rt, &online_drive);
    {
        let mut state = world.platform.state();
        for idx in 1..=105_i64 {
            let jid = format!("job_{idx}");
            let at = t0 + idx * 6_600_000;
            state.schedules.fired.push((String::from("sch_1"), jid.clone(), at));
            state.jobs.insert(jid, json!("completed"));
        }
    }
    let delivered_once = vec![("art_1", "delivered_once.md", REPORT)];
    world.platform.state().schedules.files.insert(String::from("job_1"), delivered_once);
    for _ in 0..8 {
        pass(&world, &mut rt, DAY + 61_000);
    }
    // What was delivered stays so, although the cloud names it again for as long as J0 waits.
    let third_drive = base.join("third-drive");
    std::fs::create_dir_all(&third_drive).unwrap();
    set_project(&mut rt, &third_drive);
    for _ in 0..3 {
        pass(&world, &mut rt, 61_000);
    }
    let delivered_to =
        |drive: &std::path::Path| drive.join(".codepuppy/runs/job_1/artifacts/delivered_once.md").exists();
    assert_eq!(
        (delivered_to(&online_drive), delivered_to(&third_drive)),
        (true, false),
        "a job that was delivered is delivered again, to the project of now"
    );

    let j0_kept = written(&world)["cloudRuns"]
        .as_array()
        .is_some_and(|arr| arr.iter().any(|r| r["job"].as_str() == Some("job_0")));

    // Reconnect offline_drive and expose a job of `sch_2` at `t0` on the wire to prove `fired-jobs?since=` never passed J0.
    std::fs::create_dir_all(&offline_drive).unwrap();
    {
        let mut state = world.platform.state();
        state.schedules.fired.push((String::from("sch_2"), String::from("job_at_t0"), t0));
        state.jobs.insert(String::from("job_at_t0"), json!("completed"));
    }
    pass(&world, &mut rt, 61_000);
    let since_never_passed_j0 = written(&world)["cloudRuns"]
        .as_array()
        .is_some_and(|arr| arr.iter().any(|r| r["job"].as_str() == Some("job_at_t0")));
    let j0_delivered =
        std::fs::read(offline_drive.join(".codepuppy/runs/job_0/artifacts/paid_first.md")).ok().as_deref()
            == Some(REPORT);

    assert_eq!((j0_kept, since_never_passed_j0, j0_delivered), (true, true, true));
}
