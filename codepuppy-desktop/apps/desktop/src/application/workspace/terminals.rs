//! The terminals of the workspace page (`TerminalLifetime`: each is a lease of the window that opened it).
//! Keys, pastes and what the input method commits go to the program at once. What it writes, and what the
//! user does with its screen, goes through the terminal lane in the order it came, one round at a time for
//! each terminal: a frame never waits for a screen that is being drawn, however much a program writes.

use std::time::Instant;

use codepuppy_ui::{HeldKeys, TerminalAct};
use codepuppy_workspace::{
    DEFAULT_TERMINAL_SIZE, FlushOutcome, InputVerdict, PointerOutcome, ResizeStep, TerminalBuffer, TerminalImeAction,
    TerminalImeEvent, TerminalInstance, TerminalKey, TerminalKeyAction, TerminalMods, TerminalPointerInput,
    TerminalScreenAct, TerminalScreenAsk, TerminalSize, TerminalUserInput, WriteStep, classify_key,
    merge_usable_terminals, next_terminal_after_close, poll_order,
};
use feature_workspace::{TERMINAL_SCREEN_KEY, TerminalPane, TerminalTabView};

use super::*;
use crate::application::use_cases::HostEffect;
use crate::shell::SystemAsk;
use crate::windows::TextOwner;

const ROOM_WITHIN: Duration = Duration::from_secs(1);
const ROUND: Duration = Duration::from_millis(10);

const fn to_terminal_size(size: PtySize) -> TerminalSize {
    TerminalSize { columns: size.columns, rows: size.rows }
}

const fn to_pty_size(size: TerminalSize) -> PtySize {
    PtySize { columns: size.columns, rows: size.rows }
}

const fn mods_of(held: HeldKeys) -> TerminalMods {
    TerminalMods { shift: held.shift, alt: held.alt, ctrl: held.ctrl }
}

/// The sole place in the host that writes bytes to a terminal's PTY.
fn write_with(pty: Option<&dyn PtySupervisor>, session: PtySessionHandle) -> impl FnMut(&[u8]) -> WriteStep + '_ {
    move |chunk| match pty {
        None => WriteStep::NotNow,
        Some(pty) => match pty.write(session, chunk) {
            Ok(()) => WriteStep::Taken,
            Err(PtyError::UnknownSession) => WriteStep::Ended,
            Err(PtyError::Io(kind)) => WriteStep::from_io_error(kind),
            Err(PtyError::Spawn(_)) => WriteStep::NotNow,
        },
    }
}

/// One terminal's domain state paired with its workspace, platform handle, screen buffer, and pending start.
pub(super) struct Terminal {
    pub(super) instance: TerminalInstance,
    workspace: WorkspaceId,
    session: PtySessionHandle,
    buffer: TerminalBuffer,
    start: Option<Start>,
}

struct Start {
    spec: PtySessionSpec,
    since: Instant,
}

type PreparedStart = (WindowId, WorkspaceId, ResourceLease, PtySessionSpec, Arc<dyn PtySupervisor>);

/// One round of the terminal lane: one domain-approved resize attempt, queued screen acts, and output.
struct Round {
    buffer: TerminalBuffer,
    pty: Arc<dyn PtySupervisor>,
    lease: ResourceLease,
    session: PtySessionHandle,
    size: Option<TerminalSize>,
    acts: Vec<TerminalScreenAct>,
    output: Vec<PtyOutputChunk>,
}

type RoundDone = (Vec<(WindowId, TerminalScreenAsk)>, Option<(TerminalSize, ResizeStep)>, Vec<u8>);

impl Round {
    fn run(self) -> RoundDone {
        let Self { buffer, pty, lease, session, size, acts, output } = self;
        let resize = size.map(|target| {
            let step = match pty.resize(session, to_pty_size(target)) {
                Ok(()) => ResizeStep::Applied,
                Err(PtyError::UnknownSession) => ResizeStep::Unsupported,
                Err(PtyError::Io(kind)) => ResizeStep::from_io_error(kind),
                Err(PtyError::Spawn(_)) => ResizeStep::Refused,
            };
            (target, step)
        });
        let until = Instant::now() + ROUND;
        let chunks = |v: Vec<PtyOutputChunk>| v.into_iter().map(|c| c.bytes).collect();
        let (asks, answers) = buffer.drain_round(
            lease.generation,
            acts,
            chunks(output),
            || Instant::now() < until,
            || chunks(pty.take_output(session).unwrap_or_default()),
        );
        (asks, resize, answers)
    }
}

fn translate_key<'a>(event: &'a KeyEvent, buf: &'a mut [u8; 4]) -> Option<(TerminalKey<'a>, bool)> {
    let key = match &event.key {
        Key::Text(typed) => return Some((TerminalKey::Text(typed), false)),
        Key::Command(letter) => return Some((TerminalKey::Text(letter.encode_utf8(buf)), true)),
        Key::Enter => TerminalKey::Enter,
        Key::Backspace => TerminalKey::Backspace,
        Key::Tab => TerminalKey::Tab,
        Key::Escape => TerminalKey::Escape,
        Key::Up => TerminalKey::Up,
        Key::Down => TerminalKey::Down,
        Key::Right => TerminalKey::Right,
        Key::Left => TerminalKey::Left,
        Key::Home => TerminalKey::Home,
        Key::End => TerminalKey::End,
        Key::PageUp => TerminalKey::PageUp,
        Key::PageDown => TerminalKey::PageDown,
        Key::Insert => TerminalKey::Insert,
        Key::Delete => TerminalKey::Delete,
        Key::Function(number) => TerminalKey::Function(*number),
        _ => return None,
    };
    Some((key, false))
}

impl WorkspaceScope {
    pub(in crate::application) fn has_running_terminals(&self) -> bool {
        self.terminals.values().any(|t| t.instance.is_running())
    }

    fn terminal_mut(&mut self, lease: &ResourceLease) -> Option<&mut Terminal> {
        self.terminals.get_mut(&lease.generation).filter(|t| t.instance.matches_lease(lease))
    }

    pub(super) fn terminals_of(&self, window: WindowId, workspace: &WorkspaceId) -> Vec<ResourceLease> {
        let live = self
            .terminals
            .values()
            .filter(|t| t.workspace == *workspace && t.instance.is_usable_by(window))
            .map(|t| t.instance.lease().clone());
        merge_usable_terminals(live, &self.service.snapshot().open, window, workspace)
    }

    pub(super) fn terminal_tabs(&self, leases: Vec<ResourceLease>) -> Vec<TerminalTabView> {
        leases
            .into_iter()
            .map(|lease| {
                let known = self.terminals.get(&lease.generation).filter(|t| t.instance.matches_lease(&lease));
                TerminalTabView {
                    title: known.map_or_else(|| String::from("Terminal"), |t| t.instance.title()),
                    running: known.is_some_and(|t| t.instance.is_running()),
                    ended: known.is_some_and(|t| t.instance.is_ended()),
                    lease,
                }
            })
            .collect()
    }

    pub(super) fn terminal_pane(&self, lease_id: LeaseId, has_focus: bool) -> Option<TerminalPane> {
        let known = self.terminals.values().rev().find(|t| t.instance.lease().lease_id == lease_id)?;
        let fenced = !known.instance.is_ended() && self.pty.as_ref().is_some_and(|pty| pty.is_fenced(known.session));
        Some(TerminalPane {
            view: known.buffer.shown().view,
            has_focus,
            shell: known.instance.shell().map(str::to_owned),
            fenced,
        })
    }

    pub(super) fn drop_terminals(&mut self, window: WindowId, workspace: Option<&WorkspaceId>) {
        self.terminals.retain(|_, t| {
            !(t.instance.owner_window() == Some(window) && workspace.is_none_or(|ws| t.workspace == *ws))
        });
    }

    fn selected_in(&self, view: &WorkspaceWindow, window: WindowId, workspace: &WorkspaceId) -> Option<ResourceLease> {
        let leases = self.terminals_of(window, workspace);
        let selected = workspace_binding::selected_terminal(view, leases.iter().map(|lease| lease.lease_id))?;
        leases.into_iter().rev().find(|lease| lease.lease_id == selected)
    }

    fn shown_terminal(&self, window: WindowId, state: &WindowState) -> Option<ResourceLease> {
        self.selected_in(&state.parts.workspace().view, window, &state.chat.as_ref()?.workspace)
    }

    fn focused_terminal(
        &self,
        window: WindowId,
        state: &WindowState,
        on_tab: bool,
        focused: Option<&str>,
    ) -> Option<ResourceLease> {
        (focused == Some(TERMINAL_SCREEN_KEY) && on_tab).then(|| self.shown_terminal(window, state)).flatten()
    }

    fn waiting_terminals(&self, due: impl Fn(&Terminal, &Start) -> bool) -> Vec<LeaseGeneration> {
        self.terminals.iter().filter(|(_, t)| t.start.as_ref().is_some_and(|s| due(t, s))).map(|(g, _)| *g).collect()
    }

    /// Releases a terminal and removes its tab (when closed by the user or when startup fails).
    fn release_terminal_once(&mut self, workspace: &WorkspaceId, lease: &ResourceLease) -> Result<(), HostError> {
        if let Some(t) = self.terminal_mut(lease)
            && t.instance.take_lease_for_release().is_none()
        {
            self.terminals.remove(&lease.generation);
            return Ok(());
        }
        self.release_terminal(workspace, lease)
    }

    fn prepare_start(&mut self, generation: LeaseGeneration, size: PtySize) -> Option<PreparedStart> {
        let has_pty = self.pty.is_some();
        let t = self.terminals.get_mut(&generation)?;
        let start = t.start.take()?;
        let started = t.instance.begin_start(to_terminal_size(size), has_pty);
        t.buffer.change(|screen| screen.resize(size.columns, size.rows));
        let window = t.instance.owner_window()?;
        started
            .and(self.pty.clone())
            .map(|pty| (window, t.workspace.clone(), t.instance.lease().clone(), start.spec, pty))
    }
}

impl Own<'_, WorkspaceScope> {
    fn redraw_terminal_owners(&mut self, lease: LeaseId) {
        for window in self.windows() {
            if self
                .chat(window)
                .map(|c| c.workspace.clone())
                .is_some_and(|ws| self.terminals_of(window, &ws).iter().any(|l| l.lease_id == lease))
            {
                self.redraw(window);
            }
        }
    }

    /// Releases the active PTY/workspace lease once on natural program exit while keeping the ended tab readable.
    fn end_terminal(&mut self, generation: LeaseGeneration, lease_id: LeaseId) {
        if let Some((workspace, lease)) = self
            .terminals
            .get_mut(&generation)
            .and_then(|t| Some((t.workspace.clone(), t.instance.take_lease_for_release()?)))
        {
            let _ = self.service.handle(WorkspaceCommand::ReleaseLease {
                workspace,
                lease: lease.lease_id,
                generation: lease.generation,
            });
            self.leases.release(lease.lease_id, lease.generation);
        }
        self.redraw_terminal_owners(lease_id);
    }

    fn settle_flush(&mut self, lease: &ResourceLease, outcome: FlushOutcome, effects: &mut Effects) -> bool {
        match outcome {
            FlushOutcome::Ready => true,
            FlushOutcome::UnknownWrite(who) => {
                if let Some(window) = who {
                    effects.settle(HostEffect::Tell { window, error: HostError::Interrupted });
                }
                true
            }
            FlushOutcome::SessionEnded => {
                self.end_terminal(lease.generation, lease.lease_id);
                false
            }
        }
    }

    fn create_terminal(
        &mut self,
        window: WindowId,
        chat: ChatSlot,
        lease: ResourceLease,
    ) -> Result<Option<PtySize>, HostError> {
        let others = self.terminals_of(window, &chat.workspace);
        self.service
            .handle(WorkspaceCommand::AcquireLease { workspace: chat.workspace.clone(), lease: lease.clone() })?;
        self.leases.record(chat.workspace.clone(), lease.clone());
        let buffer = self.service.terminal_buffer(lease.lease_id).unwrap_or_default();
        buffer.bind(lease.generation, DEFAULT_TERMINAL_SIZE);
        let (scope, part) = self.both(window).ok_or(HostError::UnknownWindow)?;
        (part.view.selected_terminal, part.view.tab) = (Some(lease.lease_id), WorkspaceTab::Terminal);
        let (room, spec) =
            (part.room, interactive_shell(&PathBuf::from(chat.directory.as_str()), to_pty_size(DEFAULT_TERMINAL_SIZE)));
        let taken = others.iter().filter_map(|o| scope.terminals.get(&o.generation)).map(|t| t.instance.number());
        let shell = spec.program.file_stem().map(|n| n.to_string_lossy().into_owned());
        scope.terminals.insert(
            lease.generation,
            Terminal {
                instance: TerminalInstance::new(lease.clone(), taken, shell),
                workspace: chat.workspace,
                session: PtySessionHandle::from(&lease),
                buffer,
                start: Some(Start { spec, since: Instant::now() }),
            },
        );
        Ok(room)
    }

    fn terminal_opened(
        &mut self,
        workspace: &WorkspaceId,
        lease: &ResourceLease,
        opened_size: TerminalSize,
        opened: Result<PtySessionHandle, DomainError>,
        effects: &mut Effects,
    ) -> Option<HostError> {
        let held = self.service.snapshot().open.iter().any(|open| open.terminals.contains(lease));
        match opened {
            Ok(session) => {
                let pty = self.pty.clone();
                let outcome = held.then(|| self.terminal_mut(lease)).flatten().and_then(|t| {
                    t.session = session;
                    t.instance.on_opened(lease.generation, opened_size, write_with(pty.as_deref(), session))
                });
                match outcome {
                    Some(flush) if self.settle_flush(lease, flush, effects) => {
                        effects.look_again(WorkspaceEffect::TerminalDrawn(lease.lease_id));
                    }
                    Some(_) => {}
                    None => {
                        pty.map(|p| p.release(session, TERMINAL_GRACE));
                    }
                }
                None
            }
            Err(error) if held => {
                self.redraw_terminal_owners(lease.lease_id);
                self.release_terminal_once(workspace, lease).ok();
                Some(error.into())
            }
            Err(_) => None,
        }
    }

    fn round_done(&mut self, lease: ResourceLease, (asks, resize, answers): RoundDone, effects: &mut Effects) {
        let pty = self.pty.clone();
        let Some(outcome) = self.terminals.get_mut(&lease.generation).and_then(|t| {
            t.instance.finish_round(lease.generation, resize, &answers, write_with(pty.as_deref(), t.session))
        }) else {
            return;
        };
        self.settle_flush(&lease, outcome.flush, effects);
        effects.look_again(WorkspaceEffect::TerminalDrawn(lease.lease_id));
        for (window, ask) in asks {
            let ask = match ask {
                TerminalScreenAsk::Copy(text) => SystemAsk::Copy { text, is_chat: false },
                TerminalScreenAsk::OpenLink(link) => SystemAsk::OpenLink(link),
            };
            effects.raise(HostEffect::AskSystem { window, ask });
        }
    }

    fn close_terminal(&mut self, window: WindowId, lease: &ResourceLease) -> Result<(), HostError> {
        let workspace = self.chat(window).ok_or(HostError::NoWorkspace)?.workspace.clone();
        let (scope, part) = self.both(window).ok_or(HostError::UnknownWindow)?;
        let usable = scope.terminals_of(window, &workspace);
        let selected = workspace_binding::selected_terminal(&part.view, usable.iter().map(|item| item.lease_id));
        if let Some(next) = next_terminal_after_close(&usable, lease, selected)? {
            part.view.selected_terminal = next;
        }
        self.release_terminal_once(&workspace, lease)
    }

    fn poll_sizes_and_input(&mut self) -> Vec<WindowId> {
        for window in self.windows() {
            if let Some(ws) = self.chat(window).map(|c| c.workspace.clone())
                && let Some((room, lease)) =
                    self.both(window).and_then(|(s, p)| Some((p.room?, s.selected_in(&p.view, window, &ws)?)))
                && let Some(t) = self.terminal_mut(&lease)
            {
                t.instance.want_size(to_terminal_size(room));
            }
        }
        let pty = self.pty.clone();
        let (mut ended, mut failed) = (Vec::new(), Vec::new());
        for (&gen_num, t) in &mut self.terminals {
            if t.instance.is_running() && t.instance.has_pending_input() {
                match t.instance.flush_input(write_with(pty.as_deref(), t.session)) {
                    FlushOutcome::Ready => {}
                    FlushOutcome::UnknownWrite(who) => failed.extend(who),
                    FlushOutcome::SessionEnded => ended.push((gen_num, t.instance.lease().lease_id)),
                }
            }
        }
        for (gen_num, lease_id) in ended {
            self.end_terminal(gen_num, lease_id);
        }
        failed
    }

    fn prepare_round(&mut self, generation: LeaseGeneration) -> Option<Round> {
        let pty = self.pty.clone()?;
        let (running, session, lease_id) = {
            let t = self.terminals.get(&generation).filter(|t| !t.instance.in_round())?;
            (t.instance.is_running(), t.session, t.instance.lease().lease_id)
        };
        let output = if running {
            pty.take_output(session).unwrap_or_else(|_| {
                self.end_terminal(generation, lease_id);
                Vec::new()
            })
        } else {
            Vec::new()
        };
        let t = self.terminals.get_mut(&generation)?;
        let (size, acts) = t.instance.take_round(pty.takes_size(t.session), !output.is_empty())?;
        Some(Round {
            buffer: t.buffer.clone(),
            pty,
            lease: t.instance.lease().clone(),
            session: t.session,
            size,
            acts,
            output,
        })
    }
}

impl HostCore {
    pub(super) fn terminal_drawn(&mut self, lease: LeaseId) {
        for window in self.windows.ids() {
            if self.rail_page(window) == Some(WorkspaceTab::Terminal)
                && self
                    .windows
                    .get(&window)
                    .and_then(|s| self.workspace.shown_terminal(window, s))
                    .is_some_and(|l| l.lease_id == lease)
            {
                self.windows.redraw(window);
            }
        }
    }

    pub(super) fn close_terminal(&mut self, window: WindowId, lease: &ResourceLease) -> Result<(), HostError> {
        self.own::<WorkspaceScope>().close_terminal(window, lease)
    }

    pub(in crate::application) fn typed_terminal(
        &self,
        window: WindowId,
        focused: Option<&str>,
    ) -> Option<ResourceLease> {
        let on_tab = self.rail_page(window) == Some(WorkspaceTab::Terminal);
        let lease = self.workspace.focused_terminal(window, self.windows.get(&window)?, on_tab, focused)?;
        let t = self.workspace.terminals.get(&lease.generation)?;
        (t.instance.matches_lease(&lease) && t.instance.accepts_typing()).then_some(lease)
    }

    pub(super) fn new_terminal(&mut self, window: WindowId) -> Result<(), HostError> {
        let chat = self.chat_of(window)?;
        let lease = ResourceLease {
            lease_id: self.kernel.ids.mint_lease_id(),
            owner: LeaseOwner::Window { id: window },
            generation: self.workspace.service.next_terminal_generation(),
        };
        let generation = lease.generation;
        let room = self.own::<WorkspaceScope>().create_terminal(window, chat, lease)?;
        self.windows.ask_system(window, SystemAsk::Focus(TERMINAL_SCREEN_KEY));
        room.map_or(Ok(()), |room| self.start_terminal(generation, room))
    }

    fn start_terminal(&mut self, generation: LeaseGeneration, size: PtySize) -> Result<(), HostError> {
        let Some((window, workspace, lease, spec, pty)) = self.workspace.prepare_start(generation, size) else {
            return Ok(());
        };
        let (unstarted, started, opened_size) =
            ((workspace.clone(), lease.clone()), (workspace.clone(), lease.clone()), to_terminal_size(size));
        let open = move || -> Settle<WorkspaceScope> {
            let ((workspace, lease), spec) = (started, PtySessionSpec { size, ..spec });
            let opened = pty.open(&lease, &spec).map_err(|error| terminal_not_started(&spec.working_dir, error));
            Box::new(move |own, _, effects| own.terminal_opened(&workspace, &lease, opened_size, opened, effects))
        };
        let open = Job::on(LaneName::Folder, open).asked_in(window).across_engine().draws_what_it_says().if_lost(
            move |own, _, _| {
                own.redraw_terminal_owners(unstarted.1.lease_id);
                own.release_terminal_once(&unstarted.0, &unstarted.1).ok();
            },
        );
        let submitted = self.submit(open);
        if submitted.is_err() {
            self.workspace.release_terminal_once(&workspace, &lease).ok();
        }
        Ok(submitted?)
    }

    pub(super) fn act_on_terminal(
        &mut self,
        window: WindowId,
        lease: &ResourceLease,
        act: TerminalAct,
    ) -> Result<(), HostError> {
        let workspace = self.chat_of(window)?.workspace;
        let pty = self.workspace.pty.clone();
        let t = self
            .workspace
            .terminal_mut(lease)
            .filter(|t| t.workspace == workspace && t.instance.is_usable_by(window))
            .ok_or(DomainError::UnknownLease)?;
        let input = match act {
            TerminalAct::Fits { columns, rows } => return self.fit_terminal(window, PtySize { columns, rows }),
            TerminalAct::Press { at, clicks, held } => {
                TerminalPointerInput::Press { at: at.point, row: at.row, clicks, mods: mods_of(held) }
            }
            TerminalAct::Drag { at, beyond, held } => {
                TerminalPointerInput::Drag { at: at.point, row: at.row, beyond, mods: mods_of(held) }
            }
            TerminalAct::Release { at, dragged, held } => TerminalPointerInput::Release {
                at: at.point,
                row: at.row,
                dragged,
                open_link: held.shift || held.ctrl || held.logo,
                mods: mods_of(held),
            },
            TerminalAct::SecondaryPress { at } => {
                TerminalPointerInput::SecondaryPress { column: at.point.column, row: at.row }
            }
            TerminalAct::Move { at } => TerminalPointerInput::Move { column: at.point.column, row: at.row },
            TerminalAct::Leave => TerminalPointerInput::Leave,
            TerminalAct::Wheel { at, lines, held } => {
                TerminalPointerInput::Wheel { column: at.point.column, row: at.row, lines, mods: mods_of(held) }
            }
        };
        let shown = t.buffer.shown();
        let PointerOutcome { verdict, has_screen_work } =
            t.instance.handle_pointer(window, &shown, input, pty.is_some(), write_with(pty.as_deref(), t.session));
        if matches!(verdict, Some(InputVerdict::Ended { just_ended: true })) {
            self.own::<WorkspaceScope>().end_terminal(lease.generation, lease.lease_id);
        } else if matches!(verdict, Some(InputVerdict::WriteFailed)) {
            return Err(HostError::Interrupted);
        }
        if has_screen_work {
            self.draw_terminal(lease.generation);
        }
        Ok(())
    }

    fn fit_terminal(&mut self, window: WindowId, size: PtySize) -> Result<(), HostError> {
        if let Some(part) = self.own::<WorkspaceScope>().window(window) {
            part.room = Some(size);
        }
        self.workspace
            .waiting_terminals(|t, _| t.instance.owner_window() == Some(window))
            .into_iter()
            .try_for_each(|g| self.start_terminal(g, size))
    }

    pub(super) fn poll_terminals(&mut self) {
        if !self.may_begin().is_err_and(|why| why.stops_by_itself(LaneName::Folder)) {
            for generation in self.workspace.waiting_terminals(|_, s| s.since.elapsed() > ROOM_WITHIN) {
                if self.kernel.lanes.folder.has_room().is_ok() {
                    self.start_terminal(generation, to_pty_size(DEFAULT_TERMINAL_SIZE)).ok();
                }
            }
        }
        for window in self.own::<WorkspaceScope>().poll_sizes_and_input() {
            self.windows.tell(window, HostError::Interrupted);
        }
        for generation in poll_order(self.workspace.terminals.keys().copied(), self.workspace.last_turn) {
            if self.kernel.lanes.terminal.has_room().is_err() {
                return;
            }
            self.workspace.last_turn = Some(generation);
            self.draw_terminal(generation);
        }
    }

    fn draw_terminal(&mut self, generation: LeaseGeneration) {
        if self.kernel.lanes.terminal.has_room().is_err() {
            return;
        }
        let Some(round) = self.own::<WorkspaceScope>().prepare_round(generation) else { return };
        let (settled_lease, lost_lease) = (round.lease.clone(), round.lease.clone());
        let draw = move || -> Settle<WorkspaceScope> {
            let done = round.run();
            Box::new(move |own, _, effects| {
                own.round_done(settled_lease, done, effects);
                None
            })
        };
        let lost = move |own: &mut Own<'_, WorkspaceScope>, _, effects: &mut Effects| {
            if let Some(t) = own.terminal_mut(&lost_lease) {
                t.instance.cancel_round();
                effects.look_again(WorkspaceEffect::TerminalDrawn(lost_lease.lease_id));
            }
        };
        let job = Job::on(LaneName::Terminal, draw).within(&[]).if_lost(lost).draws_what_it_says();
        if self.submit(job).is_err()
            && let Some(t) = self.workspace.terminals.get_mut(&generation)
        {
            t.instance.cancel_round();
        }
    }
}

impl DesktopHost {
    fn send_input(&self, window: WindowId, target: Option<ResourceLease>, input: TerminalUserInput<'_>) -> bool {
        let Some(lease) = target else { return false };
        let outcome = {
            let mut core = self.core.borrow_mut();
            let pty = core.workspace.pty.clone();
            match core.workspace.terminal_mut(&lease) {
                None => Err(DomainError::UnknownLease.into()),
                Some(t) => {
                    let shown = t.buffer.shown();
                    let Some((verdict, draw)) = t.instance.handle_user_input(
                        Some(window),
                        &shown,
                        input,
                        pty.is_some(),
                        write_with(pty.as_deref(), t.session),
                    ) else {
                        return false;
                    };
                    if matches!(verdict, InputVerdict::Ended { just_ended: true }) {
                        core.own::<WorkspaceScope>().end_terminal(lease.generation, lease.lease_id);
                    }
                    if draw {
                        core.draw_terminal(lease.generation);
                    }
                    match verdict {
                        InputVerdict::Accepted => Ok(()),
                        InputVerdict::NotStarted => Err(DomainError::TerminalNotStarted.into()),
                        InputVerdict::WriteFailed => Err(HostError::Interrupted),
                        InputVerdict::Ended { .. } => Err(DomainError::UnknownLease.into()),
                    }
                }
            }
        };
        if let Err(error) = outcome {
            self.record_intent_result(window, Err(error));
            return false;
        }
        true
    }

    fn send_focused(&self, window: WindowId, focused: Option<&str>, input: TerminalUserInput<'_>) -> bool {
        let target = {
            let mut core = self.core.borrow_mut();
            let on_tab = core.rail_page(window) == Some(WorkspaceTab::Terminal);
            if let Some(s) = core.windows.get_mut(&window) {
                s.terminal_composing.clear();
            }
            core.windows.get(&window).and_then(|s| core.workspace.focused_terminal(window, s, on_tab, focused))
        };
        self.send_input(window, target, input)
    }

    pub(crate) fn key_in_terminal(&self, window: WindowId, event: &KeyEvent, focused: Option<&str>) -> bool {
        let (held, mut cmd) = (HeldKeys::from(event.mods), [0u8; 4]);
        let Some((key, is_command)) = translate_key(event, &mut cmd) else { return false };
        match classify_key(key, mods_of(held), held.logo, is_command) {
            None => false,
            Some(TerminalKeyAction::Copy) => {
                let mut core = self.core.borrow_mut();
                let lease = (focused == Some(TERMINAL_SCREEN_KEY))
                    .then(|| core.windows.get(&window).and_then(|s| core.workspace.shown_terminal(window, s)))
                    .flatten();
                let Some(lease) = lease else { return false };
                if let Some(t) = core.workspace.terminal_mut(&lease) {
                    t.instance.queue_act(TerminalScreenAct::Copy(window));
                    core.draw_terminal(lease.generation);
                }
                true
            }
            Some(TerminalKeyAction::Send(key, mods)) => {
                self.send_focused(window, focused, TerminalUserInput::Key(key, mods))
            }
        }
    }

    pub(crate) fn paste_in_terminal(&self, window: WindowId, text: &str, focused: Option<&str>) -> bool {
        self.send_focused(window, focused, TerminalUserInput::Paste(text))
    }

    pub(crate) fn ime_in_terminal(&self, window: WindowId, event: &Ime, focused: Option<&str>) -> bool {
        if focused != Some(TERMINAL_SCREEN_KEY) {
            return false;
        }
        let ime_event = match event {
            Ime::Preedit(text, ..) => TerminalImeEvent::Preedit(text),
            Ime::Commit(text) => TerminalImeEvent::Commit(text),
            Ime::Disabled => TerminalImeEvent::Disabled,
            _ => return false,
        };
        let action = {
            let mut core = self.core.borrow_mut();
            let (typed, on_tab) =
                (core.typed_terminal(window, focused), core.rail_page(window) == Some(WorkspaceTab::Terminal));
            let target =
                core.windows.get(&window).and_then(|s| core.workspace.focused_terminal(window, s, on_tab, focused));
            core.windows.get_mut(&window).map_or(TerminalImeAction::Ignore, |state| {
                let has_open_ui =
                    state.page_composing.as_ref().is_some_and(|p| matches!(p.owner, Some(TextOwner::Terminal(_))));
                state.terminal_composing.handle(ime_event, has_open_ui, typed, target)
            })
        };
        match action {
            TerminalImeAction::Ignore => false,
            TerminalImeAction::UpdateUi => self.compose_in_page(window, TERMINAL_SCREEN_KEY, false, event),
            TerminalImeAction::Commit { target, text } => {
                self.compose_in_page(window, TERMINAL_SCREEN_KEY, false, event);
                self.send_input(window, Some(target), TerminalUserInput::Commit(text))
            }
        }
    }

    pub(crate) fn follow_terminal_focus(&self, window: WindowId, focused: Option<&str>) {
        let mut core = self.core.borrow_mut();
        let has_focus = focused == Some(TERMINAL_SCREEN_KEY);
        let changed = core
            .own::<WorkspaceScope>()
            .window(window)
            .is_some_and(|part| std::mem::replace(&mut part.has_terminal_focus, has_focus) != has_focus);
        if changed {
            core.windows.redraw(window);
        }
    }

    pub(crate) fn terminal_act(&self, window: WindowId, intent: UiIntent) {
        if let UiIntent::Terminal { act: TerminalAct::Fits { columns, rows }, .. } = intent {
            let started = self.core.borrow_mut().fit_terminal(window, PtySize { columns, rows });
            if started.is_err() {
                self.record_intent_result(window, started);
            }
            return;
        }
        self.workspace_intent(window, intent).ok();
    }
}

#[cfg(test)]
mod tests;
