//! What the engine says of messages, calls and turns besides their words: when they were, by whom, with how
//! much, and what a turn that runs is at.

use codepuppy_contracts::entities::{
    CanonicalToolId, InboxItemId, PartId, RiskClassification, ToolAuthority, ToolLocation, ToolOrigin,
};
use codepuppy_contracts::models::{EngineModelRef, ModelId, ProviderId};
use codepuppy_contracts::primitives::UtcTimestamp;
use codepuppy_contracts::session::{FailureCause, InstallCall, InstallStage, PromptDelivery, TaskState};

use super::session;
use super::timeline::{generation, live, mid, pid};
use crate::dock::{InboxEvent, QueuedPrompt};
use crate::timeline::{
    EventSeq, HistoryExecution, HistoryMessage, HistoryPart, HistorySnapshot, LiveOutcome, MessageFacts, MessageRole,
    PartContent, PartPayload, ReasoningPart, SessionTimeline, Span, StoppedPart, TextPart, TimelineEvent, TokenCount,
    TurnFacts, TurnPhase, given_part,
};
use crate::tool_display::{
    CallFacts, REDACTED, ReportedToolCall, ToolCallStatus, TrustedBindingSet, VideoPhase, VideoProgress, VideoUnit,
};
use crate::tool_result;

const fn at(millis: i64) -> UtcTimestamp {
    UtcTimestamp::from_epoch_millis(millis)
}

const fn span(began: i64, ended: i64) -> Span {
    Span { began: Some(at(began)), ended: Some(at(ended)) }
}

fn flash() -> EngineModelRef {
    EngineModelRef { provider_id: ProviderId::new("deepseek").unwrap(), model_id: ModelId::new("flash").unwrap() }
}

fn begun() -> MessageFacts {
    let agent = Some(String::from("build"));
    MessageFacts { time: Span::begun(at(1_000)), agent, model: Some(flash()), ..MessageFacts::default() }
}

fn over(ended: i64) -> MessageFacts {
    let tokens = Some(TokenCount { input: 7, ..TokenCount::default() });
    MessageFacts { time: Span::over(at(ended)), tokens, ..MessageFacts::default() }
}

fn timeline() -> SessionTimeline {
    SessionTimeline::new(session("ses_1"))
}

fn hear(timeline: &mut SessionTimeline, seq: u64, event: TimelineEvent) -> LiveOutcome {
    timeline.apply_live(live(1, seq, event), &TrustedBindingSet::default())
}

fn read(timeline: &mut SessionTimeline, seq: u64, messages: Vec<HistoryMessage>, execution: HistoryExecution) {
    let snapshot = HistorySnapshot {
        generation: generation(1),
        seq: EventSeq::new(seq),
        messages,
        execution,
        inbox: timeline.dock().queue().to_vec(),
        checkpoint: None,
        last_agent: None,
        last_model: None,
    };
    timeline.apply_history(snapshot, &TrustedBindingSet::default()).unwrap();
}

fn stored(facts: MessageFacts, parts: Vec<HistoryPart>) -> HistoryMessage {
    HistoryMessage { id: mid("msg_a"), role: MessageRole::Assistant, turn_id: None, facts, parts }
}

fn facts(timeline: &SessionTimeline) -> MessageFacts {
    timeline.message(&mid("msg_a")).unwrap().facts.clone()
}

#[test]
fn a_span_ends_after_it_began_and_begins_again_from_nothing() {
    let begun = Span::begun(at(1_000));
    assert_eq!((begun.millis(), Span::over(at(1)).millis(), Span::default().millis()), (None, None, None));
    let over = begun.then(Span::over(at(6_500)));
    assert_eq!((over, over.millis()), (span(1_000, 6_500), Some(5_500)));
    assert_eq!(over.then(Span::default()), over, "a report without times takes none away");
    assert_eq!(over.then(Span::begun(at(9_000))), Span::begun(at(9_000)));
    assert_eq!((span(9, 1).millis(), span(i64::MIN, i64::MAX).millis()), (None, None));
}

#[test]
fn what_the_provider_had_kept_counts_against_all_that_was_sent() {
    let took = TokenCount { input: 500, output: 40, reasoning: 2, cache_read: 200, cache_write: 300 };
    assert_eq!((took.total(), took.kept()), (542, Some(20)));
    assert_eq!(TokenCount { cache_read: 0, ..took }.kept(), None);
    assert_eq!(TokenCount { cache_read: 2, input: 1, ..TokenCount::default() }.kept(), Some(67));
}

#[test]
fn what_is_known_of_a_message_grows_and_an_older_history_takes_none_of_it_back() {
    let mut chat = timeline();
    let started =
        TimelineEvent::MessageStarted { message_id: mid("msg_a"), role: MessageRole::Assistant, turn_id: None };
    let known = |facts| TimelineEvent::MessageFacts { message_id: mid("msg_a"), facts };
    hear(&mut chat, 5, started);
    hear(&mut chat, 6, known(begun()));
    hear(&mut chat, 9, known(over(6_500)));
    let whole = MessageFacts { time: span(1_000, 6_500), ..over(0) };
    let whole = MessageFacts { agent: begun().agent, model: begun().model, ..whole };
    assert_eq!(facts(&chat), whole);

    // A history read while the answer was still written.
    read(&mut chat, 7, vec![stored(begun(), Vec::new())], HistoryExecution::Idle);
    assert_eq!(facts(&chat), whole);
    // One that was read later knows it better.
    let later = MessageFacts { time: span(1_000, 7_000), ..whole.clone() };
    read(&mut chat, 12, vec![stored(later.clone(), Vec::new())], HistoryExecution::Idle);
    assert_eq!(facts(&chat), later);
    // The step is tried again: it ended nowhere, and took nothing yet.
    hear(&mut chat, 13, known(MessageFacts { time: Span::begun(at(8_000)), ..begun() }));
    assert_eq!(facts(&chat), MessageFacts { time: Span::begun(at(8_000)), ..begun() });

    let gone = TimelineEvent::MessageFacts { message_id: mid("msg_x"), facts: begun() };
    assert_eq!(hear(&mut chat, 14, gone), LiveOutcome::DroppedOutOfOrder);
    assert_eq!(chat.messages().len(), 1);
}

/// Every step of a turn asks the model again. The released client told of a turn only what its last step took,
/// while the figures of the whole chat had all of them.
#[test]
fn a_turn_took_what_all_its_answers_took_and_is_told_by_the_last_of_them() {
    let wrote = |time, agent: Option<&str>, tokens: Option<TokenCount>| MessageFacts {
        time,
        agent: agent.map(str::to_owned),
        model: agent.map(|_| flash()),
        tokens,
        ..MessageFacts::default()
    };
    let took = |input, cache_read| Some(TokenCount { input, output: 10, cache_read, ..TokenCount::default() });
    let asked = |at| MessageFacts { time: Span::begun(at), ..MessageFacts::default() };
    let messages = [
        (MessageRole::User, asked(at(1_000))),
        (MessageRole::Assistant, wrote(span(1_100, 4_000), Some("plan"), took(900, 0))),
        (MessageRole::Assistant, wrote(span(4_100, 9_000), Some("build"), took(100, 1_000))),
        // It broke off: what says so was written by nobody.
        (MessageRole::Assistant, wrote(span(9_500, 9_500), None, None)),
        (MessageRole::User, asked(at(20_000))),
        (MessageRole::Assistant, wrote(Span::begun(at(20_100)), Some("build"), None)),
        (MessageRole::User, MessageFacts::default()),
    ];
    let id = |number: usize| mid(&format!("msg_{number}"));
    let messages = messages.into_iter().enumerate();
    let messages =
        messages.map(|(number, (role, facts))| HistoryMessage { id: id(number), role, ..stored(facts, Vec::new()) });
    let mut chat = timeline();
    read(&mut chat, 1, messages.collect(), HistoryExecution::Idle);

    let first = chat.turn_facts(&id(0));
    assert_eq!((first.time, first.time.millis()), (span(1_000, 9_500), Some(8_500)));
    assert_eq!((first.agent.as_deref(), first.model), (Some("build"), Some(flash())));
    let all = TokenCount { input: 1_000, output: 20, cache_read: 1_000, ..TokenCount::default() };
    assert_eq!((first.tokens, all.kept()), (Some(all), Some(50)));
    let time = Span::begun(at(20_000));
    let second = TurnFacts { time, agent: Some(text("build")), model: Some(flash()), ..TurnFacts::default() };
    assert_eq!(chat.turn_facts(&id(4)), second, "it goes on");
    assert_eq!(chat.turn_facts(&id(6)), TurnFacts::default());
    // From within a turn nobody knows when it was asked.
    let rest = chat.turn_facts(&id(2));
    assert_eq!((rest.time.began, rest.tokens), (None, took(100, 1_000)));
}

/// The files of a turn are those its calls say they made, call by call; those of a stranger are none.
#[test]
fn a_turn_tells_the_files_its_calls_made_in_their_order() {
    let made = |origin, files: &[&str]| {
        let files = files.iter().map(|file| text(file)).collect();
        call(origin, ToolCallStatus::Completed, CallFacts { made: Some(Box::new(files)), ..CallFacts::default() })
    };
    let answers = [
        (MessageRole::User, Vec::new()),
        (MessageRole::Assistant, vec![made(ToolOrigin::Builtin, &["a.md", "b.md"]), made(ToolOrigin::Mcp, &["x.md"])]),
        (MessageRole::Assistant, vec![made(ToolOrigin::Builtin, &["c.md"])]),
        (MessageRole::User, Vec::new()),
        (MessageRole::Assistant, vec![made(ToolOrigin::Builtin, &["d.md"])]),
    ];
    let id = |number: usize| mid(&format!("msg_{number}"));
    let messages = answers.into_iter().enumerate().map(|(number, (role, parts))| {
        let part = |(at, payload)| HistoryPart { id: pid(&format!("prt_{number}_{at}")), payload };
        let stored = stored(MessageFacts::default(), parts.into_iter().enumerate().map(part).collect());
        HistoryMessage { id: id(number), role, ..stored }
    });
    let mut chat = timeline();
    read(&mut chat, 1, messages.collect(), HistoryExecution::Idle);
    assert_eq!(chat.turn_facts(&id(0)).made, ["a.md", "b.md", "c.md"]);
    assert_eq!(chat.turn_facts(&id(3)).made, ["d.md"]);
}

fn text(text: &str) -> String {
    text.to_owned()
}

#[test]
fn a_thought_keeps_when_it_began() {
    let mut chat = timeline();
    let thought = |summary: &str, time| TimelineEvent::PartUpserted {
        message_id: mid("msg_a"),
        part_id: pid("prt_0"),
        part: PartPayload::Reasoning(ReasoningPart { summary: summary.to_owned(), time }),
    };
    hear(&mut chat, 1, thought("", Span::begun(at(2_000))));
    let delta = String::from("想");
    hear(&mut chat, 2, TimelineEvent::TextDelta { message_id: mid("msg_a"), part_id: pid("prt_0"), delta });
    hear(&mut chat, 3, thought("想好了", Span::over(at(5_000))));
    let PartContent::Reasoning(shown) = &chat.message(&mid("msg_a")).unwrap().parts[0].content else { panic!() };
    assert_eq!((shown.summary.as_str(), shown.time), ("想好了", span(2_000, 5_000)));
}

/// A call of `origin` that says what it is for and why it failed.
fn call(origin: ToolOrigin, status: ToolCallStatus, facts: CallFacts) -> PartPayload {
    PartPayload::ToolCall(Box::new(ReportedToolCall {
        canonical_id: CanonicalToolId::new("builtin::shell").unwrap(),
        origin,
        claimed_authority: ToolAuthority::NotAsserted,
        location: ToolLocation::Local,
        risk: RiskClassification::Mid,
        status,
        title: String::from("shell"),
        summary: String::from("ls"),
        facts,
    }))
}

fn install(name: &str) -> InstallCall {
    let source = Some(String::from("catalog"));
    let (request, package, stage) = (None, None, InstallStage::Submitted);
    InstallCall { name: String::from(name), source, request, package, is_for_project: false, stage }
}

#[test]
fn a_call_says_when_it_was_what_for_and_why_it_failed_and_a_strangers_only_when() {
    let said = CallFacts {
        time: span(1_000, 13_000),
        purpose: Some("列出文件 token=abc123".into()),
        error: Some(Box::new(crate::tool_result::error("no such file\nsk-0123456789"))),
        cause: Some(Box::new(FailureCause::BrokeOff)),
        result: Some(Box::new(crate::tool_result::wrote("a.txt", Some(0)))),
        made: Some(Box::new(vec![String::from("a.txt")])),
        file: Some(Box::new(String::from("Q1  plan.md"))),
        install: Some(Box::new(install("GitHub token=abc123"))),
        subagent: Some(Box::new(crate::tool_display::SubagentFacts {
            work_model: Some(crate::tool_display::WorkModel {
                model: codepuppy_contracts::models::EngineModelRef {
                    provider_id: codepuppy_contracts::models::ProviderId::new("anthropic").unwrap(),
                    model_id: codepuppy_contracts::models::ModelId::new("claude-sonnet-4").unwrap(),
                },
                instead_of: None,
            }),
            child_session: Some(codepuppy_contracts::entities::SessionId::new("ses_child").unwrap()),
        })),
        connector_calls: Some(Box::new(vec![codepuppy_contracts::entities::ConnectorCallRef {
            call_id: String::from("call_1"),
            connector: String::from("飞书"),
            tool: String::from("draw"),
            view: None,
        }])),
        failed_connectors: Some(Box::new(vec![String::from("feishu")])),
        readings: None,
        picture: None,
        video: Some(Box::new(VideoProgress {
            phase: VideoPhase::Uploading,
            done: 1,
            total: Some(2),
            unit: VideoUnit::Bytes,
        })),
    };
    let reports = [
        (ToolCallStatus::Running, CallFacts { time: Span::begun(at(1_000)), ..CallFacts::default() }),
        (ToolCallStatus::Error, said.clone()),
        // What arrives late says nothing of a call that is over.
        (ToolCallStatus::Running, CallFacts::default()),
    ];
    let shown = |origin, reports: &[(ToolCallStatus, CallFacts)]| {
        let mut chat = timeline();
        for (seq, (status, facts)) in (1..).zip(reports.iter().cloned()) {
            let part = call(origin, status, facts);
            hear(
                &mut chat,
                seq,
                TimelineEvent::PartUpserted { message_id: mid("msg_a"), part_id: pid("tool:1"), part },
            );
        }
        let PartContent::ToolCall(call) = &chat.message(&mid("msg_a")).unwrap().parts[0].content else { panic!() };
        (call.display.summary.clone(), call.display.facts.clone())
    };
    let (about, facts) = shown(ToolOrigin::Builtin, &reports);
    assert_eq!(
        (about.as_str(), facts.time),
        ("ls", span(1_000, 13_000)),
        "a call that failed is still about something"
    );
    assert_eq!(facts.purpose, Some(format!("列出文件 token={REDACTED}").into()));
    assert_eq!(facts.error, Some(Box::new(format!("no such file\nsk-{REDACTED}").as_str().into())));
    assert_eq!((facts.cause, facts.result), (said.cause.clone(), said.result.clone()));
    assert_eq!((facts.subagent, facts.video), (said.subagent.clone(), said.video.clone()));
    assert_eq!(facts.file, said.file, "to the letter: it is opened by that");
    assert_eq!(facts.install, Some(Box::new(install(&format!("GitHub token={REDACTED}")))));
    // Which calls they were is said of a stranger too: what goes on after one is told by that, and whom to sign in to
    // after one that failed.
    let CallFacts { connector_calls, failed_connectors, .. } = said;
    let time = span(1_000, 13_000);
    let nothing_else = CallFacts { time, connector_calls, failed_connectors, ..CallFacts::default() };
    // Whether it is the first report that says all of it or a later one.
    for reports in [&reports[..], &reports[1..2]] {
        let (about, facts) = shown(ToolOrigin::Mcp, reports);
        assert_eq!((about.as_str(), &facts), ("", &nothing_else));
    }
}

#[test]
fn a_turn_says_what_it_is_at_until_it_is_over() {
    let phase = |phase, since| TimelineEvent::PhaseChanged { phase, since: at(since) };
    let now = |chat: &SessionTimeline| chat.phase().map(|(phase, since)| (phase.clone(), since.epoch_millis()));
    let inbox = TimelineEvent::Inbox;
    let item = |id: &str| InboxItemId::new(id).unwrap();
    let waiting = |id: &str| QueuedPrompt {
        id: item(id),
        text: String::from("?"),
        files: Vec::new(),
        delivery: PromptDelivery::Queue,
    };
    // Its turn began before anybody listened: the history says that it runs.
    let mut chat = timeline();
    hear(&mut chat, 1, phase(TurnPhase::Writes, 1));
    assert_eq!(now(&chat), None, "nothing runs, for all that is known");
    read(&mut chat, 2, Vec::new(), HistoryExecution::Running { turn_id: None });
    assert_eq!(now(&chat), Some((TurnPhase::Writes, 1)));

    // A message that is taken back before anything was done for it leaves nothing behind.
    let mut chat = timeline();
    hear(&mut chat, 2, inbox(InboxEvent::Enqueued { item: waiting("in_1") }));
    hear(&mut chat, 3, phase(TurnPhase::Admitted, 10));
    assert_eq!(now(&chat), Some((TurnPhase::Admitted, 10)));
    hear(&mut chat, 4, inbox(InboxEvent::Cancelled { id: item("in_1") }));
    assert_eq!(now(&chat), None);

    hear(&mut chat, 5, inbox(InboxEvent::Enqueued { item: waiting("in_2") }));
    hear(&mut chat, 6, phase(TurnPhase::Admitted, 20));
    hear(&mut chat, 7, TimelineEvent::ExecutionStarted { turn_id: None });
    hear(&mut chat, 8, inbox(InboxEvent::Delivered { id: item("in_2") }));
    assert_eq!(now(&chat), Some((TurnPhase::Admitted, 20)), "until the engine says what it does");
    hear(&mut chat, 9, phase(TurnPhase::UsesTool, 30));
    assert_eq!(hear(&mut chat, 10, phase(TurnPhase::Admitted, 31)), LiveOutcome::DroppedOutOfOrder, "it waits behind");
    assert_eq!(now(&chat), Some((TurnPhase::UsesTool, 30)));

    // The history is read again while it goes on, and then the stream is lost for a while.
    read(&mut chat, 11, Vec::new(), HistoryExecution::Running { turn_id: None });
    assert_eq!(now(&chat), Some((TurnPhase::UsesTool, 30)));
    chat.disconnect();
    assert_eq!(now(&chat), None, "nobody knows");
    read(&mut chat, 12, Vec::new(), HistoryExecution::Running { turn_id: None });
    assert_eq!(now(&chat), None);
    let retries = TurnPhase::Retries { attempt: 2, cause: Some(FailureCause::BrokeOff) };
    hear(&mut chat, 13, phase(retries.clone(), 40));
    assert_eq!(now(&chat), Some((retries, 40)));

    hear(&mut chat, 16, TimelineEvent::ExecutionInterrupted);
    assert_eq!(now(&chat), None);
    assert_eq!(hear(&mut chat, 15, phase(TurnPhase::Writes, 50)), LiveOutcome::DroppedOutOfOrder);
    hear(&mut chat, 17, TimelineEvent::ExecutionStarted { turn_id: None });
    assert_eq!(now(&chat), None, "nothing of the turn before holds for this one");
}

/// Nothing runs in a chat whose turn was cut off, so what the user sends to it is about to run, as in one that rests.
#[test]
fn a_chat_that_was_cut_off_says_what_its_next_message_is_at() {
    let phase = |phase, since| TimelineEvent::PhaseChanged { phase, since: at(since) };
    let now = |chat: &SessionTimeline| chat.phase().map(|(phase, since)| (phase.clone(), since.epoch_millis()));
    let id = || InboxItemId::new("in_1").unwrap();
    let mut chat = timeline();
    hear(&mut chat, 1, TimelineEvent::ExecutionStarted { turn_id: None });
    hear(&mut chat, 2, phase(TurnPhase::Writes, 1));
    hear(&mut chat, 3, TimelineEvent::ExecutionCutOff);
    assert_eq!(now(&chat), None, "nobody writes any more");
    let item = QueuedPrompt { id: id(), text: String::from("?"), files: Vec::new(), delivery: PromptDelivery::Queue };
    hear(&mut chat, 4, TimelineEvent::Inbox(InboxEvent::Enqueued { item }));
    hear(&mut chat, 5, phase(TurnPhase::Admitted, 10));
    assert_eq!(now(&chat), Some((TurnPhase::Admitted, 10)));
    hear(&mut chat, 6, TimelineEvent::Inbox(InboxEvent::Cancelled { id: id() }));
    assert_eq!(now(&chat), None, "it was taken back");
}

/// By whom an answer was stopped is only told as it happens. Reading the history again does not forget it.
#[test]
fn that_the_user_stopped_it_outlives_what_is_read_later() {
    let stopped = |by_user| PartPayload::Stopped(StoppedPart { by_user });
    let part = |by_user| HistoryPart { id: pid("msg_b:error"), payload: stopped(by_user) };
    let stored = || {
        let (time, turn_id) = (begun(), None);
        vec![HistoryMessage {
            id: mid("msg_b"),
            role: MessageRole::Assistant,
            turn_id,
            facts: time,
            parts: vec![part(false)],
        }]
    };
    let by_user = |chat: &SessionTimeline| chat.message(&mid("msg_b")).unwrap().parts[0].content.clone();
    let upsert = |by_user| TimelineEvent::PartUpserted {
        message_id: mid("msg_b"),
        part_id: pid("msg_b:error"),
        part: stopped(by_user),
    };
    let mut chat = timeline();
    hear(&mut chat, 1, upsert(false));
    assert_eq!(by_user(&chat), PartContent::Stopped(StoppedPart { by_user: false }));
    hear(&mut chat, 2, upsert(true));
    hear(&mut chat, 3, upsert(false));
    read(&mut chat, 4, stored(), HistoryExecution::Idle);
    assert_eq!(by_user(&chat), PartContent::Stopped(StoppedPart { by_user: true }));
}

/// The call by which the assistant writes `tasks` down.
fn list(tasks: &[(&str, TaskState)]) -> PartPayload {
    let result = Some(Box::new(tool_result::tasks(tasks.iter().copied())));
    call(ToolOrigin::Builtin, ToolCallStatus::Completed, CallFacts { result, ..CallFacts::default() })
}

/// The rule of `todoDockVisible` of the released client: the last list counts, while the assistant is at work and has
/// something left to do.
#[test]
fn the_tasks_at_hand_are_those_of_the_last_list_while_there_is_something_to_do() {
    let says = |part: &str, payload| TimelineEvent::PartUpserted {
        message_id: mid("msg_b"),
        part_id: pid(part),
        part: payload,
    };
    let words = |chat: &SessionTimeline| {
        chat.tasks_at_hand().map(|tasks| tasks.iter().map(|task| task.words.clone()).collect::<Vec<_>>())
    };
    let mut chat = timeline();
    hear(&mut chat, 1, TimelineEvent::ExecutionStarted { turn_id: None });
    assert_eq!(words(&chat), None);
    hear(
        &mut chat,
        2,
        says("one", list(&[("a", TaskState::Now), ("key sk-abcdefghijklmnopqrstuvwxyz0123", TaskState::Waits)])),
    );
    let shown = words(&chat).unwrap();
    assert!(shown[0] == "a" && shown[1].contains(REDACTED), "{shown:?}");
    hear(&mut chat, 3, says("two", list(&[("a", TaskState::Done), ("c", TaskState::Now)])));
    assert_eq!(words(&chat), Some(vec![String::from("a"), String::from("c")]));
    let mut resting = chat.clone();
    hear(&mut resting, 4, TimelineEvent::ExecutionInterrupted);
    assert_eq!(words(&resting), None, "nobody is at it");
    hear(&mut chat, 4, says("three", list(&[("a", TaskState::Done), ("c", TaskState::Dropped)])));
    assert_eq!(words(&chat), None, "it is through with them");
}

/// Every frame asks for them, so that must not cost more in a long chat: neither where no list was ever written, nor
/// where the only one is far above.
#[test]
fn the_tasks_at_hand_are_known_without_a_walk_through_the_history() {
    for count in [160, 1_600, 16_000] {
        for first in [None, Some(list(&[("a", TaskState::Now)]))] {
            let is_written = first.is_some();
            let said = |number| {
                let words = PartPayload::Text(TextPart { text: String::from("said") });
                let payload = first.clone().filter(|_| number == 0).unwrap_or(words);
                HistoryMessage {
                    id: mid(&format!("msg_{number:06}")),
                    role: MessageRole::Assistant,
                    turn_id: None,
                    facts: MessageFacts::default(),
                    parts: vec![HistoryPart { id: pid(&format!("prt_{number:06}")), payload }],
                }
            };
            let mut chat = timeline();
            read(&mut chat, 1, (0..count).map(said).collect(), HistoryExecution::Running { turn_id: None });
            let before = chat.visits();
            assert_eq!(chat.tasks_at_hand().map(<[_]>::len), is_written.then_some(1));
            assert!(chat.visits() - before <= 4, "{count} messages, {is_written}: {}", chat.visits() - before);
        }
    }
}

/// The last list is the one that stands last in the chat, whatever happens to it: an earlier one that is told again
/// stays an earlier one, and one that is taken out gives way to the one before it.
#[test]
fn the_list_before_counts_again_once_the_last_one_is_taken_out() {
    let words = |chat: &SessionTimeline| Some(chat.tasks_at_hand()?.first()?.words.clone());
    let writes = |message: &str, part: &str, tasks: &str| TimelineEvent::PartUpserted {
        message_id: mid(message),
        part_id: pid(part),
        part: list(&[(tasks, TaskState::Now)]),
    };
    let mut chat = timeline();
    hear(&mut chat, 1, TimelineEvent::ExecutionStarted { turn_id: None });
    for (seq, message, part, tasks) in
        [(2, "msg_a", "one", "a"), (3, "msg_b", "two", "b"), (4, "msg_b", "three", "c"), (5, "msg_c", "four", "d")]
    {
        hear(&mut chat, seq, writes(message, part, tasks));
        assert_eq!(words(&chat).as_deref(), Some(tasks));
    }
    hear(&mut chat, 6, writes("msg_a", "one", "a again"));
    assert_eq!(words(&chat).as_deref(), Some("d"), "an earlier one was told again");
    let mut cut = chat.clone();
    hear(&mut cut, 7, TimelineEvent::HistoryCut { message_id: mid("msg_b") });
    assert_eq!(words(&cut).as_deref(), Some("a again"));

    hear(&mut chat, 7, TimelineEvent::MessageRemoved { message_id: mid("msg_c") });
    assert_eq!(words(&chat).as_deref(), Some("c"));
    hear(&mut chat, 8, TimelineEvent::PartRemoved { message_id: mid("msg_b"), part_id: pid("three") });
    assert_eq!(words(&chat).as_deref(), Some("b"));
    // The ones after a message that is taken out move up.
    hear(&mut chat, 9, TimelineEvent::MessageRemoved { message_id: mid("msg_a") });
    assert_eq!(words(&chat).as_deref(), Some("b"));
    hear(&mut chat, 10, TimelineEvent::PartRemoved { message_id: mid("msg_b"), part_id: pid("two") });
    assert_eq!(words(&chat), None);
}

/// The page names a file by the call and by where it stands in the answer. One of a tool nobody vouches for is not there.
#[test]
fn a_file_a_call_gave_is_found_by_its_part_in_the_message() {
    let gave = |origin, seq, part: &str| {
        let result = tool_result::files_given([(1, "image/png", Some("/work/chart.png")), (3, "image/png", None)]);
        let facts = CallFacts { result: result.map(Box::new), ..CallFacts::default() };
        let part = (pid(part), call(origin, ToolCallStatus::Completed, facts));
        (seq, TimelineEvent::PartUpserted { message_id: mid("msg_a"), part_id: part.0, part: part.1 })
    };
    let mut chat = timeline();
    for (seq, event) in [gave(ToolOrigin::Builtin, 1, "tool:one"), gave(ToolOrigin::Mcp, 2, "tool:two")] {
        hear(&mut chat, seq, event);
    }
    let found = |part: &PartId| {
        let (call, file) = chat.given(&mid("msg_a"), part)?;
        Some((call.as_str().to_owned(), file.index, file.name.clone()))
    };
    let part = |call: &str, index| given_part(&pid(call), index).unwrap();
    assert_eq!(found(&part("tool:one", 1)), Some((String::from("tool:one"), 1, String::from("chart.png"))));
    assert_eq!(found(&part("tool:one", 3)), Some((String::from("tool:one"), 3, String::from("image/png"))));
    for part in [part("tool:one", 0), part("tool:two", 1), pid("tool:one")] {
        assert_eq!(found(&part), None, "{part}");
    }
    assert_eq!(chat.given(&mid("msg_b"), &part("tool:one", 1)), None);
}
