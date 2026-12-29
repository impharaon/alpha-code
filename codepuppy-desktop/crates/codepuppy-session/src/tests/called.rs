//! What the user called by its name after a `/`, and what a chat says of it then and in the next run.

use codepuppy_contracts::entities::{EngineGeneration, MessageId};
use codepuppy_contracts::ports::SequentialIdMint;
use codepuppy_contracts::session::PromptAdmission;

use super::timeline::{history, live, message, mid};
use super::{dir, key, session};
use crate::composer::{MadeKind, SentCommand};
use crate::outgoing::{OutgoingStep, QueuedProbe};
use crate::prompt::PromptOrigin;
use crate::service::{HeldBack, PromptReceipt, SessionService};
use crate::timeline::{
    HistoryExecution, HistoryMessage, HistoryPart, MessageFacts, MessageRole, PartPayload, SaidAs, TextPart,
    TimelineEvent,
};
use crate::{CalledOf, Command, InboxEvent, UnsentTexts};

/// A message of the user in the chat, of which the engine has `text`.
fn user(id: &str, text: &str, said_as: SaidAs) -> HistoryMessage {
    let text = PartPayload::Text(TextPart { text: text.to_owned() });
    let text = HistoryPart { id: super::timeline::pid(&format!("{id}:text:0")), payload: text };
    HistoryMessage {
        facts: MessageFacts { said_as, ..MessageFacts::default() },
        ..message(id, MessageRole::User, vec![text])
    }
}

/// The run of an engine in which commands go to chats.
struct Talk {
    sessions: SessionService,
    ids: SequentialIdMint,
    seq: u64,
}

impl Talk {
    fn new() -> Self {
        Self { sessions: SessionService::new(), ids: SequentialIdMint::default(), seq: 0 }
    }

    /// `text` is written and sent in `chat`, which has the messages `has`, and is on its way.
    fn goes(&mut self, chat: &str, text: &str, has: &[&str]) -> (MessageId, SentCommand) {
        let (chat, on) = (key(1, Some(chat)), EngineGeneration::new(1));
        self.sessions.apply(Command::EditDraft { key: chat.clone(), text: text.to_owned() }).unwrap();
        let sent = self.sessions.prepare_prompt_submission(&chat, dir(), PromptOrigin::Composer, &self.ids).unwrap();
        let id = sent.submission().message_id.clone();
        self.sessions.begin_outgoing_step(&OutgoingStep::Save { id: id.clone(), for_engine: Some(on) });
        self.sessions.settle_outgoing_save(&id, Some(on), true, 0);
        self.sessions.begin_outgoing_step(&OutgoingStep::Send { id: id.clone(), engine: on });
        let last = has.last().map(|last| (MadeKind::Said, (*last).to_owned())).into_iter().collect();
        let messages = has.iter().map(|id| (*id).to_owned()).collect();
        let (name, by_connector) = (text[1..].split(' ').next().unwrap(), text.contains(':'));
        (id, SentCommand { name: name.to_owned(), messages, last, by_connector, ..SentCommand::default() })
    }

    fn answers(&mut self, (id, command): (MessageId, SentCommand)) {
        let receipt = PromptReceipt { command: Some(command), ..PromptAdmission::Admitted.into() };
        self.sessions.end_outgoing_send(&id, Some(EngineGeneration::new(1)), receipt, true);
    }

    fn hears(&mut self, chat: &str, event: TimelineEvent) {
        self.seq += 1;
        self.sessions.apply_live_event(session(chat), live(1, self.seq, event));
    }

    /// The message of `said` comes to `chat`.
    fn comes(&mut self, chat: &str, said: &HistoryMessage) {
        let (message_id, facts) = (said.id.clone(), said.facts.clone());
        self.hears(chat, TimelineEvent::MessageStarted { message_id, role: MessageRole::User, turn_id: None });
        self.hears(chat, TimelineEvent::MessageFacts { message_id: said.id.clone(), facts });
        for part in &said.parts {
            let (message_id, part_id, part) = (said.id.clone(), part.id.clone(), part.payload.clone());
            self.hears(chat, TimelineEvent::PartUpserted { message_id, part_id, part });
        }
        let id = codepuppy_contracts::entities::InboxItemId::new(said.id.as_str()).unwrap();
        self.hears(chat, TimelineEvent::Inbox(InboxEvent::Delivered { id }));
    }

    /// All of `chat` is read, and nothing works there.
    fn reads(&mut self, chat: &str, messages: Vec<HistoryMessage>) {
        self.seq += 1;
        let snapshot = history(1, self.seq, messages, HistoryExecution::Idle);
        self.sessions.apply_history(session(chat), snapshot).unwrap();
    }

    /// The next run, with what is on the disk by now.
    fn restarted(&self) -> Self {
        let texts = UnsentTexts::decode(&self.sessions.snapshot().unsent.encode()).unwrap();
        let mut next = Self::new();
        next.sessions.apply(Command::UnsentRead { texts }).unwrap();
        next
    }

    /// What was called with the message `id`, what was said to it and what the user wrote to call it.
    fn called(&self, chat: &str, id: &str) -> Option<(CalledOf, String, String, Option<String>)> {
        let snapshot = self.sessions.snapshot();
        let called = snapshot.called(snapshot.timeline(&session(chat))?.message(&mid(id))?)?;
        Some((called.of, called.name.to_owned(), called.said.to_owned(), called.written()))
    }
}

fn command(name: &str, said: &str, written: &str) -> Option<(CalledOf, String, String, Option<String>)> {
    Some((CalledOf::Command, name.to_owned(), said.to_owned(), Some(written.to_owned())))
}

/// The engine keeps only what it made of a command. The chat says what was called and what was said to it, whether the
/// message or the answer comes first, after the turn is over and in the next run.
#[test]
fn a_chat_says_what_was_called_also_in_the_next_run() {
    let made = || user("msg_made", "Deploy the site: now", SaidAs::Words);
    let old = || user("msg_old", "hello", SaidAs::Words);
    for answer_first in [false, true] {
        let mut talk = Talk::new();
        talk.reads("ses_1", vec![old()]);
        let sent = talk.goes("ses_1", "/deploy now", &["msg_old"]);
        if answer_first {
            talk.answers(sent);
            assert_eq!(talk.called("ses_1", "msg_old"), None);
            talk.comes("ses_1", &made());
        } else {
            talk.comes("ses_1", &made());
            assert_eq!(talk.called("ses_1", "msg_made"), None, "nobody said yet that it went out");
            talk.answers(sent);
        }
        let deploy = command("deploy", "now", "/deploy now");
        assert_eq!(talk.called("ses_1", "msg_made"), deploy, "the answer first: {answer_first}");
        talk.reads("ses_1", vec![old(), made()]);
        assert_eq!((talk.called("ses_1", "msg_made"), talk.called("ses_1", "msg_old")), (deploy.clone(), None));

        let mut next = talk.restarted();
        next.reads("ses_1", vec![old(), made()]);
        assert_eq!((next.called("ses_1", "msg_made"), next.called("ses_1", "msg_old")), (deploy.clone(), None));

        // It waited in the queue of the engine as this run ended, and is in the chat by the next one.
        let mut talk = Talk::new();
        talk.reads("ses_1", vec![old()]);
        let sent = talk.goes("ses_1", "/deploy now", &["msg_old"]);
        talk.answers(sent);
        let mut next = talk.restarted();
        next.reads("ses_1", vec![old(), made()]);
        assert_eq!(next.called("ses_1", "msg_made"), deploy, "its message came while nobody was there");
    }
}

/// The application is gone between what a command did and its answer. The next run asks what became of it, and what is
/// found of it says what was called, whether the chat is read before that or after it.
#[test]
fn a_command_whose_answer_nobody_heard_is_named_in_the_next_run() {
    let made = || vec![user("msg_old", "hello", SaidAs::Words), user("msg_made", "Deploy: now", SaidAs::Words)];
    for is_read_first in [true, false] {
        let mut talk = Talk::new();
        talk.reads("ses_1", made()[..1].to_vec());
        let (id, look) = talk.goes("ses_1", "/deploy now", &["msg_old"]);
        let on = EngineGeneration::new(1);
        talk.sessions.end_outgoing_send(&id, Some(on), PromptReceipt::held_back(HeldBack::Command(look)), true);
        talk.sessions.begin_outgoing_step(&OutgoingStep::Save { id: id.clone(), for_engine: Some(on) });
        talk.sessions.settle_outgoing_save(&id, Some(on), true, 0);
        talk.sessions.begin_outgoing_step(&OutgoingStep::Send { id: id.clone(), engine: on });

        let mut next = talk.restarted();
        if is_read_first {
            next.reads("ses_1", made());
        }
        next.sessions.begin_outgoing_step(&OutgoingStep::Ask { id: id.clone(), engine: on, session: session("ses_1") });
        next.sessions.settle_outgoing_ask(&id, on, QueuedProbe::Delivered, false, 0);
        if !is_read_first {
            next.reads("ses_1", made());
        }
        let deploy = command("deploy", "now", "/deploy now");
        assert_eq!(next.called("ses_1", "msg_made"), deploy, "the chat is read first: {is_read_first}");
        assert_eq!((next.called("ses_1", "msg_old"), next.sessions.snapshot().outgoing.len()), (None, 0));
        let mut after = next.restarted();
        after.reads("ses_1", made());
        assert_eq!(after.called("ses_1", "msg_made"), deploy, "and in the run after that");
    }
}

/// A chat with several commands, with what somebody else says there and with what the engine says itself: each message
/// has the command it is of, and what is of none, or can be of one of two, has none.
#[test]
fn only_what_is_surely_of_a_command_is_said_to_be() {
    let said = |id: &str| user(id, id, SaidAs::Words);
    let mut talk = Talk::new();
    talk.reads("ses_1", vec![said("msg_old")]);
    let review = talk.goes("ses_1", "/review", &["msg_old"]);
    talk.answers(review);
    // A notice comes first, and the message of the command after it. Somebody else says something then.
    talk.comes("ses_1", &user("msg_notice", "The build ended", SaidAs::Notice));
    talk.comes("ses_1", &said("msg_review"));
    talk.comes("ses_1", &said("msg_other"));
    let has = ["msg_old", "msg_notice", "msg_review", "msg_other"];
    let deploy = talk.goes("ses_1", "/docs:deploy to staging", &has);
    talk.answers(deploy);
    talk.comes("ses_1", &said("msg_deploy"));
    talk.comes("ses_2", &said("msg_elsewhere"));
    let connector = (CalledOf::Connector, "docs:deploy".into(), "to staging".into());
    let connector = Some((connector.0, connector.1, connector.2, Some("/docs:deploy to staging".into())));
    let of = |id: &str| talk.called("ses_1", id);
    assert_eq!((of("msg_review"), of("msg_deploy")), (command("review", "", "/review"), connector));
    for none in ["msg_old", "msg_notice", "msg_other"] {
        assert_eq!(of(none), None, "{none}");
    }
    assert_eq!(talk.called("ses_2", "msg_elsewhere"), None);

    // Two went out before anything came: what comes can be of either.
    let mut talk = Talk::new();
    let first = talk.goes("ses_1", "/review", &[]);
    let (id, second) = talk.goes("ses_1", "/deploy now", &[]);
    let others = [(first.0.clone(), first.1.clone())].into();
    let (first_id, first_command) = first;
    let known = SentCommand { others: [(id.clone(), second.clone())].into(), ..first_command };
    talk.answers((first_id, known));
    talk.answers((id, SentCommand { others, ..second }));
    talk.comes("ses_1", &said("msg_one"));
    talk.comes("ses_1", &said("msg_two"));
    assert_eq!((talk.called("ses_1", "msg_one"), talk.called("ses_1", "msg_two")), (None, None));
}

/// The answer to a command is lost, and the user sends it again. What comes then can be of either: it says what they wrote
/// where that is the same of both, in this run and in the next one, and what the engine has where it is not. What comes
/// of the other one as well has the same words, and what comes of neither has none.
#[test]
fn what_can_be_of_two_commands_says_what_the_user_wrote_if_that_is_the_same() {
    let old = || user("msg_old", "hello", SaidAs::Words);
    let made = |id: &str| user(id, "Deploy the site: now", SaidAs::Words);
    for (second, is_the_same) in [("/deploy now", true), ("/deploy later", false), ("/deploy", false)] {
        let mut talk = Talk::new();
        talk.reads("ses_1", vec![old()]);
        let (first, look) = talk.goes("ses_1", "/deploy now", &["msg_old"]);
        let on = Some(EngineGeneration::new(1));
        let lost = PromptReceipt { command: Some(look.clone()), ..PromptReceipt::unanswered() };
        talk.sessions.end_outgoing_send(&first, on, lost, true);
        let (id, sent) = talk.goes("ses_1", second, &["msg_old"]);
        talk.answers((id, SentCommand { others: [(first, look)].into(), ..sent }));
        let mut quits = talk.restarted();
        talk.comes("ses_1", &made("msg_one"));
        quits.reads("ses_1", vec![old(), made("msg_one")]);
        let deploy = command("deploy", "now", "/deploy now").filter(|_| is_the_same);
        for (run, after) in [("this one", talk.restarted()), ("the next one", quits)] {
            let mut after = after;
            after.reads("ses_1", vec![old(), made("msg_one")]);
            let of = |id: &str| after.called("ses_1", id);
            assert_eq!((of("msg_one"), of("msg_old")), (deploy.clone(), None), "{second}, {run}");
        }
    }

    // Both run, and nothing came before the second went out.
    let mut talk = Talk::new();
    let [first, second] = ["/deploy now"; 2].map(|text| talk.goes("ses_1", text, &[]));
    talk.answers(first);
    talk.answers(second);
    for id in ["msg_one", "msg_two", "msg_three"] {
        talk.comes("ses_1", &made(id));
    }
    let deploy = command("deploy", "now", "/deploy now");
    let of = ["msg_one", "msg_two", "msg_three"].map(|id| talk.called("ses_1", id));
    assert_eq!(of, [deploy.clone(), deploy, None]);
}

/// A skill is kept with its message by the engine, so a chat says what was called however long ago and wherever it was
/// sent from, also where nothing was said to it.
#[test]
fn a_skill_is_named_by_the_message_that_called_it() {
    let mut talk = Talk::new();
    let pdf = || SaidAs::Skill(String::from("pdf"));
    talk.reads("ses_1", vec![user("msg_1", "sum it up", pdf()), user("msg_2", "", pdf())]);
    let of = |said: &str, written: &str| Some((CalledOf::Skill, "pdf".into(), said.into(), Some(written.into())));
    assert_eq!(talk.called("ses_1", "msg_1"), of("sum it up", "/pdf sum it up"));
    assert_eq!(talk.called("ses_1", "msg_2"), of("", "/pdf"));
    // To write it again is to call it again.
    let chat = key(1, Some("ses_1"));
    for (id, wanted) in [("msg_1", "/pdf sum it up"), ("msg_2", "/pdf")] {
        let mut talk = talk.restarted();
        talk.reads("ses_1", vec![user("msg_1", "sum it up", pdf()), user("msg_2", "", pdf())]);
        assert!(talk.sessions.edit_message(&chat, &mid(id), |path| path.to_owned()).is_some(), "{id}");
        let moving = &talk.sessions.snapshot().moving[&session("ses_1")];
        assert_eq!(moving.edited.as_ref().unwrap().0.text, wanted);
    }
}

/// The newest calls are kept, sixteen of a chat. What was said is kept whole up to a length, and what was cut is not
/// given out as what the user wrote. A chat that is deleted leaves nothing on the disk.
#[test]
fn what_is_kept_of_calls_has_bounds_and_goes_with_its_chat() {
    let mut talk = Talk::new();
    let ids: Vec<String> = (10..30).map(|at| format!("msg_{at}")).collect();
    for (at, id) in ids.iter().enumerate() {
        let has: Vec<&str> = ids[..at].iter().map(String::as_str).collect();
        let sent = talk.goes("ses_1", &format!("/deploy {id}"), &has);
        talk.answers(sent);
        talk.comes("ses_1", &user(id, "made", SaidAs::Words));
    }
    let known: Vec<bool> = ids.iter().map(|id| talk.called("ses_1", id).is_some()).collect();
    assert_eq!(known, (0..20).map(|at| at >= 4).collect::<Vec<_>>());

    let long = "a".repeat(5_000);
    let sent = talk.goes("ses_2", &format!("/deploy {long}"), &[]);
    talk.answers(sent);
    talk.comes("ses_2", &user("msg_long", "made", SaidAs::Words));
    let (.., said, written) = talk.called("ses_2", "msg_long").unwrap();
    assert_eq!((said.len(), written), (4_000, None));

    let has =
        |talk: &Talk, words: &str| String::from_utf8(talk.sessions.snapshot().unsent.encode()).unwrap().contains(words);
    assert!(has(&talk, "aaaa") && has(&talk, "msg_29"));
    talk.sessions.apply(Command::ChatGone { session: session("ses_2"), is_deleted: true }).unwrap();
    assert!(!has(&talk, "aaaa") && has(&talk, "msg_29"));
}
