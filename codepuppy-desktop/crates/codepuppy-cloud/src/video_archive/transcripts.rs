//! The transcripts of attached videos on their way: which step each is at, what is done for it next, and what an
//! answer of the cloud means for it. One that ends without a text stays on the record, so attaching the same footage
//! again takes up what was paid for ([`CloudJobService::ask_video`]).

use std::collections::BTreeMap;

use codepuppy_contracts::entities::{AccountEpoch, AccountId, CloudJobId};
use codepuppy_contracts::ports::MonotonicInstant;

use super::video::{VideoAnswer, VideoTranscript};
use crate::DomainError;
use crate::follow::LOOK_SOON;
use crate::jobs::{CloudContext, CloudFailure, CloudJobService, DispatchOutcome};
use crate::tools::{CloudRequestPlanner, CloudToolCall, UploadConsentLedger};

/// What the cloud is asked about an attached video.
const TRANSCRIBE: &str = "Write down everything that is said in this video in the language it is said in, one \
                          sentence per line. Where nothing is said, describe what is shown.";

/// How far a transcript is, for whoever attached the video.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TranscriptState {
    /// This job makes it.
    Making(CloudJobId),
    Ready {
        text: String,
        sentences: u32,
    },
    /// Why there will be none: the video is sent as it is.
    Failed(String),
}

/// What the cloud said of a transcript.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TranscriptNews {
    /// The video was uploaded, and this job works on it.
    Started(CloudJobId),
    Running(CloudJobId),
    Ready(VideoTranscript),
    /// Why there will be none.
    Failed(String),
}

/// The next step of the transcript kept as `key`: the upload of its video, or the question how far its job is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TranscriptWork<K> {
    pub key: K,
    /// Tells it from an earlier one of the same video.
    number: u64,
    epoch: AccountEpoch,
    pub url: String,
    call: CloudToolCall,
    job: Option<CloudJobId>,
}

impl<K> TranscriptWork<K> {
    /// Whether the video is uploaded with it.
    pub const fn uploads(&self) -> bool {
        self.job.is_none()
    }
}

#[derive(Debug)]
enum Step {
    /// Its file is being read.
    Reading,
    /// The user is asked whether the file may be uploaded.
    Asked(CloudToolCall),
    /// The upload the user agreed to, or a question about its job, which was heard of at `heard`.
    Next { call: CloudToolCall, job: Option<CloudJobId>, heard: Option<MonotonicInstant>, is_under_way: bool },
}

impl Step {
    const fn upload(call: CloudToolCall) -> Self {
        Self::Next { call, job: None, heard: None, is_under_way: false }
    }
}

#[derive(Debug)]
struct Transcript {
    number: u64,
    epoch: AccountEpoch,
    url: String,
    step: Step,
}

/// A job that was started for a transcript, and what it was asked.
#[derive(Debug)]
struct Made {
    epoch: AccountEpoch,
    call: CloudToolCall,
}

/// The transcripts that are not finished, each kept as the `K` of whoever attached its video.
#[derive(Debug)]
pub struct Transcripts<K> {
    held: BTreeMap<K, Transcript>,
    begun: u64,
    /// The jobs that make them. The same video in two projects has one, and so has one that is attached again.
    jobs: BTreeMap<CloudJobId, Made>,
}

impl<K> Default for Transcripts<K> {
    fn default() -> Self {
        Self { held: BTreeMap::new(), begun: 0, jobs: BTreeMap::new() }
    }
}

impl<K: Ord + Clone> Transcripts<K> {
    /// The video at `url` was attached under `epoch`, and is being read.
    pub fn begin(&mut self, key: K, epoch: AccountEpoch, url: &str) {
        self.begun += 1;
        self.held.insert(key, Transcript { number: self.begun, epoch, url: url.to_owned(), step: Step::Reading });
    }

    /// The video was read, and `call` asks for its transcript, unless the cloud makes none of it. Footage that
    /// `account` has the transcript of is not uploaded again, and one the user let go is not asked about twice.
    pub fn read(
        &mut self,
        key: &K,
        call: Option<CloudToolCall>,
        (jobs, account): (&CloudJobService, Option<&AccountId>),
        consents: &UploadConsentLedger,
    ) -> Option<TranscriptState> {
        let transcript = self.held.get_mut(key).filter(|held| matches!(held.step, Step::Reading))?;
        let Some(call) = call else {
            return self.end(key, String::from("the cloud makes no transcript of this file"));
        };
        if let Some(known) = account.and_then(|account| jobs.answer_to(account, &call)) {
            self.held.remove(key);
            return Some(TranscriptState::of(known));
        }
        let is_agreed = call.video.as_ref().is_some_and(|video| consents.covers(transcript.epoch, &video.digest));
        transcript.step = if is_agreed { Step::upload(call) } else { Step::Asked(call) };
        None
    }

    /// The videos the user is to be asked about before they are uploaded.
    pub fn asked(&self) -> impl Iterator<Item = &K> {
        self.held.iter().filter(|(_, held)| matches!(held.step, Step::Asked(_))).map(|(key, _)| key)
    }

    /// The user said whether the video `key` may be uploaded.
    pub fn answered(&mut self, key: &K, may_upload: bool) -> Option<TranscriptState> {
        let transcript = self.held.get_mut(key)?;
        let Step::Asked(call) = &transcript.step else { return None };
        if !may_upload {
            return self.end(key, String::from("the video was not to be uploaded"));
        }
        transcript.step = Step::upload(call.clone());
        None
    }

    /// `epoch` is who is signed in. The transcripts of whoever was before end with their account.
    pub fn account_is(&mut self, epoch: AccountEpoch) -> Vec<(K, TranscriptState)> {
        self.jobs.retain(|_, made| made.epoch == epoch);
        let left = self.held.extract_if(.., |_, held| held.epoch != epoch);
        left.map(|(key, _)| (key, TranscriptState::Failed(DomainError::StaleEpoch.to_string()))).collect()
    }

    /// What is to be done by `now`: an upload the user agreed to at once, and a question about a job once that was
    /// left alone for a while. Each stays due until it has [`Self::begun`].
    pub fn due(&self, now: MonotonicInstant) -> Vec<TranscriptWork<K>> {
        let due = self.held.iter().filter_map(|(key, held)| match &held.step {
            Step::Next { call, job, heard, is_under_way: false }
                if heard.is_none_or(|heard| now.saturating_elapsed_since(heard) >= LOOK_SOON) =>
            {
                let (key, call, job) = (key.clone(), call.clone(), job.clone());
                Some(TranscriptWork { key, number: held.number, epoch: held.epoch, url: held.url.clone(), call, job })
            }
            _ => None,
        });
        due.collect()
    }

    /// `work` is on its way.
    pub fn begun(&mut self, work: &TranscriptWork<K>) {
        if let Some(Transcript { step: Step::Next { is_under_way, .. }, .. }) = self.current(work) {
            *is_under_way = true;
        }
    }

    /// `work` came to `news` at `now`. Returns what there is to tell about it, unless its video was taken away
    /// meanwhile. The job it started then waits for whoever has the same video, or for nobody ([`Self::unwanted`]).
    pub fn heard(
        &mut self,
        work: &TranscriptWork<K>,
        news: TranscriptNews,
        now: MonotonicInstant,
    ) -> Option<TranscriptState> {
        if let TranscriptNews::Started(job) = &news {
            self.jobs.insert(job.clone(), Made { epoch: work.epoch, call: work.call.clone() });
        }
        let transcript = self.current(work)?;
        let state = match news {
            TranscriptNews::Started(job) | TranscriptNews::Running(job) => {
                let (call, own) = (work.call.clone(), Some(job.clone()));
                transcript.step = Step::Next { call, job: own, heard: Some(now), is_under_way: false };
                return Some(TranscriptState::Making(job));
            }
            TranscriptNews::Ready(transcript) => TranscriptState::of(transcript),
            TranscriptNews::Failed(why) => TranscriptState::Failed(why),
        };
        self.held.remove(&work.key);
        // That is how it ended, and no reason to stop it.
        work.job.as_ref().map(|job| self.let_go(job));
        Some(state)
    }

    /// Nobody waits for the transcript `key` any more.
    pub fn cancel(&mut self, key: &K) {
        self.held.remove(key);
    }

    /// The jobs that were started here and that nobody waits for any more: they are to stop. Each is named until it was
    /// [`Self::let_go`].
    pub fn unwanted(&self) -> Vec<CloudJobId> {
        self.jobs.keys().filter(|job| !self.is_waited_for(job)).cloned().collect()
    }

    /// Lets `job` go, unless somebody waits for it by now. Returns whether it is gone.
    pub fn let_go(&mut self, job: &CloudJobId) -> bool {
        !self.is_waited_for(job) && self.jobs.remove(job).is_some()
    }

    /// Whether a video that is attached is the one `job` is about. One that is still read may be.
    fn is_waited_for(&self, job: &CloudJobId) -> bool {
        self.jobs.get(job).is_some_and(|made| {
            let is_asked = |call: &CloudToolCall| (call.video, &call.body) == (made.call.video, &made.call.body);
            self.held.values().filter(|held| held.epoch == made.epoch).any(|held| match &held.step {
                Step::Reading => true,
                Step::Asked(call) | Step::Next { call, job: None, .. } => is_asked(call),
                Step::Next { job: Some(own), .. } => own == job,
            })
        })
    }

    fn current(&mut self, work: &TranscriptWork<K>) -> Option<&mut Transcript> {
        self.held.get_mut(&work.key).filter(|held| held.number == work.number)
    }

    fn end(&mut self, key: &K, why: String) -> Option<TranscriptState> {
        self.held.remove(key).map(|_| TranscriptState::Failed(why))
    }
}

impl TranscriptState {
    /// One that says nothing is none.
    fn of(transcript: VideoTranscript) -> Self {
        let sentences = transcript.text.lines().filter(|line| !line.trim().is_empty()).count();
        match u32::try_from(sentences).unwrap_or(u32::MAX) {
            0 => Self::Failed(String::from("it is empty")),
            sentences => Self::Ready { text: transcript.text, sentences },
        }
    }
}

impl CloudToolCall {
    /// The call that asks for the transcript of the video `clip`; `None` when the cloud takes no such file.
    pub fn transcript_of(clip: &[u8], duration_ms: u64) -> Option<Self> {
        Self::video_question(TRANSCRIBE, None).with_clip(clip, duration_ms).ok()
    }
}

impl CloudJobService {
    /// Does `work`; `clip` is the video if that is uploaded with it. A cloud that does not say how far a job is, is
    /// asked again later: the job goes on without that.
    pub fn work_on_transcript<K>(
        &self,
        work: &TranscriptWork<K>,
        clip: Option<&[u8]>,
        planner: &CloudRequestPlanner<'_>,
        ctx: &CloudContext<'_>,
    ) -> TranscriptNews {
        let failed = |why: &dyn std::fmt::Display| TranscriptNews::Failed(why.to_string());
        let Some(job) = &work.job else {
            let Some(clip) = clip else { return failed(&"the video cannot be read any more") };
            return match self.ask_video(&work.call, clip, planner, ctx) {
                Ok(VideoAnswer::Transcript(transcript)) => TranscriptNews::Ready(transcript),
                Ok(VideoAnswer::Running { job }) => TranscriptNews::Started(job),
                Ok(VideoAnswer::Open(DispatchOutcome::Refused { failure, .. })) => failed(&failure),
                Ok(VideoAnswer::Open(_)) => failed(&DomainError::Unreachable),
                Err(error) => failed(&error),
            };
        };
        let account = ctx.account.current().id;
        let asked = self.query(job, planner, ctx);
        if let Some(known) = account.and_then(|account| self.answer_to(&account, &work.call)) {
            return TranscriptNews::Ready(known);
        }
        match asked {
            Ok(status) if status.phase.is_terminal() => failed(&"the job ended without a transcript"),
            Ok(_) | Err(DomainError::Unreachable | DomainError::Refused(CloudFailure::RateLimited)) => {
                TranscriptNews::Running(job.clone())
            }
            Err(error) => failed(&error),
        }
    }
}
