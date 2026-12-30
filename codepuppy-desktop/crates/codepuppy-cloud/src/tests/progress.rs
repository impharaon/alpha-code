//! How far a task is for its form and in the list of all that goes on, and what a code of the platform means.

use codepuppy_contracts::entities::CanonicalDirectory;

use super::activity::a_run;
use crate::activity::{JobPhase, RunActivity, RunPhase};
use crate::delivery::{Delivery, DiskFailure, LocalIoFailure};
use crate::outcome::UnsavedImage;
use crate::progress::{Refusal, Stage, Trouble};
use crate::tasks::TaskOrder;

const NO_SPACE: LocalIoFailure = LocalIoFailure::Write(DiskFailure::NoSpace);

fn run(phase: RunPhase, delivery: Option<Delivery>) -> RunActivity {
    let folder = CanonicalDirectory::new("/work/alpha").unwrap();
    RunActivity { delivery, order: Some(TaskOrder { kind: None, folder, session: None, run: None }), ..a_run(phase) }
}

/// The form of a task is free again once nothing of it is on its way, and says what the user can do where something is in
/// the way: what is paid for is fetched again, and what may have been sent is asked for.
#[test]
fn the_form_of_a_task_says_how_far_it_is_and_what_came_in_its_way() {
    use JobPhase::{Blocked, Cancelled, Cancelling, Completed, Failed, Queued, Running};
    let place = String::from("/work/alpha/.codepuppy/runs/job_1");
    let open = |trouble| (Stage::Open, Some(trouble));
    for (phase, delivery, right) in [
        (RunPhase::Accepted, None, (Stage::Queued, None)),
        (RunPhase::Job(Queued), None, (Stage::Queued, None)),
        (RunPhase::Job(Running), None, (Stage::Working, None)),
        (RunPhase::Job(Blocked), None, (Stage::Working, None)),
        (RunPhase::Job(Cancelling), None, (Stage::Working, None)),
        (RunPhase::Job(Completed), None, (Stage::Fetching, None)),
        (RunPhase::Job(Completed), Some(Delivery::Fetching), (Stage::Fetching, None)),
        (RunPhase::Job(Completed), Some(Delivery::Retrying), (Stage::Fetching, None)),
        (RunPhase::Job(Completed), Some(Delivery::Gone), (Stage::Fetching, None)),
        (RunPhase::Job(Completed), Some(Delivery::Saved), (Stage::Done { place }, None)),
        (RunPhase::Job(Completed), Some(Delivery::LocalBlocked(NO_SPACE)), open(Trouble::Disk(NO_SPACE))),
        (RunPhase::Job(Completed), Some(Delivery::Failed), open(Trouble::NotFetched)),
        (RunPhase::Job(Failed), None, open(Trouble::Failed(None))),
        (RunPhase::Job(Cancelled), None, open(Trouble::Failed(None))),
        (RunPhase::Job(Failed), Some(Delivery::Gone), open(Trouble::Gone)),
        (RunPhase::NotReceived, None, open(Trouble::NotReceived)),
        (RunPhase::Unconfirmed, None, open(Trouble::Unheard)),
        (RunPhase::Answered, Some(Delivery::Fetching), open(Trouble::NotFetched)),
        (RunPhase::Answered, Some(Delivery::Gone), open(Trouble::Gone)),
        (RunPhase::Answered, None, (Stage::Open, None)),
    ] {
        assert_eq!(run(phase, delivery).stage(), right, "{phase:?} {delivery:?}");
    }
    let may_be: Vec<_> = [
        Trouble::Disk(NO_SPACE),
        Trouble::NotFetched,
        Trouble::Unheard,
        Trouble::FetchAgain,
        Trouble::Gone,
        Trouble::NotReceived,
        Trouble::Failed(Some(Refusal::NeverBegan)),
    ]
    .into_iter()
    .filter(|trouble| trouble.may_be_tried_again())
    .collect();
    assert_eq!(may_be, [Trouble::Disk(NO_SPACE), Trouble::NotFetched, Trouble::Unheard]);
}

/// What of a task is here can be opened also while the rest of it is not.
#[test]
fn what_a_task_made_is_where_it_was_ordered_to_as_far_as_it_is_here() {
    let files = vec![String::from("a.png"), String::from("b.png")];
    let has = |phase| RunActivity { saved_files: files.clone(), ..run(phase, Some(Delivery::Failed)) };
    let place = |run: &RunActivity| match run.stage().0 {
        Stage::Done { place } => Some(place),
        _ => None,
    };
    let completed = RunPhase::Job(JobPhase::Completed);
    assert_eq!(place(&has(RunPhase::Answered)).as_deref(), Some("/work/alpha/a.png"));
    assert_eq!(place(&has(completed)).as_deref(), Some("/work/alpha/.codepuppy/runs/job_1"));
    assert_eq!(place(&RunActivity { order: None, ..has(completed) }), None);
    let told = RunActivity { answer: Some(String::from("so")), order: None, ..run(RunPhase::Answered, None) };
    assert_eq!(place(&told).as_deref(), Some(""), "a text is nowhere");
}

/// The codes are those of `alpha-platform/packages/gateway` and `cloud-failure-copy.ts`.
#[test]
fn a_code_of_the_platform_means_the_same_wherever_it_is_said() {
    for (code, right) in [
        ("not-authenticated", Some(Refusal::SignIn)),
        ("unauthorized", Some(Refusal::SignIn)),
        ("account_allowance_exhausted", Some(Refusal::Allowance)),
        ("account_wallet_insufficient", Some(Refusal::Wallet)),
        ("account_suspended", Some(Refusal::Suspended)),
        ("upload-consent-issuance-failed", Some(Refusal::NoPermit)),
        ("pipeline_kind_retired", Some(Refusal::Retired)),
        ("pipeline_input_invalid", Some(Refusal::Changed)),
        ("unknown_pipeline_kind", Some(Refusal::Changed)),
        ("dispatch_dead", Some(Refusal::NeverBegan)),
        ("internal_error", None),
    ] {
        let failed = RunActivity { failure: Some(code.to_owned()), ..run(RunPhase::Job(JobPhase::Failed), None) };
        assert_eq!(Refusal::of(code), right, "{code}");
        assert_eq!(failed.stage().1, Some(Trouble::Failed(right)), "{code}");
        assert_eq!(failed.trouble(failed.standing()), Some(Trouble::Failed(right)), "{code}");
    }
}

/// In the list of all that goes on a task says what is in its way also where it goes on by itself, and nothing where
/// nothing is.
#[test]
fn a_task_in_the_list_says_what_is_in_its_way() {
    use JobPhase::{Cancelled, Completed, Failed, Running};
    for (phase, delivery, right) in [
        (RunPhase::Job(Running), None, None),
        (RunPhase::Unconfirmed, None, None),
        (RunPhase::NotReceived, None, Some(Trouble::NotReceived)),
        (RunPhase::Job(Completed), Some(Delivery::Fetching), None),
        (RunPhase::Job(Completed), Some(Delivery::Saved), None),
        (RunPhase::Job(Completed), Some(Delivery::Retrying), Some(Trouble::FetchAgain)),
        (RunPhase::Job(Completed), Some(Delivery::LocalBlocked(NO_SPACE)), Some(Trouble::Disk(NO_SPACE))),
        (RunPhase::Job(Completed), Some(Delivery::Failed), Some(Trouble::NotFetched)),
        (RunPhase::Job(Completed), Some(Delivery::Gone), Some(Trouble::Gone)),
        (RunPhase::Job(Failed), None, Some(Trouble::Failed(None))),
        (RunPhase::Job(Cancelled), None, None),
    ] {
        let run = run(phase, delivery);
        assert_eq!(run.trouble(run.standing()), right, "{phase:?} {delivery:?}");
    }
}

/// An image that was paid for and not saved is owed for as long as the ledger has it. Nobody finds another picture for it:
/// once nothing of it is kept, it is known where it would lie and what it is.
#[test]
fn an_image_that_was_not_saved_at_first_is_owed_until_it_is_here() {
    let said = "the image was generated and charged, but not saved: disk full; the cloud keeps it as art_1";
    let path = String::from("images/cat.png");
    let of = |delivery| {
        let run = RunActivity { saved_files: vec![path.clone()], ..run(RunPhase::Answered, delivery) };
        let request = run.request_id.clone();
        UnsavedImage::of(&request, &[run], said, None)
    };
    assert_eq!(of(Some(Delivery::Saved)), UnsavedImage::Here { path: path.clone() });
    for delivery in [Delivery::Fetching, Delivery::Retrying, Delivery::LocalBlocked(NO_SPACE), Delivery::Failed] {
        assert_eq!(of(Some(delivery)), UnsavedImage::Owed(delivery));
    }
    assert_eq!(of(None), UnsavedImage::LetGo { place: None });

    let request = run(RunPhase::Answered, None).request_id;
    let nothing_saved = run(RunPhase::Answered, Some(Delivery::Saved));
    assert_eq!(UnsavedImage::of(&request, &[nothing_saved], said, None), UnsavedImage::Owed(Delivery::Saved));
    let own = Some((String::from(".codepuppy/runs/art_1/artifacts/image.png"), None));
    assert_eq!(UnsavedImage::of(&request, &[], said, None), UnsavedImage::LetGo { place: own });
    let other = UnsavedImage::of(&request, &[], said, Some("images/mine.png"));
    assert_eq!(other, UnsavedImage::LetGo { place: None }, "another one can lie there");
}
