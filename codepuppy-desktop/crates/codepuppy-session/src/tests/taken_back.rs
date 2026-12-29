//! The user goes on writing a message that waits: it is in the composer once nobody else has it, and in one place only.

use std::collections::BTreeMap;

use codepuppy_contracts::entities::{EngineGeneration, InboxItemId};
use codepuppy_contracts::models::{PreflightBlockReason, SendBlockReason};
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_contracts::ports::{IdMintPort, SequentialIdMint, TimestampedIdMint};
use codepuppy_contracts::primitives::Sha256Digest;
use codepuppy_contracts::session::{ChangeSide, CommentedLine, PromptDelivery, PromptPartSnapshotV1};

use super::timeline::live;
use super::*;
use crate::composer::SentCommand;
use crate::dock::{InboxEvent, QueuedPrompt};
use crate::media_prefetch::{PrefetchKey, TranscriptPrefetchState};
use crate::outgoing::{LiveEngine, OutgoingStep, OutgoingWish, OutgoingWorld, QueuedProbe, StepOutcome};
use crate::service::{PromptReceipt, SessionService};
use crate::timeline::{AttachmentPart, EventSeq, HistoryExecution, HistorySnapshot, MessageRole, TimelineEvent};
use crate::{AttachmentRef, Command, Draft, TakenOut, ToTakeOut, UnsentTexts, WaitsThere, plan_outgoing_steps};

/// The first engine of the chat `ses_1`, and the one after it.
const ON: EngineGeneration = EngineGeneration::new(1);
const NEXT: EngineGeneration = EngineGeneration::new(2);

/// The engine of the chat `ses_1`: what waits in its queue by its ids, what it was at, and the order of what it heard.
struct Engine {
    on: EngineGeneration,
    queue: BTreeMap<String, String>,
    chat: Vec<String>,
    let_go: Vec<String>,
    told: Vec<(String, String)>,
    events: u64,
}

impl Default for Engine {
    fn default() -> Self {
        let (queue, chat, let_go, told) = Default::default();
        Self { on: ON, queue, chat, let_go, told, events: 0 }
    }
}

/// What the application does next, by itself, with `on` running or none.
fn steps(sessions: &SessionService, on: Option<EngineGeneration>) -> Vec<OutgoingStep> {
    let world = OutgoingWorld {
        now_ms: u64::MAX - 1,
        current_engine: on.map(|generation| LiveEngine { generation, fence_taken_back: false }),
        engines: &sessions.snapshot().engines,
        may_start: Some(on.is_some()),
        blocked_by_call: &|_, _| false,
    };
    plan_outgoing_steps(&sessions.snapshot().outgoing, &world)
}

impl Engine {
    fn says(&mut self, sessions: &mut SessionService, event: TimelineEvent) {
        self.events += 1;
        sessions.apply_live_event(session("ses_1"), live(self.on.get(), self.events, event));
    }

    /// What waits in it, in the words of its reports.
    fn inbox(&self) -> Vec<QueuedPrompt> {
        let queued = |(id, text): (&String, &String)| {
            let id = InboxItemId::new(id.as_str()).unwrap();
            QueuedPrompt { id, text: text.clone(), files: Vec::new(), delivery: PromptDelivery::Queue }
        };
        self.queue.iter().map(queued).collect()
    }

    /// `id` waits in its queue from now on and says `text` there.
    fn takes_in(&mut self, sessions: &mut SessionService, id: &str, text: &str) -> InboxItemId {
        let item = InboxItemId::new(id).unwrap();
        self.queue.insert(id.to_owned(), text.to_owned());
        let queued = QueuedPrompt {
            id: item.clone(),
            text: text.to_owned(),
            files: Vec::new(),
            delivery: PromptDelivery::Queue,
        };
        self.says(sessions, TimelineEvent::Inbox(InboxEvent::Enqueued { item: queued }));
        item
    }

    /// It is at `item` now.
    fn is_at(&mut self, sessions: &mut SessionService, item: &InboxItemId) {
        self.queue.remove(item.as_str()).unwrap();
        self.chat.push(item.as_str().to_owned());
        self.says(sessions, TimelineEvent::Inbox(InboxEvent::Delivered { id: item.clone() }));
        let message_id = MessageId::new(item.as_str()).unwrap();
        self.says(sessions, TimelineEvent::MessageStarted { message_id, role: MessageRole::User, turn_id: None });
    }

    /// The steps the application takes by itself until there is none left, with this engine running.
    fn goes_on(&mut self, sessions: &mut SessionService) {
        for _ in 0..40 {
            // What stands on the disk as it is takes no step.
            let Some(step) = self.is_asked(sessions) else { return };
            self.answers(sessions, &step);
        }
        panic!("it does not come to an end");
    }

    /// The next step has begun, and this engine did not answer to it yet.
    fn is_asked(&self, sessions: &mut SessionService) -> Option<OutgoingStep> {
        let step = steps(sessions, Some(self.on)).into_iter().next()?;
        sessions.begin_outgoing_step(&step);
        Some(step)
    }

    fn answers(&mut self, sessions: &mut SessionService, step: &OutgoingStep) {
        let on = self.on;
        match step {
            OutgoingStep::Withdraw { id, item, .. } => {
                if self.queue.remove(item.as_str()).is_some() {
                    self.let_go.push(item.as_str().to_owned());
                    self.says(sessions, TimelineEvent::Inbox(InboxEvent::Cancelled { id: item.clone() }));
                }
                sessions.settle_outgoing_withdraw(id, on, Ok(()), 0);
            }
            OutgoingStep::Ask { id, .. } => {
                let probe = match (self.queue.contains_key(id.as_str()), self.chat.iter().any(|at| at == id.as_str())) {
                    (true, _) => QueuedProbe::StillQueued,
                    (_, true) => QueuedProbe::Delivered,
                    _ => QueuedProbe::Absent,
                };
                sessions.settle_outgoing_ask(id, on, probe, false, 0);
            }
            OutgoingStep::TakeOut { chat, engine } => {
                let ToTakeOut { messages, looks } = sessions.snapshot().left_in(chat);
                let gone: Vec<_> = messages.into_iter().collect();
                let had = gone.iter().filter(|id| self.queue.remove(id.as_str()).is_some());
                self.let_go.extend(had.map(ToString::to_string));
                let said = |(id, text): (&String, &String)| QueuedPrompt {
                    id: InboxItemId::new(id.as_str()).unwrap(),
                    text: text.clone(),
                    files: Vec::new(),
                    delivery: PromptDelivery::Queue,
                };
                let waits = self.queue.iter().filter(|_| looks).map(|of| WaitsThere::Said(said(of))).collect();
                let taken = TakenOut { gone, waits, has_looked: looks, is_all: true, ..TakenOut::default() };
                let (chat, engine) = (chat.clone(), *engine);
                sessions.settle_step_outcome(StepOutcome::TakenOut { chat, engine, taken }, 0);
                sessions.keep_drafts();
                let kept = sessions.snapshot().unsent.clone();
                sessions.unsent_is_kept(Some(&kept));
            }
            OutgoingStep::Save { id, for_engine } => sessions.settle_outgoing_save(id, *for_engine, true, 0),
            OutgoingStep::Send { id, .. } => {
                let sent = sessions.snapshot().outgoing[id].submission.clone();
                self.told.push((id.as_str().to_owned(), sent.text.clone()));
                sessions.end_outgoing_send(id, Some(on), PromptAdmission::Admitted.into(), true);
                self.takes_in(sessions, id.as_str(), &sent.text);
            }
            _ => {}
        }
    }

    /// What is written in the composer of `chat` is sent and waits in the queue. Returns it with its text and its files.
    fn gets(&mut self, sessions: &mut SessionService, ids: &dyn IdMintPort, chat: &DraftKey) -> InboxItemId {
        sends(sessions, ids, chat);
        self.goes_on(sessions);
        let (id, _) = self.told.last().unwrap().clone();
        InboxItemId::new(id).unwrap()
    }
}

fn sends(sessions: &mut SessionService, ids: &dyn IdMintPort, chat: &DraftKey) -> MessageId {
    sessions.prepare_outgoing_submission(chat, (None, None, true), dir(), PromptDelivery::Queue, ids, &[]).unwrap()
}

fn writes(sessions: &mut SessionService, chat: &DraftKey, text: &str) {
    sessions.apply(Command::EditDraft { key: chat.clone(), text: text.to_owned() }).unwrap();
}

fn attaches(sessions: &mut SessionService, chat: &DraftKey, url: &str) {
    let attachment = AttachmentRef { mime: String::new(), url: url.to_owned(), filename: None };
    sessions.apply(Command::AttachToDraft { key: chat.clone(), attachment, content: None }).unwrap();
}

fn remarks(sessions: &mut SessionService, chat: &DraftKey, note: &str) {
    let line = CommentedLine {
        path: String::from("a.ts"),
        side: ChangeSide::New,
        line: 3,
        is_changed: true,
        text: String::from("let a = 1"),
        excerpt: None,
        turn: MessageId::new("msg_turn").unwrap(),
        patch: Sha256Digest::hash_bytes(b"patch"),
    };
    sessions.comment(chat, line, note.to_owned());
}

/// The text, the files and the comments in the composer of `chat`.
fn has(sessions: &SessionService, chat: &DraftKey) -> (String, Vec<String>, Vec<String>) {
    let snapshot = sessions.snapshot();
    let draft = snapshot.drafts.get(chat).cloned().unwrap_or_default();
    let files = draft.attachments.into_iter().map(|file| file.url).collect();
    (draft.text, files, snapshot.comments_of(chat).iter().map(|comment| comment.note.clone()).collect())
}

fn of(text: &str, files: &[&str], comments: &[&str]) -> (String, Vec<String>, Vec<String>) {
    let owned = |all: &[&str]| all.iter().map(|one| (*one).to_owned()).collect();
    (text.to_owned(), owned(files), owned(comments))
}

/// What is set aside in the chat of `chat`.
fn aside(sessions: &SessionService, chat: &DraftKey) -> Vec<String> {
    sessions.snapshot().set_aside(chat).iter().map(|aside| aside.said.text.clone()).collect()
}

/// The application is started again on what `sessions` wrote last, and shows `chat`.
fn next_run(sessions: &SessionService, chat: &DraftKey) -> SessionService {
    let texts = UnsentTexts::decode(&sessions.snapshot().unsent.encode()).unwrap();
    let mut next = SessionService::new();
    next.apply(Command::UnsentRead { texts }).unwrap();
    next.apply(Command::ChatShown { key: chat.clone() }).unwrap();
    next
}

/// It is whole in the composer where it was taken back, and behind whatever is written there by then: nothing of either
/// is lost, a file both have is there once, and what goes out is another message, once.
#[test]
fn a_waiting_message_goes_on_in_the_composer_it_was_taken_back_in() {
    let chat = key(1, Some("ses_1"));
    for (since, whole) in [
        ("nothing", of("said", &["file:///a"], &["here"])),
        ("words", of("since\n\nsaid", &["file:///a"], &["here"])),
        ("a file", of("said", &["file:///b", "file:///a"], &["here"])),
        ("the same file", of("since\n\nsaid", &["file:///a"], &["here"])),
        ("a comment", of("said", &["file:///a"], &["there", "here"])),
        ("letters", of("said", &["file:///a"], &["here"])),
    ] {
        let (mut sessions, ids, mut engine) = (SessionService::new(), SequentialIdMint::default(), Engine::default());
        writes(&mut sessions, &chat, "said");
        attaches(&mut sessions, &chat, "file:///a");
        remarks(&mut sessions, &chat, "here");
        let item = engine.gets(&mut sessions, &ids, &chat);
        assert_eq!(has(&sessions, &chat), of("", &[], &[]));
        match since {
            "words" => writes(&mut sessions, &chat, "since"),
            "a file" => attaches(&mut sessions, &chat, "file:///b"),
            "the same file" => {
                writes(&mut sessions, &chat, "since");
                attaches(&mut sessions, &chat, "file:///a");
            }
            "a comment" => remarks(&mut sessions, &chat, "there"),
            "letters" => sessions.set_composing(&chat, true),
            _ => {}
        }
        let before = has(&sessions, &chat);
        sessions.take_back_waiting(&chat, &item, dir());
        assert_eq!(has(&sessions, &chat), before, "{since}: the engine has it still");
        engine.goes_on(&mut sessions);
        assert_eq!((has(&sessions, &chat), aside(&sessions, &chat)), (whole, Vec::new()), "{since}");
        assert_eq!((&engine.let_go[..], engine.queue.len()), (&[item.as_str().to_owned()][..], 0), "{since}");
        assert!(!sessions.snapshot().has_a_next_step(), "{since}");

        sessions.apply(Command::AppendToDraft { key: chat.clone(), typed: String::from("!") }).unwrap();
        let text = has(&sessions, &chat).0;
        engine.gets(&mut sessions, &ids, &chat);
        assert_eq!((engine.told.len(), &engine.told[1].1), (2, &text), "{since}");
        assert_ne!(engine.told[1].0, engine.told[0].0, "{since}: it is another message");
        assert_eq!(has(&sessions, &chat), of("", &[], &[]), "{since}");
    }
}

/// Neither of the two texts loses a space at its ends: the code in them keeps its indentation. Only where nothing is
/// written yet does nothing stand before it.
#[test]
fn both_texts_stay_as_they_were_written() {
    let chat = key(1, Some("ses_1"));
    for (since, whole) in [
        ("    return x", "    return x\n\n    return y\n"),
        ("if x:\n    return x\n", "if x:\n    return x\n\n\n    return y\n"),
        (" \n", "    return y\n"),
    ] {
        let (mut sessions, ids, mut engine) = (SessionService::new(), SequentialIdMint::default(), Engine::default());
        writes(&mut sessions, &chat, "    return y\n");
        let item = engine.gets(&mut sessions, &ids, &chat);
        writes(&mut sessions, &chat, since);
        sessions.take_back_waiting(&chat, &item, dir());
        engine.goes_on(&mut sessions);
        assert_eq!(has(&sessions, &chat).0, whole, "{since:?}");
    }
}

/// The engine is at it by then: it is in the chat and in no composer, and what is written there stays as it is.
#[test]
fn a_message_the_engine_was_at_first_comes_back_nowhere() {
    let chat = key(1, Some("ses_1"));
    for (is_heard_first, since) in [(true, ""), (false, ""), (true, "since"), (false, "since")] {
        let (mut sessions, ids, mut engine) = (SessionService::new(), SequentialIdMint::default(), Engine::default());
        writes(&mut sessions, &chat, "said");
        let item = engine.gets(&mut sessions, &ids, &chat);
        writes(&mut sessions, &chat, since);
        sessions.take_back_waiting(&chat, &item, dir());
        if is_heard_first {
            engine.is_at(&mut sessions, &item);
        } else {
            engine.queue.clear();
            engine.chat.push(item.as_str().to_owned());
        }
        engine.goes_on(&mut sessions);
        assert_eq!((has(&sessions, &chat), aside(&sessions, &chat)), (of(since, &[], &[]), Vec::new()));
        assert!(engine.let_go.is_empty() && !sessions.snapshot().has_a_next_step());
        // A press that comes too late changes nothing. The engine is asked once more only if it did not say so by itself.
        sessions.take_back_waiting(&chat, &item, dir());
        assert_eq!(sessions.snapshot().has_a_next_step(), !is_heard_first);
        engine.goes_on(&mut sessions);
        assert_eq!((has(&sessions, &chat), aside(&sessions, &chat)), (of(since, &[], &[]), Vec::new()));
        assert!(engine.let_go.is_empty() && !sessions.snapshot().has_a_next_step());
    }
}

/// They stand in the composer one behind the other, as they were taken back, and what the user makes of the first
/// meanwhile stays where it is.
#[test]
fn several_that_are_taken_back_are_one_text() {
    let chat = key(1, Some("ses_1"));
    let (mut sessions, ids, mut engine) = (SessionService::new(), SequentialIdMint::default(), Engine::default());
    let items = ["one", "two", "three"].map(|text| {
        writes(&mut sessions, &chat, text);
        engine.gets(&mut sessions, &ids, &chat)
    });
    sessions.take_back_waiting(&chat, &items[0], dir());
    sessions.take_back_waiting(&chat, &items[1], dir());
    engine.goes_on(&mut sessions);
    assert_eq!(has(&sessions, &chat).0, "one\n\ntwo");
    writes(&mut sessions, &chat, "one and two");
    sessions.take_back_waiting(&chat, &items[2], dir());
    engine.goes_on(&mut sessions);
    assert_eq!((has(&sessions, &chat).0.as_str(), engine.queue.len()), ("one and two\n\nthree", 0));
}

/// Two windows show the chat. It goes on where the user pressed, whichever window sent it, and once that window is closed
/// it is a draft of the chat like any other.
#[test]
fn it_goes_on_in_the_window_of_the_press() {
    let (sent_in, pressed_in) = (key(1, Some("ses_1")), key(2, Some("ses_1")));
    for closes in [false, true] {
        let (mut sessions, ids, mut engine) = (SessionService::new(), SequentialIdMint::default(), Engine::default());
        for chat in [&sent_in, &pressed_in] {
            sessions.apply(Command::ChatShown { key: chat.clone() }).unwrap();
        }
        writes(&mut sessions, &sent_in, "said");
        let item = engine.gets(&mut sessions, &ids, &sent_in);
        writes(&mut sessions, &sent_in, "one");
        writes(&mut sessions, &pressed_in, "two");
        sessions.take_back_waiting(&pressed_in, &item, dir());
        if closes {
            sessions.apply(Command::WindowClosed { window: pressed_in.window }).unwrap();
        }
        engine.goes_on(&mut sessions);
        assert_eq!(has(&sessions, &sent_in).0, "one");
        let (there, beside) = if closes { ("", vec![String::from("said")]) } else { ("two\n\nsaid", Vec::new()) };
        assert_eq!((has(&sessions, &pressed_in).0.as_str(), aside(&sessions, &sent_in)), (there, beside));
    }
}

/// One that is set aside goes into the composer by the press. Where nobody knows whether an engine has it, it is the same
/// message as long as nothing is changed, and what turns out to have arrived is taken out of what was made of it.
#[test]
fn what_is_set_aside_goes_into_the_composer_by_a_press() {
    use codepuppy_contracts::primitives::AmbiguousCause;

    let chat = key(1, Some("ses_1"));
    let refused = || definite(DefiniteSendError::Conflict);
    let unknown = || ambiguous(AmbiguousCause::Transport);
    for (is_known, since, whole) in
        [(true, "", "said"), (true, "since", "since\n\nsaid"), (false, "", "said"), (false, "since", "said\n\nsince")]
    {
        let (mut sessions, ids) = (SessionService::new(), SequentialIdMint::default());
        writes(&mut sessions, &chat, "said");
        let id = sends(&mut sessions, &ids, &chat);
        sessions.begin_outgoing_step(&OutgoingStep::Send { id: id.clone(), engine: ON });
        writes(&mut sessions, &chat, "since");
        let ends = if is_known { refused() } else { unknown() };
        sessions.settle_prompt_submission(&id, ends.into()).unwrap();
        writes(&mut sessions, &chat, since);
        assert_eq!((has(&sessions, &chat).0.as_str(), aside(&sessions, &chat)), (since, vec![String::from("said")]));

        let item = InboxItemId::new(id.as_str()).unwrap();
        sessions.take_back_waiting(&chat, &item, dir());
        assert_eq!((has(&sessions, &chat).0.as_str(), aside(&sessions, &chat)), (whole, Vec::new()));
        if is_known && !since.is_empty() {
            assert!(
                sessions.snapshot().latest_submission(&chat).is_none(),
                "the composer is about no refusal any more"
            );
        }
        let again = sends(&mut sessions, &ids, &chat);
        assert_eq!(again == id, since.is_empty(), "{is_known} {since}");
        sessions.finish_outgoing_return_to_draft(&again);
        if !is_known {
            sessions.settle_prompt_submission(&id, PromptAdmission::Admitted.into()).unwrap();
            assert_eq!(has(&sessions, &chat).0, since);
        }
    }
}

/// A message of the chat is edited in the composer. What is taken back goes into that and ends no edit.
#[test]
fn a_message_that_is_edited_takes_it_in() {
    let chat = key(1, Some("ses_1"));
    for edited in ["old", ""] {
        let (mut sessions, ids, mut engine) = (SessionService::new(), SequentialIdMint::default(), Engine::default());
        writes(&mut sessions, &chat, "said");
        let item = engine.gets(&mut sessions, &ids, &chat);
        let edits = crate::unsent::Aside {
            of: Some(MessageId::new("msg_old").unwrap()),
            before: None,
            edited: Draft { text: String::from("old"), ..Draft::default() },
            edited_comments: Vec::new(),
            is_undone: false,
        };
        sessions.snapshot.aside.insert(chat.clone(), edits);
        writes(&mut sessions, &chat, edited);
        sessions.take_back_waiting(&chat, &item, dir());
        engine.goes_on(&mut sessions);
        let whole = if edited.is_empty() { "said" } else { "old\n\nsaid" };
        assert_eq!((has(&sessions, &chat).0.as_str(), aside(&sessions, &chat)), (whole, Vec::new()));
        assert!(sessions.snapshot().aside.contains_key(&chat), "the edit goes on");
    }
}

/// A command went to the engine as the user typed it, and that calls what it left in its queue as it likes. What comes back
/// is what the user typed, once, also when the account changes or the application ends in between.
#[test]
fn what_a_command_left_in_the_queue_comes_back_as_it_was_typed() {
    let chat = key(1, Some("ses_1"));
    for between in ["nothing", "the answer is on its way", "the account changes", "it is quit", "it runs"] {
        let (mut sessions, ids, mut engine) = (SessionService::new(), SequentialIdMint::default(), Engine::default());
        sessions.apply(Command::AccountIs(here(1, account("a")))).unwrap();
        sessions.apply_live_event(session("ses_1"), live(1, 1, TimelineEvent::ExecutionStarted { turn_id: None }));
        engine.events = 1;
        for (at, text) in ["/note it down", "/review the tests"].into_iter().enumerate() {
            writes(&mut sessions, &chat, text);
            attaches(&mut sessions, &chat, &format!("file:///{at}"));
            let id = sends(&mut sessions, &ids, &chat);
            sessions.begin_outgoing_step(&OutgoingStep::Send { id: id.clone(), engine: ON });
            // The first one had nothing before it, and the second one what the first one made.
            let messages = engine.queue.keys().cloned().collect();
            let command = SentCommand { name: String::from("note"), messages, ..SentCommand::default() };
            engine.takes_in(&mut sessions, ["msg_made_a", "msg_made_b"][at], "# A long prompt nobody here wrote");
            let receipt = PromptReceipt { command: Some(command.clone()), ..PromptAdmission::Admitted.into() };
            if at == 0 || between != "the answer is on its way" {
                sessions.settle_prompt_submission(&id, receipt).unwrap();
            } else {
                let look = crate::service::HeldBack::Command(command);
                sessions.end_outgoing_send(&id, Some(ON), PromptReceipt::held_back(look), true);
                sessions.begin_outgoing_step(&OutgoingStep::Send { id, engine: ON });
            }
        }
        let item = InboxItemId::new("msg_made_b").unwrap();
        sessions.take_back_waiting(&chat, &item, dir());
        let typed = of("/review the tests", &["file:///1"], &[]);
        match between {
            "the account changes" => {
                signs_in(&mut sessions, account("b"));
                engine.goes_on(&mut sessions);
                assert_eq!(
                    (has(&sessions, &chat), aside(&sessions, &chat)),
                    (typed, vec![String::from("/note it down")])
                );
                continue;
            }
            "it is quit" => {
                sessions = next_run(&sessions, &chat);
                sessions.apply(Command::AccountIs(here(1, account("a")))).unwrap();
            }
            "it runs" => {
                engine.is_at(&mut sessions, &item);
                engine.goes_on(&mut sessions);
                assert_eq!(has(&sessions, &chat), of("", &[], &[]));
                continue;
            }
            _ => {}
        }
        if between == "the answer is on its way" {
            // Nothing else goes on there before that answer.
            let id = MessageId::new("msg_made_b").unwrap();
            sessions.begin_outgoing_step(&OutgoingStep::Ask { id: id.clone(), engine: ON, session: session("ses_1") });
            sessions.settle_outgoing_ask(&id, ON, QueuedProbe::Absent, false, 0);
        } else {
            engine.goes_on(&mut sessions);
            assert_eq!(engine.queue.keys().collect::<Vec<_>>(), ["msg_made_a"], "{between}: the other one waits");
        }
        assert_eq!((has(&sessions, &chat), aside(&sessions, &chat)), (typed, Vec::new()), "{between}");
        assert_eq!(sessions.snapshot().on_its_way(&chat), Vec::new(), "{between}: the command is no message any more");
    }
}

/// Somebody else put a message in the queue of the chat. Its words come back with the files and the comments that went along.
#[test]
fn what_nobody_here_sent_comes_back_as_the_engine_has_it() {
    let chat = key(1, Some("ses_1"));
    let (mut other, ids, mut engine) = (SessionService::new(), SequentialIdMint::default(), Engine::default());
    writes(&mut other, &chat, "said");
    remarks(&mut other, &chat, "here");
    let sent = other.prepare_prompt_submission(&chat, dir(), crate::prompt::PromptOrigin::Composer, &ids).unwrap();
    let texts = sent.submission().parts.iter().filter_map(|part| match part {
        PromptPartSnapshotV1::Text { text } => Some(text.as_str()),
        _ => None,
    });
    let text = ["said"].into_iter().chain(texts).collect::<Vec<_>>().join("\n");
    let mut sessions = SessionService::new();
    let item = engine.takes_in(&mut sessions, "msg_of_another", &text);
    // One is where it was, and of the other the message has a copy in the folder of the chat.
    let file = |url: &str| AttachmentPart { url: url.to_owned(), ..AttachmentPart::default() };
    let files = vec![file("file:///a.md"), file(".codepuppy/attachments/1/b c.docx")];
    let queued = QueuedPrompt { id: item.clone(), text, files, delivery: PromptDelivery::Queue };
    engine.says(&mut sessions, TimelineEvent::Inbox(InboxEvent::Enqueued { item: queued }));
    assert!(sessions.snapshot().outgoing.is_empty());
    sessions.take_back_waiting(&chat, &item, dir());
    engine.goes_on(&mut sessions);
    let files = ["file:///a.md", "file:///Users/a/project/.codepuppy/attachments/1/b%20c.docx"];
    assert_eq!((has(&sessions, &chat), engine.queue.len()), (of("said", &files, &["here"]), 0));
}

/// An earlier run sent a message with a file, and what it kept cannot be read: only the engine has the message, in its words,
/// and the user takes it back and may write on. Once the rest can be read the file is in the composer with all that is
/// written there, and the message is there once and on its way no more.
#[test]
fn what_is_taken_back_has_its_file_once_what_was_kept_of_it_is_read() {
    let (chat, file) = (key(1, Some("ses_1")), "file:///a.md");
    let mut earlier = SessionService::new();
    writes(&mut earlier, &chat, "said");
    attaches(&mut earlier, &chat, file);
    let item = Engine::default().gets(&mut earlier, &TimestampedIdMint::new(1, 1), &chat);
    earlier.keep_drafts();
    let texts = UnsentTexts::decode(&earlier.snapshot().unsent.encode()).unwrap();
    for (before, back) in [("", "said"), ("before", "before\n\nsaid")] {
        for more in ["", ", and more"] {
            let (mut sessions, mut engine) = (SessionService::new(), Engine::default());
            sessions.apply(Command::UnsentLooked { is_all: false }).unwrap();
            engine.takes_in(&mut sessions, item.as_str(), "said");
            writes(&mut sessions, &chat, before);
            sessions.take_back_waiting(&chat, &item, dir());
            engine.goes_on(&mut sessions);
            assert_eq!(has(&sessions, &chat), of(back, &[], &[]));
            let whole = format!("{back}{more}");
            writes(&mut sessions, &chat, &whole);
            sessions.apply(Command::UnsentRead { texts: texts.clone() }).unwrap();
            sessions.apply(Command::UnsentLooked { is_all: true }).unwrap();
            assert_eq!(has(&sessions, &chat), of(&whole, &[file], &[]));
            assert_eq!((aside(&sessions, &chat), sessions.snapshot().outgoing.len()), (Vec::new(), 0), "{whole}");
        }
    }
}

/// No engine runs, and none starts but for a press. What the user takes back is there at once all the same. The next
/// engine has it in its queue, and lets go of it before anything else goes to the chat.
#[test]
fn what_is_taken_back_while_no_engine_runs_is_carried_out_by_none() {
    let chat = key(1, Some("ses_1"));
    for (since, whole) in [("", "said"), ("since", "said\n\nsince")] {
        let (mut sessions, ids, mut engine) = (SessionService::new(), SequentialIdMint::default(), Engine::default());
        writes(&mut sessions, &chat, "said");
        let item = engine.gets(&mut sessions, &ids, &chat);
        sessions.engine_lost(ON);
        writes(&mut sessions, &chat, since);
        sessions.take_back_waiting(&chat, &item, dir());
        let id = MessageId::new(item.as_str()).unwrap();
        assert_eq!(steps(&sessions, None), [OutgoingStep::ReturnToDraft { id: id.clone() }]);
        sessions.begin_outgoing_step(&OutgoingStep::ReturnToDraft { id });
        assert_eq!((has(&sessions, &chat).0.as_str(), aside(&sessions, &chat)), (whole, Vec::new()));
        let queue = |sessions: &SessionService| {
            sessions.snapshot().timeline(&session("ses_1")).unwrap().dock().queue().to_vec()
        };
        assert_eq!(queue(&sessions), Vec::new());

        (engine.on, engine.events) = (NEXT, 1);
        let history = HistorySnapshot {
            generation: NEXT,
            seq: EventSeq::new(1),
            messages: Vec::new(),
            execution: HistoryExecution::Idle,
            inbox: engine.inbox(),
            checkpoint: None,
            last_agent: None,
            last_model: None,
        };
        sessions.apply_history(session("ses_1"), history).unwrap();
        assert_eq!((queue(&sessions), has(&sessions, &chat).0.as_str()), (Vec::new(), whole));
        sessions.apply(Command::AppendToDraft { key: chat.clone(), typed: String::from("!") }).unwrap();
        engine.gets(&mut sessions, &ids, &chat);
        let told: Vec<&str> = engine.told.iter().map(|(_, text)| text.as_str()).collect();
        assert_eq!((told, engine.let_go), (vec!["said", &format!("{whole}!")], vec![item.as_str().to_owned()]));
        assert_eq!((has(&sessions, &chat), engine.queue.len()), (of("", &[], &[]), 1));
    }
}

/// What leaves the queue needs no model and nobody who pays.
#[test]
fn what_is_taken_back_goes_whatever_keeps_a_message_from_going_out() {
    use crate::outgoing::PrepareDecision;

    let chat = key(1, Some("ses_1"));
    for wish in [OutgoingWish::None, OutgoingWish::Now, OutgoingWish::Drop, OutgoingWish::BackToDraft] {
        let (mut sessions, ids, mut engine) = (SessionService::new(), SequentialIdMint::default(), Engine::default());
        writes(&mut sessions, &chat, "said");
        let item = engine.gets(&mut sessions, &ids, &chat);
        let id = MessageId::new(item.as_str()).unwrap();
        sessions.set_outgoing_wish(&id, wish);
        let blocked = SendBlockReason::Preflight(PreflightBlockReason::PlatformNeedsLogin);
        let says = sessions.snapshot().outgoing[&id].evaluate_send_check(None, Some(blocked), false, true, true);
        let leaves = matches!(wish, OutgoingWish::Drop | OutgoingWish::BackToDraft);
        assert_eq!(says, if leaves { PrepareDecision::Proceed } else { PrepareDecision::Refuse(blocked) }, "{wish:?}");
    }
}

/// The last press counts while the engine has the message still: it goes out now, or it is nowhere. One that is stopped
/// after it was to go out is no longer one the user goes on writing.
#[test]
fn another_press_on_it_counts_instead() {
    let chat = key(1, Some("ses_1"));
    for press in ["now", "now, and stop", "remove", "stop"] {
        let (mut sessions, ids, mut engine) = (SessionService::new(), SequentialIdMint::default(), Engine::default());
        writes(&mut sessions, &chat, "said");
        let item = engine.gets(&mut sessions, &ids, &chat);
        writes(&mut sessions, &chat, "since");
        sessions.take_back_waiting(&chat, &item, dir());
        let now = || Command::SendNow { key: chat.clone(), directory: dir(), item: item.clone() };
        match press {
            "now" => _ = sessions.apply(now()).unwrap(),
            "now, and stop" => {
                // Both while the engine is asked for it.
                let asked = engine.is_asked(&mut sessions).unwrap();
                assert!(matches!(asked, OutgoingStep::Withdraw { .. }), "{asked:?}");
                sessions.apply(now()).unwrap();
                assert_eq!(sessions.stop_waiting_in(&chat).len(), 1);
                engine.answers(&mut sessions, &asked);
            }
            "remove" => assert_eq!(sessions.delete_waiting(&chat, &item), Ok(None)),
            _ => _ = sessions.set_outgoing_wish(&MessageId::new(item.as_str()).unwrap(), OutgoingWish::BackToDraft),
        }
        engine.goes_on(&mut sessions);
        let (text, is_beside, waits) = match press {
            "now" => ("since", &[][..], 1),
            "now, and stop" => ("since", &["said"][..], 0),
            "remove" => ("since", &[][..], 0),
            _ => ("since\n\nsaid", &[][..], 0),
        };
        assert_eq!((has(&sessions, &chat).0.as_str(), engine.queue.len()), (text, waits), "{press}");
        assert_eq!(aside(&sessions, &chat), is_beside, "{press}");
    }
}

/// A recording was transcribed for the message, which was paid for. What the user makes of the message takes that along.
#[test]
fn a_recording_keeps_what_it_was_transcribed_to() {
    let (sent_in, chat) = (key(2, Some("ses_1")), key(1, Some("ses_1")));
    for (since, is_there) in [("", true), ("since", true), ("", false), ("since", false)] {
        let (mut sessions, ids, mut engine) = (SessionService::new(), SequentialIdMint::default(), Engine::default());
        let file =
            AttachmentRef { mime: String::from("audio/mpeg"), url: String::from("file:///a.mp3"), filename: None };
        let digest = Sha256Digest::from_bytes([7; 32]);
        writes(&mut sessions, &sent_in, "said");
        let attach = Command::AttachToDraft { key: sent_in.clone(), attachment: file, content: Some(digest) };
        sessions.apply(attach).unwrap();
        let ready =
            TranscriptPrefetchState::Ready { transcript_summary: String::from("three risks"), segment_count: 1 };
        let prefetch = PrefetchKey { workspace: chat.workspace.clone(), digest };
        sessions.apply(Command::TranscriptProgress { prefetch, state: ready }).unwrap();
        sessions.take_effects();
        // It is with the engine, or it still waits here.
        let item = if is_there {
            engine.gets(&mut sessions, &ids, &sent_in)
        } else {
            InboxItemId::new(sends(&mut sessions, &ids, &sent_in).as_str()).unwrap()
        };
        writes(&mut sessions, &chat, since);
        sessions.take_back_waiting(&chat, &item, dir());
        engine.goes_on(&mut sessions);
        let id = sends(&mut sessions, &ids, &chat);
        let parts = &sessions.snapshot().outgoing[&id].submission.parts;
        let is_heard = |part: &PromptPartSnapshotV1| matches!(part, PromptPartSnapshotV1::Text { text } if text.contains("three risks"));
        assert_eq!(parts.iter().filter(|part| is_heard(part)).count(), 1, "{since:?} {is_there}: {parts:?}");
        assert!(sessions.take_effects().is_empty(), "nothing is transcribed again");
    }
}

/// What was chosen for the message comes along where nothing else is there, and what is chosen there since stays.
#[test]
fn what_is_chosen_in_the_composer_stays_chosen() {
    use crate::composer::PLAN_AGENT;

    let chat = key(1, Some("ses_1"));
    let plan = || Some(PLAN_AGENT.to_owned());
    for (since, agent) in [("", plan()), ("since", None)] {
        let (mut sessions, ids, mut engine) = (SessionService::new(), SequentialIdMint::default(), Engine::default());
        sessions.apply(Command::SelectTier { key: chat.clone(), tier: PermissionTier::Auto }).unwrap();
        sessions.apply(Command::SetDraftAgent { key: chat.clone(), agent: plan() }).unwrap();
        writes(&mut sessions, &chat, "said");
        let item = engine.gets(&mut sessions, &ids, &chat);
        sessions.apply(Command::SetDraftAgent { key: chat.clone(), agent: None }).unwrap();
        writes(&mut sessions, &chat, since);
        sessions.take_back_waiting(&chat, &item, dir());
        engine.goes_on(&mut sessions);
        assert_eq!(sessions.snapshot().drafts[&chat].agent, agent, "{since:?}");
    }
}
