//! Has a model read when a new automation runs, when no phrase known here says it and the user asks for it. What
//! it says only fills in the page: the user looks at it and makes the automation. The question has a session of
//! its own that no list shows, and ends with the page or the sentence it was asked for.

use std::time::Duration;

use codepuppy_automation::{Plan, Question, ScheduleSpec};
use codepuppy_contracts::entities::StagedPromptRef;
use codepuppy_contracts::runtime::{ActivationPolicy, ActivationReason};
use serde_json::Value;

use super::automation_host::Answer;
use super::page::{Asked, ModelSaid, with_own};
use super::*;

/// How often a question is looked up.
const LOOK_EVERY: Duration = Duration::from_secs(1);
/// How long nobody has to say how it goes before it has failed.
const SILENT_FOR: Duration = Duration::from_secs(30);
const NAME_CHARS: usize = 32;

/// What the model is told before the sentence, as the released client does (`automation-llm.ts`).
const INSTRUCTION: &str = r#"你是一个定时任务解析器。把用户的一句话拆成 JSON(只输出 JSON,不要任何其它文字/代码块围栏):
{"name":"<8字内任务名>","schedule":{"kind":"cron","expr":"<5字段 cron(分 时 日 月 周)>"} 或 {"kind":"interval","everyMinutes":<数字,≥1>},"prompt":"<给执行 agent 的任务指令,保留用户意图,不含时间信息>"}
规则:能用 cron 表达就用 cron;模糊时间取合理值(如「饭点前」= 11:30);解析不出周期就输出 {"error":"<一句原因>"}。
用户输入:"#;

/// What `answer` says, whatever stands around it; `None` for one that names no automation.
fn read(answer: &str) -> Option<ModelSaid> {
    let block = answer.get(answer.find('{')?..=answer.rfind('}')?)?;
    let said: Value = serde_json::from_str(block).ok()?;
    let line = |member: &str| Some(said.get(member)?.as_str()?.trim()).filter(|text| !text.is_empty());
    let schedule = said.get("schedule")?;
    let schedule = match schedule.get("kind")?.as_str()? {
        "cron" => ScheduleSpec::cron(schedule.get("expr")?.as_str()?.trim()).ok()?,
        "interval" => {
            let every_minutes = u32::try_from(schedule.get("everyMinutes")?.as_u64()?).ok()?;
            ScheduleSpec::Interval { every_minutes }
        }
        _ => return None,
    };
    schedule.validate().ok()?;
    let name = line("name")?.chars().take(NAME_CHARS).collect();
    Some(ModelSaid { name, prompt: line("prompt")?.to_owned(), schedule })
}

fn is_over(now: MonotonicInstant, since: MonotonicInstant, pause: Duration) -> bool {
    u128::from(now.saturating_elapsed_since(since)) >= pause.as_nanos()
}

impl Own<'_, AutomationScope> {
    /// The model said nothing of use for the new automation of `window`.
    fn no_model(&mut self, window: WindowId, why: Message) {
        if let Some(new) = self.window(window).and_then(|part| part.new.as_mut()) {
            new.failure = Some(why.into());
        }
    }

    /// What became of the question `staged` that `window` waits for.
    fn model_answered(&mut self, window: WindowId, staged: &StagedPromptRef, answer: Answer) {
        let now = self.clock.monotonic();
        let Some(new) = self.window(window).and_then(|part| part.new.as_mut()) else { return };
        let Some(asked) = new.question.as_mut().filter(|asked| asked.staged == *staged) else { return };
        (asked.is_looked_up, asked.looked) = (false, now);
        let said = match answer {
            Answer::Pending => {
                asked.heard = now;
                return;
            }
            Answer::Unheard if !is_over(now, asked.heard, SILENT_FOR) => return,
            Answer::Said(text) => read(&text).ok_or(Message::AutomationModelSaysNothing),
            Answer::Blocked => Err(Message::AutomationModelBlocked),
            Answer::Failed | Answer::Unheard => Err(Message::AutomationModelUnavailable),
        };
        new.question = None;
        match said {
            Ok(said) => {
                new.plan = with_own(Plan::of(&said.schedule), &new.plan, &new.chosen);
                new.model = Some((new.sentence.clone(), said));
            }
            Err(why) => new.failure = Some(why.into()),
        }
    }
}

impl HostCore {
    /// Has a model read the sentence of the new automation of `window`.
    pub(super) fn ask_model_when(&mut self, window: WindowId) -> Result<(), HostError> {
        let state = self.windows.get(&window).ok_or(HostError::UnknownWindow)?;
        let Some(new) = state.parts.automation().new.clone() else { return Ok(()) };
        if new.question.is_some() || new.sentence.trim().is_empty() {
            return Ok(());
        }
        let failure = (!self.text_passes(&new.sentence)).then_some(Message::AutomationModelBlocked);
        self.on_automation_page(window, |part| part.new_task().failure = failure.map(Into::into));
        if failure.is_some() {
            return Ok(());
        }
        let staged = self.mint_question().map_err(|_| HostError::RandomSource)?;
        let question = Question {
            staged: staged.clone(),
            workspace_directory: new.project.or_else(|| self.chat_folder(window).cloned()),
            model: self.automation_model(),
            text: format!("{INSTRUCTION}{}", new.sentence),
        };
        let sentence = new.sentence;
        if !self.begins(window, &Press::Ask)? {
            return Ok(());
        }
        self.on_automation_page(window, |part| part.new_task().chosen.clear());
        let job = AutomationJob {
            window: Some(window),
            press: Some(Press::Ask),
            change: Box::new(move |host, ids, clock| host.ask(&question, ids, clock)),
            settled: Box::new(move |own, _, result| {
                let now = own.clock.monotonic();
                if result.is_err() {
                    own.no_model(window, Message::AutomationModelUnavailable);
                } else if let Some(new) = own.window(window).and_then(|part| part.new.as_mut())
                    && new.sentence == sentence
                {
                    new.question = Some(Asked { staged, looked: now, heard: now, is_looked_up: false });
                }
                None
            }),
        };
        let ask = EngineAsk::Start(ActivationPolicy::OnDemand, ActivationReason::UserAction);
        let begun = self.automation_engine_job(job, ask);
        self.has_begun(window, &Press::Ask, begun)
    }

    fn mint_question(&self) -> Result<StagedPromptRef, codepuppy_contracts::entities::IdError> {
        let ids = self.kernel.ids.as_ref();
        Ok(StagedPromptRef {
            run_id: AutomationRunId::new(format!("ask_{}", ids.mint_request_id()?.as_str()))?,
            session_id: ids.mint_session_id()?,
            message_id: ids.mint_message_id()?,
        })
    }

    /// Looks up the questions a window waits for, and ends those nobody waits for any more. Returns whether it
    /// did.
    pub(super) fn follow_questions(&mut self) -> bool {
        let open = self.automations().questions().to_vec();
        if open.is_empty() {
            return false;
        }
        let now = self.kernel.clock.monotonic();
        let mut waited = Vec::new();
        let mut due = Vec::new();
        let mut own = self.own::<AutomationScope>();
        for window in own.windows() {
            let new = own.window(window).and_then(|part| part.new.as_mut());
            let Some(asked) = new.and_then(|new| new.question.as_mut()) else { continue };
            waited.push(asked.staged.clone());
            if !asked.is_looked_up && is_over(now, asked.looked, LOOK_EVERY) {
                asked.is_looked_up = true;
                due.push((window, asked.staged.clone()));
            }
        }
        let left: Vec<_> =
            open.into_iter().filter(|staged| !waited.contains(staged) && !own.ending.contains(staged)).collect();
        own.ending.extend(left.iter().cloned());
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
        let look = Job::on(LaneName::Automation, look).within(&[]);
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
