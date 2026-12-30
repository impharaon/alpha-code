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

#[cfg(unix)]
use std::fs::Permissions;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use codepuppy_account::Command as AccountCommand;
use codepuppy_contracts::entities::{CanonicalDirectory, InboxItemId, MessageId, SessionId, WindowId};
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
use codepuppy_desktop::{
    ComposedHost, CompositionProfile, DesktopHost, HostConfig, HostError, Place, Surface, WindowShell,
};
use codepuppy_models::custom_providers::CustomProviderEdit;
use codepuppy_models::{CatalogError, EngineModelsSnapshot, RegistrationSource};
use codepuppy_session::timeline::{EventSeq, HistoryExecution, HistorySnapshot};
use codepuppy_session::{AttachmentRef, LastModel, ReconcileOutcome, UnsentTexts};
use codepuppy_ui::components::ComposerNotice;
use codepuppy_ui::host::{Ime, Runtime};
use codepuppy_ui::{I18nCatalog, Locale, Message, Node};
use feature_account::{AccountEditionChoice, FeatureAction as AccountAction};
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

    /// The messages that are set aside in the chat of the window.
    fn beside(&self) -> Vec<String> {
        let key = self.host.draft_key(self.window).unwrap();
        self.host.session_snapshot().set_aside(&key).iter().map(|aside| aside.said.text.clone()).collect()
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

/// The engine runs and sums the chat up. What is sent behind that waits for the end of it, and not for an engine.
#[test]
fn a_message_behind_a_summary_does_not_say_that_the_engine_starts() {
    let root = TempRoot::new("send-behind-a-summary", BuildChannel::Dev);
    let outside = computer(&[CHAT]);
    run_with_a_key(&outside, &root);
    let run = begin(&outside, &root, Surface::Conversation);
    run.pick(CHAT);
    press_send(&run.host, run.window, "hello");
    run.has_sent(&outside, &["hello"]);
    let summary = outside.engine.controls.hold();
    let opens = OpenOnDrop(Arc::clone(&summary));
    run.converse(ConversationAction::Compact);
    press_send(&run.host, run.window, "and then this");
    run.host.poll_background();
    let says = format!("{:?}", run.host.page(run.window).unwrap().find(HELD));
    assert!(says.contains(Message::ConversationFollows.key()), "{says}");
    drop(opens);
    run.has_sent(&outside, &["hello", "and then this"]);
    assert!(!run.shows(HELD));
    run.ends();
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
    let kept = root.compose().unsent_texts.path().to_path_buf();
    poll_until(&run.host, "that it is taken back", |_| {
        outside.clock.advance_millis(100);
        std::fs::read_to_string(&kept).is_ok_and(|kept| !kept.contains("kept as it is"))
    });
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

/// What could not be written down is not sent: the application may end with it on its way, and nobody would know of
/// it then. That is so whether the disk refuses it or nobody can say what is kept there already. It waits where the user
/// sees it, however often that is tried, and keeps no engine from making room for the next one. Once it is written down
/// it goes out, once.
#[cfg(unix)]
#[test]
fn a_message_goes_out_only_once_it_is_on_the_disk_and_holds_no_engine_until_then() {
    for is_unlisted in [false, true] {
        let root = TempRoot::new(if is_unlisted { "send-unlisted" } else { "send-unwritten" }, BuildChannel::Dev);
        let outside = computer(&[CHAT]);
        run_with_a_key(&outside, &root);
        let kept = root.compose().unsent_texts.path().to_path_buf();
        let allow = |mode| std::fs::set_permissions(kept.parent().unwrap(), Permissions::from_mode(mode)).unwrap();
        if is_unlisted {
            // From the start on nobody can say which texts are kept there, so nothing is written over them.
            allow(0o300);
        }
        let starts = outside.engine.hold_starts();
        let run = begin_held(&outside, &root, Surface::Conversation);
        run.pick(CHAT);
        if !is_unlisted {
            // Something else stands where the texts are kept.
            std::fs::remove_file(&kept).ok();
            std::fs::create_dir_all(kept.join("in the way")).unwrap();
        }
        press_send(&run.host, run.window, "once it is written");
        starts.open();
        let passes = || {
            run.host.flush_background();
            outside.clock.advance_millis(31_000);
            run.host.poll_background();
        };
        (0..4).for_each(|_| passes());
        let says_why = || {
            let page = run.host.page(run.window).unwrap();
            let said = page.component::<ComposerNotice>(HELD).map(|notice| notice.words.clone());
            said == Some(Message::CommonSaveFailed.into())
        };
        assert_eq!((outside.engine.prompts.submitted().len(), says_why()), (0, true), "it is written nowhere");

        let before = outside.engine.start_count();
        outside.engine.take_folder_back();
        (0..4).for_each(|_| passes());
        assert_eq!(outside.engine.start_count(), before + 1, "the engine made room for the next one meanwhile");
        assert_eq!((outside.engine.prompts.submitted().len(), says_why()), (0, true));

        match is_unlisted {
            true => allow(0o700),
            false => std::fs::remove_dir_all(&kept).unwrap(),
        }
        outside.clock.advance_millis(31_000);
        poll_until(&run.host, "the message", |_| !outside.engine.prompts.submitted().is_empty());
        run.host.flush_background();
        let sent: Vec<_> = outside.engine.prompts.submitted().into_iter().map(|prompt| prompt.text).collect();
        assert_eq!(sent, ["once it is written"]);
        // The window is kept in the same folder, and says of itself that it could not be.
        let told = run.host.job_error(run.window);
        assert_eq!(
            (told.is_some(), matches!(told, Some(HostError::AppState(_)))),
            (is_unlisted, is_unlisted),
            "{told:?}"
        );
        let went_to = outside.engine.submitted_by_generation.lock().unwrap()[0].0;
        assert_eq!(went_to, outside.engine.starts.lock().unwrap().last().unwrap().generation);
        run.ends();
    }
}

/// The application ended while the message was handed over, so the next run asks for it. Somebody else signs in before
/// the answer: what is heard then says nothing any more, and the message is there to be sent again.
#[test]
fn a_message_that_is_looked_for_as_the_account_changes_is_in_its_draft_again() {
    let root = TempRoot::new("send-asked-other", BuildChannel::Dev);
    let outside = computer(&[CHAT]);
    run_with_a_key(&outside, &root);
    let kept = root.compose().unsent_texts.path().to_path_buf();
    let gate = outside.engine.prompts.hold();
    let run = begin(&outside, &root, Surface::Conversation);
    run.pick(CHAT);
    press_send(&run.host, run.window, "what became of it");
    poll_until(&run.host, "that it is handed over", |_| gate.entered() == 1);
    let as_it_ended = std::fs::read(&kept).unwrap();
    gate.open();
    run.ends();
    std::fs::write(&kept, as_it_ended).unwrap();

    outside.engine.prompts.probes.lock().unwrap().extend([ReconcileOutcome::Absent; 8]);
    let gate = outside.engine.prompts.hold_probes();
    let run = begin_held(&outside, &root, Surface::Conversation);
    poll_until(&run.host, "that it is asked for", |_| gate.entered() > 0);
    give_balance(&outside);
    run.host.account_action(run.window, AccountAction::SignIn(AccountEditionChoice::Intl)).unwrap();
    poll_until(&run.host, "the authorize page", |_| !outside.browser.opened().is_empty());
    outside.http.answer(200, &token_response("user-other"));
    run.host.ingest_deep_link(&callback_link(&outside, "code-1")).unwrap();
    poll_until(&run.host, "that every domain heard of the other account", |host| {
        let account = host.account_snapshot().unwrap();
        account_of(host).as_deref() == Some("user-other") && host.models_snapshot().account_epoch == account.epoch
    });
    assert!(run.host.pending_background_jobs() > 0, "nothing was answered so far");
    gate.open();
    poll_until(&run.host, "the sign-in", |host| published_account(host).as_deref() == Some("user-other"));
    run.host.flush_background();
    // It was to begin a chat.
    run.host.open_chat_session(run.window, None).unwrap();
    assert_eq!((run.draft().as_str(), run.shows(HELD)), ("what became of it", false));
    assert_eq!(run.host.session_snapshot().outgoing.len(), 0, "nothing is on its way for ever");
    run.ends();
}

/// The model a message was to go out with is who pays for it. It comes back with the message in the next run, which
/// sends it with that one or, when it is not there any more, with none.
#[test]
fn a_message_that_comes_back_in_the_next_run_keeps_its_model() {
    let root = TempRoot::new("send-model-kept", BuildChannel::Dev);
    let outside = computer(&[CHAT, REASONER]);
    run_with_a_key(&outside, &root);
    let kept = root.compose().unsent_texts.path().to_path_buf();
    let ends_before_it_goes = || {
        let starts = outside.engine.hold_starts();
        let run = begin_held(&outside, &root, Surface::Conversation);
        run.pick(REASONER);
        press_send(&run.host, run.window, "think about it");
        poll_until(&run.host, "that it is kept", |_| {
            outside.clock.advance_millis(100);
            std::fs::read_to_string(&kept).is_ok_and(|kept| kept.contains("think about it"))
        });
        assert!(run.shows(HELD));
        run.ends();
        starts.open();
    };

    ends_before_it_goes();
    outside.engine.registers(&[(BYOK, CHAT)]);
    let run = begin(&outside, &root, Surface::Conversation);
    let target = || run.host.window_models(run.window).executable_target;
    poll_until(&run.host, "the models of the engine", |host| host.pending_background_jobs() == 0);
    assert_eq!(run.draft(), "think about it");
    assert_eq!(target(), None, "the engine that runs has no such model");
    run.host.models_action(run.window, ModelsAction::Send).unwrap();
    run.stops_waiting();
    assert_eq!(outside.engine.prompts.submitted(), [], "it goes to no other one");
    assert_eq!(run.draft(), "think about it");
    let blocked = run.host.window_models(run.window).send_block.expect("the page says why");
    assert!(run.tells(Message::send_block(blocked, false)));
    run.ends();

    outside.engine.registers(&[(BYOK, CHAT), (BYOK, REASONER)]);
    let run = begin(&outside, &root, Surface::Conversation);
    assert_eq!(run.draft(), "think about it");
    run.host.models_action(run.window, ModelsAction::Send).unwrap();
    run.has_sent(&outside, &["think about it"]);
    assert_eq!(outside.engine.prompts.submitted()[0].model, Some(model_ref(BYOK, REASONER)));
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

/// A file alone is a message. The round button sends it, also while nobody knows the models yet, and the engine is given
/// the file and no text: nobody wrote one.
#[test]
fn a_file_alone_is_sent_by_the_button_and_reaches_the_engine_without_a_word() {
    let root = TempRoot::new("send-file-alone", BuildChannel::Dev);
    let outside = computer(&[CHAT, REASONER]);
    let (mut run, gate) = begin_with_slow_models(&outside, &root);
    poll_until(&run.host, "the window's folder", |host| host.chat(run.window).is_some());
    run.attach(&root.path, "report.md");
    run.rt.invalidate();
    run.rt.frame(0.1);
    press_only(&mut run.rt, feature_conversation::SEND);
    assert!(draft_attachment_names(&run.host, run.window).is_empty(), "the press took it");
    poll_until(&run.host, "the read of the models", |_| gate.entered() == 1);
    assert_eq!(outside.engine.prompts.submitted(), [], "it waits for the models");

    gate.open();
    run.has_sent(&outside, &[""]);
    let sent = outside.engine.prompts.submitted().remove(0);
    assert_eq!(only_files(&sent.parts), ["report.md"]);
    assert_eq!(sent.model, Some(model_ref(BYOK, CHAT)));
    run.ends();
}

/// While the assistant works the round button ends that, and Enter sends. A file alone waits for its turn like any other
/// message: the engine is given it for its queue, without a text.
#[test]
fn a_file_alone_goes_into_the_queue_behind_a_running_answer() {
    use codepuppy_contracts::session::PromptDelivery;
    use codepuppy_engine::EngineLiveNotification;
    use codepuppy_session::timeline::{LiveEvent, MessageRole, TimelineEvent};
    use codepuppy_ui::host::{Key, Mods};

    let root = TempRoot::new("send-file-queued", BuildChannel::Dev);
    let outside = computer(&[CHAT]);
    run_with_a_key(&outside, &root);
    let mut run = begin(&outside, &root, Surface::Conversation);
    run.pick(CHAT);
    press_send(&run.host, run.window, "begins the chat");
    run.has_sent(&outside, &["begins the chat"]);
    let chat = run.host.chat(run.window).unwrap();
    let session = chat.session.expect("it is a session now");
    let generation = outside.engine.submitted_by_generation.lock().unwrap()[0].0;
    let message_id = outside.engine.prompts.submitted()[0].message_id.clone();
    let began = TimelineEvent::MessageStarted { message_id, role: MessageRole::User, turn_id: None };
    for (seq, event) in [(1, began), (2, TimelineEvent::ExecutionStarted { turn_id: None })] {
        outside.engine.live.report(EngineLiveNotification::SessionEvent {
            session: session.clone(),
            directory: Ok(chat.directory.clone()),
            event: LiveEvent { generation, seq: EventSeq::new(seq), event },
        });
    }
    poll_until(&run.host, "the running answer", |_| run.shows(STOP));

    run.attach(&root.path, "report.md");
    press(&mut run.rt, feature_conversation::COMPOSER);
    key(&mut run.rt, Key::Enter, Mods::NONE);
    run.has_sent(&outside, &["begins the chat", ""]);
    let queued = outside.engine.prompts.submitted().remove(1);
    assert_eq!((only_files(&queued.parts), queued.delivery), (vec!["report.md"], PromptDelivery::Queue));
    assert_eq!(queued.session_id, Some(session));
    assert!(draft_attachment_names(&run.host, run.window).is_empty(), "the press took it");
    run.ends();
}

/// What the user edits until the press goes out as it is then. A file that is another one by the time its message goes
/// out is none the user sent: the message is a draft again and says so, and goes with the file as it is at the next press.
#[test]
fn a_file_that_changes_while_its_message_waits_does_not_go_out_for_the_one_that_was_sent() {
    let root = TempRoot::new("send-changed-file", BuildChannel::Dev);
    let outside = computer(&[CHAT, REASONER]);
    let (run, gate) = begin_with_slow_models(&outside, &root);
    poll_until(&run.host, "the window's folder", |host| host.chat(run.window).is_some());
    run.attach(&root.path, "report.md");
    let write = |words: &str| std::fs::write(root.path.join("report.md"), words).unwrap();
    write("as it is at the press");
    press_send(&run.host, run.window, "read this");
    let is_noted = |host: &DesktopHost| {
        let snapshot = host.session_snapshot();
        snapshot.outgoing.values().any(|sent| !sent.confirmed.revisions.is_empty())
    };
    poll_until(&run.host, "the file as it is sent", |host| gate.entered() == 1 && is_noted(host));
    write("something else");
    gate.open();
    poll_until(&run.host, "the message as a draft", |_| run.draft() == "read this");
    let names = draft_attachment_names(&run.host, run.window);
    let unread = I18nCatalog::new(Locale::EnUs).filled(Message::ConversationFileUnread, "report.md");
    let tells = || format!("{:?}", run.host.place(run.window, Place::Notices)).contains(&unread);
    let told = (tells(), names, outside.engine.prompts.submitted().len());
    assert_eq!(told, (true, vec![String::from("report.md")], 0));

    press_send(&run.host, run.window, "read this");
    poll_until(&run.host, "the message with its file", |_| outside.engine.prompts.submitted().len() == 1);
    run.host.flush_background();
    assert_eq!((outside.engine.prompts.submitted().len(), run.draft().as_str()), (1, ""));
    run.ends();
}

/// Pressed again a message takes its files as they are by then, whatever became of the attempt before: one that was
/// edited is not the one an engine may have, and the copy made of it then is none of it. The same files are the same
/// message, also when the system says something else of them, and so is a document nobody has any more.
#[test]
fn a_message_that_is_pressed_again_takes_its_files_as_they_are_by_then() {
    use codepuppy_contracts::primitives::AmbiguousCause;
    use codepuppy_contracts::session::{DefiniteSendError, PromptAdmission, SendFailure};
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Now {
        Edited,
        Touched,
        Untouched,
        Gone,
    }
    let root = TempRoot::new("send-again-edited", BuildChannel::Dev);
    let outside = computer(&[CHAT]);
    run_with_a_key(&outside, &root);
    let run = begin(&outside, &root, Surface::Conversation);
    run.pick(CHAT);
    let prompts = &outside.engine.prompts;
    let refused = PromptAdmission::Rejected { failure: SendFailure::definite(DefiniteSendError::Conflict) };
    let lost = ambiguous(AmbiguousCause::Timeout);
    let files_of = |sent: &codepuppy_contracts::session::PromptSubmissionSnapshot| -> Vec<String> {
        let names = sent.parts.iter().filter_map(|part| match part {
            PromptPartSnapshotV1::File { filename, .. } => filename.clone(),
            _ => None,
        });
        names.collect()
    };
    let mut row = 0;
    for kind in ["txt", "png", "pdf"] {
        for (became, probe) in [
            (&lost, ReconcileOutcome::Accepted),
            (&lost, ReconcileOutcome::Absent),
            (&refused, ReconcileOutcome::Absent),
        ] {
            for now in [Now::Edited, Now::Touched, Now::Untouched, Now::Gone] {
                if now == Now::Gone && kind != "pdf" {
                    continue;
                }
                row += 1;
                let (name, words) = (format!("file{row}.{kind}"), format!("read this {row}"));
                let case = format!("{name}, {became:?}, then {probe:?}, {now:?}");
                run.attach(&root.path, &name);
                let path = root.path.join(&name);
                prompts.probes.lock().unwrap().clear();
                prompts.admissions.lock().unwrap().push_back(became.clone());
                let before = prompts.submitted().len();
                press_send(&run.host, run.window, &words);
                poll_until(&run.host, &format!("{case}: it is a draft again"), |host| {
                    prompts.submitted().len() == before + 1
                        && run.draft() == words
                        && host.pending_background_jobs() == 0
                });
                match now {
                    Now::Edited => std::fs::write(&path, "the second version").unwrap(),
                    Now::Touched => std::fs::write(&path, &name).unwrap(),
                    Now::Untouched => {}
                    Now::Gone => std::fs::remove_file(&path).unwrap(),
                }
                prompts.probes.lock().unwrap().push_back(probe);
                run.converse(ConversationAction::Send);
                poll_until(&run.host, &format!("{case}: it is sent"), |host| {
                    run.draft().is_empty() && host.pending_background_jobs() == 0
                });
                let sent = prompts.submitted().split_off(before);
                let again: Vec<_> = sent[1..].iter().map(|sent| (sent.text.as_str(), files_of(sent))).collect();
                let expected = match (probe, now) {
                    (ReconcileOutcome::Accepted, Now::Edited) => vec![("", vec![name.clone()])],
                    (ReconcileOutcome::Accepted, _) => vec![],
                    _ => vec![(words.as_str(), vec![name.clone()])],
                };
                assert_eq!(again, expected, "{case}");
                let is_new = |last: &codepuppy_contracts::session::PromptSubmissionSnapshot| {
                    last.message_id != sent[0].message_id
                };
                if let Some(last) = sent[1..].last().filter(|_| now != Now::Touched) {
                    assert_eq!(is_new(last), now == Now::Edited, "{case}");
                }
                if let Some(last) = sent[1..].last().filter(|_| kind == "pdf") {
                    let copies = Path::new(last.directory.as_str()).join(".codepuppy/attachments");
                    let newest = std::fs::read_dir(copies).unwrap().map(|copy| copy.unwrap().path().join(&name));
                    let has: Vec<_> = newest.filter_map(|copy| std::fs::read_to_string(copy).ok()).collect();
                    let version = if now == Now::Edited { "the second version" } else { name.as_str() };
                    assert!(has.contains(&version.to_owned()), "{case}: {has:?}");
                }
            }
        }
    }
    run.ends();
}

/// The file is what the folder said of it at the press, however long it takes to read what is sent before it.
#[test]
fn a_file_that_changes_right_after_the_press_does_not_go_out_for_the_one_that_was_sent() {
    let root = TempRoot::new("send-changed-at-once", BuildChannel::Dev);
    let outside = computer(&[CHAT, REASONER]);
    let (run, gate) = begin_with_slow_models(&outside, &root);
    poll_until(&run.host, "the window's folder", |host| host.chat(run.window).is_some());
    run.attach(&root.path, "long.txt");
    std::fs::File::options().write(true).open(root.path.join("long.txt")).unwrap().set_len(19 * 1024 * 1024).unwrap();
    run.attach(&root.path, "report.md");
    press_send(&run.host, run.window, "read this");
    std::fs::write(root.path.join("report.md"), "something else").unwrap();
    gate.open();
    poll_until(&run.host, "the message, sent or as a draft", |_| {
        run.draft() == "read this" || !outside.engine.prompts.submitted().is_empty()
    });
    let names = draft_attachment_names(&run.host, run.window);
    let both = vec![String::from("long.txt"), String::from("report.md")];
    assert_eq!((outside.engine.prompts.submitted().len(), names), (0, both));
    run.ends();
}

/// Two windows are in one chat and in both the input method still composes as send is pressed in the first. What it
/// writes then is the next message there, and the other window keeps its own. A message that does not arrive is seen
/// beside what was typed since, and in the composer when the chat is shown again with nothing there.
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
            assert_eq!(run.draft(), "你好", "what was typed since is as it was");
            run.converse(ConversationAction::EditDraft(String::new()));
            run.host.poll_background();
            assert_eq!((run.draft().as_str(), run.beside()), ("", vec![sent.to_owned()]), "it is seen beside it");
            // It is in the composer when the chat is shown again with nothing there.
            run.host.open_chat_session(run.window, None).unwrap();
            run.host.open_chat_session(run.window, Some(chat.clone())).unwrap();
            assert_eq!((run.draft().as_str(), run.beside()), (sent, Vec::new()));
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
    let run_a = outside.engine.prompts.submitted()[0].message_id.clone();
    let run_b = outside.engine.prompts.submitted()[1].message_id.clone();

    let report = |session: &SessionId, directory: &CanonicalDirectory, seq: u64, event: TimelineEvent| {
        outside.engine.live.report(EngineLiveNotification::SessionEvent {
            session: session.clone(),
            directory: Ok(directory.clone()),
            event: LiveEvent { generation: gen1, seq: EventSeq::new(seq), event },
        });
    };
    let user_role = codepuppy_session::timeline::MessageRole::User;
    report(&ses_a, &dir_a, 1, TimelineEvent::MessageStarted { message_id: run_a, role: user_role, turn_id: None });
    report(&ses_b, &dir_b, 1, TimelineEvent::MessageStarted { message_id: run_b, role: user_role, turn_id: None });
    report(&ses_a, &dir_a, 2, TimelineEvent::ExecutionStarted { turn_id: None });
    report(&ses_b, &dir_b, 2, TimelineEvent::ExecutionStarted { turn_id: None });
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
        3,
        TimelineEvent::Inbox(InboxEvent::Enqueued {
            item: QueuedPrompt {
                id: item_a.clone(),
                text: String::from("queued for a"),
                files: Vec::new(),
                delivery: PromptDelivery::Queue,
            },
        }),
    );
    report(
        &ses_a,
        &dir_a,
        4,
        TimelineEvent::Inbox(InboxEvent::Enqueued {
            item: QueuedPrompt {
                id: item_ext.clone(),
                text: String::from("from another client"),
                files: Vec::new(),
                delivery: PromptDelivery::Queue,
            },
        }),
    );
    report(
        &ses_b,
        &dir_b,
        3,
        TimelineEvent::Inbox(InboxEvent::Enqueued {
            item: QueuedPrompt {
                id: item_b.clone(),
                text: String::from("queued for b"),
                files: Vec::new(),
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
    let expected_stays =
        codepuppy_ui::I18nCatalog::new(codepuppy_ui::Locale::EnUs).text(Message::ConversationQueuedStays);
    let shown: Vec<String> = rt1.elements().into_iter().filter_map(|info| info.text).collect();
    assert!(
        shown.iter().any(|text| text.contains(expected_stays)),
        "page must tell user the external queued item stays in the previous engine: {shown:?}"
    );

    // End the running turns on gen 1 so gen 2 can start with the new fence.
    report(&ses_a, &dir_a, 5, TimelineEvent::Inbox(InboxEvent::Cancelled { id: item_a }));
    report(&ses_b, &dir_b, 4, TimelineEvent::Inbox(InboxEvent::Cancelled { id: item_b }));
    report(&ses_a, &dir_a, 6, TimelineEvent::ExecutionIdle);
    report(&ses_b, &dir_b, 5, TimelineEvent::ExecutionIdle);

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

/// Shared setup for queued-handover failure & durability scenarios: starts one host with two running chats
/// on gen 1 (`w1`/`ses_a` in `dir_a`, `w2`/`ses_b` in `dir_b`), each with one queued message carrying its own
/// attachment, model, and tier, then optionally closes `w2`.
struct RetiringSetup {
    dir_a: codepuppy_contracts::entities::CanonicalDirectory,
    dir_b: codepuppy_contracts::entities::CanonicalDirectory,
    outside: Outside,
    host: DesktopHost,
    w1: WindowId,
    rt1: Box<Runtime<WindowShell>>,
    w2: Option<(WindowId, Box<Runtime<WindowShell>>)>,
    ses_a: SessionId,
    ses_b: SessionId,
    gen1: codepuppy_contracts::entities::EngineGeneration,
    item_a: codepuppy_contracts::entities::InboxItemId,
    item_b: codepuppy_contracts::entities::InboxItemId,
}

impl RetiringSetup {
    #[inline(never)]
    fn start(root: &TempRoot, close_w2: bool, with_account: bool) -> Box<Self> {
        use codepuppy_contracts::entities::{CanonicalDirectory, InboxItemId};
        use codepuppy_contracts::session::PromptDelivery;
        use codepuppy_engine::EngineLiveNotification;
        use codepuppy_session::dock::{InboxEvent, QueuedPrompt};
        use codepuppy_session::timeline::{LiveEvent, TimelineEvent};
        use codepuppy_ui::host::Env;

        let dir_a_path = root.path.join("project-a");
        let dir_b_path = root.path.join("project-b");
        std::fs::create_dir_all(&dir_a_path).unwrap();
        std::fs::create_dir_all(&dir_b_path).unwrap();
        let dir_a = CanonicalDirectory::new(std::fs::canonicalize(&dir_a_path).unwrap().to_str().unwrap()).unwrap();
        let dir_b = CanonicalDirectory::new(std::fs::canonicalize(&dir_b_path).unwrap().to_str().unwrap()).unwrap();

        let outside = computer(&[CHAT, REASONER]);
        run_with_a_key(&outside, root);

        let host = outside.compose(root, CompositionProfile::Production).unwrap().desktop_host(config(&outside));
        let open_in = |folder: CanonicalDirectory| {
            let shell = host.open_window_in(folder);
            let window = shell.window();
            let mut rt = Box::new(shell.headless(VIEWPORT, Env::new(false, 2.0)));
            rt.frame(0.0);
            poll_until(&host, "window folder ready", |host| host.chat(window).is_some());
            (window, rt)
        };
        let (w1, rt1) = open_in(dir_a.clone());
        let (w2, rt2) = open_in(dir_b.clone());
        poll_until(&host, "restore done", |host| host.schedule_l2_restore() && host.pending_background_jobs() == 0);
        if with_account {
            sign_in(&host, &outside, w1, "user-handover");
        }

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

        pick(w1, CHAT);
        press_send(&host, w1, "running in a");
        poll_until(&host, "running a sent", |_| outside.engine.prompts.submitted().len() == 1);
        host.flush_background();
        let ses_a = host.chat(w1).unwrap().session.expect("ses_a");

        pick(w2, REASONER);
        press_send(&host, w2, "running in b");
        poll_until(&host, "running b sent", |_| outside.engine.prompts.submitted().len() == 2);
        host.flush_background();
        let ses_b = host.chat(w2).unwrap().session.expect("ses_b");

        let gen1 = outside.engine.submitted_by_generation.lock().unwrap()[0].0;
        let run_a = outside.engine.prompts.submitted()[0].message_id.clone();
        let run_b = outside.engine.prompts.submitted()[1].message_id.clone();
        let report = |session: &SessionId, directory: &CanonicalDirectory, seq: u64, event: TimelineEvent| {
            outside.engine.live.report(EngineLiveNotification::SessionEvent {
                session: session.clone(),
                directory: Ok(directory.clone()),
                event: LiveEvent { generation: gen1, seq: EventSeq::new(seq), event },
            });
        };
        let user_role = codepuppy_session::timeline::MessageRole::User;
        report(&ses_a, &dir_a, 1, TimelineEvent::MessageStarted { message_id: run_a, role: user_role, turn_id: None });
        report(&ses_b, &dir_b, 1, TimelineEvent::MessageStarted { message_id: run_b, role: user_role, turn_id: None });
        report(&ses_a, &dir_a, 2, TimelineEvent::ExecutionStarted { turn_id: None });
        report(&ses_b, &dir_b, 2, TimelineEvent::ExecutionStarted { turn_id: None });
        host.flush_background();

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

        let item_a = InboxItemId::new(msg_a.as_str()).unwrap();
        let item_b = InboxItemId::new(msg_b.as_str()).unwrap();
        report(
            &ses_a,
            &dir_a,
            3,
            TimelineEvent::Inbox(InboxEvent::Enqueued {
                item: QueuedPrompt {
                    id: item_a.clone(),
                    text: String::from("queued for a"),
                    files: Vec::new(),
                    delivery: PromptDelivery::Queue,
                },
            }),
        );
        report(
            &ses_b,
            &dir_b,
            3,
            TimelineEvent::Inbox(InboxEvent::Enqueued {
                item: QueuedPrompt {
                    id: item_b.clone(),
                    text: String::from("queued for b"),
                    files: Vec::new(),
                    delivery: PromptDelivery::Queue,
                },
            }),
        );
        host.flush_background();

        let w2_slot = if close_w2 {
            drop(rt2);
            host.close_window(w2);
            host.flush_background();
            None
        } else {
            Some((w2, rt2))
        };
        Box::new(Self { dir_a, dir_b, outside, host, w1, rt1, w2: w2_slot, ses_a, ses_b, gen1, item_a, item_b })
    }

    fn report_gen1(
        &self,
        session: &SessionId,
        dir: &codepuppy_contracts::entities::CanonicalDirectory,
        seq: u64,
        event: codepuppy_session::timeline::TimelineEvent,
    ) {
        use codepuppy_engine::EngineLiveNotification;
        use codepuppy_session::timeline::LiveEvent;
        self.outside.engine.live.report(EngineLiveNotification::SessionEvent {
            session: session.clone(),
            directory: Ok(dir.clone()),
            event: LiveEvent { generation: self.gen1, seq: EventSeq::new(seq + 1), event },
        });
    }

    /// The turn of `session` ends on the first engine, which gave `item` away before.
    fn rests(&self, session: &SessionId, dir: &CanonicalDirectory, item: &InboxItemId) {
        use codepuppy_session::dock::InboxEvent;
        use codepuppy_session::timeline::TimelineEvent;
        self.report_gen1(session, dir, 3, TimelineEvent::Inbox(InboxEvent::Cancelled { id: item.clone() }));
        self.report_gen1(session, dir, 4, TimelineEvent::ExecutionIdle);
    }

    /// The first engine rests and makes room for the next one.
    fn both_rest(&self) {
        self.rests(&self.ses_a, &self.dir_a, &self.item_a);
        self.rests(&self.ses_b, &self.dir_b, &self.item_b);
    }

    /// The messages the next engine got, in order.
    fn on_the_next(&self) -> Vec<String> {
        let sent = self.outside.engine.submitted_by_generation.lock().unwrap();
        sent.iter().filter(|(engine, _)| *engine != self.gen1).map(|(_, sent)| sent.message_id.to_string()).collect()
    }

    /// Both queued messages were taken from the first engine and wait here.
    fn are_here(&self) {
        poll_until(&self.host, "both messages here", |host| {
            host.session_snapshot().outgoing.values().filter(|sent| sent.place.is_here()).count() == 2
        });
    }

    fn end(self) {
        drop(self.rt1);
        drop(self.w2);
        self.host.shutdown(Duration::from_secs(5));
    }
}

fn tells_notice(host: &DesktopHost, window: WindowId, message: Message) -> bool {
    host.place(window, Place::Notices).is_some_and(|node| format!("{node:?}").contains(message.key()))
}

/// The names of the files `parts` are. Nothing else is among them.
fn only_files(parts: &[PromptPartSnapshotV1]) -> Vec<&str> {
    parts
        .iter()
        .map(|part| match part {
            PromptPartSnapshotV1::File { filename, .. } => filename.as_deref().unwrap_or_default(),
            other => panic!("{other:?} goes along, and nobody wrote it"),
        })
        .collect()
}

fn draft_attachment_names(host: &DesktopHost, window: WindowId) -> Vec<String> {
    let key = host.draft_key(window).unwrap();
    host.session_snapshot()
        .drafts
        .get(&key)
        .map(|draft| draft.attachments.iter().filter_map(|file| file.filename.clone()).collect())
        .unwrap_or_default()
}

/// Ensures held gates open even if a red-first assertion panics, so worker threads never wait out drop grace.
struct OpenOnDrop(Arc<StepGate>);
impl Drop for OpenOnDrop {
    fn drop(&mut self) {
        self.0.open();
    }
}

/// I-41 + EP: when the next engine refuses to start after withdraw, both an open chat and a windowless
/// chat (opened again later) get the relocated message back intact with the plain reason why.
#[test]
fn relocated_queued_message_comes_back_on_next_engine_failure_and_windowless_reopen() {
    use codepuppy_session::ReconcileOutcome;
    use codepuppy_session::dock::InboxEvent;
    use codepuppy_session::timeline::TimelineEvent;
    use codepuppy_ui::host::Env;

    let root = TempRoot::new("send-relocate-engine-fail", BuildChannel::Dev);
    let setup = RetiringSetup::start(&root, true, false);
    setup.outside.engine.prompts.probes.lock().unwrap().extend([ReconcileOutcome::Absent, ReconcileOutcome::Absent]);
    setup.outside.engine.fail_next_start("engine-exited");
    let starts_before = setup.outside.engine.start_count();
    setup.outside.engine.take_folder_back();

    poll_until(&setup.host, "probed absent on gen 1", |host| {
        setup.outside.engine.probed_by_generation.lock().unwrap().len() == 2
            && host.session_snapshot().outgoing.values().filter(|r| r.place.is_here()).count() == 2
    });
    setup.report_gen1(
        &setup.ses_a,
        &setup.dir_a,
        3,
        TimelineEvent::Inbox(InboxEvent::Cancelled { id: setup.item_a.clone() }),
    );
    setup.report_gen1(
        &setup.ses_b,
        &setup.dir_b,
        3,
        TimelineEvent::Inbox(InboxEvent::Cancelled { id: setup.item_b.clone() }),
    );
    setup.report_gen1(&setup.ses_a, &setup.dir_a, 4, TimelineEvent::ExecutionIdle);
    setup.report_gen1(&setup.ses_b, &setup.dir_b, 4, TimelineEvent::ExecutionIdle);

    poll_until(&setup.host, "gen 2 start attempt failed", |host| {
        setup.outside.engine.start_count() > starts_before
            && host.pending_background_jobs() == 0
            && host.page(setup.w1).unwrap().find(HELD).is_none()
    });
    assert_eq!(setup.host.draft(setup.w1), "queued for a", "open chat gets message back");
    assert_eq!(draft_attachment_names(&setup.host, setup.w1), ["spec_a.md"]);
    assert!(on_its_way(&setup.host, setup.w1).is_empty(), "visible only in composer, not also on its way");
    assert!(
        tells_notice(&setup.host, setup.w1, Message::ConversationEngineOffline),
        "open chat says why it did not go out"
    );

    // Open windowless chat B in a new window: message, attachment and reason must all be there once!
    let shell3 = setup.host.open_window_in(setup.dir_b.clone());
    let w3 = shell3.window();
    let mut rt3 = Box::new(shell3.headless(VIEWPORT, Env::new(false, 2.0)));
    rt3.frame(0.0);
    poll_until(&setup.host, "w3 folder ready", |host| host.chat(w3).is_some());
    setup.host.open_chat_session(w3, Some(setup.ses_b.clone())).unwrap();
    rt3.invalidate();
    rt3.frame(0.1);
    assert_eq!(setup.host.draft(w3), "queued for b", "windowless chat restores message once reopened");
    assert_eq!(draft_attachment_names(&setup.host, w3), ["notes_b.md"]);
    assert!(on_its_way(&setup.host, w3).is_empty());
    assert!(
        tells_notice(&setup.host, w3, Message::ConversationEngineOffline),
        "reopened windowless chat says why it did not go out"
    );
    drop(rt3);
    setup.end();
}

/// I-41 + Unit 1 Rule 3 (Finding 659+687): when `LaneName::Prompt` refuses a relocation step (`Ask` or
/// `Send`) with `QueueFull`, only that step ends (`outgoing_step_not_begun`), and as soon as the queue
/// drains (`wake_outgoing_backoff`), the driver resumes immediately and delivers both messages to `gen2`.
#[test]
fn relocated_queued_message_comes_back_when_prompt_lane_refuses_job() {
    use codepuppy_session::ReconcileOutcome;
    use codepuppy_session::dock::InboxEvent;
    use codepuppy_session::timeline::TimelineEvent;

    let root = TempRoot::new("send-relocate-lane-full", BuildChannel::Dev);
    let setup = RetiringSetup::start(&root, true, false);
    setup.outside.engine.prompts.probes.lock().unwrap().extend([ReconcileOutcome::Absent, ReconcileOutcome::Absent]);

    // Block controls so we can fill all 64 slots of LaneName::Prompt BEFORE Withdraw finishes into Ask!
    let controls_gate = setup.outside.engine.controls.hold();
    let _open_controls = OpenOnDrop(Arc::clone(&controls_gate));
    for _ in 0..64 {
        setup.host.conversation_action(setup.w1, ConversationAction::Compact).unwrap();
    }
    setup.outside.engine.take_folder_back();
    setup.host.poll_background();

    // Release controls so the queue drains -> wake_outgoing_backoff resumes Withdraw -> Ask -> Send!
    controls_gate.open();
    setup.report_gen1(
        &setup.ses_a,
        &setup.dir_a,
        3,
        TimelineEvent::Inbox(InboxEvent::Cancelled { id: setup.item_a.clone() }),
    );
    setup.report_gen1(
        &setup.ses_b,
        &setup.dir_b,
        3,
        TimelineEvent::Inbox(InboxEvent::Cancelled { id: setup.item_b.clone() }),
    );
    setup.report_gen1(&setup.ses_a, &setup.dir_a, 4, TimelineEvent::ExecutionIdle);
    setup.report_gen1(&setup.ses_b, &setup.dir_b, 4, TimelineEvent::ExecutionIdle);

    poll_until(&setup.host, "queue drained and gen 2 received both relocated messages", |_| {
        setup.outside.engine.submitted_by_generation.lock().unwrap().iter().filter(|(g, _)| *g != setup.gen1).count()
            == 2
    });
    setup.host.flush_background();
    setup.end();
}

/// I-41 + EP: when the user signs out while relocated messages wait for the next engine, both open and
/// windowless chats get their messages back intact with the plain reason why.
#[test]
fn relocated_queued_message_comes_back_on_sign_out() {
    use codepuppy_session::ReconcileOutcome;
    use codepuppy_session::dock::InboxEvent;
    use codepuppy_session::timeline::TimelineEvent;
    use codepuppy_ui::host::Env;

    let root = TempRoot::new("send-relocate-sign-out", BuildChannel::Dev);
    let setup = RetiringSetup::start(&root, true, true);
    setup.outside.engine.prompts.probes.lock().unwrap().extend([ReconcileOutcome::Absent, ReconcileOutcome::Absent]);
    setup.outside.engine.take_folder_back();
    poll_until(&setup.host, "probed absent and waiting for gen 2", |host| {
        setup.outside.engine.probed_by_generation.lock().unwrap().len() == 2
            && host.page(setup.w1).unwrap().find(HELD).is_some()
    });
    setup.report_gen1(
        &setup.ses_a,
        &setup.dir_a,
        3,
        TimelineEvent::Inbox(InboxEvent::Cancelled { id: setup.item_a.clone() }),
    );
    setup.report_gen1(
        &setup.ses_b,
        &setup.dir_b,
        3,
        TimelineEvent::Inbox(InboxEvent::Cancelled { id: setup.item_b.clone() }),
    );
    setup.host.poll_background();

    sign_out(&setup.host, setup.w1);
    setup.host.flush_background();

    assert_eq!(setup.host.draft(setup.w1), "queued for a", "sign-out returns relocated message to draft");
    assert_eq!(draft_attachment_names(&setup.host, setup.w1), ["spec_a.md"]);
    assert!(
        tells_notice(&setup.host, setup.w1, Message::ConversationEngineOffline),
        "sign-out tells user why it did not go out"
    );
    // Windowless chat B also returns on sign-out and is there when opened again.
    let shell3 = setup.host.open_window_in(setup.dir_b.clone());
    let w3 = shell3.window();
    let mut rt3 = Box::new(shell3.headless(VIEWPORT, Env::new(false, 2.0)));
    rt3.frame(0.0);
    poll_until(&setup.host, "w3 ready", |host| host.chat(w3).is_some());
    setup.host.open_chat_session(w3, Some(setup.ses_b.clone())).unwrap();
    assert_eq!(setup.host.draft(w3), "queued for b");
    assert_eq!(draft_attachment_names(&setup.host, w3), ["notes_b.md"]);
    assert!(tells_notice(&setup.host, w3, Message::ConversationEngineOffline));
    drop(rt3);
    setup.end();
}

#[inline(never)]
fn verify_restart_unsent(
    root: &TempRoot,
    chat_a: (&codepuppy_contracts::entities::CanonicalDirectory, &SessionId, &str),
    chat_b: (&codepuppy_contracts::entities::CanonicalDirectory, &SessionId, &str),
    snapshot_bytes: Option<Vec<u8>>,
    step_label: &str,
) {
    use codepuppy_ui::host::Env;

    let (dir_a, ses_a, expected_a) = chat_a;
    let (dir_b, ses_b, expected_b) = chat_b;
    let store_path = root.compose().unsent_texts.path().to_path_buf();
    match snapshot_bytes {
        Some(bytes) => std::fs::write(&store_path, bytes).unwrap(),
        None => {
            let _ = std::fs::remove_file(&store_path);
        }
    }
    let outside2 = computer(&[CHAT, REASONER]);
    outside2
        .engine
        .prompts
        .probes
        .lock()
        .unwrap()
        .extend([codepuppy_session::ReconcileOutcome::Absent, codepuppy_session::ReconcileOutcome::Absent]);
    let host2 = outside2.compose(root, CompositionProfile::Production).unwrap().desktop_host(config(&outside2));
    let shell_a = host2.open_window_in(dir_a.clone());
    let wa = shell_a.window();
    let mut rta = Box::new(shell_a.headless(VIEWPORT, Env::new(false, 2.0)));
    rta.frame(0.0);
    let shell_b = host2.open_window_in(dir_b.clone());
    let wb = shell_b.window();
    let mut rtb = Box::new(shell_b.headless(VIEWPORT, Env::new(false, 2.0)));
    rtb.frame(0.0);
    poll_until(&host2, "restart restore", |host| {
        host.chat(wa).is_some()
            && host.chat(wb).is_some()
            && host.schedule_l2_restore()
            && host.pending_background_jobs() == 0
            && host.session_snapshot().outgoing.is_empty()
    });
    host2.open_chat_session(wa, Some(ses_a.clone())).unwrap();
    host2.open_chat_session(wb, Some(ses_b.clone())).unwrap();
    assert_eq!(host2.draft(wa), expected_a, "{step_label}: open chat A draft after restart");
    assert_eq!(host2.draft(wb), expected_b, "{step_label}: windowless chat B draft after restart");
    drop(rta);
    drop(rtb);
    host2.shutdown(Duration::from_secs(5));
}

/// I-41 + EP: a queued message is written to the unsent store BEFORE Withdraw leaves for the retiring engine,
/// survives an app kill in each of the three steps (Withdraw, Probe, waiting for next engine) once and not twice,
/// and leaves the unsent store once the next engine has it.
#[test]
fn relocated_queued_message_is_persisted_before_withdraw_and_survives_kill_at_all_three_steps_once() {
    use codepuppy_session::ReconcileOutcome;
    use codepuppy_session::dock::InboxEvent;
    use codepuppy_session::timeline::TimelineEvent;

    // Step 1 kill: held inside Withdraw (CancelQueued) — unsent store MUST already have both BEFORE Withdraw runs!
    {
        let root = TempRoot::new("send-kill-step1", BuildChannel::Dev);
        let setup = RetiringSetup::start(&root, true, false);
        let store_path = root.compose().unsent_texts.path().to_path_buf();
        let cancel_gate = setup.outside.engine.controls.hold();
        let _open_cancel = OpenOnDrop(Arc::clone(&cancel_gate));
        setup.outside.engine.take_folder_back();
        poll_until(&setup.host, "withdraw entered", |_| cancel_gate.entered() >= 1);

        let on_disk = UnsentTexts::decode(&std::fs::read(&store_path).unwrap()).unwrap();
        let msg_a = codepuppy_contracts::entities::MessageId::new(setup.item_a.as_str()).unwrap();
        let msg_b = codepuppy_contracts::entities::MessageId::new(setup.item_b.as_str()).unwrap();
        assert!(
            on_disk.has_outgoing(&msg_a),
            "must be persisted as OutgoingRecord in unsent store BEFORE withdraw leaves"
        );
        assert!(
            on_disk.has_outgoing(&msg_b),
            "windowless chat must also be persisted as OutgoingRecord BEFORE withdraw leaves"
        );
        let kill_bytes = std::fs::read(&store_path).ok();
        let (dir_a, dir_b, ses_a, ses_b) =
            (setup.dir_a.clone(), setup.dir_b.clone(), setup.ses_a.clone(), setup.ses_b.clone());
        cancel_gate.open();
        setup.end();
        verify_restart_unsent(
            &root,
            (&dir_a, &ses_a, "queued for a"),
            (&dir_b, &ses_b, "queued for b"),
            kill_bytes,
            "step 1 (withdraw)",
        );
    }

    // Step 2 kill: held inside Probe — unsent store still holds both once.
    {
        let root = TempRoot::new("send-kill-step2", BuildChannel::Dev);
        let setup = RetiringSetup::start(&root, true, false);
        let store_path = root.compose().unsent_texts.path().to_path_buf();
        let probe_gate = setup.outside.engine.prompts.hold_probes();
        let _open_probe = OpenOnDrop(Arc::clone(&probe_gate));
        setup.outside.engine.take_folder_back();
        poll_until(&setup.host, "probe entered", |_| probe_gate.entered() >= 1);

        let kill_bytes = std::fs::read(&store_path).ok();
        let (dir_a, dir_b, ses_a, ses_b) =
            (setup.dir_a.clone(), setup.dir_b.clone(), setup.ses_a.clone(), setup.ses_b.clone());
        probe_gate.open();
        setup.end();
        verify_restart_unsent(
            &root,
            (&dir_a, &ses_a, "queued for a"),
            (&dir_b, &ses_b, "queued for b"),
            kill_bytes,
            "step 2 (probe)",
        );
    }

    // Step 3 kill: Probe returned Absent, waiting for gen 2; then after gen 2 takes over, gone from unsent store.
    {
        let root = TempRoot::new("send-kill-step3", BuildChannel::Dev);
        let setup = RetiringSetup::start(&root, true, false);
        let store_path = root.compose().unsent_texts.path().to_path_buf();
        setup
            .outside
            .engine
            .prompts
            .probes
            .lock()
            .unwrap()
            .extend([ReconcileOutcome::Absent, ReconcileOutcome::Absent]);
        setup.outside.engine.take_folder_back();
        poll_until(&setup.host, "probed absent and waiting for gen 2", |host| {
            setup.outside.engine.probed_by_generation.lock().unwrap().len() == 2
                && host.page(setup.w1).unwrap().find(HELD).is_some()
        });
        let kill_bytes = std::fs::read(&store_path).ok();

        // Let gen 2 take both over and confirm they leave the unsent store cleanly.
        setup.report_gen1(
            &setup.ses_a,
            &setup.dir_a,
            3,
            TimelineEvent::Inbox(InboxEvent::Cancelled { id: setup.item_a.clone() }),
        );
        setup.report_gen1(
            &setup.ses_b,
            &setup.dir_b,
            3,
            TimelineEvent::Inbox(InboxEvent::Cancelled { id: setup.item_b.clone() }),
        );
        setup.report_gen1(&setup.ses_a, &setup.dir_a, 4, TimelineEvent::ExecutionIdle);
        setup.report_gen1(&setup.ses_b, &setup.dir_b, 4, TimelineEvent::ExecutionIdle);
        poll_until(&setup.host, "gen 2 took both", |_| {
            setup
                .outside
                .engine
                .submitted_by_generation
                .lock()
                .unwrap()
                .iter()
                .filter(|(g, _)| *g != setup.gen1)
                .count()
                == 2
        });
        setup.host.flush_background();
        // Rule 1 (Finding 778): while admitted into gen 2's inbox (before delivered as user message), still on disk!
        let msg_a = codepuppy_contracts::entities::MessageId::new(setup.item_a.as_str()).unwrap();
        let msg_b = codepuppy_contracts::entities::MessageId::new(setup.item_b.as_str()).unwrap();
        let on_disk = || UnsentTexts::decode(&std::fs::read(&store_path).unwrap()).unwrap();
        let before_delivered = on_disk();
        assert!(before_delivered.has_outgoing(&msg_a) && before_delivered.has_outgoing(&msg_b));

        // Once delivered as user messages of their chats, they leave the unsent store on disk.
        let gen2 = setup.outside.engine.started().into_iter().map(|s| s.generation).find(|g| *g > setup.gen1).unwrap();
        for (ses, id) in [(&setup.ses_a, msg_a.clone()), (&setup.ses_b, msg_b.clone())] {
            setup
                .host
                .session_history(
                    ses.clone(),
                    HistorySnapshot {
                        generation: gen2,
                        seq: EventSeq::new(10),
                        messages: vec![codepuppy_session::timeline::HistoryMessage {
                            id,
                            role: codepuppy_session::timeline::MessageRole::User,
                            turn_id: None,
                            facts: codepuppy_session::timeline::MessageFacts::default(),
                            parts: Vec::new(),
                        }],
                        execution: HistoryExecution::Idle,
                        inbox: Vec::new(),
                        checkpoint: None,
                        last_agent: None,
                        last_model: None,
                    },
                )
                .unwrap();
        }
        setup.host.flush_background();
        poll_until(&setup.host, "delivered messages cleared from unsent store on disk", |_| {
            let d = on_disk();
            !d.has_outgoing(&msg_a) && !d.has_outgoing(&msg_b)
        });
        let after_gen2_bytes = std::fs::read(&store_path).ok();
        let (dir_a, dir_b, ses_a, ses_b) =
            (setup.dir_a.clone(), setup.dir_b.clone(), setup.ses_a.clone(), setup.ses_b.clone());
        setup.end();

        verify_restart_unsent(
            &root,
            (&dir_a, &ses_a, "queued for a"),
            (&dir_b, &ses_b, "queued for b"),
            kill_bytes,
            "step 3 (waiting for next engine)",
        );
        verify_restart_unsent(
            &root,
            (&dir_a, &ses_a, ""),
            (&dir_b, &ses_b, ""),
            after_gen2_bytes,
            "after next engine took over",
        );
    }
}

/// I-41 + Unit 1 Rule 4 (Finding 222 + OBS 1472): when the retiring engine's probe reports the item is
/// STILL in the inbox (withdraw failed), the page says so via `Message::ConversationQueuedStays` while
/// `Withdraw` keeps retrying with exponential backoff for as long as that engine lives.
#[test]
fn relocated_queued_message_still_in_inbox_retries_withdraw_once_then_stays_in_old_fence() {
    use codepuppy_session::QueuedProbe;
    use codepuppy_session::dock::InboxEvent;
    use codepuppy_session::timeline::TimelineEvent;

    let root = TempRoot::new("send-still-queued-retry", BuildChannel::Dev);
    let mut setup = RetiringSetup::start(&root, true, false);
    setup.report_gen1(
        &setup.ses_b,
        &setup.dir_b,
        3,
        TimelineEvent::Inbox(InboxEvent::Delivered { id: setup.item_b.clone() }),
    );
    setup.host.flush_background();

    // First two probes report StillQueued, third reports Absent once withdraw finally takes effect.
    setup.outside.engine.prompts.queued_probes.lock().unwrap().extend([
        QueuedProbe::StillQueued,
        QueuedProbe::StillQueued,
        QueuedProbe::Absent,
    ]);
    setup.outside.engine.take_folder_back();

    poll_until(&setup.host, "first withdraw failed -> stays_in_old_fence shown", |host| {
        setup.outside.engine.probed_by_generation.lock().unwrap().len() == 1
            && host.session_snapshot().stays_in_old_fence(&setup.ses_a, &setup.item_a)
    });
    assert!(
        !setup.host.session_snapshot().stays_in_old_fence(&setup.ses_b, &setup.item_b),
        "delivered item is not marked stays_in_old_fence"
    );
    setup.rt1.invalidate();
    setup.rt1.frame(0.1);
    let expected_stays_label = I18nCatalog::new(Locale::EnUs).text(Message::ConversationQueuedStays);
    let shown: Vec<String> = setup.rt1.elements().into_iter().filter_map(|info| info.text).collect();
    assert!(
        shown.iter().any(|text| text.contains(expected_stays_label)),
        "page must display Message::ConversationQueuedStays ({expected_stays_label}): {shown:?}"
    );

    // Advance manual clock across backoff (500ms -> 2nd withdraw, 1000ms -> 3rd withdraw succeeds!).
    setup.outside.clock.advance_millis(500);
    poll_until(&setup.host, "second withdraw tried after 500ms backoff", |_| {
        setup.outside.engine.probed_by_generation.lock().unwrap().len() == 2
    });
    setup.outside.clock.advance_millis(1_000);
    poll_until(&setup.host, "third withdraw confirmed Absent and cleared stays_in_old_fence", |host| {
        setup.outside.engine.probed_by_generation.lock().unwrap().len() == 3
            && !host.session_snapshot().stays_in_old_fence(&setup.ses_a, &setup.item_a)
    });
    setup.end();
}

/// Joints a + b: `keeps_out_of_the_fence_of` is asked again for the next engine after a move (so a second
/// folder takeback while `gen2` starts skips `gen2` and sends once on `gen3`), and the message carries its
/// submitted tier across the move, an app restart, and a going back (`EditMessage` / `Revert`).
#[test]
fn relocated_queued_message_rechecks_fence_on_second_takeback_and_preserves_tier_across_restart_and_revert() {
    use codepuppy_contracts::entities::PartId;
    use codepuppy_contracts::permissions::{ASK_AGENT, READONLY_AGENT};
    use codepuppy_session::composer::ENGINE_AGENT;
    use codepuppy_session::dock::InboxEvent;
    use codepuppy_session::timeline::{
        HistoryMessage, HistoryPart, MessageFacts, MessageRole, PartPayload, TextPart, TimelineEvent,
    };
    use codepuppy_session::{LastAgent, ReconcileOutcome};
    use codepuppy_ui::host::Env;

    let root = TempRoot::new("send-second-takeback-and-tier", BuildChannel::Dev);
    let setup = RetiringSetup::start(&root, true, false);
    setup.outside.engine.prompts.probes.lock().unwrap().extend([ReconcileOutcome::Absent, ReconcileOutcome::Absent]);
    setup.outside.engine.take_folder_back();
    poll_until(&setup.host, "withdrawn and probed absent on gen 1", |host| {
        setup.outside.engine.probed_by_generation.lock().unwrap().len() == 2
            && host.page(setup.w1).unwrap().find(HELD).is_some()
    });

    // Hold gen 2 start so gen 2 captures taken_back == 1, then take a folder back AGAIN before releasing gen 2.
    let starts_gate = setup.outside.engine.hold_starts();
    let _open_starts = OpenOnDrop(Arc::clone(&starts_gate));
    setup.report_gen1(
        &setup.ses_a,
        &setup.dir_a,
        3,
        TimelineEvent::Inbox(InboxEvent::Cancelled { id: setup.item_a.clone() }),
    );
    setup.report_gen1(
        &setup.ses_b,
        &setup.dir_b,
        3,
        TimelineEvent::Inbox(InboxEvent::Cancelled { id: setup.item_b.clone() }),
    );
    setup.report_gen1(&setup.ses_a, &setup.dir_a, 4, TimelineEvent::ExecutionIdle);
    setup.report_gen1(&setup.ses_b, &setup.dir_b, 4, TimelineEvent::ExecutionIdle);
    poll_until(&setup.host, "gen 2 entered start gate", |_| starts_gate.entered() >= 1);

    // Second takeback makes gen 2 outdated too; `keeps_out_of_the_fence_of(gen2)` must reject gen 2 and land on gen 3.
    setup.outside.engine.take_folder_back();
    starts_gate.open();

    poll_until(&setup.host, "both queued messages sent on gen 3", |_| {
        setup.outside.engine.submitted_by_generation.lock().unwrap().iter().filter(|(g, _)| *g != setup.gen1).count()
            == 2
    });
    setup.host.flush_background();

    let later_gens: Vec<_> =
        setup.outside.engine.started().into_iter().map(|s| s.generation).filter(|g| *g > setup.gen1).collect();
    assert!(
        later_gens.len() >= 2,
        "outdated gen 2 and gen 3 must both have started after {:?}: {later_gens:?}",
        setup.gen1
    );
    let (gen2, gen3) = (later_gens[0], later_gens[1]);
    assert!(gen3 > gen2, "gen 3 ({gen3:?}) must follow outdated gen 2 ({gen2:?})");
    let after_gen1: Vec<_> = setup
        .outside
        .engine
        .submitted_by_generation
        .lock()
        .unwrap()
        .iter()
        .filter(|(g, _)| *g != setup.gen1)
        .cloned()
        .collect();
    assert!(
        after_gen1.iter().all(|(g, _)| *g != gen2 && *g == gen3),
        "nothing may be sent to outdated gen 2 ({gen2:?}); both land once on gen 3 ({gen3:?}): {after_gen1:?}"
    );
    let moved_a = after_gen1.iter().find(|(_, s)| s.session_id == Some(setup.ses_a.clone())).map(|(_, s)| s).unwrap();
    let moved_b = after_gen1.iter().find(|(_, s)| s.session_id == Some(setup.ses_b.clone())).map(|(_, s)| s).unwrap();
    assert_eq!((moved_a.tier, moved_a.agent.as_deref()), (Some(PermissionTier::Ask), Some(ASK_AGENT)));
    assert_eq!((moved_b.tier, moved_b.agent.as_deref()), (Some(PermissionTier::ReadOnly), Some(READONLY_AGENT)));
    let key_a = setup.host.draft_key(setup.w1).unwrap();
    assert_eq!(setup.host.session_snapshot().submitted_tier(&key_a), Some(PermissionTier::Ask));
    assert_eq!(setup.host.session_snapshot().tier(&key_a), Some(PermissionTier::Ask));

    let msg_a_id = moved_a.message_id.clone();
    let dir_a = setup.dir_a.clone();
    let ses_a = setup.ses_a.clone();
    setup.end();

    // Restart over the same data root: history restores the last submitted tier (`Ask`), and going back (`EditMessage`)
    // then sending in `Auto` switches the engine explicitly to `Auto` (`build`) and shows `Auto`.
    let outside2 = computer(&[CHAT, REASONER]);
    run_with_a_key(&outside2, &root);
    let host2 = outside2.compose(&root, CompositionProfile::Production).unwrap().desktop_host(config(&outside2));
    let shell_a = host2.open_window_in(dir_a);
    let wa = shell_a.window();
    let mut rta = Box::new(shell_a.headless(VIEWPORT, Env::new(false, 2.0)));
    rta.frame(0.0);
    poll_until(&host2, "restart ready", |host| {
        host.chat(wa).is_some() && host.schedule_l2_restore() && host.pending_background_jobs() == 0
    });
    host2.open_chat_session(wa, Some(ses_a.clone())).unwrap();
    host2.flush_background();
    let restart_gen = outside2
        .engine
        .starts
        .lock()
        .unwrap()
        .first()
        .map(|s| s.generation)
        .unwrap_or_else(|| codepuppy_contracts::entities::EngineGeneration::new(1));
    host2
        .session_history(
            ses_a.clone(),
            HistorySnapshot {
                generation: restart_gen,
                seq: EventSeq::new(5),
                messages: vec![HistoryMessage {
                    id: msg_a_id.clone(),
                    role: MessageRole::User,
                    turn_id: None,
                    facts: MessageFacts::default(),
                    parts: vec![HistoryPart {
                        id: PartId::new("prt_a1").unwrap(),
                        payload: PartPayload::Text(TextPart { text: String::from("queued for a") }),
                    }],
                }],
                execution: HistoryExecution::Idle,
                inbox: Vec::new(),
                checkpoint: None,
                last_agent: Some(LastAgent { message_id: msg_a_id.clone(), agent: Some(ASK_AGENT.to_owned()) }),
                last_model: Some(LastModel {
                    message_id: msg_a_id.clone(),
                    model: model_ref(BYOK, CHAT),
                    variant: None,
                }),
            },
        )
        .unwrap();
    host2.flush_background();

    let key_wa = host2.draft_key(wa).unwrap();
    assert_eq!(host2.session_snapshot().submitted_tier(&key_wa), Some(PermissionTier::Ask), "tier after restart");
    assert_eq!(host2.session_snapshot().tier(&key_wa), Some(PermissionTier::Ask));

    // Go back (`EditMessage` -> `Revert`), switch tier to `Auto`, and send again: shown tier and run tier are both `Auto`.
    host2.conversation_action(wa, ConversationAction::EditMessage(msg_a_id)).unwrap();
    poll_until(&host2, "revert restored text to draft", |host| host.draft(wa) == "queued for a");
    assert_eq!(host2.session_snapshot().tier(&key_wa), Some(PermissionTier::Ask), "tier preserved on revert");

    host2.conversation_action(wa, ConversationAction::SelectTier(PermissionTier::Auto)).unwrap();
    host2.conversation_action(wa, ConversationAction::Send).unwrap();
    poll_until(&host2, "edited message sent after revert", |_| outside2.engine.prompts.submitted().len() == 1);
    host2.flush_background();

    let sent_after_revert = &outside2.engine.prompts.submitted()[0];
    assert_eq!(
        (sent_after_revert.tier, sent_after_revert.agent.as_deref()),
        (Some(PermissionTier::Auto), Some(ENGINE_AGENT))
    );
    assert_eq!(host2.session_snapshot().submitted_tier(&key_wa), Some(PermissionTier::Auto));
    assert_eq!(host2.session_snapshot().tier(&key_wa), Some(PermissionTier::Auto));

    drop(rta);
    host2.shutdown(Duration::from_secs(5));
}

/// Joint c: an approval card waiting for the old engine is ended when that engine retires (even before `gen2`
/// starts), and when permissions (`ProtectedRoots` credential store) refuse an attachment of the withdrawn
/// message, it comes back by the single `come_back` rule in both open and windowless chats.
#[cfg(unix)]
#[test]
fn relocated_queued_message_refused_by_permissions_comes_back_and_ends_old_engine_approval_card() {
    use codepuppy_contracts::entities::{AccountEpoch, ApprovalRequestId};
    use codepuppy_contracts::primitives::EpochFence;
    use codepuppy_engine::{EngineApproval, EngineLiveNotification};
    use codepuppy_session::ReconcileOutcome;
    use codepuppy_session::dock::InboxEvent;
    use codepuppy_session::timeline::TimelineEvent;
    use codepuppy_ui::host::Env;

    let root = TempRoot::new("send-relocate-perm-refused", BuildChannel::Dev);
    let setup = RetiringSetup::start(&root, true, false);

    // Gen 1 asks an approval card in ses_a while its turn runs.
    setup.outside.engine.live.report(EngineLiveNotification::ApprovalAsked(EngineApproval {
        request: ApprovalRequestId::new("per_old_gen1").unwrap(),
        session: setup.ses_a.clone(),
        fence: EpochFence { account_epoch: AccountEpoch::new(0), engine_generation: setup.gen1, workspace_id: None },
        directory: Ok(setup.dir_a.clone()),
        action: String::from("edit"),
        resources: vec![String::from("spec_a.md")],
        save: vec![String::from("spec_a.md")],
        source: None,
        metadata: serde_json::Value::Null,
        message: None,
    }));
    poll_until(&setup.host, "old engine approval card shown", |host| host.pending_approvals().len() == 1);

    // Point both attached files at a protected credential file so permissions (`FileCheck::holds_back`) refuse them.
    let creds_dir = root.compose().layout.path(LayoutKey::Credentials).to_path_buf();
    std::fs::create_dir_all(&creds_dir).unwrap();
    let secret = creds_dir.join("kept.json");
    std::fs::write(&secret, "{}").unwrap();
    for (dir, name) in [(setup.dir_a.as_str(), "spec_a.md"), (setup.dir_b.as_str(), "notes_b.md")] {
        let link = Path::new(dir).join(name);
        std::fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink(&secret, &link).unwrap();
    }

    setup.outside.engine.prompts.probes.lock().unwrap().extend([ReconcileOutcome::Absent, ReconcileOutcome::Absent]);
    setup.outside.engine.take_folder_back();
    poll_until(&setup.host, "withdrawn and probed absent", |host| {
        setup.outside.engine.probed_by_generation.lock().unwrap().len() == 2
            && host.page(setup.w1).unwrap().find(HELD).is_some()
    });

    // Hold gen 2 start while gen 1 finishes its turns and retires: the card waiting for gen 1 must end WITH gen 1.
    let starts_gate = setup.outside.engine.hold_starts();
    let _open_starts = OpenOnDrop(Arc::clone(&starts_gate));
    setup.report_gen1(
        &setup.ses_a,
        &setup.dir_a,
        3,
        TimelineEvent::Inbox(InboxEvent::Cancelled { id: setup.item_a.clone() }),
    );
    setup.report_gen1(
        &setup.ses_b,
        &setup.dir_b,
        3,
        TimelineEvent::Inbox(InboxEvent::Cancelled { id: setup.item_b.clone() }),
    );
    setup.report_gen1(&setup.ses_a, &setup.dir_a, 4, TimelineEvent::ExecutionIdle);
    setup.report_gen1(&setup.ses_b, &setup.dir_b, 4, TimelineEvent::ExecutionIdle);
    poll_until(&setup.host, "gen 1 retired and old approval card ended before gen 2 starts", |host| {
        starts_gate.entered() >= 1 && host.pending_approvals().is_empty()
    });

    // Let gen 2 become ready: permissions refuse both credential-linked attachments and return both messages intact.
    starts_gate.open();
    poll_until(&setup.host, "permissions refused relocated sends and returned drafts", |host| {
        host.pending_background_jobs() == 0 && host.page(setup.w1).unwrap().find(HELD).is_none()
    });

    assert!(
        setup.outside.engine.submitted_by_generation.lock().unwrap().iter().all(|(g, _)| *g == setup.gen1),
        "permissions refusal must prevent any prompt submission on gen 2"
    );
    let tells_credentials = |host: &DesktopHost, window: WindowId, name: &str| {
        let shown = host.place(window, Place::Notices).map(|node| format!("{node:?}")).unwrap_or_default();
        let ok = [codepuppy_ui::Locale::ZhCn, codepuppy_ui::Locale::EnUs].into_iter().any(|locale| {
            let expected = codepuppy_ui::I18nCatalog::new(locale).filled(Message::ConversationFileCredentials, name);
            shown.contains(&expected)
        });
        assert!(ok, "expected credential refusal for {name}, got: {shown}");
    };
    assert!(setup.host.pending_approvals().is_empty(), "old engine approval card stays ended");
    assert_eq!(setup.host.draft(setup.w1), "queued for a");
    assert_eq!(draft_attachment_names(&setup.host, setup.w1), ["spec_a.md"]);
    tells_credentials(&setup.host, setup.w1, "spec_a.md");

    // Windowless chat B also got its message, attachment, tier and credential refusal back.
    let shell3 = setup.host.open_window_in(setup.dir_b.clone());
    let w3 = shell3.window();
    let mut rt3 = Box::new(shell3.headless(VIEWPORT, Env::new(false, 2.0)));
    rt3.frame(0.0);
    poll_until(&setup.host, "w3 ready", |host| host.chat(w3).is_some());
    setup.host.open_chat_session(w3, Some(setup.ses_b.clone())).unwrap();
    let key_w3 = setup.host.draft_key(w3).unwrap();
    assert_eq!(setup.host.draft(w3), "queued for b");
    assert_eq!(draft_attachment_names(&setup.host, w3), ["notes_b.md"]);
    assert_eq!(setup.host.session_snapshot().tier(&key_w3), Some(PermissionTier::ReadOnly));
    tells_credentials(&setup.host, w3, "notes_b.md");
    drop(rt3);
    setup.end();
}

/// The row of a message that is taken from one engine for the next one is still there, and can be deleted. Then no
/// engine gets it.
#[test]
fn a_message_that_is_deleted_as_it_moves_goes_to_no_engine() {
    let root = TempRoot::new("send-move-deleted", BuildChannel::Dev);
    let setup = RetiringSetup::start(&root, true, false);
    let prompts = &setup.outside.engine.prompts;
    let questions = prompts.hold_probes();
    let _open = OpenOnDrop(Arc::clone(&questions));
    prompts.probes.lock().unwrap().extend([ReconcileOutcome::Absent, ReconcileOutcome::Absent]);
    setup.outside.engine.take_folder_back();
    poll_until(&setup.host, "the first question", |_| questions.entered() == 1);

    setup.host.conversation_action(setup.w1, ConversationAction::CancelQueued(setup.item_a.clone())).unwrap();
    questions.open();
    setup.both_rest();
    let other = setup.item_b.to_string();
    poll_until(&setup.host, "the other message", |_| setup.on_the_next().contains(&other));
    setup.host.flush_background();
    assert_eq!(setup.on_the_next(), [other], "only what was not deleted");
    assert_eq!(setup.host.draft(setup.w1), "");
    setup.end();
}

/// Two windows show one chat. What the one shows as waiting a stop there takes back, though it was sent in the other.
#[test]
fn a_stop_takes_back_what_waits_in_its_chat_whichever_window_sent_it() {
    use codepuppy_session::timeline::ExecutionStatus;
    use codepuppy_ui::host::Env;

    let root = TempRoot::new("send-stop-elsewhere", BuildChannel::Dev);
    let setup = RetiringSetup::start(&root, true, false);
    let shell = setup.host.open_window_in(setup.dir_a.clone());
    let other = shell.window();
    let mut rt = Box::new(shell.headless(VIEWPORT, Env::new(false, 2.0)));
    rt.frame(0.0);
    poll_until(&setup.host, "the other window", |host| host.chat(other).is_some());
    setup.host.open_chat_session(other, Some(setup.ses_a.clone())).unwrap();

    setup.outside.engine.prompts.probes.lock().unwrap().extend([ReconcileOutcome::Absent, ReconcileOutcome::Absent]);
    setup.outside.engine.take_folder_back();
    setup.are_here();
    // The chat rests, and the other one still keeps the engine.
    setup.rests(&setup.ses_a, &setup.dir_a, &setup.item_a);
    poll_until(&setup.host, "the end of the turn", |host| {
        host.session_snapshot().timeline(&setup.ses_a).is_some_and(|chat| *chat.status() == ExecutionStatus::Idle)
    });
    let waits = |window| on_its_way(&setup.host, window).len();
    assert_eq!((waits(setup.w1), waits(other)), (1, 1));

    let stopped = setup.host.conversation_action(other, ConversationAction::Stop);
    assert_eq!((stopped, waits(setup.w1), waits(other)), (Ok(()), 0, 0));
    assert_eq!(setup.host.draft(setup.w1), "queued for a", "it is where it was typed");
    setup.rests(&setup.ses_b, &setup.dir_b, &setup.item_b);
    poll_until(&setup.host, "the other chat", |_| !setup.on_the_next().is_empty());
    setup.host.flush_background();
    assert_eq!(setup.on_the_next(), [setup.item_b.to_string()]);
    drop(rt);
    setup.end();
}

/// The engine a queued message is at still has a folder that was taken back. Sent now it does not begin there: what its
/// chat does there ends, and on the next engine it is the first, in the tier that showed at the press. So it is when the
/// folder is taken back only once the press is on its way to the engine.
#[test]
fn send_now_begins_on_the_next_engine_once_a_folder_was_taken_back() {
    use codepuppy_contracts::session::PromptDelivery;
    use codepuppy_session::EngineControl;

    for is_late in [false, true] {
        let root = TempRoot::new("send-now-moves", BuildChannel::Dev);
        let setup = RetiringSetup::start(&root, false, false);
        let (window, engine) = (setup.w2.as_ref().unwrap().0, &setup.outside.engine);
        poll_until(&setup.host, "the message in the queue", |host| {
            let snapshot = host.session_snapshot();
            snapshot.timeline(&setup.ses_b).is_some_and(|chat| !chat.dock().queue().is_empty())
        });
        engine.prompts.probes.lock().unwrap().extend([ReconcileOutcome::Absent; 3]);
        let before = is_late.then(|| engine.prompts.hold());
        let _open = before.clone().map(OpenOnDrop);
        if let Some(before) = &before {
            press_send(&setup.host, setup.w1, "goes before");
            poll_until(&setup.host, "the one before", |_| before.entered() == 1);
        } else {
            engine.take_folder_back();
        }
        setup.host.conversation_action(window, ConversationAction::SelectTier(PermissionTier::Ask)).unwrap();
        setup.host.conversation_action(window, ConversationAction::SteerQueued(setup.item_b.clone())).unwrap();
        if let Some(before) = &before {
            engine.take_folder_back();
            before.open();
        }
        let asked = || {
            let controls = engine.controls_by_generation.lock().unwrap();
            let of = |is_it: &dyn Fn(&EngineControl) -> bool| controls.iter().filter(|(_, asked)| is_it(asked)).count();
            let ends = |asked: &EngineControl| matches!(asked, EngineControl::Interrupt { session, .. } if *session == setup.ses_b);
            (of(&|asked| matches!(asked, EngineControl::SendNow(_))), of(&ends))
        };
        for _ in 0..500 {
            if asked() != (0, 0) {
                break;
            }
            setup.host.poll_background();
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(asked(), (0, 1), "late: {is_late}: sent now there, and what its chat did ended");
        assert_eq!(setup.host.job_error(window), None, "late: {is_late}");

        setup.both_rest();
        let all = if is_late { 3 } else { 2 };
        poll_until(&setup.host, "all on the next engine", |_| setup.on_the_next().len() == all);
        assert_eq!(setup.on_the_next()[0], setup.item_b.as_str(), "late: {is_late}: the one of the press first");
        let sent = engine.prompts.submitted();
        let sent = sent.iter().rfind(|sent| sent.message_id.as_str() == setup.item_b.as_str()).unwrap();
        assert_eq!((sent.delivery, sent.tier), (PromptDelivery::Steer, Some(PermissionTier::Ask)), "late: {is_late}");
        setup.end();
    }
}

/// A message is on its way to an engine and waits for the one before it as a folder is taken back. That engine does not
/// get it any more, and the next one does, once.
#[test]
fn a_folder_taken_back_as_a_message_leaves_keeps_it_from_that_engine() {
    use codepuppy_session::outgoing::OutgoingPlace;

    let root = TempRoot::new("send-fence-at-the-door", BuildChannel::Dev);
    let setup = RetiringSetup::start(&root, false, false);
    let window = setup.w2.as_ref().unwrap().0;
    let answers = setup.outside.engine.prompts.hold();
    let _open = OpenOnDrop(Arc::clone(&answers));
    press_send(&setup.host, setup.w1, "goes before");
    poll_until(&setup.host, "the one before", |_| answers.entered() == 1);
    press_send(&setup.host, window, "is late");
    let place = |host: &DesktopHost| {
        let snapshot = host.session_snapshot();
        let late = snapshot.outgoing.iter().find(|(_, sent)| sent.submission.text == "is late");
        late.map(|(id, sent)| (id.clone(), sent.place))
    };
    let goes = |host: &DesktopHost| matches!(place(host), Some((_, OutgoingPlace::Going { .. })));
    poll_until(&setup.host, "the message on its way", goes);
    let late = place(&setup.host).unwrap().0;

    setup.outside.engine.prompts.probes.lock().unwrap().extend([ReconcileOutcome::Absent; 3]);
    setup.outside.engine.take_folder_back();
    answers.open();
    poll_until(&setup.host, "what became of it", |host| !goes(host));
    let sent = || {
        let sent = setup.outside.engine.submitted_by_generation.lock().unwrap();
        let of_it = |is_first: bool| {
            let to = sent.iter().filter(|(engine, _)| (*engine == setup.gen1) == is_first);
            to.filter(|(_, sent)| sent.message_id == late).count()
        };
        (of_it(true), of_it(false))
    };
    assert_eq!(sent(), (0, 0), "the engine that still has the folder, and the next one");
    setup.both_rest();
    poll_until(&setup.host, "all on the next engine", |_| setup.on_the_next().len() == 4);
    setup.host.flush_background();
    assert_eq!(sent(), (0, 1));
    setup.end();
}

/// The window of a chat is closed, and what became of its message is not known. Nobody can look for it, so the engine
/// is not kept for it.
#[test]
fn a_message_without_a_window_whose_answer_is_lost_keeps_no_engine() {
    use codepuppy_contracts::primitives::AmbiguousCause;
    use codepuppy_contracts::session::PromptAdmission;
    use codepuppy_engine::EngineLiveNotification;
    use codepuppy_session::timeline::{LiveEvent, TimelineEvent};

    let root = TempRoot::new("send-lost-windowless", BuildChannel::Dev);
    let setup = RetiringSetup::start(&root, true, false);
    let engine = &setup.outside.engine;
    engine.prompts.probes.lock().unwrap().extend([ReconcileOutcome::Absent, ReconcileOutcome::Absent]);
    engine.prompts.admissions.lock().unwrap().extend([PromptAdmission::Admitted, ambiguous(AmbiguousCause::Timeout)]);
    let next = codepuppy_contracts::entities::EngineGeneration::new(setup.gen1.get() + 1);
    let said = HistorySnapshot {
        generation: next,
        seq: EventSeq::new(5),
        messages: Vec::new(),
        execution: HistoryExecution::Idle,
        inbox: Vec::new(),
        checkpoint: None,
        last_agent: None,
        last_model: None,
    };
    engine.live.histories.lock().unwrap().insert(setup.ses_a.clone(), said);
    engine.take_folder_back();
    setup.are_here();
    setup.both_rest();
    poll_until(&setup.host, "both on the next engine", |_| setup.on_the_next().len() == 2);
    setup.host.flush_background();
    assert_eq!(setup.on_the_next()[1], setup.item_b.to_string(), "the one whose answer is lost");
    let stops = engine.stop_count();

    // The other chat is done.
    assert_eq!(engine.submitted_by_generation.lock().unwrap().last().unwrap().0, next);
    engine.live.report(EngineLiveNotification::SessionEvent {
        session: setup.ses_a.clone(),
        directory: Ok(setup.dir_a.clone()),
        event: LiveEvent { generation: next, seq: EventSeq::new(9), event: TimelineEvent::ExecutionIdle },
    });
    for _ in 0..500 {
        setup.outside.idle();
        if engine.stop_count() > stops {
            break;
        }
        setup.host.poll_background();
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(engine.stop_count(), stops + 1, "the engine nobody needs");
    setup.end();
}
