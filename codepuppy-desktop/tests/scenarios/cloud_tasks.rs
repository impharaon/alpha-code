//! Tasks the user starts in the cloud from the page of an ability (`ipc.cloud`): the Production composition behind
//! a real headless window, against a platform of the test that takes a task once for each key, as alpha-platform
//! does. What counts is what the platform was asked, what the page says and what lies in the chosen folder.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/entrypoints.rs"]
mod entrypoints;
#[path = "../support/wave1.rs"]
mod fixtures;
#[path = "../support/packages.rs"]
mod packages;
#[path = "../support/production.rs"]
mod production;
#[path = "../support/desktop.rs"]
mod support;
#[path = "../support/wave2.rs"]
mod wave2;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use codepuppy_contracts::system::SystemFailure;
use codepuppy_desktop::{DesktopHost, Surface, WindowShell};
use codepuppy_platform::system::editors::InstalledEditor;
use codepuppy_platform::system::files::{CopyPlace, Handed, SystemFilesPort};
use codepuppy_ui::Message;
use codepuppy_ui::components::open_key;
use codepuppy_ui::host::{Env, Runtime};
use serde_json::{Value, json};

use entrypoints::*;
use support::*;

/// High enough that the page of a package with its forms fits.
const WINDOW: (f32, f32) = (1280.0, 2600.0);
/// What stands before the name of a cloud task in the key of its card.
const ABILITY: &str = "customization/offer/package:cloud-tasks/";
/// The forms of `package:cloud-tasks`, in the order of the page: a question, then code and the type of a document.
const QUESTION: &str = "cloud-task/field-00";
const CODE: &str = "cloud-task/field-01";
const START: &str = "cloud-task/start#0";
const START_DOCS: &str = "cloud-task/start#1";
const CANCEL: &str = "cloud-task/cancel#0";
const DISPATCH: &str = "POST /v1/cloud/jobs";
const ADMISSION: &str = "GET /v1/cloud/account-status";
const REPORT: &[u8] = "# 结论\n三件事".as_bytes();

/// Notes which file is opened.
#[derive(Default)]
struct Opened(Mutex<Vec<PathBuf>>);

impl SystemFilesPort for Opened {
    fn editors(&self) -> Vec<InstalledEditor> {
        Vec::new()
    }

    fn open(&self, handed: Handed<'_>, _: Option<&str>) -> Result<(), SystemFailure> {
        let file = match handed {
            Handed::OfWorkspace { workspace, file } => workspace.join(file),
            Handed::Own(path) => path.to_owned(),
        };
        self.0.lock().unwrap().push(file);
        Ok(())
    }

    fn look(&self, _: Handed<'_>) -> Result<(), SystemFailure> {
        Err(SystemFailure::Unsupported)
    }

    fn reveal(&self, _: Handed<'_>) -> Result<(), SystemFailure> {
        Err(SystemFailure::Unsupported)
    }

    fn save_copy(&self, _: Handed<'_>, _: &CopyPlace) -> Result<(), SystemFailure> {
        Err(SystemFailure::Unsupported)
    }
}

/// The desktop of somebody signed in, with the package of the cloud tasks installed and on the page.
fn opened_on(world: &World) -> (DesktopHost, Runtime<WindowShell>) {
    publish_catalog(&world.platform);
    let host = world.start();
    let mut rt = opened(host.open_window(Surface::Account).headless(WINDOW, Env::new(false, 2.0)));
    settled(&mut rt);
    sign_in(world, &mut rt, "account/sign-in", "acct_a");
    go(&mut rt, Surface::Customization);
    until(&mut rt, "the catalog", |rt| !cards(rt, ABILITY).is_empty());
    let ability = cards(&rt, ABILITY).remove(0).0;
    press(&mut rt, &open_key(&ability));
    // What it sends is read before it is enabled, and then its package is shown.
    press(&mut rt, "customization/offer-start");
    settled(&mut rt);
    (host, rt)
}

/// What the page asked for came to its end.
fn settled(rt: &mut Runtime<WindowShell>) {
    until(rt, "the end of the presses", |rt| host_of(rt).pending_background_jobs() == 0);
    until(rt, "the end of what followed", |rt| host_of(rt).pending_background_jobs() == 0);
}

/// Time passes with the application open.
fn pass(world: &World, rt: &mut Runtime<WindowShell>, millis: u32) {
    world.clock.advance_millis(millis);
    settled(rt);
}

/// Whether the page says `words` anywhere.
fn reads(rt: &Runtime<WindowShell>, words: &str) -> bool {
    rt.elements().iter().any(|element| element.text.as_deref() == Some(words))
}

fn tells(rt: &Runtime<WindowShell>, message: Message) -> bool {
    reads(rt, &said(rt, message))
}

/// Every key of the forms with what it says, for a failure.
fn page(rt: &Runtime<WindowShell>) -> Vec<(String, String)> {
    drawn(rt).into_iter().filter(|(key, _)| key.starts_with("cloud-task")).collect()
}

/// Presses `start` and chooses `folder` for the results.
fn start(rt: &mut Runtime<WindowShell>, start: &str, folder: Option<&Path>) {
    press(rt, start);
    refresh(rt);
    let (_, options) = rt.file_dialog().unwrap_or_else(|| panic!("no folder is asked for: {:?}", page(rt)));
    assert_eq!(options.title, said(rt, Message::CloudTaskFolder));
    rt.resolve_file_dialog(folder.map(Path::to_owned)).unwrap();
    settled(rt);
}

fn dispatched(world: &World) -> Vec<Value> {
    world.platform.state().dispatched.clone()
}

/// Whether the page offers to stop the task.
fn is_running(rt: &Runtime<WindowShell>) -> bool {
    element(rt, CANCEL).is_some()
}

/// The files `job` made, and that it is done.
fn done(world: &World, job: &str, files: Vec<MadeFile>) {
    let mut state = world.platform.state();
    state.schedules.files.insert(job.to_owned(), files);
    // What `researchRun` of the service returns.
    let result = json!({
        "kind": "research", "question": "What is new?", "searchBackend": "native", "subQuestions": ["What?"],
        "finalAnswer": "Three things.", "citations": ["https://example.com/news"],
    });
    state.jobs.insert(job.to_owned(), result);
}

/// From the form to the files, without a restart and in the folder the user chose, which is no project of theirs.
#[test]
fn a_task_is_started_from_its_form_and_what_it_made_comes_to_the_chosen_folder() {
    let applications = Arc::new(Opened::default());
    let mut world = World::new("cloud-task");
    world.user_files.system = Some(applications.clone());
    let (_host, mut rt) = opened_on(&world);
    let folder = std::fs::canonicalize(&world.folder.path).unwrap().join("results");
    std::fs::create_dir(&folder).unwrap();
    // What the platform says before anything is sent, and what is still to do.
    assert!(tells(&rt, Message::CloudTaskReady), "{:?}", page(&rt));
    assert!(reads(&rt, "¥1000.00") && reads(&rt, "16,000 / 16,000"), "{:?}", drawn(&rt));
    fill(&mut rt, QUESTION, "What is new?");

    // Closing the dialog sends nothing, and the question stays.
    start(&mut rt, START, None);
    assert_eq!((dispatched(&world).len(), value(&rt, QUESTION).as_str()), (0, "What is new?"));
    start(&mut rt, START, Some(&folder));
    let sent = dispatched(&world);
    assert_eq!(sent.len(), 1, "{:?}", page(&rt));
    assert_eq!((&sent[0]["kind"], &sent[0]["input"]["question"]), (&json!("research"), &json!("What is new?")));
    assert_eq!(sent[0]["budget"]["max_iter"], json!(25));
    assert!(tells(&rt, Message::CloudTaskQueued) && is_running(&rt), "{:?}", page(&rt));
    // The other form is its own.
    fill(&mut rt, CODE, "fn main() {}");

    world.platform.state().jobs.insert(String::from("job_acct_a_1"), json!("running"));
    pass(&world, &mut rt, 3_100);
    assert!(tells(&rt, Message::CloudTaskProgress), "{:?}", page(&rt));

    done(&world, "job_acct_a_1", vec![("art_report", "out/report.md", REPORT)]);
    pass(&world, &mut rt, 3_100);
    assert!(tells(&rt, Message::CloudTaskDone) && !is_running(&rt), "{:?}", drawn(&rt));
    let run = folder.join(".codepuppy/runs/job_acct_a_1");
    assert_eq!(std::fs::read(run.join("artifacts/report.md")).unwrap(), REPORT);
    assert!(run.join("status.json").exists());
    assert!(reads(&rt, &run.display().to_string()) && reads(&rt, "Three things."), "{:?}", drawn(&rt));
    let answer = std::fs::read_to_string(run.join("artifacts/answer.md")).unwrap();
    assert!(answer.starts_with("Three things.") && answer.contains("https://example.com/news"), "{answer}");
    press(&mut rt, "cloud-task/file#0");
    press(&mut rt, "cloud-task/file#1");
    settled(&mut rt);
    let opened = applications.0.lock().unwrap().clone();
    assert_eq!(opened, ["artifacts/answer.md", "artifacts/report.md"].map(|file| run.join(file)));

    // The same question again is another task: the first one is over.
    start(&mut rt, START, Some(&folder));
    assert_eq!(dispatched(&world).len(), 2);
    assert_eq!(value(&rt, CODE), "fn main() {}");
    world.nothing_left_this_computer();
}

/// Nobody hears whether the cloud took the task. It is asked for under its key until somebody does, and pressed
/// once more it is the same task.
#[test]
fn a_task_whose_answer_was_lost_is_started_once() {
    let world = World::new("cloud-task-lost");
    let (_host, mut rt) = opened_on(&world);
    fill(&mut rt, QUESTION, "What is new?");
    world.platform.state().next.insert(DISPATCH.into(), vec![Fate::AnswerLost, Fate::Lost, Fate::Lost].into());
    let folder = world.folder.path.clone();
    start(&mut rt, START, Some(&folder));
    assert!(tells(&rt, Message::CloudTaskUnknownSend) && !is_running(&rt), "{:?}", drawn(&rt));
    assert_eq!((dispatched(&world).len(), world.platform.count(DISPATCH)), (1, 3));
    start(&mut rt, START, Some(&folder));
    assert!(is_running(&rt), "{:?}", drawn(&rt));
    assert_eq!((dispatched(&world).len(), world.platform.count(DISPATCH)), (1, 4));
}

/// What the platform refuses is said with the way on, and the question is asked of nobody else.
#[test]
fn a_refused_task_says_why_and_a_folder_that_is_gone_is_chosen_again() {
    let world = World::new("cloud-task-refused");
    let (_host, mut rt) = opened_on(&world);
    let ready = |rt: &Runtime<WindowShell>| {
        let words = said(rt, Message::CloudTaskReady);
        rt.elements().iter().filter(|element| element.text.as_deref() == Some(words.as_str())).count()
    };
    let forms = ready(&rt);
    fill(&mut rt, QUESTION, "What is new?");
    start(&mut rt, START, Some(&world.folder.path.join("no such folder")));
    assert!(tells(&rt, Message::CloudTaskNoFolder), "{:?}", drawn(&rt));
    assert_eq!(world.platform.count(DISPATCH), 0);
    let refused = Fate::Refused(402, "account_wallet_insufficient");
    world.platform.state().next.insert(DISPATCH.into(), vec![refused].into());
    start(&mut rt, START, Some(&world.folder.path));
    assert!(tells(&rt, Message::CloudTaskWallet) && !is_running(&rt), "{:?}", drawn(&rt));
    // The refusal stands in the place of what was said before it, and the other form is still ready.
    assert_eq!((tells(&rt, Message::CloudTaskTopUp), ready(&rt)), (true, forms - 1), "{:?}", drawn(&rt));
    // Typing on is another try.
    fill(&mut rt, QUESTION, " Really?");
    assert_eq!(ready(&rt), forms, "{:?}", drawn(&rt));
}

#[test]
fn a_task_is_stopped_when_the_cloud_says_so() {
    let world = World::new("cloud-task-stopped");
    let (_host, mut rt) = opened_on(&world);
    fill(&mut rt, QUESTION, "What is new?");
    start(&mut rt, START, Some(&world.folder.path));
    press(&mut rt, CANCEL);
    settled(&mut rt);
    assert!(tells(&rt, Message::CloudTaskCancelling), "{:?}", drawn(&rt));
    world.platform.state().jobs.insert(String::from("job_acct_a_1"), json!("cancelled"));
    pass(&world, &mut rt, 3_100);
    assert!(!tells(&rt, Message::CloudTaskCancelling) && !is_running(&rt), "{:?}", drawn(&rt));
    assert!(tells(&rt, Message::CloudTaskRunFailed), "{:?}", drawn(&rt));
}

/// The wish to stop is kept, and told until the cloud has heard it. The page does not say before that the task is
/// over, nor does it take the wish back.
#[test]
fn a_stop_the_cloud_did_not_hear_is_told_again_until_it_did() {
    let (stop, about) = ("POST /v1/cloud/jobs/job_acct_a_1/cancel", "GET /v1/cloud/jobs/job_acct_a_1");
    for is_restarted in [false, true] {
        let world = World::new("cloud-task-stop-lost");
        let (host, mut rt) = opened_on(&world);
        fill(&mut rt, QUESTION, "What is new?");
        start(&mut rt, START, Some(&world.folder.path));
        for line in [stop, about] {
            world.platform.state().next.insert(line.into(), vec![Fate::Lost].into());
        }
        press(&mut rt, CANCEL);
        settled(&mut rt);
        assert_eq!(world.platform.count(stop), 1);
        assert!(tells(&rt, Message::CloudTaskCancelling) && !is_running(&rt), "{:?}", page(&rt));
        assert!(!tells(&rt, Message::CloudTaskRunFailed), "{:?}", page(&rt));

        if is_restarted {
            host.shutdown(PATIENCE);
            drop((rt, host));
            let host = world.start();
            let mut rt = opened(host.open_window(Surface::Account).headless(WINDOW, Env::new(false, 2.0)));
            settled(&mut rt);
            pass(&world, &mut rt, 1_100);
            assert_eq!(world.platform.count(stop), 2, "{:?}", world.platform.state().asked);
            continue;
        }
        pass(&world, &mut rt, 3_100);
        assert_eq!(world.platform.count(stop), 2, "{:?}", world.platform.state().asked);
        // It heard it now, and takes its time.
        pass(&world, &mut rt, 3_100);
        assert_eq!(world.platform.count(stop), 2, "{:?}", world.platform.state().asked);
        assert!(tells(&rt, Message::CloudTaskCancelling) && !is_running(&rt), "{:?}", page(&rt));
        world.platform.state().jobs.insert(String::from("job_acct_a_1"), json!("cancelled"));
        pass(&world, &mut rt, 3_100);
        assert!(!tells(&rt, Message::CloudTaskCancelling) && !is_running(&rt), "{:?}", page(&rt));
    }
}

/// What the cloud refuses is no unknown: the page says so, and nobody asks again on their own.
#[test]
fn a_stop_the_cloud_refuses_is_said_and_can_be_pressed_again() {
    let stop = "POST /v1/cloud/jobs/job_acct_a_1/cancel";
    let world = World::new("cloud-task-stop-refused");
    let (_host, mut rt) = opened_on(&world);
    fill(&mut rt, QUESTION, "What is new?");
    start(&mut rt, START, Some(&world.folder.path));
    world.platform.state().next.insert(stop.into(), vec![Fate::Refused(402, "account_suspended")].into());
    press(&mut rt, CANCEL);
    settled(&mut rt);
    assert!(tells(&rt, Message::CloudTaskSuspended) && is_running(&rt), "{:?}", page(&rt));
    pass(&world, &mut rt, 11_000);
    assert_eq!(world.platform.count(stop), 1, "{:?}", world.platform.state().asked);
    press(&mut rt, CANCEL);
    settled(&mut rt);
    assert!(tells(&rt, Message::CloudTaskCancelling) && !tells(&rt, Message::CloudTaskSuspended), "{:?}", page(&rt));
    assert_eq!(world.platform.count(stop), 2);
}

/// The task goes on without the application, and what it made is fetched when it runs again.
#[test]
fn what_a_task_made_while_the_application_was_closed_is_fetched_at_the_next_start() {
    let world = World::new("cloud-task-restart");
    let (host, mut rt) = opened_on(&world);
    fill(&mut rt, CODE, "fn main() {}");
    start(&mut rt, START_DOCS, Some(&world.folder.path));
    assert_eq!(dispatched(&world)[0]["kind"], json!("docs"), "{:?}", drawn(&rt));
    host.shutdown(PATIENCE);
    drop((rt, host));
    done(&world, "job_acct_a_1", vec![("art_readme", "readme.md", REPORT)]);
    // The files are not to be had at first.
    let files = "GET /v1/cloud/jobs/job_acct_a_1/artifacts";
    world.platform.state().next.insert(files.into(), vec![Fate::Lost].into());

    let host = world.start();
    let mut rt = opened(host.open_window(Surface::Account).headless(WINDOW, Env::new(false, 2.0)));
    settled(&mut rt);
    let made = world.folder.path.join(".codepuppy/runs/job_acct_a_1/artifacts/readme.md");
    assert!(!made.exists());
    pass(&world, &mut rt, 1_100);
    assert_eq!(std::fs::read(&made).ok().as_deref(), Some(REPORT), "{:?}", world.platform.state().asked);
    assert_eq!((world.platform.count(files), dispatched(&world).len()), (2, 1));
}

/// The folder is chosen while somebody else signed in: their account starts nothing the other one wrote.
#[test]
fn a_task_belongs_to_the_account_that_wrote_it() {
    let world = World::new("cloud-task-account");
    let (_host, mut rt) = opened_on(&world);
    fill(&mut rt, QUESTION, "What is new?");
    start(&mut rt, START, Some(&world.folder.path));
    assert!(is_running(&rt), "{:?}", drawn(&rt));
    go(&mut rt, Surface::Account);
    sign_in(&world, &mut rt, OTHER_ACCOUNT, "acct_b");
    go(&mut rt, Surface::Customization);
    settled(&mut rt);
    assert!(!is_running(&rt) && !tells(&rt, Message::CloudTaskQueued), "{:?}", drawn(&rt));
    assert_eq!(world.platform.askers(ADMISSION).last().map(String::as_str), Some("acct_b"));
    pass(&world, &mut rt, 11_000);
    let of_a = "GET /v1/cloud/jobs/job_acct_a_1";
    assert!(!world.platform.askers(of_a).contains(&String::from("acct_b")), "{:?}", world.platform.askers(of_a));

    // Another account pays for nothing this one began, whoever closes the dialog.
    press(&mut rt, START);
    refresh(&mut rt);
    assert!(rt.file_dialog().is_some(), "{:?}", page(&rt));
    sign_in(&world, &mut rt, OTHER_ACCOUNT, "acct_a");
    rt.resolve_file_dialog(Some(world.folder.path.clone())).unwrap();
    settled(&mut rt);
    assert_eq!((dispatched(&world).len(), value(&rt, QUESTION).as_str()), (1, "What is new?"), "{:?}", drawn(&rt));
    assert!(tells(&rt, Message::AccountChanged), "{:?}", drawn(&rt));
}

/// Even when the same account signs out and signs back in while the folder dialog is open, the
/// earlier epoch's pending Choosing step is frozen and never dispatched under the new epoch.
#[test]
fn i46_task_dialog_cannot_dispatch_after_account_epoch_change_even_for_same_account() {
    let world = World::new("cloud-task-epoch");
    let (host, mut rt) = opened_on(&world);
    fill(&mut rt, QUESTION, "Epoch bound question");
    press(&mut rt, START);
    refresh(&mut rt);
    assert!(rt.file_dialog().is_some(), "{:?}", page(&rt));

    // In another window, sign out (epoch 2) and sign back in as the same account acct_a (epoch 3)
    // while rt's folder dialog stays open.
    let mut other = at_the_account(&host);
    sign_out_by_menu(&mut other);
    settled(&mut other);
    sign_in(&world, &mut other, "account/sign-in", "acct_a");
    settled(&mut rt);

    rt.resolve_file_dialog(Some(world.folder.path.clone())).unwrap();
    settled(&mut rt);
    assert_eq!(
        (dispatched(&world).len(), world.platform.count(DISPATCH)),
        (0, 0),
        "stale epoch Choosing task must never dispatch"
    );
    assert_eq!(value(&rt, QUESTION).as_str(), "Epoch bound question", "typed input is preserved");
    assert!(tells(&rt, Message::AccountChanged), "{:?}", drawn(&rt));
}

/// A window on the page of the account, where somebody signs in.
fn at_the_account(host: &DesktopHost) -> Runtime<WindowShell> {
    let mut rt = opened(host.open_window(Surface::Account).headless(WINDOW, Env::new(false, 2.0)));
    settled(&mut rt);
    rt
}

/// A task and what it made are its account's, however often the application was started since. Whoever signs in next
/// sees nothing of it and asks for nothing of it. Its own account gets both back, also the one that ended meanwhile.
#[test]
fn the_tasks_and_files_of_an_account_wait_until_it_is_back() {
    for restarts in [true, false] {
        wait_until_it_is_back(restarts);
    }
}

fn wait_until_it_is_back(restarts: bool) {
    let world = World::new(&format!("cloud-task-back-{restarts}"));
    let (mut host, mut rt) = opened_on(&world);
    let folder = world.folder.path.clone();
    fill(&mut rt, CODE, "fn main() {}");
    start(&mut rt, START_DOCS, Some(&folder));
    fill(&mut rt, QUESTION, "What is new?");
    start(&mut rt, START, Some(&folder));
    // The first is done, and the account leaves before the cloud handed over what it made.
    let listed = "GET /v1/cloud/jobs/job_acct_a_1/artifacts";
    world.platform.state().next.insert(listed.into(), vec![Fate::Lost].into());
    done(&world, "job_acct_a_1", vec![("art_readme", "readme.md", REPORT)]);
    pass(&world, &mut rt, 6_100);
    assert_eq!(world.platform.count(listed), 1);
    go(&mut rt, Surface::Account);
    sign_out_by_menu(&mut rt);
    settled(&mut rt);
    if restarts {
        host.shutdown(PATIENCE);
        drop((rt, host));
        host = world.start();
        rt = at_the_account(&host);
    }

    sign_in(&world, &mut rt, "account/sign-in", "acct_b");
    done(&world, "job_acct_a_2", vec![("art_report", "report.md", REPORT)]);
    go(&mut rt, Surface::Customization);
    for _ in 0..3 {
        pass(&world, &mut rt, 130_000);
    }
    let made = |file: &str| std::fs::read(folder.join(".codepuppy/runs").join(file)).ok();
    let both = || [made("job_acct_a_1/artifacts/readme.md"), made("job_acct_a_2/artifacts/report.md")];
    let asked = world.platform.state().asked.clone();
    let is_theirs = |(line, by): &&(String, _)| line.contains("job_acct_a") && *by == Some(String::from("acct_b"));
    assert_eq!(asked.iter().filter(is_theirs).collect::<Vec<_>>(), [] as [&(String, Option<String>); 0]);
    assert!(!is_running(&rt) && !reads(&rt, "Three things."), "{:?}", drawn(&rt));
    assert_eq!(both(), [None, None]);

    go(&mut rt, Surface::Account);
    sign_in(&world, &mut rt, OTHER_ACCOUNT, "acct_a");
    for _ in 0..3 {
        pass(&world, &mut rt, 11_000);
    }
    assert_eq!(both(), [Some(REPORT.to_vec()), Some(REPORT.to_vec())], "restarts: {restarts}");
    assert_eq!(dispatched(&world).len(), 2);
    host.shutdown(PATIENCE);
}
