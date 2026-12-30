//! Questions the engine puts to the user for a connector or a hook (`form.*`). What the user filled in
//! is kept with the question, so it is the same in every window that shows it, and an answer goes out
//! once: the engine checks it again and is the one that says when the question is over.

use std::collections::BTreeMap;

use codepuppy_contracts::entities::{ElicitationRequestId, EngineGeneration, SessionId};
use codepuppy_contracts::session::{
    ElicitationAnswer, ElicitationCondition, ElicitationField, ElicitationFieldKind, ElicitationNumber,
    ElicitationOperator, ElicitationOwner, ElicitationPrompt, ElicitationResolution, ElicitationTextRules,
    ElicitationValue,
};

use crate::chats::KnownChat;
use crate::{ControlFailure, Snapshot};

/// Where a question stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ElicitationState {
    /// The asker waits for the user.
    Waiting,
    /// What the user decided is on its way to the engine.
    Settling,
    /// The engine did not take what the user decided. The asker still waits, and it can be changed and sent
    /// again.
    Refused,
    /// The asker waited no longer. It is said until the chat goes on.
    TimedOut,
}

/// One edit of what the user filled in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ElicitationEdit {
    /// The text of a typed answer, all of it.
    Type(String),
    /// A press on the option at this index: it is picked, or taken back where several can be. A yes or no
    /// has one, which turns it over.
    Pick(usize),
}

/// How the user ends a question.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ElicitationVerdict {
    Submit,
    Cancel,
}

/// What the engine is told, once.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ElicitationReply {
    pub id: ElicitationRequestId,
    pub owner: ElicitationOwner,
    pub resolution: ElicitationResolution,
}

impl ElicitationReply {
    /// What it comes to where no engine hears it. Once the one that asked `has_ended` nobody waits for it any more: there is
    /// nothing left to take back, while an answer goes nowhere, which the user has to know. Any other may only be out of
    /// reach.
    pub const fn unheard(&self, has_ended: bool) -> Result<(), ControlFailure> {
        let is_taken_back = matches!(self.resolution, ElicitationResolution::Cancelled { .. });
        if is_taken_back && has_ended { Ok(()) } else { Err(ControlFailure::EngineOffline) }
    }
}

/// A question with what the user filled in so far.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Elicitation {
    pub prompt: ElicitationPrompt,
    /// The engine that asks. Its questions are gone with it.
    pub generation: EngineGeneration,
    pub state: ElicitationState,
    /// What was picked, by field.
    picked: BTreeMap<String, Vec<String>>,
    /// Yes or no, by field.
    switched: BTreeMap<String, bool>,
    /// What was typed, by field.
    typed: BTreeMap<String, String>,
}

impl Elicitation {
    /// A question as it is asked: the defaults are filled in.
    pub(crate) fn new(prompt: ElicitationPrompt, generation: EngineGeneration) -> Self {
        let (mut picked, mut switched, mut typed) = (BTreeMap::new(), BTreeMap::new(), BTreeMap::new());
        for field in &prompt.fields {
            let key = field.key.clone();
            match &field.kind {
                ElicitationFieldKind::Text { default: Some(text), .. } => {
                    typed.insert(key, text.clone());
                }
                ElicitationFieldKind::Number { default: Some(number), .. } => {
                    typed.insert(key, number.get().to_string());
                }
                ElicitationFieldKind::Boolean { default: Some(on) } => {
                    switched.insert(key, *on);
                }
                ElicitationFieldKind::SingleSelect { options, default: Some(value), .. } => {
                    if options.iter().any(|option| &option.value == value) {
                        picked.insert(key, vec![value.clone()]);
                    } else {
                        typed.insert(key, value.clone());
                    }
                }
                ElicitationFieldKind::MultiSelect { options, default: Some(values), .. } => {
                    let offered = |value: &&String| options.iter().any(|option| &option.value == *value);
                    if let Some(own) = values.iter().find(|value| !offered(value)) {
                        typed.insert(key.clone(), own.clone());
                    }
                    picked.insert(key, values.iter().filter(offered).cloned().collect());
                }
                _ => {}
            }
        }
        Self { prompt, generation, state: ElicitationState::Waiting, picked, switched, typed }
    }

    /// Whether the user can change and send what is filled in.
    pub const fn is_open(&self) -> bool {
        matches!(self.state, ElicitationState::Waiting | ElicitationState::Refused)
    }

    /// The fields that are asked for now, each with its index in the prompt. A field whose conditions do
    /// not all hold is neither shown nor answered, and with it goes what depends on it (`isActive` of
    /// `packages/core/src/form.ts`). A hidden one is answered with its default and not shown.
    pub fn active(&self) -> Vec<(usize, &ElicitationField)> {
        let shown = self.answers().into_iter().filter(|(_, field, _)| !is_hidden(field));
        shown.map(|(index, field, _)| (index, field)).collect()
    }

    /// The fields whose conditions all hold, hidden ones among them, with their answers.
    fn answers(&self) -> Vec<(usize, &ElicitationField, Option<ElicitationValue>)> {
        let mut answers: Vec<(usize, &ElicitationField, Option<ElicitationValue>)> = Vec::new();
        for (index, field) in self.prompt.fields.iter().enumerate() {
            let holds = |condition: &ElicitationCondition| {
                let on = answers.iter().find(|(_, earlier, _)| earlier.key == condition.key);
                on.and_then(|(.., value)| value.as_ref()).is_some_and(|value| meets(condition, value))
            };
            // What is done on a page outside is always asked for.
            let external = matches!(field.kind, ElicitationFieldKind::External { .. });
            if external || field.conditions.iter().all(holds) {
                answers.push((index, field, self.value(field)));
            }
        }
        answers
    }

    /// The text typed into the field `key`.
    pub fn typed(&self, key: &str) -> &str {
        self.typed.get(key).map_or("", String::as_str)
    }

    /// Whether the option `value` of the field `key` is picked.
    pub fn is_picked(&self, key: &str, value: &str) -> bool {
        self.picked.get(key).is_some_and(|picked| picked.iter().any(|picked| picked == value))
    }

    /// Whether the yes-or-no field `key` says yes.
    pub fn is_on(&self, key: &str) -> bool {
        self.switched.get(key).copied().unwrap_or(false)
    }

    /// What `field` is answered with now; `None` while it has no answer.
    fn value(&self, field: &ElicitationField) -> Option<ElicitationValue> {
        let typed = Some(self.typed(&field.key)).filter(|text| !text.is_empty());
        let picked = || self.picked.get(&field.key).into_iter().flatten().cloned();
        match &field.kind {
            ElicitationFieldKind::Text { .. } => typed.map(|text| ElicitationValue::Text(text.to_owned())),
            // One that is not a number yet is kept as text, which no number field takes.
            ElicitationFieldKind::Number { .. } => typed.map(|text| {
                let number = text.trim().parse().ok().and_then(|number| ElicitationNumber::new(number).ok());
                number.map_or_else(|| ElicitationValue::Text(text.to_owned()), ElicitationValue::Number)
            }),
            // Nobody sees this one as off, so without a default it says nothing.
            ElicitationFieldKind::Boolean { default: None } if is_hidden(field) => None,
            // It shows as off until it is turned on, so that is what it says.
            ElicitationFieldKind::Boolean { .. } => Some(ElicitationValue::Boolean(self.is_on(&field.key))),
            ElicitationFieldKind::SingleSelect { .. } => {
                typed.map(str::to_owned).or_else(|| picked().next()).map(ElicitationValue::Text)
            }
            ElicitationFieldKind::MultiSelect { .. } => {
                let values: Vec<String> = picked().chain(typed.map(str::to_owned)).collect();
                (!values.is_empty()).then_some(ElicitationValue::Selection(values))
            }
            // Sending the answer says that it was done.
            ElicitationFieldKind::External { .. } => Some(ElicitationValue::Boolean(true)),
            ElicitationFieldKind::Unsupported => None,
        }
    }

    /// Whether this build can fill in every field. A question it cannot is only ever cancelled.
    pub fn is_supported(&self) -> bool {
        !self.prompt.fields.iter().any(|field| field.kind == ElicitationFieldKind::Unsupported)
    }

    /// Whether it is the form the engine makes of what the assistant asks (`toField` of
    /// `packages/core/src/tool/plugin/question.ts`). What the form says of itself does not arrive here.
    pub fn is_question(&self) -> bool {
        let is_asked = |(index, field): (usize, &ElicitationField)| {
            let takes_any = match field.kind {
                ElicitationFieldKind::SingleSelect { allow_custom, .. }
                | ElicitationFieldKind::MultiSelect { allow_custom, .. } => allow_custom,
                _ => false,
            };
            takes_any && field.description.is_some() && field.key == format!("q{index}")
        };
        let fields = &self.prompt.fields;
        self.prompt.title == "Questions" && !fields.is_empty() && fields.iter().enumerate().all(is_asked)
    }

    /// Whether everything is filled in. Every question of the assistant needs an answer, though its form does not say so.
    pub fn is_complete(&self) -> bool {
        self.answer().is_some_and(|answer| !self.is_question() || answer.len() == self.prompt.fields.len())
    }

    /// What is filled in, when the engine can take it: every required field is answered and every answer
    /// keeps the rules this build can check. The engine checks all of them, and is the only one to check
    /// a hidden field: nobody here could put it right.
    pub fn answer(&self) -> Option<ElicitationAnswer> {
        if !self.is_supported() {
            return None;
        }
        let mut answer = ElicitationAnswer::new();
        for (_, field, value) in self.answers() {
            match value {
                Some(value) if is_hidden(field) || keeps_rules(&field.kind, &value) => {
                    answer.insert(field.key.clone(), value);
                }
                None if is_hidden(field) || !field.required => {}
                _ => return None,
            }
        }
        Some(answer)
    }

    /// Fills in the field at `index` of the prompt. A field that is not asked for takes nothing.
    pub(crate) fn edit(&mut self, index: usize, edit: ElicitationEdit) {
        let Some((_, field)) = self.active().into_iter().find(|(active, _)| *active == index) else { return };
        let (key, kind) = (field.key.clone(), field.kind.clone());
        match (kind, edit) {
            (ElicitationFieldKind::Boolean { .. }, ElicitationEdit::Pick(_)) => {
                let on = self.is_on(&key);
                self.switched.insert(key, !on);
            }
            (ElicitationFieldKind::SingleSelect { options, .. }, ElicitationEdit::Pick(option)) => {
                if let Some(option) = options.into_iter().nth(option) {
                    self.typed.remove(&key);
                    self.picked.insert(key, vec![option.value]);
                }
            }
            (ElicitationFieldKind::MultiSelect { options, .. }, ElicitationEdit::Pick(option)) => {
                let Some(pressed) = options.get(option).map(|option| option.value.clone()) else { return };
                let on = !self.is_picked(&key, &pressed);
                let picked = |value: &str| if value == pressed { on } else { self.is_picked(&key, value) };
                // In the order they are offered, whatever order they were picked in.
                let values = options.iter().map(|option| option.value.clone()).filter(|value| picked(value)).collect();
                self.picked.insert(key, values);
            }
            (ElicitationFieldKind::SingleSelect { allow_custom: true, .. }, ElicitationEdit::Type(text)) => {
                self.picked.remove(&key);
                self.typed.insert(key, text);
            }
            (
                ElicitationFieldKind::Text { .. }
                | ElicitationFieldKind::Number { .. }
                | ElicitationFieldKind::MultiSelect { allow_custom: true, .. },
                ElicitationEdit::Type(text),
            ) => {
                self.typed.insert(key, text);
            }
            _ => {}
        }
    }
}

/// Whether `field` is answered without being shown. What is done on a page outside is shown whatever it says.
const fn is_hidden(field: &ElicitationField) -> bool {
    field.hidden && !matches!(field.kind, ElicitationFieldKind::External { .. })
}

/// Whether `value` meets `condition`; a selection equals each value it includes.
fn meets(condition: &ElicitationCondition, value: &ElicitationValue) -> bool {
    let equal = match (value, &condition.value) {
        (ElicitationValue::Selection(values), ElicitationValue::Text(one)) => values.contains(one),
        (value, other) => value == other,
    };
    equal == (condition.operator == ElicitationOperator::Equals)
}

fn within<T: PartialOrd>(value: &T, minimum: Option<&T>, maximum: Option<&T>) -> bool {
    minimum.is_none_or(|minimum| value >= minimum) && maximum.is_none_or(|maximum| value <= maximum)
}

/// Whether `value` may answer a field of `kind`, as far as this build can tell: the format and the pattern
/// of a text are the engine's to check.
fn keeps_rules(kind: &ElicitationFieldKind, value: &ElicitationValue) -> bool {
    let count = |count: usize| u64::try_from(count).unwrap_or(u64::MAX);
    let fits = |text: &str, rules: &ElicitationTextRules| {
        within(&count(text.encode_utf16().count()), rules.min_length.as_ref(), rules.max_length.as_ref())
    };
    match (kind, value) {
        (ElicitationFieldKind::Text { rules, .. }, ElicitationValue::Text(text)) => fits(text, rules),
        (ElicitationFieldKind::SingleSelect { options, rules, .. }, ElicitationValue::Text(text)) => {
            options.iter().any(|option| &option.value == text) || fits(text, rules)
        }
        (ElicitationFieldKind::Number { integer, minimum, maximum, .. }, ElicitationValue::Number(number)) => {
            within(number, minimum.as_ref(), maximum.as_ref()) && (!integer || number.get().fract() == 0.0)
        }
        (ElicitationFieldKind::MultiSelect { min_items, max_items, .. }, ElicitationValue::Selection(values)) => {
            within(&count(values.len()), min_items.as_ref(), max_items.as_ref())
        }
        (
            ElicitationFieldKind::Boolean { .. } | ElicitationFieldKind::External { .. },
            ElicitationValue::Boolean(_),
        ) => true,
        _ => false,
    }
}

impl Snapshot {
    /// The question a window shows in the chat `session` (`None` for a new one): the oldest that waits,
    /// else one that waited too long. What a subagent asks belongs to the chat it works for. One that belongs to
    /// no chat somebody used here is shown in every chat, or nobody could answer it and its turn would wait for
    /// ever.
    pub fn elicitation_in(&self, session: Option<&SessionId>) -> Option<&Elicitation> {
        let here = |asked: &&Elicitation| match &asked.prompt.owner {
            ElicitationOwner::Global => true,
            ElicitationOwner::Session(owner) => {
                session.is_some_and(|chat| self.is_in_chat(owner, chat))
                    || !self.chats.get(self.chat_of(owner)).is_some_and(KnownChat::was_used)
            }
        };
        let mut asked = self.elicitations.values().filter(here);
        let first = asked.clone().find(|asked| asked.state != ElicitationState::TimedOut);
        first.or_else(|| asked.next())
    }

    /// The engine of `generation` asks. Asked again after a reconnect, it keeps what was filled in.
    pub(crate) fn elicitation_asked(&mut self, generation: EngineGeneration, prompt: ElicitationPrompt) {
        self.forget_timed_out(&prompt.owner);
        let known = self.elicitations.get(&prompt.id);
        if !known.is_some_and(|known| known.prompt == prompt && known.generation == generation) {
            self.elicitations.insert(prompt.id.clone(), Elicitation::new(prompt, generation));
        }
    }

    /// The asker no longer waits, whoever ended it.
    pub(crate) fn elicitation_settled(&mut self, id: &ElicitationRequestId, resolution: &ElicitationResolution) {
        match (resolution, self.elicitations.get_mut(id)) {
            (ElicitationResolution::TimedOut, Some(asked)) => asked.state = ElicitationState::TimedOut,
            _ => {
                self.elicitations.remove(id);
            }
        }
    }

    /// The questions of an earlier engine went with it.
    pub(crate) fn elicitations_of(&mut self, generation: EngineGeneration) {
        self.elicitations.retain(|_, asked| asked.generation == generation);
    }

    /// `owner` goes on, so that an earlier question of it, or of a subagent of it, was not answered is no news
    /// any more.
    pub(crate) fn forget_timed_out(&mut self, owner: &ElicitationOwner) {
        let is_of = |asked: &ElicitationOwner| match (asked, owner) {
            (ElicitationOwner::Session(asked), ElicitationOwner::Session(owner)) => self.is_in_chat(asked, owner),
            (asked, owner) => asked == owner,
        };
        let is_over = |asked: &Elicitation| asked.state == ElicitationState::TimedOut && is_of(&asked.prompt.owner);
        let over: Vec<_> = self.elicitations.iter().filter(|(_, asked)| is_over(asked)).collect();
        let over: Vec<_> = over.into_iter().map(|(id, _)| id.clone()).collect();
        over.iter().for_each(|id| drop(self.elicitations.remove(id)));
    }

    /// What the engine is told about the question `id`, which then is on its way. `None` when there is
    /// nothing to tell: it is over, already being settled, or not filled in.
    pub(crate) fn settle_elicitation(
        &mut self,
        id: &ElicitationRequestId,
        verdict: ElicitationVerdict,
    ) -> Option<ElicitationReply> {
        let asked = self.elicitations.get_mut(id).filter(|asked| asked.is_open())?;
        let resolution = match verdict {
            ElicitationVerdict::Submit => ElicitationResolution::Submitted { answer: asked.answer()? },
            ElicitationVerdict::Cancel => ElicitationResolution::Cancelled { message: None },
        };
        asked.state = ElicitationState::Settling;
        Some(ElicitationReply { id: id.clone(), owner: asked.prompt.owner.clone(), resolution })
    }

    /// What became of `reply`. Whatever it said, the asker waits on until the engine says otherwise, so the
    /// question stays and can be settled again.
    pub(crate) fn elicitation_replied(&mut self, reply: &ElicitationReply, result: Result<(), ControlFailure>) {
        if result.is_ok() {
            self.elicitations.remove(&reply.id);
        } else if let Some(asked) = self.elicitations.get_mut(&reply.id)
            && asked.state == ElicitationState::Settling
        {
            asked.state = ElicitationState::Refused;
        }
    }
}
