//! How far a task is and what came in its way, for whoever shows it. What a code of the platform means is said here
//! once; each page has its own words for it.

use codepuppy_contracts::entities::CloudJobId;

use crate::activity::{JobPhase, RunActivity, RunPhase, Standing};
use crate::chosen_files::NO_PERMIT;
use crate::delivery::{Delivery, LocalIoFailure};

/// Why the platform does not do a task, by its code.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Refusal {
    /// Nobody is signed in, or not any more.
    SignIn,
    /// The plan is used up, and the account does not pay over it.
    Allowance,
    /// The balance is too low.
    Wallet,
    Suspended,
    /// Nobody agreed that the files may leave.
    NoPermit,
    /// The platform does not do this kind of work any more.
    Retired,
    /// The platform asks for something else by now.
    Changed,
    /// It was taken and nobody ever began it.
    NeverBegan,
}

impl Refusal {
    /// `None` for a code that says nothing the user could do something about.
    pub fn of(code: &str) -> Option<Self> {
        Some(match code {
            "not-authenticated" | "unauthorized" => Self::SignIn,
            "account_allowance_exhausted" => Self::Allowance,
            "account_wallet_insufficient" => Self::Wallet,
            "account_suspended" => Self::Suspended,
            NO_PERMIT => Self::NoPermit,
            "pipeline_kind_retired" => Self::Retired,
            "pipeline_input_invalid" | "unknown_pipeline_kind" => Self::Changed,
            "dispatch_dead" => Self::NeverBegan,
            _ => return None,
        })
    }
}

/// What came in the way of a task.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trouble {
    /// Its files cannot be written here.
    Disk(LocalIoFailure),
    /// Its files did not come.
    NotFetched,
    /// Its files did not come yet, and are asked for again.
    FetchAgain,
    /// The cloud does not know it any more.
    Gone,
    /// The cloud never had it.
    NotReceived,
    /// Nobody knows whether the cloud has it.
    Unheard,
    /// It made nothing.
    Failed(Option<Refusal>),
}

impl Trouble {
    /// Whether another try can help, which costs nothing: what is paid for is fetched, and what may have been sent goes
    /// under its own key.
    pub const fn may_be_tried_again(self) -> bool {
        matches!(self, Self::Disk(_) | Self::NotFetched | Self::Unheard)
    }
}

/// How far the form of a task is with it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stage {
    /// There is nothing of it to show, so the next one can be filled in.
    Open,
    Queued,
    Working,
    /// The cloud is done with it, and its files are on their way.
    Fetching,
    /// What it made is at `place`, as far as it is here.
    Done {
        place: String,
    },
}

/// How far a wish to stop a task is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopWish {
    /// Nobody has it.
    No,
    /// The user just said it, and it is not on record yet.
    Asked,
    /// It is to end, and the cloud has not said yet that it did.
    Stopping,
    /// The task ended, and what it made is on its way: there is nothing to stop.
    Over,
}

impl RunActivity {
    /// Where what it made is: the first file of what was answered at once, and the folder of the task of any other. A text
    /// that was answered is nowhere. `None` while nothing of it is here.
    fn place(&self) -> Option<String> {
        let has_any = self.delivery == Some(Delivery::Saved) || self.answer.is_some() || !self.saved_files.is_empty();
        let folder = self.order.as_ref().map(|order| order.folder.as_str());
        if !has_any {
            return None;
        }
        if self.phase == RunPhase::Answered {
            let file = folder.zip(self.saved_files.first());
            return Some(file.map_or_else(String::new, |(folder, first)| format!("{folder}/{first}")));
        }
        let job = self.job.as_ref().map_or("", CloudJobId::as_str);
        folder.map(|folder| format!("{folder}/.codepuppy/runs/{job}"))
    }

    fn refusal(&self) -> Option<Refusal> {
        self.failure.as_deref().and_then(Refusal::of)
    }

    /// How far its form is, and what came in its way.
    pub fn stage(&self) -> (Stage, Option<Trouble>) {
        let ended = || self.place().map_or(Stage::Open, |place| Stage::Done { place });
        let completed = RunPhase::Job(JobPhase::Completed);
        match (self.phase, self.delivery) {
            (phase, Some(Delivery::Saved)) if phase == completed => (ended(), None),
            (RunPhase::Answered, Some(Delivery::Saved) | None) => (ended(), None),
            (phase, Some(Delivery::LocalBlocked(failure))) if phase == completed || phase == RunPhase::Answered => {
                (ended(), Some(Trouble::Disk(failure)))
            }
            (phase, Some(Delivery::Failed)) if phase == completed => (ended(), Some(Trouble::NotFetched)),
            // Nothing fetches it by itself: it was paid for, and the user asks for it.
            (RunPhase::Answered, Some(Delivery::Failed | Delivery::Fetching | Delivery::Retrying)) => {
                (ended(), Some(Trouble::NotFetched))
            }
            (phase, _) if phase == completed => (Stage::Fetching, None),
            (_, Some(Delivery::Gone)) => (Stage::Open, Some(Trouble::Gone)),
            (RunPhase::Job(JobPhase::Failed | JobPhase::Cancelled), _) => {
                (Stage::Open, Some(Trouble::Failed(self.refusal())))
            }
            (RunPhase::NotReceived, _) => (Stage::Open, Some(Trouble::NotReceived)),
            (RunPhase::Unconfirmed, _) => (Stage::Open, Some(Trouble::Unheard)),
            (RunPhase::Accepted | RunPhase::Job(JobPhase::Queued), _) => (Stage::Queued, None),
            (RunPhase::Answered | RunPhase::Job(_), _) => (Stage::Working, None),
        }
    }

    /// Why it came to nothing, or what is in its way, in a list of all that goes on, where it stands as `standing` says.
    pub fn trouble(&self, standing: Standing) -> Option<Trouble> {
        match (self.delivery, self.phase) {
            (Some(Delivery::LocalBlocked(failure)), _) => Some(Trouble::Disk(failure)),
            (Some(Delivery::Failed), _) => Some(Trouble::NotFetched),
            (Some(Delivery::Retrying), _) => Some(Trouble::FetchAgain),
            (Some(Delivery::Gone), _) => Some(Trouble::Gone),
            (_, RunPhase::NotReceived) => Some(Trouble::NotReceived),
            _ => (standing == Standing::Failed).then(|| Trouble::Failed(self.refusal())),
        }
    }

    /// Why its files are not all here though it is over, as long as they are to be had.
    pub fn owes(&self) -> Option<Trouble> {
        let trouble = self.trouble(self.standing());
        trouble.filter(|trouble| matches!(trouble, Trouble::Disk(_) | Trouble::NotFetched | Trouble::FetchAgain))
    }
}
