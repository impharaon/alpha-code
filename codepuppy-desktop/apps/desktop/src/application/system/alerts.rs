//! What tells the user of something while they look elsewhere: an answer that is there or went wrong, an
//! approval that waits, what became of an automation or of a job of the cloud, a copy of the chats. This is the
//! one place that decides, by the switches of the settings, whether a notice is shown and which sound is
//! heard; whoever has something to tell says only what happened.
//!
//! As in the released client the two are decided apart: the sound is heard wherever the user is, and a notice
//! about a chat is left out only in front of a window that has it. What happens without a chat is always told: an
//! automation has a switch of its own, and a job of the cloud and a copy of the chats have none.

use std::path::Path;

use codepuppy_cloud::{FirstPartyCloudTool, JobPhase, RunPhase};
use codepuppy_contracts::entities::CloudJobId;
use codepuppy_contracts::settings::{NotificationSettings, SoundSettings};
use codepuppy_permissions::fingerprint::ApprovalAction;
use codepuppy_platform::system::notifications::{Notice, NotificationPage, NotificationTarget};
use codepuppy_platform::system::sounds::SoundPort;
use codepuppy_session::timeline::PartContent;
use feature_settings::AlertKind;

use super::*;

/// Whether the user wants a notice of `kind`.
const fn is_shown(kind: AlertKind, notices: &NotificationSettings) -> bool {
    match kind {
        AlertKind::Agent => notices.agent,
        AlertKind::Permissions => notices.permissions,
        AlertKind::Errors => notices.errors,
    }
}

/// The sound the user wants to hear for `kind`.
fn sound_of(kind: AlertKind, sounds: &SoundSettings) -> Option<&str> {
    let (is_heard, sound) = match kind {
        AlertKind::Agent => (sounds.agent_enabled, &sounds.agent),
        AlertKind::Permissions => (sounds.permissions_enabled, &sounds.permissions),
        AlertKind::Errors => (sounds.errors_enabled, &sounds.errors),
    };
    is_heard.then_some(sound)
}

/// Something the user is told of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Alert {
    /// Whose switches and sound it goes by.
    pub kind: AlertKind,
    /// Whether it sounds is decided here.
    pub notice: Notice,
    /// It is shown whatever the switches say and whatever is in front.
    pub is_always_shown: bool,
}

impl Alert {
    /// What became of a run of an automation, or of anything else the user wants to hear of wherever they are.
    pub const fn of_work(notice: Notice, succeeded: bool) -> Self {
        let kind = if succeeded { AlertKind::Agent } else { AlertKind::Errors };
        Self { kind, notice, is_always_shown: true }
    }
}

/// What a task of `kind` is called, in the words of the released client (`main/activity-ipc.ts`). The cloud may
/// know more kinds than this build, and the number of a job tells nobody which one it is.
fn kind_name(kind: Option<&str>) -> Message {
    match kind {
        Some("research") => Message::CloudKindResearch,
        Some("code-review") => Message::CloudKindReview,
        Some("docs") => Message::CloudKindDocs,
        Some("office-report") => Message::CloudKindReport,
        Some("data-analysis") => Message::CloudKindData,
        Some("bugfix") => Message::CloudKindBugfix,
        Some("migration") => Message::CloudKindMigration,
        Some("video-understanding") => Message::CloudKindVideo,
        _ => Message::CloudKindOther,
    }
}

/// What the host keeps of it.
#[derive(Default)]
pub(super) struct Alerts {
    /// What shows notices; `None` for a program that is no installed application.
    notices: Option<Notices>,
    /// What plays the sounds of the application; `None` where nothing does. A notice sounds as the system has
    /// it then.
    sounds: Option<Arc<dyn SoundPort>>,
    /// The approvals the user was told of that may still wait.
    approvals: BTreeSet<ApprovalRequestId>,
    /// The jobs the user was told of that the cloud domain still names.
    jobs: BTreeSet<CloudJobId>,
}

impl SystemScope {
    pub(in crate::application) const fn notices(&self) -> Option<&Notices> {
        self.alerts.notices.as_ref()
    }
}

/// What an approval is asked for, in a word.
const fn asks_to(action: &ApprovalAction) -> Message {
    match action {
        ApprovalAction::Read => Message::AlertToRead,
        ApprovalAction::Write => Message::AlertToWrite,
        ApprovalAction::Shell { .. } => Message::AlertToRun,
        ApprovalAction::PackageInstall => Message::AlertToInstall,
        ApprovalAction::Outbound { .. } | ApprovalAction::NetworkTunnel { .. } => Message::AlertToConnect,
        ApprovalAction::ComputerUse { .. } => Message::AlertToControl,
        ApprovalAction::HostCode { .. } | ApprovalAction::Tool => Message::AlertToUseTool,
    }
}

impl HostCore {
    fn said(&self, message: Message) -> String {
        codepuppy_ui::I18nCatalog::new(self.kernel.locale).text(message).to_owned()
    }

    /// Tells the user of `alert`, as far as they want that.
    pub(in crate::application) fn tell_user(&mut self, alert: Alert) {
        let Alert { kind, mut notice, is_always_shown } = alert;
        let settings = self.settings.shared_snapshot();
        let ui = settings.ui.as_ref().map(|ui| &ui.value);
        let sound = ui.and_then(|ui| sound_of(kind, &ui.sounds)).map(str::to_owned);
        let is_wanted = || ui.is_some_and(|ui| is_shown(kind, &ui.notifications)) && !self.is_seen(&notice.target);
        let is_shown = is_always_shown || is_wanted();
        notice.sound = sound.is_some() && self.system.alerts.sounds.is_none();
        let played = self.system.alerts.sounds.clone().zip(sound);
        let notices = self.system.alerts.notices.clone().filter(|_| is_shown);
        if notices.is_none() && played.is_none() {
            return;
        }
        let tell = move || -> Settle<SystemScope> {
            // It is only an addition: one that is not heard is no failure.
            if let Some((player, sound)) = played {
                player.play(&sound).ok();
            }
            if let Some(notices) = notices {
                notices.post(notice);
            }
            Box::new(|_, _, _| None)
        };
        self.submit(Job::on(LaneName::Host, tell)).ok();
    }

    /// Whether the user looks at a window that has what `target` is about. Of what no window had, as of a chat that
    /// works for another one, any window may.
    fn is_seen(&self, target: &NotificationTarget) -> bool {
        let has_it = match target {
            NotificationTarget::Chat { session, .. } => self.windows_with(session),
            _ => Vec::new(),
        };
        let is_seen =
            |window: &WindowId| self.windows.get(window).is_some_and(|state| state.parts.system().is_in_front);
        if has_it.is_empty() { self.windows.ids().iter().any(is_seen) } else { has_it.iter().any(is_seen) }
    }

    /// The windows that have the chat `session`, the oldest first: those that show it, or else those that did.
    pub(in crate::application) fn windows_with(&self, session: &SessionId) -> Vec<WindowId> {
        let had = |window: &WindowId| {
            self.windows.get(window).is_some_and(|state| state.parts.system().chats.contains(session))
        };
        let shows = |window: &WindowId| self.chat_session(*window).as_ref() == Some(session);
        let windows = self.windows.ids();
        let showing: Vec<_> = windows.iter().copied().filter(shows).collect();
        if showing.is_empty() { windows.into_iter().filter(had).collect() } else { showing }
    }

    /// `window` shows the chat `session`, or began it: what becomes of it is that window's to show.
    pub(in crate::application) fn chat_is_in(&mut self, window: WindowId, session: &SessionId) {
        if let Some(part) = self.own::<SystemScope>().window(window) {
            part.chats.insert(session.clone());
        }
    }

    /// The turn of the chat `session` ended by itself. A chat that works for another one, or for an automation,
    /// is none of those the user knows: whoever it works for has something to tell.
    pub(in crate::application) fn turn_over(&mut self, session: &SessionId) {
        let chats = self.conversation.snapshot();
        let Some(folder) = chats.chat_folder(session).cloned() else { return };
        let last = chats.timeline(session).and_then(|timeline| timeline.messages().last());
        let failure = last.and_then(|message| {
            message.parts.iter().find_map(|part| match &part.content {
                PartContent::TurnError(error) => Some(error.message.clone()),
                _ => None,
            })
        });
        let (kind, title) = match failure {
            Some(_) => (AlertKind::Errors, Message::AlertFailed),
            None => (AlertKind::Agent, Message::AlertAnswered),
        };
        let notice = Notice {
            id: format!("turn-{}", session.as_str()),
            title: self.said(title),
            body: failure.unwrap_or_default(),
            group: Some(session.as_str().to_owned()),
            sound: false,
            target: NotificationTarget::Chat { session: session.clone(), folder: Some(folder) },
        };
        self.tell_user(Alert { kind, notice, is_always_shown: false });
    }

    /// Tells of the approvals that wait for the user and did not at the last look.
    pub(in crate::application) fn tell_of_approvals(&mut self) {
        let told = &self.system.alerts.approvals;
        let is_new = |card: &&PendingApproval| !told.contains(&card.request);
        let waiting: Vec<_> = self.approvals.view().pending.iter().filter(is_new).cloned().collect();
        // While a decision is on its way the desk is its own: the next look sees what is left.
        if waiting.is_empty() || self.kernel.lanes.decision.pending() > 0 {
            return;
        }
        // Those the user answered before wait for nobody.
        let clock = Arc::clone(&self.kernel.clock);
        let answered: BTreeSet<_> =
            self.approvals.lock().answered_before(clock.as_ref()).map(|(target, _)| target.request).collect();
        let server = &self.server;
        self.system.alerts.approvals.retain(|request| !server.is_settled(request));
        for card in waiting.into_iter().filter(|card| !answered.contains(&card.request)) {
            self.system.alerts.approvals.insert(card.request.clone());
            let folder = self.conversation.snapshot().chat_folder(&card.session).cloned();
            let notice = Notice {
                id: card.request.as_str().to_owned(),
                title: self.said(Message::AlertWaits),
                body: self.said(asks_to(&card.facts.action)),
                group: Some(card.session.as_str().to_owned()),
                sound: false,
                target: NotificationTarget::Chat { session: card.session, folder },
            };
            self.tell_user(Alert { kind: AlertKind::Permissions, notice, is_always_shown: false });
        }
    }

    /// Tells of the jobs of the cloud that ended since the last look. One the user stopped is none of them.
    pub(in crate::application) fn tell_of_jobs(&mut self) {
        let Some(jobs) = self.cloud.host().read() else { return };
        let ended = jobs.activity(self.account.epoch()).into_iter().filter_map(|run| {
            let succeeded = match run.phase {
                RunPhase::Job(JobPhase::Completed) => true,
                RunPhase::Job(JobPhase::Failed) => false,
                _ => return None,
            };
            // What a tool waits for itself is told of with the answer it is for.
            (run.tool == FirstPartyCloudTool::Dispatch).then_some((run.job?, run.kind, succeeded))
        });
        let ended: Vec<_> = ended.collect();
        let named = ended.iter().map(|(job, ..)| job.clone()).collect();
        let told = std::mem::replace(&mut self.system.alerts.jobs, named);
        for (job, kind, succeeded) in ended.into_iter().filter(|(job, ..)| !told.contains(job)) {
            let notice = Notice {
                id: job.as_str().to_owned(),
                title: self.said(if succeeded { Message::AlertJobDone } else { Message::AlertJobFailed }),
                body: self.said(kind_name(kind.as_deref())),
                group: None,
                sound: false,
                target: NotificationTarget::Page(NotificationPage::Customization),
            };
            self.tell_user(Alert::of_work(notice, succeeded));
        }
    }

    /// The chats were copied to `copy`.
    pub(super) fn chats_backed_up(&mut self, copy: &Path) {
        let notice = Notice {
            id: String::from("chats-backed-up"),
            title: self.said(Message::ChatsBackedUp),
            body: copy.display().to_string(),
            group: None,
            sound: false,
            target: NotificationTarget::Page(NotificationPage::Settings),
        };
        self.tell_user(Alert::of_work(notice, true));
    }
}

impl DesktopHost {
    /// Has `notices` tell the user of what happens while they look elsewhere.
    pub fn notify_by(&self, notices: Notices) {
        self.core.borrow_mut().system.alerts.notices = Some(notices);
    }

    /// Has `player` play the sounds the user chose.
    pub fn connect_sounds(&self, player: Arc<dyn SoundPort>) {
        self.core.borrow_mut().system.alerts.sounds = Some(player);
    }

    /// Tells the user of `alert`, as far as they want that.
    pub fn tell(&self, alert: Alert) {
        self.core.borrow_mut().tell_user(alert);
    }

    /// `window` came in front of everything else on the screen, or is not there any more.
    pub(crate) fn window_in_front(&self, window: WindowId, is_in_front: bool) {
        if let Some(part) = self.core.borrow_mut().own::<SystemScope>().window(window) {
            part.is_in_front = is_in_front;
        }
    }
}
