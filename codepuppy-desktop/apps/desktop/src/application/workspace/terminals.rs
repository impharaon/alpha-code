//! The terminals of the workspace page (`TerminalLifetime`: each is a lease of the window that opened it).
//! Keys, pastes and what the input method commits go to the program at once. What it writes, and what the
//! user does with its screen, goes through the terminal lane in the order it came, one round at a time for
//! each terminal: a frame never waits for a screen that is being drawn, however much a program writes.

use std::time::Instant;

use codepuppy_contracts::terminal::TerminalPoint;
use codepuppy_ui::{HeldKeys, TerminalAct, TerminalPlace};
use codepuppy_workspace::{
    MouseAct, MouseButton, TerminalInput, TerminalKey, TerminalMods, TerminalScreen, TerminalSelect, TerminalShown,
};
use feature_workspace::{TERMINAL_SCREEN_KEY, TerminalPane, TerminalTabView};

use super::*;
use crate::application::use_cases::HostEffect;
use crate::shell::SystemAsk;

/// Size of a terminal no page says the room of.
const TERMINAL_SIZE: PtySize = PtySize { columns: 80, rows: 24 };
/// How long a new terminal waits for the page that says how much room there is. The next frame does.
const ROOM_WITHIN: Duration = Duration::from_secs(1);
/// How long one round goes on taking what a program still writes. Then the page shows it.
const ROUND: Duration = Duration::from_millis(10);
/// How often a program is told its size again that did not take it, without having written anything.
const SIZE_REFUSALS: u8 = 3;
/// Lines a selection goes on by while the pointer is held beyond the screen.
const LINES_BEYOND: isize = 3;
/// Lines of one turn of the wheel a program is told of at most.
const LINES_TOLD: i32 = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Program {
    /// It is being started, or there is nothing that could.
    Unstarted,
    Running,
    Ended,
}

/// What the host knows of a terminal beside its screen, which the domain has.
pub(super) struct Terminal {
    session: PtySessionHandle,
    /// The smallest number none of the window's other terminals had; it is its name.
    number: usize,
    shell: Option<String>,
    program: Program,
    /// What its program has to start with, until the window says how much room there is.
    start: Option<Start>,
    /// The size its screen has or is about to have.
    size: PtySize,
    /// Its program has not been told that yet.
    is_size_untold: bool,
    /// How often it did not take it since, although its terminal was set up.
    size_refusals: u8,
    /// Pending input waiting for the program to start or for the PTY input buffer to drain.
    input: TerminalInput,
    /// Still to be done with its screen, in this order.
    waiting: Vec<ScreenAct>,
    /// A round is on the lane.
    is_drawn: bool,
    /// The cell the program was told the pointer is on.
    pointer: Option<(u16, u16)>,
}

/// A shell that waits for the size of its terminal.
struct Start {
    window: WindowId,
    workspace: WorkspaceId,
    lease: ResourceLease,
    spec: PtySessionSpec,
    since: Instant,
}

/// What the user does with a screen.
enum ScreenAct {
    Size(PtySize),
    /// Up by this many lines, or down.
    Scroll(isize),
    ToEnd,
    Select(TerminalSelect),
    /// The selection goes on above the screen (less than none) or below it.
    SelectBeyond(i8),
    /// The selected text goes to the clipboard, for `window`.
    Copy(WindowId),
    /// `window` opens the address here.
    OpenLink(WindowId, TerminalPoint),
}

impl ScreenAct {
    fn run(self, screen: &mut TerminalScreen) -> Option<(WindowId, SystemAsk)> {
        match self {
            Self::Size(size) => screen.resize(size.columns, size.rows),
            Self::Scroll(lines) => screen.scroll(lines),
            Self::ToEnd => screen.scroll(isize::MIN),
            Self::Select(select) => screen.select(select),
            Self::SelectBeyond(beyond) => {
                screen.scroll(-LINES_BEYOND * isize::from(beyond));
                let view = screen.look();
                let corner = if beyond < 0 {
                    TerminalPoint { line: view.first, column: 0 }
                } else {
                    let last = u64::from(view.rows.saturating_sub(1));
                    TerminalPoint { line: view.first + last, column: view.columns.saturating_sub(1) }
                };
                screen.select(TerminalSelect::To(corner));
            }
            Self::Copy(window) => {
                let text = screen.selected_text();
                return (!text.is_empty()).then_some((window, SystemAsk::Copy { text, is_chat: false }));
            }
            Self::OpenLink(window, at) => {
                return screen.link_at(at).map(|link| (window, SystemAsk::OpenLink(link)));
            }
        }
        None
    }
}

/// One round of the terminal lane: `acts` on the screen of `lease`, and what its program writes. What it
/// asks of the system comes back, with the window that asks.
struct Round {
    service: Arc<DesktopWorkspaces>,
    pty: Arc<dyn PtySupervisor>,
    lease: LeaseId,
    session: PtySessionHandle,
    /// What the program was not told yet.
    size: Option<PtySize>,
    acts: Vec<ScreenAct>,
    output: Vec<PtyOutputChunk>,
}

impl Round {
    /// Beside what it asks: whether the program still does not know its size, and any answers the
    /// terminal screen produced (queued through [`TerminalInput`] on the host so they never interleave
    /// mid-paste).
    fn run(self) -> (Vec<(WindowId, SystemAsk)>, bool, Vec<u8>) {
        let Self { service, pty, lease, session, mut size, acts, mut output } = self;
        let (mut asks, mut acts, mut all_answers) = (Vec::new(), Some(acts), Vec::new());
        let until = Instant::now() + ROUND;
        loop {
            size = size.filter(|size| match pty.resize(session, *size) {
                // One that has no size writes on, and its lines fit all the same.
                Ok(()) | Err(PtyError::Io(std::io::ErrorKind::Unsupported) | PtyError::UnknownSession) => false,
                Err(_) => true,
            });
            let drawn = service.with_terminal(lease, |screen| {
                asks.extend(acts.take().into_iter().flatten().filter_map(|act| act.run(screen)));
                output.iter().flat_map(|chunk| screen.feed(&chunk.bytes)).collect::<Vec<u8>>()
            });
            // Closed meanwhile: there is nothing left to draw on.
            let Some(answers) = drawn else { return (asks, false, all_answers) };
            all_answers.extend(answers);
            if Instant::now() >= until {
                return (asks, size.is_some(), all_answers);
            }
            match pty.take_output(session) {
                Ok(more) if !more.is_empty() => output = more,
                // The poll after this round finds out about one that ended.
                Ok(_) | Err(_) => return (asks, size.is_some(), all_answers),
            }
        }
    }
}

/// The sole place that writes queued bytes to a terminal's PTY.
fn flush_terminal_queue(pty: &dyn PtySupervisor, terminal: &mut Terminal) -> Result<(), PtyError> {
    if terminal.program != Program::Running {
        return Ok(());
    }
    let session = terminal.session;
    terminal
        .input
        .flush(|chunk| pty.write(session, chunk), |error| matches!(error, PtyError::Io(std::io::ErrorKind::WouldBlock)))
}

/// What `event` says to a program, unless it is the window's.
fn key_of(event: &KeyEvent) -> Option<(TerminalKey<'_>, TerminalMods)> {
    let held = HeldKeys::from(event.mods);
    if held.logo {
        return None;
    }
    let key = match &event.key {
        // Shows and hides the terminals.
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

const fn mods_of(held: HeldKeys) -> TerminalMods {
    TerminalMods { shift: held.shift, alt: held.alt, ctrl: held.ctrl }
}

/// What a key with Ctrl arrives as where that is the key of the window's own shortcuts.
fn as_control(event: &KeyEvent) -> Option<KeyEvent> {
    let Key::Command(letter) = event.key else { return None };
    let is_ctrl = HeldKeys::from(event.mods).ctrl;
    is_ctrl.then(|| KeyEvent { key: Key::Text(letter.to_string()), mods: event.mods })
}

impl WorkspaceScope {
    pub(in crate::application) fn has_running_terminals(&self) -> bool {
        self.terminals.values().any(|terminal| terminal.program == Program::Running)
    }

    /// The terminals `window` may use in `workspace`: its own and the workspace's, never another
    /// window's.
    pub(super) fn terminals_of(&self, window: WindowId, workspace: &WorkspaceId) -> Vec<ResourceLease> {
        let usable = |lease: &ResourceLease| match &lease.owner {
            LeaseOwner::Window { id } => *id == window,
            LeaseOwner::Workspace { .. } => true,
            LeaseOwner::Application | LeaseOwner::Session { .. } => false,
        };
        let open = self.service.snapshot().open.into_iter().find(|open| open.id == *workspace);
        open.map(|open| open.terminals.into_iter().filter(usable).collect()).unwrap_or_default()
    }

    /// How the page shows `leases`. One nothing runs under, or not any more, is never shown as a live shell.
    /// The released client gives them this name in every language.
    pub(super) fn terminal_tabs(&self, leases: Vec<ResourceLease>) -> Vec<TerminalTabView> {
        let tab = |lease: ResourceLease| {
            let known = self.terminals.get(&lease.lease_id);
            let is = |program| known.is_some_and(|terminal| terminal.program == program);
            let title = known.map_or_else(|| "Terminal".to_owned(), |known| format!("Terminal {}", known.number));
            TerminalTabView { title, running: is(Program::Running), ended: is(Program::Ended), lease }
        };
        leases.into_iter().map(tab).collect()
    }

    /// The terminal of `lease` as it is shown.
    pub(super) fn terminal_pane(&self, lease: LeaseId, has_focus: bool) -> Option<TerminalPane> {
        let TerminalShown { view, .. } = self.service.terminal(lease)?;
        let known = self.terminals.get(&lease)?;
        let fenced = self.pty.as_ref().is_some_and(|pty| pty.is_fenced(known.session));
        Some(TerminalPane { view, has_focus, shell: known.shell.clone(), fenced })
    }
}

impl Own<'_, WorkspaceScope> {
    pub(super) fn terminal_opened(
        &mut self,
        workspace: &WorkspaceId,
        lease: &ResourceLease,
        opened: Result<PtySessionHandle, DomainError>,
    ) -> Option<HostError> {
        let held = self.service.snapshot().open.iter().any(|open| open.terminals.contains(lease));
        match (opened, held) {
            (Ok(session), true) => {
                let pty = self.pty.clone()?;
                let terminal = self.terminals.get_mut(&lease.lease_id)?;
                terminal.session = session;
                terminal.program = Program::Running;
                if !terminal.input.is_empty()
                    && matches!(flush_terminal_queue(pty.as_ref(), terminal), Err(PtyError::UnknownSession))
                {
                    terminal.program = Program::Ended;
                    terminal.input.clear();
                }
                None
            }
            // The terminal or its window closed while the shell started: nobody else would end it.
            (Ok(session), false) => {
                self.pty.as_ref().map(|pty| pty.release(session, TERMINAL_GRACE));
                None
            }
            (Err(error), true) => {
                self.release_terminal(workspace, lease).ok();
                Some(error.into())
            }
            (Err(_), false) => None,
        }
    }

    /// A round of the terminal of `lease` ended.
    fn round_done(
        &mut self,
        lease: LeaseId,
        (asks, is_size_untold, answers): (Vec<(WindowId, SystemAsk)>, bool, Vec<u8>),
        effects: &mut Effects,
    ) {
        let pty = self.pty.clone();
        if let Some(terminal) = self.terminals.get_mut(&lease) {
            terminal.is_drawn = false;
            // It is told once its terminal is set up, or else in the round for what it writes next.
            terminal.is_size_untold |= is_size_untold;
            if !answers.is_empty() && terminal.program != Program::Ended {
                terminal.input.enqueue(&answers);
                if let Some(pty) = &pty
                    && matches!(flush_terminal_queue(pty.as_ref(), terminal), Err(PtyError::UnknownSession))
                {
                    terminal.program = Program::Ended;
                    terminal.input.clear();
                }
            }
        }
        effects.look_again(WorkspaceEffect::TerminalDrawn(lease));
        for (window, ask) in asks {
            effects.raise(HostEffect::AskSystem { window, ask });
        }
    }
}

impl HostCore {
    /// The terminal `window` shows.
    fn shown_terminal(&self, window: WindowId) -> Option<LeaseId> {
        let state = self.windows.get(&window)?;
        let leases = self.workspace.terminals_of(window, &state.chat.as_ref()?.workspace);
        workspace_binding::selected_terminal(&state.parts.workspace().view, leases.iter().map(|lease| lease.lease_id))
    }

    /// A program may write for as long as it runs, so only the windows that show this screen are drawn for it.
    pub(super) fn terminal_drawn(&mut self, lease: LeaseId) {
        for window in self.windows.ids() {
            if self.rail_page(window) == Some(WorkspaceTab::Terminal) && self.shown_terminal(window) == Some(lease) {
                self.windows.redraw(window);
            }
        }
    }

    /// The program of `lease` ended. The windows that have the terminal say so, whichever page they show.
    fn program_ended(&mut self, lease: LeaseId) {
        if let Some(terminal) = self.workspace.terminals.get_mut(&lease) {
            terminal.program = Program::Ended;
            terminal.input.clear();
        }
        for window in self.windows.ids() {
            let folder = self.windows.get(&window).and_then(|state| state.chat.as_ref()).map(|chat| &chat.workspace);
            let own = folder.map(|folder| self.workspace.terminals_of(window, folder)).unwrap_or_default();
            if own.iter().any(|own| own.lease_id == lease) {
                self.windows.redraw(window);
            }
        }
    }

    /// Leases a terminal to `window` and starts a shell under it in the workspace's folder, at once where the
    /// window has shown one before, and else when its page says how much room there is. Without a backend the
    /// lease stands alone and the page says that nothing runs.
    pub(super) fn new_terminal(&mut self, window: WindowId) -> Result<(), HostError> {
        let chat = self.chat_of(window)?;
        let lease = ResourceLease {
            lease_id: self.kernel.ids.mint_lease_id(),
            owner: LeaseOwner::Window { id: window },
            generation: LeaseGeneration::new(1),
        };
        let others = self.workspace.terminals_of(window, &chat.workspace);
        let acquire = WorkspaceCommand::AcquireLease { workspace: chat.workspace.clone(), lease: lease.clone() };
        self.workspace.service.handle(acquire)?;
        // The window holds the lease: it goes back when the window closes.
        self.workspace.leases.record(chat.workspace.clone(), lease.clone());
        let folder = PathBuf::from(chat.directory.as_str());
        let mut own = self.own::<WorkspaceScope>();
        let (scope, part) = own.both(window).ok_or(HostError::UnknownWindow)?;
        part.view.selected_terminal = Some(lease.lease_id);
        part.view.tab = WorkspaceTab::Terminal;
        let (room, spec) = (part.room, interactive_shell(&folder, TERMINAL_SIZE));
        let taken = |number: &usize| {
            others.iter().filter_map(|lease| scope.terminals.get(&lease.lease_id)).any(|other| other.number == *number)
        };
        let terminal = Terminal {
            session: PtySessionHandle::from(&lease),
            number: (1..).find(|number| !taken(number)).unwrap_or(1),
            shell: spec.program.file_stem().map(|name| name.to_string_lossy().into_owned()),
            program: Program::Unstarted,
            start: Some(Start { window, workspace: chat.workspace, lease: lease.clone(), spec, since: Instant::now() }),
            size: TERMINAL_SIZE,
            is_size_untold: false,
            size_refusals: 0,
            input: TerminalInput::default(),
            waiting: Vec::new(),
            is_drawn: false,
            pointer: None,
        };
        scope.terminals.insert(lease.lease_id, terminal);
        // Its page is drawn before anything runs, and says how much room there is.
        let PtySize { columns, rows } = TERMINAL_SIZE;
        scope.service.with_terminal(lease.lease_id, |screen| screen.resize(columns, rows));
        self.windows.ask_system(window, SystemAsk::Focus(TERMINAL_SCREEN_KEY));
        room.map_or(Ok(()), |room| self.start_terminal(lease.lease_id, room))
    }

    /// Starts the shell of `lease` in `size`, unless it was before.
    fn start_terminal(&mut self, lease: LeaseId, size: PtySize) -> Result<(), HostError> {
        let Some(terminal) = self.workspace.terminals.get_mut(&lease) else { return Ok(()) };
        let Some(Start { window, workspace, lease, spec, .. }) = terminal.start.take() else { return Ok(()) };
        terminal.size = size;
        // Nobody writes on this screen yet.
        self.workspace.service.with_terminal(lease.lease_id, |screen| screen.resize(size.columns, size.rows));
        let Some(pty) = self.workspace.pty.clone() else { return Ok(()) };
        let (unstarted, started) = ((workspace.clone(), lease.clone()), (workspace.clone(), lease.clone()));
        let open = move || -> Settle<WorkspaceScope> {
            let ((workspace, lease), spec) = (started, PtySessionSpec { size, ..spec });
            let opened = pty.open(&lease, &spec).map_err(|error| terminal_not_started(&spec.working_dir, error));
            Box::new(move |own, _, _| own.terminal_opened(&workspace, &lease, opened))
        };
        let open = Job::on(LaneName::Folder, open).asked_in(window).if_lost(move |own, _, _| {
            own.release_terminal(&unstarted.0, &unstarted.1).ok();
        });
        let submitted = self.submit(open);
        if submitted.is_err() {
            self.workspace.release_terminal(&workspace, &lease).ok();
        }
        Ok(submitted?)
    }

    /// The terminals that wait for the size of their window and are `due`.
    fn waiting_terminals(&self, due: impl Fn(&Start) -> bool) -> Vec<LeaseId> {
        let is_due = |terminal: &Terminal| terminal.start.as_ref().is_some_and(&due);
        self.workspace.terminals.iter().filter(|(_, terminal)| is_due(terminal)).map(|(lease, _)| *lease).collect()
    }

    fn usable_terminal(&self, window: WindowId, lease: &ResourceLease) -> Result<WorkspaceId, HostError> {
        let workspace = self.chat_of(window)?.workspace;
        let usable = self.workspace.terminals_of(window, &workspace).contains(lease);
        if usable { Ok(workspace) } else { Err(DomainError::UnknownLease.into()) }
    }

    /// Ends the terminal of `lease` and goes on to the one after it, or before it when it was the last.
    pub(super) fn close_terminal(&mut self, window: WindowId, lease: &ResourceLease) -> Result<(), HostError> {
        let workspace = self.usable_terminal(window, lease)?;
        let all = self.workspace.terminals_of(window, &workspace);
        let at = all.iter().position(|other| other == lease).unwrap_or(0);
        let next = all.get(at + 1).or_else(|| all.get(at.checked_sub(1)?)).map(|next| next.lease_id);
        if self.shown_terminal(window) == Some(lease.lease_id) {
            self.own::<WorkspaceScope>().view(window)?.selected_terminal = next;
        }
        self.workspace.release_terminal(&workspace, lease)
    }

    /// Has the lane do `acts` with the screen of `lease`.
    fn act_on_screen(&mut self, lease: LeaseId, acts: impl IntoIterator<Item = ScreenAct>) {
        if let Some(terminal) = self.workspace.terminals.get_mut(&lease) {
            terminal.waiting.extend(acts);
            self.draw_terminal(lease);
        }
    }

    /// Drains queued input for a running terminal in FIFO order through the single PTY write path.
    fn flush_terminal_input(&mut self, lease: LeaseId) -> Result<(), HostError> {
        let Some(pty) = self.workspace.pty.clone() else {
            return Err(DomainError::TerminalNotStarted.into());
        };
        let Some(terminal) = self.workspace.terminals.get_mut(&lease) else {
            return Err(DomainError::UnknownLease.into());
        };
        match terminal.program {
            Program::Unstarted => Ok(()),
            Program::Ended => Err(DomainError::UnknownLease.into()),
            Program::Running => match flush_terminal_queue(pty.as_ref(), terminal) {
                Ok(()) => Ok(()),
                Err(error) => {
                    if matches!(error, PtyError::UnknownSession) {
                        self.program_ended(lease);
                    }
                    Err(DomainError::UnknownLease.into())
                }
            },
        }
    }

    /// Queues `bytes` into `lease`'s single [`TerminalInput`] (or interrupts waiting input when
    /// `interrupt` is true) and flushes immediately if the program is running.
    fn queue_terminal_bytes(&mut self, lease: LeaseId, bytes: &[u8], interrupt: bool) -> Result<(), HostError> {
        if self.workspace.pty.is_none() {
            return Err(DomainError::TerminalNotStarted.into());
        }
        let Some(terminal) = self.workspace.terminals.get_mut(&lease) else {
            return Err(DomainError::UnknownLease.into());
        };
        if terminal.program == Program::Ended {
            return Err(DomainError::UnknownLease.into());
        }
        if interrupt {
            terminal.input.interrupt(bytes);
        } else {
            terminal.input.enqueue(bytes);
        }
        self.flush_terminal_input(lease)
    }

    /// The program of `lease` hears `bytes`. Returns `Ok(())` only when the input was accepted for
    /// delivery; what was selected is then cleared and the newest lines come into sight.
    fn say_to_terminal(&mut self, lease: LeaseId, bytes: &[u8], interrupt: bool) -> Result<(), HostError> {
        let Some(shown) = self.workspace.service.terminal(lease) else {
            return Err(DomainError::UnknownLease.into());
        };
        self.queue_terminal_bytes(lease, bytes, interrupt)?;
        let mut acts = Vec::new();
        if !shown.view.selected.is_empty() {
            acts.push(ScreenAct::Select(TerminalSelect::Nothing));
        }
        if shown.view.scrolled > 0 {
            acts.push(ScreenAct::ToEnd);
        }
        if !acts.is_empty() {
            self.act_on_screen(lease, acts);
        }
        Ok(())
    }

    /// The program of `lease` hears of the pointer, if it asked for that.
    fn point_in_terminal(
        &mut self,
        lease: LeaseId,
        shown: &TerminalShown,
        act: MouseAct,
        at: TerminalPlace,
        held: HeldKeys,
    ) {
        let cell = (at.point.column, at.row);
        let Some(terminal) = self.workspace.terminals.get_mut(&lease) else { return };
        let before = terminal.pointer.replace(cell);
        let has_moved = !matches!(act, MouseAct::Move(_)) || before != Some(cell);
        let said = shown.modes.mouse(act, cell.0, cell.1, mods_of(held)).filter(|_| has_moved);
        if let Some(said) = said {
            self.queue_terminal_bytes(lease, &said, false).ok();
        }
    }

    /// The pointer did `act` on the terminal of `lease`, as `window` shows it. A selection is made whether
    /// or not the program hears of the pointer too.
    pub(super) fn act_on_terminal(
        &mut self,
        window: WindowId,
        lease: &ResourceLease,
        act: TerminalAct,
    ) -> Result<(), HostError> {
        self.usable_terminal(window, lease)?;
        let lease = lease.lease_id;
        let shown = self.workspace.service.terminal(lease).ok_or(DomainError::UnknownLease)?;
        let select = ScreenAct::Select;
        match act {
            TerminalAct::Fits { columns, rows } => self.fit_terminal(window, PtySize { columns, rows })?,
            TerminalAct::Press { at, clicks, held } => {
                self.point_in_terminal(lease, &shown, MouseAct::Press(MouseButton::Left), at, held);
                match clicks {
                    0 | 1 => self.act_on_screen(lease, [select(TerminalSelect::From(at.point))]),
                    2 => {
                        let word = select(TerminalSelect::Word(at.point));
                        self.act_on_screen(lease, [word, ScreenAct::Copy(window)]);
                    }
                    _ => {
                        let row = select(TerminalSelect::Row(at.point));
                        self.act_on_screen(lease, [row, ScreenAct::Copy(window)]);
                    }
                }
            }
            TerminalAct::Drag { at, beyond, held } => {
                self.point_in_terminal(lease, &shown, MouseAct::Move(Some(MouseButton::Left)), at, held);
                let goes_on =
                    if beyond == 0 { select(TerminalSelect::To(at.point)) } else { ScreenAct::SelectBeyond(beyond) };
                self.act_on_screen(lease, [goes_on]);
            }
            TerminalAct::Release { at, dragged, held } => {
                self.point_in_terminal(lease, &shown, MouseAct::Release(MouseButton::Left), at, held);
                if dragged {
                    self.act_on_screen(lease, [ScreenAct::Copy(window)]);
                } else if held.shift || held.ctrl || held.logo {
                    self.act_on_screen(lease, [ScreenAct::OpenLink(window, at.point)]);
                }
            }
            TerminalAct::SecondaryPress { at } => {
                for act in [MouseAct::Press(MouseButton::Right), MouseAct::Release(MouseButton::Right)] {
                    self.point_in_terminal(lease, &shown, act, at, HeldKeys::default());
                }
            }
            TerminalAct::Move { at } => {
                self.point_in_terminal(lease, &shown, MouseAct::Move(None), at, HeldKeys::default());
            }
            TerminalAct::Wheel { at, lines, held } => {
                let down = (-i32::from(lines)).clamp(-LINES_TOLD, LINES_TOLD);
                let said = shown.modes.wheel(down, at.point.column, at.row, mods_of(held));
                if said.is_empty() {
                    self.act_on_screen(lease, [ScreenAct::Scroll(isize::from(lines))]);
                } else {
                    self.queue_terminal_bytes(lease, &said, false).ok();
                }
            }
        }
        Ok(())
    }

    /// The page of `window` has room for a terminal of `size`.
    fn fit_terminal(&mut self, window: WindowId, size: PtySize) -> Result<(), HostError> {
        if let Some(part) = self.own::<WorkspaceScope>().window(window) {
            part.room = Some(size);
        }
        self.waiting_terminals(|start| start.window == window)
            .into_iter()
            .try_for_each(|lease| self.start_terminal(lease, size))
    }

    /// Tells the terminal every window shows how much room it has there, and has the lane draw what the
    /// programs wrote since. One that still draws what came before is asked again when that is done. The lane
    /// may have no room for them all, so each time it goes on after the one that had its turn last.
    pub(super) fn poll_terminals(&mut self) {
        // Nobody sees the page of these. One the lane has no place for waits on.
        for lease in self.waiting_terminals(|start| start.since.elapsed() > ROOM_WITHIN) {
            if self.kernel.lanes.folder.has_room().is_ok() {
                self.start_terminal(lease, TERMINAL_SIZE).ok();
            }
        }
        for window in self.windows.ids() {
            let room = self.windows.get(&window).and_then(|state| state.parts.workspace().room);
            let (Some(room), Some(lease)) = (room, self.shown_terminal(window)) else { continue };
            if let Some(terminal) = self.workspace.terminals.get_mut(&lease).filter(|terminal| terminal.size != room)
                && terminal.program == Program::Running
            {
                (terminal.size, terminal.is_size_untold, terminal.size_refusals) = (room, true, 0);
                terminal.waiting.push(ScreenAct::Size(room));
            }
        }
        let pending_input: Vec<LeaseId> = self
            .workspace
            .terminals
            .iter()
            .filter(|(_, terminal)| terminal.program == Program::Running && !terminal.input.is_empty())
            .map(|(lease, _)| *lease)
            .collect();
        for lease in pending_input {
            self.flush_terminal_input(lease).ok();
        }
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

    /// Starts a round for the terminal of `lease`, if there is something to do and none is under way. While
    /// the lane has no room its program waits, with what it wrote.
    fn draw_terminal(&mut self, lease: LeaseId) {
        let Some(pty) = self.workspace.pty.clone().filter(|_| self.kernel.lanes.terminal.has_room().is_ok()) else {
            return;
        };
        let Some(terminal) = self.workspace.terminals.get(&lease).filter(|terminal| !terminal.is_drawn) else {
            return;
        };
        let wrote =
            if terminal.program == Program::Running { pty.take_output(terminal.session) } else { Ok(Vec::new()) };
        let output = wrote.unwrap_or_else(|_| {
            // What it wrote stays until the terminal is closed.
            self.program_ended(lease);
            Vec::new()
        });
        let Some(terminal) = self.workspace.terminals.get_mut(&lease) else { return };
        // A program that writes nothing hears of its size as well.
        let takes_size = pty.takes_size(terminal.session);
        let hears_size = terminal.is_size_untold && takes_size && terminal.size_refusals < SIZE_REFUSALS;
        if output.is_empty() && terminal.waiting.is_empty() && !hears_size {
            return;
        }
        terminal.is_drawn = true;
        let acts = std::mem::take(&mut terminal.waiting);
        let (session, size) = (terminal.session, terminal.size);
        let size = std::mem::take(&mut terminal.is_size_untold).then_some(size);
        if size.is_some() && takes_size {
            // Whoever takes it is asked no more.
            terminal.size_refusals = terminal.size_refusals.saturating_add(1);
        }
        let round = Round { service: Arc::clone(&self.workspace.service), pty, lease, session, size, acts, output };
        let draw = move || -> Settle<WorkspaceScope> {
            let done = round.run();
            Box::new(move |own, _, effects| {
                own.round_done(lease, done, effects);
                None
            })
        };
        let lost = move |own: &mut Own<'_, WorkspaceScope>, _, effects: &mut Effects| {
            own.round_done(lease, (Vec::new(), size.is_some(), Vec::new()), effects);
        };
        // A terminal is nobody's but its window's, whoever is signed in and whatever engine answers.
        let round = Job::on(LaneName::Terminal, draw).within(&[]).if_lost(lost).draws_what_it_says();
        let submitted = self.submit(round);
        if submitted.is_err()
            && let Some(terminal) = self.workspace.terminals.get_mut(&lease)
        {
            terminal.is_drawn = false;
        }
    }

    /// The terminal that currently has keyboard focus in `window`, whether running or ended.
    fn focused_terminal(&self, window: WindowId, focused: Option<&str>) -> Option<LeaseId> {
        let is_there = focused == Some(TERMINAL_SCREEN_KEY) && self.rail_page(window) == Some(WorkspaceTab::Terminal);
        self.shown_terminal(window).filter(|_| is_there)
    }

    /// The terminal that hears what is typed in `window` while `focused` has the keyboard.
    pub(in crate::application) fn typed_terminal(&self, window: WindowId, focused: Option<&str>) -> Option<LeaseId> {
        let lease = self.focused_terminal(window, focused)?;
        (self.workspace.terminals.get(&lease)?.program != Program::Ended).then_some(lease)
    }

    /// Copies what is selected in the terminal `window` types in.
    fn copy_from_terminal(&mut self, window: WindowId, focused: Option<&str>) -> bool {
        let is_there = focused == Some(TERMINAL_SCREEN_KEY);
        let Some(lease) = self.shown_terminal(window).filter(|_| is_there) else { return false };
        self.act_on_screen(lease, [ScreenAct::Copy(window)]);
        true
    }

    fn key_in_terminal(
        &mut self,
        window: WindowId,
        event: &KeyEvent,
        focused: Option<&str>,
    ) -> Option<Result<(), HostError>> {
        let held = HeldKeys::from(event.mods);
        let control = as_control(event);
        let event = control.as_ref().unwrap_or(event);
        let is = |wanted: char| match &event.key {
            Key::Text(typed) => typed.chars().eq([wanted]) || typed.chars().eq([wanted.to_ascii_uppercase()]),
            Key::Command(letter) => *letter == wanted,
            _ => false,
        };
        if is('c') && (held.logo || (held.ctrl && held.shift)) {
            return self.copy_from_terminal(window, focused).then_some(Ok(()));
        }
        // Where Ctrl is the key of the window's own shortcuts, this one pastes.
        if control.is_some() && is('v') {
            return None;
        }
        let lease = self.focused_terminal(window, focused)?;
        let modes = self.workspace.service.terminal(lease).map(|shown| shown.modes).unwrap_or_default();
        let said = key_of(event).and_then(|(key, mods)| modes.key(key, mods))?;
        let interrupt = said.as_slice() == [0x03];
        Some(self.say_to_terminal(lease, &said, interrupt))
    }
}

impl DesktopHost {
    /// Hands `event` to the program of the terminal that has the keyboard in `window`. `false` for a key
    /// that is the window's or could not be delivered (in which case the refusal is recorded for the window).
    pub(crate) fn key_in_terminal(&self, window: WindowId, event: &KeyEvent, focused: Option<&str>) -> bool {
        let result = self.core.borrow_mut().key_in_terminal(window, event, focused);
        match result {
            Some(Ok(())) => true,
            Some(Err(error)) => {
                self.record_intent_result(window, Err(error));
                false
            }
            None => false,
        }
    }

    /// Hands `text` from the clipboard to the program of the terminal that has the keyboard.
    pub(crate) fn paste_in_terminal(&self, window: WindowId, text: &str, focused: Option<&str>) -> bool {
        let result = {
            let mut core = self.core.borrow_mut();
            let Some(lease) = core.focused_terminal(window, focused) else { return false };
            let modes = core.workspace.service.terminal(lease).map(|shown| shown.modes).unwrap_or_default();
            core.say_to_terminal(lease, &modes.paste(text), false)
        };
        match result {
            Ok(()) => true,
            Err(error) => {
                self.record_intent_result(window, Err(error));
                false
            }
        }
    }

    /// What the input method composes shows at the cursor of the terminal that has the keyboard, and its
    /// program hears what is committed.
    pub(crate) fn ime_in_terminal(&self, window: WindowId, event: &Ime, focused: Option<&str>) -> bool {
        let (lease, ended) = {
            let core = self.core.borrow();
            let Some(lease) = core.focused_terminal(window, focused) else { return false };
            let ended = core.workspace.terminals.get(&lease).is_none_or(|terminal| terminal.program == Program::Ended);
            (lease, ended)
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
                let result = self.core.borrow_mut().say_to_terminal(lease, text.as_bytes(), false);
                match result {
                    Ok(()) => true,
                    Err(error) => {
                        self.record_intent_result(window, Err(error));
                        false
                    }
                }
            }
            _ => taken,
        }
    }

    /// Whether the terminal of `window` has the keyboard now.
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

    /// What happened on the terminal of `window`. No press of the page is taken or refused by it, so the
    /// window goes on saying what it said.
    pub(crate) fn terminal_act(&self, window: WindowId, intent: UiIntent) {
        // How much room there is does not depend on which terminal the page showed.
        if let UiIntent::Terminal { act: TerminalAct::Fits { columns, rows }, .. } = intent {
            let started = self.core.borrow_mut().fit_terminal(window, PtySize { columns, rows });
            if started.is_err() {
                self.record_intent_result(window, started);
            }
            return;
        }
        // One that was closed meanwhile hears nothing.
        self.workspace_intent(window, intent).ok();
    }
}

#[cfg(test)]
mod tests;
