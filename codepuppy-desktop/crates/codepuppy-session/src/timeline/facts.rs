//! What the engine says of a message and of a turn besides their words: when they were, who wrote an answer with
//! how much, and what a turn that runs is at. All times are those of the engine.

use codepuppy_contracts::entities::MessageId;
use codepuppy_contracts::models::EngineModelRef;
use codepuppy_contracts::primitives::UtcTimestamp;
use codepuppy_contracts::session::{FailureCause, PlannedTask, StepResult};

use super::{MessageRole, PartContent, SessionTimeline, TimelinePart};

/// When something began and when it was over.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Span {
    pub began: Option<UtcTimestamp>,
    pub ended: Option<UtcTimestamp>,
}

impl Span {
    pub const fn begun(at: UtcTimestamp) -> Self {
        Self { began: Some(at), ended: None }
    }

    pub const fn over(at: UtcTimestamp) -> Self {
        Self { began: None, ended: Some(at) }
    }

    /// How many milliseconds it took. `None` while it goes on, and when its times make no sense.
    pub const fn millis(self) -> Option<i64> {
        let (Some(began), Some(ended)) = (self.began, self.ended) else { return None };
        match ended.epoch_millis().checked_sub(began.epoch_millis()) {
            Some(took) if took >= 0 => Some(took),
            _ => None,
        }
    }

    /// `self` once `later` was reported. What says when it began says all of it: it may have begun again.
    pub(crate) const fn then(self, later: Self) -> Self {
        match later {
            Self { began: Some(_), .. } => later,
            Self { ended: Some(_), .. } => Self { began: self.began, ended: later.ended },
            Self { .. } => self,
        }
    }
}

/// How many tokens an answer took.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TokenCount {
    /// What was sent, without what the provider had kept or keeps from now on.
    pub input: u64,
    pub output: u64,
    pub reasoning: u64,
    pub cache_read: u64,
    pub cache_write: u64,
}

impl TokenCount {
    /// What both took together.
    pub const fn with(self, other: Self) -> Self {
        Self {
            input: self.input.saturating_add(other.input),
            output: self.output.saturating_add(other.output),
            reasoning: self.reasoning.saturating_add(other.reasoning),
            cache_read: self.cache_read.saturating_add(other.cache_read),
            cache_write: self.cache_write.saturating_add(other.cache_write),
        }
    }

    pub const fn total(self) -> u64 {
        self.input.saturating_add(self.output).saturating_add(self.reasoning)
    }

    /// How much of what was sent the provider had kept, in percent. `None` when that was nothing: a provider that
    /// keeps nothing looks the same.
    pub const fn kept(self) -> Option<u64> {
        let sent = self.cache_read.saturating_add(self.cache_write).saturating_add(self.input);
        match self.cache_read {
            0 => None,
            read => Some(read.saturating_mul(100).saturating_add(sent / 2) / sent),
        }
    }
}

/// What a message that stands under the name of the user is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum SaidAs {
    /// What the engine has as their words, which a command may have made.
    #[default]
    Words,
    /// It called the skill of this name, and its words are what was said to that.
    Skill(String),
    /// The engine tells the model something.
    Notice,
}

/// What is known of a message besides its parts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MessageFacts {
    pub time: Span,
    /// The agent that wrote an answer, and the model it was written with.
    pub agent: Option<String>,
    pub model: Option<EngineModelRef>,
    pub tokens: Option<TokenCount>,
    pub said_as: SaidAs,
}

impl MessageFacts {
    /// `self` once `later` was reported.
    pub(crate) fn then(self, later: Self) -> Self {
        // An answer that is begun again took nothing yet.
        let tokens = if later.time.began.is_some() { later.tokens } else { later.tokens.or(self.tokens) };
        Self {
            time: self.time.then(later.time),
            agent: later.agent.or(self.agent),
            model: later.model.or(self.model),
            tokens,
            said_as: if later.said_as == SaidAs::Words { self.said_as } else { later.said_as },
        }
    }
}

/// What is known of a turn: of a question and all that was answered to it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TurnFacts {
    /// From the question to the end of the last answer. It has no end while that is still written.
    pub time: Span,
    /// The agent and the model that wrote last.
    pub agent: Option<String>,
    pub model: Option<EngineModelRef>,
    /// What all of it took. Every step of a turn asks the model again, and each of them is an answer of its own.
    pub tokens: Option<TokenCount>,
    /// The files its calls made or wrote as a whole, as their records call them, in the order they were made.
    pub made: Vec<String>,
}

impl SessionTimeline {
    /// What is known of the turn from the message `id` on.
    pub fn turn_facts(&self, id: &MessageId) -> TurnFacts {
        let mut messages = self.turn_from(id).peekable();
        let asked = messages.next_if(|message| message.role == MessageRole::User);
        let began = asked.and_then(|asked| asked.facts.time.began);
        let nothing = TurnFacts { time: Span { began, ended: None }, ..TurnFacts::default() };
        messages.fold(nothing, |mut turn, answer| {
            let MessageFacts { time, agent, model, tokens, .. } = &answer.facts;
            let made = answer.parts.iter().filter_map(|part| match &part.content {
                PartContent::ToolCall(call) => call.display.facts.made.as_deref(),
                _ => None,
            });
            turn.made.extend(made.flatten().cloned());
            TurnFacts {
                time: Span { began, ended: time.ended },
                agent: agent.clone().or(turn.agent),
                model: model.clone().or(turn.model),
                tokens: tokens.map(|tokens| turn.tokens.unwrap_or_default().with(tokens)).or(turn.tokens),
                made: turn.made,
            }
        })
    }
}

impl SessionTimeline {
    /// The tasks the assistant plans to do, as it wrote them last. They are only there while it is at work and not
    /// through with them: a list from before says nothing of a chat that rests (`todoDockVisible` of the released
    /// client).
    pub fn tasks_at_hand(&self) -> Option<&[PlannedTask]> {
        let last = if self.is_running() { self.messages.last_tasks() } else { None };
        last.filter(|tasks| tasks.iter().any(|task| !task.state.is_over()))
    }
}

/// The tasks the assistant wrote down with `part`.
pub(super) fn tasks_of(part: &TimelinePart) -> Option<&[PlannedTask]> {
    let PartContent::ToolCall(call) = &part.content else { return None };
    match call.display.facts.result.as_deref()? {
        StepResult::Tasks(tasks) => Some(tasks),
        _ => None,
    }
}

/// What a turn that runs is at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TurnPhase {
    /// The engine has the message and does nothing for it yet.
    Admitted,
    /// The model was asked and says nothing yet.
    AwaitsReply,
    Writes,
    UsesTool,
    /// A request did not go through and is made again, for this time.
    Retries {
        attempt: u32,
        cause: Option<FailureCause>,
    },
}
