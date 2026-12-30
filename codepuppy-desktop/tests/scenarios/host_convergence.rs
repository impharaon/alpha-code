//! Scenario (C1, HC-01/HC-04, RT-08..11): the converged host keeps every window-local choice in
//! its window and every business fact in its domain. Two windows of one host navigate, type,
//! open the picker, theme and pick settings sections independently while both draw the one
//! committed settings document; a cold start without a chosen workspace opens no chat (the data
//! root is never a workspace) until a link names one; and a closed window gives back only the
//! leases it held. Work that leaves the frame (decisions, ledger changes, prompts) ends by name under
//! the identity that asked for it, and each window sends on the model it picked.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/wave1.rs"]
mod fixtures;
#[path = "../support/desktop.rs"]
mod support;
#[path = "../support/wave2.rs"]
mod wave2;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use codepuppy_account::Edition;
use codepuppy_automation::{AutomationTask, CatchUpPolicy, CloudJobState, LinkedCloudJob, ScheduleSpec};
use codepuppy_contracts::entities::{
    ApprovalRequestId, AutomationId, CanonicalDirectory, CanonicalToolId, CloudJobId, EngineGeneration, InboxItemId,
    SessionId, ToolOrigin,
};
use codepuppy_contracts::layout::BuildChannel;
use codepuppy_contracts::models::ModelSource;
use codepuppy_contracts::ports::ClockPort;
use codepuppy_contracts::session::PromptAdmission;
use codepuppy_contracts::telemetry::StartupMilestone;
use codepuppy_desktop::application::extensions_host::{CatalogSource, CustomizationServices};
use codepuppy_desktop::runtime::{LaneLoad, TaskSubmitError};
use codepuppy_desktop::{DesktopHost, HostConfig, HostError, LinkOutcome, Surface};
use codepuppy_permissions::fingerprint::{ApprovalAction, ApprovalFacts};
use codepuppy_platform::Ed25519Verifier;
use codepuppy_platform::network::http::{HttpExchangePort, HttpRequest, HttpResponse, TransportFailure};
use codepuppy_platform::signature::CatalogSignatureVerifier;
use codepuppy_preview::{PreviewBody, PreviewReadError, PreviewReadPort, PreviewStatus, ReadGrant};
use codepuppy_session::SubmissionState;
use codepuppy_storage::PolicyDocument;
use codepuppy_ui::{Command, Locale, ThemeChoice, approval_part_key};
use feature_account::FeatureAction as AccountAction;
use feature_automation::FeatureAction as AutomationAction;
use feature_conversation::{ApprovalAnswer, FeatureAction as ConversationAction};
use feature_customization::FeatureAction as CustomizationAction;
use feature_models::PickerAction;
use feature_settings::{FeatureAction as SettingsAction, SettingsSectionTab};
use feature_workspace::FeatureAction as WorkspaceAction;
use fixtures::{browser_sign_in, grant, sealed_composition, signed_out_config};
use support::*;
use wave2::{ModelInbox, RecordingReplies, TablePreviews, World, start_host};

/// Waits until `done`; what ends a wait has to happen by itself.
fn wait_until(what: &str, done: impl Fn() -> bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
    while !done() {
        assert!(std::time::Instant::now() < deadline, "{what} did not happen");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

/// Waits for `count` calls at `gate` while `host` goes on, as the application has it do whenever a lane is done with
/// something and twice a second: a message leaves once it is written down.
fn wait_for_calls(host: &DesktopHost, gate: &StepGate, count: usize) {
    wait_until("the call", || {
        host.poll_background();
        gate.entered() >= count
    });
}

/// A shell call of the workspace at `directory`, as the engine asks about it.
fn shell_facts(directory: &CanonicalDirectory, command: &str) -> ApprovalFacts {
    ApprovalFacts {
        canonical_tool_id: CanonicalToolId::new("builtin:shell").unwrap(),
        origin: ToolOrigin::Builtin,
        namespace: None,
        action: ApprovalAction::Shell { program: String::from("cargo") },
        normalized_resources: vec![format!("cargo {command}")],
        binding_evidence_digest: None,
        workspace_directory: Some(directory.clone()),
        target_identity: None,
    }
}

fn request(name: &str) -> ApprovalRequestId {
    ApprovalRequestId::new(name).unwrap()
}

fn ask(host: &DesktopHost, name: &str, session: &SessionId, directory: &CanonicalDirectory) {
    host.approval_asked(request(name), session.clone(), shell_facts(directory, name), name).unwrap();
}

fn pending(host: &DesktopHost) -> Vec<ApprovalRequestId> {
    host.pending_approvals().into_iter().map(|pending| pending.request).collect()
}

fn hourly(name: &str) -> AutomationTask {
    AutomationTask {
        id: AutomationId::new(name).unwrap(),
        name: name.to_owned(),
        prompt: String::from("brief"),
        enabled: true,
        schedule: ScheduleSpec::Interval { every_minutes: 60 },
        catch_up: CatchUpPolicy::SkipMissed,
        anchor: clock().now_utc(),
        next_due: None,
    }
}

#[test]
fn two_windows_keep_their_own_page_draft_picker_theme_and_section_but_share_committed_settings() {
    let root = TempRoot::new("c1-windows", BuildChannel::Dev);
    let composition = root.compose();
    write_engine_models(&composition, &[(PLATFORM, "fable"), (BYOK, "deepseek-chat")]);
    let transport = ScriptedTransport::new(vec![PromptAdmission::Admitted], Vec::new());
    let prompts: Arc<dyn codepuppy_session::Ports> = transport;
    let host = file_host(&composition, Some(prompts), config(Locale::ZhCn));

    let w1 = host.open_window_with(Surface::Models, Locale::ZhCn, Some(ThemeChoice::Dark));
    let w2 = host.open_window_with(Surface::Settings, Locale::EnUs, Some(ThemeChoice::Light));
    let (id1, id2) = (w1.window(), w2.window());
    let mut rt1 = runtime(w1, false);
    let mut rt2 = runtime(w2, false);

    // Pages, locales and themes are each window's own.
    let (s1, s2) = (host.window(id1).unwrap(), host.window(id2).unwrap());
    assert_eq!((s1.surface, s1.locale, s1.theme), (Surface::Models, Locale::ZhCn, Some(ThemeChoice::Dark)));
    assert_eq!((s2.surface, s2.locale, s2.theme), (Surface::Settings, Locale::EnUs, Some(ThemeChoice::Light)));
    assert_ne!(host.presented(id1).unwrap().theme, host.presented(id2).unwrap().theme);

    // Both compose in the same workspace, under their own draft.
    assert_eq!(host.chat(id1).unwrap().workspace, host.chat(id2).unwrap().workspace);
    assert_ne!(host.draft_key(id1), host.draft_key(id2));
    host.conversation_action(id1, ConversationAction::EditDraft(String::from("window one"))).unwrap();
    assert_eq!(host.draft(id1), "window one");
    assert_eq!(host.draft(id2), "", "a draft typed in one window never reaches another");

    // The picker and its search are window 1's.
    press(&mut rt1, "models/picker");
    host.picker_action(id1, PickerAction::SetSearchQuery(String::from("fab"))).unwrap();
    assert!(host.window(id1).unwrap().picker_open);
    assert!(!host.window(id2).unwrap().picker_open);

    // A settings section is window 2's; window 1 opening settings starts on its own section.
    host.settings_action(id2, SettingsAction::SelectSection(SettingsSectionTab::Appearance)).unwrap();
    host.set_surface(id1, Surface::Settings);
    refresh(&mut rt1);
    assert_eq!(host.settings_section(id2), Some(SettingsSectionTab::Appearance));
    assert_ne!(host.settings_section(id1), Some(SettingsSectionTab::Appearance));

    // Switching the theme of one window writes nothing and changes no other window.
    let written = host.settings_snapshot();
    host.run_command(id1, Command::ThemeToggle).unwrap();
    host.flush_background();
    assert_eq!(host.settings_snapshot(), written);
    assert_eq!(host.window(id1).unwrap().theme, Some(ThemeChoice::Light));
    host.run_command(id1, Command::ThemeToggle).unwrap();
    assert_eq!(host.window(id1).unwrap().theme, Some(ThemeChoice::Dark));
    assert_eq!(host.window(id2).unwrap().theme, Some(ThemeChoice::Light));

    // A committed preference is the one document: both windows draw the same revision of it.
    let before = host.settings_snapshot().ui.map(|authority| authority.revision);
    host.settings_action(id2, SettingsAction::SetFontSize(17)).unwrap();
    refresh(&mut rt2);
    refresh(&mut rt1);
    let (p1, p2) = (host.presented(id1).unwrap(), host.presented(id2).unwrap());
    let (a1, a2) = (p1.settings.unwrap(), p2.settings.unwrap());
    assert_ne!(Some(a2.revision.clone()), before, "the font size was committed");
    assert_eq!(a1.revision, a2.revision);
    assert_eq!((p1.font_size, p2.font_size), (17, 17));
    // ...and neither window's own choices moved with it.
    assert_eq!(host.draft(id1), "window one");
    assert_eq!(host.settings_section(id2), Some(SettingsSectionTab::Appearance));
}

#[test]
fn a_cold_start_without_a_chosen_workspace_opens_no_chat_until_a_link_names_one() {
    let root = TempRoot::new("c1-cold", BuildChannel::Dev);
    let composition = root.compose();
    let data_root = root.path.to_str().unwrap().to_owned();
    let host = file_host(&composition, None, HostConfig { workspace: None, ..config(Locale::ZhCn) });

    let shell = host.open_window(Surface::Conversation);
    let id = shell.window();
    let mut rt = runtime(shell, false);

    // No workspace was chosen: the window has no chat and nothing was opened, least of all the
    // data root.
    assert_eq!(host.chat(id), None);
    assert_eq!(host.draft_key(id), None);
    assert!(host.workspaces_snapshot().open.is_empty());
    assert!(
        host.workspaces_snapshot().open.iter().all(|open| open.directory.as_str() != data_root),
        "the data root is never a workspace"
    );
    assert_eq!(
        host.conversation_action(id, ConversationAction::EditDraft(String::from("x"))),
        Err(HostError::NoWorkspace)
    );
    assert_eq!(host.workspace_action(id, WorkspaceAction::NewTerminal), Err(HostError::NoWorkspace));

    // Pages that need no workspace still work.
    host.set_surface(id, Surface::Settings);
    host.settings_action(id, SettingsAction::SelectSection(SettingsSectionTab::Appearance)).unwrap();
    refresh(&mut rt);
    assert_eq!(host.settings_section(id), Some(SettingsSectionTab::Appearance));
    assert_eq!(host.presented(id).unwrap().surface, Surface::Settings);

    // A chat link that names a directory opens it in the window it lands in.
    let folders = [TempRoot::new("c1-linked", BuildChannel::Dev), TempRoot::new("c1-other", BuildChannel::Dev)];
    let [linked, other] = folders.each_ref().map(|folder| {
        std::fs::create_dir_all(&folder.path).unwrap();
        CanonicalDirectory::new(std::fs::canonicalize(&folder.path).unwrap().to_str().unwrap()).unwrap()
    });
    std::fs::write(folders[0].path.join("notes.md"), "read from the linked folder").unwrap();
    let link = |directory: &CanonicalDirectory| {
        host.ingest_deep_link(&format!("codepuppy://chat?directory={}", directory.as_str().replace('/', "%2F")))
    };
    assert_eq!(link(&linked), Ok(LinkOutcome::Delivered(id)));
    assert_eq!(host.chat(id).map(|chat| chat.directory), Some(linked));
    host.conversation_action(id, ConversationAction::EditDraft(String::from("linked"))).unwrap();
    assert_eq!(host.draft(id), "linked");

    // The preview pane is in the linked workspace too: a file of it opens and is read.
    let open = WorkspaceAction::OpenFile { path: String::from("notes.md") };
    host.workspace_action(id, open).unwrap();
    host.flush_background();
    let shown = |status: &PreviewStatus| match status {
        PreviewStatus::Ready(ready) => match &ready.body {
            PreviewBody::Text { text, .. } => Some(text.to_string()),
            _ => None,
        },
        _ => None,
    };
    let pane = host.preview_pane(id).unwrap();
    assert_eq!(shown(&pane.status).as_deref(), Some("read from the linked folder"), "{:?}", pane.status);

    // Leaving that workspace takes its file off the pane, and its tab with it.
    assert_eq!(link(&other), Ok(LinkOutcome::Delivered(id)));
    host.flush_background();
    assert_eq!(host.preview_pane(id).unwrap().status, PreviewStatus::Empty);
}

#[test]
fn closing_a_window_gives_back_only_the_leases_it_held() {
    let root = TempRoot::new("c1-leases", BuildChannel::Dev);
    let composition = root.compose();
    let host = file_host(&composition, None, config(Locale::ZhCn));
    let (id1, id2) = (host.open_window(Surface::Workspace).window(), host.open_window(Surface::Workspace).window());
    let workspace = host.chat(id1).unwrap().workspace;
    assert_eq!(host.chat(id2).unwrap().workspace, workspace);

    host.workspace_action(id1, WorkspaceAction::NewTerminal).unwrap();
    host.workspace_action(id2, WorkspaceAction::NewTerminal).unwrap();
    let (held1, held2) = (host.window_leases(id1), host.window_leases(id2));
    assert_eq!((held1.len(), held2.len()), (1, 1));
    assert_ne!(held1, held2);
    let terminals = |host: &codepuppy_desktop::DesktopHost| {
        host.workspaces_snapshot()
            .open
            .iter()
            .find(|open| open.id == workspace)
            .map(|open| open.terminals.clone())
            .unwrap_or_default()
    };
    assert_eq!(terminals(&host).len(), 2);

    // Window 1 closes: its terminal lease goes back, window 2's stays with window 2.
    host.close_window(id1);
    assert_eq!(terminals(&host), held2);
    assert_eq!(host.window_leases(id2), held2);
    assert!(host.window_leases(id1).is_empty());

    // The last window closes the workspace with it.
    host.close_window(id2);
    assert!(host.workspaces_snapshot().open.iter().all(|open| open.id != workspace));
}

/// Two decisions are on their way when their account goes: the engine gets the one it is asked for by then and never the
/// one that waits. Nothing they carry is shown under the account that replaced it, between them or after them.
#[test]
fn decisions_landing_after_an_account_switch_never_bring_the_earlier_accounts_cards_back() {
    let root = TempRoot::new("c1-stale", BuildChannel::Dev);
    let composition = sealed_composition(&root);
    write_engine_models(&composition, &[(PLATFORM, "fable")]);
    let mut world = World::new(clock());
    let replies = RecordingReplies::new(&composition);
    world.replies = Some(Arc::clone(&replies));
    world.inbox = Some(Arc::new(ModelInbox::default()));
    let host = start_host(&composition, signed_out_config(), &world);
    host.upsert_automation(hourly("auto-stale")).unwrap();
    let mut rt = runtime(host.open_window(Surface::Account), false);
    world.gateway.will_grant(grant("a", Edition::Cn, None));
    browser_sign_in(&mut rt, &world.gateway, "account/sign-in", "code-a");
    let epoch = host.account_snapshot().unwrap().epoch;

    let window = host.open_window(Surface::Conversation).window();
    let session = SessionId::new("ses_stale").unwrap();
    host.open_chat_session(window, Some(session.clone())).unwrap();
    let directory = host.chat(window).unwrap().directory;
    for name in ["apr_a", "apr_b", "apr_c"] {
        ask(&host, name, &session, &directory);
    }

    // The reply to A is on its way, B waits behind it and C is unanswered when the account goes.
    let gate = replies.hold();
    let allow = || host.conversation_action(window, ConversationAction::AnswerApproval(ApprovalAnswer::AllowOnce));
    allow().unwrap();
    allow().unwrap();
    let off = AutomationAction::SetEnabled { id: AutomationId::new("auto-stale").unwrap(), enabled: false };
    host.automation_action(window, off).unwrap();
    let enabled = |host: &DesktopHost| host.automation_snapshot().unwrap().tasks.iter().all(|task| task.enabled);
    gate.wait_entered(1);
    assert_eq!(pending(&host), [request("apr_c")]);
    host.account_action(window, AccountAction::SignOut { epoch }).unwrap();
    assert!(pending(&host).is_empty(), "nothing of the earlier account can be answered");

    // A lands: its view of the desk is the earlier account's. B is not begun any more.
    gate.open();
    wait_until("the end of both", || {
        host.poll_background();
        assert!(pending(&host).is_empty(), "a decision of the earlier account brought its cards back");
        host.pending_background_jobs() == 0
    });
    assert_eq!(gate.entered(), 1, "an answer was given for an account that had gone");
    assert_eq!(host.job_error(window), None, "and reports nothing to the account that replaced it");
    assert!(!enabled(&host), "a change of the data root's own ledger is shown once the switch settled");

    // The desk decides under the new account: a new request is shown and answered.
    ask(&host, "apr_d", &session, &directory);
    assert_eq!(pending(&host), [request("apr_d")]);
    allow().unwrap();
    host.flush_background();
    assert!(pending(&host).is_empty());
    assert_eq!(replies.sent().last().unwrap().request, request("apr_d"));
}

/// The places of one lane.
const PLACES: usize = codepuppy_desktop::runtime::DEFAULT_CAPACITY;

/// A press its lane cannot take changes nothing and says so in its own window. A lane that is full says
/// nothing about another one.
#[test]
fn a_press_the_full_background_queue_refuses_is_named_in_its_window_and_keeps_what_the_user_had() {
    let root = TempRoot::new("c1-full", BuildChannel::Dev);
    let composition = sealed_composition(&root);
    write_engine_models(&composition, &[(PLATFORM, "fable")]);
    let mut world = World::new(clock());
    let replies = RecordingReplies::new(&composition);
    world.replies = Some(Arc::clone(&replies));
    let inbox = Arc::new(ModelInbox::default());
    world.inbox = Some(Arc::clone(&inbox));
    let host = start_host(&composition, config(Locale::ZhCn), &world);
    host.upsert_automation(hourly("auto-full")).unwrap();

    let chat = host.open_window(Surface::Conversation);
    let page = host.open_window(Surface::Automations);
    let (w1, w2) = (chat.window(), page.window());
    let session = SessionId::new("ses_full").unwrap();
    host.open_chat_session(w1, Some(session.clone())).unwrap();
    let directory = host.chat(w1).unwrap().directory;
    let asked: Vec<String> = (0..=PLACES).map(|n| format!("apr_{n:02}")).collect();
    asked.iter().for_each(|name| ask(&host, name, &session, &directory));
    host.conversation_action(w1, ConversationAction::EditDraft(String::from("typed meanwhile"))).unwrap();
    let mut rt1 = runtime(chat, false);
    let mut rt2 = runtime(page, false);
    let alert = |window| host.presented(window).unwrap().find("app/window-error").is_some();
    assert!(!alert(w1) && !alert(w2));

    // The first answer is on its way to the engine and every place behind it is taken.
    let gate = replies.hold();
    let allow = approval_part_key("conversation/approval", "allow-once");
    press_only(&mut rt1, &allow);
    gate.wait_entered(1);
    for _ in 1..PLACES {
        press_only(&mut rt1, &allow);
        assert_eq!(host.job_error(w1), None);
    }
    let load = |lane| host.runtime_diagnostics().lane_loads()[lane];
    let full = LaneLoad { waiting: PLACES - 1, running: 1, unread: 0, capacity: PLACES, is_held: false };
    assert_eq!(load("decision"), full, "the diagnostics say which lane is full");
    // The automations have a lane of their own: a run is started while the decisions still wait.
    let staging = inbox.hold();
    let id = AutomationId::new("auto-full").unwrap();
    host.automation_action(w2, AutomationAction::RunNow(id)).unwrap();
    staging.wait_entered(1);
    assert_eq!((load("automation").running, load("decision")), (1, full));
    let elsewhere = SessionId::new("ses_elsewhere").unwrap();
    (1..PLACES).for_each(|_| host.automation_cloud_job(&elsewhere, elsewhere_report()).unwrap());

    // The next answer is refused at once: the card and the draft stay and the window says why.
    let refused = Some(HostError::Busy(TaskSubmitError::QueueFull));
    press_only(&mut rt1, &allow);
    assert_eq!(host.job_error(w1), refused);
    assert!(alert(w1), "the refusal is drawn");
    assert_eq!(pending(&host), [request(&asked[PLACES])], "the unanswered card stays");
    assert_eq!(host.draft(w1), "typed meanwhile");
    // So is a press on the automations page, in the window that made it.
    press_only(&mut rt2, "automation/enabled");
    assert_eq!(host.job_error(w2), refused);
    assert!(alert(w2));
    assert!(host.automation_snapshot().unwrap().tasks.iter().all(|task| task.enabled), "nothing changed");

    // With room again the same press is taken and the refusal goes.
    gate.open();
    staging.open();
    host.flush_background();
    press(&mut rt1, &allow);
    assert_eq!(host.job_error(w1), None);
    assert!(!alert(w1));
    assert!(alert(w2), "another window's refusal is its own");
    assert!(pending(&host).is_empty());
    let answered: Vec<ApprovalRequestId> = replies.sent().into_iter().map(|sent| sent.request).collect();
    assert_eq!(answered, asked.iter().map(|name| request(name)).collect::<Vec<_>>());
}

/// What the cloud says of a job that no automation here has: work for the lane of the automations that changes
/// nothing.
fn elsewhere_report() -> LinkedCloudJob {
    let job = CloudJobId::new("job_elsewhere").unwrap();
    LinkedCloudJob { job, state: CloudJobState::Running, steps: None }
}

/// Files that are read when the gate lets them.
struct GatedFiles {
    gate: StepGate,
    chunks: Vec<Vec<u8>>,
}

impl PreviewReadPort for GatedFiles {
    fn read_chunks(&self, _: &ReadGrant) -> Result<Vec<Vec<u8>>, PreviewReadError> {
        self.gate.pass();
        Ok(self.chunks.clone())
    }
}

/// A network whose answers come when the gate lets them.
#[derive(Default)]
struct GatedNetwork(StepGate);

impl HttpExchangePort for GatedNetwork {
    fn exchange(&self, _: &HttpRequest) -> Result<HttpResponse, TransportFailure> {
        self.0.pass();
        Err(TransportFailure::Unreachable)
    }
}

/// ④: a file that is read slowly for the preview and a download of the Customization Center hold up only
/// themselves. A decision, a plan and the end of the account beside them are done before either is let go,
/// each in its own order, and what was asked under the earlier account changes nothing afterwards.
#[test]
fn a_slow_file_and_a_slow_download_hold_up_no_decision_no_plan_and_no_change_of_the_account() {
    let root = TempRoot::new("c1-lanes", BuildChannel::Dev);
    let composition = sealed_composition(&root);
    write_engine_models(&composition, &[(PLATFORM, "fable")]);
    let mut world = World::new(clock());
    let replies = RecordingReplies::new(&composition);
    let (previews, network) = (Arc::new(TablePreviews::default()), Arc::new(GatedNetwork::default()));
    let files = Arc::new(GatedFiles { gate: StepGate::default(), chunks: vec![b"the note".to_vec()] });
    world.replies = Some(Arc::clone(&replies));
    world.inbox = Some(Arc::new(ModelInbox::default()));
    world.previews = Some(Arc::clone(&previews));
    world.reader = Some(files.clone());
    let verifier = CatalogSignatureVerifier::new(Arc::new(Ed25519Verifier));
    world.customization = Some(CustomizationServices {
        http: network.clone(),
        catalog: CatalogSource::new("https://plugins.example.test", Vec::new(), Arc::new(verifier)),
        ..CustomizationServices::default()
    });
    let host = start_host(&composition, signed_out_config(), &world);
    let until = |what: &str, done: &dyn Fn() -> bool| {
        wait_until(what, || {
            host.poll_background();
            done()
        });
    };
    host.upsert_automation(hourly("auto-beside")).unwrap();
    let mut rt = runtime(host.open_window(Surface::Account), false);
    world.gateway.will_grant(grant("a", Edition::Cn, None));
    // Every start looks into the catalog once by itself. This one finds no network, before the case begins.
    network.0.release(1);
    browser_sign_in(&mut rt, &world.gateway, "account/sign-in", "code-a");
    until("the look of the start", &|| network.0.entered() == 1);
    let epoch = host.account_snapshot().unwrap().epoch;
    let window = host.open_window(Surface::Conversation).window();
    let session = SessionId::new("ses_beside").unwrap();
    host.open_chat_session(window, Some(session.clone())).unwrap();
    let chat = host.chat(window).unwrap();
    previews.serve_file(&chat.workspace, &chat.directory, "note.md", b"the note");
    ["apr_a", "apr_b", "apr_c"].iter().for_each(|name| ask(&host, name, &session, &chat.directory));

    host.workspace_action(window, WorkspaceAction::OpenFile { path: String::from("note.md") }).unwrap();
    host.customization_action(window, CustomizationAction::RefreshCatalog).unwrap();
    files.gate.wait_entered(1);
    until("the download", &|| network.0.entered() == 2);

    // Both are under way for as long as this takes.
    let allow = || host.conversation_action(window, ConversationAction::AnswerApproval(ApprovalAnswer::AllowOnce));
    allow().unwrap();
    allow().unwrap();
    until("the decisions", &|| replies.sent().len() == 2 && pending(&host) == [request("apr_c")]);
    let set = |enabled| AutomationAction::SetEnabled { id: AutomationId::new("auto-beside").unwrap(), enabled };
    let enabled = || host.automation_snapshot().unwrap().tasks.iter().all(|task| task.enabled);
    host.automation_action(window, set(false)).unwrap();
    until("the plan", &|| !enabled());
    host.account_action(window, AccountAction::SignOut { epoch }).unwrap();
    until("the end of the account", &|| host.account_snapshot().unwrap().epoch != epoch);
    assert!(pending(&host).is_empty(), "nothing of the earlier account can be answered");
    until("the desk of the next one", &|| host.runtime_diagnostics().lane_loads()["decision"].held() == 0);
    ask(&host, "apr_d", &session, &chat.directory);
    allow().unwrap();
    host.automation_action(window, set(true)).unwrap();
    until("a decision and a plan of the next one", &|| replies.sent().len() == 3 && enabled());
    let answered: Vec<ApprovalRequestId> = replies.sent().into_iter().map(|sent| sent.request).collect();
    assert_eq!(answered, ["apr_a", "apr_b", "apr_d"].map(request), "in the order they were given");
    let loads = host.runtime_diagnostics().lane_loads();
    assert_eq!((loads["files"].running, loads["extension-call"].running), (1, 1), "neither was let go meanwhile");
    assert_eq!(files.gate.entered(), 1, "the read of the earlier account is still the only one: {loads:?}");

    // The first read was for the earlier account; the pane shows what the one asked since brings.
    files.gate.release(1);
    files.gate.wait_entered(2);
    host.poll_background();
    assert!(!matches!(host.preview_pane(window).unwrap().status, PreviewStatus::Ready(_)));
    files.gate.open();
    network.0.open();
    host.flush_background();
    assert!(matches!(host.preview_pane(window).unwrap().status, PreviewStatus::Ready(_)));
    assert_eq!(host.job_error(window), None, "the download of the earlier account reports nothing to this one");
    assert_eq!((files.gate.overstayed(), network.0.overstayed()), (0, 0));
}

/// ④: nobody looks at what the background did while presses go on. What is held stays within the places of
/// the lane, however it ends: every accepted answer reaches the engine once under its own id though its
/// window closed, and a host that ends while it is full returns by its deadline with an end for each of
/// them. The process ends then, as the application does: a reply that did not come back by its deadline is
/// in the journal of the next start, and what was not begun waits for the user again and never happens.
#[test]
fn a_full_host_ends_what_it_accepted_once_though_its_window_closes_and_it_quits() {
    const QUITS_ON: &str = "CODEPUPPY_CONVERGENCE_QUITS_ON";
    const SAYS: &str = "it ended ";
    if let Some(path) = std::env::var_os(QUITS_ON) {
        println!("{SAYS}{}", quit_with_a_full_host(&TempRoot::borrowed(path.into(), BuildChannel::Dev)));
        std::process::exit(0);
    }
    let root = TempRoot::new("c1-saturated", BuildChannel::Dev);
    let mut application = std::process::Command::new(std::env::current_exe().unwrap());
    let name = "a_full_host_ends_what_it_accepted_once_though_its_window_closes_and_it_quits";
    let ended = application.args([name, "--exact", "--nocapture"]).env(QUITS_ON, &root.path).output().unwrap();
    let said = String::from_utf8_lossy(&ended.stdout).into_owned();
    assert!(ended.status.success(), "{said}{}", String::from_utf8_lossy(&ended.stderr));
    let (_, ends) = said.split_once(SAYS).unwrap();
    let ends: serde_json::Value = serde_json::from_str(ends.trim()).unwrap();
    let named = |what: &str| -> Vec<String> { serde_json::from_value(ends[what].clone()).unwrap() };

    let asked: Vec<String> = (0..PLACES + 8).map(|n| format!("apr_{n:02}")).collect();
    assert_eq!(named("sent"), asked[..4], "in order, and none that was waiting for the fourth");
    let waiting: BTreeSet<String> = named("waiting").into_iter().collect();
    assert_eq!(waiting, asked[3..].iter().cloned().collect(), "each of the others is a card again");
    assert_eq!((ends["unconfirmed"].as_u64(), ends["notBegun"].as_u64()), (Some(2), Some(PLACES as u64 - 3)));
    assert_eq!(ends["prompts"], serde_json::json!({ "first": "unconfirmed" }), "the second one was not sent");
    assert_eq!(ends["drafts"], serde_json::json!(["first", "second"]), "and neither is gone");

    // The next start finds the one answer nobody heard of.
    let unresolved = root.compose().approval_journal.look().read;
    assert_eq!(unresolved.into_keys().collect::<Vec<_>>(), [request("apr_03")]);
}

/// Ends a host with more under way than its end has time for, and says what became of it.
fn quit_with_a_full_host(root: &TempRoot) -> serde_json::Value {
    let composition = sealed_composition(root);
    write_engine_models(&composition, &[(PLATFORM, "fable")]);
    let mut world = World::new(clock());
    let replies = RecordingReplies::new(&composition);
    let prompts = ScriptedTransport::new(Vec::new(), Vec::new());
    world.replies = Some(Arc::clone(&replies));
    world.prompts = Some(prompts.clone());
    world.inbox = Some(Arc::new(ModelInbox::default()));
    let host = start_host(&composition, config(Locale::ZhCn), &world);
    host.upsert_automation(hourly("auto-many")).unwrap();
    let window = host.open_window(Surface::Conversation).window();
    let session = SessionId::new("ses_many").unwrap();
    host.open_chat_session(window, Some(session.clone())).unwrap();
    let directory = host.chat(window).unwrap().directory;
    let asked: Vec<String> = (0..PLACES + 8).map(|n| format!("apr_{n:02}")).collect();
    asked.iter().for_each(|name| ask(&host, name, &session, &directory));

    let load = |lane| host.runtime_diagnostics().lane_loads()[lane];
    // Two prompts, the first of which gets no answer.
    let unanswered = prompts.hold();
    let writers = ["first", "second"].map(|text| {
        let window = host.open_window(Surface::Models).window();
        host.conversation_action(window, ConversationAction::EditDraft(text.to_owned())).unwrap();
        host.conversation_action(window, ConversationAction::Send).unwrap();
        window
    });
    // The first one is with the engine, the second behind it. From here on nobody looks any more.
    wait_until("the prompts on their way", || {
        host.poll_background();
        unanswered.entered() == 1 && host.session_snapshot().submissions.len() == 2
    });
    let elsewhere = SessionId::new("ses_elsewhere").unwrap();
    let mut taken = 0;
    for _ in 0..1_024 {
        taken += usize::from(host.automation_cloud_job(&elsewhere, elsewhere_report()).is_ok());
        assert!(load("automation").held() <= PLACES, "{:?}", load("automation"));
    }
    assert_eq!(taken, PLACES, "nobody took an end back, however fast the worker was");
    wait_until("the changes are made", || load("automation").unread == PLACES);

    let gate = replies.hold();
    let allow = || host.conversation_action(window, ConversationAction::AnswerApproval(ApprovalAnswer::AllowOnce));
    assert_eq!((0..asked.len()).filter(|_| allow().is_ok()).count(), PLACES);
    assert_eq!(pending(&host).len(), 8, "a refused answer keeps its card");
    gate.wait_entered(1);
    host.close_window(window);
    gate.release(3);
    gate.wait_entered(4);

    // The fourth answer never comes back while the host ends.
    let begun = std::time::Instant::now();
    let report = host.shutdown(std::time::Duration::from_millis(300));
    assert!(begun.elapsed() < StepGate::PATIENCE, "the end waited for {:?}", begun.elapsed());
    assert_eq!(load("automation").held(), 0, "the lane beside it ended what it had");
    assert_eq!((load("decision").held(), load("prompt").held()), (0, 0), "nothing is left without an end");
    let sent = replies.sent().into_iter().map(|sent| sent.request.as_str().to_owned());
    let prompts = host.session_snapshot().submissions.into_values().map(|record| {
        let state = match record.state {
            SubmissionState::Unconfirmed { .. } => "unconfirmed",
            SubmissionState::Sending => "sending",
            SubmissionState::Rejected { .. } => "refused",
        };
        (record.submission.text, state)
    });
    serde_json::json!({
        "sent": sent.collect::<Vec<_>>(),
        "waiting": pending(&host).iter().map(|request| request.as_str()).collect::<Vec<_>>(),
        "unconfirmed": report.unconfirmed_work,
        "notBegun": report.work_not_begun,
        "prompts": prompts.collect::<BTreeMap<_, _>>(),
        "drafts": writers.map(|window| host.draft(window)),
    })
}

/// The background worker ends inside a decision: the decision is reported as unknown, its card is
/// what the desk still holds, and nothing after it is taken as if it had worked.
#[test]
fn a_worker_that_dies_inside_a_decision_is_named_and_the_card_comes_back() {
    let root = TempRoot::new("c1-died", BuildChannel::Dev);
    let composition = sealed_composition(&root);
    write_engine_models(&composition, &[(PLATFORM, "fable")]);
    let mut world = World::new(clock());
    let replies = RecordingReplies::new(&composition);
    world.replies = Some(Arc::clone(&replies));
    let host = start_host(&composition, config(Locale::ZhCn), &world);
    let window = host.open_window(Surface::Conversation).window();
    let session = SessionId::new("ses_died").unwrap();
    host.open_chat_session(window, Some(session.clone())).unwrap();
    let directory = host.chat(window).unwrap().directory;
    ask(&host, "apr_died", &session, &directory);
    ask(&host, "apr_next", &session, &directory);
    host.flush_background();

    let gate = replies.hold();
    replies.die.store(true, std::sync::atomic::Ordering::SeqCst);
    let allow = || host.conversation_action(window, ConversationAction::AnswerApproval(ApprovalAnswer::AllowOnce));
    allow().unwrap();
    gate.wait_entered(1);
    allow().unwrap();
    assert!(pending(&host).is_empty() && host.pending_background_jobs() == 2);
    gate.open();
    host.flush_background();
    assert_eq!(host.pending_background_jobs(), 0, "neither decision is left without an end");
    assert_eq!(host.job_error(window), Some(HostError::Interrupted));
    assert_eq!(pending(&host), [request("apr_died"), request("apr_next")], "the desk decided neither");
    assert_eq!(replies.sent().len(), 1, "nothing is sent again on its own");
    // Another worker decides what is pressed next.
    allow().unwrap();
    host.flush_background();
    assert_eq!(pending(&host), [request("apr_next")]);
    let answered: Vec<ApprovalRequestId> = replies.sent().into_iter().map(|sent| sent.request).collect();
    assert_eq!(answered, ["apr_died", "apr_died"].map(request), "by the user, not by itself");
}

/// Two windows show one session, each in its own project. "Always" is remembered for the project
/// the call came from, whichever window answers its card.
#[test]
fn always_is_remembered_for_the_project_that_asked_whichever_window_answers() {
    let root = TempRoot::new("c1-origin", BuildChannel::Dev);
    let composition = sealed_composition(&root);
    write_engine_models(&composition, &[(PLATFORM, "fable")]);
    let mut world = World::new(clock());
    let replies = RecordingReplies::new(&composition);
    world.replies = Some(Arc::clone(&replies));
    let host = start_host(&composition, config(Locale::ZhCn), &world);
    let session = SessionId::new("ses_shared").unwrap();
    let first = host.open_window(Surface::Conversation);
    let w1 = first.window();
    host.open_chat_session(w1, Some(session.clone())).unwrap();
    let mut rt1 = runtime(first, false);
    let second = host.open_window(Surface::Conversation);
    let w2 = second.window();
    let mut rt2 = runtime(second, false);
    let link = "codepuppy://chat?directory=%2Ftmp%2Fcp-c1-project-b&session=ses_shared";
    assert_eq!(host.ingest_deep_link(link), Ok(LinkOutcome::Delivered(w2)));
    let (a, b) = (host.chat(w1).unwrap(), host.chat(w2).unwrap());
    assert_eq!((&a.session, &b.session), (&Some(session.clone()), &Some(session.clone())));
    let project = |directory: &CanonicalDirectory| {
        let open = host.workspaces_snapshot().open;
        open.into_iter().find(|open| &open.directory == directory).unwrap().project.as_str().to_owned()
    };
    let (project_a, project_b) = (project(&a.directory), project(&b.directory));
    assert_ne!(project_a, project_b);
    let rules = || std::fs::read_to_string(composition.policy.path(PolicyDocument::CapabilityRules)).unwrap();
    let always = approval_part_key("conversation/approval", "allow-always");

    // Project A's call, answered in the window whose chat is in project B.
    ask(&host, "apr_from_a", &session, &a.directory);
    refresh(&mut rt2);
    press(&mut rt2, &always);
    assert_eq!(host.job_error(w2), None);
    assert!(rules().contains(&project_a), "remembered for the project that asked: {}", rules());
    assert!(!rules().contains(&project_b), "project B asked for nothing: {}", rules());

    // And project B's, answered in project A's window.
    ask(&host, "apr_from_b", &session, &b.directory);
    refresh(&mut rt1);
    press(&mut rt1, &always);
    assert!(rules().contains(&project_b), "{}", rules());
    let answered: Vec<ApprovalRequestId> = replies.sent().into_iter().map(|sent| sent.request).collect();
    assert_eq!(answered, [request("apr_from_a"), request("apr_from_b")]);

    // A call that names no folder, of a session shown in two projects, belongs to the chat that
    // answers it: nothing else says whose it is.
    let unnamed = ApprovalFacts { workspace_directory: None, ..shell_facts(&a.directory, "apr_unnamed") };
    host.approval_asked(request("apr_unnamed"), session.clone(), unnamed, "apr_unnamed").unwrap();
    refresh(&mut rt1);
    press(&mut rt1, &always);
    let document: serde_json::Value = serde_json::from_str(&rules()).unwrap();
    let remembered = |project: &str| document["partitions"]["anonymous"][project].to_string();
    assert!(remembered(&project_a).contains("cargo apr_unnamed"), "{document}");
    assert!(!remembered(&project_b).contains("cargo apr_unnamed"), "{document}");

    // Project B's workspace closes with its last window: nothing can be remembered for it any more,
    // and it is not remembered for A instead. The call itself can still be answered.
    ask(&host, "apr_left", &session, &b.directory);
    refresh(&mut rt1);
    let before = rules();
    drop(rt2);
    host.close_window(w2);
    press(&mut rt1, &always);
    assert!(host.job_error(w1).is_some(), "the refusal is named");
    assert_eq!(rules(), before);
    assert_eq!(pending(&host), [request("apr_left")]);
    press(&mut rt1, &approval_part_key("conversation/approval", "allow-once"));
    assert!(pending(&host).is_empty());
    assert_eq!(rules(), before);
}

/// Each window sends on the model it shows: what another window picks never changes it.
#[test]
fn two_windows_pick_their_own_model_and_each_sends_on_the_one_it_shows() {
    let root = TempRoot::new("c1-models", BuildChannel::Dev);
    let composition = root.compose();
    write_engine_models(&composition, &[(PLATFORM, "fable"), (BYOK, "deepseek-chat")]);
    let transport = ScriptedTransport::new(Vec::new(), Vec::new());
    let host = file_host(&composition, Some(transport.clone()), config(Locale::ZhCn));
    let (first, second) = (host.open_window(Surface::Models), host.open_window(Surface::Models));
    let (w1, w2) = (first.window(), second.window());
    let mut rt1 = runtime(first, false);
    let mut rt2 = runtime(second, false);
    let fable = model_key(ModelSource::Platform, PLATFORM, "fable");
    let deepseek = model_key(ModelSource::Byok, BYOK, "deepseek-chat");

    host.picker_action(w1, PickerAction::Select(fable.clone())).unwrap();
    host.picker_action(w2, PickerAction::Select(deepseek.clone())).unwrap();
    for (window, text) in [(w1, "from window one"), (w2, "from window two")] {
        host.conversation_action(window, ConversationAction::EditDraft(text.to_owned())).unwrap();
    }
    refresh(&mut rt1);
    refresh(&mut rt2);
    press(&mut rt1, "models/send");
    press(&mut rt2, "models/send");
    let sent: Vec<_> = transport.submitted().into_iter().map(|sent| (sent.text, sent.model)).collect();
    assert_eq!(
        sent,
        [
            (String::from("from window one"), Some(fable.engine_ref())),
            (String::from("from window two"), Some(deepseek.engine_ref())),
        ]
    );

    // A model window two cannot send on blocks window two, and only that one.
    host.picker_action(w2, PickerAction::Select(model_key(ModelSource::Byok, BYOK, "withdrawn"))).unwrap();
    for window in [w1, w2] {
        host.conversation_action(window, ConversationAction::EditDraft(String::from("again"))).unwrap();
    }
    refresh(&mut rt1);
    refresh(&mut rt2);
    let blocked = [w1, w2].map(|window| host.window_models(window).send_block.is_some());
    assert_eq!(blocked, [false, true]);
    press(&mut rt2, "models/send");
    assert_eq!(transport.submitted().len(), 2, "a window without a usable model sends nothing");
    press(&mut rt1, "models/send");
    let sent = transport.submitted();
    assert_eq!((sent.len(), &sent[2].model), (3, &Some(fable.engine_ref())), "window one still sends on its own");

    // A window opened later starts on the default, not on what another window picked.
    let third = host.open_window(Surface::Models).window();
    host.conversation_action(third, ConversationAction::EditDraft(String::from("third"))).unwrap();
    host.conversation_action(third, ConversationAction::Send).unwrap();
    host.flush_background();
    assert_eq!(transport.submitted()[3].model, Some(fable.engine_ref()));
}

/// The engine answers a prompt slowly: the press that sent it returns at once, every window keeps
/// working, engine events are taken, and the prompt is admitted once under the id it left with.
#[test]
fn a_slow_send_holds_no_window_and_is_admitted_once_under_the_id_it_left_with() {
    let root = TempRoot::new("c1-slow", BuildChannel::Dev);
    let composition = root.compose();
    write_engine_models(&composition, &[(PLATFORM, "fable")]);
    let transport = ScriptedTransport::new(Vec::new(), Vec::new());
    let host = file_host(&composition, Some(transport.clone()), config(Locale::ZhCn));
    let (first, second) = (host.open_window(Surface::Models), host.open_window(Surface::Conversation));
    let (w1, w2) = (first.window(), second.window());
    let mut rt1 = runtime(first, false);
    let mut rt2 = runtime(second, false);
    host.conversation_action(w1, ConversationAction::EditDraft(String::from("take your time"))).unwrap();
    refresh(&mut rt1);

    let gate = transport.hold();
    press_only(&mut rt1, "models/send");
    wait_for_calls(&host, &gate, 1);
    let admitted =
        |host: &DesktopHost| host.session_snapshot().admitted.values().flatten().cloned().collect::<Vec<_>>();
    assert!(admitted(&host).is_empty(), "the press did not wait for the engine");
    assert_eq!((host.draft(w1).as_str(), on_its_way(&host, w1)), ("", vec![String::from("take your time")]));
    assert_eq!(host.job_error(w1), None);

    // Window two types and draws, and takes an approval request, while the prompt is on its way.
    press_only(&mut rt2, feature_conversation::COMPOSER);
    rt2.key(codepuppy_ui::host::KeyEvent {
        key: codepuppy_ui::host::Key::Text(String::from("meanwhile")),
        mods: codepuppy_ui::host::Mods::NONE,
    });
    rt2.frame(0.0);
    assert_eq!(host.draft(w2), "meanwhile");
    let session = SessionId::new("ses_other").unwrap();
    host.open_chat_session(w2, Some(session.clone())).unwrap();
    ask(&host, "apr_meanwhile", &session, &host.chat(w2).unwrap().directory);
    assert_eq!(pending(&host), [request("apr_meanwhile")]);
    assert!(admitted(&host).is_empty(), "an engine event does not wait for the prompt either");
    // Pressing send again sends nothing again: this very prompt is already on its way, and is all that is left
    // once what window two typed is kept on the disk.
    press_only(&mut rt1, "models/send");
    wait_until("the end of everything but the prompt", || {
        host.poll_background();
        host.pending_background_jobs() == 1
    });
    assert_eq!(host.job_error(w1), None);

    gate.open();
    host.flush_background();
    let sent = transport.submitted();
    assert_eq!(sent.len(), 1);
    assert_eq!(admitted(&host), [sent[0].message_id.clone()]);
    assert_eq!(host.chat(w1).unwrap().session, sent[0].session_id, "the new chat is the session it started");
    assert_eq!(host.draft(w1), "");
    assert!(host.timeline().elapsed_nanos(StartupMilestone::FirstMessageAdmitted).is_some());
}

/// A send the prompt queue cannot take leaves the draft where it was and says so; when the worker
/// ends, every prompt it had accepted stays checkable and none is sent again on its own: what was typed since stays in
/// the composer, and each of them is there again, whole and in its order, once that is empty.
#[test]
fn a_send_that_is_not_taken_keeps_its_draft_and_one_that_got_no_answer_is_never_sent_again() {
    let root = TempRoot::new("c1-prompts", BuildChannel::Dev);
    let composition = root.compose();
    write_engine_models(&composition, &[(PLATFORM, "fable")]);
    let transport = ScriptedTransport::new(Vec::new(), Vec::new());
    let host = file_host(&composition, Some(transport.clone()), config(Locale::ZhCn));
    let shell = host.open_window(Surface::Models);
    let window = shell.window();
    let mut rt = runtime(shell, false);
    let type_in = |text: String| host.conversation_action(window, ConversationAction::EditDraft(text)).unwrap();

    let gate = transport.hold();
    type_in(String::from("first"));
    host.conversation_action(window, ConversationAction::Send).unwrap();
    wait_for_calls(&host, &gate, 1);
    let mut waiting = 0;
    let refused = loop {
        type_in(format!("waiting {waiting}"));
        match host.conversation_action(window, ConversationAction::Send) {
            Ok(()) => waiting += 1,
            Err(error) => break error,
        }
        wait_until("its place in the queue", || {
            host.poll_background();
            host.session_snapshot().submissions.len() == waiting + 1
        });
        assert!(waiting <= 1000, "the queue is bounded");
    };
    assert_eq!(refused, HostError::Busy(TaskSubmitError::QueueFull));
    let accepted = host.session_snapshot().submissions.len();
    assert_eq!(accepted, waiting + 1, "the refused prompt was never on its way");
    rt.frame(0.0);
    press_only(&mut rt, "models/send");
    assert_eq!(host.job_error(window), Some(refused), "the window that pressed send says why");
    assert_eq!(host.draft(window), format!("waiting {waiting}"));

    // The worker ends inside the first send; whatever was behind it was not sent by anyone else.
    transport.die.store(true, std::sync::atomic::Ordering::SeqCst);
    gate.open();
    host.flush_background();
    assert_eq!(host.pending_background_jobs(), 0);
    let session = host.session_snapshot();
    assert_eq!(session.unsettled().count(), accepted, "each stays open for the read-only check");
    assert!(session.admitted.is_empty());
    assert_eq!(transport.submitted().len(), 1, "nothing is sent again on its own");
    // What the user sends next goes out: another worker is there. The one is in the composer, the others are beside it.
    let said = [format!("waiting {waiting}"), String::from("first")].into_iter();
    let said: Vec<String> = said.chain((0..waiting).map(|at| format!("waiting {at}"))).collect();
    for (at, next) in said.iter().enumerate() {
        let (key, session) = (host.draft_key(window).unwrap(), host.session_snapshot());
        let beside = session.set_aside(&key);
        assert_eq!(
            (beside.len(), host.draft(window).as_str()),
            (said.len() - at.max(1), if at == 0 { next } else { "" })
        );
        let action = beside.first().filter(|_| at > 0).map_or(ConversationAction::Send, |aside| {
            assert_eq!(aside.said.text, *next);
            ConversationAction::SteerQueued(InboxItemId::new(aside.message.as_str()).unwrap())
        });
        host.conversation_action(window, action).unwrap();
        host.flush_background();
    }
    let sent: Vec<String> = transport.submitted().into_iter().map(|sent| sent.text).collect();
    assert_eq!((sent[0].as_str(), &sent[1..]), ("first", &said[..]));
    assert_eq!(host.draft(window), "");
}

/// The account changes while a prompt is on its way: the answer the earlier account got is not the
/// new one's. The draft and the prompt's id stay, and only the read-only check settles it.
#[test]
fn a_prompt_answered_after_an_account_switch_is_checked_by_its_id_and_not_sent_again() {
    let root = TempRoot::new("c1-switch", BuildChannel::Dev);
    let composition = sealed_composition(&root);
    write_engine_models(&composition, &[(PLATFORM, "fable"), (BYOK, "deepseek-chat")]);
    let mut world = World::new(clock());
    let transport = ScriptedTransport::new(Vec::new(), vec![codepuppy_session::ReconcileOutcome::Accepted]);
    world.prompts = Some(transport.clone());
    let host = start_host(&composition, signed_out_config(), &world);
    let mut rt = runtime(host.open_window(Surface::Account), false);
    world.gateway.will_grant(grant("a", Edition::Cn, None));
    browser_sign_in(&mut rt, &world.gateway, "account/sign-in", "code-a");
    let epoch = host.account_snapshot().unwrap().epoch;

    let window = host.open_window(Surface::Models).window();
    host.picker_action(window, PickerAction::Select(model_key(ModelSource::Byok, BYOK, "deepseek-chat"))).unwrap();
    host.conversation_action(window, ConversationAction::EditDraft(String::from("under account a"))).unwrap();
    let gate = transport.hold();
    host.conversation_action(window, ConversationAction::Send).unwrap();
    wait_for_calls(&host, &gate, 1);
    host.account_action(window, AccountAction::SignOut { epoch }).unwrap();
    gate.open();
    host.flush_background();
    let sent = transport.submitted();
    let session = host.session_snapshot();
    assert_eq!(session.unsettled().map(|record| &record.submission).collect::<Vec<_>>(), [&sent[0]]);
    assert_eq!((host.draft(window).as_str(), host.chat(window).unwrap().session), ("under account a", None));

    host.conversation_action(window, ConversationAction::ReconcileNow).unwrap();
    host.flush_background();
    assert_eq!((transport.submitted().len(), transport.probe_count()), (1, 1));
    assert_eq!(host.chat(window).unwrap().session, sent[0].session_id);
    assert_eq!(host.draft(window), "");
}

/// The engine is another one, the window shows another folder or is closed by the time a prompt is
/// answered: the engine that took it says so for its id, whoever runs now, and what the window went on to
/// stays as it is.
#[test]
fn a_prompt_is_admitted_by_its_id_whatever_became_of_its_engine_its_folder_and_its_window() {
    for gone in ["engine", "folder", "window"] {
        let root = TempRoot::new("c1-moved-on", BuildChannel::Dev);
        let composition = root.compose();
        write_engine_models(&composition, &[(PLATFORM, "fable")]);
        let other = root.path.join("other");
        std::fs::create_dir_all(&other).unwrap();
        let transport = ScriptedTransport::new(Vec::new(), Vec::new());
        let host = file_host(&composition, Some(transport.clone()), config(Locale::ZhCn));
        let (window, stays) = (host.open_window(Surface::Models).window(), host.open_window(Surface::Models).window());
        host.conversation_action(window, ConversationAction::EditDraft(String::from("on its way"))).unwrap();
        host.conversation_action(stays, ConversationAction::EditDraft(String::from("not sent"))).unwrap();
        let gate = transport.hold();
        host.conversation_action(window, ConversationAction::Send).unwrap();
        wait_for_calls(&host, &gate, 1);
        match gone {
            "engine" => host.session_stream_reconnected(EngineGeneration::new(GENERATION.get() + 1)),
            "folder" => {
                let path = other.to_string_lossy().into_owned();
                host.workspace_action(window, WorkspaceAction::OpenDirectory { path }).unwrap();
                wait_until("the other folder", || {
                    host.poll_background();
                    host.chat(window).is_some_and(|chat| chat.directory.as_str().ends_with("other"))
                });
                let typed = ConversationAction::EditDraft(String::from("in the other folder"));
                host.conversation_action(window, typed).unwrap();
            }
            _ => host.close_window(window),
        }
        gate.open();
        host.flush_background();

        let (sent, session) = (transport.submitted(), host.session_snapshot());
        assert_eq!((sent.len(), transport.probe_count()), (1, 0), "{gone}");
        assert_eq!(session.unsettled().count(), 0, "{gone}");
        assert_eq!(session.admitted[sent[0].session_id.as_ref().unwrap()], [sent[0].message_id.clone()], "{gone}");
        assert_eq!((host.draft(stays).as_str(), host.chat(stays).unwrap().session), ("not sent", None), "{gone}");
        let shown = host.chat(window).map(|chat| (chat.session, host.draft(window)));
        let expected = match gone {
            "engine" => Some((sent[0].session_id.clone(), String::new())),
            "folder" => Some((None, String::from("in the other folder"))),
            _ => None,
        };
        assert_eq!(shown, expected, "{gone}");
    }
}

/// Three prompts leave a new chat before any is answered. Each settles by its own id: the refusal of
/// the first is named in the window, whose composer has its text again; the second starts the session the
/// window shows; the third follows it there and is admitted once, whoever reports it first.
#[test]
fn prompts_sent_one_after_another_from_a_new_chat_each_settle_by_their_own_id() {
    use codepuppy_contracts::session::{DefiniteSendError, SendFailure};
    use codepuppy_session::timeline::{EventSeq, LiveEvent, LiveOutcome, MessageRole, TimelineEvent};
    let root = TempRoot::new("c1-replaced", BuildChannel::Dev);
    let composition = root.compose();
    write_engine_models(&composition, &[(PLATFORM, "fable")]);
    let refused = PromptAdmission::Rejected { failure: SendFailure::definite(DefiniteSendError::InvalidRequest) };
    let transport = ScriptedTransport::new(vec![refused], Vec::new());
    let host = file_host(&composition, Some(transport.clone()), config(Locale::ZhCn));
    let window = host.open_window(Surface::Models).window();
    let gate = transport.hold();
    for text in ["one", "two", "three"] {
        host.conversation_action(window, ConversationAction::EditDraft(String::from(text))).unwrap();
        host.conversation_action(window, ConversationAction::Send).unwrap();
    }
    assert_eq!(host.job_error(window), None);

    gate.release(2);
    wait_for_calls(&host, &gate, 3);
    host.poll_background();
    let sent = transport.submitted();
    assert_eq!(sent.iter().map(|sent| sent.text.as_str()).collect::<Vec<_>>(), ["one", "two", "three"]);
    assert_eq!(host.job_error(window), Some(HostError::PromptRefused(DefiniteSendError::InvalidRequest)));
    assert_eq!(host.chat(window).unwrap().session, sent[1].session_id);
    let session = sent[1].session_id.clone().unwrap();
    let reported = |seq: u64| {
        let message_id = sent[usize::try_from(seq).unwrap()].message_id.clone();
        let event = TimelineEvent::MessageStarted { message_id, role: MessageRole::User, turn_id: None };
        LiveEvent { generation: GENERATION, seq: EventSeq::new(seq), event }
    };
    // The engine says that it has the second one.
    assert_eq!(host.session_live_event(session.clone(), reported(1)), LiveOutcome::Applied);
    assert_eq!((host.draft(window).as_str(), on_its_way(&host, window)), ("one", vec![String::from("three")]));

    // The event stream reports the third before its own answer arrives.
    assert_eq!(host.session_live_event(session.clone(), reported(2)), LiveOutcome::Applied);
    assert_eq!((host.draft(window).as_str(), on_its_way(&host, window)), ("one", Vec::new()));
    let settled = host.session_snapshot();
    assert_eq!(settled.admitted[&session], [sent[1].message_id.clone(), sent[2].message_id.clone()]);
    // What is left is the refused one, which the composer has as it was sent.
    let left: Vec<_> = settled.submissions.keys().collect();
    assert_eq!((left, settled.latest.len()), (vec![&sent[0].message_id], 0));
    gate.open();
    host.flush_background();
    assert_eq!(host.session_snapshot(), settled, "its own answer changes nothing more");
    assert_eq!(transport.submitted().len(), 3);

    // Sent once more it is that message still, and nothing is left then.
    host.conversation_action(window, ConversationAction::Send).unwrap();
    host.flush_background();
    let again = transport.submitted().split_off(3);
    let ids: Vec<_> = again.iter().map(|sent| (&sent.message_id, sent.text.as_str())).collect();
    assert_eq!(ids, [(&sent[0].message_id, "one")]);
    let settled = host.session_snapshot();
    assert!(settled.submissions.is_empty() && settled.latest.is_empty());
}
