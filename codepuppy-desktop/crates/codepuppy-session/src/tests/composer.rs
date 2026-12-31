//! What the composer offers for a `/` or an `@`, and what a pick puts into the message that is sent.

use std::sync::Mutex;

use codepuppy_contracts::entities::{CanonicalDirectory, EngineGeneration, MessageId, SessionId};
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_contracts::ports::{SequentialIdMint, TimestampedIdMint};
use codepuppy_contracts::primitives::AmbiguousCause;
use codepuppy_contracts::session::{
    DefiniteSendError, PromptAdmission, PromptPartSnapshotV1, PromptSubmissionSnapshot,
};

use super::timeline::{history, live, message, mid};
use super::{ScriptedEngine, ambiguous, definite, dir, key, session};
use crate::composer::*;
use crate::outgoing::{LiveEngine, OutgoingStep, OutgoingWorld, QueuedProbe, plan_outgoing_steps};
use crate::prompt::PromptOrigin;
use crate::service::{HeldBack, PromptReceipt, SessionService, SubmitOutcome, probe_outgoing, send_prepared};
use crate::timeline::{ExecutionStatus, HistoryExecution, MessageRole, TimelineEvent};
use crate::{
    CallsUnread, Command, DraftKey, EngineControl, PromptReconcilePort, PromptTransportPort, ReconcileOutcome,
    SubmissionState, UnsentTexts,
};

fn named(names: &[(&str, &str)]) -> Vec<(String, Option<String>)> {
    let some = |text: &str| Some(text.to_owned()).filter(|text| !text.is_empty());
    names.iter().map(|(name, description)| ((*name).to_owned(), some(description))).collect()
}

fn folder() -> FolderOffers {
    let commands = named(&[("init", ""), ("deploy", "Ship the site"), ("my_server:ask", ""), ("other:ask", "")]);
    let skills = named(&[("pdf", "Reads a document"), ("agent-creator", "")]);
    let agent =
        |name: &str, role, is_builtin| FolderAgent { name: name.to_owned(), description: None, role, is_builtin };
    let resource = |name: &str, uri: &str| FolderResource {
        server: String::from("docs"),
        name: name.to_owned(),
        uri: uri.to_owned(),
    };
    FolderOffers {
        commands: FolderOffers::commands_of(commands, skills, &[String::from("my server")]),
        agents: vec![
            agent("build", AgentRole::Primary, true),
            agent("plan", AgentRole::Primary, true),
            agent(PermissionTier::Ask.agent_name().unwrap(), AgentRole::Primary, true),
            agent("writer", AgentRole::Primary, false),
            agent("general", AgentRole::Subagent, true),
            agent("helper", AgentRole::Both, false),
        ],
        resources: vec![resource("Guide", "docs://guide"), resource("Issue", "docs://issue/{id}")],
        changed_files: (0..12).map(|index| format!("src/changed-{index}.rs")).collect(),
    }
}

/// An offer in one word.
fn word(offer: &Offer) -> String {
    match offer {
        Offer::Command(command) => format!("/{}", command.name),
        Offer::ManageAgents => String::from("/agents →"),
        Offer::Attach => String::from("attach"),
        Offer::OpenTerminal => String::from("terminal"),
        Offer::Plan { on, enabled } => format!("plan on={on} enabled={enabled}"),
        Offer::Agent { name, on } => format!("as {name} on={on}"),
        Offer::Subagent { name, .. } => format!("@{name}"),
        Offer::File { path } => path.clone(),
        Offer::Resource(resource) => resource.uri.clone(),
        Offer::Extensions => String::from("extensions"),
    }
}

fn words(groups: &[OfferGroup]) -> Vec<(Option<OfferSection>, Vec<String>)> {
    groups.iter().map(|group| (group.section, group.offers.iter().map(word).collect())).collect()
}

fn owned(words: &[&str]) -> Vec<String> {
    words.iter().map(|word| (*word).to_owned()).collect()
}

const BUILD: MentioningChat =
    MentioningChat { agent: ENGINE_AGENT, is_of_tier: false, is_begun: true, show_custom_agents: true };

#[test]
fn the_end_of_the_text_opens_the_list() {
    let command = |query| Some(Asked::Command { query });
    let mention = |query, start| Some(Asked::Mention { query, start });
    let cases = [
        ("", None),
        ("/", command("")),
        ("/dep", command("dep")),
        ("/deploy now", None),
        ("a / b", None),
        ("@", mention("", 0)),
        ("看 @src/a", mention("src/a", 4)),
        ("第一行\n@计划", mention("计划", 10)),
        ("\u{3000}@a", mention("a", 3)),
        ("me@example.test", None),
        ("@general ", None),
    ];
    for (text, asked) in cases {
        assert_eq!(Asked::of(text), asked, "{text:?}");
    }
}

#[test]
fn commands_stand_by_where_they_are_from_and_a_search_puts_the_best_first() {
    let says = |command: &FolderCommand| match command.name.as_str() {
        "init" => String::from("初始化项目说明"),
        _ => String::new(),
    };
    let all = commands_for(&folder(), "", says);
    let expected = [
        (Some(OfferSection::BuiltinCommands), owned(&["/agents →", "/init"])),
        (Some(OfferSection::Skills), owned(&["/agent-creator", "/pdf"])),
        (Some(OfferSection::ProjectCommands), owned(&["/deploy", "/other:ask"])),
        (Some(OfferSection::ConnectorCommands), owned(&["/my_server:ask"])),
    ];
    assert_eq!(words(&all), expected);
    let found = |query: &str| words(&commands_for(&folder(), query, says));
    assert_eq!(found("AGENT"), [(None, owned(&["/agent-creator", "/agents →"]))]);
    assert_eq!(found("ask"), [(None, owned(&["/my_server:ask", "/other:ask"]))]);
    assert_eq!(found("初始化"), [(None, owned(&["/init"]))], "what the page says of it counts");
    assert_eq!(found("ship"), [(None, owned(&["/deploy"]))]);
    assert_eq!(found("nothing"), []);

    // A command of the folder takes the place of the way to the agents.
    let mut own = folder();
    own.commands.push(FolderCommand {
        name: String::from("agents"),
        description: None,
        origin: CommandOrigin::Project,
    });
    let listed: Vec<String> = commands_for(&own, "agents", says)[0].offers.iter().map(word).collect();
    assert_eq!(listed, ["/agents"]);
}

#[test]
fn an_at_sign_offers_what_a_message_can_name() {
    let all = mentions_for(&folder(), BUILD, "", &[], word);
    let changed: Vec<String> = (0..CHANGED_FILES_LISTED).map(|index| format!("src/changed-{index}.rs")).collect();
    let expected = [
        (Some(OfferSection::Add), owned(&["attach", "terminal", "plan on=false enabled=true", "as writer on=false"])),
        (Some(OfferSection::Subagents), owned(&["@general", "@helper"])),
        (Some(OfferSection::Files), changed),
        (Some(OfferSection::Resources), owned(&["docs://guide", "docs://issue/{id}"])),
        (Some(OfferSection::Extensions), owned(&["extensions"])),
    ];
    assert_eq!(words(&all), expected);

    let found = owned(&["src/general.rs", "stale/other.rs"]);
    let search = mentions_for(&folder(), BUILD, "GENERAL", &found, word);
    let expected = [
        (Some(OfferSection::Subagents), owned(&["@general"])),
        (Some(OfferSection::Files), owned(&["src/general.rs"])),
    ];
    assert_eq!(words(&search), expected, "what was found for an earlier search is not listed for this one");

    // Nothing was sent yet, and the tier has an agent of its own.
    let fresh = MentioningChat { agent: "cp-ask", is_of_tier: true, is_begun: false, show_custom_agents: true };
    let add = &mentions_for(&FolderOffers::default(), fresh, "", &[], word);
    let expected = [
        (Some(OfferSection::Add), owned(&["attach", "plan on=false enabled=false"])),
        (Some(OfferSection::Files), Vec::new()),
        (Some(OfferSection::Extensions), owned(&["extensions"])),
    ];
    assert_eq!(words(add), expected, "without a change it still says how to find a file");
    assert_eq!(pick("@", &add[0].offers[1], str::to_owned), None);

    // Turning off custom agents hides user agents while keeping built-ins and the chat's active agent.
    let hidden = MentioningChat { show_custom_agents: false, ..BUILD };
    let hidden_groups = words(&mentions_for(&folder(), hidden, "", &[], word));
    assert_eq!(
        hidden_groups[0],
        (Some(OfferSection::Add), owned(&["attach", "terminal", "plan on=false enabled=true"]))
    );
    assert_eq!(hidden_groups[1], (Some(OfferSection::Subagents), owned(&["@general"])));

    let active_custom =
        MentioningChat { agent: "writer", is_of_tier: false, is_begun: true, show_custom_agents: false };
    let active_groups = words(&mentions_for(&folder(), active_custom, "", &[], word));
    assert_eq!(
        active_groups[0],
        (Some(OfferSection::Add), owned(&["attach", "terminal", "plan on=false enabled=true", "as writer on=true"]))
    );
    assert_eq!(active_groups[1], (Some(OfferSection::Subagents), owned(&["@general"])));
}

#[test]
fn a_pick_replaces_the_word_that_asked_for_it() {
    let address = |path: &str| format!("file:///work/{path}");
    let picks = |text: &str, offer: &Offer| pick(text, offer, address).unwrap();
    let command = &folder().commands[1];
    let picked = picks("/dep", &Offer::Command(command.clone()));
    let of = Mentioned::Called { kind: CallKind::Command };
    assert_eq!((picked.text.as_str(), picked.then), ("/deploy ", Then::Type));
    assert_eq!(picked.mention, Some(Mention { written: String::from("/deploy"), of }));

    let file = Offer::File { path: String::from("src/a b.rs") };
    let picked = picks("看 @src", &file);
    let url = String::from("file:///work/src/a b.rs");
    let of = Mentioned::File { url, name: String::from("a b.rs") };
    assert_eq!(picked.text, "看 @src/a b.rs ");
    assert_eq!(picked.mention, Some(Mention { written: String::from("@src/a b.rs"), of }));

    let resource = Offer::Resource(folder().resources[0].clone());
    let picked = picks("读 @gui", &resource);
    assert_eq!((picked.text.as_str(), picked.mention), ("读 @docs:docs://guide ", None));

    for (offer, then) in [
        (Offer::Attach, Then::Attach),
        (Offer::Plan { on: false, enabled: true }, Then::WorkAs(String::from("plan"))),
        (Offer::Plan { on: true, enabled: true }, Then::WorkAs(String::from("build"))),
        (Offer::Agent { name: String::from("writer"), on: false }, Then::WorkAs(String::from("writer"))),
        (Offer::Extensions, Then::ManageExtensions),
    ] {
        let picked = picks("写完 @x", &offer);
        assert_eq!((picked.text.as_str(), picked.then), ("写完 ", then), "{offer:?}");
    }
    let picked = picks("/agents", &Offer::ManageAgents);
    assert_eq!((picked.text.as_str(), picked.then), ("", Then::ManageAgents));
}

/// An engine whose folder has a skill `pdf`, a command `deploy` and one of each called `review`, and which writes
/// down how it was asked.
#[derive(Default)]
struct Naming {
    heard: Mutex<Vec<String>>,
}

impl PromptTransportPort for Naming {
    fn submit(&self, submission: &PromptSubmissionSnapshot) -> PromptAdmission {
        self.heard.lock().unwrap().push(submission.text.clone());
        PromptAdmission::Admitted
    }

    fn called(
        &self,
        directory: &CanonicalDirectory,
        name: &str,
        picked: Option<CallKind>,
    ) -> Result<Option<CallKind>, CallsUnread> {
        assert_eq!(directory, &dir());
        Ok(match name {
            "pdf" => Some(CallKind::Skill),
            "deploy" => Some(CallKind::Command),
            "review" => picked.or(Some(CallKind::Skill)),
            _ => None,
        })
    }

    fn call(&self, _: &PromptSubmissionSnapshot, call: &SlashCall<'_>) -> PromptAdmission {
        self.heard.lock().unwrap().push(format!("{:?} {}({})", call.kind, call.name, call.said));
        PromptAdmission::Admitted
    }
}

impl PromptReconcilePort for Naming {
    fn probe_admitted(&self, _: &SessionId, _: &MessageId) -> ReconcileOutcome {
        ReconcileOutcome::Absent
    }
}

#[test]
fn a_name_the_folder_has_is_called_and_any_other_text_is_sent_as_it_is() {
    let (engine, ids) = (Naming::default(), SequentialIdMint::default());
    let mut sessions = SessionService::new();
    let chat = key(1, Some("ses_1"));
    for text in ["/deploy to staging  now", "/pdf", "/etc/hosts is empty", "/ deploy", "say /deploy"] {
        sessions.apply(Command::EditDraft { key: chat.clone(), text: text.to_owned() }).unwrap();
        sessions.submit_prompt(&chat, dir(), PromptOrigin::Composer, &engine, &ids).unwrap();
    }
    let heard = engine.heard.lock().unwrap().clone();
    let expected = ["Command deploy(to staging  now)", "Skill pdf()", "/etc/hosts is empty", "/ deploy", "say /deploy"];
    assert_eq!(heard, expected);
}

/// What the user picked runs, also when it was changed for the other one of its name, taken out and written again,
/// or kept while the application was closed. A name that nobody picked goes the way of every typed one.
#[test]
fn what_was_picked_is_called_among_several_of_one_name() {
    let (engine, ids) = (Naming::default(), SequentialIdMint::default());
    let mut sessions = SessionService::new();
    let chat = key(1, Some("ses_1"));
    let pick = |origin| {
        let offer = Offer::Command(FolderCommand { name: String::from("review"), description: None, origin });
        pick("/rev", &offer, str::to_owned).unwrap()
    };
    let (command, skill) = (pick(CommandOrigin::Project), pick(CommandOrigin::Skill));
    let edit = |text: &str| Command::EditDraft { key: chat.clone(), text: text.to_owned() };
    let mut send = |steps: Vec<Command>| {
        for step in steps {
            sessions.apply(step).unwrap();
        }
        sessions.submit_prompt(&chat, dir(), PromptOrigin::Composer, &engine, &ids).unwrap();
        engine.heard.lock().unwrap().pop().unwrap()
    };
    let picks = |picked: &Picked| Command::PickOffer { key: chat.clone(), picked: picked.clone() };
    assert_eq!(send(vec![picks(&command), edit("/review the plan")]), "Command review(the plan)");
    assert_eq!(send(vec![picks(&skill), edit("/review the plan")]), "Skill review(the plan)");
    assert_eq!(send(vec![picks(&skill), picks(&command)]), "Command review()", "the last pick");
    assert_eq!(send(vec![picks(&command), edit(""), edit("/review it")]), "Command review(it)", "it is back");
    assert_eq!(send(vec![picks(&command), edit("/deploy it")]), "Command deploy(it)");
    assert_eq!(send(vec![edit("/review it")]), "Skill review(it)", "nobody picked it");
    assert_eq!(send(vec![picks(&command), edit("the /review")]), "the /review");
}

/// An engine that runs a command, loses every answer about it and says of its chat what it is told to say.
struct Losing {
    /// How often it ran, and with which look at its chat it was looked for.
    ran: Mutex<usize>,
    looked: Mutex<Vec<SentCommand>>,
    found: Mutex<ReconcileOutcome>,
}

impl PromptTransportPort for Losing {
    fn submit(&self, submission: &PromptSubmissionSnapshot) -> PromptAdmission {
        panic!("{:?} is a command", submission.text)
    }

    fn called(&self, _: &CanonicalDirectory, _: &str, _: Option<CallKind>) -> Result<Option<CallKind>, CallsUnread> {
        Ok(Some(CallKind::Command))
    }

    fn call(&self, _: &PromptSubmissionSnapshot, _: &SlashCall<'_>) -> PromptAdmission {
        *self.ran.lock().unwrap() += 1;
        ambiguous(AmbiguousCause::Transport)
    }
}

impl PromptReconcilePort for Losing {
    fn probe_admitted(&self, _: &SessionId, message: &MessageId) -> ReconcileOutcome {
        panic!("the engine never heard of {message}")
    }

    fn before_command(&self, _: &PromptSubmissionSnapshot, name: &str) -> Option<SentCommand> {
        let messages = [format!("msg_before_run_{}", *self.ran.lock().unwrap() + 1)].into();
        Some(SentCommand { name: name.to_owned(), messages, ..SentCommand::default() })
    }

    fn probe_command(&self, _: &PromptSubmissionSnapshot, sent: &SentCommand) -> ReconcileOutcome {
        self.looked.lock().unwrap().push(sent.clone());
        *self.found.lock().unwrap()
    }
}

/// The engine would run a command as often as it is asked to. One nobody knows the outcome of never runs again by
/// itself. Sent again by the user it is another one: it is looked for by what its chat had before it ran, and runs
/// unless that says it did already.
#[test]
fn a_command_nobody_heard_of_is_looked_for_before_the_user_runs_it_again() {
    let ids = SequentialIdMint::default();
    let engine =
        Losing { ran: Mutex::default(), looked: Mutex::default(), found: ReconcileOutcome::StillUnknown.into() };
    let mut sessions = SessionService::new();
    let chat = key(1, Some("ses_1"));
    sessions.apply(Command::EditDraft { key: chat.clone(), text: String::from("/deploy now") }).unwrap();
    let mut send = |found: ReconcileOutcome| {
        *engine.found.lock().unwrap() = found;
        let outcome = sessions.submit_prompt(&chat, dir(), PromptOrigin::Composer, &engine, &ids).unwrap();
        let draft = sessions.snapshot().drafts.get(&chat).map(|draft| draft.text.clone());
        (matches!(outcome, SubmitOutcome::Unconfirmed { .. }), *engine.ran.lock().unwrap(), draft)
    };
    let kept = Some(String::from("/deploy now"));
    assert_eq!(send(ReconcileOutcome::StillUnknown), (true, 1, kept.clone()));
    assert_eq!(send(ReconcileOutcome::StillUnknown), (true, 2, kept.clone()), "the user wants it");
    assert_eq!(send(ReconcileOutcome::Absent), (true, 3, kept), "it left nothing");
    assert_eq!(send(ReconcileOutcome::Accepted), (false, 3, None));
    let looked = engine.looked.lock().unwrap();
    assert!(looked[0].messages.contains("msg_before_run_1"), "{looked:?}");
    let before = |sent: &SentCommand| (1..=3).any(|run| sent.messages.contains(&format!("msg_before_run_{run}")));
    assert!(looked.iter().all(before), "{looked:?}");
}

/// The engine takes no id for a command, so what it is known by is on the disk before it goes out: the run after this
/// one asks for it by that, and never by an id nobody has. A stop before it goes out takes it back.
#[test]
fn a_command_is_written_down_with_what_it_is_known_by_before_it_goes_out() {
    let (chat, engine) = (key(1, Some("ses_1")), EngineGeneration::new(1));
    let next = |sessions: &SessionService| {
        let world = OutgoingWorld {
            now_ms: 0,
            current_engine: Some(LiveEngine { generation: engine, fence_taken_back: false }),
            engines: &sessions.snapshot().engines,
            may_start: Some(true),
            blocked_by_call: &|_, _| false,
        };
        let steps = plan_outgoing_steps(&sessions.snapshot().outgoing, &world);
        let [step] = <[OutgoingStep; 1]>::try_from(steps).unwrap();
        step
    };
    let look = SentCommand {
        name: String::from("deploy"),
        messages: [String::from("msg_old")].into(),
        ..SentCommand::default()
    };
    for is_stopped in [false, true] {
        let mut sessions = SessionService::new();
        sessions.apply(Command::EditDraft { key: chat.clone(), text: String::from("/deploy now") }).unwrap();
        let ids = SequentialIdMint::default();
        let sent = sessions.prepare_prompt_submission(&chat, dir(), PromptOrigin::Composer, &ids).unwrap();
        let id = sent.submission().message_id.clone();
        sessions.set_outgoing_model_decided(&id, true);
        let save = OutgoingStep::Save { id: id.clone(), for_engine: Some(engine) };
        let send = OutgoingStep::Send { id: id.clone(), engine };
        for step in [&save, &send] {
            assert_eq!(&next(&sessions), step);
            sessions.begin_outgoing_step(step);
            sessions.settle_outgoing_save(&id, Some(engine), true, 0);
        }
        let looked = PromptReceipt::held_back(HeldBack::Command(look.clone()));
        assert!(sessions.end_outgoing_send(&id, Some(engine), looked, true).pump);
        assert!(sessions.snapshot().call_in(&session("ses_1")).is_some(), "it is on its way all the time");
        assert_eq!(next(&sessions), save);
        sessions.begin_outgoing_step(&save);
        if is_stopped {
            assert!(sessions.stop_call(&session("ses_1")).is_some());
            sessions.settle_outgoing_save(&id, Some(engine), true, 0);
            assert_eq!(next(&sessions), OutgoingStep::ReturnToDraft { id: id.clone() });
            sessions.begin_outgoing_step(&OutgoingStep::ReturnToDraft { id });
            assert_eq!(sessions.snapshot().drafts[&chat].text, "/deploy now");
            assert!(sessions.snapshot().call_in(&session("ses_1")).is_none());
            // No engine ever had it.
            let snapshot = sessions.snapshot();
            assert_eq!((snapshot.submissions.len(), snapshot.outgoing.len(), snapshot.commands.len()), (0, 0, 0));
            let again = sessions.prepare_prompt_submission(&chat, dir(), PromptOrigin::Composer, &ids).unwrap();
            assert_eq!((again.unclear.len(), again.looked()), (0, None), "it goes as if it was never sent");
            continue;
        }
        let written = UnsentTexts::decode(&sessions.snapshot().unsent.encode()).unwrap();
        sessions.settle_outgoing_save(&id, Some(engine), true, 0);
        assert_eq!(next(&sessions), send);
        assert_eq!(sessions.snapshot().prepared(&id).unwrap().looked(), Some(Looked::Kept(&look)));

        let mut later = SessionService::new();
        later.apply(Command::UnsentRead { texts: written }).unwrap();
        let kept = later.snapshot().prepared(&id).unwrap();
        assert_eq!(kept.command(), Some(&look));
        for (found, asked) in [
            (ReconcileOutcome::Accepted, QueuedProbe::Delivered),
            (ReconcileOutcome::Absent, QueuedProbe::Absent),
            (ReconcileOutcome::StillUnknown, QueuedProbe::StillUnknown),
        ] {
            let engine = Losing { ran: Mutex::default(), looked: Mutex::default(), found: found.into() };
            assert_eq!(probe_outgoing(&engine, &kept), asked);
        }

        // Nothing says that it ran, however often that is asked: it is in the composer again, with what the user can do
        // about a message of unknown outcome.
        for asked in 1..=3 {
            assert!(later.snapshot().drafts.is_empty(), "it is asked for the {asked}. time");
            let ask = OutgoingStep::Ask { id: id.clone(), engine, session: session("ses_1") };
            later.begin_outgoing_step(&ask);
            later.settle_outgoing_ask(&id, engine, QueuedProbe::StillUnknown, false, 0);
        }
        later.apply(Command::ChatShown { key: chat.clone() }).unwrap();
        assert_eq!(later.snapshot().drafts[&chat].text, "/deploy now");
        assert!(matches!(later.snapshot().submissions[&id].state, SubmissionState::Unconfirmed { .. }));
    }
}

/// An engine that does not have the chat it is asked about, and takes no id for a command.
struct Without;

impl PromptReconcilePort for Without {
    fn probe_admitted(&self, _: &SessionId, message: &MessageId) -> ReconcileOutcome {
        panic!("a command has no id: {message}")
    }

    fn probe_queued(&self, _: &SessionId, _: &MessageId) -> QueuedProbe {
        QueuedProbe::NoChat
    }

    fn probe_command(&self, _: &PromptSubmissionSnapshot, _: &SentCommand) -> ReconcileOutcome {
        ReconcileOutcome::Absent
    }
}

/// A command is asked for by what its chat had before, and left nothing there. Of the chat it was to begin the engine says
/// all the same that there is none, as of any other first message: what else was written there is not left behind.
#[test]
fn the_chat_a_command_was_to_begin_is_asked_for_as_well() {
    let on = EngineGeneration::new(1);
    for (chat, found) in [(None, QueuedProbe::NoChat), (Some("ses_1"), QueuedProbe::Absent)] {
        let (mut sessions, ids, key) = (SessionService::new(), SequentialIdMint::default(), key(1, chat));
        sessions.apply(Command::EditDraft { key: key.clone(), text: String::from("/deploy now") }).unwrap();
        let sent = sessions.prepare_prompt_submission(&key, dir(), PromptOrigin::Composer, &ids).unwrap();
        let id = sent.submission().message_id.clone();
        let save = OutgoingStep::Save { id: id.clone(), for_engine: Some(on) };
        for step in [&save, &OutgoingStep::Send { id: id.clone(), engine: on }] {
            sessions.begin_outgoing_step(step);
            sessions.settle_outgoing_save(&id, Some(on), true, 0);
        }
        let look = SentCommand { name: String::from("deploy"), ..SentCommand::default() };
        let looked = PromptReceipt::held_back(HeldBack::Command(look.clone()));
        sessions.end_outgoing_send(&id, Some(on), looked, true);
        sessions.begin_outgoing_step(&save);
        sessions.settle_outgoing_save(&id, Some(on), true, 0);
        let sent = sessions.snapshot().prepared(&id).unwrap();
        assert_eq!((sent.command(), probe_outgoing(&Without, &sent)), (Some(&look), found), "{chat:?}");
    }
}

/// While nobody knows whether the engine is still at a command of this run, what comes into the chat proves nothing of
/// the next one either.
#[test]
fn what_comes_while_two_commands_may_run_is_of_neither() {
    let (chat, on) = (key(1, Some("ses_1")), EngineGeneration::new(1));
    let (mut sessions, ids) = (SessionService::new(), SequentialIdMint::default());
    let goes = |sessions: &mut SessionService, text: &str| {
        sessions.apply(Command::EditDraft { key: chat.clone(), text: text.to_owned() }).unwrap();
        let sent = sessions.prepare_prompt_submission(&chat, dir(), PromptOrigin::Composer, &ids).unwrap();
        let id = sent.submission().message_id.clone();
        sessions.begin_outgoing_step(&OutgoingStep::Send { id: id.clone(), engine: on });
        let command = SentCommand { name: text.trim_start_matches('/').to_owned(), ..SentCommand::default() };
        sessions.end_outgoing_send(&id, Some(on), PromptReceipt::held_back(HeldBack::Command(command)), true);
        // What it is known by gets to the disk before it goes.
        sessions.begin_outgoing_step(&OutgoingStep::Save { id: id.clone(), for_engine: Some(on) });
        sessions.settle_outgoing_save(&id, Some(on), true, 0);
        id
    };
    let first = goes(&mut sessions, "/deploy");
    sessions.begin_outgoing_step(&OutgoingStep::Send { id: first.clone(), engine: on });
    let receipt = PromptReceipt {
        probed: Some(ReconcileOutcome::StillUnknown),
        ..PromptReceipt::from(ambiguous(AmbiguousCause::Timeout))
    };
    sessions.end_outgoing_send(&first, Some(on), receipt, true);
    assert!(known(&sessions, &first).has_made("msg_new", false));
    let second = goes(&mut sessions, "/review");
    for (id, name) in [(&first, "deploy"), (&second, "review")] {
        let command = known(&sessions, id);
        assert_eq!((command.name.as_str(), command.has_made("msg_new", false)), (name, false));
        assert!(command.has_made("msg_new", true), "its own name says it");
    }
}

/// Two windows send a command to one chat, and what the first makes comes after the second had looked at it. Nobody takes
/// that for the second one, which never went out: neither while both are of this run, nor where the first one is of an
/// earlier run. Only one that was not handed to any engine then makes nothing any more.
#[test]
fn what_another_command_makes_is_no_sign_of_one_that_never_went_out() {
    let (chat, on) = (|window| key(window, Some("ses_1")), EngineGeneration::new(1));
    let ids = SequentialIdMint::default();
    let types = |sessions: &mut SessionService, window, text: &str| {
        sessions.apply(Command::EditDraft { key: chat(window), text: text.to_owned() }).unwrap();
        let sent = sessions.prepare_prompt_submission(&chat(window), dir(), PromptOrigin::Composer, &ids).unwrap();
        sent.submission().message_id.clone()
    };
    let looks = |sessions: &mut SessionService, id: &MessageId, name: &str| {
        sessions.begin_outgoing_step(&OutgoingStep::Save { id: id.clone(), for_engine: Some(on) });
        sessions.settle_outgoing_save(id, Some(on), true, 0);
        sessions.begin_outgoing_step(&OutgoingStep::Send { id: id.clone(), engine: on });
        let command = SentCommand { name: name.to_owned(), messages: ["msg_old".into()].into(), ..Default::default() };
        sessions.end_outgoing_send(id, Some(on), PromptReceipt::held_back(HeldBack::Command(command)), true);
    };
    let is_written = |sessions: &mut SessionService, id: &MessageId| {
        sessions.begin_outgoing_step(&OutgoingStep::Save { id: id.clone(), for_engine: Some(on) });
        sessions.settle_outgoing_save(id, Some(on), true, 0);
    };
    let next_run = |sessions: &SessionService| {
        let texts = UnsentTexts::decode(&sessions.snapshot().unsent.encode()).unwrap();
        let mut next = SessionService::new();
        next.apply(Command::UnsentRead { texts }).unwrap();
        next
    };
    let cases = [
        ("before the second one", false, true, true),
        ("after the second one is written down", false, true, false),
        ("in the run before", true, true, true),
        ("in the run before, or was about to", true, true, false),
        ("never", true, false, false),
        ("in the run before, and left nothing", true, false, true),
    ];
    for (what, is_of_before, went_out, is_seen_to) in cases {
        let mut sessions = SessionService::new();
        let first = types(&mut sessions, 1, "/init");
        looks(&mut sessions, &first, "init");
        if went_out || is_seen_to {
            is_written(&mut sessions, &first);
        }
        if is_seen_to {
            sessions.begin_outgoing_step(&OutgoingStep::Send { id: first.clone(), engine: on });
        }
        if is_of_before {
            sessions = next_run(&sessions);
            // No engine is asked for one it never got.
            let is_here = sessions.snapshot().outgoing[&first].place.is_here();
            assert_eq!(is_here, !(went_out || is_seen_to), "{what}");
        }
        let asked = |sessions: &mut SessionService, found: QueuedProbe| {
            let ask = OutgoingStep::Ask { id: first.clone(), engine: on, session: session("ses_1") };
            sessions.begin_outgoing_step(&ask);
            sessions.settle_outgoing_ask(&first, on, found, false, 0);
        };
        if is_seen_to && !went_out {
            asked(&mut sessions, QueuedProbe::Absent);
        }
        let second = types(&mut sessions, 2, "/review");
        looks(&mut sessions, &second, "review");
        is_written(&mut sessions, &second);
        for (sessions, when) in [(&sessions, "now"), (&next_run(&sessions), "after a restart")] {
            let of = |id| known(sessions, id).has_made("msg_init", false);
            assert_eq!((of(&first), of(&second)), (false, !went_out), "the first one went out {what}: {when}");
        }

        // It goes out all the same: what its chat has is what it was.
        let engine = Looking;
        let sent = sessions.snapshot().prepared(&second).unwrap();
        let receipt = send_prepared(&engine, sent.submission(), sent.looked());
        assert_eq!((receipt.held_back, receipt.admission), (None, PromptAdmission::Admitted), "{what}");
        let others = |command: &SentCommand| command.others.keys().cloned().collect::<Vec<_>>();
        assert_eq!(receipt.command.as_ref().map(others), Some(others(&known(&sessions, &second))), "{what}");
        if went_out {
            continue;
        }

        // Sent again it is another one, which looks at its chat itself.
        if is_seen_to {
            (1..=3).for_each(|_| asked(&mut sessions, QueuedProbe::StillUnknown));
        } else {
            sessions.finish_outgoing_return_to_draft(&first);
        }
        sessions.apply(Command::ChatShown { key: chat(3) }).unwrap();
        assert_eq!(sessions.snapshot().drafts[&chat(3)].text, "/init");
        let again = sessions.prepare_prompt_submission(&chat(3), dir(), PromptOrigin::Composer, &ids).unwrap();
        assert_eq!(again.looked(), None, "{what}");
    }
}

/// What the message `id` went out as.
fn known(sessions: &SessionService, id: &MessageId) -> SentCommand {
    sessions.snapshot().command_of(id).unwrap().clone()
}

/// An engine that runs every command, in a chat that has one message.
struct Looking;

impl PromptTransportPort for Looking {
    fn submit(&self, submission: &PromptSubmissionSnapshot) -> PromptAdmission {
        panic!("{:?} is a command", submission.text)
    }

    fn called(&self, _: &CanonicalDirectory, _: &str, _: Option<CallKind>) -> Result<Option<CallKind>, CallsUnread> {
        Ok(Some(CallKind::Command))
    }

    fn call(&self, _: &PromptSubmissionSnapshot, _: &SlashCall<'_>) -> PromptAdmission {
        PromptAdmission::Admitted
    }
}

impl PromptReconcilePort for Looking {
    fn probe_admitted(&self, _: &SessionId, message: &MessageId) -> ReconcileOutcome {
        panic!("the engine never heard of {message}")
    }

    fn before_command(&self, _: &PromptSubmissionSnapshot, name: &str) -> Option<SentCommand> {
        Some(SentCommand { name: name.to_owned(), messages: ["msg_old".into()].into(), ..Default::default() })
    }
}

/// The check the user asks for is as good: a command that left nothing was not sent, and one that did was.
#[test]
fn the_check_of_a_command_ends_what_nobody_knew() {
    let ids = SequentialIdMint::default();
    for (found, state) in [
        (ReconcileOutcome::StillUnknown, Some(SubmissionState::Unconfirmed { cause: AmbiguousCause::Transport })),
        (ReconcileOutcome::Absent, Some(SubmissionState::Rejected { error: DefiniteSendError::Conflict })),
        (ReconcileOutcome::Accepted, None),
    ] {
        let engine =
            Losing { ran: Mutex::default(), looked: Mutex::default(), found: ReconcileOutcome::StillUnknown.into() };
        let mut sessions = SessionService::new();
        let chat = key(1, Some("ses_1"));
        sessions.apply(Command::EditDraft { key: chat.clone(), text: String::from("/deploy now") }).unwrap();
        sessions.submit_prompt(&chat, dir(), PromptOrigin::Composer, &engine, &ids).unwrap();
        let message = sessions.snapshot().latest_submission(&chat).unwrap().submission.message_id.clone();
        *engine.found.lock().unwrap() = found;
        assert_eq!(sessions.reconcile(&message, &engine), Ok(found));
        assert_eq!(sessions.snapshot().latest_submission(&chat).map(|record| record.state), state);
        assert_eq!(sessions.snapshot().drafts.contains_key(&chat), found != ReconcileOutcome::Accepted);
    }
}

/// A chat with the text `text` on its way, and its message.
fn on_its_way(chat: &DraftKey, text: &str) -> (SessionService, MessageId) {
    let mut sessions = SessionService::new();
    sessions.apply(Command::EditDraft { key: chat.clone(), text: text.to_owned() }).unwrap();
    let sent =
        sessions.prepare_prompt_submission(chat, dir(), PromptOrigin::Composer, &SequentialIdMint::default()).unwrap();
    let message = sent.submission().message_id.clone();
    sessions.begin_prompt_submission(sent);
    (sessions, message)
}

/// The engine says nothing of what a message calls before that is done. Until then its chat is at work, and it is being
/// stopped once the user asked for that.
#[test]
fn a_chat_is_at_work_with_what_a_message_calls_though_its_engine_says_that_it_rests() {
    let chat = key(1, Some("ses_1"));
    let rests = |sessions: &mut SessionService| {
        sessions.apply_history(session("ses_1"), history(1, 1, Vec::new(), HistoryExecution::Idle)).unwrap();
    };
    let (mut sessions, _) = on_its_way(&chat, "/deploy now");
    let running = ExecutionStatus::Running { turn_id: None };
    assert_eq!(sessions.snapshot().execution(&chat), running, "its engine said nothing yet");
    rests(&mut sessions);
    assert_eq!(sessions.snapshot().execution(&chat), running);
    assert!(sessions.stop_call(&session("ses_1")).is_some());
    assert_eq!(sessions.snapshot().execution(&chat), ExecutionStatus::Stopping);
    // A message that calls nothing begins a turn, and of that the engine says itself how far it is.
    let (mut sessions, _) = on_its_way(&chat, "deploy now");
    rests(&mut sessions);
    assert_eq!(sessions.snapshot().execution(&chat), ExecutionStatus::Idle);
}

/// The engine takes no id with a command, and a chat gets messages from others too: a subagent that is done, another
/// command. None of them says that this one went out. Its answer does, and one without an answer is looked for.
#[test]
fn only_its_answer_says_what_became_of_a_command() {
    let chat = key(1, Some("ses_1"));
    let echo = |id: &str| TimelineEvent::MessageStarted { message_id: mid(id), role: MessageRole::User, turn_id: None };
    let user = |id: &str| message(id, MessageRole::User, Vec::new());
    let read = |sessions: &mut SessionService, ids: &[&str]| {
        let snapshot = history(1, 1, ids.iter().map(|id| user(id)).collect(), HistoryExecution::Idle);
        sessions.apply_history(session("ses_1"), snapshot).unwrap();
    };
    let (mut sessions, sent) = on_its_way(&chat, "/deploy now");
    assert_eq!(sessions.snapshot().call_in(&session("ses_1")).map(|call| &call.submission.message_id), Some(&sent));
    read(&mut sessions, &["msg_old"]);
    sessions.apply_live_event(session("ses_1"), live(1, 2, echo("msg_notice")));
    assert!(sessions.snapshot().call_in(&session("ses_1")).is_some(), "it is still on its way");
    assert_eq!(sessions.take_lost(), []);
    let outcome = sessions.settle_prompt_submission(&sent, definite(DefiniteSendError::InvalidRequest).into());
    assert!(matches!(outcome, Ok(SubmitOutcome::Rejected { .. })), "{outcome:?}");
    assert_eq!(sessions.snapshot().drafts[&chat].text, "/deploy now", "it is there to be sent again");

    let (mut sessions, sent) = on_its_way(&chat, "/deploy now");
    let command = SentCommand { name: String::from("deploy"), ..SentCommand::default() };
    let unheard = PromptReceipt {
        probed: Some(ReconcileOutcome::StillUnknown),
        command: Some(command),
        ..ambiguous(AmbiguousCause::Transport).into()
    };
    sessions.settle_prompt_submission(&sent, unheard).unwrap();
    assert_eq!(sessions.take_lost(), []);
    read(&mut sessions, &["msg_old"]);
    assert_eq!((sessions.take_lost(), sessions.take_lost()), (vec![sent.clone()], Vec::new()), "asked for once");
    sessions.apply_live_event(session("ses_2"), live(1, 2, echo("msg_run")));
    assert_eq!(sessions.take_lost(), [], "another chat says nothing about it");
    sessions.apply_live_event(session("ses_1"), live(1, 2, echo("msg_run")));
    assert_eq!(sessions.take_lost(), std::slice::from_ref(&sent));
    assert_eq!(sessions.snapshot().unsettled().count(), 1, "until it is found");
    sessions.settle_reconcile_probe(&sent, ReconcileOutcome::Accepted).unwrap();
    assert!(sessions.snapshot().submissions.is_empty() && !sessions.snapshot().drafts.contains_key(&chat));
}

/// What a command made is what the user sent as that command. What the chat had before it, what another chat has
/// and what was written here by somebody else is not.
#[test]
fn a_message_is_known_as_the_command_it_was_made_of() {
    let chat = key(1, Some("ses_1"));
    let (mut sessions, sent) = on_its_way(&chat, "/deploy now");
    let sent_as = |sessions: &SessionService, chat: &str, id: &str| {
        sessions.snapshot().sent_as(&session(chat), &mid(id)).map(|message| message.as_str().to_owned())
    };
    assert_eq!(sent_as(&sessions, "ses_1", "msg_run"), None);
    let command =
        SentCommand { name: String::from("deploy"), messages: ["msg_old".to_owned()].into(), ..Default::default() };
    let receipt = PromptReceipt { command: Some(command), ..PromptAdmission::Admitted.into() };
    sessions.settle_prompt_submission(&sent, receipt).unwrap();
    let known = Some(sent.as_str().to_owned());
    assert_eq!(
        (sent_as(&sessions, "ses_1", "msg_run"), sent_as(&sessions, "ses_1", sent.as_str())),
        (known.clone(), known)
    );
    for (chat, id) in
        [("ses_1", "msg_old"), ("ses_2", "msg_run"), ("ses_1", "msg_00000000abcd_0000000000000001_000000000001")]
    {
        assert_eq!(sent_as(&sessions, chat, id), None, "{id} of {chat}");
    }

    // The next one was pressed later, whatever its id says: the clock was turned back.
    sessions.apply(Command::EditDraft { key: chat.clone(), text: String::from("/review") }).unwrap();
    let earlier = TimestampedIdMint::new(0, 1);
    let next = sessions.prepare_prompt_submission(&chat, dir(), PromptOrigin::Composer, &earlier).unwrap();
    let next = next.submission().message_id.clone();
    assert!(next < sent);
    sessions.begin_prompt_submission(sessions.snapshot().prepared(&next).unwrap());
    let messages = ["msg_old".to_owned(), "msg_run".to_owned()].into();
    let command = SentCommand { name: String::from("review"), messages, ..Default::default() };
    let receipt = PromptReceipt { command: Some(command), ..PromptAdmission::Admitted.into() };
    sessions.settle_prompt_submission(&next, receipt).unwrap();
    assert_eq!(sent_as(&sessions, "ses_1", "msg_reviews"), Some(next.as_str().to_owned()));
    assert_eq!(sent_as(&sessions, "ses_1", "msg_run"), Some(sent.as_str().to_owned()));
}

/// A stopped command that did nothing was not sent, and its text is there to be sent again. What it did before the
/// stop stays, and one nobody knows of is as unknown as before.
#[test]
fn a_stopped_command_gives_its_text_back_unless_it_ran() {
    let chat = key(1, Some("ses_1"));
    let command = Some(SentCommand { name: String::from("deploy"), ..SentCommand::default() });
    let lost = |probed| PromptReceipt {
        probed: Some(probed),
        command: command.clone(),
        ..ambiguous(AmbiguousCause::Transport).into()
    };
    for (receipt, is_taken_back) in [
        (lost(ReconcileOutcome::Absent), true),
        (definite(DefiniteSendError::Conflict).into(), true),
        (lost(ReconcileOutcome::StillUnknown), false),
        (lost(ReconcileOutcome::Accepted), false),
        (PromptAdmission::Admitted.into(), false),
    ] {
        let (mut sessions, sent) = on_its_way(&chat, "/deploy now");
        assert!(!sessions.settle_stopped(&sent, &receipt), "nobody stopped it");
        let stop = EngineControl::StopCommand { session: session("ses_1"), message: sent.clone() };
        assert_eq!((sessions.stop_call(&session("ses_1")), sessions.stop_call(&session("ses_1"))), (Some(stop), None));
        assert_eq!(sessions.settle_stopped(&sent, &receipt), is_taken_back, "{receipt:?}");
        assert_eq!(sessions.snapshot().submissions.is_empty(), is_taken_back);
        let in_composer = sessions.snapshot().drafts.get(&chat).map(|draft| draft.text.as_str());
        assert_eq!(in_composer, is_taken_back.then_some("/deploy now"));
    }
    let (mut sessions, _) = on_its_way(&chat, "deploy now");
    assert_eq!(sessions.stop_call(&session("ses_1")), None, "it calls nothing");
}

/// What the engine asks for the command that starts a chat names that chat: the window shows it from then on.
#[test]
fn a_chat_begins_with_what_its_first_command_asks() {
    let slot = key(1, None);
    let (mut sessions, sent) = on_its_way(&slot, "/deploy now");
    let begun = sessions.snapshot().session_of(&slot).unwrap();
    sessions.chat_has_begun(&session("ses_other"));
    assert!(sessions.take_started_chats().is_empty());
    sessions.chat_has_begun(&begun);
    let started: Vec<_> = sessions.take_started_chats().into_iter().map(|chat| (chat.slot, chat.session)).collect();
    assert_eq!(started, [(slot, begun.clone())]);
    let chat = key(1, Some(begun.as_str()));
    assert_eq!(sessions.snapshot().latest_submission(&chat).map(|record| &record.submission.message_id), Some(&sent));
    let on_its_way = sessions.snapshot().on_its_way(&chat);
    assert_eq!(on_its_way.iter().map(|sent| sent.said.text.as_str()).collect::<Vec<_>>(), ["/deploy now"]);
}

/// A prompt that is held back before the engine is no submission, unless it went out before: that it may have arrived is
/// not forgotten, nor that a message may have whose words it says.
#[test]
fn holding_a_prompt_back_forgets_nothing_of_it() {
    let unknown = Some(SubmissionState::Unconfirmed { cause: AmbiguousCause::Timeout });
    for (behind, before, held) in [("", vec![], unknown), ("\n\nand another", vec![0_usize], None)] {
        let (engine, ids) = (
            ScriptedEngine::new([ambiguous(AmbiguousCause::Timeout)], ReconcileOutcome::StillUnknown),
            SequentialIdMint::default(),
        );
        let mut sessions = SessionService::new();
        let chat = key(1, Some("ses_1"));
        let hold_back = |sessions: &mut SessionService| {
            let sent = sessions.prepare_prompt_submission(&chat, dir(), PromptOrigin::Composer, &ids).unwrap();
            let (message, unclear) = (sent.submission().message_id.clone(), sent.unclear.clone());
            sessions.begin_prompt_submission(sent);
            sessions.prompt_not_sent(&message);
            let state = sessions.snapshot().submissions.get(&message).map(|record| record.state);
            (state, unclear.into_iter().map(|sent| sent.submission.message_id).collect::<Vec<_>>())
        };
        let says = |sessions: &mut SessionService, text: String| {
            sessions.apply(Command::EditDraft { key: chat.clone(), text }).unwrap();
        };
        says(&mut sessions, String::from("/etc/hosts is empty"));
        assert_eq!(hold_back(&mut sessions), (None, vec![]));
        sessions.submit_prompt(&chat, dir(), PromptOrigin::Composer, &engine, &ids).unwrap();
        let first = engine.sent_ids()[0].clone();
        says(&mut sessions, format!("/etc/hosts is empty{behind}"));
        for _ in 0..2 {
            let before = before.iter().map(|_| first.clone()).collect::<Vec<_>>();
            assert_eq!(hold_back(&mut sessions), (held, before), "{behind:?}");
            let shown = sessions.snapshot().composed_submission(&chat).map(|sent| sent.submission.message_id.clone());
            assert_eq!(shown.as_ref(), Some(&first), "{behind:?}: the page still says that nobody knows");
        }
    }
}

/// The first message of a new chat that is held back starts none: there is no chat yet for anybody to see.
#[test]
fn a_first_prompt_that_is_held_back_starts_no_chat() {
    let (engine, ids) = (ScriptedEngine::new([], ReconcileOutcome::Absent), SequentialIdMint::default());
    let mut sessions = SessionService::new();
    let slot = key(1, None);
    sessions.apply(Command::EditDraft { key: slot.clone(), text: String::from("read it") }).unwrap();
    let sent = sessions.prepare_prompt_submission(&slot, dir(), PromptOrigin::Composer, &ids).unwrap();
    let message = sent.submission().message_id.clone();
    sessions.begin_prompt_submission(sent);
    let chats = |sessions: &SessionService| sessions.snapshot().chats_in(&dir(), "").len();
    assert_eq!(chats(&sessions), 1);
    sessions.prompt_not_sent(&message);
    assert_eq!((chats(&sessions), sessions.snapshot().last_agents.len()), (0, 0));
    sessions.submit_prompt(&slot, dir(), PromptOrigin::Composer, &engine, &ids).unwrap();
    assert_eq!(chats(&sessions), 1);
}

/// What was picked goes along with the message while its text still says it, once, and with the next message
/// only what is picked for that.
#[test]
fn what_was_picked_goes_along_with_the_text_that_says_it() {
    let (engine, ids) = (ScriptedEngine::new([], ReconcileOutcome::Absent), SequentialIdMint::default());
    let mut sessions = SessionService::new();
    let chat = key(1, Some("ses_1"));
    let picks = |sessions: &mut SessionService, more: &str, offer: &Offer| {
        let text = sessions.snapshot().drafts.get(&chat).map(|draft| draft.text.clone()).unwrap_or_default() + more;
        sessions.apply(Command::EditDraft { key: chat.clone(), text: text.clone() }).unwrap();
        let picked = pick(&text, offer, |path| format!("file:///work/{path}")).unwrap();
        sessions.apply(Command::PickOffer { key: chat.clone(), picked }).unwrap();
    };
    let general = Offer::Subagent { name: String::from("general"), description: None };
    let file = |path: &str| Offer::File { path: path.to_owned() };
    picks(&mut sessions, "请 🚀 @gen", &general);
    picks(&mut sessions, "看 @a", &file("src/a.rs"));
    picks(&mut sessions, "和 @a", &file("src/a.rs"));
    picks(&mut sessions, "不看 @b", &file("b.rs"));
    let text = sessions.snapshot().drafts[&chat].text.clone();
    assert_eq!(text, "请 🚀 @general 看 @src/a.rs 和 @src/a.rs 不看 @b.rs ");
    let text = text.replace("不看 @b.rs ", "吧");
    sessions.apply(Command::EditDraft { key: chat.clone(), text: text.clone() }).unwrap();
    // Taken out and put back, it is mentioned as before.
    sessions.apply(Command::EditDraft { key: chat.clone(), text: text + " @b.rs" }).unwrap();
    sessions.submit_prompt(&chat, dir(), PromptOrigin::Composer, &engine, &ids).unwrap();
    sessions.apply(Command::EditDraft { key: chat.clone(), text: String::from("@general again") }).unwrap();
    sessions.submit_prompt(&chat, dir(), PromptOrigin::Composer, &engine, &ids).unwrap();

    let sent = engine.sent.lock().unwrap().clone();
    let agent = PromptPartSnapshotV1::Agent {
        name: String::from("general"),
        start: 5,
        end: 13,
        text: String::from("@general"),
    };
    let file = |path: &str, name: &str| PromptPartSnapshotV1::File {
        mime: String::from("text/plain"),
        url: format!("file:///work/{path}"),
        filename: Some(name.to_owned()),
    };
    let first = vec![agent, file("src/a.rs", "a.rs"), file("b.rs", "b.rs")];
    assert_eq!((sent[0].parts.clone(), sent[1].parts.clone()), (first, Vec::new()));
}

/// What goes along is what the reader of the text sees in it: nothing by the beginning of another name, and of two
/// things of one name no more than are there.
#[test]
fn a_text_mentions_what_it_names_whole() {
    let file = |name: &str| {
        let of = Mentioned::File { url: format!("file:///work/{name}"), name: name.to_owned() };
        Mention { written: format!("@{name}"), of }
    };
    let general = |of| Mention { written: String::from("@general"), of };
    let agent = general(Mentioned::Subagent { name: String::from("general") });
    let folder = general(Mentioned::File { url: String::from("file:///work/general"), name: String::from("general") });
    let picked = [file("notes.md"), file("notes.md.txt"), file("笔记 一.md"), agent.clone(), folder.clone()];
    let seen = |text: &str| -> Vec<(usize, Mention)> {
        mentioned_in(text, &picked).into_iter().map(|(at, mention)| (at, mention.clone())).collect()
    };
    let notes = |at: usize| vec![(at, file("notes.md"))];
    assert_eq!(seen("@notes.md.txt "), [(0, file("notes.md.txt"))]);
    assert_eq!(seen("@notes.md.txt and @notes.md"), [(18, file("notes.md")), (0, file("notes.md.txt"))]);
    for text in ["@notes.md", "@notes.md.", "@notes.md, then", "@notes.md看看", "@notes.md. Then", "(@notes.md)"] {
        assert_eq!(seen(text), notes(text.find('@').unwrap()), "{text}");
    }
    for text in
        ["@notes.md2", "@notes.md_old", "@notes.md.bak", "@notes.md/x", "@notes.md-1", "notes.md", "@Notes.md", "@"]
    {
        assert_eq!(seen(text), [], "{text}");
    }
    assert_eq!(seen("读 @笔记 一.md 吧"), [(4, file("笔记 一.md"))]);
    assert_eq!(seen("@general"), [(0, folder.clone())], "the last pick is the one that is left");
    assert_eq!(seen("@general @general"), [(0, agent), (9, folder)]);
}

/// The chat works as the agent that was picked for it, in every message from then on.
#[test]
fn a_picked_agent_gets_the_messages() {
    let (engine, ids) = (ScriptedEngine::new([], ReconcileOutcome::Absent), SequentialIdMint::default());
    let mut sessions = SessionService::new();
    let chat = key(1, Some("ses_1"));
    assert_eq!(sessions.works_as(&chat), ENGINE_AGENT);
    let mut turns = |on: bool| {
        let picked = pick("@", &Offer::Plan { on, enabled: true }, str::to_owned).unwrap();
        sessions.apply(Command::PickOffer { key: chat.clone(), picked }).unwrap();
        for text in ["one", "two"] {
            sessions.apply(Command::EditDraft { key: chat.clone(), text: text.to_owned() }).unwrap();
            sessions.submit_prompt(&chat, dir(), PromptOrigin::Composer, &engine, &ids).unwrap();
        }
        sessions.works_as(&chat)
    };
    assert_eq!((turns(false), turns(true)), (String::from(PLAN_AGENT), String::from(ENGINE_AGENT)));
    let sent = engine.sent.lock().unwrap();
    let agents: Vec<Option<&str>> = sent.iter().map(|sent| sent.agent.as_deref()).collect();
    assert_eq!(agents[..2], [Some(PLAN_AGENT); 2]);
    assert!(agents[2..].iter().all(|agent| agent.is_none_or(|agent| agent == ENGINE_AGENT)), "{agents:?}");
}
