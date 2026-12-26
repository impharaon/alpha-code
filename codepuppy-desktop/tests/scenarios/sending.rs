//! Scenario (T03, T05, T14, T15, RT-07): one press sends what stood in the window when it was pressed, once.
//! That holds in every start of the application, whatever it knows of the engine by then: the data root is
//! the one the application left, and nobody writes into it for it. A message that waits for the engine says
//! so, can be taken back like a running answer, and comes back whole with its reason when it cannot go out.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/wave1.rs"]
mod fixtures;
#[path = "../support/production.rs"]
mod production;
#[path = "../support/desktop.rs"]
mod support;
#[path = "../support/wave2.rs"]
mod wave2;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use codepuppy_account::Command as AccountCommand;
use codepuppy_contracts::entities::{MessageId, SessionId, WindowId};
use codepuppy_contracts::layout::{BuildChannel, LayoutKey};
use codepuppy_contracts::models::{
    EngineModelFacts, EngineModelRef, ModelId, ModelSource, PreflightBlockReason, ProviderId, SelectedInvalidReason,
    SendBlockReason,
};
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_contracts::primitives::{LeaseOwner, Redacted};
use codepuppy_contracts::runtime::ActivationReason;
use codepuppy_contracts::session::PromptPartSnapshotV1;
use codepuppy_desktop::composition::engine::EngineDemand;
use codepuppy_desktop::{ComposedHost, CompositionProfile, DesktopHost, HostConfig, Place, Surface, WindowShell};
use codepuppy_models::custom_providers::CustomProviderEdit;
use codepuppy_models::{CatalogError, EngineModelsSnapshot, RegistrationSource};
use codepuppy_session::timeline::{EventSeq, HistoryExecution, HistorySnapshot};
use codepuppy_session::{AttachmentRef, LastModel};
use codepuppy_ui::host::{Ime, Runtime};
use codepuppy_ui::{Message, Node};
use feature_conversation::{FeatureAction as ConversationAction, HELD, STOP};
use feature_models::FeatureAction as ModelsAction;
use fixtures::endpoint;
use production::*;
use support::*;

const CHAT: &str = "deepseek-chat";
const REASONER: &str = "deepseek-reasoner";

/// One run of the application over a data root, with everything it holds restored.
struct Run {
    rt: Runtime<WindowShell>,
    window: WindowId,
    host: DesktopHost,
}

/// The computer of these runs: its engine offers `models` of the provider the user has a key of.
fn computer(models: &[&str]) -> Outside {
    let outside = Outside::new(CountingEngine::managed());
    outside.engine.registers(&models.iter().map(|model| (BYOK, *model)).collect::<Vec<_>>());
    outside
}

/// The catalog this build knows names both models of these tests.
fn config(outside: &Outside) -> HostConfig {
    let mut config = outside.config();
    let provider = &mut config.catalog.catalog.as_mut().unwrap().byok_providers[0];
    let meta = provider.model_meta.values().next().unwrap().clone();
    provider.model_meta.insert(ModelId::new(REASONER).unwrap(), meta);
    config
}

/// Starts the application on `root` and opens its window on `surface`. The engine that is warmed up runs then,
/// or did not come up.
fn begin(outside: &Outside, root: &TempRoot, surface: Surface) -> Run {
    begin_with(outside, root, surface, 0)
}

/// [`begin`] while the starts are held: the engine that is warmed up is all that is still on its way.
fn begin_held(outside: &Outside, root: &TempRoot, surface: Surface) -> Run {
    begin_with(outside, root, surface, 1)
}

fn begin_with(outside: &Outside, root: &TempRoot, surface: Surface, on_its_way: usize) -> Run {
    let host = outside.compose(root, CompositionProfile::Production).unwrap().desktop_host(config(outside));
    let (window, rt) = open_drawn(&host, surface);
    poll_until(&host, "the restore", |host| host.schedule_l2_restore() && host.pending_background_jobs() == on_its_way);
    Run { rt, window, host }
}

/// Saves the user's own key of the provider, as the page does: off the thread that draws.
fn save_own_key(host: &DesktopHost) {
    let (provider, api_key) = (ProviderId::new("deepseek").unwrap(), Redacted::new(String::from("sk-own")));
    let account = host.account_service().unwrap();
    std::thread::spawn(move || account.apply(AccountCommand::SetByokKey { provider, api_key }).unwrap())
        .join()
        .unwrap();
    host.account_changed();
}

/// Two runs: in the first one the user saves a key, and the engine that is warmed up in the second one reads
/// it. What that one registers is known in the next run.
fn run_with_a_key(outside: &Outside, root: &TempRoot) {
    let run = begin(outside, root, Surface::Models);
    save_own_key(&run.host);
    run.ends();
    let run = begin(outside, root, Surface::Models);
    run.host.models_action(run.window, ModelsAction::TogglePicker).unwrap();
    poll_until(&run.host, "the models of the engine", |host| {
        host.models_snapshot().engine.facts != EngineModelFacts::NotReady && host.pending_background_jobs() == 0
    });
    run.ends();
}

impl Run {
    fn pick(&self, model: &str) {
        let model = model_key(ModelSource::Byok, BYOK, model);
        self.host.models_action(self.window, ModelsAction::Select(model)).unwrap();
    }

    fn converse(&self, action: ConversationAction) {
        self.host.conversation_action(self.window, action).unwrap();
    }

    /// Attaches the file `file` of `folder`, which is there from now on.
    fn attach(&self, folder: &Path, file: &str) {
        let path = folder.join(file);
        std::fs::write(&path, file).unwrap();
        let url = format!("file://{}", path.display());
        let attachment = AttachmentRef { mime: String::new(), url, filename: Some(file.to_owned()) };
        self.host.attach_to_draft(self.window, attachment, None).unwrap();
    }

    fn shows(&self, key: &str) -> bool {
        self.host.page(self.window).unwrap().find(key).is_some()
    }

    fn draft(&self) -> String {
        self.host.draft(self.window)
    }

    /// Whether the window says `message` beside its page.
    fn tells(&self, message: Message) -> bool {
        let told = self.host.place(self.window, Place::Notices);
        told.is_some_and(|told| format!("{told:?}").contains(message.key()))
    }

    /// Waits until the engine was given `texts` in all and nothing else is on its way.
    fn has_sent(&self, outside: &Outside, texts: &[&str]) {
        let sent = || -> Vec<String> {
            outside.engine.prompts.submitted().into_iter().map(|prompt| prompt.text).collect::<Vec<_>>()
        };
        poll_until(&self.host, &format!("sending {:?}", texts.last()), |_| sent().len() >= texts.len());
        self.host.flush_background();
        assert_eq!(sent(), texts);
        assert_eq!(self.host.job_error(self.window), None);
    }

    /// Waits until the message no longer waits, whatever became of it.
    fn stops_waiting(&self) {
        poll_until(&self.host, "the end of the wait", |host| host.pending_background_jobs() == 0 && !self.shows(HELD));
    }

    fn ends(self) {
        let Self { rt, host, .. } = self;
        let diagnostics = host.runtime_diagnostics();
        assert_eq!((diagnostics.frame().sync_network(), diagnostics.frame().blocking_io()), (0, 0));
        drop((rt, host));
    }
}

/// What the last run registered, as a port that answers once `gate` lets it.
struct SlowRegistration {
    gate: Arc<StepGate>,
    registered: EngineModelsSnapshot,
}

impl RegistrationSource for SlowRegistration {
    fn snapshot(&self) -> Result<EngineModelsSnapshot, CatalogError> {
        self.gate.pass();
        Ok(self.registered.clone())
    }
}

/// A run whose stored models are read only once the gate opens, after the user saved a key and picked a
/// model.
fn begin_with_slow_models(outside: &Outside, root: &TempRoot) -> (Run, Arc<StepGate>) {
    let earlier = begin(outside, root, Surface::Conversation);
    save_own_key(&earlier.host);
    earlier.ends();
    let gate = Arc::new(StepGate::default());
    let mut composed = outside.compose(root, CompositionProfile::Production).unwrap();
    let registered = ready(&[(BYOK, CHAT), (BYOK, REASONER)]);
    composed.environment.registration = Some(Box::new(SlowRegistration { gate: Arc::clone(&gate), registered }));
    let host = composed.desktop_host(config(outside));
    let (window, rt) = open_drawn(&host, Surface::Conversation);
    let run = Run { rt, window, host };
    run.pick(CHAT);
    (run, gate)
}

#[test]
fn one_press_sends_the_message_in_the_first_start_and_in_every_later_one() {
    let root = TempRoot::new("send-once", BuildChannel::Dev);
    let outside = computer(&[CHAT]);
    let texts = ["in the very first start", "in the next one", "after the configuration changed"];
    for (start, text) in texts.into_iter().enumerate() {
        // The press comes before the engine that is warmed up runs.
        let starts = outside.engine.hold_starts();
        let run = begin_held(&outside, &root, Surface::Conversation);
        if start == 0 {
            save_own_key(&run.host);
        }
        run.pick(CHAT);
        press_send(&run.host, run.window, text);
        run.host.poll_background();
        assert_eq!(outside.engine.prompts.submitted().len(), start, "it waits for that one");
        starts.open();
        run.has_sent(&outside, &texts[..=start]);
        assert_eq!((run.draft().as_str(), run.shows(HELD)), ("", false));
        assert_eq!(engine_asked_for(&run.host), [ActivationReason::Prewarm], "and starts no other");
        assert_eq!(outside.engine.start_count(), start + 1);
        if start == 1 {
            let added = CustomProviderEdit::Add(endpoint("acme", "https://api.acme.test/v1"));
            run.host.edit_custom_providers(added).unwrap();
        }
        run.ends();
    }
}

#[test]
fn what_an_engine_registered_is_known_in_the_next_start_but_for_no_other_account_or_configuration() {
    let root = TempRoot::new("send-known", BuildChannel::Dev);
    let outside = computer(&[CHAT]);
    run_with_a_key(&outside, &root);
    assert_eq!(outside.engine.start_count(), 2);

    // No engine that is warmed up from here on comes to say anything, and asking what is known starts none.
    let starts = outside.engine.hold_starts();
    let known = EngineModelFacts::Ready(vec![model_ref(BYOK, CHAT)]);
    let facts = |run: &Run| {
        assert_eq!(engine_asked_for(&run.host), [ActivationReason::Prewarm]);
        run.host.models_snapshot().engine.facts
    };
    let run = begin_held(&outside, &root, Surface::Models);
    assert_eq!(facts(&run), known, "no engine runs yet");
    run.pick(CHAT);
    assert_eq!(run.host.window_models(run.window).send_block, None);
    sign_in(&run.host, &outside, run.window, "acct_other");
    run.ends();

    let run = begin_held(&outside, &root, Surface::Models);
    assert_eq!(facts(&run), EngineModelFacts::NotReady, "an engine of this account said nothing so far");
    sign_out(&run.host, run.window);
    run.ends();

    let run = begin_held(&outside, &root, Surface::Models);
    assert_eq!(facts(&run), known, "it is still what the engine said when nobody was signed in");
    run.host.edit_custom_providers(CustomProviderEdit::Add(endpoint("acme", "https://api.acme.test/v1"))).unwrap();
    run.ends();

    let run = begin_held(&outside, &root, Surface::Models);
    assert_eq!(facts(&run), EngineModelFacts::NotReady, "the next engine reads another configuration");
    run.ends();
    assert_eq!(starts.overstayed(), 0, "none of them ran meanwhile");
    starts.open();
}

/// The port the application keeps it through, without the application: it writes what the engine that runs
/// registered, and reads it only while the next one would start with the same.
#[test]
fn the_registration_of_the_running_engine_is_kept_for_what_the_engine_was_started_for() {
    let root = TempRoot::new("send-kept", BuildChannel::Dev);
    let outside = computer(&[CHAT]);
    let compose = || outside.compose(&root, CompositionProfile::Production).unwrap();
    let port = |composed: &ComposedHost| composed.environment.registration.as_ref().unwrap().snapshot().unwrap().facts;
    let keep = |composed: &ComposedHost| composed.environment.registration.as_ref().unwrap().keep().unwrap();
    let known = EngineModelFacts::Ready(vec![model_ref(BYOK, CHAT)]);
    let layout = root.compose().layout;
    let (record, configuration) = (layout.path(LayoutKey::EngineModels), layout.path(LayoutKey::Config));

    let composed = compose();
    keep(&composed);
    assert!(!record.exists(), "no engine said anything yet");
    let engine = composed.environment.engine.clone().unwrap();
    let start = || {
        let held = engine.request_blocking(LeaseOwner::Application, EngineDemand::user("test")).unwrap();
        engine.give_back(held);
    };
    start();
    assert_eq!(port(&composed), known);
    // Which configuration the running engine read is not known once it is another one.
    write(configuration, b"{ \"model\": \"a/b\" }");
    keep(&composed);
    assert!(!record.exists());
    std::fs::remove_file(configuration).unwrap();
    keep(&composed);
    assert!(record.exists());
    drop((engine, composed));

    let composed = compose();
    assert_eq!(port(&composed), known);
    write(configuration, b"{ \"model\": \"a/b\" }");
    assert_eq!(port(&composed), EngineModelFacts::NotReady, "the next engine reads another configuration");
    std::fs::remove_file(configuration).unwrap();
    assert_eq!(port(&composed), known, "and it was not forgotten over that");
    assert_eq!(outside.engine.start_count(), 1);
}

/// Both while it is not known which models there are and while the engine of a known one starts.
#[test]
fn a_message_that_waits_for_the_engine_says_so_and_can_be_taken_back() {
    let root = TempRoot::new("send-back", BuildChannel::Dev);
    let outside = computer(&[CHAT]);
    let mut sent = Vec::new();
    for (knows, text) in [(false, "before the first engine"), (true, "while the engine starts")] {
        if knows {
            run_with_a_key(&outside, &root);
        }
        let starts = outside.engine.hold_starts();
        let mut run = begin_held(&outside, &root, Surface::Conversation);
        if !knows {
            save_own_key(&run.host);
        }
        run.pick(CHAT);
        assert_eq!(run.host.models_snapshot().engine.facts != EngineModelFacts::NotReady, knows);
        press_send(&run.host, run.window, text);
        run.host.poll_background();
        assert!(run.shows(HELD), "{text}: the window says that it waits");
        run.rt.invalidate();
        run.rt.frame(0.1);
        let in_the_chat = run.rt.elements().iter().filter(|info| info.text.as_deref() == Some(text)).count();
        assert_eq!((run.draft().as_str(), in_the_chat), ("", 1), "{text}: it stands in the chat");
        press_only(&mut run.rt, STOP);
        assert!(!run.shows(HELD) && !run.shows(STOP), "{text}: taken back");
        starts.open();
        run.stops_waiting();
        assert_eq!(run.draft(), text, "it is the draft it was");
        assert_eq!(outside.engine.prompts.submitted().len(), sent.len(), "{text}: nobody sends it");

        // It is sent like any other message then.
        run.host.models_action(run.window, ModelsAction::Send).unwrap();
        sent.push(text);
        run.has_sent(&outside, &sent);
        assert_eq!(run.draft(), "");
        run.ends();
    }
}

#[test]
fn a_message_that_cannot_go_out_comes_back_with_its_reason_and_the_text_it_had() {
    let root = TempRoot::new("send-refused", BuildChannel::Dev);
    let outside = computer(&[REASONER]);
    // The engine does not come up, neither to be warmed up nor for the message.
    outside.engine.fail_next_start("no-engine");
    let run = begin(&outside, &root, Surface::Models);
    save_own_key(&run.host);
    run.pick(CHAT);
    let says = |run: &Run| match run.host.page(run.window).unwrap().find("models/send-blocked") {
        Some(Node::Alert { message, .. } | Node::Notice { message, .. }) => Some(*message),
        _ => None,
    };
    let not_ready = Message::send_block(SendBlockReason::Preflight(PreflightBlockReason::NotReady), false).key();

    assert_eq!((outside.engine.start_count(), says(&run)), (1, None), "nobody asked for the one that is warmed up");
    outside.engine.fail_next_start("no-engine");
    press_send(&run.host, run.window, "kept as it is");
    poll_until(&run.host, "the failed start", |host| {
        outside.engine.start_count() == 2 && host.pending_background_jobs() == 0
    });
    assert_eq!(says(&run), Some(Message::ConversationEngineOffline.key()));
    assert_eq!(run.draft(), "kept as it is");

    // It comes up and does not have the model the message is for.
    run.host.models_action(run.window, ModelsAction::Send).unwrap();
    poll_until(&run.host, "the models of the engine", |host| {
        host.models_snapshot().engine.facts != EngineModelFacts::NotReady && host.pending_background_jobs() == 0
    });
    let blocked = run.host.window_models(run.window).send_block.expect("the engine has no such model");
    assert_eq!(says(&run), Some(Message::send_block(blocked, false).key()));
    assert_ne!(says(&run), Some(not_ready), "by now it is known");
    assert_eq!(run.draft(), "kept as it is");
    assert!(outside.engine.prompts.submitted().is_empty());

    // Another model has it sent, by the next press only.
    run.pick(REASONER);
    run.host.flush_background();
    assert!(outside.engine.prompts.submitted().is_empty(), "what came back waits for the user");
    run.host.models_action(run.window, ModelsAction::Send).unwrap();
    run.has_sent(&outside, &["kept as it is"]);
}

/// What the last run registered lets a message go before an engine is up. What counts is what the engine it goes to
/// registered: one without the model gets nothing, and the message is the draft it was.
#[test]
fn a_message_goes_to_no_engine_that_came_up_without_its_model() {
    let root = TempRoot::new("send-gone", BuildChannel::Dev);
    let outside = computer(&[CHAT]);
    run_with_a_key(&outside, &root);
    let run = begin(&outside, &root, Surface::Conversation);
    run.pick(CHAT);
    press_send(&run.host, run.window, "with the engine that has it");
    run.has_sent(&outside, &["with the engine that has it"]);
    run.ends();

    // The press comes before the engine that is warmed up runs, here and in the run after this one.
    outside.engine.registers(&[(BYOK, REASONER)]);
    let (before, starts) = (outside.engine.start_count(), outside.engine.hold_starts());
    let run = begin_held(&outside, &root, Surface::Conversation);
    run.pick(CHAT);
    assert_eq!(run.host.window_models(run.window).send_block, None, "it may go by what the last engine had");
    press_send(&run.host, run.window, "kept as it is");
    starts.open();
    run.stops_waiting();
    assert_eq!(outside.engine.start_count(), before + 1);
    assert_eq!(outside.engine.prompts.submitted().len(), 1, "the engine that runs has no such model");
    let blocked = run.host.window_models(run.window).send_block.expect("the page knows by now");
    assert_eq!((run.draft().as_str(), run.tells(Message::send_block(blocked, false))), ("kept as it is", true));

    // A chat nobody picked a model for goes on with what new chats run on by now.
    run.converse(ConversationAction::EditDraft(String::new()));
    run.ends();
    outside.engine.registers(&[(BYOK, CHAT)]);
    let starts = outside.engine.hold_starts();
    let run = begin_held(&outside, &root, Surface::Conversation);
    assert_eq!(
        run.host.window_models(run.window).executable_target,
        Some(model_key(ModelSource::Byok, BYOK, REASONER))
    );
    press_send(&run.host, run.window, "on the default");
    starts.open();
    run.has_sent(&outside, &["with the engine that has it", "on the default"]);
    let sent = outside.engine.prompts.submitted().pop().unwrap();
    assert_eq!(sent.model, Some(model_ref(BYOK, CHAT)));
    run.ends();
}

/// Why a message did not go out is said in the chat it is of, wherever the window is by then.
#[test]
fn a_message_that_cannot_go_out_is_told_of_in_its_own_chat_only() {
    let root = TempRoot::new("send-told", BuildChannel::Dev);
    let outside = computer(&[CHAT, REASONER]);
    let (run, gate) = begin_with_slow_models(&outside, &root);
    // The engine does not come up, neither for the message nor to be warmed up.
    let before = outside.engine.start_count();
    outside.engine.fail_next_start("no-engine");
    outside.engine.fail_next_start("no-engine");
    press_send(&run.host, run.window, "early");
    poll_until(&run.host, "the read of the models", |_| gate.entered() == 1);
    run.converse(ConversationAction::NewChat);
    run.converse(ConversationAction::EditDraft(String::from("private")));
    let early = run.host.session_snapshot().chats_in(&run.host.chat(run.window).unwrap().directory, "early").remove(0);

    gate.open();
    poll_until(&run.host, "the failed start", |host| {
        outside.engine.start_count() > before && host.pending_background_jobs() == 0
    });
    let offline = Message::ConversationEngineOffline;
    assert_eq!((run.draft().as_str(), run.tells(offline)), ("private", false), "nobody pressed here");
    assert_eq!(run.host.job_error(run.window), None);
    run.host.open_chat_session(run.window, Some(early.session)).unwrap();
    assert_eq!((run.draft().as_str(), run.tells(offline)), ("early", true));

    // It is there until it is read or the next press of that chat, also after a look at another one.
    run.converse(ConversationAction::NewChat);
    assert!(!run.tells(offline));
    run.host.open_chat_session(run.window, None).unwrap();
    assert_eq!(run.draft(), "private");
    run.ends();
}

#[test]
fn a_draft_typed_in_a_new_chat_is_not_sent_for_the_message_that_waits() {
    let root = TempRoot::new("send-private", BuildChannel::Dev);
    let outside = computer(&[CHAT, REASONER]);
    let (run, gate) = begin_with_slow_models(&outside, &root);
    press_send(&run.host, run.window, "early");
    poll_until(&run.host, "the read of the models", |_| gate.entered() == 1);
    run.converse(ConversationAction::NewChat);
    run.converse(ConversationAction::EditDraft(String::from("private")));

    gate.open();
    run.has_sent(&outside, &["early"]);
    assert_eq!(run.draft(), "private", "nobody pressed for it");
}

#[test]
fn a_message_that_waits_goes_out_with_what_it_was_pressed_with() {
    let root = TempRoot::new("send-snapshot", BuildChannel::Dev);
    let outside = computer(&[CHAT, REASONER]);
    let (run, gate) = begin_with_slow_models(&outside, &root);
    poll_until(&run.host, "the window's folder", |host| host.chat(run.window).is_some());
    run.attach(&root.path, "before.md");
    run.converse(ConversationAction::SelectTier(PermissionTier::ReadOnly));
    press_send(&run.host, run.window, "as it was pressed");
    poll_until(&run.host, "the read of the models", |_| gate.entered() == 1);

    run.pick(REASONER);
    run.attach(&root.path, "after.md");
    run.converse(ConversationAction::SelectTier(PermissionTier::FullUnsandboxed));
    run.converse(ConversationAction::EditDraft(String::from("as it was pressed, and more")));
    gate.open();
    run.has_sent(&outside, &["as it was pressed"]);
    let sent = outside.engine.prompts.submitted().remove(0);
    assert_eq!(sent.model, Some(model_ref(BYOK, CHAT)));
    assert_eq!(sent.agent.as_deref(), PermissionTier::ReadOnly.agent_name());
    let names = sent.parts.iter().filter_map(|part| match part {
        PromptPartSnapshotV1::File { filename, .. } => filename.as_deref(),
        _ => None,
    });
    assert_eq!(names.collect::<Vec<_>>(), ["before.md"]);
    assert_eq!(run.draft(), "as it was pressed, and more", "what was typed since is still there");
}

/// Two windows are in one chat and in both the input method still composes as send is pressed in the first. What it
/// writes then is the next message there, and the other window keeps its own. A message that does not arrive is
/// before what was typed since, in the window it was sent from.
#[test]
fn what_is_composed_as_send_is_pressed_is_the_next_message() {
    let root = TempRoot::new("send-composed", BuildChannel::Dev);
    let outside = computer(&[CHAT]);
    run_with_a_key(&outside, &root);
    let run = begin(&outside, &root, Surface::Conversation);
    run.pick(CHAT);
    press_send(&run.host, run.window, "begins the chat");
    run.has_sent(&outside, &["begins the chat"]);
    let chat = run.host.chat(run.window).unwrap().session.expect("it is a session now");
    run.ends();

    for (is_refused, sent) in [(false, "said"), (true, "said again")] {
        let starts = outside.engine.hold_starts();
        let mut run = begin_held(&outside, &root, Surface::Conversation);
        let (other, other_rt) = open_drawn(&run.host, Surface::Conversation);
        let composes = |window, event| {
            assert!(run.host.handle_ime(window, &event, Some(feature_conversation::COMPOSER)));
        };
        for (window, writes) in [(run.window, sent), (other, "mine")] {
            poll_until(&run.host, "the window's folder", |host| host.chat(window).is_some());
            run.host.open_chat_session(window, Some(chat.clone())).unwrap();
            run.host.conversation_action(window, ConversationAction::EditDraft(writes.to_owned())).unwrap();
            composes(window, Ime::Preedit(String::from("ni hao"), None, Vec::new()));
        }
        run.pick(CHAT);
        run.converse(ConversationAction::Send);
        for window in [run.window, other] {
            composes(window, Ime::Commit(String::from("你好")));
        }
        assert_eq!((run.draft().as_str(), run.host.draft(other).as_str()), ("你好", "mine你好"));
        if is_refused {
            run.host.poll_background();
            run.rt.invalidate();
            run.rt.frame(0.1);
            press_only(&mut run.rt, STOP);
            starts.open();
            run.stops_waiting();
            assert_eq!(run.draft(), format!("{sent}\n\n你好"));
        } else {
            starts.open();
            poll_until(&run.host, "the message", |_| outside.engine.prompts.submitted().len() == 2);
            run.stops_waiting();
            assert_eq!(outside.engine.prompts.submitted()[1].text, sent);
            assert_eq!(run.draft(), "你好");
        }
        assert_eq!(run.host.draft(other), "mine你好");
        drop(other_rt);
        run.ends();
    }
    assert_eq!(outside.engine.prompts.submitted().len(), 2, "what was taken back is not sent");
}

/// A chat of an earlier run is opened and sent into before its history is back. What its model is, is not
/// known until then; whether that one may run is still asked, and the message is not lost over it.
#[test]
fn a_message_into_a_chat_whose_history_is_on_its_way_is_judged_by_the_model_of_that_chat() {
    let root = TempRoot::new("send-history", BuildChannel::Dev);
    let outside = computer(&[CHAT]);
    let run = begin(&outside, &root, Surface::Conversation);
    save_own_key(&run.host);
    run.host.models_action(run.window, ModelsAction::TogglePicker).unwrap();
    poll_until(&run.host, "the models of the engine", |host| {
        host.models_snapshot().engine.facts != EngineModelFacts::NotReady && host.pending_background_jobs() == 0
    });
    let generation = outside.engine.starts.lock().unwrap()[0].generation;
    let history = |model: Option<EngineModelRef>| HistorySnapshot {
        generation,
        seq: EventSeq::new(4),
        messages: Vec::new(),
        execution: HistoryExecution::Idle,
        inbox: Vec::new(),
        checkpoint: None,
        last_agent: None,
        last_model: model.map(|model| LastModel { message_id: MessageId::new("msg_1").unwrap(), model, variant: None }),
    };
    let session = |name: &str| SessionId::new(name).unwrap();
    let live = &outside.engine.live;
    // One worked with a model of the platform, where nobody is signed in now, one with the user's own, and
    // of the last one nobody knows.
    live.histories.lock().unwrap().extend([
        (session("ses_platform"), history(Some(model_ref(PLATFORM, "fable")))),
        (session("ses_own"), history(Some(model_ref(BYOK, CHAT)))),
        (session("ses_unsaid"), history(None)),
    ]);

    let open_and_send = |name: &str, text: &str| {
        let held = live.hold_histories();
        run.host.open_chat_session(run.window, Some(session(name))).unwrap();
        poll_until(&run.host, "the read of the history", |_| held.entered() == 1);
        press_send(&run.host, run.window, text);
        for _ in 0..50 {
            run.host.poll_background();
            std::thread::sleep(Duration::from_millis(1));
        }
        held
    };
    let held = open_and_send("ses_platform", "to the platform");
    assert_eq!(outside.engine.prompts.submitted(), [], "nobody is signed in");
    held.open();
    run.stops_waiting();
    let needs_login = SendBlockReason::Selected(SelectedInvalidReason::NeedsLogin);
    assert_eq!(run.host.window_models(run.window).send_block, Some(needs_login));
    assert_eq!(run.draft(), "to the platform");
    assert_eq!(outside.engine.prompts.submitted(), []);

    let held = open_and_send("ses_own", "on my own key");
    held.open();
    run.has_sent(&outside, &["on my own key"]);
    // Its history does not say. It goes on with whatever the engine has for it, as before.
    let held = open_and_send("ses_unsaid", "into the unknown");
    held.open();
    run.has_sent(&outside, &["on my own key", "into the unknown"]);
}

/// EP + I-41: when a folder is taken back while an engine is still running turns inside its old fence,
/// queued messages waiting in that engine's inbox are withdrawn, probed absent on the retiring engine,
/// and sent ONCE to the next engine with their exact original message id, file, model, tier, agent, and
/// chat folder — even for a chat shown in NO window. A queued item with no kept submission stays where it
/// is and the page says so.
#[test]
fn queued_messages_move_intact_to_next_engine_when_folder_is_taken_back() {
    use codepuppy_contracts::entities::{CanonicalDirectory, InboxItemId};
    use codepuppy_contracts::permissions::{ASK_AGENT, READONLY_AGENT};
    use codepuppy_contracts::session::PromptDelivery;
    use codepuppy_engine::EngineLiveNotification;
    use codepuppy_session::dock::{InboxEvent, QueuedPrompt};
    use codepuppy_session::timeline::{LiveEvent, TimelineEvent};
    use codepuppy_session::{EngineControl, ReconcileOutcome};
    use codepuppy_ui::host::Env;

    let root = TempRoot::new("send-retire-queued", BuildChannel::Dev);
    let dir_a_path = root.path.join("project-a");
    let dir_b_path = root.path.join("project-b");
    std::fs::create_dir_all(&dir_a_path).unwrap();
    std::fs::create_dir_all(&dir_b_path).unwrap();
    let dir_a = CanonicalDirectory::new(std::fs::canonicalize(&dir_a_path).unwrap().to_str().unwrap()).unwrap();
    let dir_b = CanonicalDirectory::new(std::fs::canonicalize(&dir_b_path).unwrap().to_str().unwrap()).unwrap();

    let outside = computer(&[CHAT, REASONER]);
    run_with_a_key(&outside, &root);

    let host = outside.compose(&root, CompositionProfile::Production).unwrap().desktop_host(config(&outside));
    let open_in = |folder: CanonicalDirectory| {
        let shell = host.open_window_in(folder);
        let window = shell.window();
        let mut rt = shell.headless(VIEWPORT, Env::new(false, 2.0));
        rt.frame(0.0);
        poll_until(&host, "window folder ready", |host| host.chat(window).is_some());
        (window, rt)
    };
    let (w1, mut rt1) = open_in(dir_a.clone());
    let (w2, rt2) = open_in(dir_b.clone());
    poll_until(&host, "restore done", |host| host.schedule_l2_restore() && host.pending_background_jobs() == 0);

    let pick = |window: WindowId, model: &str| {
        let key = model_key(ModelSource::Byok, BYOK, model);
        host.models_action(window, ModelsAction::Select(key)).unwrap();
    };
    let attach = |window: WindowId, folder: &Path, name: &str| {
        let path = folder.join(name);
        std::fs::write(&path, format!("contents of {name}")).unwrap();
        let attachment = AttachmentRef {
            mime: String::new(),
            url: format!("file://{}", path.display()),
            filename: Some(name.to_owned()),
        };
        host.attach_to_draft(window, attachment, None).unwrap();
    };

    // Start two running chats on generation 1 in two distinct projects.
    pick(w1, CHAT);
    press_send(&host, w1, "running in a");
    poll_until(&host, "running a sent", |_| outside.engine.prompts.submitted().len() == 1);
    host.flush_background();
    let ses_a = host.chat(w1).unwrap().session.expect("ses_a created");

    pick(w2, REASONER);
    press_send(&host, w2, "running in b");
    poll_until(&host, "running b sent", |_| outside.engine.prompts.submitted().len() == 2);
    host.flush_background();
    let ses_b = host.chat(w2).unwrap().session.expect("ses_b created");

    let gen1 = outside.engine.submitted_by_generation.lock().unwrap()[0].0;
    assert_eq!(outside.engine.submitted_by_generation.lock().unwrap()[1].0, gen1);

    let report = |session: &SessionId, directory: &CanonicalDirectory, seq: u64, event: TimelineEvent| {
        outside.engine.live.report(EngineLiveNotification::SessionEvent {
            session: session.clone(),
            directory: Ok(directory.clone()),
            event: LiveEvent { generation: gen1, seq: EventSeq::new(seq), event },
        });
    };
    report(&ses_a, &dir_a, 1, TimelineEvent::ExecutionStarted { turn_id: None });
    report(&ses_b, &dir_b, 1, TimelineEvent::ExecutionStarted { turn_id: None });
    host.flush_background();

    // Queue one message with its own file, model and tier in each chat while their turns run on gen 1.
    attach(w1, Path::new(dir_a.as_str()), "spec_a.md");
    host.conversation_action(w1, ConversationAction::SelectTier(PermissionTier::Ask)).unwrap();
    press_send(&host, w1, "queued for a");
    poll_until(&host, "queued a admitted", |_| outside.engine.prompts.submitted().len() == 3);
    host.flush_background();
    let msg_a = outside.engine.prompts.submitted()[2].message_id.clone();

    attach(w2, Path::new(dir_b.as_str()), "notes_b.md");
    host.conversation_action(w2, ConversationAction::SelectTier(PermissionTier::ReadOnly)).unwrap();
    press_send(&host, w2, "queued for b");
    poll_until(&host, "queued b admitted", |_| outside.engine.prompts.submitted().len() == 4);
    host.flush_background();
    let msg_b = outside.engine.prompts.submitted()[3].message_id.clone();

    // Engine reports both items enqueued, plus one external queued item in ses_a with NO kept submission.
    let item_a = InboxItemId::new(msg_a.as_str()).unwrap();
    let item_b = InboxItemId::new(msg_b.as_str()).unwrap();
    let item_ext = InboxItemId::new("msg_external_other_client").unwrap();
    report(
        &ses_a,
        &dir_a,
        2,
        TimelineEvent::Inbox(InboxEvent::Enqueued {
            item: QueuedPrompt {
                id: item_a.clone(),
                text: String::from("queued for a"),
                delivery: PromptDelivery::Queue,
            },
        }),
    );
    report(
        &ses_a,
        &dir_a,
        3,
        TimelineEvent::Inbox(InboxEvent::Enqueued {
            item: QueuedPrompt {
                id: item_ext.clone(),
                text: String::from("from another client"),
                delivery: PromptDelivery::Queue,
            },
        }),
    );
    report(
        &ses_b,
        &dir_b,
        2,
        TimelineEvent::Inbox(InboxEvent::Enqueued {
            item: QueuedPrompt {
                id: item_b.clone(),
                text: String::from("queued for b"),
                delivery: PromptDelivery::Queue,
            },
        }),
    );
    host.flush_background();

    // Close window 2 so chat B (project-b) is shown in NO window at all.
    drop(rt2);
    host.close_window(w2);
    host.flush_background();

    // Probes on retiring gen 1 will confirm both withdrawn items are absent.
    outside.engine.prompts.probes.lock().unwrap().extend([ReconcileOutcome::Absent, ReconcileOutcome::Absent]);

    // Take a folder back while gen 1 is still running turns.
    outside.engine.take_folder_back();

    // Both kept queued messages are withdrawn from gen 1 and probed absent on gen 1 before gen 2 starts.
    poll_until(&host, "withdraw and probe both queued messages on gen 1", |_| {
        let cancels = outside
            .engine
            .controls_by_generation
            .lock()
            .unwrap()
            .iter()
            .filter(|(g, c)| *g == gen1 && matches!(c, EngineControl::CancelQueued { .. }))
            .count();
        let probes = outside.engine.probed_by_generation.lock().unwrap().iter().filter(|(g, _, _)| *g == gen1).count();
        cancels == 2 && probes == 2
    });

    // External queued item (no kept submission) was NOT withdrawn and the page says it stays in the old engine.
    let cancelled_items: Vec<_> = outside
        .engine
        .controls_by_generation
        .lock()
        .unwrap()
        .iter()
        .filter_map(|(_, c)| match c {
            EngineControl::CancelQueued { item, .. } => Some(item.clone()),
            _ => None,
        })
        .collect();
    assert!(!cancelled_items.contains(&item_ext), "unknown queued item must stay in place");
    rt1.invalidate();
    rt1.frame(0.1);
    let shown: Vec<String> = rt1.elements().into_iter().filter_map(|info| info.text).collect();
    assert!(
        shown.iter().any(|text| text.contains("留在原引擎中等待") || text.contains("Stays in the previous engine")),
        "page must tell user the external queued item stays in the previous engine: {shown:?}"
    );

    // End the running turns on gen 1 so gen 2 can start with the new fence.
    report(&ses_a, &dir_a, 4, TimelineEvent::Inbox(InboxEvent::Cancelled { id: item_a }));
    report(&ses_b, &dir_b, 3, TimelineEvent::Inbox(InboxEvent::Cancelled { id: item_b }));
    report(&ses_a, &dir_a, 5, TimelineEvent::ExecutionIdle);
    report(&ses_b, &dir_b, 4, TimelineEvent::ExecutionIdle);

    // Both messages must be sent ONCE each to gen 2 with exact original identity, folder, file, model, tier & agent.
    poll_until(&host, "both queued messages sent on gen 2", |_| {
        outside.engine.submitted_by_generation.lock().unwrap().iter().filter(|(g, _)| *g != gen1).count() == 2
    });
    host.flush_background();

    let relocated: Vec<_> =
        outside.engine.submitted_by_generation.lock().unwrap().iter().filter(|(g, _)| *g != gen1).cloned().collect();
    assert_eq!(relocated.len(), 2, "each queued message begins once on the next engine");
    let gen2 = relocated[0].0;
    assert!(gen2 > gen1, "must run on a newer engine generation");
    assert_eq!(relocated[1].0, gen2);

    let find = |id: &MessageId| relocated.iter().find(|(_, s)| s.message_id == *id).map(|(_, s)| s.clone()).unwrap();
    let got_a = find(&msg_a);
    let got_b = find(&msg_b);

    fn file_names(parts: &[PromptPartSnapshotV1]) -> Vec<&str> {
        parts
            .iter()
            .filter_map(|p| match p {
                PromptPartSnapshotV1::File { filename, .. } => filename.as_deref(),
                _ => None,
            })
            .collect()
    }

    assert_eq!(got_a.session_id, Some(ses_a));
    assert_eq!(got_a.directory, dir_a, "chat A begins in project-a");
    assert_eq!(got_a.text, "queued for a");
    assert_eq!(got_a.model, Some(model_ref(BYOK, CHAT)));
    assert_eq!(got_a.tier, Some(PermissionTier::Ask));
    assert_eq!(got_a.agent.as_deref(), Some(ASK_AGENT));
    assert_eq!(file_names(&got_a.parts), ["spec_a.md"]);

    assert_eq!(got_b.session_id, Some(ses_b));
    assert_eq!(got_b.directory, dir_b, "windowless chat B begins in project-b, NOT project-a");
    assert_eq!(got_b.text, "queued for b");
    assert_eq!(got_b.model, Some(model_ref(BYOK, REASONER)));
    assert_eq!(got_b.tier, Some(PermissionTier::ReadOnly));
    assert_eq!(got_b.agent.as_deref(), Some(READONLY_AGENT));
    assert_eq!(file_names(&got_b.parts), ["notes_b.md"]);

    drop(rt1);
    host.shutdown(Duration::from_secs(5));
}
