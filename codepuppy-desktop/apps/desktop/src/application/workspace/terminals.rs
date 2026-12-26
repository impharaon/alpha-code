//! The terminals of the workspace page (`TerminalLifetime`: each is a lease of the window that opened it).
//! Keys, pastes and what the input method commits go to the program at once. What it writes, and what the
//! user does with its screen, goes through the terminal lane in the order it came, one round at a time for
//! each terminal: a frame never waits for a screen that is being drawn, however much a program writes.

use std::time::Instant;

use codepuppy_ui::{HeldKeys, TerminalAct};
use codepuppy_workspace::{
    DEFAULT_TERMINAL_SIZE, FlushOutcome, InputVerdict, ResizeStep, TerminalInstance, TerminalKey, TerminalModes,
    TerminalMods, TerminalPointerInput, TerminalScreenAct, TerminalScreenAsk, TerminalShown, TerminalSize, WriteStep,
    next_terminal_after_close, usable_terminals_of,
};
use feature_workspace::{TERMINAL_SCREEN_KEY, TerminalPane, TerminalTabView};

use super::*;
use crate::application::begin::NotNow;
use crate::application::use_cases::HostEffect;
use crate::shell::SystemAsk;

/// How long a new terminal waits for the page that says how much room there is. The next frame does.
const ROOM_WITHIN: Duration = Duration::from_secs(1);
/// How long one round goes on taking what a program still writes. Then the page shows it.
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

fn verdict_result(verdict: InputVerdict) -> Result<(), HostError> {
    match verdict {
        InputVerdict::Accepted => Ok(()),
        InputVerdict::NotStarted => Err(DomainError::TerminalNotStarted.into()),
        InputVerdict::WriteFailed => Err(HostError::Interrupted),
        InputVerdict::Ended { .. } => Err(DomainError::UnknownLease.into()),
    }
}

fn to_system_ask(ask: TerminalScreenAsk) -> SystemAsk {
    match ask {
        TerminalScreenAsk::Copy(text) => SystemAsk::Copy { text, is_chat: false },
        TerminalScreenAsk::OpenLink(link) => SystemAsk::OpenLink(link),
    }
}

/// The sole place in the host that writes bytes to a terminal's PTY.
fn write_with(pty: Option<&dyn PtySupervisor>, session: PtySessionHandle) -> impl FnMut(&[u8]) -> WriteStep + '_ {
    move |chunk| match pty {
        None => WriteStep::Refused,
        Some(pty) => match pty.write(session, chunk) {
            Ok(()) => WriteStep::Taken(chunk.len()),
            Err(PtyError::UnknownSession) => WriteStep::Ended,
            Err(PtyError::Io(kind)) => WriteStep::from_io_error(kind),
            Err(PtyError::Spawn(_)) => WriteStep::Refused,
        },
    }
}

/// One terminal's domain state paired with its platform handle and pending start.
pub(super) struct Terminal {
    pub(super) instance: TerminalInstance,
    session: PtySessionHandle,
    start: Option<Start>,
}

/// A shell that waits for the size of its terminal.
struct Start {
    window: WindowId,
    workspace: WorkspaceId,
    lease: ResourceLease,
    spec: PtySessionSpec,
    since: Instant,
}

/// One round of the terminal lane: `acts` on the screen of `lease`, and what its program writes.
struct Round {
    service: Arc<DesktopWorkspaces>,
    pty: Arc<dyn PtySupervisor>,
    lease: ResourceLease,
    session: PtySessionHandle,
    size: Option<TerminalSize>,
    acts: Vec<TerminalScreenAct>,
    output: Vec<PtyOutputChunk>,
}

type RoundDone = (Vec<(WindowId, SystemAsk)>, Option<(TerminalSize, ResizeStep)>, Vec<u8>);

impl Round {
    fn run(self) -> RoundDone {
        let Self { service, pty, lease, session, size, acts, mut output } = self;
        let (mut asks, mut acts, mut all_answers) = (Vec::new(), Some(acts), Vec::new());
        let (mut pending_size, mut resize_result) = (size, None);
        let until = Instant::now() + ROUND;
        loop {
            if let Some(target) = pending_size {
                let step = match pty.resize(session, to_pty_size(target)) {
                    Ok(()) => ResizeStep::Applied,
                    Err(PtyError::Io(ErrorKind::Unsupported) | PtyError::UnknownSession) => ResizeStep::Unsupported,
                    Err(PtyError::Io(ErrorKind::WouldBlock)) => ResizeStep::NotReady,
                    Err(_) => ResizeStep::Refused,
                };
                if matches!(step, ResizeStep::Applied | ResizeStep::Unsupported) {
                    pending_size = None;
                }
                resize_result = Some((target, step));
            }
            let drawn = service.with_terminal(lease.lease_id, |screen| {
                let pending = acts.take().unwrap_or_default();
                screen.draw_round(lease.generation, pending, output.iter().map(|c| c.bytes.as_slice()))
            });
            let Some(Some((round_asks, answers))) = drawn else { return (asks, resize_result, all_answers) };
            asks.extend(round_asks.into_iter().map(|(w, ask)| (w, to_system_ask(ask))));
            all_answers.extend(answers);
            if Instant::now() >= until {
                return (asks, resize_result, all_answers);
            }
            match pty.take_output(session) {
                Ok(more) if !more.is_empty() => output = more,
                Ok(_) | Err(_) => return (asks, resize_result, all_answers),
            }
        }
    }
}

fn key_of(event: &KeyEvent) -> Option<(TerminalKey<'_>, TerminalMods)> {
    let held = HeldKeys::from(event.mods);
    if held.logo {
        return None;
    }
    let key = match &event.key {
        Key::Text(typed) if held.ctrl && typed == "`" => return None,
        Key::Text(typed) => TerminalKey::Text(typed),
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
    Some((key, mods_of(held)))
}

fn as_control(event: &KeyEvent) -> Option<KeyEvent> {
    let Key::Command(letter) = event.key else { return None };
    HeldKeys::from(event.mods).ctrl.then(|| KeyEvent { key: Key::Text(letter.to_string()), mods: event.mods })
}

impl WorkspaceScope {
    pub(in crate::application) fn has_running_terminals(&self) -> bool {
        self.terminals.values().any(|terminal| terminal.instance.is_running())
    }

    pub(super) fn terminals_of(&self, window: WindowId, workspace: &WorkspaceId) -> Vec<ResourceLease> {
        usable_terminals_of(&self.service.snapshot().open, window, workspace)
    }

    pub(super) fn terminal_tabs(&self, leases: Vec<ResourceLease>) -> Vec<TerminalTabView> {
        leases
            .into_iter()
            .map(|lease| {
                let known = self.terminals.get(&lease.lease_id).filter(|t| t.instance.matches_lease(&lease));
                let title = known.map_or_else(|| String::from("Terminal"), |t| t.instance.title());
                let (running, ended) =
                    known.map_or((false, false), |t| (t.instance.is_running(), t.instance.is_ended()));
                TerminalTabView { title, running, ended, lease }
            })
            .collect()
    }

    pub(super) fn terminal_pane(&self, lease: LeaseId, has_focus: bool) -> Option<TerminalPane> {
        let TerminalShown { view, .. } = self.service.terminal(lease)?;
        let known = self.terminals.get(&lease)?;
        let fenced = self.pty.as_ref().is_some_and(|pty| pty.is_fenced(known.session));
        Some(TerminalPane { view, has_focus, shell: known.instance.shell().map(str::to_owned), fenced })
    }

    fn selected_in(&self, view: &WorkspaceWindow, window: WindowId, workspace: &WorkspaceId) -> Option<ResourceLease> {
        let leases = self.terminals_of(window, workspace);
        let selected = workspace_binding::selected_terminal(view, leases.iter().map(|lease| lease.lease_id))?;
        leases.into_iter().find(|lease| lease.lease_id == selected)
    }

    fn shown_terminal(&self, window: WindowId, state: &WindowState) -> Option<ResourceLease> {
        self.selected_in(&state.parts.workspace().view, window, &state.chat.as_ref()?.workspace)
    }

    fn focused_terminal(
        &self,
        window: WindowId,
        state: &WindowState,
        on_terminal_tab: bool,
        focused: Option<&str>,
    ) -> Option<ResourceLease> {
        (focused == Some(TERMINAL_SCREEN_KEY) && on_terminal_tab).then(|| self.shown_terminal(window, state)).flatten()
    }

    fn waiting_terminals(&self, due: impl Fn(&Start) -> bool) -> Vec<LeaseId> {
        self.terminals.iter().filter(|(_, t)| t.start.as_ref().is_some_and(&due)).map(|(id, _)| *id).collect()
    }

    fn release_terminal_once(&mut self, workspace: &WorkspaceId, lease: &ResourceLease) -> Result<(), HostError> {
        if let Some(terminal) = self.terminals.get_mut(&lease.lease_id).filter(|t| t.instance.matches_lease(lease))
            && terminal.instance.take_lease_for_release().is_none()
        {
            return Ok(());
        }
        self.release_terminal(workspace, lease)
    }

    fn prepare_start(&mut self, lease: LeaseId, size: PtySize) -> Option<(Start, Arc<dyn PtySupervisor>)> {
        let has_pty = self.pty.is_some();
        let terminal = self.terminals.get_mut(&lease)?;
        let start = terminal.start.take()?;
        let started = terminal.instance.begin_start(to_terminal_size(size), has_pty);
        self.service.with_terminal(start.lease.lease_id, |screen| screen.resize(size.columns, size.rows));
        started.and(self.pty.clone()).map(|pty| (start, pty))
    }
}

impl Own<'_, WorkspaceScope> {
    fn redraw_terminal_owners(&mut self, lease: LeaseId) {
        for window in self.windows() {
            let folder = self.chat(window).map(|chat| chat.workspace.clone());
            if folder.is_some_and(|ws| self.terminals_of(window, &ws).iter().any(|l| l.lease_id == lease)) {
                self.redraw(window);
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
        let folder = PathBuf::from(chat.directory.as_str());
        let (scope, part) = self.both(window).ok_or(HostError::UnknownWindow)?;
        (part.view.selected_terminal, part.view.tab) = (Some(lease.lease_id), WorkspaceTab::Terminal);
        let (room, spec) = (part.room, interactive_shell(&folder, to_pty_size(DEFAULT_TERMINAL_SIZE)));
        let taken = others.iter().filter_map(|other| scope.terminals.get(&other.lease_id)).map(|t| t.instance.number());
        let shell = spec.program.file_stem().map(|name| name.to_string_lossy().into_owned());
        let start = Start { window, workspace: chat.workspace, lease: lease.clone(), spec, since: Instant::now() };
        let terminal = Terminal {
            instance: TerminalInstance::new(lease.clone(), taken, shell),
            session: PtySessionHandle::from(&lease),
            start: Some(start),
        };
        scope.terminals.insert(lease.lease_id, terminal);
        scope.service.with_terminal(lease.lease_id, |screen| {
            screen.bind_generation(lease.generation);
            screen.resize(DEFAULT_TERMINAL_SIZE.columns, DEFAULT_TERMINAL_SIZE.rows);
        });
        Ok(room)
    }

    pub(super) fn terminal_opened(
        &mut self,
        workspace: &WorkspaceId,
        lease: &ResourceLease,
        opened_size: TerminalSize,
        opened: Result<PtySessionHandle, DomainError>,
    ) -> Option<HostError> {
        let held = self.service.snapshot().open.iter().any(|open| open.terminals.contains(lease));
        match (opened, held) {
            (Ok(session), true) => {
                let pty = self.pty.clone();
                let settled =
                    self.terminals.get_mut(&lease.lease_id).filter(|t| t.instance.matches_lease(lease)).and_then(|t| {
                        t.session = session;
                        t.instance.on_opened(lease.generation, opened_size, write_with(pty.as_deref(), session))
                    });
                match settled {
                    Some(true) => self.redraw_terminal_owners(lease.lease_id),
                    Some(false) => {}
                    None => {
                        if let Some(pty) = &pty {
                            pty.release(session, TERMINAL_GRACE).ok();
                        }
                    }
                }
                None
            }
            (Ok(session), false) => {
                if let Some(pty) = &self.pty {
                    pty.release(session, TERMINAL_GRACE).ok();
                }
                None
            }
            (Err(error), true) => {
                self.release_terminal_once(workspace, lease).ok();
                Some(error.into())
            }
            (Err(_), false) => None,
        }
    }

    fn round_done(&mut self, lease: ResourceLease, (asks, resize, answers): RoundDone, effects: &mut Effects) {
        let pty = self.pty.clone();
        let settled = self.terminals.get_mut(&lease.lease_id).and_then(|t| {
            t.instance.finish_round(lease.generation, resize, &answers, write_with(pty.as_deref(), t.session))
        });
        let Some(outcome) = settled else { return };
        if outcome.just_ended {
            self.redraw_terminal_owners(lease.lease_id);
        }
        effects.look_again(WorkspaceEffect::TerminalDrawn(lease.lease_id));
        for (window, ask) in asks {
            effects.raise(HostEffect::AskSystem { window, ask });
        }
    }

    fn round_lost(&mut self, lease: ResourceLease, effects: &mut Effects) {
        if let Some(terminal) = self.terminals.get_mut(&lease.lease_id).filter(|t| t.instance.matches_lease(&lease)) {
            terminal.instance.cancel_round();
            effects.look_again(WorkspaceEffect::TerminalDrawn(lease.lease_id));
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

    fn deliver_input(
        &mut self,
        lease: &ResourceLease,
        send: impl FnOnce(
            &mut TerminalInstance,
            TerminalModes,
            bool,
            &mut dyn FnMut(&[u8]) -> WriteStep,
        ) -> Option<InputVerdict>,
    ) -> Option<(Result<(), HostError>, bool)> {
        let Some(shown) = self.service.terminal(lease.lease_id) else {
            return Some((Err(DomainError::UnknownLease.into()), false));
        };
        let pty = self.pty.clone();
        let Some(terminal) = self.terminals.get_mut(&lease.lease_id).filter(|t| t.instance.matches_lease(lease)) else {
            return Some((Err(DomainError::UnknownLease.into()), false));
        };
        let mut writer = write_with(pty.as_deref(), terminal.session);
        let verdict = send(&mut terminal.instance, shown.modes, pty.is_some(), &mut writer)?;
        let draw = verdict == InputVerdict::Accepted && terminal.instance.note_accepted_input(&shown);
        if matches!(verdict, InputVerdict::Ended { just_ended: true }) {
            self.redraw_terminal_owners(lease.lease_id);
        }
        Some((verdict_result(verdict), draw))
    }

    fn act_on_terminal(
        &mut self,
        window: WindowId,
        lease: &ResourceLease,
        input: TerminalPointerInput,
    ) -> Result<bool, HostError> {
        let workspace = self.chat(window).ok_or(HostError::NoWorkspace)?.workspace.clone();
        if !self.terminals_of(window, &workspace).contains(lease) {
            return Err(DomainError::UnknownLease.into());
        }
        let shown = self.service.terminal(lease.lease_id).ok_or(DomainError::UnknownLease)?;
        let pty = self.pty.clone();
        let terminal = self
            .terminals
            .get_mut(&lease.lease_id)
            .filter(|t| t.instance.matches_lease(lease))
            .ok_or(DomainError::UnknownLease)?;
        let writer = write_with(pty.as_deref(), terminal.session);
        let (just_ended, draw) = terminal.instance.handle_pointer(window, &shown, input, pty.is_some(), writer);
        if just_ended {
            self.redraw_terminal_owners(lease.lease_id);
        }
        Ok(draw)
    }

    fn poll_sizes_and_input(&mut self) {
        for window in self.windows() {
            let Some(workspace) = self.chat(window).map(|chat| chat.workspace.clone()) else { continue };
            let target = self
                .both(window)
                .and_then(|(scope, part)| Some((part.room?, scope.selected_in(&part.view, window, &workspace)?)));
            if let Some((room, lease)) = target
                && let Some(t) = self.terminals.get_mut(&lease.lease_id).filter(|t| t.instance.matches_lease(&lease))
            {
                t.instance.want_size(to_terminal_size(room));
            }
        }
        let pty = self.pty.clone();
        let mut ended = Vec::new();
        for (lease, terminal) in &mut self.terminals {
            if terminal.instance.is_running()
                && terminal.instance.has_pending_input()
                && terminal.instance.flush_input(write_with(pty.as_deref(), terminal.session))
                    == FlushOutcome::SessionEnded
            {
                ended.push(*lease);
            }
        }
        for lease in ended {
            self.redraw_terminal_owners(lease);
        }
    }

    fn prepare_round(&mut self, lease: LeaseId) -> Option<Round> {
        let pty = self.pty.clone()?;
        let (is_running, session, in_round) = {
            let terminal = self.terminals.get(&lease)?;
            (terminal.instance.is_running(), terminal.session, terminal.instance.in_round())
        };
        if in_round {
            return None;
        }
        let output = if is_running {
            match pty.take_output(session) {
                Ok(chunks) => chunks,
                Err(_) => {
                    if let Some(terminal) = self.terminals.get_mut(&lease) {
                        terminal.instance.mark_ended();
                    }
                    self.redraw_terminal_owners(lease);
                    Vec::new()
                }
            }
        } else {
            Vec::new()
        };
        let service = Arc::clone(&self.service);
        let terminal = self.terminals.get_mut(&lease)?;
        let (size, acts) = terminal.instance.take_round(pty.takes_size(terminal.session), !output.is_empty())?;
        Some(Round {
            service,
            pty,
            lease: terminal.instance.lease().clone(),
            session: terminal.session,
            size,
            acts,
            output,
        })
    }
}

impl HostCore {
    pub(super) fn terminal_drawn(&mut self, lease: LeaseId) {
        for window in self.windows.ids() {
            let shows = self.rail_page(window) == Some(WorkspaceTab::Terminal)
                && self
                    .windows
                    .get(&window)
                    .and_then(|s| self.workspace.shown_terminal(window, s))
                    .is_some_and(|l| l.lease_id == lease);
            if shows {
                self.windows.redraw(window);
            }
        }
    }

    pub(super) fn close_terminal(&mut self, window: WindowId, lease: &ResourceLease) -> Result<(), HostError> {
        self.own::<WorkspaceScope>().close_terminal(window, lease)
    }

    pub(in crate::application) fn typed_terminal(&self, window: WindowId, focused: Option<&str>) -> Option<LeaseId> {
        let on_tab = self.rail_page(window) == Some(WorkspaceTab::Terminal);
        let lease = self.workspace.focused_terminal(window, self.windows.get(&window)?, on_tab, focused)?;
        let t = self.workspace.terminals.get(&lease.lease_id)?;
        (t.instance.matches_lease(&lease) && t.instance.accepts_typing()).then_some(lease.lease_id)
    }

    pub(super) fn new_terminal(&mut self, window: WindowId) -> Result<(), HostError> {
        let chat = self.chat_of(window)?;
        let lease = ResourceLease {
            lease_id: self.kernel.ids.mint_lease_id(),
            owner: LeaseOwner::Window { id: window },
            generation: LeaseGeneration::new(1),
        };
        let lease_id = lease.lease_id;
        let room = self.own::<WorkspaceScope>().create_terminal(window, chat, lease)?;
        self.windows.ask_system(window, SystemAsk::Focus(TERMINAL_SCREEN_KEY));
        room.map_or(Ok(()), |room| self.start_terminal(lease_id, room))
    }

    fn start_terminal(&mut self, lease: LeaseId, size: PtySize) -> Result<(), HostError> {
        let Some((Start { window, workspace, lease, spec, .. }, pty)) = self.workspace.prepare_start(lease, size)
        else {
            return Ok(());
        };
        let (unstarted, started) = ((workspace.clone(), lease.clone()), (workspace.clone(), lease.clone()));
        let opened_size = to_terminal_size(size);
        let open = move || -> Settle<WorkspaceScope> {
            let ((workspace, lease), spec) = (started, PtySessionSpec { size, ..spec });
            let opened = pty.open(&lease, &spec).map_err(|error| terminal_not_started(&spec.working_dir, error));
            Box::new(move |own, _, _| own.terminal_opened(&workspace, &lease, opened_size, opened))
        };
        let open = Job::on(LaneName::Folder, open).asked_in(window).across_engine().if_lost(move |own, _, _| {
            own.release_terminal_once(&unstarted.0, &unstarted.1).ok();
        });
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
        if !self.workspace.terminals_of(window, &workspace).contains(lease) {
            return Err(DomainError::UnknownLease.into());
        }
        let input = match act {
            TerminalAct::Fits { columns, rows } => {
                self.workspace.service.terminal(lease.lease_id).ok_or(DomainError::UnknownLease)?;
                return self.fit_terminal(window, PtySize { columns, rows });
            }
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
            TerminalAct::Wheel { at, lines, held } => {
                TerminalPointerInput::Wheel { column: at.point.column, row: at.row, lines, mods: mods_of(held) }
            }
        };
        if self.own::<WorkspaceScope>().act_on_terminal(window, lease, input)? {
            self.draw_terminal(lease.lease_id);
        }
        Ok(())
    }

    fn fit_terminal(&mut self, window: WindowId, size: PtySize) -> Result<(), HostError> {
        if let Some(part) = self.own::<WorkspaceScope>().window(window) {
            part.room = Some(size);
        }
        self.workspace
            .waiting_terminals(|start| start.window == window)
            .into_iter()
            .try_for_each(|lease| self.start_terminal(lease, size))
    }

    pub(super) fn poll_terminals(&mut self) {
        if self.may_begin() != Err(NotNow::Clearing) {
            for lease in self.workspace.waiting_terminals(|start| start.since.elapsed() > ROOM_WITHIN) {
                if self.kernel.lanes.folder.has_room().is_ok() {
                    self.start_terminal(lease, to_pty_size(DEFAULT_TERMINAL_SIZE)).ok();
                }
            }
        }
        self.own::<WorkspaceScope>().poll_sizes_and_input();
        let mut leases: Vec<LeaseId> = self.workspace.terminals.keys().copied().collect();
        let last = self.workspace.last_turn;
        let before = leases.partition_point(|lease| Some(*lease) <= last);
        leases.rotate_left(before);
        for lease in leases {
            if self.kernel.lanes.terminal.has_room().is_err() {
                return;
            }
            self.workspace.last_turn = Some(lease);
            self.draw_terminal(lease);
        }
    }

    fn draw_terminal(&mut self, lease: LeaseId) {
        if self.kernel.lanes.terminal.has_room().is_err() {
            return;
        }
        let Some(round) = self.own::<WorkspaceScope>().prepare_round(lease) else { return };
        let (settled_lease, lost_lease) = (round.lease.clone(), round.lease.clone());
        let draw = move || -> Settle<WorkspaceScope> {
            let done = round.run();
            Box::new(move |own, _, effects| {
                own.round_done(settled_lease, done, effects);
                None
            })
        };
        let lost =
            move |own: &mut Own<'_, WorkspaceScope>, _, effects: &mut Effects| own.round_lost(lost_lease, effects);
        let job = Job::on(LaneName::Terminal, draw).within(&[]).if_lost(lost).draws_what_it_says();
        if self.submit(job).is_err()
            && let Some(terminal) = self.workspace.terminals.get_mut(&lease)
        {
            terminal.instance.cancel_round();
        }
    }
}

impl DesktopHost {
    fn send_to_terminal(
        &self,
        window: WindowId,
        target: Option<ResourceLease>,
        send: impl FnOnce(
            &mut TerminalInstance,
            TerminalModes,
            bool,
            &mut dyn FnMut(&[u8]) -> WriteStep,
        ) -> Option<InputVerdict>,
    ) -> bool {
        let outcome = {
            let mut core = self.core.borrow_mut();
            let Some(lease) = target else { return false };
            let Some((res, draw)) = core.own::<WorkspaceScope>().deliver_input(&lease, send) else { return false };
            if draw {
                core.draw_terminal(lease.lease_id);
            }
            res
        };
        match outcome {
            Ok(()) => true,
            Err(error) => {
                self.record_intent_result(window, Err(error));
                false
            }
        }
    }

    fn focused_lease(&self, window: WindowId, focused: Option<&str>) -> Option<ResourceLease> {
        let core = self.core.borrow();
        let on_tab = core.rail_page(window) == Some(WorkspaceTab::Terminal);
        core.workspace.focused_terminal(window, core.windows.get(&window)?, on_tab, focused)
    }

    pub(crate) fn key_in_terminal(&self, window: WindowId, event: &KeyEvent, focused: Option<&str>) -> bool {
        let held = HeldKeys::from(event.mods);
        let control = as_control(event);
        let effective = control.as_ref().unwrap_or(event);
        let is = |wanted: char| match &effective.key {
            Key::Text(typed) => typed.chars().eq([wanted]) || typed.chars().eq([wanted.to_ascii_uppercase()]),
            Key::Command(letter) => *letter == wanted,
            _ => false,
        };
        if is('c') && (held.logo || (held.ctrl && held.shift)) {
            if focused != Some(TERMINAL_SCREEN_KEY) {
                return false;
            }
            let mut core = self.core.borrow_mut();
            let lease = core.windows.get(&window).and_then(|s| core.workspace.shown_terminal(window, s));
            let Some(lease) = lease else { return false };
            if let Some(t) =
                core.workspace.terminals.get_mut(&lease.lease_id).filter(|t| t.instance.matches_lease(&lease))
            {
                t.instance.queue_act(TerminalScreenAct::Copy(window));
                core.draw_terminal(lease.lease_id);
            }
            return true;
        }
        if control.is_some() && is('v') {
            return false;
        }
        let Some((key, mods)) = key_of(effective) else { return false };
        let lease = self.focused_lease(window, focused);
        self.send_to_terminal(window, lease, |inst, modes, has_pty, w| inst.send_key(modes, key, mods, has_pty, w))
    }

    pub(crate) fn paste_in_terminal(&self, window: WindowId, text: &str, focused: Option<&str>) -> bool {
        let lease = self.focused_lease(window, focused);
        self.send_to_terminal(window, lease, |inst, modes, has_pty, w| Some(inst.send_paste(modes, text, has_pty, w)))
    }

    pub(crate) fn ime_in_terminal(&self, window: WindowId, event: &Ime, focused: Option<&str>) -> bool {
        let Some(lease) = self.focused_lease(window, focused) else { return false };
        let ended = {
            let core = self.core.borrow();
            core.workspace
                .terminals
                .get(&lease.lease_id)
                .is_none_or(|t| !t.instance.matches_lease(&lease) || !t.instance.accepts_typing())
        };
        if ended {
            if matches!(event, Ime::Commit(text) if !text.is_empty()) {
                self.record_intent_result(window, Err(DomainError::UnknownLease.into()));
            }
            return false;
        }
        let taken = self.compose_in_page(window, TERMINAL_SCREEN_KEY, false, event);
        match event {
            Ime::Commit(text) if !text.is_empty() => {
                self.send_to_terminal(window, Some(lease), |inst, _, has_pty, w| {
                    Some(inst.accept_bytes(text.as_bytes(), false, has_pty, w))
                })
            }
            _ => taken,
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
