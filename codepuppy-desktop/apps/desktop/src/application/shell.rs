//! What a window keeps of its frame: how the user arranged the sidebar, which is kept between runs, what is
//! open in it, the dialog above the page and the chats it was in before. The chats themselves are the session
//! domain's, and where a chat opens is [`HostCore::enter_chat`]'s.

use codepuppy_automation::LocalZone;
use codepuppy_contracts::primitives::UtcTimestamp;
use codepuppy_storage::AppStateFileStore;
use codepuppy_ui::Columns;
use codepuppy_ui::components::Toast;
use codepuppy_workspace::LayoutChange::{self, ResizeSidebar};
use codepuppy_workspace::{InterfaceLanguage, SidebarLayoutV1, ZoomStep};

use super::*;
use crate::bindings::activity::Activity;
use crate::bindings::dialog::{ChatDialog, ChatQuestion};
use crate::bindings::sidebar::{CHATS_SHOWN, chat_key};
use crate::bindings::status::done;
use crate::navigation::{Trail, TrailStep};
use crate::shell::SystemAsk;

/// How long the clock on the wall is taken to be the one that was asked for.
const ZONE_FOR_NANOS: u64 = 30 * 60 * 1_000_000_000;
const MINUTE_MS: i64 = 60_000;

/// How the user arranged the windows.
pub(super) struct ShellScope {
    app_state: AppStateFileStore,
    layout: SidebarLayoutV1,
    /// It was read how they were arranged the last time.
    is_known: bool,
    is_reading: bool,
    /// Changes no lane took yet, or that were made before the stored arrangement was read.
    unwritten: Vec<LayoutChange>,
    is_writing: bool,
    /// The clock on the wall, and when the system was asked for it.
    zone: LocalZone,
    zone_asked: Option<MonotonicInstant>,
    /// The minute the ages of the chats were last drawn in.
    minute: i64,
    /// What the title bar says goes on in the background.
    goes_on: Vec<Activity>,
}

/// Where a chat is, or a new one.
type Stop = (CanonicalDirectory, Option<SessionId>);

/// What one window has open in its frame.
#[derive(Default)]
pub(crate) struct ShellWindow {
    /// Projects the window shows every chat of.
    expanded: BTreeSet<CanonicalDirectory>,
    /// The chat whose row was brought into view as the window went to it.
    revealed: Option<SessionId>,
    dialog: Option<ChatDialog>,
    /// How many questions it asked in one.
    asked: u64,
    /// What the window says for a moment of something that ended, and since when.
    toast: Option<(Toast, MonotonicInstant)>,
    /// Where the window was before it went to the settings.
    before_settings: Option<Surface>,
    /// The chats it was in.
    trail: Trail<Stop>,
    /// The chat it went to last that the engine does not have.
    missing: Option<SessionId>,
}

impl WindowPart for ShellWindow {
    /// The questions are counted on: an answer to one that is gone is for none that comes.
    fn forget(&mut self) -> Self {
        let kept = Self { asked: self.asked, ..Self::default() };
        std::mem::replace(self, kept)
    }

    /// What a dialog had asked of the engine went on without it.
    fn take_back(&mut self, left: Self, _: bool) {
        self.expanded.extend(left.expanded);
        self.revealed = self.revealed.take().or(left.revealed);
        self.dialog = self.dialog.take().or(left.dialog.filter(|dialog| !dialog.is_busy));
        self.toast = self.toast.take().or(left.toast);
        self.before_settings = self.before_settings.or(left.before_settings);
        // Where the window is now is taken up from there with the next look at it.
        self.trail = left.trail;
        self.missing = self.missing.take().or(left.missing);
    }
}

impl ShellWindow {
    pub(crate) const fn expanded(&self) -> &BTreeSet<CanonicalDirectory> {
        &self.expanded
    }

    pub(crate) const fn dialog(&self) -> Option<&ChatDialog> {
        self.dialog.as_ref()
    }

    /// Whether the engine does not have the chat `session` the window went to.
    pub(crate) fn misses(&self, session: Option<&SessionId>) -> bool {
        self.missing.is_some() && self.missing.as_ref() == session
    }

    pub(crate) fn toast(&self) -> Option<&Toast> {
        self.toast.as_ref().map(|(toast, _)| toast)
    }

    /// What is typed in the dialog, while it can be typed in.
    pub(crate) fn typed_name(&self) -> Option<&str> {
        self.dialog.as_ref().filter(|dialog| !dialog.is_busy)?.name()
    }
}

/// What came of something that was asked of the engine for the sidebar.
pub(super) enum ShellEffect {
    Renamed {
        session: SessionId,
        name: String,
    },
    /// The chat was deleted from the sidebar of a window.
    Deleted(WindowId, SessionId),
    /// The text of a chat for the clipboard.
    Copy {
        window: WindowId,
        text: String,
    },
    /// The stored arrangement was read: the windows are as wide as they were, and speak the language that was picked.
    Arranged(Option<InterfaceLanguage>),
    /// A window says beside its page that something went well.
    Say(WindowId, Message),
}

impl ShellScope {
    /// What goes on in the background, as the title bar says it.
    pub(super) fn goes_on(&self) -> &[Activity] {
        &self.goes_on
    }

    /// `now` goes on. Returns whether that is news.
    pub(super) fn says_goes_on(&mut self, now: Vec<Activity>) -> bool {
        let is_news = self.goes_on != now;
        self.goes_on = now;
        is_news
    }

    pub(super) fn start(app_state: AppStateFileStore) -> Self {
        Self {
            app_state,
            layout: SidebarLayoutV1::default(),
            is_known: false,
            is_reading: false,
            unwritten: Vec::new(),
            is_writing: false,
            zone: LocalZone::default(),
            zone_asked: None,
            minute: 0,
            goes_on: Vec::new(),
        }
    }

    pub(super) const fn layout(&self) -> &SidebarLayoutV1 {
        &self.layout
    }

    /// The clock on the wall.
    pub(super) const fn zone(&self) -> &LocalZone {
        &self.zone
    }

    /// How many minutes the clock on the wall is ahead of UTC at `at`: in summer an hour more than in winter.
    pub(super) fn offset_at(&self, at: UtcTimestamp) -> i16 {
        self.zone.offset_minutes(at)
    }

    /// Takes in what is stored, with what was changed since it was asked for.
    fn arranged(&mut self, stored: SidebarLayoutV1) {
        (self.layout, self.is_known, self.is_reading) = (stored, true, false);
        for change in &self.unwritten {
            self.layout.change(change.clone());
        }
    }

    /// The data root was emptied.
    fn cleared(&mut self) {
        self.layout = SidebarLayoutV1::default();
        self.unwritten.clear();
    }
}

/// Makes the sidebar in `columns` what the user left of it.
pub(super) fn arrange_columns(layout: &SidebarLayoutV1, columns: &mut Columns) {
    columns.arrange_sidebar(layout.is_closed, layout.width.map(f32::from));
}

impl DesktopHost {
    /// How large every window is drawn: 1 is as it was made.
    pub(crate) fn zoom(&self) -> f32 {
        f32::from(self.core.borrow().shell.layout.zoom_percent()) / 100.0
    }

    /// The clipboard took what was said in a chat, or not.
    pub(crate) fn chat_copied(&self, window: WindowId, is_copied: bool) {
        let mut core = self.core.borrow_mut();
        if is_copied {
            core.say_done(window, Message::ShellCopied);
        } else {
            core.windows.tell(window, HostError::OperationRefused(Message::ShellCopyFailed));
        }
    }
}

impl HostCore {
    /// Does what `effect` names.
    pub(super) fn shell_effect(&mut self, effect: ShellEffect) -> Result<(), HostError> {
        match effect {
            ShellEffect::Renamed { session, name } => self.chat_renamed(session, name),
            ShellEffect::Deleted(window, session) => {
                self.chat_gone(session, true);
                // The row that had the focus is gone with it.
                self.windows.ask_system(window, SystemAsk::Focus(feature_conversation::COMPOSER));
            }
            ShellEffect::Copy { window, text } => {
                self.windows.ask_system(window, SystemAsk::Copy { text, is_chat: true })
            }
            ShellEffect::Say(window, message) => self.say_done(window, message),
            ShellEffect::Arranged(language) => {
                self.language_read(language);
                for state in self.windows.values_mut() {
                    arrange_columns(&self.shell.layout, &mut state.columns);
                }
                self.kernel.redraw();
            }
        }
        Ok(())
    }

    /// The data root was emptied, and with it how the windows were arranged and the chats they were in.
    pub(super) fn arrangement_cleared(&mut self) {
        self.shell.cleared();
        self.trails_begin_here();
        self.shell_effect(ShellEffect::Arranged(None)).ok();
    }

    /// No window has a way back or forward any more: it begins where each is.
    pub(super) fn trails_begin_here(&mut self) {
        for window in self.windows.ids() {
            if let Some(part) = self.own::<ShellScope>().window(window) {
                part.trail = Trail::default();
            }
        }
    }

    /// Nothing of the data root was removed after all: the windows are arranged as it still has it.
    pub(super) fn arrangement_returned(&mut self) {
        self.shell.is_known = false;
        // The next poll tries again when there is no room for it.
        self.read_arrangement().ok();
    }

    /// Arranges the sidebar of every window anew and keeps that for the next start.
    pub(super) fn arrange(&mut self, change: LayoutChange) {
        self.shell.layout.change(change.clone());
        if matches!((&change, self.shell.unwritten.last()), (ResizeSidebar(_), Some(ResizeSidebar(_)))) {
            // The edge is still being dragged.
            self.shell.unwritten.pop();
        }
        self.shell.unwritten.push(change);
        self.write_arrangement();
        self.kernel.redraw();
    }

    /// Draws every window one step larger or smaller.
    pub(super) fn zoom(&mut self, step: ZoomStep) {
        let percent = self.shell.layout.zoomed(step);
        if percent != self.shell.layout.zoom_percent() {
            self.arrange(LayoutChange::Zoom(percent));
        }
    }

    /// Where the chat of `window` is.
    fn stop_of(&self, window: WindowId) -> Option<Stop> {
        let chat = self.windows.get(&window)?.chat.as_ref()?;
        Some((chat.directory.clone(), chat.session.clone()))
    }

    /// Keeps where `window` is.
    fn follow_trail(&mut self, window: WindowId) {
        let Some(here) = self.stop_of(window) else { return };
        if let Some(part) = self.own::<ShellScope>().window(window) {
            part.trail.follow(here);
        }
    }

    /// The chat `window` was in before the one it is in, or after it.
    pub(super) fn stop_beside(&mut self, window: WindowId, step: TrailStep) -> Option<Stop> {
        self.follow_trail(window);
        self.own::<ShellScope>().window(window)?.trail.step(step)
    }

    /// The chat `window` is in became `session` without anybody going there: a new chat has begun, or the one
    /// it showed was deleted. The way back leads past that.
    pub(super) fn chat_becomes(&mut self, window: WindowId, session: Option<SessionId>) {
        self.follow_trail(window);
        if let Some(chat) = self.windows.get_mut(&window).and_then(|state| state.chat.as_mut()) {
            chat.session = session;
        }
        let Some(here) = self.stop_of(window) else { return };
        if let Some(part) = self.own::<ShellScope>().window(window) {
            part.trail.stay(here);
        }
    }

    /// The engine has the chat `session` that `window` went to, or does not.
    pub(super) fn chat_is_there(&mut self, window: WindowId, session: &SessionId, is_there: bool) {
        let mut own = self.own::<ShellScope>();
        let Some(part) = own.window(window) else { return };
        if part.misses(Some(session)) == is_there {
            part.missing = (!is_there).then(|| session.clone());
            self.windows.redraw(window);
        }
    }

    /// Hands the changes of the arrangement to the lane that writes them; what it does not take is offered
    /// again on the next poll. A failed write stays silent and is deferred inside [`AppStateFileStore`] until the
    /// next successful save.
    fn write_arrangement(&mut self) {
        let is_due = self.shell.is_known && !self.shell.is_writing && !self.shell.unwritten.is_empty();
        if !is_due {
            return;
        }
        let (store, changes) = (self.shell.app_state.clone(), self.shell.unwritten.clone());
        let write = move || -> Settle<ShellScope> {
            let commands: Vec<_> = changes.into_iter().map(AppStateCommand::ChangeSidebar).collect();
            store.update_many_or_defer(&commands).ok();
            Box::new(|own, _, _| {
                own.is_writing = false;
                None
            })
        };
        let write = Job::on(LaneName::Host, write)
            .within(&[])
            .lost_untold()
            .draws_what_it_says()
            .if_lost(|own, _, _| own.is_writing = false)
            .by_itself();
        if self.submit(write).is_ok() {
            self.shell.unwritten.clear();
            self.shell.is_writing = true;
        }
    }

    /// Reads how the windows were arranged, once.
    pub(super) fn read_arrangement(&mut self) -> Result<(), TaskSubmitError> {
        if self.shell.is_known || self.shell.is_reading {
            return Ok(());
        }
        let store = self.shell.app_state.clone();
        let read = move || -> Settle<ShellScope> {
            // One that cannot be read is the first one, and stays as it is on the disk.
            let stored = store.read().map(|document| document.state()).unwrap_or_default();
            Box::new(move |own, _, effects| {
                own.arranged(stored.sidebar);
                effects.look_again(ShellEffect::Arranged(stored.language));
                None
            })
        };
        let read = Job::on(LaneName::Host, read).within(&[]).lost_untold();
        let read = read.if_lost(|own, _, _| own.is_reading = false);
        self.queue(read)?;
        self.shell.is_reading = true;
        Ok(())
    }

    /// What the frame of every window needs from time to time. Returns whether a window looks different now.
    pub(super) fn follow_shell(&mut self) -> bool {
        if self.kernel.timeline.elapsed_nanos(StartupMilestone::FirstFrame).is_some() {
            // The next poll tries again when there is no room for it.
            self.read_arrangement().ok();
            self.read_zone();
        }
        self.write_arrangement();
        for window in self.windows.ids() {
            self.follow_trail(window);
            self.reveal_chat(window);
            self.take_toast_away(window);
        }
        let minute = self.kernel.clock.now_utc().epoch_millis().div_euclid(MINUTE_MS);
        if minute == std::mem::replace(&mut self.shell.minute, minute) {
            return false;
        }
        // The chats are a minute older.
        for window in self.windows.ids() {
            self.windows.redraw(window);
        }
        true
    }

    /// Asks off the frame for the clock on the wall, now and then: the user travels.
    fn read_zone(&mut self) {
        let now = self.kernel.clock.monotonic();
        let is_new = |asked: MonotonicInstant| now.nanos().saturating_sub(asked.nanos()) < ZONE_FOR_NANOS;
        if self.shell.zone_asked.is_some_and(is_new) {
            return;
        }
        let clock = Arc::clone(&self.kernel.clock);
        let ask = move || -> Settle<ShellScope> {
            let zone = LocalZone::read(clock.as_ref());
            Box::new(move |own, _, _| {
                own.zone = zone;
                None
            })
        };
        if self.submit(Job::on(LaneName::Files, ask).within(&[]).lost_untold()).is_ok() {
            self.shell.zone_asked = Some(now);
        }
    }

    /// Brings the row of the chat `window` went to into view, once: its project unfolds, and shows every chat
    /// when it is not among the first. What the user folds afterwards stays folded.
    fn reveal_chat(&mut self, window: WindowId) {
        let shown = self.chat_session(window);
        let Some(part) = self.own::<ShellScope>().window(window).map(|part| part.revealed.clone()) else { return };
        if part == shown {
            return;
        }
        let place = shown.as_ref().and_then(|chat| self.conversation.snapshot().place_of_chat(chat));
        let place = place.map(|(folder, at)| (folder.clone(), at));
        if shown.is_some() && place.is_none() {
            // The list does not have it yet.
            return;
        }
        if let Some(part) = self.own::<ShellScope>().window(window) {
            part.revealed.clone_from(&shown);
            if let Some((folder, _)) = place.as_ref().filter(|(_, at)| *at >= CHATS_SHOWN) {
                part.expanded.insert(folder.clone());
            }
        }
        let Some((chat, (folder, _))) = shown.zip(place) else { return };
        if self.shell.layout.folded_projects.contains(&folder) {
            self.arrange(LayoutChange::FoldProject { folder, is_folded: false });
        }
        self.windows.ask_system(window, SystemAsk::Reveal(chat_key(&chat)));
        self.windows.redraw(window);
    }

    /// `window` goes to `surface`: the way back from the settings leads to where it was.
    pub(super) fn keep_way_back(&mut self, window: WindowId, surface: Surface) {
        let Some(before) = self.windows.get(&window).map(|state| state.summary.surface) else { return };
        if surface.mode() == SurfaceMode::Settings
            && before.mode() != SurfaceMode::Settings
            && let Some(part) = self.own::<ShellScope>().window(window)
        {
            part.before_settings = Some(before);
        }
    }

    /// Where `window` was before it went to the settings.
    pub(super) fn before_settings(&self, window: WindowId) -> Surface {
        let part = self.windows.get(&window).and_then(|state| state.parts.shell().before_settings);
        part.unwrap_or(Surface::Conversation)
    }

    /// Changes what the frame of `window` has open.
    pub(super) fn change_frame(
        &mut self,
        window: WindowId,
        change: impl FnOnce(&mut ShellWindow),
    ) -> Result<(), HostError> {
        change(self.own::<ShellScope>().window(window).ok_or(HostError::UnknownWindow)?);
        self.windows.redraw(window);
        Ok(())
    }

    /// `window` says for a moment that `what` went well.
    pub(super) fn say_done(&mut self, window: WindowId, what: Message) {
        self.say(window, done(what));
    }

    /// `window` says `toast` for a moment.
    pub(super) fn say(&mut self, window: WindowId, toast: Toast) {
        let now = self.kernel.clock.monotonic();
        self.change_frame(window, |part| part.toast = Some((toast, now))).ok();
    }

    /// What `window` says for a moment leaves by itself.
    fn take_toast_away(&mut self, window: WindowId) {
        let Some((toast, since)) = self.windows.get(&window).and_then(|state| state.parts.shell().toast.as_ref())
        else {
            return;
        };
        let shown_for = self.kernel.clock.monotonic().nanos().saturating_sub(since.nanos());
        if toast.seconds().is_some_and(|seconds| shown_for >= u64::from(seconds) * 1_000_000_000) {
            self.change_frame(window, |part| part.toast = None).ok();
        }
    }

    pub(super) fn show_all_chats(&mut self, window: WindowId, folder: CanonicalDirectory) -> Result<(), HostError> {
        self.change_frame(window, |part| part.expanded.extend([folder]))
    }

    /// Asks in `window` what the chat `session` is to be called.
    pub(super) fn ask_for_name(&mut self, window: WindowId, session: SessionId) -> Result<(), HostError> {
        let name = self.conversation.snapshot().chat_name(&session).unwrap_or_default();
        self.change_frame(window, |part| part.ask(session, ChatQuestion::Rename(name)))
    }

    /// Asks in `window` whether the chat `session` is to be deleted.
    pub(super) fn ask_to_delete(&mut self, window: WindowId, session: SessionId) -> Result<(), HostError> {
        let name = self.conversation.snapshot().chat_name(&session);
        self.change_frame(window, |part| part.ask(session, ChatQuestion::Delete(name)))
    }

    /// Types `name` in the dialog of `window`.
    pub(super) fn type_chat_name(&mut self, window: WindowId, name: String) {
        if let Some(dialog) = self.own::<ShellScope>().window(window).and_then(|part| part.dialog.as_mut()) {
            dialog.type_name(name);
        }
    }

    /// Closes the dialog of `window`. What was asked of the engine goes on.
    pub(super) fn leave_dialog(&mut self, window: WindowId) -> Result<(), HostError> {
        self.change_frame(window, |part| part.dialog = None)
    }

    /// Does what the dialog of `window` asks about. It closes once that is done, and says when it is not.
    pub(super) fn answer_dialog(&mut self, window: WindowId) -> Result<(), HostError> {
        let Some(asked) = self.windows.get(&window).and_then(|state| state.parts.shell().dialog.clone()) else {
            return Ok(());
        };
        let Some(control) = asked.control() else { return Ok(()) };
        let engine: Option<Arc<dyn EngineControlPort>> = match (self.server.engine(), self.server.control()) {
            (Some(engine), _) => Some(Arc::clone(engine) as Arc<dyn EngineControlPort>),
            (None, control) => control.cloned(),
        };
        let Some(engine) = engine else {
            return self.change_frame(window, |part| part.dialog_ended(asked.number, false));
        };
        let (session, asked) = (asked.session.clone(), asked.number);
        let work = move || -> Settle<ShellScope> {
            let done = engine.control(&control);
            Box::new(move |own, _, effects| {
                // The chat is gone also when the engine did not have it any more.
                let is_done = done.is_ok();
                if let Some(part) = own.window(window) {
                    part.dialog_ended(asked, is_done);
                }
                if is_done {
                    effects.look_again(match control {
                        EngineControl::Rename { name, .. } => ShellEffect::Renamed { session, name },
                        _ => ShellEffect::Deleted(window, session),
                    });
                }
                None
            })
        };
        let work = Job::on(LaneName::Engine, work).asked_in(window).lost_untold().if_lost(move |own, _, _| {
            if let Some(part) = own.window(window) {
                part.dialog_ended(asked, false);
            }
        });
        let queued = self.submit(work).is_ok();
        self.change_frame(window, |part| {
            if let Some(dialog) = part.dialog.as_mut() {
                (dialog.is_busy, dialog.has_failed) = (queued, !queued);
            }
        })
    }

    /// Puts what was said in the chat `session` on the clipboard, as the engine keeps it.
    pub(super) fn copy_chat(&mut self, window: WindowId, session: SessionId) -> Result<(), HostError> {
        let unread = || HostError::OperationRefused(Message::ShellCopyUnread);
        let Some(engine) = self.server.engine().cloned() else { return Err(unread()) };
        let locale = self.windows.get(&window).map(|state| state.summary.locale).unwrap_or_default();
        let catalog = codepuppy_ui::I18nCatalog::new(locale);
        let (user, assistant) = (catalog.text(Message::ShellSaidByUser), catalog.text(Message::ShellSaidByAssistant));
        let work = move || -> Settle<ShellScope> {
            let said = engine.history_of(&session).ok().and_then(|history| history.said(user, assistant));
            Box::new(move |_, _, effects| match said {
                Some(text) => {
                    effects.settle(ShellEffect::Copy { window, text });
                    None
                }
                None => Some(unread()),
            })
        };
        Ok(self.submit(Job::on(LaneName::Engine, work).asked_in(window))?)
    }
}

impl ShellWindow {
    fn ask(&mut self, session: SessionId, question: ChatQuestion) {
        self.asked += 1;
        self.dialog = Some(ChatDialog::new(self.asked, session, question));
    }

    /// What the question `asked` was about is done, or not: another that was asked since stays.
    fn dialog_ended(&mut self, asked: u64, is_done: bool) {
        let Some(dialog) = self.dialog.as_mut().filter(|dialog| dialog.number == asked) else { return };
        (dialog.is_busy, dialog.has_failed) = (false, !is_done);
        if is_done {
            self.dialog = None;
        }
    }
}
