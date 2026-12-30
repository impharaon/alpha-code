//! The form of a task in one window, from what is filled in to the task that came of it.

use codepuppy_contracts::entities::{CanonicalDirectory, RequestId};

use super::activity::a_run;
use super::tasks::{filled, project_in, published};
use super::{account, epoch};
use crate::AccountNow;
use crate::activity::{JobPhase, RunActivity, RunPhase};
use crate::chosen_files::ChosenFile;
use crate::form::{FormPage, FormSent, FormShows, FormStep};
use crate::limits::CheckedLimits;
use crate::tasks::{PreparedTask, TaskForm};

/// What a page says here of what went wrong, and of what a task works on.
type Page = FormPage<&'static str, &'static str>;

fn docs() -> TaskForm {
    TaskForm::of(&published("cloud:docs")).unwrap()
}

fn now(number: u64) -> AccountNow {
    AccountNow { epoch: epoch(number), id: Some(account(number)) }
}

fn request(id: &str) -> RequestId {
    RequestId::new(id).unwrap()
}

fn page() -> Page {
    Page { typed: filled(&[("code", "fn main() {}")]), ..Page::default() }
}

fn run(id: &str, phase: RunPhase) -> RunActivity {
    RunActivity { request_id: request(id), kind: Some(String::from("docs")), ..a_run(phase) }
}

fn taken(id: &str) -> FormSent<&'static str, &'static str> {
    FormSent::Taken { request: request(id), went: None }
}

#[test]
fn a_task_begins_once_and_goes_with_the_folder_that_was_chosen_for_it() {
    let (form, mut page) = (docs(), page());
    (page.failure, page.is_quiet, page.is_copied, page.went) = (Some("before"), true, true, Some("before"));
    assert_eq!(page.begin(&form, &[], &now(1)), Some(true));
    assert_eq!((page.failure, page.is_quiet, page.is_copied, page.went), (None, false, false, None));
    assert_eq!(page.typed, filled(&[("code", "fn main() {}")]), "what is filled in stays there");
    assert_eq!(page.begin(&form, &[], &now(1)), None, "the user chooses a folder");

    let task = page.chosen(true).unwrap();
    assert_eq!((task.account(), &page.step), (&account(1), &FormStep::Open));
    page.sends();
    assert_eq!(page.begin(&form, &[], &now(1)), None, "it is on its way");
    page.settle(account(1), taken("sent"));
    let works = run("sent", RunPhase::Job(JobPhase::Running));
    assert_eq!(page.begin(&form, std::slice::from_ref(&works), &now(1)), None, "it runs");
    let ended = RunActivity { phase: RunPhase::Job(JobPhase::Failed), ..works };
    assert_eq!(page.begin(&form, &[ended], &now(1)), Some(true));

    // No folder, no task, and nothing begins before all is filled in or while nobody is signed in.
    assert_eq!((page.chosen(false), &page.step), (None, &FormStep::Open));
    assert_eq!(Page::default().begin(&form, &[], &now(1)), None);
    assert_eq!(page.begin(&form, &[], &AccountNow { epoch: epoch(1), id: None }), None);
}

/// What came of a task is told to the form that still waits for it, and a refusal is all the form says until something is
/// filled in again.
#[test]
fn what_came_of_a_task_is_for_the_form_that_waits_for_it() {
    let mut page = page();
    page.sends();
    page.settle(account(1), FormSent::Failed("no"));
    assert_eq!((&page.step, page.failure, page.is_quiet), (&FormStep::Open, Some("no"), true));
    page.settle(account(1), taken("late"));
    assert_eq!(page.step, FormStep::Open, "nobody waits for that");
    page.fill_in(String::from("type"), Some(String::from("api")));
    assert_eq!((page.is_quiet, page.typed.len()), (false, 2));
    page.fill_in(String::from("type"), None);
    assert_eq!(page.typed.len(), 1);

    page.sends();
    page.settle(account(1), FormSent::Taken { request: request("sent"), went: Some("changes") });
    assert_eq!((page.has_sent(&request("sent")), page.failure, page.went), (true, None, Some("changes")));
    page.sends();
    page.lost(Some("nobody knows"));
    assert_eq!((&page.step, page.failure), (&FormStep::Open, Some("nobody knows")));
    page.follows(&run("again", RunPhase::Unconfirmed));
    assert_eq!((page.has_sent(&request("again")), page.failure), (true, None));
}

/// A form shows the task it sent and no other, and before it sent one the one of its kind that needs the user. While
/// something of it is on its way it shows none.
#[test]
fn a_form_shows_its_own_task_or_the_one_that_needs_the_user() {
    let (form, mut page) = (docs(), page());
    let runs = [run("unheard", RunPhase::Unconfirmed), run("sent", RunPhase::Job(JobPhase::Failed))];
    let shown = |page: &Page, whose| page.run(&form, Some(&account(whose)), &runs).map(|run| run.request_id.clone());
    assert_eq!((shown(&page, 1), shown(&page, 2)), (Some(request("unheard")), None));
    assert_eq!((page.shows(Some(&runs[0])), page.shows(None)), (FormShows::Run(&runs[0]), FormShows::Open));
    page.sends();
    assert_eq!(shown(&page, 1), None);
    assert_eq!([page.shows(Some(&runs[0])), page.shows(None)], [FormShows::Sending; 2], "it is on its way");
    page.settle(account(1), taken("sent"));
    assert_eq!(shown(&page, 1), Some(request("sent")));
    assert_eq!(page.shows(Some(&runs[1])), FormShows::Run(&runs[1]));
    page.settle(account(1), taken("unheard"));
    page.put_aside(&request("unheard"));
    assert_eq!(shown(&page, 1), Some(request("sent")), "another one was put aside");
    page.put_aside(&request("sent"));
    assert_eq!(page, Page::default());
}

/// The user agrees to what leaves for the account they are signed in to, once.
#[test]
fn files_the_user_is_asked_about_go_once_they_agreed() {
    let form = TaskForm::of(&published("cloud:code-review")).unwrap();
    let (folder, limits) = (CanonicalDirectory::new("/work/alpha").unwrap(), CheckedLimits::locked().unwrap());
    let asked = || {
        let mut page = Page::default();
        assert_eq!(page.begin(&form, &[], &now(1)), Some(true));
        let file = ChosenFile { path: String::from("src/a.rs"), bytes: b"me@example.com".to_vec() };
        let task: PreparedTask = page.chosen(true).unwrap();
        let (task, preview) = task
            .with_files(vec![file], project_in("/work/alpha"), &folder, "2026-12-28T10:00:00.000Z", &limits)
            .unwrap();
        page.sends();
        page.settle(account(1), FormSent::Asks(Box::new(task), preview));
        page
    };
    let mut page = asked();
    assert_eq!(page.asks(&now(1)).map(|preview| preview.files.len()), Some(1));
    assert_eq!(page.asks(&now(2)), None, "nobody else is asked about them");
    assert!(page.answered(true).is_some_and(|task| !task.needs_folder()));
    assert_eq!((page.answered(true), &page.step), (None, &FormStep::Open));
    let mut declined = asked();
    assert_eq!((declined.answered(false), &declined.step), (None, &FormStep::Open));
}

/// Whoever comes back to a window finds what they filled in, and nothing that waits for an answer nobody gives any more.
#[test]
fn a_form_that_was_left_behind_waits_for_nothing() {
    let form = docs();
    let mut chooses = page();
    chooses.begin(&form, &[], &now(1)).unwrap();
    let mut sends = page();
    sends.sends();
    for mut page in [chooses, sends] {
        page.was_left_behind();
        assert_eq!((&page.step, page.typed.len()), (&FormStep::Open, 1));
    }
    let mut sent = page();
    sent.sends();
    sent.settle(account(1), taken("sent"));
    sent.was_left_behind();
    assert!(sent.has_sent(&request("sent")));

    // No dialog came.
    let mut page = page();
    page.begin(&form, &[], &now(1)).unwrap();
    page.was_not_asked("no folder");
    assert_eq!((&page.step, page.failure), (&FormStep::Open, Some("no folder")));
}
