//! Has a model read when a new automation runs, when no phrase known here says it and the user asks for it. What
//! it says only fills in the page: the user looks at it and makes the automation. The question has a session of
//! its own that no list shows, and ends with the page or the sentence it was asked for.

use codepuppy_automation::{Question, QuestionFailure, abandoned_questions};
use codepuppy_contracts::entities::StagedPromptRef;
use codepuppy_contracts::runtime::{ActivationPolicy, ActivationReason};

use super::automation_host::Answer;
use super::page::Asked;
use super::*;

impl Own<'_, AutomationScope> {
    fn no_model(&mut self, window: WindowId, why: Message) {
        if let Some(new) = self.window(window).and_then(|part| part.new.as_mut()) {
            new.failure = Some(why.into());
        }
    }

    fn model_answered(&mut self, window: WindowId, staged: &StagedPromptRef, answer: Answer) {
        let now = self.clock.monotonic();
        let Some(new) = self.window(window).and_then(|part| part.new.as_mut()) else { return };
        let Some(mut asked) = new.question.take_if(|asked| asked.staged == *staged) else { return };
        let Some(outcome) = asked.on_answer(&mut new.draft, now, answer) else {
            new.question = Some(asked);
            return;
        };
        if let Err(err) = outcome {
            let msg = match err {
                QuestionFailure::SaysNothing => Message::AutomationModelSaysNothing,
                QuestionFailure::Blocked => Message::AutomationModelBlocked,
                QuestionFailure::Unavailable => Message::AutomationModelUnavailable,
            };
            new.failure = Some(msg.into());
        }
    }
}

impl HostCore {
    pub(super) fn ask_model_when(&mut self, window: WindowId) -> Result<(), HostError> {
        let state = self.windows.get(&window).ok_or(HostError::UnknownWindow)?;
        let Some(new) = state.parts.automation().new.clone() else { return Ok(()) };
        if new.question.is_some() || new.sentence.trim().is_empty() {
            return Ok(());
        }
        let failure = (!self.text_passes(&new.sentence)).then_some(Message::AutomationModelBlocked);
        self.own::<AutomationScope>().on_page(window, |part| part.new_task().failure = failure.map(Into::into));
        if failure.is_some() {
            return Ok(());
        }
        let question = Question::mint_for_schedule(
            self.kernel.ids.as_ref(),
            new.project_in(self.chat_folder(window)),
            self.automation_model(),
            &new.sentence,
        )
        .map_err(|_| HostError::RandomSource)?;
        let (staged, sentence) = (question.staged.clone(), new.draft.sentence);
        let by = self.pressed_by(window);
        if !self.own::<AutomationScope>().begins(window, &Press::Ask)? {
            return Ok(());
        }
        self.own::<AutomationScope>().on_page(window, |part| part.new_task().chosen.clear());
        let job = AutomationJob {
            window: Some(window),
            press: Some(Press::Ask),
            change: Box::new(move |host, ids, clock| host.ask(&question, by.as_ref(), ids, clock)),
            settled: Box::new(move |own, _, result| {
                let now = own.clock.monotonic();
                if result.is_err() {
                    own.no_model(window, Message::AutomationModelUnavailable);
                } else if let Some(new) = own.window(window).and_then(|part| part.new.as_mut())
                    && new.sentence == sentence
                {
                    new.question = Some(Asked::new(staged, now));
                }
                None
            }),
        };
        let ask = EngineAsk::Start(ActivationPolicy::OnDemand, ActivationReason::UserAction);
        let begun = self.automation_engine_job(job, ask);
        self.own::<AutomationScope>().has_begun(window, &Press::Ask, begun)
    }

    pub(super) fn follow_questions(&mut self) -> bool {
        let open = self.automation.view().questions().to_vec();
        if open.is_empty() {
            return false;
        }
        let now = self.kernel.clock.monotonic();
        let (due, left) = {
            let mut own = self.own::<AutomationScope>();
            let (mut due, mut waited) = (Vec::new(), Vec::new());
            for window in own.windows() {
                if let Some(asked) = own.window(window).and_then(|part| part.new.as_mut()?.question.as_mut()) {
                    waited.push(asked.staged.clone());
                    if asked.take_due(now) {
                        due.push((window, asked.staged.clone()));
                    }
                }
            }
            let left = abandoned_questions(&open, &waited, &own.ending);
            own.ending.extend(left.iter().cloned());
            (due, left)
        };
        let did = !(due.is_empty() && left.is_empty());
        for (window, staged) in due {
            self.look_question_up(window, staged);
        }
        for staged in left {
            self.end_question(staged);
        }
        did
    }

    fn look_question_up(&mut self, window: WindowId, staged: StagedPromptRef) {
        let host = Arc::clone(self.automation.shared());
        let lost = staged.clone();
        let look = move || -> Settle<AutomationScope> {
            let answer = host.lock().unwrap_or_else(PoisonError::into_inner).answer(&staged);
            Box::new(move |own, _, _| {
                own.model_answered(window, &staged, answer);
                None
            })
        };
        let look = Job::on(LaneName::Automation, look).within(&[Scope::Account]);
        let look = look.if_lost(move |own, _, _| own.model_answered(window, &lost, Answer::Unheard));
        if self.submit(look).is_err() {
            // The lane is full. It is looked up again when that is due.
            let mut own = self.own::<AutomationScope>();
            let new = own.window(window).and_then(|part| part.new.as_mut());
            if let Some(asked) = new.and_then(|new| new.question.as_mut()) {
                asked.is_looked_up = false;
            }
        }
    }

    fn end_question(&mut self, staged: StagedPromptRef) {
        let (gone, kept) = (staged.clone(), staged.clone());
        let job = AutomationJob {
            settled: Box::new(move |own, _, _| {
                own.ending.retain(|ending| *ending != gone);
                None
            }),
            ..AutomationJob::unasked(move |host, ids, clock| {
                host.end_question(&staged, ids, clock);
                Ok(())
            })
        };
        let (ended, lost) = (self.automation.job(job, None), kept.clone());
        let ended = ended.if_lost(move |own, _, effects| {
            own.ending.retain(|ending| *ending != lost);
            effects.look_again(AutomationEffect::ReadBack);
        });
        if self.submit(ended).is_err() {
            self.own::<AutomationScope>().ending.retain(|ending| *ending != kept);
        }
    }
}
