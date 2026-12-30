//! What tells the user of something while they look elsewhere: an answer that is there or went wrong, an
//! approval that waits, what became of an automation or of a job of the cloud, a copy of the chats. This is the
//! one place that knows what the user looks at; whether a notice is shown and which sound is heard is the
//! settings' to say ([`AlertKind::told`]), and whoever has something to tell says only what happened.
//!
//! A notice about a chat is left out only in front of a window that has it, as in the released client. What happens
//! without a chat is always told: an automation has a switch of its own, and a job of the cloud and a copy of the
//! chats have none.

use std::path::Path;

use codepuppy_cloud::{FirstPartyCloudTool, JobPhase, RunPhase};
use codepuppy_contracts::entities::CloudJobId;
use codepuppy_permissions::fingerprint::ApprovalAction;
use codepuppy_platform::system::notifications::{Notice, NotificationPage, NotificationTarget};
use codepuppy_platform::system::sounds::SoundPort;
use codepuppy_session::ChatWaits;
use codepuppy_session::timeline::{ExecutionStatus, PartContent};
use feature_settings::{AlertKind, Told};

use super::*;
use crate::bindings::cloud_task::kind_name;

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
    /// What the user is still to be told: no lane took it. Of one notice the newest.
    untold: VecDeque<Alert>,
}

impl SystemScope {
    pub(in crate::application) const fn notices(&self) -> Option<&Notices> {
        self.alerts.notices.as_ref()
    }

    /// What plays the sounds of the application, where something does.
    pub(in crate::application) fn sounds(&self) -> Option<Arc<dyn SoundPort>> {
        self.alerts.sounds.clone()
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

    /// Tells the user of `alert`, as far as they want that: now, or at a later look when the lane has no place for it.
    /// Returns whether there is anything to tell them by.
    pub(in crate::application) fn tell_user(&mut self, alert: Alert) -> bool {
        let alerts = &mut self.system.alerts;
        if alerts.notices.is_none() && alerts.sounds.is_none() {
            return false;
        }
        alerts.untold.retain(|other| other.notice.id != alert.notice.id);
        alerts.untold.push_back(alert);
        self.tell_untold();
        true
    }

    /// Tells the user of what no lane took before. An approval that waits for nobody by now is none of it. Returns
    /// whether there was anything.
    pub(in crate::application) fn tell_again(&mut self) -> bool {
        let waiting = &self.approvals.view().pending;
        let waits = |id: &str| waiting.iter().any(|card| card.request.as_str() == id);
        let untold = &mut self.system.alerts.untold;
        untold.retain(|alert| alert.kind != AlertKind::Permissions || waits(&alert.notice.id));
        let is_any = !untold.is_empty();
        self.tell_untold();
        is_any
    }

    fn tell_untold(&mut self) {
        while let Some(alert) = self.system.alerts.untold.pop_front() {
            if self.submit(self.telling(alert.clone())).is_err() {
                return self.system.alerts.untold.push_front(alert);
            }
        }
    }

    /// Has the host lane tell of `alert`. It reloads `settings.json` before deciding so external edits take effect even
    /// when no window has focus.
    fn telling(&self, alert: Alert) -> Job<SystemScope> {
        let Alert { kind, mut notice, is_always_shown } = alert;
        let sounds = self.system.alerts.sounds.clone();
        let notices = self.system.alerts.notices.clone();
        let is_seen = match kind {
            AlertKind::Permissions => ApprovalRequestId::new(&notice.id)
                .ok()
                .map_or_else(|| self.is_seen(&notice.target), |request| self.is_approval_seen(&request)),
            _ => self.is_seen(&notice.target),
        };
        let settings = self.settings.store();
        let tell = move || -> Settle<SystemScope> {
            settings.reload().ok();
            let snapshot = settings.shared_snapshot();
            let ui = snapshot.ui.as_ref().map(|ui| &ui.value);
            let Told { sound, is_shown } = kind.told(ui, is_always_shown, is_seen);
            notice.sound = sound.is_some() && sounds.is_none();
            // It is only an addition: one that is not heard is no failure.
            if let (Some(player), Some(sound)) = (sounds, sound) {
                player.play(&sound).ok();
            }
            if is_shown && let Some(notices) = notices {
                notices.post(notice);
            }
            Box::new(|_, _, _| None)
        };
        Job::on(LaneName::Host, tell).within(&[])
    }

    /// Whether a focused window currently shows (or queues right behind its open card) the approval request `request`
    /// via [`crate::application::approvals::ApprovalsView::shown_in`].
    fn is_approval_seen(&self, request: &ApprovalRequestId) -> bool {
        let chats = self.conversation.snapshot();
        let approvals = self.approvals.view();
        self.windows.values().any(|state| {
            state.parts.system().is_in_front
                && approvals
                    .shown_in(chats, state)
                    .is_some_and(|shown| &shown.request == request || approvals.is_visible_in(chats, state, request))
        })
    }

    /// Whether the user looks at a window that has what `target` is about. Of what no window had any window may.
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

    /// The turn of the chat `session` ended by itself, or was cut off. A chat that works for another one, or for an
    /// automation, is none of those the user knows: whoever it works for has something to tell.
    pub(in crate::application) fn turn_over(&mut self, session: &SessionId) {
        let chats = self.conversation.snapshot();
        let Some(folder) = chats.own_chat_folder(session).cloned() else { return };
        // Its subagents go on, and wake it with what they found: the answer is not there yet.
        let goes_on = chats.helpers_at_work(session).next().is_some();
        let timeline = chats.timeline(session);
        let is_cut_off = timeline.is_some_and(|timeline| *timeline.status() == ExecutionStatus::CutOff);
        let last = timeline.and_then(|timeline| timeline.messages().last()).filter(|_| !is_cut_off);
        let failure = last.and_then(|message| {
            message.parts.iter().find_map(|part| match &part.content {
                PartContent::TurnError(error) => Some(error.message.clone()),
                _ => None,
            })
        });
        let answer = last.map(|message| message.id.clone());
        let failure = is_cut_off.then(|| self.said(Message::ConversationCutOff)).or(failure);
        let (kind, title) = match failure {
            Some(_) => (AlertKind::Errors, Message::AlertFailed),
            None if goes_on => return,
            None => (AlertKind::Agent, Message::AlertAnswered),
        };
        if let (AlertKind::Agent, Some(answer)) = (kind, answer) {
            self.chat_waits(session, ChatWaits::NextMessage, answer.as_str());
        }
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
        if waiting.is_empty() {
            return;
        }
        // Those the user answered before wait for nobody.
        let Some(desk) = self.desk_at_once() else { return };
        let clock = self.kernel.clock.as_ref();
        let answered: BTreeSet<_> = desk.answered_before(clock).map(|(target, _)| target.request).collect();
        drop(desk);
        let server = &self.server;
        self.system.alerts.approvals.retain(|request| !server.is_settled(request));
        for card in waiting.into_iter().filter(|card| !answered.contains(&card.request)) {
            self.system.alerts.approvals.insert(card.request.clone());
            if let Some(asks) = &card.asks {
                self.chat_waits(&card.session, ChatWaits::Permission(asks.clone()), card.request.as_str());
            }
            // What a subagent waits for is answered in the chat it works for.
            let chats = self.conversation.snapshot();
            let chat = chats.chat_of(&card.session).clone();
            let folder = chats.chat_folder(&chat).cloned();
            let notice = Notice {
                id: card.request.as_str().to_owned(),
                title: self.said(Message::AlertWaits),
                body: self.said(asks_to(&card.facts.action)),
                group: Some(chat.as_str().to_owned()),
                sound: false,
                target: NotificationTarget::Chat { session: chat, folder },
            };
            self.tell_user(Alert { kind: AlertKind::Permissions, notice, is_always_shown: false });
        }
    }

    /// Tells of the jobs of the cloud that ended since the last look. One the user stopped is none of them, and
    /// neither is one that had ended when the application started and whose files are still to come.
    pub(in crate::application) fn tell_of_jobs(&mut self) {
        let (Some(jobs), Some(account)) = (self.cloud.host().read(), self.cloud_account()) else { return };
        let ended = jobs.activity(&account).into_iter().filter_map(|run| {
            let succeeded = match run.phase {
                RunPhase::Job(JobPhase::Completed) => true,
                RunPhase::Job(JobPhase::Failed) => false,
                _ => return None,
            };
            // What a tool waits for itself is told of with the answer it is for.
            (run.tool == FirstPartyCloudTool::Dispatch).then_some((run.job?, run.kind, succeeded))
        });
        // Once each, also when its account left and is back.
        let told = &mut self.system.alerts.jobs;
        let mut is_news = |job: &CloudJobId| !jobs.ended_earlier(job) && told.insert(job.clone());
        let ended: Vec<_> = ended.filter(|(job, ..)| is_news(job)).collect();
        for (job, kind, succeeded) in ended {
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

    /// Has `player` play the sounds the user chose. Until then none can be tried.
    pub fn connect_sounds(&self, player: Arc<dyn SoundPort>) {
        let mut core = self.core.borrow_mut();
        core.system.alerts.sounds = Some(player);
        core.kernel.redraw();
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
