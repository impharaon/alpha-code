//! Tasks the user starts in the cloud from the page of an ability (`ipc.cloud`), and pictures the assistant has it make
//! in a chat: the Production composition behind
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

use codepuppy_contracts::entities::SessionId;
use codepuppy_contracts::system::SystemFailure;
use codepuppy_desktop::application::AskingEngine;
use codepuppy_desktop::{DesktopHost, Surface, WindowShell};
use codepuppy_engine::sidecar_wire::{
    CloudCallCertainty, CloudCallContext, CloudCallReply, CloudCallRequest, CloudCallTool, CloudToolFailure,
    JsonDocument,
};
use codepuppy_engine::{HostReply, SidecarInbound};
use codepuppy_platform::system::editors::InstalledEditor;
use codepuppy_platform::system::files::{CopyPlace, Handed, SystemFilesPort};
use codepuppy_preview::{PreviewBody, PreviewStatus};
use codepuppy_session::tool_display::{OwnTools, TrustedBindingSet};
use codepuppy_ui::components::open_key;
use codepuppy_ui::host::{Env, Runtime};
use codepuppy_ui::{I18nCatalog, Message};
use serde_json::{Value, json};

use entrypoints::*;
use support::*;

/// High enough that the page of a package with its forms fits.
const WINDOW: (f32, f32) = (1280.0, 2600.0);
/// What stands before the name of a cloud task in the key of its card.
const ABILITY: &str = "customization/offer/package:cloud-tasks/";
/// The forms of `package:cloud-tasks`, in the order of the page: the review, which has no fields, then a question, then
/// code and the type of a document.
const REVIEW: &str = "cloud-task/start#0";
const PICK: &str = "cloud-task/files#0";
const AGREE: &str = "cloud-task/files-agree#0";
const QUESTION: &str = "cloud-task/field-00";
const CODE: &str = "cloud-task/field-01";
const START: &str = "cloud-task/start#1";
const START_DOCS: &str = "cloud-task/start#2";
const CANCEL: &str = "cloud-task/cancel#1";
const AGAIN: &str = "cloud-task/1:failure-way";
const DISMISS: &str = "cloud-task/dismiss#1";
const ACTIVITY: &str = "app/activity";
const DISPATCH: &str = "POST /v1/cloud/jobs";
const PERMIT: &str = "POST /auth/upload-consent";
const ADMISSION: &str = "GET /v1/cloud/account-status";
const REPORT: &[u8] = "# 结论\n三件事".as_bytes();

/// Notes which file is opened, and of which one a copy is made.
#[derive(Default)]
struct Opened(Mutex<Vec<PathBuf>>, Mutex<Vec<PathBuf>>);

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

    fn save_copy(&self, handed: Handed<'_>, _: &CopyPlace) -> Result<(), SystemFailure> {
        let Handed::OfWorkspace { workspace, file } = handed else { return Err(SystemFailure::Unsupported) };
        self.1.lock().unwrap().push(workspace.join(file));
        Ok(())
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
    press(&mut rt, "cloud-task/file#1000");
    press(&mut rt, "cloud-task/file#1001");
    settled(&mut rt);
    let opened = applications.0.lock().unwrap().clone();
    assert_eq!(opened, ["artifacts/answer.md", "artifacts/report.md"].map(|file| run.join(file)));

    // The same question again is another task: the first one is over.
    start(&mut rt, START, Some(&folder));
    assert_eq!(dispatched(&world).len(), 2);
    assert_eq!(value(&rt, CODE), "fn main() {}");
    world.nothing_left_this_computer();
}

/// The changes of a project go out as git has them, what is not committed first and else the last commit, and the page
/// says which. What there is no change to send of is said, and nothing is sent. A review nobody heard of is the same
/// one when the same changes are chosen again.
#[test]
fn a_review_sends_the_changes_of_the_chosen_project_and_says_which() {
    let world = World::new("cloud-review");
    let (_host, mut rt) = opened_on(&world);
    let home = std::fs::canonicalize(&world.folder.path).unwrap();
    let project = home.join("project");
    std::fs::create_dir(&project).unwrap();
    let choose = |rt: &mut Runtime<WindowShell>, folder: Option<&Path>| {
        press(rt, REVIEW);
        refresh(rt);
        let (_, options) = rt.file_dialog().unwrap_or_else(|| panic!("no project is asked for: {:?}", page(rt)));
        assert_eq!(options.title, said(rt, Message::CloudReviewProject));
        rt.resolve_file_dialog(folder.map(Path::to_owned)).unwrap();
        settled(rt);
    };
    let git = |args: &[&str]| {
        let run = std::process::Command::new("/usr/bin/git")
            .args(["-c", "user.name=Test", "-c", "user.email=test@example.invalid", "-c", "commit.gpgSign=false"])
            .args(args)
            .current_dir(&project)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .output()
            .unwrap();
        assert!(run.status.success(), "{args:?}: {run:?}");
    };
    assert!(tells(&rt, Message::CloudReviewStart), "{:?}", page(&rt));
    choose(&mut rt, None);
    choose(&mut rt, Some(&project));
    assert!(tells(&rt, Message::CloudReviewUnread), "a folder without git: {:?}", page(&rt));
    git(&["init", "-q"]);
    std::fs::write(project.join("main.rs"), "fn one() {}\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-qm", "first"]);
    choose(&mut rt, Some(&project));
    assert!(tells(&rt, Message::CloudReviewNothing), "{:?}", page(&rt));
    assert_eq!(world.platform.count(DISPATCH), 0);

    let scope = |rt: &Runtime<WindowShell>, of: Message| {
        let catalog = I18nCatalog::new(host_of(rt).window(id_of(rt)).unwrap().locale);
        reads(rt, &catalog.filled(Message::CloudReviewScope, catalog.text(of)))
    };
    std::fs::write(project.join("main.rs"), "fn two() {}\n").unwrap();
    std::fs::write(project.join("notes.txt"), "mine alone\n").unwrap();
    world.platform.state().next.insert(DISPATCH.into(), vec![Fate::AnswerLost, Fate::Lost, Fate::Lost].into());
    choose(&mut rt, Some(&project));
    assert!(tells(&rt, Message::CloudTaskUnknownSend), "{:?}", page(&rt));
    choose(&mut rt, Some(&project));
    let sent = dispatched(&world);
    assert_eq!((sent.len(), world.platform.count(DISPATCH)), (1, 4), "the same changes are one review");
    let diff = sent[0]["input"]["diff"].as_str().unwrap();
    assert!(diff.contains("-fn one() {}\n+fn two() {}\n") && !diff.contains("mine alone"), "{diff}");
    assert_eq!(sent[0]["kind"], json!("code-review"));
    assert!(scope(&rt, Message::CloudReviewUncommitted), "{:?}", page(&rt));
    done(&world, "job_acct_a_1", vec![("art_report", "review.md", REPORT)]);
    pass(&world, &mut rt, 3_100);
    assert!(tells(&rt, Message::CloudTaskDone), "{:?}", page(&rt));
    let kept = project.join(".codepuppy/runs/job_acct_a_1/artifacts/review.md");
    assert_eq!(std::fs::read(kept).unwrap(), REPORT);

    git(&["commit", "-qam", "second"]);
    choose(&mut rt, Some(&project));
    let sent = dispatched(&world);
    assert_eq!((sent.len(), sent[1]["input"]["diff"].as_str().unwrap().contains("+fn two() {}")), (2, true));
    assert!(scope(&rt, Message::CloudReviewLastCommit), "{:?}", page(&rt));
}

/// Files of a project go to a review as they are, and what it says comes to that project. What may have to be protected in
/// them the user reads before, and it leaves once they agreed, with a permit for exactly that list each time. Nothing
/// leaves of files from elsewhere, without an answer, and without a permit.
#[test]
fn a_review_sends_the_files_the_user_chose_and_asks_about_what_may_have_to_be_protected() {
    let world = World::new("cloud-files");
    let (_host, mut rt) = opened_on(&world);
    let home = std::fs::canonicalize(&world.folder.path).unwrap();
    let project = home.join("project");
    std::fs::create_dir_all(project.join("src")).unwrap();
    std::fs::write(project.join("src/main.rs"), "fn main() {}\n").unwrap();
    std::fs::write(project.join("src/.env"), "MAIL=me@example.com\n").unwrap();
    std::fs::write(home.join("elsewhere.txt"), "mine alone\n").unwrap();
    let asked_for = |rt: &Runtime<WindowShell>, title: Message| {
        let (_, options) = rt.file_dialog().unwrap_or_else(|| panic!("no dialog: {:?}", page(rt)));
        assert_eq!(options.title, said(rt, title));
        options.directory.clone()
    };
    let choose = |rt: &mut Runtime<WindowShell>, files: Option<&[&str]>| {
        press(rt, PICK);
        refresh(rt);
        asked_for(rt, Message::CloudReviewProject);
        rt.resolve_file_dialog(Some(project.clone())).unwrap();
        refresh(rt);
        assert_eq!(asked_for(rt, Message::CloudFilesChoose), Some(project.clone()));
        let files = files.map(|files| files.iter().map(|file| project.join(file)).collect());
        rt.resolve_file_dialog_files(files).unwrap();
        settled(rt);
    };
    let asked = || [DISPATCH, PERMIT].map(|line| world.platform.count(line));
    choose(&mut rt, None);
    choose(&mut rt, Some(&["src/main.rs", "../elsewhere.txt"]));
    assert!(tells(&rt, Message::CloudFilesUnread), "{:?}", page(&rt));
    assert_eq!(asked(), [0, 0]);

    let main = json!({ "path": "src/main.rs", "content": "fn main() {}\n" });
    choose(&mut rt, Some(&["src/main.rs"]));
    let sent = dispatched(&world);
    assert_eq!(
        (asked(), &sent[0]["kind"], &sent[0]["upload"]["files"]),
        ([1, 0], &json!("code-review"), &json!([main]))
    );
    assert!(tells(&rt, Message::CloudFilesUnasked), "{:?}", page(&rt));
    done(&world, "job_acct_a_1", vec![("art_report", "review.md", REPORT)]);
    pass(&world, &mut rt, 3_100);
    let kept = project.join(".codepuppy/runs/job_acct_a_1/artifacts/review.md");
    assert_eq!(std::fs::read(kept).unwrap(), REPORT, "{:?}", page(&rt));

    let both = ["src/main.rs", "src/.env"];
    choose(&mut rt, Some(&both));
    assert!(tells(&rt, Message::CloudFilesFound) && element(&rt, AGREE).is_some(), "{:?}", page(&rt));
    press(&mut rt, "cloud-task/files-decline#0");
    settled(&mut rt);
    assert!(element(&rt, AGREE).is_none(), "{:?}", page(&rt));
    assert_eq!(asked(), [1, 0]);

    choose(&mut rt, Some(&both));
    world.platform.state().next.insert(PERMIT.into(), vec![Fate::Refused(503, "busy")].into());
    press(&mut rt, AGREE);
    settled(&mut rt);
    assert!(tells(&rt, Message::CloudFilesNoPermit) && element(&rt, AGREE).is_none(), "{:?}", page(&rt));
    assert_eq!(asked(), [1, 1]);

    choose(&mut rt, Some(&both));
    world.platform.state().next.insert(DISPATCH.into(), vec![Fate::AnswerLost].into());
    press(&mut rt, AGREE);
    settled(&mut rt);
    let sent = dispatched(&world);
    assert_eq!((sent.len(), asked()), (2, [3, 3]), "one task, asked for twice: {:?}", page(&rt));
    let settings = json!({ "path": "src/.env", "content": "MAIL=me@example.com\n" });
    assert_eq!(sent[1]["upload"]["files"], json!([settings, main]));
    assert!(tells(&rt, Message::CloudTaskQueued), "{:?}", page(&rt));
}

/// Nobody hears whether the cloud took the task. It is asked for under its key until somebody does, and pressed
/// once more it is the same task: without asking for a folder it already has, while one without a folder still asks.
#[test]
fn a_task_whose_answer_was_lost_is_started_once() {
    let world = World::new("cloud-task-lost");
    let (host, mut rt) = opened_on(&world);
    fill(&mut rt, QUESTION, "What is new?");
    world.platform.state().next.insert(DISPATCH.into(), vec![Fate::AnswerLost, Fate::Lost, Fate::Lost].into());
    let folder = std::fs::canonicalize(&world.folder.path).unwrap();
    start(&mut rt, START, Some(&folder));
    assert!(tells(&rt, Message::CloudTaskUnknownSend) && !is_running(&rt), "{:?}", drawn(&rt));
    assert_eq!((dispatched(&world).len(), world.platform.count(DISPATCH)), (1, 3));
    press(&mut rt, START);
    refresh(&mut rt);
    assert!(rt.file_dialog().is_none(), "no folder dialog when the first send already has a folder");
    settled(&mut rt);
    assert!(is_running(&rt), "{:?}", drawn(&rt));
    assert_eq!((dispatched(&world).len(), world.platform.count(DISPATCH)), (1, 4));

    // When an unconfirmed task has no folder yet (such as one started from a chat), the folder dialog stays.
    fill(&mut rt, CODE, "fn main() {}");
    world.platform.state().next.insert(DISPATCH.into(), vec![Fate::AnswerLost, Fate::Lost, Fate::Lost].into());
    start(&mut rt, START_DOCS, Some(&folder));
    assert_eq!((dispatched(&world).len(), world.platform.count(DISPATCH)), (2, 7));
    host.shutdown(PATIENCE);
    drop((rt, host));

    let ledger_path = world.root.path.join("state/cloud/pending-runs.json");
    let mut ledger: Value = serde_json::from_slice(&std::fs::read(&ledger_path).unwrap()).unwrap();
    for run in ledger["runs"].as_array_mut().unwrap() {
        if run["order"]["kind"] == json!("docs") {
            run.as_object_mut().unwrap().remove("order");
        }
    }
    std::fs::write(&ledger_path, serde_json::to_vec(&ledger).unwrap()).unwrap();

    let host = world.start();
    let mut rt = opened(host.open_window(Surface::Account).headless(WINDOW, Env::new(false, 2.0)));
    settled(&mut rt);
    go(&mut rt, Surface::Customization);
    until(&mut rt, "installed package card", |rt| element(rt, "app/package/all/package:cloud-tasks").is_some());
    press(&mut rt, "app/package/all/package:cloud-tasks");
    settled(&mut rt);

    start(&mut rt, START_DOCS, Some(&folder));
    assert_eq!((dispatched(&world).len(), world.platform.count(DISPATCH)), (2, 8));
    host.shutdown(PATIENCE);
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

/// What goes on in the cloud is in the title bar, whatever page is open: how many tasks, which and for which project, with
/// the way back to the chat that began one, and the way to stop it. What is over stays there for ten minutes.
#[test]
fn the_title_bar_says_what_goes_on_in_the_cloud_and_leads_back_to_its_chat() {
    let world = World::new("cloud-activity");
    let (host, mut rt) = opened_on(&world);
    let count =
        |rt: &Runtime<WindowShell>, count: &str| reads(rt, &said(rt, Message::ActivityGoesOn).replace("{}", count));
    let row = |rt: &Runtime<WindowShell>, part: &str| {
        let keys = rt.elements().into_iter().filter_map(|element| element.key.map(|key| key.to_string()));
        keys.filter(|key| key.starts_with("app/activity-list/") && key.ends_with(part)).collect::<Vec<_>>()
    };
    assert!(element(&rt, ACTIVITY).is_none(), "nothing goes on");
    fill(&mut rt, QUESTION, "What is new?");
    start(&mut rt, START, Some(&world.folder.path));
    assert!(count(&rt, "1"), "{:?}", drawn(&rt));

    let review = CloudCallTool::CloudDispatch;
    let answered = asks_the_cloud(&world, &host, "ses_cloud", "call_1", review, &json!({ "kind": "code-review" }));
    assert!(matches!(answered, CloudCallReply::Succeeded { .. }), "{answered:?}");
    go(&mut rt, Surface::Automations);
    settled(&mut rt);
    assert!(count(&rt, "2"), "{:?}", drawn(&rt));

    press(&mut rt, ACTIVITY);
    assert!(tells(&rt, Message::CloudKindResearch) && tells(&rt, Message::CloudKindReview), "{:?}", drawn(&rt));
    let [back] = <[String; 1]>::try_from(row(&rt, "-open")).expect("only the chat has a way back");
    press(&mut rt, &back);
    settled(&mut rt);
    assert_eq!(host.window(rt.state.window()).unwrap().surface, Surface::Conversation);
    assert_eq!(host.chat(rt.state.window()).unwrap().session, Some(SessionId::new("ses_cloud").unwrap()));

    press(&mut rt, ACTIVITY);
    let stops = row(&rt, "-stop");
    assert_eq!(stops.len(), 2, "{:?}", drawn(&rt));
    press(&mut rt, &stops[0]);
    settled(&mut rt);
    assert_eq!(world.platform.count("POST /v1/cloud/jobs/job_acct_a_1/cancel"), 1);
    for job in ["job_acct_a_1", "job_acct_a_2"] {
        world.platform.state().jobs.insert(String::from(job), json!("cancelled"));
    }
    // Two of them are asked about half as often as one.
    pass(&world, &mut rt, 6_100);
    assert!(tells(&rt, Message::ActivityEnded) && !count(&rt, "1"), "{:?}", drawn(&rt));
    pass(&world, &mut rt, 10 * 60_000);
    assert!(element(&rt, ACTIVITY).is_none(), "{:?}", drawn(&rt));
}

/// The call `id` of the cloud's `tool` that an engine makes for the chat `session` in the folder of `world`.
fn asks_the_cloud(
    world: &World,
    host: &DesktopHost,
    session: &str,
    id: &str,
    tool: CloudCallTool,
    input: &Value,
) -> CloudCallReply {
    let call = CloudCallContext {
        directory: world.directory().as_str().to_owned(),
        session_id: session.to_owned(),
        agent: String::from("build"),
        call_id: id.to_owned(),
        message_id: format!("msg_{id}"),
    };
    let input = JsonDocument::from_json_text(&input.to_string()).unwrap();
    // No engine that has ended: nobody waits for the calls of such a one.
    let (generation, account_epoch) = (world.engine.next_generation(), host.account_snapshot().unwrap().epoch);
    let engine = AskingEngine { generation, account_epoch, fence: None };
    match host.sidecar_answers().answer(&engine, &SidecarInbound::CloudCall(CloudCallRequest { call, tool, input })) {
        Some(HostReply::CloudCall(reply)) => reply,
        other => panic!("{other:?}"),
    }
}

/// The model of the chat `session` calls the cloud for a picture, as the extension of the engine does, and the chat
/// hears of the call. Returns what came of it, for [`has_drawn`].
fn draws(world: &World, host: &DesktopHost, session: &str, id: &str, input: &Value) -> CloudCallReply {
    {
        let mut engine = world.engine.state();
        let mut tell = |kind: &str, mut data: Value| {
            (data["sessionID"], data["assistantMessageID"]) = (json!(session), json!(format!("msg_{id}")));
            (data["id"], data["name"]) = (json!(id), json!("cloud_image_generate"));
            engine.publish(kind, &data, session);
        };
        tell("session.step.started", json!({}));
        tell("session.tool.input.started", json!({}));
        tell("session.tool.called", json!({ "input": input }));
        tell("session.tool.progress", json!({ "metadata": { "codepuppyDisplay": of_the_cloud() } }));
    }
    asks_the_cloud(world, host, session, id, CloudCallTool::CloudImageGenerate, input)
}

/// Whose the engine says the tool for pictures is.
fn of_the_cloud() -> Value {
    let name = "cloud_image_generate";
    json!({
        "identity": { "source": "plugin", "origin": "codepuppy-cloud", "name": name }, "technicalId": name,
        "authority": {
            "kind": "codepuppy-cloud", "bindingId": "native:codepuppy-cloud",
            "evidenceDigest": format!("sha256:{}", "ab".repeat(32)),
        },
        "location": { "kind": "local" },
    })
}

/// The call `id` of [`draws`] for `input` ends with `reply`, and the turn with it. The engine keeps it in its history.
fn has_drawn(world: &World, session: &str, (id, input): (&str, &Value), reply: &CloudCallReply) {
    let metadata = json!({ "codepuppyDisplay": of_the_cloud() });
    let mut end = json!({ "metadata": metadata });
    let (kind, status) = match reply {
        CloudCallReply::Succeeded { output, .. } => {
            end["content"] = json!([{ "type": "text", "text": output.to_json_text() }]);
            ("session.tool.success", "completed")
        }
        CloudCallReply::Failed { failure, .. } => {
            end["metadata"]["codepuppyCloudFailure"] = serde_json::to_value(failure).unwrap();
            end["error"] = json!({ "type": "unknown", "message": "the cloud call failed" });
            ("session.tool.failed", "error")
        }
    };
    let (mut state, mut data) = (end.clone(), end);
    (state["status"], state["input"]) = (json!(status), input.clone());
    let call = json!({
        "type": "tool", "id": id, "name": "cloud_image_generate", "state": state, "time": { "created": NOW, "ran": NOW },
    });
    let message =
        json!({ "id": format!("msg_{id}"), "type": "assistant", "time": { "created": NOW }, "content": [call] });
    (data["sessionID"], data["assistantMessageID"], data["id"]) = (json!(session), message["id"].clone(), json!(id));
    let mut engine = world.engine.state();
    engine.chats.get_mut(session).unwrap().messages.push(message);
    engine.publish(kind, &data, session);
    drop(engine);
    world.engine.end_turn(session);
}

/// Four pixels by two, of one colour.
const PNG: &[u8] = b"\x89PNG\x0d\x0a\x1a\x0a\x00\x00\x00\x0dIHDR\x00\x00\x00\x04\x00\x00\x00\x02\x08\x02\x00\x00\x00\
    \xf0\xca\xea4\x00\x00\x00\x10IDATx\xdac8Q\xa1\x01G\x0c\xc8\x1c\x00\x97Z\x0bA\x11UQ\xf5\x00\x00\x00\x00IEND\xaeB`\x82";

/// The same in another colour.
const OTHER_PNG: &[u8] = b"\x89PNG\x0d\x0a\x1a\x0a\x00\x00\x00\x0dIHDR\x00\x00\x00\x04\x00\x00\x00\x02\x08\x02\x00\x00\x00\xf0\xca\xea4\x00\x00\x00\x10\
    IDATx\xdac\xe0:\x11\x05G\x0c\xc8\x1c\x00wz\x09a\x0a|\xc3\x93\x00\x00\x00\x00IEND\xaeB`\x82";

/// The application over `world`, which knows the tool for pictures for its own.
fn draws_with(world: &World) -> DesktopHost {
    let host = world.start();
    let of_the_cloud = [String::from("cloud_image_generate")].into();
    host.set_trusted_tool_bindings(TrustedBindingSet::of(OwnTools { of_the_cloud, ..OwnTools::default() }));
    host
}

/// A picture that was to be saved under a name of the user and got here only later stands in its chat, also in the next
/// run of the application. Another file that lies there since is not taken for it.
#[test]
fn a_picture_that_came_later_stands_where_it_was_asked_to_be_after_a_restart() {
    let world = World::new("cloud-picture-named");
    let mut host = draws_with(&world);
    let mut rt = opened(host.open_window(Surface::Conversation).headless(WINDOW, Env::new(false, 2.0)));
    ready_to_chat(&world, &mut rt, "acct_a");
    const ARTIFACT: &str = "art_tool_image_generate_0000000000000000000000000000000c";
    world.platform.state().schedules.files.insert("image_generate".into(), vec![(ARTIFACT, "image.png", PNG)]);
    let content = format!("GET /v1/cloud/artifacts/{ARTIFACT}/content");
    world.platform.state().next.insert(content.clone(), std::iter::repeat_with(|| Fate::Lost).take(40).collect());
    let card = |part: &str| format!("conversation/item-tool:call_1:picture{part}");
    let place = world.folder.path.join("art/bird.png");

    let session = send(&world, &mut rt, "draw a bird");
    let bird = json!({ "prompt": "a bird", "output_path": "art/bird.png" });
    let reply = draws(&world, &host, &session, "call_1", &bird);
    has_drawn(&world, &session, ("call_1", &bird), &reply);
    until(&mut rt, "that it can be fetched again", |rt| {
        world.clock.advance_millis(1_000);
        element(rt, &card(":again")).is_some()
    });
    settled(&mut rt);
    world.platform.state().next.remove(&content);
    press(&mut rt, &card(":again"));
    until(&mut rt, "the picture", |rt| element(rt, &card(":picture")).is_some());
    assert_eq!(std::fs::read(&place).unwrap(), PNG);

    let chat = SessionId::new(&*session).unwrap();
    for is_another in [false, true] {
        host.shutdown(PATIENCE);
        drop((rt, host));
        if is_another {
            std::fs::write(&place, OTHER_PNG).unwrap();
        }
        host = draws_with(&world);
        rt = opened(host.open_window(Surface::Conversation).headless(WINDOW, Env::new(false, 2.0)));
        settled(&mut rt);
        host.open_chat_session(id_of(&rt), Some(chat.clone())).unwrap();
        // Its step is there in either case, and its file is read once that is.
        let step = said(&rt, Message::ConversationStepsFailed).replace("{}", "1");
        until(&mut rt, "the chat", |rt| reads(rt, &step));
        settled(&mut rt);
        assert_eq!(element(&rt, &card(":picture")).is_some(), !is_another, "{:?}", drawn(&rt));
        assert!(element(&rt, &card(":again")).is_none());
    }
    assert_eq!(world.platform.count("POST /v1/tools/image_generate"), 1);
}

/// A picture the cloud makes for the assistant stands in the chat: it is looked at, copied and opened there. One that
/// was paid for and did not get here is fetched again from there, for nothing, and stands there then.
#[test]
fn a_picture_of_the_cloud_stands_in_its_chat_and_is_fetched_again_without_paying_again() {
    const GENERATE: &str = "POST /v1/tools/image_generate";
    let system = Arc::new(Opened::default());
    let mut world = World::new("cloud-picture");
    world.user_files.system = Some(system.clone());
    let host = draws_with(&world);
    let mut rt = opened(host.open_window(Surface::Conversation).headless(WINDOW, Env::new(false, 2.0)));
    ready_to_chat(&world, &mut rt, "acct_a");
    let artifact = |last: char| format!("art_tool_image_generate_0000000000000000000000000000000{last}");
    let put = |last: char| {
        let id: &'static str = Box::leak(artifact(last).into_boxed_str());
        world.platform.state().schedules.files.insert("image_generate".into(), vec![(id, "image.png", PNG)]);
    };
    let place = |last: char| format!(".codepuppy/runs/{}/artifacts/image.png", artifact(last));
    let real = |last: char| Path::new(world.directory().as_str()).join(place(last));
    let card = |id: &str, part: &str| format!("conversation/item-tool:{id}:picture{part}");

    put('a');
    let session = send(&world, &mut rt, "draw a cat");
    let cat = json!({ "prompt": "a cat in the rain" });
    let reply = draws(&world, &host, &session, "call_1", &cat);
    assert!(matches!(reply, CloudCallReply::Succeeded { .. }), "{reply:?}");
    until(&mut rt, "that it is made", |rt| tells(rt, Message::PictureMaking));
    assert!(reads(&rt, "a cat in the rain") && element(&rt, &card("call_1", ":view")).is_none(), "{:?}", drawn(&rt));
    has_drawn(&world, &session, ("call_1", &cat), &reply);
    until(&mut rt, "the picture", |rt| element(rt, &card("call_1", ":picture")).is_some());
    assert!(reads(&rt, "1024 × 512") && !tells(&rt, Message::PictureMaking), "{:?}", drawn(&rt));
    press(&mut rt, &card("call_1", ":open"));
    settled(&mut rt);
    assert_eq!(*system.0.lock().unwrap(), [real('a')]);
    press(&mut rt, &card("call_1", ":save"));
    until(&mut rt, "the dialog", |rt| rt.file_dialog().is_some());
    rt.resolve_file_dialog(Some(world.folder.path.join("cat.png"))).unwrap();
    until(&mut rt, "the copy", |_| !system.1.lock().unwrap().is_empty());
    assert_eq!(*system.1.lock().unwrap(), [real('a')]);
    press(&mut rt, &card("call_1", ":picture"));
    until(&mut rt, "the picture in the preview", |rt| {
        let pane = host_of(rt).preview_pane(id_of(rt)).unwrap();
        matches!(pane.status, PreviewStatus::Ready(ready) if matches!(ready.body, PreviewBody::Image { .. }))
    });

    // It is made and paid for, and does not get here for a while.
    put('b');
    let content = format!("GET /v1/cloud/artifacts/{}/content", artifact('b'));
    world.platform.state().next.insert(content.clone(), std::iter::repeat_with(|| Fate::Lost).take(40).collect());
    let session = send(&world, &mut rt, "draw a dog");
    let dog = json!({ "prompt": "a dog in the snow" });
    let reply = draws(&world, &host, &session, "call_2", &dog);
    let is_kept = |failure: &CloudToolFailure| failure.certainty == Some(CloudCallCertainty::ChargedUnsaved);
    assert!(matches!(&reply, CloudCallReply::Failed { failure, .. } if is_kept(failure)), "{reply:?}");
    has_drawn(&world, &session, ("call_2", &dog), &reply);
    until(&mut rt, "that it can be fetched again", |rt| {
        world.clock.advance_millis(1_000);
        element(rt, &card("call_2", ":again")).is_some()
    });
    assert!(tells(&rt, Message::PictureKeptNetwork) && tells(&rt, Message::PictureKeptNetworkHelp), "{:?}", drawn(&rt));
    assert!(element(&rt, &card("call_2", ":picture")).is_none() && !real('b').exists());
    settled(&mut rt);
    world.platform.state().next.remove(&content);
    press(&mut rt, &card("call_2", ":again"));
    until(&mut rt, "the picture", |rt| element(rt, &card("call_2", ":picture")).is_some());
    assert_eq!(std::fs::read(real('b')).unwrap(), PNG);
    assert!(element(&rt, &card("call_2", ":again")).is_none() && !tells(&rt, Message::PictureKeptNetwork));
    assert!(element(&rt, &card("call_1", ":picture")).is_some(), "the first one is still there");
    assert_eq!(world.platform.count(GENERATE), 2, "each was paid for once");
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

/// Somebody else signed in beside it since the form was drawn, who may use the task as well: they pay for nothing that
/// was pressed on it. The form is theirs from then on, with what was written.
#[test]
fn a_press_on_the_form_of_one_account_starts_nothing_that_the_next_one_pays_for() {
    let world = World::new("cloud-task-drawn");
    let (host, mut rt) = opened_on(&world);
    fill(&mut rt, QUESTION, "What is new?");
    refresh(&mut rt);
    let mut other = at_the_account(&host);
    sign_in(&world, &mut other, OTHER_ACCOUNT, "acct_b");
    settled(&mut other);

    let folder = Some(world.folder.path.clone());
    press(&mut rt, START);
    refresh(&mut rt);
    if rt.file_dialog().is_some() {
        rt.resolve_file_dialog(folder.clone()).unwrap();
    }
    settled(&mut rt);
    assert_eq!(world.platform.askers(DISPATCH), Vec::<String>::new(), "{:?}", page(&rt));
    start(&mut rt, START, folder.as_deref());
    assert_eq!(world.platform.askers(DISPATCH), ["acct_b"]);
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

fn artifact_names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> =
        std::fs::read_dir(dir).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
    names.sort();
    names
}

/// Finding 1 (I-45/I-46): retrying a cloud run after a missing sibling file lost its answer must never
/// overwrite an already-delivered file (or answer.md) that the user modified meanwhile.
#[test]
fn i45_retrying_missing_cloud_files_never_overwrites_user_edited_file() {
    let world = World::new("cloud-files-user-edit");
    let (host, mut rt) = opened_on(&world);
    let folder = std::fs::canonicalize(&world.folder.path).unwrap();
    fill(&mut rt, QUESTION, "Two files please");
    start(&mut rt, START, Some(&folder));

    let first_bytes = b"# First\nfrom cloud";
    let second_bytes = b"# Second\nfrom cloud";
    done(
        &world,
        "job_acct_a_1",
        vec![("art_first", "first.md", first_bytes), ("art_second", "second.md", second_bytes)],
    );
    let second_line = "GET /v1/cloud/artifacts/art_second/content";
    world.platform.state().next.insert(second_line.into(), vec![Fate::Lost].into());

    // Attempt 1: answer.md and first.md land; second.md loses its answer.
    pass(&world, &mut rt, 3_100);
    let run = folder.join(".codepuppy/runs/job_acct_a_1");
    let artifacts = run.join("artifacts");
    assert_eq!(std::fs::read(artifacts.join("first.md")).unwrap(), first_bytes);
    assert!(artifacts.join("answer.md").exists());
    assert!(!artifacts.join("second.md").exists());

    // User edits both first.md and answer.md before automatic retry runs.
    let edited_first = b"# First\nuser edited content";
    let edited_answer = b"user edited answer";
    std::fs::write(artifacts.join("first.md"), edited_first).unwrap();
    std::fs::write(artifacts.join("answer.md"), edited_answer).unwrap();

    // Attempt 2: automatic retry fetches only the missing second.md.
    pass(&world, &mut rt, 1_100);
    assert_eq!(
        std::fs::read(artifacts.join("first.md")).unwrap(),
        edited_first,
        "retrying missing files must never overwrite user edits to first.md"
    );
    assert_eq!(
        std::fs::read(artifacts.join("answer.md")).unwrap(),
        edited_answer,
        "retrying missing files must never overwrite user edits to answer.md"
    );
    assert_eq!(std::fs::read(artifacts.join("second.md")).unwrap(), second_bytes);
    assert_eq!(artifact_names(&artifacts), ["answer.md", "first.md", "second.md"]);
    assert_eq!(
        world.platform.count("GET /v1/cloud/artifacts/art_first/content"),
        1,
        "already-delivered first.md must not be re-downloaded"
    );
    assert!(tells(&rt, Message::CloudTaskDone), "{:?}", page(&rt));
    host.shutdown(PATIENCE);
}

/// Finding 2 & 7 (I-45/I-46): a real process kill (SIGKILL) right after `report.md` landed on disk
/// and before `artifacts.json` was committed — with zero hand-editing of `pending-runs.json` or
/// `artifacts.json` — must keep the persisted `planned` entry and adopt `report.md` on restart
/// without re-downloading or saving a duplicate.
#[cfg(unix)]
#[test]
fn i45_kill_before_manifest_commit_never_saves_same_artifact_twice_after_restart() {
    use std::os::unix::fs::PermissionsExt;
    use std::process::{Child, Command, Stdio};

    const CHILD_URL: &str = "CP_TASK_KILL_PLATFORM_URL";
    const CHILD_ROOT: &str = "CP_TASK_KILL_ROOT";
    const CHILD_FOLDER: &str = "CP_TASK_KILL_FOLDER";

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
        let host = world.start();
        let mut rt = opened(host.open_window(Surface::Account).headless(WINDOW, Env::new(false, 2.0)));
        settled(&mut rt);
        sign_in(&world, &mut rt, "account/sign-in", "acct_a");
        go(&mut rt, Surface::Customization);
        until(&mut rt, "the catalog", |rt| !cards(rt, ABILITY).is_empty());
        let ability = cards(&rt, ABILITY).remove(0).0;
        press(&mut rt, &open_key(&ability));
        press(&mut rt, "customization/offer-start");
        settled(&mut rt);

        let target = std::fs::canonicalize(&world.folder.path).unwrap();
        fill(&mut rt, QUESTION, "Real SIGKILL recovery test");
        start(&mut rt, START, Some(&target));
        let deadline = std::time::Instant::now() + PATIENCE;
        while std::time::Instant::now() < deadline {
            world.clock.advance_millis(3_100);
            host_of(&rt).poll_background();
            std::thread::sleep(std::time::Duration::from_millis(20));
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

    let world = World::new("cloud-files-real-kill-restart");
    publish_catalog(&world.platform);
    let folder = std::fs::canonicalize(&world.folder.path).unwrap();
    let second_bytes = b"second artifact";
    let gate = Arc::new(StepGate::default());
    {
        let mut state = world.platform.state();
        state.signing_in = String::from("acct_a");
        state.artifact_reads = Some(Arc::clone(&gate));
    }

    let child = Command::new(std::env::current_exe().unwrap())
        .args([
            "i45_kill_before_manifest_commit_never_saves_same_artifact_twice_after_restart",
            "--exact",
            "--nocapture",
        ])
        .env(CHILD_URL, &world.platform.url)
        .env(CHILD_ROOT, &world.root.path)
        .env(CHILD_FOLDER, &folder)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut guard = KillOnDrop(child);

    // Wait for the child to dispatch job_acct_a_1, then mark it completed on the platform.
    let deadline = std::time::Instant::now() + PATIENCE;
    while dispatched(&world).is_empty() {
        assert!(std::time::Instant::now() < deadline, "child never dispatched job_acct_a_1");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    done(&world, "job_acct_a_1", vec![("art_report", "report.md", REPORT), ("art_second", "second.md", second_bytes)]);

    // Wait until status.json and answer.md have landed and art_report is paused mid-download.
    while gate.entered() < 1 {
        assert!(std::time::Instant::now() < deadline, "child never reached art_report download gate");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }

    let run = folder.join(".codepuppy/runs/job_acct_a_1");
    let artifacts = run.join("artifacts");
    // Freeze run dir so report.md lands in artifacts/ while artifacts.json commit is blocked.
    std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o555)).unwrap();
    world.platform.state().artifact_reads = None;
    gate.open();

    let report_path = artifacts.join("report.md");
    while std::fs::read(&report_path).ok().as_deref() != Some(REPORT) {
        assert!(std::time::Instant::now() < deadline, "report.md never landed before SIGKILL");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    guard.0.kill().unwrap();
    guard.0.wait().unwrap();
    std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o755)).unwrap();

    // Verify authentic pre-restart state with ZERO hand-editing: pending-runs.json naturally holds
    // art_report as "planned" (persisted before writing report.md), and artifacts.json lacks art_report.
    let pending: Value =
        serde_json::from_slice(&std::fs::read(world.root.path.join("state/cloud/pending-runs.json")).unwrap()).unwrap();
    let planned_report =
        pending["due"][0]["files"].as_array().and_then(|files| files.iter().find(|file| file["id"] == "art_report"));
    assert_eq!(
        planned_report.map(|file| &file["state"]),
        Some(&json!("planned")),
        "plan_file_delivery must have persisted art_report as planned before writing report.md: {pending}"
    );
    let record_before: Value = serde_json::from_slice(&std::fs::read(run.join("artifacts.json")).unwrap()).unwrap();
    assert!(
        record_before["artifacts"].as_array().unwrap().iter().all(|entry| entry["descriptor"]["id"] != "art_report"),
        "artifacts.json must not yet contain art_report before restart"
    );

    // Restart fresh host, sign in as acct_a, and finish the due run.
    let host = world.start();
    let mut rt = opened(host.open_window(Surface::Account).headless(WINDOW, Env::new(false, 2.0)));
    settled(&mut rt);
    sign_in(&world, &mut rt, "account/sign-in", "acct_a");
    pass(&world, &mut rt, 1_100);

    assert_eq!(
        artifact_names(&artifacts),
        ["answer.md", "report.md", "second.md"],
        "restart after SIGKILL before manifest commit must adopt report.md without duplicates"
    );
    assert_eq!(std::fs::read(artifacts.join("report.md")).unwrap(), REPORT);
    assert_eq!(std::fs::read(artifacts.join("second.md")).unwrap(), second_bytes);
    assert_eq!(
        world.platform.count("GET /v1/cloud/artifacts/art_report/content"),
        1,
        "already-landed report.md must be adopted without re-downloading"
    );
    assert_eq!(world.platform.count(DISPATCH), 1, "SIGKILL recovery must never resend POST /v1/cloud/jobs");
    let record: Value = serde_json::from_slice(&std::fs::read(run.join("artifacts.json")).unwrap()).unwrap();
    let report_entry =
        record["artifacts"].as_array().unwrap().iter().find(|entry| entry["descriptor"]["id"] == "art_report").unwrap();
    assert_eq!(report_entry["local"]["savedPath"], json!("artifacts/report.md"));
    host.shutdown(PATIENCE);
}

/// Finding 3 (I-46): switching accounts while an artifact download is in flight freezes delivery: nothing of
/// the old account is written after the switch, it is not marked delivered, and no backoff penalty delays
/// delivery when the originating account signs back in.
#[test]
fn i46_account_switch_during_artifact_download_freezes_delivery_without_writing_or_penalizing() {
    let world = World::new("cloud-files-switch-mid-download");
    let (host, mut rt) = opened_on(&world);
    let folder = std::fs::canonicalize(&world.folder.path).unwrap();
    fill(&mut rt, QUESTION, "Mid-download switch");
    start(&mut rt, START, Some(&folder));

    let gate = Arc::new(StepGate::default());
    world.platform.state().artifact_reads = Some(Arc::clone(&gate));
    done(&world, "job_acct_a_1", vec![("art_report", "report.md", REPORT)]);

    // Trigger status poll -> job completes -> delivery starts and pauses inside artifact HTTP download.
    world.clock.advance_millis(3_100);
    host_of(&rt).on_system_wake();
    let deadline = std::time::Instant::now() + PATIENCE;
    while gate.entered() < 1 {
        assert!(std::time::Instant::now() < deadline, "artifact download never reached platform gate");
        host_of(&rt).poll_background();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }

    // Account switches from acct_a to acct_b while acct_a's artifact download is still in flight.
    // Run Command::AccountSignIn directly (no `go`/`press`/`sign_in`) because those flush all lanes,
    // which would wait on our intentionally paused cloud download.
    world.platform.state().signing_in = String::from("acct_b");
    let opened_auth = world.browser.opened().len();
    start_sign_in(&mut rt, OTHER_ACCOUNT);
    until(&mut rt, "authorize page opened", |_| world.browser.opened().len() == opened_auth + 1);
    let link = format!("codepuppy://auth/callback?state={}&code=code-acct_b", world.browser.last_state());
    assert_eq!(host_of(&rt).ingest_deep_link(&link).unwrap(), codepuppy_desktop::LinkOutcome::SigningIn);
    until(&mut rt, "switch to acct_b while download paused", |rt| {
        production::account_of(host_of(rt)).as_deref() == Some("acct_b")
    });

    // Release the in-flight HTTP response carrying acct_a's artifact bytes.
    world.platform.state().artifact_reads = None;
    gate.open();
    settled(&mut rt);
    assert_eq!(gate.overstayed(), 0);

    let report_path = folder.join(".codepuppy/runs/job_acct_a_1/artifacts/report.md");
    assert!(!report_path.exists(), "old account's artifact must never be written to disk after account switched");

    // Switching back to acct_a without advancing clock for retry backoff must deliver immediately
    // (the frozen attempt must not have incremented retry backoff or cleared due).
    sign_in(&world, &mut rt, OTHER_ACCOUNT, "acct_a");
    settled(&mut rt);
    assert_eq!(
        std::fs::read(&report_path).ok().as_deref(),
        Some(REPORT),
        "originating account must receive its due file immediately without backoff penalty upon returning"
    );
    host.shutdown(PATIENCE);
}

/// Finding 3 (I-45/I-46): if the user changed `report.md` before the app came back (before manifest
/// commit), the user's file stays untouched, the cloud's version is saved beside it under a free
/// name, the task completes as delivered, and the page shows the saved name, answer and sibling files.
#[cfg(unix)]
#[test]
fn i45_user_changed_report_before_app_came_back_keeps_it_and_saves_cloud_version_beside_it() {
    use std::os::unix::fs::PermissionsExt;

    let world = World::new("cloud-files-user-changed-before-back");
    let (host, mut rt) = opened_on(&world);
    let folder = std::fs::canonicalize(&world.folder.path).unwrap();
    fill(&mut rt, QUESTION, "Changed before back");
    start(&mut rt, START, Some(&folder));

    let second_bytes = b"second artifact";
    let gate = Arc::new(StepGate::default());
    world.platform.state().artifact_reads = Some(Arc::clone(&gate));
    done(&world, "job_acct_a_1", vec![("art_report", "report.md", REPORT), ("art_second", "second.md", second_bytes)]);

    // Wait for status.json & answer.md to land and art_report to pause mid-download.
    world.clock.advance_millis(3_100);
    host_of(&rt).on_system_wake();
    let deadline = std::time::Instant::now() + PATIENCE;
    while gate.entered() < 1 {
        assert!(std::time::Instant::now() < deadline, "never reached art_report download gate");
        host_of(&rt).poll_background();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let run = folder.join(".codepuppy/runs/job_acct_a_1");
    let artifacts = run.join("artifacts");
    // Block artifacts.json commit while allowing report.md to land in artifacts/.
    std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o555)).unwrap();
    world.platform.state().artifact_reads = None;
    gate.open();
    settled(&mut rt);
    std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o755)).unwrap();

    // User edits report.md before the next retry/restart commits artifacts.json.
    assert_eq!(std::fs::read(artifacts.join("report.md")).unwrap(), REPORT);
    let user_bytes = b"user changed report before app came back";
    std::fs::write(artifacts.join("report.md"), user_bytes).unwrap();

    // Next retry delivers cloud's report.md beside user's file under a free name.
    pass(&world, &mut rt, 1_100);

    assert_eq!(
        std::fs::read(artifacts.join("report.md")).unwrap(),
        user_bytes,
        "user's edited report.md must stay untouched"
    );
    assert_eq!(
        std::fs::read(artifacts.join("art_report-report.md")).unwrap(),
        REPORT,
        "cloud's paid version must be saved beside it under a free name"
    );
    assert_eq!(std::fs::read(artifacts.join("second.md")).unwrap(), second_bytes);
    assert!(tells(&rt, Message::CloudTaskDone), "task must complete as delivered: {:?}", page(&rt));
    assert!(reads(&rt, "Three things."), "answer must always be shown: {:?}", page(&rt));
    assert!(reads(&rt, "art_report-report.md"), "page must show the saved file name: {:?}", page(&rt));
    assert!(reads(&rt, "answer.md") && reads(&rt, "second.md"), "other files must be shown: {:?}", page(&rt));
    assert_eq!(dispatched(&world).len(), 1, "task must never be re-dispatched");
    assert_eq!(world.platform.count(DISPATCH), 1, "wire POST count must stay 1");
    host.shutdown(PATIENCE);
}

/// Finding 4 (I-45/I-46): a missing folder write permission is surfaced as a permission error (not
/// Conflict), stays due under the domain retry schedule without re-dispatching the task, and lets
/// the user trigger `hurry` immediately from the task page once permissions are restored.
#[cfg(unix)]
#[test]
fn i45_disk_permission_failure_reports_no_permission_stays_due_and_retries_via_page_button() {
    use std::os::unix::fs::PermissionsExt;

    let world = World::new("cloud-files-perm-retry");
    let (host, mut rt) = opened_on(&world);
    let folder = std::fs::canonicalize(&world.folder.path).unwrap().join("locked");
    std::fs::create_dir(&folder).unwrap();
    fill(&mut rt, QUESTION, "Permission retry test");
    start(&mut rt, START, Some(&folder));

    // Remove write permission on the destination folder before the run completes.
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o555)).unwrap();
    done(&world, "job_acct_a_1", vec![("art_report", "report.md", REPORT)]);
    pass(&world, &mut rt, 3_100);

    assert!(
        tells(&rt, Message::WorkspaceFileNoPermission),
        "missing write permission must be reported as WorkspaceFileNoPermission: {:?}",
        page(&rt)
    );
    assert!(
        element(&rt, AGAIN).is_some() && tells(&rt, Message::CommonRetry),
        "task page must offer the existing Retry button backed by hurry: {:?}",
        page(&rt)
    );
    assert_eq!(dispatched(&world).len(), 1, "disk error must never re-dispatch the cloud task");
    assert_eq!(world.platform.count(DISPATCH), 1, "wire POST count must stay 1 on local failure");

    // Domain retry schedule (`SOON` = 1s) retries automatically without re-dispatching.
    let status_before = world.platform.count("GET /v1/cloud/jobs/job_acct_a_1");
    pass(&world, &mut rt, 1_100);
    assert!(
        world.platform.count("GET /v1/cloud/jobs/job_acct_a_1") > status_before,
        "local failure must stay due for the domain retry budget"
    );
    assert!(tells(&rt, Message::WorkspaceFileNoPermission), "{:?}", page(&rt));

    // Restore write permission and press the Retry button on the page WITHOUT advancing clock:
    // hurry() clears the 2s backoff immediately and delivers all files.
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o755)).unwrap();
    press(&mut rt, AGAIN);
    settled(&mut rt);

    assert!(tells(&rt, Message::CloudTaskDone), "pressing Retry must deliver the due run: {:?}", page(&rt));
    assert_eq!(std::fs::read(folder.join(".codepuppy/runs/job_acct_a_1/artifacts/report.md")).unwrap(), REPORT);
    assert_eq!(dispatched(&world).len(), 1, "retrying delivery via hurry must never resend POST /v1/cloud/jobs");
    assert_eq!(world.platform.count(DISPATCH), 1, "wire POST count must stay 1 across delivery retries");
    host.shutdown(PATIENCE);
}

/// Finding #4 (I-45/I-46): restored directory-at-delivered-path scenario: first artifact `report.md`
/// is delivered, second artifact's download drops, user replaces `report.md` with a directory of the
/// same name, and next retry keeps the directory intact, saves the cloud's `report.md` beside it
/// under a free name, delivers the second artifact, and marks the task done with 1 wire POST.
#[test]
fn i45_delivered_path_replaced_by_directory_saves_cloud_file_beside_it_and_completes() {
    let world = World::new("cloud-files-dir-at-delivered");
    let (host, mut rt) = opened_on(&world);
    let folder = std::fs::canonicalize(&world.folder.path).unwrap();
    fill(&mut rt, QUESTION, "Directory replaces delivered file");
    start(&mut rt, START, Some(&folder));

    let second_bytes = b"second artifact";
    done(&world, "job_acct_a_1", vec![("art_report", "report.md", REPORT), ("art_second", "second.md", second_bytes)]);
    world
        .platform
        .state()
        .next
        .insert(String::from("GET /v1/cloud/artifacts/art_second/content"), vec![Fate::Lost].into());

    pass(&world, &mut rt, 3_100);
    let artifacts = folder.join(".codepuppy/runs/job_acct_a_1/artifacts");
    let report = artifacts.join("report.md");
    assert_eq!(std::fs::read(&report).unwrap(), REPORT);

    // User replaces already-delivered `report.md` with a directory of the same name before retry.
    std::fs::remove_file(&report).unwrap();
    std::fs::create_dir(&report).unwrap();
    std::fs::write(report.join("inside.txt"), b"user folder").unwrap();

    pass(&world, &mut rt, 1_100);

    assert!(report.is_dir(), "user directory at report.md must remain untouched");
    assert_eq!(std::fs::read(report.join("inside.txt")).unwrap(), b"user folder");
    assert_eq!(
        std::fs::read(artifacts.join("art_report-report.md")).ok().as_deref(),
        Some(REPORT),
        "cloud report must get a new effective plan beside the directory"
    );
    assert_eq!(std::fs::read(artifacts.join("second.md")).ok().as_deref(), Some(second_bytes.as_slice()));
    assert!(tells(&rt, Message::CloudTaskDone), "task must complete as delivered: {:?}", page(&rt));
    assert_eq!(world.platform.count(DISPATCH), 1, "no extra POST on the wire");
    host.shutdown(PATIENCE);
}

/// Findings #7, #8, #9 (I-45/I-46):
/// - #8: when `answer.md` and `first.md` are saved and `second.md` hits a local read permission error,
///   the page shows the arrived answer and `first.md` alongside the local failure and Retry button.
/// - #9: a local disk failure on an ended cloud run does NOT lock the form against starting another
///   independent task into a writable folder.
/// - #7: after quitting and restarting under the same account, reopening the ability page recovers
///   the blocked task with its failure reason and Retry button, and pressing Retry finishes delivery.
#[cfg(unix)]
#[test]
fn i45_partial_delivery_shows_arrived_pieces_keeps_form_free_and_recovers_retry_button_after_restart() {
    use std::os::unix::fs::PermissionsExt;

    let world = World::new("cloud-files-partial-restart-free-form");
    let (host, mut rt) = opened_on(&world);
    let base = std::fs::canonicalize(&world.folder.path).unwrap();
    let folder_one = base.join("task-one");
    let folder_two = base.join("task-two");
    std::fs::create_dir_all(&folder_one).unwrap();
    std::fs::create_dir_all(&folder_two).unwrap();

    // Pre-place an unreadable file at `second.md` in task-one's future run folder so `answer.md` and
    // `first.md` save cleanly while `second.md` fails with `ReadFailed(PermissionDenied)`.
    let blocked_second = folder_one.join(".codepuppy/runs/job_acct_a_1/artifacts/second.md");
    std::fs::create_dir_all(blocked_second.parent().unwrap()).unwrap();
    std::fs::write(&blocked_second, b"unreadable existing file").unwrap();
    std::fs::set_permissions(&blocked_second, std::fs::Permissions::from_mode(0o000)).unwrap();

    fill(&mut rt, QUESTION, "First task with partial local failure");
    start(&mut rt, START, Some(&folder_one));
    done(
        &world,
        "job_acct_a_1",
        vec![("art_first", "first.md", b"first body"), ("art_second", "second.md", b"second body")],
    );
    pass(&world, &mut rt, 3_100);

    // #8: arrived answer and saved first.md must be visible while second.md is locally blocked.
    assert!(tells(&rt, Message::WorkspaceFileNoPermission), "page must show local permission failure: {:?}", page(&rt));
    let saw_arrived_while_blocked = reads(&rt, "Three things.") && reads(&rt, "first.md");

    // #7: quit and restart under the same account; reopening the ability page must re-attach the
    // blocked task with its error message and working Retry button.
    host.shutdown(PATIENCE);
    drop((rt, host));

    let host = world.start();
    let mut rt = opened(host.open_window(Surface::Account).headless(WINDOW, Env::new(false, 2.0)));
    settled(&mut rt);
    go(&mut rt, Surface::Customization);
    until(&mut rt, "installed package card", |rt| element(rt, "app/package/all/package:cloud-tasks").is_some());
    press(&mut rt, "app/package/all/package:cloud-tasks");
    settled(&mut rt);

    let recovered_after_restart = tells(&rt, Message::WorkspaceFileNoPermission) && element(&rt, AGAIN).is_some();

    // Restore readability on `blocked_second`; if Retry is recovered, press it right on the page.
    std::fs::set_permissions(&blocked_second, std::fs::Permissions::from_mode(0o644)).unwrap();
    let retried_after_restart = if element(&rt, AGAIN).is_some() {
        press(&mut rt, AGAIN);
        settled(&mut rt);
        tells(&rt, Message::CloudTaskDone)
            && !tells(&rt, Message::WorkspaceFileNoPermission)
            && element(&rt, AGAIN).is_none()
            && std::fs::read(folder_one.join(".codepuppy/runs/job_acct_a_1/artifacts/art_second-second.md"))
                .ok()
                .as_deref()
                == Some(b"second body".as_slice())
            && world.platform.count(DISPATCH) == 1
    } else {
        false
    };

    // #9: verify that while a task is locally blocked, the form remains free for another task
    // into a writable folder.
    let blocked_dir = base.join("readonly-dest");
    std::fs::create_dir_all(&blocked_dir).unwrap();
    let free_for_next_task = if element(&rt, START).is_some() {
        fill(&mut rt, QUESTION, "Task into readonly folder");
        start(&mut rt, START, Some(&blocked_dir));
        std::fs::set_permissions(&blocked_dir, std::fs::Permissions::from_mode(0o555)).unwrap();
        done(&world, "job_acct_a_2", vec![("art_r2", "report.md", REPORT)]);
        pass(&world, &mut rt, 3_100);
        let can_start_another = if element(&rt, START).is_some() {
            fill(&mut rt, QUESTION, "Independent task into writable folder");
            start(&mut rt, START, Some(&folder_two));
            world.platform.count(DISPATCH) == 3
        } else {
            false
        };
        std::fs::set_permissions(&blocked_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        can_start_another
    } else {
        false
    };
    host.shutdown(PATIENCE);

    assert_eq!(
        (saw_arrived_while_blocked, recovered_after_restart, retried_after_restart, free_for_next_task),
        (true, true, true, true),
        "#8 arrived pieces shown, #7 restart recovers Retry button, #7 Retry completes with 1 POST, #9 form stays free while locally blocked"
    );
}

/// Finding #10 + Cause 1 (I-45): OS `ErrorKind::QuotaExceeded` raised inside the single
/// `codepuppy-storage` commit executor (`WorkspaceFileStore`) flows end-to-end through platform,
/// cloud domain, and desktop bindings to `Message::WorkspaceDiskFull` on the page, and recovers
/// when Retry is pressed after freeing quota.
#[test]
fn i45_quota_exceeded_from_storage_surfaces_disk_full_on_page_and_recovers_on_retry() {
    use std::sync::atomic::{AtomicBool, Ordering};

    struct QuotaGateHardening {
        quota_exceeded: Arc<AtomicBool>,
        inner: codepuppy_desktop::PlatformWriteHardening,
    }
    impl codepuppy_storage::WriteHardening for QuotaGateHardening {
        fn restrict_to_owner(&self, path: &Path) -> std::io::Result<()> {
            if self.quota_exceeded.load(Ordering::SeqCst) {
                return Err(std::io::Error::from(std::io::ErrorKind::QuotaExceeded));
            }
            codepuppy_storage::WriteHardening::restrict_to_owner(&self.inner, path)
        }
        fn sync_directory(&self, directory: &Path) -> std::io::Result<()> {
            if self.quota_exceeded.load(Ordering::SeqCst) {
                return Err(std::io::Error::from(std::io::ErrorKind::QuotaExceeded));
            }
            codepuppy_storage::WriteHardening::sync_directory(&self.inner, directory)
        }
        fn exchange(&self, one: &Path, other: &Path) -> std::io::Result<()> {
            codepuppy_storage::WriteHardening::exchange(&self.inner, one, other)
        }
    }

    let world = World::new("cloud-files-quota-exceeded-e2e");
    publish_catalog(&world.platform);
    let quota_exceeded = Arc::new(AtomicBool::new(false));
    let mut composed = world.compose();
    let files: Arc<dyn codepuppy_workspace::FolderFilesPort> = Arc::new(codepuppy_platform::PlatformWorkspaceFs);
    let store: Arc<dyn codepuppy_workspace::FileReplacePort> = Arc::new(codepuppy_storage::WorkspaceFileStore::new(
        &composed.composition.layout,
        Arc::new(QuotaGateHardening {
            quota_exceeded: Arc::clone(&quota_exceeded),
            inner: codepuppy_desktop::PlatformWriteHardening,
        }),
        codepuppy_platform::pty::keep_permissions,
    ));
    let git = Arc::new(codepuppy_platform::PlatformFolderGit::new(Arc::clone(&store), Arc::clone(&files)));
    composed.environment.workspace_disk = Some(codepuppy_workspace::FolderDisk { files, store, git });
    let host = composed.desktop_host(world.config(Some(world.directory())));

    let mut rt = opened(host.open_window(Surface::Account).headless(WINDOW, Env::new(false, 2.0)));
    settled(&mut rt);
    sign_in(&world, &mut rt, "account/sign-in", "acct_a");
    go(&mut rt, Surface::Customization);
    until(&mut rt, "the catalog", |rt| !cards(rt, ABILITY).is_empty());
    let ability = cards(&rt, ABILITY).remove(0).0;
    press(&mut rt, &open_key(&ability));
    press(&mut rt, "customization/offer-start");
    settled(&mut rt);

    let folder = std::fs::canonicalize(&world.folder.path).unwrap();
    fill(&mut rt, QUESTION, "Quota exceeded end-to-end");
    start(&mut rt, START, Some(&folder));

    quota_exceeded.store(true, Ordering::SeqCst);
    done(&world, "job_acct_a_1", vec![("art_report", "report.md", REPORT)]);
    pass(&world, &mut rt, 3_100);

    assert!(
        tells(&rt, Message::WorkspaceDiskFull),
        "#10: QuotaExceeded in WorkspaceFileStore must surface as Message::WorkspaceDiskFull on page: {:?}",
        page(&rt)
    );
    assert!(element(&rt, AGAIN).is_some(), "Retry button must be shown");

    quota_exceeded.store(false, Ordering::SeqCst);
    press(&mut rt, AGAIN);
    settled(&mut rt);

    assert!(tells(&rt, Message::CloudTaskDone), "{:?}", page(&rt));
    assert_eq!(std::fs::read(folder.join(".codepuppy/runs/job_acct_a_1/artifacts/report.md")).unwrap(), REPORT);
    assert_eq!(world.platform.count(DISPATCH), 1, "wire POST count must remain 1");
    host.shutdown(PATIENCE);
}

/// What the platform of these tests says to a key it knows is what the real one says (alpha-platform
/// `packages/gateway/src/lib/cloud-core.ts`): the same task has the same job, and another one is refused and starts none.
#[test]
fn a_used_key_has_its_job_again_for_the_same_task_only() {
    let state = Mutex::new(PlatformState::default());
    let asks = |key: &str, query: &str| {
        let body = json!({ "kind": "deep-research", "input": { "query": query } });
        let asked = Asked {
            line: DISPATCH.to_owned(),
            query: String::new(),
            headers: [(String::from("idempotency-key"), key.to_owned())].into(),
            bearer: Some(access_token("acct_a", "cloud", 1)),
            bytes: body.to_string().into_bytes(),
            body,
        };
        match Platform::answer(&state, &asked) {
            Reply::Json(status, said) => (status, said),
            _ => panic!("the platform says nothing"),
        }
    };
    let first = asks("key-1", "one");
    assert_eq!((first.0, &first.1["job_id"]), (202, &json!("job_acct_a_1")));
    assert_eq!(asks("key-1", "one"), first);
    let another = asks("key-1", "two");
    assert_eq!((another.0, &another.1["code"]), (409, &json!("idempotency_payload_mismatch")));
    assert_eq!(state.lock().unwrap().dispatched.len(), 1);
    assert_eq!(asks("key-2", "two").1["job_id"], "job_acct_a_2");
}

/// P0 #3 (I-46): a task whose answer was never heard (`PreCommitted` / `Unconfirmed`) comes back on
/// its page after a restart with what was typed and `"sent, outcome unknown"`, and asking again
/// sends the SAME idempotency key and SAME body (1 charge, 1 executed job).
#[test]
fn i46_p0_3_unheard_task_returns_on_page_after_restart_and_resends_same_key_and_body() {
    let world = World::new("cloud-task-p0-3-restart");
    let (host, mut rt) = opened_on(&world);
    let folder = std::fs::canonicalize(&world.folder.path).unwrap();
    fill(&mut rt, QUESTION, "What is new after restart?");
    world.platform.state().next.insert(DISPATCH.into(), vec![Fate::AnswerLost, Fate::Lost, Fate::Lost].into());
    start(&mut rt, START, Some(&folder));
    assert_eq!((dispatched(&world).len(), world.platform.count(DISPATCH)), (1, 3));

    host.shutdown(PATIENCE);
    drop((rt, host));

    let host = world.start();
    let mut rt = opened(host.open_window(Surface::Account).headless(WINDOW, Env::new(false, 2.0)));
    settled(&mut rt);
    go(&mut rt, Surface::Customization);
    until(&mut rt, "installed package card", |rt| element(rt, "app/package/all/package:cloud-tasks").is_some());
    press(&mut rt, "app/package/all/package:cloud-tasks");
    settled(&mut rt);

    assert!(
        tells(&rt, Message::CloudTaskUnknownSend),
        "after restart, unheard task must return on its page as 'sent, outcome unknown': {:?}",
        page(&rt)
    );
    assert_eq!(
        value(&rt, QUESTION),
        "What is new after restart?",
        "persisted input must be restored on the page after restart"
    );
    assert!(
        element(&rt, AGAIN).is_some(),
        "page must offer Retry to ask again under the same idempotency key: {:?}",
        page(&rt)
    );

    press(&mut rt, AGAIN);
    settled(&mut rt);
    assert!(is_running(&rt), "asking again must reattach the accepted running job: {:?}", page(&rt));
    assert_eq!(
        (dispatched(&world).len(), world.platform.count(DISPATCH)),
        (1, 4),
        "asking again after restart must reuse the SAME key and SAME body (1 executed job)"
    );

    done(&world, "job_acct_a_1", vec![("art_report", "report.md", REPORT)]);
    pass(&world, &mut rt, 3_100);
    assert!(tells(&rt, Message::CloudTaskDone), "{:?}", page(&rt));
    assert_eq!(std::fs::read(folder.join(".codepuppy/runs/job_acct_a_1/artifacts/report.md")).unwrap(), REPORT);
    host.shutdown(PATIENCE);
}

/// P0 #8 (I-46): a completed task whose file delivery ended in `Failed` (e.g. 404 artifact) stays in
/// the list and on disk across restarts with its reason and Retry button until the user puts it aside.
#[test]
fn i46_p0_8_failed_delivery_stays_across_restart_with_reason_and_button_until_put_aside() {
    let world = World::new("cloud-task-p0-8-failed-restart");
    let (host, mut rt) = opened_on(&world);
    let folder = std::fs::canonicalize(&world.folder.path).unwrap();
    fill(&mut rt, QUESTION, "Failed file delivery across restart");
    start(&mut rt, START, Some(&folder));

    done(&world, "job_acct_a_1", vec![("art_report", "report.md", REPORT)]);
    world.platform.state().next.insert(
        String::from("GET /v1/cloud/artifacts/art_report/content"),
        vec![Fate::Refused(404, "not_found")].into(),
    );
    pass(&world, &mut rt, 3_100);
    assert!(tells(&rt, Message::CloudTaskSaveFailed), "{:?}", page(&rt));

    host.shutdown(PATIENCE);
    drop((rt, host));

    let host = world.start();
    let mut rt = opened(host.open_window(Surface::Account).headless(WINDOW, Env::new(false, 2.0)));
    settled(&mut rt);
    go(&mut rt, Surface::Customization);
    until(&mut rt, "installed package card", |rt| element(rt, "app/package/all/package:cloud-tasks").is_some());
    press(&mut rt, "app/package/all/package:cloud-tasks");
    settled(&mut rt);

    assert!(
        tells(&rt, Message::CloudTaskSaveFailed),
        "after restart, Failed delivery must stay on disk and on page with its reason: {:?}",
        page(&rt)
    );
    assert!(reads(&rt, "Three things."), "arrived answer must stay shown across restart: {:?}", page(&rt));
    assert!(element(&rt, AGAIN).is_some(), "Retry button must stay across restart");
    assert!(element(&rt, DISMISS).is_some(), "put-aside button must be offered");

    press(&mut rt, DISMISS);
    settled(&mut rt);
    assert!(!tells(&rt, Message::CloudTaskSaveFailed), "putting it aside clears the failed row: {:?}", page(&rt));

    host.shutdown(PATIENCE);
    drop((rt, host));

    let host = world.start();
    let mut rt = opened(host.open_window(Surface::Account).headless(WINDOW, Env::new(false, 2.0)));
    settled(&mut rt);
    go(&mut rt, Surface::Customization);
    until(&mut rt, "installed package card", |rt| element(rt, "app/package/all/package:cloud-tasks").is_some());
    press(&mut rt, "app/package/all/package:cloud-tasks");
    settled(&mut rt);
    assert!(!tells(&rt, Message::CloudTaskSaveFailed), "put-aside persists on disk across restart: {:?}", page(&rt));
    assert_eq!(world.platform.count(DISPATCH), 1);
    host.shutdown(PATIENCE);
}
