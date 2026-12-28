//! Scenario (`notifications`): the user hears of an answer, a failure and an approval that waits as the switches
//! of the settings say, of what ended without a chat always, and a click opens what a notice is about. The host is
//! the production one and the engine reports what a real one does; what would show a notice or play a sound only
//! takes a note.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/wave1.rs"]
mod fixtures;
#[path = "../support/production.rs"]
mod production;
#[path = "../support/desktop.rs"]
mod support;
#[path = "../support/told.rs"]
mod told;
#[path = "../support/wave2.rs"]
mod wave2;

use std::sync::Arc;

use codepuppy_contracts::entities::{
    ApprovalRequestId, AutomationId, AutomationRunId, EngineGeneration, MessageId, PartId, SessionId, WindowId,
};
use codepuppy_contracts::layout::BuildChannel;
use codepuppy_contracts::primitives::EpochFence;
use codepuppy_desktop::application::system::alerts::Alert;
use codepuppy_desktop::{CompositionProfile, DesktopHost, HostConfig, NoticeClicks, Notices, Surface, WindowShell};
use codepuppy_engine::{EngineApproval, EngineLiveNotification};
use codepuppy_platform::system::notifications::{Notice, NotificationPage, NotificationTarget};
use codepuppy_session::timeline::{
    EventSeq, LiveEvent, LiveOutcome, PartPayload, TextPart, TimelineEvent, TurnErrorPart,
};
use codepuppy_session::{Helper, ListedChat};
use codepuppy_ui::Locale;
use codepuppy_ui::host::Runtime;
use codepuppy_workspace::{ClearLevel, ClearPhase};
use feature_settings::{AlertKind, FeatureAction as SettingsAction};
use production::*;
use support::*;
use told::Told;

/// A chat the user began, on an engine that says what the test has it say.
struct Chat {
    outside: Outside,
    _root: TempRoot,
    told: Arc<Told>,
    clicks: Arc<NoticeClicks>,
    host: DesktopHost,
    window: WindowId,
    rt: Runtime<WindowShell>,
    session: SessionId,
    fence: EpochFence,
    seq: u64,
}

impl Chat {
    fn begun(name: &str) -> Self {
        let (root, outside) = (TempRoot::new(name, BuildChannel::Dev), Outside::new(CountingEngine::managed()));
        outside.engine.registers(&[(PLATFORM, "fable")]);
        let composed = outside.compose(&root, CompositionProfile::Production).unwrap();
        let host = composed.desktop_host(HostConfig { locale: Locale::ZhCn, ..outside.config() });
        let (told, clicks) = (Arc::<Told>::default(), Arc::<NoticeClicks>::default());
        host.notify_by(Notices { port: told.clone(), clicks: clicks.clone() });
        host.connect_sounds(told.clone());
        let (window, rt) = open_drawn(&host, Surface::Models);
        after_the_warm_up(&host, &outside);
        sign_in(&host, &outside, window, "acct_user_1");
        pick_platform_model(&host, window);
        press_send(&host, window, "work");
        host.flush_background();
        let session = outside.engine.prompts.submitted()[0].session_id.clone().unwrap();
        let workspace = outside.config().workspace.unwrap();
        outside.engine.live.chats.lock().unwrap().chats.push(ListedChat {
            session: session.clone(),
            title: None,
            updated_ms: 0,
            directory: workspace,
            project: Some(String::from("global")),
        });
        let start = outside.engine.started().remove(0);
        let fence =
            EpochFence { account_epoch: start.account_epoch, engine_generation: start.generation, workspace_id: None };
        let chat = Self { outside, _root: root, told, clicks, host, window, rt, session, fence, seq: 0 };
        assert_eq!(chat.hears(), (vec![], vec![]), "nothing has ended yet");
        chat
    }

    /// The titles and the texts of the notices, and the sounds, since the last look.
    fn hears(&self) -> (Vec<(String, String)>, Vec<String>) {
        self.settles();
        let notices = std::mem::take(&mut *self.told.notices.lock().unwrap());
        assert!(notices.iter().all(|notice| !notice.sound), "the user chose the sound, not the system");
        let sounds = std::mem::take(&mut *self.told.sounds.lock().unwrap());
        (notices.into_iter().map(|notice| (notice.title, notice.body)).collect(), sounds)
    }

    /// The engine says `event` about the chat `session`.
    fn says(&mut self, session: &str, event: TimelineEvent) {
        self.seq += 1;
        let generation: EngineGeneration = self.fence.engine_generation;
        let event = LiveEvent { generation, seq: EventSeq::new(self.seq), event };
        let outcome = self.host.session_live_event(SessionId::new(session).unwrap(), event);
        assert_eq!(outcome, LiveOutcome::Applied, "{session}");
    }

    /// A turn runs in the chat and ends by itself, or with `failure`.
    fn answers(&mut self, failure: Option<&str>) {
        let session = self.session.as_str().to_owned();
        self.says(&session, TimelineEvent::ExecutionStarted { turn_id: None });
        let message_id = MessageId::new(format!("msg_{}", self.seq)).unwrap();
        let part = match failure {
            Some(message) => {
                PartPayload::TurnError(TurnErrorPart { message: message.to_owned(), ..TurnErrorPart::default() })
            }
            None => PartPayload::Text(TextPart { text: String::from("the answer") }),
        };
        let part_id = PartId::new(format!("prt_{}", self.seq)).unwrap();
        self.says(&session, TimelineEvent::PartUpserted { message_id, part_id, part });
        self.says(&session, TimelineEvent::ExecutionIdle);
    }

    fn asks(&self, request: &str, action: &str, resource: &str) {
        self.asks_from(&self.session, request, action, resource);
    }

    /// The same for what works in `session`.
    fn asks_from(&self, session: &SessionId, request: &str, action: &str, resource: &str) {
        self.outside.engine.live.report(EngineLiveNotification::ApprovalAsked(EngineApproval {
            request: ApprovalRequestId::new(request).unwrap(),
            session: session.clone(),
            fence: self.fence.clone(),
            directory: Ok(self.outside.config().workspace.unwrap()),
            action: action.to_owned(),
            resources: vec![resource.to_owned()],
            save: vec![resource.to_owned()],
            source: None,
            metadata: serde_json::Value::Null,
            message: None,
        }));
        let waits = |host: &DesktopHost| host.pending_approvals().iter().any(|card| card.request.as_str() == request);
        poll_until(&self.host, "the card", waits);
    }

    /// The user changes a setting in the window as it is drawn now.
    fn sets(&mut self, action: SettingsAction) {
        self.redraw();
        self.host.settings_action(self.window, action).unwrap();
        self.host.flush_background();
    }

    /// What a lane has to tell is told.
    fn settles(&self) {
        for _ in 0..3 {
            self.host.poll_background();
            self.host.flush_background();
        }
    }

    /// The window is in front of everything else, or is not any more.
    fn looks(&mut self, is_in_front: bool) {
        self.rt.window_focus(is_in_front);
        self.redraw();
    }

    fn redraw(&mut self) {
        self.rt.invalidate();
        self.rt.frame(1.0 / 60.0);
        self.rt.settle_all();
        self.rt.frame(0.0);
    }
}

fn notice(title: &str, body: &str) -> Vec<(String, String)> {
    vec![(title.to_owned(), body.to_owned())]
}

fn sound(id: &str) -> Vec<String> {
    vec![id.to_owned()]
}

#[test]
fn an_answer_a_failure_and_an_approval_are_told_as_the_switches_say() {
    let mut chat = Chat::begun("notices-switches");
    chat.answers(None);
    assert_eq!(chat.hears(), (notice("助手已完成回答", ""), sound("staplebops-01")));
    chat.answers(Some("模型服务没有回应"));
    assert_eq!(chat.hears(), (vec![], sound("nope-03")), "a failure is heard, and shown to whoever asks for that");
    chat.sets(SettingsAction::SetNotification(AlertKind::Errors, true));
    chat.answers(Some("模型服务没有回应"));
    assert_eq!(chat.hears(), (notice("对话出错了", "模型服务没有回应"), sound("nope-03")));
    chat.asks("per_1", "edit", "notes.md");
    assert_eq!(chat.hears(), (notice("有操作等待你批准", "改文件"), sound("staplebops-02")));
    chat.asks("per_2", "bash", "ls");
    assert_eq!(chat.hears(), (notice("有操作等待你批准", "运行命令"), sound("staplebops-02")), "each of them once");

    // The two switches are apart.
    chat.sets(SettingsAction::SetNotification(AlertKind::Agent, false));
    chat.sets(SettingsAction::SetSound(AlertKind::Agent, String::from("yup-02")));
    chat.answers(None);
    assert_eq!(chat.hears(), (vec![], sound("yup-02")));
    chat.sets(SettingsAction::SetNotification(AlertKind::Agent, true));
    chat.sets(SettingsAction::SetSoundEnabled(AlertKind::Agent, false));
    chat.answers(None);
    assert_eq!(chat.hears(), (notice("助手已完成回答", ""), vec![]));
    for kind in AlertKind::ALL {
        chat.sets(SettingsAction::SetNotification(kind, false));
        chat.sets(SettingsAction::SetSoundEnabled(kind, false));
    }
    chat.answers(None);
    chat.answers(Some("模型服务没有回应"));
    chat.asks("per_3", "read", ".env");
    assert_eq!(chat.hears(), (vec![], vec![]));
}

/// Whoever looks at the application sees it. A turn the user ended themselves, and what works for another chat or for
/// an automation, is nothing to tell.
#[test]
fn what_the_user_sees_or_did_themselves_is_not_told() {
    let mut chat = Chat::begun("notices-front");
    chat.looks(true);
    chat.answers(None);
    chat.asks("per_1", "edit", "notes.md");
    assert_eq!(chat.hears(), (vec![], vec![String::from("staplebops-01"), String::from("staplebops-02")]));
    chat.looks(false);
    assert_eq!(chat.hears(), (vec![], vec![]), "it is no news any more");
    chat.answers(None);
    assert_eq!(chat.hears().0, notice("助手已完成回答", ""));

    let session = chat.session.as_str().to_owned();
    chat.says(&session, TimelineEvent::ExecutionStarted { turn_id: None });
    chat.says(&session, TimelineEvent::ExecutionInterrupted);
    let of_a_run = SessionId::new("ses_of_a_run").unwrap();
    chat.says(of_a_run.as_str(), TimelineEvent::ExecutionStarted { turn_id: None });
    chat.says(of_a_run.as_str(), TimelineEvent::ExecutionIdle);
    assert_eq!(chat.hears(), (vec![], vec![]));

    // Nor once they looked into it: whoever it works for tells how it ended.
    let folder = chat.outside.config().workspace;
    chat.clicks.on(&NotificationTarget::Chat { session: of_a_run.clone(), folder });
    chat.redraw();
    chat.settles();
    assert_eq!(chat.host.chat(chat.window).unwrap().session, Some(of_a_run.clone()));
    chat.says(of_a_run.as_str(), TimelineEvent::ExecutionStarted { turn_id: None });
    chat.says(of_a_run.as_str(), TimelineEvent::ExecutionIdle);
    assert_eq!(chat.hears(), (vec![], vec![]));
}

/// A subagent goes on after the turn that sent it out. The chat has answered once it is there with what the subagent
/// found, and not before. What a subagent waits for is the chat's, and the notice leads there.
#[test]
fn a_subagent_is_told_of_as_the_chat_it_works_for() {
    let mut chat = Chat::begun("notices-subagent");
    let helper = SessionId::new("ses_helper").unwrap();
    let title = Some(String::from("Checks the figures"));
    let sent_out = Helper { session: helper.clone(), works_for: chat.session.clone(), title };
    chat.outside.engine.live.report(EngineLiveNotification::HelperStarted(sent_out));
    chat.settles();
    chat.says("ses_helper", TimelineEvent::ExecutionStarted { turn_id: None });
    chat.answers(None);
    assert_eq!(chat.hears(), (vec![], vec![]), "it goes on with what the subagent finds");
    chat.sets(SettingsAction::SetNotification(AlertKind::Errors, true));
    chat.answers(Some("模型服务没有回应"));
    assert_eq!(chat.hears(), (notice("对话出错了", "模型服务没有回应"), sound("nope-03")), "that is over either way");

    chat.asks_from(&helper, "per_1", "edit", "notes.md");
    chat.settles();
    let target = chat.told.notices.lock().unwrap()[0].target.clone();
    let folder = chat.outside.config().workspace;
    assert_eq!(target, NotificationTarget::Chat { session: chat.session.clone(), folder });
    assert_eq!(chat.hears(), (notice("有操作等待你批准", "改文件"), sound("staplebops-02")));
    chat.looks(true);
    chat.asks_from(&helper, "per_2", "edit", "notes.md");
    assert_eq!(chat.hears(), (vec![], sound("staplebops-02")), "the window in front has the card");
    chat.looks(false);

    chat.says("ses_helper", TimelineEvent::ExecutionIdle);
    assert_eq!(chat.hears(), (vec![], vec![]), "whoever it works for tells how it ended");
    chat.answers(None);
    assert_eq!(chat.hears(), (notice("助手已完成回答", ""), sound("staplebops-01")));
}

/// The engine ended before the turn did. What works for another chat or for an automation is told by whom it works for.
#[test]
fn a_turn_that_is_cut_off_is_told_once_as_one_that_failed() {
    let mut chat = Chat::begun("notices-cut-off");
    chat.sets(SettingsAction::SetNotification(AlertKind::Errors, true));
    let session = chat.session.as_str().to_owned();
    let failed = || (notice("对话出错了", "这一轮已中断，发条消息就能接着做"), sound("nope-03"));
    for (what, session, heard) in
        [("of the user", session.as_str(), failed()), ("of a run", "ses_of_a_run", (vec![], vec![]))]
    {
        chat.says(session, TimelineEvent::ExecutionStarted { turn_id: None });
        chat.says(session, TimelineEvent::ExecutionCutOff);
        assert_eq!(chat.hears(), heard, "{what}");
        for again in [TimelineEvent::ExecutionCutOff, TimelineEvent::ExecutionIdle] {
            chat.says(session, again);
        }
        assert_eq!(chat.hears(), (vec![], vec![]), "{what}: it is no news any more");
    }
    chat.looks(true);
    chat.says(&session, TimelineEvent::ExecutionStarted { turn_id: None });
    chat.says(&session, TimelineEvent::ExecutionCutOff);
    assert_eq!(chat.hears(), (vec![], sound("nope-03")), "whoever looks sees it");
}

/// Whose window the user looks at decides: the chat goes on in the one it was begun in, also after that went to
/// another chat, and a second window in front of it shows nothing of it until it goes there itself. The click leads
/// to the window that has the chat, and the other one stays where the user was.
#[test]
fn what_a_chat_comes_to_is_told_while_a_window_without_it_is_in_front() {
    let mut chat = Chat::begun("notices-two-windows");
    let (other, mut second) = open_drawn(&chat.host, Surface::Conversation);
    let mut looks_at = |chat: &mut Chat, is_second: bool| {
        chat.looks(!is_second);
        second.window_focus(is_second);
        second.frame(0.0);
    };
    let told = |chat: &mut Chat| {
        chat.answers(None);
        chat.asks(&format!("per_{}", chat.seq), "edit", "notes.md");
        let (notices, sounds) = chat.hears();
        assert_eq!(sounds, ["staplebops-01", "staplebops-02"], "it is heard wherever the user is");
        notices.into_iter().map(|(title, _)| title).collect::<Vec<_>>()
    };
    // Another window in the same project shows the approval card, so only the answer is notified;
    // a window in another project sees neither, so both are notified.
    let answer_only = ["助手已完成回答"];
    let both = ["助手已完成回答", "有操作等待你批准"];

    looks_at(&mut chat, true);
    assert_eq!(told(&mut chat), answer_only, "a focused window in the same project sees the approval card");
    looks_at(&mut chat, false);
    assert!(told(&mut chat).is_empty(), "the user looks at it");

    // The first window begins a new chat (still in the same project).
    chat.host.open_chat_session(chat.window, None).unwrap();
    assert!(told(&mut chat).is_empty(), "its sidebar says how the chat is");
    looks_at(&mut chat, true);
    assert_eq!(told(&mut chat), answer_only);

    // Move the second window to another project: now it sees neither the answer nor the approval card.
    let other_dir = TempRoot::new("notices-other-project", BuildChannel::Dev);
    std::fs::create_dir_all(&other_dir.path).unwrap();
    let other_canon = std::fs::canonicalize(&other_dir.path).unwrap();
    chat.host
        .workspace_action(
            other,
            feature_workspace::FeatureAction::OpenDirectory { path: other_canon.to_str().unwrap().to_owned() },
        )
        .unwrap();
    chat.settles();
    assert_eq!(chat.host.chat(other).unwrap().directory.as_str(), other_canon.to_str().unwrap());
    assert_eq!(told(&mut chat), both, "a window in another project sees neither the answer nor the approval");

    // Move the second window back to the original project before clicking the notice and opening the session there.
    let original_dir = chat.outside.config().workspace.unwrap();
    chat.host
        .workspace_action(
            other,
            feature_workspace::FeatureAction::OpenDirectory { path: original_dir.as_str().to_owned() },
        )
        .unwrap();
    chat.settles();
    assert_eq!(chat.host.chat(other).unwrap().directory, original_dir);

    let session = chat.session.clone();
    let shown = |chat: &Chat, window| chat.host.chat(window).unwrap().session;
    chat.clicks.on(&NotificationTarget::Chat { session: session.clone(), folder: chat.outside.config().workspace });
    chat.redraw();
    assert_eq!((shown(&chat, chat.window), shown(&chat, other)), (Some(session.clone()), None));

    chat.host.open_chat_session(other, Some(session)).unwrap();
    chat.settles();
    assert!(told(&mut chat).is_empty(), "the window in front has it now");
}

/// The user looks at the application after they cleared the data as they did before.
#[test]
fn a_window_in_front_is_so_after_the_data_was_cleared() {
    let mut chat = Chat::begun("notices-cleared");
    let tell = |chat: &Chat| {
        let target = NotificationTarget::Chat { session: SessionId::new("ses_new").unwrap(), folder: None };
        let (id, title, body) = (String::from("turn-ses_new"), String::from("助手已完成回答"), String::new());
        let notice = Notice { id, title, body, group: None, sound: false, target };
        chat.host.tell(Alert { kind: AlertKind::Agent, notice, is_always_shown: false });
        chat.hears().0.len()
    };
    chat.looks(true);
    assert_eq!(tell(&chat), 0);
    chat.host.clear_as_asked(chat.window, ClearLevel::Data).unwrap();
    let is_over = |host: &DesktopHost| matches!(host.clear_phase(), ClearPhase::Completed { .. });
    poll_until(&chat.host, "the clear", is_over);
    assert_eq!(tell(&chat), 0);
    chat.looks(false);
    assert_eq!(tell(&chat), 1);
}

/// The end of an automation is told by the switch of its task, whatever is in front; how it sounds is what the user
/// chose for an answer or a failure.
#[test]
fn what_ends_without_a_chat_is_always_told_and_sounds_as_the_user_chose() {
    let mut chat = Chat::begun("notices-work");
    chat.looks(true);
    let run = |name: &str| Notice {
        id: name.to_owned(),
        title: String::from("⏱ 日报"),
        body: name.to_owned(),
        group: None,
        sound: true,
        target: NotificationTarget::Run {
            automation: AutomationId::new("daily").unwrap(),
            run: AutomationRunId::new(name).unwrap(),
        },
    };
    chat.host.tell(Alert::of_work(run("done"), true));
    assert_eq!(chat.hears(), (notice("⏱ 日报", "done"), sound("staplebops-01")));
    chat.host.tell(Alert::of_work(run("failed"), false));
    assert_eq!(chat.hears(), (notice("⏱ 日报", "failed"), sound("nope-03")));
    chat.sets(SettingsAction::SetNotification(AlertKind::Agent, false));
    chat.sets(SettingsAction::SetSoundEnabled(AlertKind::Agent, false));
    chat.host.tell(Alert::of_work(run("quiet"), true));
    assert_eq!(chat.hears(), (notice("⏱ 日报", "quiet"), vec![]));
}

#[test]
fn a_click_opens_what_the_notice_is_about() {
    let mut chat = Chat::begun("notices-click");
    chat.answers(None);
    chat.settles();
    let told = chat.told.notices.lock().unwrap().remove(0);
    let folder = chat.outside.config().workspace;
    assert_eq!(told.target, NotificationTarget::Chat { session: chat.session.clone(), folder });
    assert!(chat.host.shows(chat.window, Surface::Models));
    chat.clicks.on(&told.target);
    chat.redraw();
    assert!(chat.host.shows(chat.window, Surface::Conversation));
    assert_eq!(chat.host.chat(chat.window).unwrap().session, Some(chat.session.clone()));

    for (page, surface) in
        [(NotificationPage::Customization, Surface::Customization), (NotificationPage::Settings, Surface::Settings)]
    {
        chat.clicks.on(&NotificationTarget::Page(page));
        chat.redraw();
        assert!(chat.host.shows(chat.window, surface), "{page:?}");
    }
}

/// Editing `settings.json` outside while the application is in the background takes effect on the next
/// notification or sound without requiring a window focus event first.
#[test]
fn external_settings_edit_takes_effect_in_background_notifications() {
    use codepuppy_contracts::layout::LayoutKey;
    use codepuppy_storage::resolve_data_layout;

    let mut chat = Chat::begun("notices-external-edit");
    chat.looks(false);
    let settings_path = resolve_data_layout(&chat._root.layout()).unwrap().path(LayoutKey::Settings).to_path_buf();
    std::fs::create_dir_all(settings_path.parent().unwrap()).unwrap();
    let edited = serde_json::json!({
        "v": 1,
        "ui": {
            "general": { "releaseNotes": true, "followup": "queue", "showCustomAgents": false, "openFilesWith": "" },
            "appearance": { "fontSize": 14, "colorScheme": "system" },
            "keybinds": {},
            "memory": { "inject": true, "maxItems": 5 },
            "models": { "newChat": "" },
            "notifications": { "agent": false, "permissions": true, "errors": false },
            "sounds": {
                "agentEnabled": false,
                "agent": "staplebops-01",
                "permissionsEnabled": true,
                "permissions": "staplebops-02",
                "errorsEnabled": true,
                "errors": "nope-03"
            }
        }
    });
    std::fs::write(&settings_path, serde_json::to_vec(&edited).unwrap()).unwrap();

    // No window focus or manual Reload happens while the app is in the background.
    chat.answers(None);
    assert_eq!(chat.hears(), (vec![], vec![]), "external edit disabling alerts & sounds must hold in background");
}
