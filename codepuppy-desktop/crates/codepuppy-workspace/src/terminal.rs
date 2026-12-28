//! The screen of one terminal (writer `terminal-lease`): what its program wrote, as the cells a user
//! sees, with the lines above it, what is selected of them and the answers the program waits for. The
//! screen itself is `vt100`'s; this adds what a user and a program ask of a terminal beside it.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, PoisonError};

use codepuppy_contracts::entities::{WindowId, WorkspaceId};
use codepuppy_contracts::primitives::{LeaseGeneration, LeaseId, LeaseOwner, ResourceLease};
use codepuppy_contracts::terminal::{
    CursorShape, TerminalColor, TerminalCursor, TerminalLine, TerminalLook, TerminalPoint, TerminalRange, TerminalRun,
    TerminalView,
};
use vt100::{Cell, Color, CursorStyle, MouseProtocolEncoding, MouseProtocolMode, Parser, Screen};

use crate::{
    DomainError, FlushOutcome, MouseAct, MouseButton, MouseEncoding, MouseReports, OpenWorkspace, TerminalInput,
    TerminalKey, TerminalModes, TerminalMods, WriteStep,
};

/// Lines kept above the screen of one terminal; the oldest go first.
pub const TERMINAL_LINES: usize = 10_000;
/// Text and background of a terminal, as red, green and blue: a program may ask for them.
pub const TERMINAL_COLORS: [[u8; 3]; 2] = [[0xd4, 0xd4, 0xd8], [0x0a, 0x0b, 0x0d]];
/// Default character-cell size of a terminal before any window reports its room.
pub const DEFAULT_TERMINAL_SIZE: TerminalSize = TerminalSize { columns: 80, rows: 24 };
/// How often an idle terminal that refuses resizes is asked again before waiting for output or a new size.
pub const MAX_SIZE_REFUSALS: u8 = 3;
/// Maximum lines reported per wheel turn to a mouse- or alternate-screen-aware program.
pub const MAX_WHEEL_LINES_TOLD: i32 = 5;
/// Lines a selection extends by per step while dragging beyond the visible screen.
pub const SELECTION_LINES_BEYOND: isize = 3;

/// Deferred action applied to a [`TerminalScreen`] during its next draw round.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerminalScreenAct {
    Size(TerminalSize),
    Scroll(isize),
    ToEnd,
    Select(TerminalSelect),
    SelectBeyond(i8),
    Copy(WindowId),
    OpenLink(WindowId, TerminalPoint),
}

/// System side-effect requested by a [`TerminalScreenAct`] once evaluated against the screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TerminalScreenAsk {
    Copy(String),
    OpenLink(String),
}

/// Side-effects and reply bytes produced by one generation-checked screen draw step.
pub type DrawnScreenRound = (Vec<(WindowId, TerminalScreenAsk)>, Vec<u8>);

/// Pointer or wheel input on one terminal view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerminalPointerInput {
    Press { at: TerminalPoint, row: u16, clicks: u8, mods: TerminalMods },
    Drag { at: TerminalPoint, row: u16, beyond: i8, mods: TerminalMods },
    Release { at: TerminalPoint, row: u16, dragged: bool, open_link: bool, mods: TerminalMods },
    SecondaryPress { column: u16, row: u16 },
    Move { column: u16, row: u16 },
    Wheel { column: u16, row: u16, lines: i16, mods: TerminalMods },
}

/// Character-cell dimensions of a terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TerminalSize {
    pub columns: u16,
    pub rows: u16,
}

impl Default for TerminalSize {
    fn default() -> Self {
        DEFAULT_TERMINAL_SIZE
    }
}

/// Lifecycle state of one terminal instance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerminalPhase {
    /// Waiting for room (or running without a PTY backend).
    NotStarted,
    /// PTY open is in flight.
    Starting,
    /// PTY session is live.
    Running,
    /// Program or session ended; screen stays readable and pending input is freed.
    Ended,
}

/// Result of attempting to resize a terminal's PTY.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResizeStep {
    /// PTY accepted the new size.
    Applied,
    /// PTY has no size (e.g. pipe runner) or already ended; treat this size as settled.
    Unsupported,
    /// PTY is still booting (`WouldBlock`); retry with the latest wanted size without counting a refusal.
    NotReady,
    /// PTY refused the resize; count toward [`MAX_SIZE_REFUSALS`] and retry only the latest wanted size.
    Refused,
}

impl ResizeStep {
    /// Classifies an operating-system I/O error from a PTY resize attempt.
    pub const fn from_io_error(kind: std::io::ErrorKind) -> Self {
        use std::io::ErrorKind;
        match kind {
            ErrorKind::Unsupported => Self::Unsupported,
            ErrorKind::WouldBlock => Self::NotReady,
            _ => Self::Refused,
        }
    }
}

/// One user keyboard, paste, or IME commit input directed at a terminal instance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerminalUserInput<'a> {
    Key(TerminalKey<'a>, TerminalMods),
    Paste(&'a str),
    Commit(&'a str),
}

/// Domain verdict on an input action directed at one terminal instance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputVerdict {
    /// Accepted into the queue (and flushed as far as the PTY currently takes).
    Accepted,
    /// A write failed with unknown outcome (not replayed blindly); tell the user.
    WriteFailed,
    /// No PTY backend can run this terminal (`DomainError::TerminalNotStarted`).
    NotStarted,
    /// The terminal is already ended, or ended during this write (`DomainError::UnknownLease`).
    Ended { just_ended: bool },
}

/// Domain verdict for a wheel turn over a terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WheelAction {
    /// Program does not take wheel reports: scroll the terminal screen by this many lines.
    ScrollScreen(isize),
    /// Wheel escape sequence was routed through the terminal's input queue.
    Sent(InputVerdict),
}

/// Outcome of handling pointer or wheel input on one terminal instance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PointerOutcome {
    /// Verdict from any PTY write triggered by pointer/wheel reporting, if one occurred.
    pub verdict: Option<InputVerdict>,
    /// Whether any screen actions (selection, scroll, copy, link) are waiting for the next draw round.
    pub has_screen_work: bool,
}

/// Outcome of settling a completed draw round on a terminal instance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoundOutcome {
    /// Outcome of flushing any terminal reply bytes (such as DSR/OSC answers) produced by this round.
    pub flush: FlushOutcome,
}

/// One terminal instance: its lease (with generation), lifecycle phase, FIFO input queue, confirmed
/// and wanted sizes, pointer state, and one-shot lease release guard.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerminalInstance {
    lease: ResourceLease,
    number: usize,
    shell: Option<String>,
    phase: TerminalPhase,
    input: TerminalInput,
    /// Last size confirmed on the PTY (`None` until opened).
    has_size: Option<TerminalSize>,
    /// Latest size requested for this terminal.
    wanted_size: TerminalSize,
    /// Consecutive idle refusals for the current `wanted_size`.
    size_refusals: u8,
    /// Last `(column, row)` reported to the program for pointer deduplication.
    pointer: Option<(u16, u16)>,
    /// Queued screen actions waiting for the next draw round.
    waiting_acts: Vec<TerminalScreenAct>,
    /// Whether a background draw round is currently in flight.
    in_round: bool,
    /// Ensures the lease is released at most once.
    lease_released: bool,
}

impl TerminalInstance {
    /// Creates a new unstarted terminal under `lease`, assigning the lowest positive tab number not in `taken_numbers`.
    pub fn new(lease: ResourceLease, taken_numbers: impl IntoIterator<Item = usize>, shell: Option<String>) -> Self {
        let taken: BTreeSet<usize> = taken_numbers.into_iter().collect();
        let number = (1..).find(|candidate| !taken.contains(candidate)).unwrap_or(1);
        Self {
            lease,
            number,
            shell,
            phase: TerminalPhase::NotStarted,
            input: TerminalInput::default(),
            has_size: None,
            wanted_size: DEFAULT_TERMINAL_SIZE,
            size_refusals: 0,
            pointer: None,
            waiting_acts: Vec::new(),
            in_round: false,
            lease_released: false,
        }
    }

    pub const fn lease(&self) -> &ResourceLease {
        &self.lease
    }

    /// Window that owns this terminal's lease, if window-owned.
    pub const fn owner_window(&self) -> Option<WindowId> {
        match self.lease.owner {
            LeaseOwner::Window { id } => Some(id),
            LeaseOwner::Workspace { .. } | LeaseOwner::Application | LeaseOwner::Session { .. } => None,
        }
    }

    /// True when `window` may see and operate on this terminal (its own or workspace-owned).
    pub fn is_usable_by(&self, window: WindowId) -> bool {
        lease_usable_by(&self.lease, window)
    }

    pub const fn number(&self) -> usize {
        self.number
    }

    /// Display title used across all locales (`"Terminal N"`).
    pub fn title(&self) -> String {
        format!("Terminal {}", self.number)
    }

    pub fn shell(&self) -> Option<&str> {
        self.shell.as_deref()
    }

    pub const fn phase(&self) -> TerminalPhase {
        self.phase
    }

    pub const fn is_running(&self) -> bool {
        matches!(self.phase, TerminalPhase::Running)
    }

    pub const fn is_ended(&self) -> bool {
        matches!(self.phase, TerminalPhase::Ended)
    }

    pub const fn accepts_typing(&self) -> bool {
        !self.is_ended() && !self.lease_released
    }

    pub fn has_pending_input(&self) -> bool {
        !self.input.is_empty()
    }

    pub fn pending_input_bytes(&self) -> usize {
        self.input.pending_bytes()
    }

    pub const fn has_size(&self) -> Option<TerminalSize> {
        self.has_size
    }

    pub const fn wanted_size(&self) -> TerminalSize {
        self.wanted_size
    }

    pub const fn in_round(&self) -> bool {
        self.in_round
    }

    pub const fn is_lease_released(&self) -> bool {
        self.lease_released
    }

    pub fn matches_lease(&self, lease: &ResourceLease) -> bool {
        self.lease.lease_id == lease.lease_id && self.lease.generation == lease.generation
    }

    pub fn matches_generation(&self, generation: LeaseGeneration) -> bool {
        self.lease.generation == generation
    }

    /// Records that this terminal is starting at `size`. Without a PTY backend (`!has_pty`), updates
    /// `wanted_size` and stays `NotStarted`; otherwise transitions `NotStarted -> Starting` and returns `Some(size)`.
    pub fn begin_start(&mut self, size: TerminalSize, has_pty: bool) -> Option<TerminalSize> {
        if self.phase != TerminalPhase::NotStarted || self.lease_released {
            return None;
        }
        self.wanted_size = size;
        self.size_refusals = 0;
        if !has_pty {
            return None;
        }
        self.phase = TerminalPhase::Starting;
        Some(size)
    }

    /// Transitions a starting terminal to `Running` at `opened_size` when `generation` matches, queues
    /// a screen resize if `wanted_size` changed while `Starting`, then flushes any pre-start input.
    /// Returns `None` if superseded/released/ended, or `Some(FlushOutcome)` otherwise.
    pub fn on_opened(
        &mut self,
        generation: LeaseGeneration,
        opened_size: TerminalSize,
        write: impl FnMut(&[u8]) -> WriteStep,
    ) -> Option<FlushOutcome> {
        if self.lease.generation != generation || self.lease_released || self.phase == TerminalPhase::Ended {
            return None;
        }
        self.phase = TerminalPhase::Running;
        self.has_size = Some(opened_size);
        if self.wanted_size == opened_size {
            self.size_refusals = 0;
        } else {
            self.queue_act(TerminalScreenAct::Size(self.wanted_size));
        }
        Some(self.flush_input(write))
    }

    /// Flushes waiting input while `Running`. Transitions to `Ended` (freeing the queue) on `SessionEnded`,
    /// and preserves the originating window (falling back to the owning window) on `UnknownWrite`.
    pub fn flush_input(&mut self, write: impl FnMut(&[u8]) -> WriteStep) -> FlushOutcome {
        match self.phase {
            TerminalPhase::NotStarted | TerminalPhase::Starting => FlushOutcome::Ready,
            TerminalPhase::Ended => FlushOutcome::SessionEnded,
            TerminalPhase::Running => match self.input.flush_steps(write) {
                FlushOutcome::Ready => FlushOutcome::Ready,
                FlushOutcome::UnknownWrite(who) => FlushOutcome::UnknownWrite(who.or_else(|| self.owner_window())),
                FlushOutcome::SessionEnded => {
                    self.mark_ended();
                    FlushOutcome::SessionEnded
                }
            },
        }
    }

    /// Queues `bytes` from `window` (or places an interrupt ahead of waiting bytes, dropping the queue per
    /// today's rule) and flushes immediately if `Running`.
    pub fn accept_bytes(
        &mut self,
        window: Option<WindowId>,
        bytes: &[u8],
        interrupt: bool,
        has_pty: bool,
        write: impl FnMut(&[u8]) -> WriteStep,
    ) -> InputVerdict {
        if !has_pty {
            return InputVerdict::NotStarted;
        }
        if self.phase == TerminalPhase::Ended || self.lease_released {
            return InputVerdict::Ended { just_ended: false };
        }
        let origin = window.or_else(|| self.owner_window());
        if interrupt {
            self.input.interrupt(origin, bytes);
        } else {
            self.input.enqueue(origin, bytes);
        }
        match self.phase {
            TerminalPhase::NotStarted | TerminalPhase::Starting => InputVerdict::Accepted,
            TerminalPhase::Running => match self.flush_input(write) {
                FlushOutcome::Ready => InputVerdict::Accepted,
                FlushOutcome::UnknownWrite(_) => InputVerdict::WriteFailed,
                FlushOutcome::SessionEnded => InputVerdict::Ended { just_ended: true },
            },
            TerminalPhase::Ended => InputVerdict::Ended { just_ended: false },
        }
    }

    /// Encodes `key` under `modes` and submits it from `window`; `Ctrl+C` (`0x03`) acts as an interrupt.
    /// Returns `None` for keys that say nothing to a terminal.
    pub fn send_key(
        &mut self,
        window: Option<WindowId>,
        modes: TerminalModes,
        key: TerminalKey<'_>,
        mods: TerminalMods,
        has_pty: bool,
        write: impl FnMut(&[u8]) -> WriteStep,
    ) -> Option<InputVerdict> {
        let said = modes.key(key, mods)?;
        let interrupt = said.as_slice() == [0x03];
        Some(self.accept_bytes(window, &said, interrupt, has_pty, write))
    }

    /// Formats `text` as a paste under `modes` and submits it from `window`.
    pub fn send_paste(
        &mut self,
        window: Option<WindowId>,
        modes: TerminalModes,
        text: &str,
        has_pty: bool,
        write: impl FnMut(&[u8]) -> WriteStep,
    ) -> InputVerdict {
        self.accept_bytes(window, &modes.paste(text), false, has_pty, write)
    }

    /// Processes one keyboard, paste, or IME commit input against `shown`, clearing active selection
    /// and scrolling back to the bottom when accepted. Returns `None` for keys a terminal ignores.
    pub fn handle_user_input(
        &mut self,
        window: Option<WindowId>,
        shown: &TerminalShown,
        input: TerminalUserInput<'_>,
        has_pty: bool,
        write: impl FnMut(&[u8]) -> WriteStep,
    ) -> Option<(InputVerdict, bool)> {
        let verdict = match input {
            TerminalUserInput::Key(key, mods) => self.send_key(window, shown.modes, key, mods, has_pty, write)?,
            TerminalUserInput::Paste(text) => self.send_paste(window, shown.modes, text, has_pty, write),
            TerminalUserInput::Commit(text) => self.accept_bytes(window, text.as_bytes(), false, has_pty, write),
        };
        let has_screen_work = verdict == InputVerdict::Accepted && self.note_accepted_input(shown);
        Some((verdict, has_screen_work))
    }

    /// Deduplicates pointer motion on the same cell and submits any requested mouse report.
    fn send_pointer(
        &mut self,
        window: WindowId,
        modes: TerminalModes,
        act: MouseAct,
        at: (u16, u16, TerminalMods),
        has_pty: bool,
        write: impl FnMut(&[u8]) -> WriteStep,
    ) -> Option<InputVerdict> {
        let cell = (at.0, at.1);
        let before = self.pointer.replace(cell);
        let has_moved = !matches!(act, MouseAct::Move(_)) || before != Some(cell);
        let said = modes.mouse(act, at.0, at.1, at.2).filter(|_| has_moved)?;
        Some(self.accept_bytes(Some(window), &said, false, has_pty, write))
    }

    /// Clamps wheel lines and either reports them to the program or instructs the screen to scroll.
    fn send_wheel(
        &mut self,
        window: WindowId,
        modes: TerminalModes,
        lines: i16,
        at: (u16, u16, TerminalMods),
        has_pty: bool,
        write: impl FnMut(&[u8]) -> WriteStep,
    ) -> WheelAction {
        let down = (-i32::from(lines)).clamp(-MAX_WHEEL_LINES_TOLD, MAX_WHEEL_LINES_TOLD);
        let said = modes.wheel(down, at.0, at.1, at.2);
        if said.is_empty() {
            WheelAction::ScrollScreen(isize::from(lines))
        } else {
            WheelAction::Sent(self.accept_bytes(Some(window), &said, false, has_pty, write))
        }
    }

    /// Queues a screen action for the next draw round, coalescing intermediate [`TerminalScreenAct::Size`] steps.
    pub fn queue_act(&mut self, act: TerminalScreenAct) {
        if matches!(act, TerminalScreenAct::Size(_)) {
            self.waiting_acts.retain(|queued| !matches!(queued, TerminalScreenAct::Size(_)));
        }
        self.waiting_acts.push(act);
    }

    /// Clears active selection and scrolls back to the bottom once user input is accepted; returns whether
    /// any screen actions are now waiting.
    pub fn note_accepted_input(&mut self, shown: &TerminalShown) -> bool {
        if !shown.view.selected.is_empty() {
            self.queue_act(TerminalScreenAct::Select(TerminalSelect::Nothing));
        }
        if shown.view.scrolled > 0 {
            self.queue_act(TerminalScreenAct::ToEnd);
        }
        !self.waiting_acts.is_empty()
    }

    /// Processes pointer or wheel input against `shown`: forwards any requested report through the single
    /// input queue and queues selection/scroll/copy/link actions.
    pub fn handle_pointer(
        &mut self,
        window: WindowId,
        shown: &TerminalShown,
        input: TerminalPointerInput,
        has_pty: bool,
        mut write: impl FnMut(&[u8]) -> WriteStep,
    ) -> PointerOutcome {
        let mut verdict: Option<InputVerdict> = None;
        let mut record = |next: Option<InputVerdict>| {
            if let Some(v) = next
                && !matches!(verdict, Some(InputVerdict::Ended { just_ended: true } | InputVerdict::WriteFailed))
            {
                verdict = Some(v);
            }
        };
        let mut report = |this: &mut Self, act: MouseAct, col: u16, row: u16, mods: TerminalMods| {
            record(this.send_pointer(window, shown.modes, act, (col, row, mods), has_pty, &mut write));
        };
        match input {
            TerminalPointerInput::Press { at, row, clicks, mods } => {
                report(self, MouseAct::Press(MouseButton::Left), at.column, row, mods);
                match clicks {
                    0 | 1 => self.queue_act(TerminalScreenAct::Select(TerminalSelect::From(at))),
                    2 => {
                        self.queue_act(TerminalScreenAct::Select(TerminalSelect::Word(at)));
                        self.queue_act(TerminalScreenAct::Copy(window));
                    }
                    _ => {
                        self.queue_act(TerminalScreenAct::Select(TerminalSelect::Row(at)));
                        self.queue_act(TerminalScreenAct::Copy(window));
                    }
                }
            }
            TerminalPointerInput::Drag { at, row, beyond, mods } => {
                report(self, MouseAct::Move(Some(MouseButton::Left)), at.column, row, mods);
                let act = if beyond == 0 {
                    TerminalScreenAct::Select(TerminalSelect::To(at))
                } else {
                    TerminalScreenAct::SelectBeyond(beyond)
                };
                self.queue_act(act);
            }
            TerminalPointerInput::Release { at, row, dragged, open_link, mods } => {
                report(self, MouseAct::Release(MouseButton::Left), at.column, row, mods);
                if dragged {
                    self.queue_act(TerminalScreenAct::Copy(window));
                } else if open_link {
                    self.queue_act(TerminalScreenAct::OpenLink(window, at));
                }
            }
            TerminalPointerInput::SecondaryPress { column, row } => {
                for act in [MouseAct::Press(MouseButton::Right), MouseAct::Release(MouseButton::Right)] {
                    report(self, act, column, row, TerminalMods::default());
                }
            }
            TerminalPointerInput::Move { column, row } => {
                report(self, MouseAct::Move(None), column, row, TerminalMods::default());
            }
            TerminalPointerInput::Wheel { column, row, lines, mods } => {
                match self.send_wheel(window, shown.modes, lines, (column, row, mods), has_pty, &mut write) {
                    WheelAction::ScrollScreen(lines) => self.queue_act(TerminalScreenAct::Scroll(lines)),
                    WheelAction::Sent(v) => record(Some(v)),
                }
            }
        }
        PointerOutcome { verdict, has_screen_work: !self.waiting_acts.is_empty() }
    }

    /// Records the latest size requested for this terminal. When a running terminal's target size changed,
    /// coalesces a screen resize action and returns `true`.
    pub fn want_size(&mut self, size: TerminalSize) -> bool {
        if self.phase == TerminalPhase::Ended {
            return false;
        }
        let changed = self.wanted_size != size;
        if changed {
            self.wanted_size = size;
            self.size_refusals = 0;
        }
        let running_change = changed && self.phase == TerminalPhase::Running;
        if running_change {
            self.queue_act(TerminalScreenAct::Size(size));
        }
        running_change
    }

    /// Takes queued screen actions and starts a draw round if work is pending.
    pub fn take_round(
        &mut self,
        takes_size: bool,
        has_output: bool,
    ) -> Option<(Option<TerminalSize>, Vec<TerminalScreenAct>)> {
        let size = self.begin_round(takes_size, has_output, !self.waiting_acts.is_empty())?;
        Some((size, std::mem::take(&mut self.waiting_acts)))
    }

    /// Decides whether to start a draw round now and, if so, which size (always the LAST `wanted_size`,
    /// and only when different from `has_size`) to tell the PTY.
    pub fn begin_round(
        &mut self,
        takes_size: bool,
        has_output: bool,
        has_screen_work: bool,
    ) -> Option<Option<TerminalSize>> {
        if self.in_round {
            return None;
        }
        let needs_size = self.phase == TerminalPhase::Running && self.has_size != Some(self.wanted_size);
        let tell_size = (needs_size && (has_output || (takes_size && self.size_refusals < MAX_SIZE_REFUSALS)))
            .then_some(self.wanted_size);
        if !has_output && !has_screen_work && tell_size.is_none() {
            return None;
        }
        self.in_round = true;
        Some(tell_size)
    }

    /// Rolls back [`Self::begin_round`] when submitting the background job fails.
    pub fn cancel_round(&mut self) {
        self.in_round = false;
    }

    /// Settles a completed draw round if `generation` still matches this instance; returns `None` for
    /// stale rounds from an earlier generation reusing the same `LeaseId`.
    pub fn finish_round(
        &mut self,
        generation: LeaseGeneration,
        resize: Option<(TerminalSize, ResizeStep)>,
        answers: &[u8],
        write: impl FnMut(&[u8]) -> WriteStep,
    ) -> Option<RoundOutcome> {
        if self.lease.generation != generation {
            return None;
        }
        self.in_round = false;
        match resize {
            Some((tried, ResizeStep::Applied | ResizeStep::Unsupported)) => {
                self.has_size = Some(tried);
                if self.wanted_size == tried {
                    self.size_refusals = 0;
                }
            }
            Some((tried, ResizeStep::Refused)) => {
                if self.wanted_size == tried {
                    self.size_refusals = self.size_refusals.saturating_add(1);
                }
            }
            Some((_, ResizeStep::NotReady)) | None => {}
        }
        let flush = if !answers.is_empty() && self.phase == TerminalPhase::Running {
            self.input.enqueue(self.owner_window(), answers);
            self.flush_input(write)
        } else {
            FlushOutcome::Ready
        };
        Some(RoundOutcome { flush })
    }

    /// Marks the terminal `Ended` and frees its waiting input queue. Returns `true` only on the first
    /// transition to `Ended`.
    pub fn mark_ended(&mut self) -> bool {
        self.input.clear();
        if self.phase == TerminalPhase::Ended {
            return false;
        }
        self.phase = TerminalPhase::Ended;
        true
    }

    /// Marks the terminal ended, frees its input queue, and yields its `ResourceLease` at most once.
    pub fn take_lease_for_release(&mut self) -> Option<ResourceLease> {
        self.mark_ended();
        (!std::mem::replace(&mut self.lease_released, true)).then(|| self.lease.clone())
    }
}

/// True when `window` may see and operate on `lease` (its own or workspace-owned).
pub fn lease_usable_by(lease: &ResourceLease, window: WindowId) -> bool {
    match lease.owner {
        LeaseOwner::Window { id } => id == window,
        LeaseOwner::Workspace { .. } => true,
        LeaseOwner::Application | LeaseOwner::Session { .. } => false,
    }
}

/// Merges locally tracked `live` terminal leases with `usable_terminals_of(open, window, workspace)`,
/// deduplicating by unique `LeaseGeneration`.
pub fn merge_usable_terminals(
    live: impl IntoIterator<Item = ResourceLease>,
    open: &[OpenWorkspace],
    window: WindowId,
    workspace: &WorkspaceId,
) -> Vec<ResourceLease> {
    let mut list: Vec<ResourceLease> = live.into_iter().collect();
    let seen: BTreeSet<LeaseGeneration> = list.iter().map(|lease| lease.generation).collect();
    list.extend(
        usable_terminals_of(open, window, workspace).into_iter().filter(|lease| !seen.contains(&lease.generation)),
    );
    list
}

/// Rotates `generations` into round-robin poll order starting immediately after `last`.
pub fn poll_order(
    generations: impl IntoIterator<Item = LeaseGeneration>,
    last: Option<LeaseGeneration>,
) -> Vec<LeaseGeneration> {
    let mut order: Vec<LeaseGeneration> = generations.into_iter().collect();
    let before = order.partition_point(|g| Some(*g) <= last);
    order.rotate_left(before);
    order
}

/// Leases in `workspace` usable by `window`: its own and workspace-owned leases, never another window's.
pub fn usable_terminals_of(open: &[OpenWorkspace], window: WindowId, workspace: &WorkspaceId) -> Vec<ResourceLease> {
    open.iter()
        .find(|entry| entry.id == *workspace)
        .map(|entry| entry.terminals.iter().filter(|lease| lease_usable_by(lease, window)).cloned().collect())
        .unwrap_or_default()
}

/// Tracks which terminal instance an active IME composition belongs to, so a commit always lands in the
/// terminal where preedit began (or reports an error if it ended), never into a newly focused terminal.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TerminalComposition {
    owner: Option<ResourceLease>,
}

/// One IME event reaching a focused terminal screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerminalImeEvent<'a> {
    Preedit(&'a str),
    Commit(&'a str),
    Disabled,
}

/// Domain decision for an IME event on a focused terminal screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TerminalImeAction<'a> {
    /// Event does not belong to any terminal composition.
    Ignore,
    /// Update or clear the UI preedit overlay only; send no bytes to any PTY.
    UpdateUi,
    /// Clear the UI preedit overlay and deliver `text` to `target`.
    Commit { target: ResourceLease, text: &'a str },
}

impl TerminalComposition {
    pub fn clear(&mut self) {
        self.owner = None;
    }

    pub fn owner(&self) -> Option<&ResourceLease> {
        self.owner.as_ref()
    }

    /// Evaluates `event` against whether the UI currently shows an open terminal preedit (`has_open_ui`),
    /// the currently typeable terminal (`typed`), and the currently focused terminal (`focused`).
    pub fn handle<'a>(
        &mut self,
        event: TerminalImeEvent<'a>,
        has_open_ui: bool,
        typed: Option<ResourceLease>,
        focused: Option<ResourceLease>,
    ) -> TerminalImeAction<'a> {
        match event {
            TerminalImeEvent::Preedit("") => {
                if self.owner.take().is_some() || has_open_ui {
                    TerminalImeAction::UpdateUi
                } else {
                    TerminalImeAction::Ignore
                }
            }
            TerminalImeEvent::Preedit(_) => {
                if has_open_ui && self.owner.is_some() {
                    TerminalImeAction::UpdateUi
                } else if let Some(lease) = typed {
                    self.owner = Some(lease);
                    TerminalImeAction::UpdateUi
                } else {
                    TerminalImeAction::Ignore
                }
            }
            TerminalImeEvent::Disabled => {
                if self.owner.take().is_some() || typed.is_some() {
                    TerminalImeAction::UpdateUi
                } else {
                    TerminalImeAction::Ignore
                }
            }
            TerminalImeEvent::Commit(text) => {
                let Some(target) = self.owner.take().or(focused) else {
                    return TerminalImeAction::Ignore;
                };
                if text.is_empty() { TerminalImeAction::UpdateUi } else { TerminalImeAction::Commit { target, text } }
            }
        }
    }
}

/// Validates that `closing` is among `usable` and computes the replacement `selected_terminal` when
/// `selected` pointed at `closing` (`Some(new_selection)` if `selected` must change, `None` otherwise).
pub fn next_terminal_after_close(
    usable: &[ResourceLease],
    closing: &ResourceLease,
    selected: Option<LeaseId>,
) -> Result<Option<Option<LeaseId>>, DomainError> {
    let Some(at) = usable.iter().position(|other| other == closing) else {
        return Err(DomainError::UnknownLease);
    };
    if selected != Some(closing.lease_id) {
        return Ok(None);
    }
    let next = usable.get(at + 1).or_else(|| at.checked_sub(1).and_then(|prev| usable.get(prev))).map(|l| l.lease_id);
    Ok(Some(next))
}

/// What of a terminal a pointer selects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerminalSelect {
    /// The pointer went down here: nothing is selected, and a [`Self::To`] selects from here on.
    From(TerminalPoint),
    To(TerminalPoint),
    /// The word, path or address here.
    Word(TerminalPoint),
    /// The row here.
    Row(TerminalPoint),
    Nothing,
}

/// What the program asked for that is not on the screen.
#[derive(Debug, Default)]
struct Asked {
    answers: Vec<u8>,
    /// Lines that went from the top of those kept.
    gone: u64,
    /// Letters stand for lines and corners (`ESC ( 0`).
    draws: bool,
}

impl vt100::Callbacks for Asked {
    fn unhandled_csi(&mut self, screen: &mut Screen, first: Option<u8>, _: Option<u8>, given: &[&[u16]], last: char) {
        let number = given.first().and_then(|given| given.first()).copied().unwrap_or(0);
        match (first, last, number) {
            (None, 'n', 5) => self.answers.extend_from_slice(b"\x1b[0n"),
            (None, 'n', 6) => {
                let (row, column) = screen.cursor_position();
                let column = column.min(screen.size().1.get() - 1);
                self.answers.extend_from_slice(format!("\x1b[{};{}R", row + 1, column + 1).as_bytes());
            }
            // A VT220 with colours, as the published terminal calls itself.
            (None, 'c', 0) => self.answers.extend_from_slice(b"\x1b[?62;22c"),
            (Some(b'>'), 'c', 0) => self.answers.extend_from_slice(b"\x1b[>1;10;0c"),
            _ => {}
        }
    }

    fn unhandled_osc(&mut self, _: &mut Screen, given: &[&[u8]]) {
        let [text, background] = TERMINAL_COLORS;
        let (which, [red, green, blue]) = match given {
            [b"10", b"?"] => (10, text),
            [b"11", b"?"] => (11, background),
            _ => return,
        };
        let answer = format!("\x1b]{which};rgb:{red:02x}{red:02x}/{green:02x}{green:02x}/{blue:02x}{blue:02x}\x1b\\");
        self.answers.extend_from_slice(answer.as_bytes());
    }

    fn unhandled_escape(&mut self, _: &mut Screen, first: Option<u8>, _: Option<u8>, last: u8) {
        if first == Some(b'(') {
            self.draws = last == b'0';
        }
    }

    fn on_scroll(&mut self, _: vt100::capture::RowContents<'_>, alternate_screen: bool) {
        self.gone += u64::from(!alternate_screen);
    }
}

/// Where a program is in a sequence while its letters stand for lines.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Within {
    #[default]
    Text,
    Escape,
    /// After `ESC` and a byte one more belongs to.
    Pair,
    Control,
    /// A title or another string nobody sees.
    Hidden,
}

/// The characters the letters from `` ` `` to `~` stand for in the line drawing set of a VT100.
const DRAWN: [char; 31] = [
    '◆', '▒', '␉', '␌', '␍', '␊', '°', '±', '␤', '␋', '┘', '┐', '┌', '└', '┼', '⎺', '⎻', '─', '⎼', '⎽', '├', '┤', '┴',
    '┬', '│', '≤', '≥', 'π', '≠', '£', '·',
];

impl Within {
    /// Puts `byte` in `out`, as the character it stands for when it is a letter to be seen.
    fn draw(&mut self, byte: u8, out: &mut Vec<u8>) {
        if *self == Self::Text
            && let Some(drawn) = byte.checked_sub(b'`').and_then(|letter| DRAWN.get(usize::from(letter)))
        {
            out.extend_from_slice(drawn.encode_utf8(&mut [0; 4]).as_bytes());
            return;
        }
        *self = match (*self, byte) {
            (_, 0x1b) => Self::Escape,
            (Self::Escape, b'[') => Self::Control,
            (Self::Escape, b']' | b'P' | b'X' | b'^' | b'_') => Self::Hidden,
            (Self::Escape, 0x20..=0x2f) => Self::Pair,
            (Self::Control, 0x40..=0x7e) | (Self::Hidden, 0x07) | (Self::Text | Self::Escape | Self::Pair, _) => {
                Self::Text
            }
            (within, _) => within,
        };
        out.push(byte);
    }
}

/// One terminal's screen and the lines above it.
pub struct TerminalScreen {
    parser: Parser<Asked>,
    within: Within,
    /// The last byte written was a `(`: the next may choose a set of characters.
    after_paren: bool,
    from: Option<TerminalPoint>,
    /// First and last place selected, both of them included.
    selected: Option<(TerminalPoint, TerminalPoint)>,
    view: Arc<TerminalView>,
    /// Generation of the lease that owns this screen; prevents stale rounds from painting onto a reused `LeaseId`.
    generation: Option<LeaseGeneration>,
}

impl std::fmt::Debug for TerminalScreen {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TerminalScreen").field("view", &self.view).finish_non_exhaustive()
    }
}

impl TerminalScreen {
    pub fn new(columns: u16, rows: u16) -> Self {
        let parser = Parser::new_with_callbacks(cells(rows), cells(columns), TERMINAL_LINES, Asked::default());
        let mut screen = Self {
            parser,
            within: Within::Text,
            after_paren: false,
            from: None,
            selected: None,
            view: Arc::default(),
            generation: None,
        };
        screen.look();
        screen
    }

    /// Binds this screen to a specific lease `generation`.
    pub fn bind_generation(&mut self, generation: LeaseGeneration) {
        self.generation = Some(generation);
    }

    /// True only when this screen was explicitly bound to `generation`.
    pub fn accepts_generation(&self, generation: LeaseGeneration) -> bool {
        self.generation == Some(generation)
    }

    /// Applies one deferred [`TerminalScreenAct`] to this screen.
    pub fn apply_act(&mut self, act: TerminalScreenAct) -> Option<(WindowId, TerminalScreenAsk)> {
        match act {
            TerminalScreenAct::Size(size) => self.resize(size.columns, size.rows),
            TerminalScreenAct::Scroll(lines) => self.scroll(lines),
            TerminalScreenAct::ToEnd => self.scroll(isize::MIN),
            TerminalScreenAct::Select(select) => self.select(select),
            TerminalScreenAct::SelectBeyond(beyond) => {
                self.scroll(-SELECTION_LINES_BEYOND * isize::from(beyond));
                let view = self.look();
                let corner = if beyond < 0 {
                    TerminalPoint { line: view.first, column: 0 }
                } else {
                    let last = u64::from(view.rows.saturating_sub(1));
                    TerminalPoint { line: view.first + last, column: view.columns.saturating_sub(1) }
                };
                self.select(TerminalSelect::To(corner));
            }
            TerminalScreenAct::Copy(window) => {
                let text = self.selected_text();
                return (!text.is_empty()).then_some((window, TerminalScreenAsk::Copy(text)));
            }
            TerminalScreenAct::OpenLink(window, at) => {
                return self.link_at(at).map(|link| (window, TerminalScreenAsk::OpenLink(link)));
            }
        }
        None
    }

    /// Runs `acts` and feeds `chunks` only when `generation` still owns this screen.
    pub fn draw_round<'a>(
        &mut self,
        generation: LeaseGeneration,
        acts: impl IntoIterator<Item = TerminalScreenAct>,
        chunks: impl IntoIterator<Item = &'a [u8]>,
    ) -> Option<DrawnScreenRound> {
        if !self.accepts_generation(generation) {
            return None;
        }
        let asks = acts.into_iter().filter_map(|act| self.apply_act(act)).collect();
        let answers = chunks.into_iter().flat_map(|bytes| self.feed(bytes)).collect();
        Some((asks, answers))
    }

    /// Takes the next bytes the program wrote; they may end in the middle of anything. Returns what it is
    /// to be told. What is new is in sight, whatever was before.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<u8> {
        let was_alternate = self.parser.screen().alternate_screen();
        // The screen says which set of characters is chosen only once it has read that, so it reads up
        // to there first.
        for part in bytes.split_inclusive(|byte| std::mem::replace(&mut self.after_paren, *byte == b'(')) {
            if self.parser.callbacks().draws {
                let mut drawn = Vec::with_capacity(part.len());
                part.iter().for_each(|byte| self.within.draw(*byte, &mut drawn));
                self.parser.process(&drawn);
            } else {
                self.within = Within::Text;
                self.parser.process(part);
            }
        }
        let screen = self.parser.screen_mut();
        screen.set_scrollback(0);
        if screen.alternate_screen() != was_alternate {
            self.select(TerminalSelect::Nothing);
        }
        std::mem::take(&mut self.parser.callbacks_mut().answers)
    }

    /// Gives the screen another size. What was selected is not where it was.
    pub fn resize(&mut self, columns: u16, rows: u16) {
        self.parser.set_size(cells(rows), cells(columns));
        self.select(TerminalSelect::Nothing);
    }

    /// Moves what is in sight `lines` up, or down when they are negative, as far as there are lines.
    pub fn scroll(&mut self, lines: isize) {
        let screen = self.parser.screen_mut();
        screen.set_scrollback(screen.scrollback().saturating_add_signed(lines));
    }

    pub fn select(&mut self, select: TerminalSelect) {
        self.selected = match select {
            TerminalSelect::From(point) => {
                self.from = Some(point);
                None
            }
            TerminalSelect::To(point) => self.from.map(|from| (from.min(point), from.max(point))),
            TerminalSelect::Word(point) => self.word(point),
            TerminalSelect::Row(point) => {
                let row = self.row(point.line);
                let last = pieces(&row).filter(|piece| !piece.text.trim().is_empty()).last();
                last.map(|last| (TerminalPoint { column: 0, ..point }, TerminalPoint { column: last.last(), ..point }))
            }
            TerminalSelect::Nothing => {
                self.from = None;
                None
            }
        };
    }

    /// The word around `point`: letters, digits and what paths and addresses are made of.
    fn word(&mut self, point: TerminalPoint) -> Option<(TerminalPoint, TerminalPoint)> {
        let row = self.row(point.line);
        let is_word = |text: &str| text.starts_with(|c: char| c.is_alphanumeric() || "_-./~@+".contains(c));
        let mut word: Option<(u16, u16)> = None;
        for piece in pieces(&row) {
            let goes_on = word.filter(|(_, last)| last + 1 == piece.column);
            if !(is_word(piece.text) && goes_on.is_some()) && word.is_some_and(|(_, last)| last >= point.column) {
                break;
            }
            word = is_word(piece.text).then(|| (goes_on.map_or(piece.column, |(from, _)| from), piece.last()));
        }
        let (from, last) = word.filter(|(from, last)| (from..=last).contains(&&point.column))?;
        Some((TerminalPoint { column: from, ..point }, TerminalPoint { column: last, ..point }))
    }

    /// The selected text: a line that goes on in the next row is one line, and no line ends in blanks.
    pub fn selected_text(&mut self) -> String {
        let Some((first, last)) = self.selected else { return String::new() };
        let mut text = String::new();
        self.read(first.line, last.line, |line, row| {
            let mut next = if line == first.line { first.column } else { 0 };
            let end = if line == last.line { last.column } else { u16::MAX };
            let mut part = String::new();
            for piece in pieces(row) {
                if piece.last() < next || piece.column > end {
                    continue;
                }
                part.extend(std::iter::repeat_n(' ', usize::from(piece.column.saturating_sub(next))));
                part.push_str(piece.text);
                next = piece.last() + 1;
            }
            text.push_str(if row.wraps { &part } else { part.trim_end() });
            if line < last.line && !row.wraps {
                text.push('\n');
            }
        });
        text
    }

    /// The address at `point`, which may go on from the row above or in the one below.
    pub fn link_at(&mut self, point: TerminalPoint) -> Option<String> {
        let mut line = point.line;
        while line > 0 && self.row(line - 1).wraps {
            line -= 1;
        }
        let (mut text, mut at) = (String::new(), None);
        loop {
            let row = self.row(line);
            let mut next = 0;
            for piece in pieces(&row) {
                text.extend(std::iter::repeat_n(' ', usize::from(piece.column.saturating_sub(next))));
                next = piece.last() + 1;
                if line == point.line && (piece.column..next).contains(&point.column) {
                    at = Some(text.len());
                }
                text.push_str(piece.text);
            }
            if !row.wraps {
                break;
            }
            line += 1;
        }
        link_in(&text, at?).map(str::to_owned)
    }

    /// How the program wants keys, pastes and the pointer told.
    pub fn modes(&self) -> TerminalModes {
        let screen = self.parser.screen();
        TerminalModes {
            application_cursor: screen.application_cursor(),
            bracketed_paste: screen.bracketed_paste(),
            alternate_screen: screen.alternate_screen(),
            mouse: match screen.mouse_protocol_mode() {
                MouseProtocolMode::None => MouseReports::None,
                MouseProtocolMode::Press => MouseReports::Presses,
                MouseProtocolMode::PressRelease => MouseReports::PressesAndReleases,
                MouseProtocolMode::ButtonMotion => MouseReports::Drags,
                MouseProtocolMode::AnyMotion => MouseReports::Moves,
            },
            mouse_encoding: match screen.mouse_protocol_encoding() {
                MouseProtocolEncoding::Default => MouseEncoding::Bytes,
                MouseProtocolEncoding::Utf8 => MouseEncoding::Utf8,
                MouseProtocolEncoding::Sgr => MouseEncoding::Sgr,
            },
        }
    }

    /// What is in sight now. A row that did not change is the one of the last view.
    pub fn look(&mut self) -> Arc<TerminalView> {
        let screen = self.parser.screen();
        let (rows, columns) = screen.size();
        let (rows, columns) = (rows.get(), columns.get());
        let (above, scrolled) = (screen.scrollback_len(), screen.scrollback());
        let first = self.parser.callbacks().gone + (above - scrolled) as u64;
        let kept = |line: TerminalLine, row: u16| {
            // It may have moved up since.
            let moved = first.saturating_sub(self.view.first) + u64::from(row);
            let known = [usize::from(row), usize::try_from(moved).unwrap_or(usize::MAX)];
            let known = known.into_iter().filter_map(|row| self.view.lines.get(row)).find(|known| ***known == line);
            known.map_or_else(|| Arc::new(line), Arc::clone)
        };
        let lines = (0..rows).map(|row| kept(line_of(screen, row), row)).collect();
        let (row, column) = screen.cursor_position();
        let (shape, blinks) = match screen.cursor_style() {
            CursorStyle::Default | CursorStyle::BlinkVerticalBar => (CursorShape::Bar, true),
            CursorStyle::SteadyVerticalBar => (CursorShape::Bar, false),
            CursorStyle::BlinkBlock => (CursorShape::Block, true),
            CursorStyle::SteadyBlock => (CursorShape::Block, false),
            CursorStyle::BlinkUnderline => (CursorShape::Underline, true),
            CursorStyle::SteadyUnderline => (CursorShape::Underline, false),
        };
        let cursor = TerminalCursor { column: column.min(columns - 1), row, shape, blinks };
        let selected = self.selected.map(|(from, last)| {
            let in_sight = (0..rows).map(|row| (row, first + u64::from(row)));
            let chosen = in_sight.filter(move |(_, line)| (from.line..=last.line).contains(line));
            chosen.map(move |(row, line)| TerminalRange {
                row,
                from: if line == from.line { from.column } else { 0 },
                until: if line == last.line { (last.column + 1).min(columns) } else { columns },
            })
        });
        self.view = Arc::new(TerminalView {
            columns,
            rows,
            lines,
            first,
            cursor: (scrolled == 0 && !screen.hide_cursor()).then_some(cursor),
            selected: selected.into_iter().flatten().collect(),
            above,
            scrolled,
            hears_moves: screen.mouse_protocol_mode() == MouseProtocolMode::AnyMotion,
        });
        Arc::clone(&self.view)
    }

    /// The row `line`; an empty one when it is gone or not there yet.
    fn row(&mut self, line: u64) -> TerminalLine {
        let mut found = TerminalLine::default();
        self.read(line, line, |_, row| found = row.clone());
        found
    }

    /// Has `each` read the rows from `first` to `last`, as far as they are kept.
    fn read(&mut self, first: u64, last: u64, mut each: impl FnMut(u64, &TerminalLine)) {
        let gone = self.parser.callbacks().gone;
        let screen = self.parser.screen_mut();
        let in_sight = screen.scrollback();
        let (above, rows) = (screen.scrollback_len() as u64, u64::from(screen.size().0.get()));
        let mut line = first.max(gone);
        while line <= last && line < gone + above + rows {
            let top = (line - gone).min(above);
            screen.set_scrollback(usize::try_from(above - top).unwrap_or(0));
            let until = (gone + top + rows).min(last.saturating_add(1));
            for line in line..until {
                each(line, &line_of(screen, u16::try_from(line - gone - top).unwrap_or(u16::MAX)));
            }
            line = until;
        }
        screen.set_scrollback(in_sight);
    }
}

impl Default for TerminalScreen {
    /// As large as a terminal is taken to be before anybody saw it.
    fn default() -> Self {
        Self::new(80, 24)
    }
}

/// What is shown of a terminal, and how its program wants to hear the user.
#[derive(Clone, Debug, Default)]
pub struct TerminalShown {
    pub view: Arc<TerminalView>,
    pub modes: TerminalModes,
}

/// A terminal somebody holds. Whoever looks at it never waits for whoever changes it.
#[derive(Debug, Default)]
pub(crate) struct HeldTerminal {
    screen: Mutex<TerminalScreen>,
    shown: Mutex<TerminalShown>,
}

impl HeldTerminal {
    pub(crate) fn change<R>(&self, act: impl FnOnce(&mut TerminalScreen) -> R) -> R {
        let mut screen = self.screen.lock().unwrap_or_else(PoisonError::into_inner);
        let done = act(&mut screen);
        let shown = TerminalShown { view: screen.look(), modes: screen.modes() };
        *self.shown.lock().unwrap_or_else(PoisonError::into_inner) = shown;
        done
    }

    pub(crate) fn shown(&self) -> TerminalShown {
        self.shown.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

/// Shared handle to a terminal's screen buffer so ended tabs stay readable, scrollable, and copyable
/// after their active PTY lease has been released.
#[derive(Clone, Debug, Default)]
pub struct TerminalBuffer(Arc<HeldTerminal>);

impl TerminalBuffer {
    pub(crate) const fn from_held(held: Arc<HeldTerminal>) -> Self {
        Self(held)
    }

    pub fn change<R>(&self, act: impl FnOnce(&mut TerminalScreen) -> R) -> R {
        self.0.change(act)
    }

    pub fn shown(&self) -> TerminalShown {
        self.0.shown()
    }

    /// Binds this screen buffer to `generation` and sizes it to `size`.
    pub fn bind(&self, generation: LeaseGeneration, size: TerminalSize) {
        self.change(|screen| {
            screen.bind_generation(generation);
            screen.resize(size.columns, size.rows);
        });
    }

    /// Applies queued screen acts and drains output batches for `generation` until `has_time` is false
    /// or no more output arrives, returning all screen side-effects and terminal auto-answers.
    pub fn drain_round(
        &self,
        generation: LeaseGeneration,
        acts: Vec<TerminalScreenAct>,
        mut output: Vec<Vec<u8>>,
        mut has_time: impl FnMut() -> bool,
        mut next_output: impl FnMut() -> Vec<Vec<u8>>,
    ) -> DrawnScreenRound {
        let (mut asks, mut pending, mut all_answers) = (Vec::new(), Some(acts), Vec::new());
        while let Some((round_asks, answers)) = self.change(|screen| {
            screen.draw_round(generation, pending.take().unwrap_or_default(), output.iter().map(Vec::as_slice))
        }) {
            asks.extend(round_asks);
            all_answers.extend(answers);
            if !has_time() {
                break;
            }
            output = next_output();
            if output.is_empty() {
                break;
            }
        }
        (asks, all_answers)
    }
}

/// A terminal has at least one cell each way.
fn cells(count: u16) -> std::num::NonZeroU16 {
    std::num::NonZeroU16::new(count).unwrap_or(std::num::NonZeroU16::MIN)
}

fn color_of(color: Color) -> TerminalColor {
    match color {
        Color::Default => TerminalColor::Default,
        Color::Idx(index) => TerminalColor::Indexed(index),
        Color::Rgb(red, green, blue) => TerminalColor::Rgb(red, green, blue),
    }
}

fn look_of(cell: &Cell) -> TerminalLook {
    TerminalLook {
        foreground: color_of(cell.fgcolor()),
        background: color_of(cell.bgcolor()),
        bold: cell.bold(),
        dim: cell.dim(),
        italic: cell.italic(),
        underline: cell.underline(),
        inverse: cell.inverse(),
    }
}

/// Whether a blank in this look is seen.
fn shows_blank(look: TerminalLook) -> bool {
    look.background != TerminalColor::Default || look.inverse || look.underline
}

fn line_of(screen: &Screen, row: u16) -> TerminalLine {
    let mut runs: Vec<TerminalRun> = Vec::new();
    // Between two words of a line that goes on, a blank at the end of the row counts.
    let wraps = screen.row_wrapped(row);
    for column in 0..screen.size().1.get() {
        // A line above the screen ends where its text does.
        let Some(cell) = screen.cell(row, column) else { break };
        if cell.is_wide_continuation() {
            continue;
        }
        let text = if cell.has_contents() { cell.contents() } else { " " };
        let look = look_of(cell);
        let is_plain = text.len() == 1;
        match runs.last_mut() {
            Some(run) if is_plain && run.look == look && run.text.is_ascii() && run.column + run.columns == column => {
                run.text.push_str(text);
                run.columns += 1;
            }
            _ if text == " " && !shows_blank(look) && !(wraps && cell.has_contents()) => {}
            _ => runs.push(TerminalRun {
                column,
                columns: if cell.is_wide() { 2 } else { 1 },
                text: text.to_owned(),
                look,
            }),
        }
    }
    if let Some(run) = runs.last_mut().filter(|run| !wraps && !shows_blank(run.look) && run.text.is_ascii()) {
        run.text.truncate(run.text.trim_end().len());
        run.columns = u16::try_from(run.text.len()).unwrap_or(run.columns);
    }
    TerminalLine { runs, wraps }
}

/// What stands in one cell, or in the two a wide character takes.
#[derive(Clone, Copy)]
struct Piece<'a> {
    column: u16,
    columns: u16,
    text: &'a str,
}

impl Piece<'_> {
    /// The last column it takes.
    const fn last(&self) -> u16 {
        self.column + self.columns - 1
    }
}

fn pieces(row: &TerminalLine) -> impl Iterator<Item = Piece<'_>> {
    row.runs.iter().flat_map(|run| {
        let letters = if run.text.is_ascii() { run.text.len() } else { 0 };
        let letter =
            |at: usize| Some(Piece { column: run.column + at as u16, columns: 1, text: run.text.get(at..=at)? });
        let whole = (letters == 0).then_some(Piece { column: run.column, columns: run.columns, text: &run.text });
        (0..letters).filter_map(letter).chain(whole)
    })
}

/// What an address begins with that the user can open: a page or a letter.
const SCHEMES: [&str; 3] = ["https://", "http://", "mailto:"];

/// The address `text` has at the byte `at`. The punctuation behind one is not part of it, and one of
/// eight characters or fewer is none.
fn link_in(text: &str, at: usize) -> Option<&str> {
    let is_part = |c: char| c.is_ascii_alphanumeric() || "_-.~:/?#@!$&*+,;=%".contains(c);
    let mut from = 0;
    while let Some(rest) = text.get(from..) {
        let begins = |scheme: &&&str| rest.get(..scheme.len()).is_some_and(|start| start.eq_ignore_ascii_case(scheme));
        let Some(scheme) = SCHEMES.iter().find(begins) else {
            from += rest.chars().next()?.len_utf8();
            continue;
        };
        let end = rest.find(|c| !is_part(c)).unwrap_or(rest.len());
        let link = rest[..end].trim_end_matches(|c| ".,;!?)]".contains(c));
        if (from..from + link.len()).contains(&at) {
            return (link.len() > 8 && link.len() > scheme.len()).then_some(link);
        }
        from += end;
    }
    None
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn screen(written: &str) -> TerminalScreen {
        let mut whole = TerminalScreen::new(20, 5);
        whole.feed(written.as_bytes());
        // However the bytes are cut, they show the same.
        let mut cut = TerminalScreen::new(20, 5);
        written.as_bytes().iter().for_each(|byte| drop(cut.feed(&[*byte])));
        assert_eq!(whole.look(), cut.look());
        whole
    }

    fn rows(screen: &mut TerminalScreen) -> Vec<String> {
        screen.look().lines.iter().map(|line| line.text()).collect()
    }

    const fn at(line: u64, column: u16) -> TerminalPoint {
        TerminalPoint { line, column }
    }

    #[test]
    fn a_program_draws_on_a_screen_of_its_own_and_leaves_the_first_as_it_was() {
        let mut screen = screen("$ vim\r\n");
        let cursor = screen.look().cursor;
        // What `vim` writes to take the screen: the second one, cleared, its last row in reverse.
        screen.feed(b"\x1b[?1049h\x1b[?1h\x1b[?2004h\x1b[H\x1b[2J~\x1b[5;1H\x1b[7mfile\x1b[m\x1b[1;3Hx");
        let shown = screen.look();
        assert_eq!(rows(&mut screen), ["~ x", "", "", "", "file"]);
        let inverse = TerminalLook { inverse: true, ..TerminalLook::default() };
        let last = TerminalRun { column: 0, columns: 4, text: String::from("file"), look: inverse };
        assert_eq!((shown.lines[4].runs.as_slice(), shown.above), ([last].as_slice(), 0));
        assert_eq!(shown.cursor.map(|cursor| (cursor.column, cursor.row)), Some((3, 0)));
        let modes = screen.modes();
        assert!(modes.alternate_screen && modes.application_cursor && modes.bracketed_paste);

        screen.feed(b"\x1b[?2004l\x1b[?1l\x1b[?1049l");
        assert_eq!((rows(&mut screen)[0].as_str(), screen.look().cursor), ("$ vim", cursor));
        assert_eq!(screen.modes(), TerminalModes::default());
    }

    #[test]
    fn colours_wide_characters_and_drawn_lines_keep_their_columns() {
        let mut screen =
            screen("\x1b[1;31mred\x1b[0m \x1b[48;5;24m中\x1b[38;2;1;2;3mx\x1b[m\r\n\x1b(0lqk\x1b[2Cx\x1b(Bq");
        let shown = screen.look();
        let run = |row: usize, index: usize| {
            let run = &shown.lines[row].runs[index];
            (run.column, run.columns, run.text.clone(), run.look.foreground, run.look.background)
        };
        use TerminalColor::{Default as Own, Indexed, Rgb};
        assert_eq!(run(0, 0), (0, 3, String::from("red"), Indexed(1), Own));
        assert!(shown.lines[0].runs[0].look.bold);
        assert_eq!(run(0, 1), (4, 2, String::from("中"), Own, Indexed(24)));
        assert_eq!(run(0, 2), (6, 1, String::from("x"), Rgb(1, 2, 3), Indexed(24)));
        assert_eq!(shown.lines[1].text(), "┌─┐  │q", "letters are lines only while the program says so");
    }

    #[test]
    fn a_program_is_answered_what_it_asks_of_a_terminal() {
        let mut screen = TerminalScreen::new(20, 5);
        assert_eq!(screen.feed(b"ab\x1b[6n\x1b[5n\x1b[c"), b"\x1b[1;3R\x1b[0n\x1b[?62;22c");
        assert_eq!(screen.feed(b"\x1b]11;?\x07"), b"\x1b]11;rgb:0a0a/0b0b/0d0d\x1b\\");
        assert_eq!(screen.feed(b"plain"), b"");
    }

    #[test]
    fn lines_above_the_screen_are_kept_and_come_into_sight() {
        let mut screen = TerminalScreen::new(20, 5);
        (0..12).for_each(|line| drop(screen.feed(format!("{line}\r\n").as_bytes())));
        assert_eq!(rows(&mut screen), ["8", "9", "10", "11", ""]);
        let before = screen.look();
        assert_eq!((before.above, before.first), (8, 8));
        screen.scroll(3);
        let up = screen.look();
        assert_eq!((rows(&mut screen)[0].as_str(), up.scrolled, up.first, up.cursor), ("5", 3, 5, None));
        screen.scroll(-100);
        assert_eq!(*screen.look(), *before, "no further than the last line");
        screen.scroll(100);
        assert_eq!(rows(&mut screen)[0], "0");
        // As in the published terminal, what is new is in sight.
        screen.feed(b"12\r\n");
        let after = screen.look();
        assert_eq!((rows(&mut screen)[3].as_str(), after.scrolled), ("12", 0));
    }

    #[test]
    fn a_row_that_did_not_change_is_the_same_one() {
        let mut screen = TerminalScreen::new(20, 5);
        (0..5).for_each(|line| drop(screen.feed(format!("line {line}\r\n").as_bytes())));
        let before = screen.look();
        screen.feed(b"typed\r\n");
        let after = screen.look();
        assert!(Arc::ptr_eq(&before.lines[1], &after.lines[0]) && Arc::ptr_eq(&before.lines[3], &after.lines[2]));
        assert_eq!(after.lines[3].text(), "typed");
    }

    #[test]
    fn the_oldest_lines_go_and_the_others_keep_their_place() {
        let mut screen = TerminalScreen::new(20, 5);
        let lines: String = (0..TERMINAL_LINES + 20).map(|line| format!("{line}\r\n")).collect();
        screen.feed(lines.as_bytes());
        let shown = screen.look();
        assert_eq!((shown.above, shown.first), (TERMINAL_LINES, TERMINAL_LINES as u64 + 16));
        screen.select(TerminalSelect::Word(at(100, 0)));
        assert_eq!(screen.selected_text(), "100");
        screen.select(TerminalSelect::Word(at(3, 0)));
        assert_eq!(screen.selected_text(), "", "it is gone");
    }

    #[test]
    fn a_selection_is_the_text_between_two_places_and_stays_there() {
        let mut screen = TerminalScreen::new(20, 5);
        screen.feed("one two\r\n中文 x\r\nthree\r\n".as_bytes());
        screen.select(TerminalSelect::From(at(1, 3)));
        assert_eq!((screen.selected_text().as_str(), screen.look().selected.len()), ("", 0), "a press selects nothing");
        screen.select(TerminalSelect::To(at(0, 4)));
        assert_eq!(screen.selected_text(), "two\n中文", "backwards too");
        let ranges = [TerminalRange { row: 0, from: 4, until: 20 }, TerminalRange { row: 1, from: 0, until: 4 }];
        assert_eq!(screen.look().selected, ranges);
        (0..6).for_each(|_| drop(screen.feed(b"more\r\n")));
        assert_eq!((screen.selected_text().as_str(), screen.look().selected.len()), ("two\n中文", 0));

        screen.select(TerminalSelect::Row(at(1, 9)));
        assert_eq!(screen.selected_text(), "中文 x");
        screen.feed(b"\x1b[?1049h");
        assert_eq!(screen.selected_text(), "", "the other screen has none of it");
    }

    #[test]
    fn a_word_is_a_path_too_and_a_line_that_goes_on_is_one() {
        let mut screen = TerminalScreen::new(20, 5);
        screen.feed(b"see (src/main.rs:3) now\r\n");
        screen.select(TerminalSelect::Word(at(0, 9)));
        assert_eq!(screen.selected_text(), "src/main.rs");
        screen.select(TerminalSelect::Word(at(0, 4)));
        assert_eq!(screen.selected_text(), "", "a bracket is no word");
        screen.select(TerminalSelect::From(at(0, 0)));
        screen.select(TerminalSelect::To(at(1, 19)));
        assert_eq!(screen.selected_text(), "see (src/main.rs:3) now");
    }

    #[test]
    fn an_address_is_found_wherever_in_it_the_pointer_is() {
        let mut screen = TerminalScreen::new(20, 5);
        screen.feed(b"go HTTPS://example.com/a?b=1). http://\r\n");
        let link = Some("HTTPS://example.com/a?b=1");
        assert_eq!(screen.link_at(at(0, 3)).as_deref(), link);
        assert_eq!(screen.link_at(at(1, 6)).as_deref(), link, "it goes on in the next row");
        for (line, column) in [(0, 0), (1, 8), (1, 9), (1, 12), (3, 0)] {
            assert_eq!(screen.link_at(at(line, column)), None, "{line}:{column}");
        }
        for (said, is_link) in
            [("mailto:a@example.com", true), ("ssh://example.com/ab", false), ("tel:+8610123456", false)]
        {
            let mut screen = TerminalScreen::new(20, 5);
            screen.feed(said.as_bytes());
            assert_eq!(screen.link_at(at(0, 9)).as_deref(), is_link.then_some(said));
        }
    }

    #[test]
    fn another_size_keeps_what_was_written() {
        let mut screen = TerminalScreen::new(20, 5);
        (0..4).for_each(|line| drop(screen.feed(format!("{line}\r\n").as_bytes())));
        screen.resize(30, 3);
        let smaller = screen.look();
        assert_eq!((smaller.columns, smaller.rows, smaller.above), (30, 3, 2));
        assert_eq!(rows(&mut screen), ["2", "3", ""]);
        screen.resize(30, 5);
        assert_eq!(rows(&mut screen), ["0", "1", "2", "3", ""]);
        screen.resize(0, 0);
        assert_eq!((screen.look().columns, screen.look().rows), (1, 1));
    }

    fn lease(id: u64, generation: u64) -> ResourceLease {
        ResourceLease {
            lease_id: LeaseId::new(id),
            owner: LeaseOwner::Window { id: WindowId::new(1) },
            generation: LeaseGeneration::new(generation),
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum StateCase {
        NotStarted,
        Starting,
        Running,
        Ended,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum OpCase {
        Key,
        Paste,
        Interrupt,
        Resize,
        ChunkBackpressure,
        WriteRefused,
        ProgramEnds,
        Close,
        SecondTerminal,
    }

    fn make_in_state(state: StateCase, id: u64, gen_num: u64) -> (TerminalInstance, Vec<u8>) {
        let mut term = TerminalInstance::new(lease(id, gen_num), [], Some(String::from("zsh")));
        let mut sink = Vec::new();
        match state {
            StateCase::NotStarted => {}
            StateCase::Starting => {
                assert_eq!(term.begin_start(DEFAULT_TERMINAL_SIZE, true), Some(DEFAULT_TERMINAL_SIZE));
            }
            StateCase::Running => {
                assert_eq!(term.begin_start(DEFAULT_TERMINAL_SIZE, true), Some(DEFAULT_TERMINAL_SIZE));
                assert_eq!(
                    term.on_opened(LeaseGeneration::new(gen_num), DEFAULT_TERMINAL_SIZE, |chunk| {
                        sink.extend_from_slice(chunk);
                        WriteStep::Taken
                    }),
                    Some(FlushOutcome::Ready)
                );
            }
            StateCase::Ended => {
                term.begin_start(DEFAULT_TERMINAL_SIZE, true);
                term.on_opened(LeaseGeneration::new(gen_num), DEFAULT_TERMINAL_SIZE, |chunk| {
                    sink.extend_from_slice(chunk);
                    WriteStep::Taken
                });
                assert!(term.mark_ended());
            }
        }
        (term, sink)
    }

    /// Proof table over `(NotStarted, Starting, Running, Ended)` x `(key, paste, interrupt, resize,
    /// chunk backpressure, write refused/unknown, program ends, close, second terminal)` using ONLY the
    /// four answers the real PTY port produces (`Taken`, `NotNow`, `Unknown`, `Ended`).
    #[test]
    fn terminal_instance_state_by_operation_matrix_proves_exact_bytes_and_lifecycle() {
        let modes = TerminalModes { bracketed_paste: true, ..TerminalModes::default() };
        let win = Some(WindowId::new(1));
        let states = [StateCase::NotStarted, StateCase::Starting, StateCase::Running, StateCase::Ended];
        let ops = [
            OpCase::Key,
            OpCase::Paste,
            OpCase::Interrupt,
            OpCase::Resize,
            OpCase::ChunkBackpressure,
            OpCase::WriteRefused,
            OpCase::ProgramEnds,
            OpCase::Close,
            OpCase::SecondTerminal,
        ];

        for state in states {
            for op in ops {
                let (mut first, mut bytes_first) = make_in_state(state, 1, 1);
                let (mut second, mut bytes_second) = make_in_state(StateCase::Running, 2, 2);
                match (state, op) {
                    (StateCase::NotStarted | StateCase::Starting, OpCase::Key) => {
                        let v = first.send_key(win, modes, TerminalKey::Enter, TerminalMods::default(), true, |c| {
                            bytes_first.extend_from_slice(c);
                            WriteStep::Taken
                        });
                        assert_eq!(
                            (v, bytes_first.as_slice(), first.pending_input_bytes()),
                            (Some(InputVerdict::Accepted), b"".as_slice(), 1)
                        );
                        if state == StateCase::NotStarted {
                            first.begin_start(DEFAULT_TERMINAL_SIZE, true);
                        }
                        assert_eq!(
                            first.on_opened(LeaseGeneration::new(1), DEFAULT_TERMINAL_SIZE, |c| {
                                bytes_first.extend_from_slice(c);
                                WriteStep::Taken
                            }),
                            Some(FlushOutcome::Ready)
                        );
                        assert_eq!(
                            (bytes_first.as_slice(), bytes_second.as_slice()),
                            (b"\r".as_slice(), b"".as_slice())
                        );
                    }
                    (StateCase::Running, OpCase::Key) => {
                        let v =
                            first.send_key(win, modes, TerminalKey::Text("a"), TerminalMods::default(), true, |c| {
                                bytes_first.extend_from_slice(c);
                                WriteStep::Taken
                            });
                        assert_eq!(
                            (v, bytes_first.as_slice(), bytes_second.as_slice()),
                            (Some(InputVerdict::Accepted), b"a".as_slice(), b"".as_slice())
                        );
                    }
                    (StateCase::Ended, OpCase::Key) => {
                        let v =
                            first.send_key(win, modes, TerminalKey::Text("a"), TerminalMods::default(), true, |c| {
                                bytes_first.extend_from_slice(c);
                                WriteStep::Taken
                            });
                        assert_eq!(
                            (v, bytes_first.as_slice(), first.pending_input_bytes()),
                            (Some(InputVerdict::Ended { just_ended: false }), b"".as_slice(), 0)
                        );
                    }

                    (StateCase::NotStarted | StateCase::Starting, OpCase::Paste) => {
                        let v = first.send_paste(win, modes, "hi\n", true, |c| {
                            bytes_first.extend_from_slice(c);
                            WriteStep::Taken
                        });
                        assert_eq!((v, bytes_first.is_empty()), (InputVerdict::Accepted, true));
                        if state == StateCase::NotStarted {
                            first.begin_start(DEFAULT_TERMINAL_SIZE, true);
                        }
                        assert_eq!(
                            first.on_opened(LeaseGeneration::new(1), DEFAULT_TERMINAL_SIZE, |c| {
                                bytes_first.extend_from_slice(c);
                                WriteStep::Taken
                            }),
                            Some(FlushOutcome::Ready)
                        );
                        assert_eq!(bytes_first, b"\x1b[200~hi\r\x1b[201~");
                        assert!(bytes_second.is_empty());
                    }
                    (StateCase::Running, OpCase::Paste) => {
                        let v = first.send_paste(win, modes, "ok", true, |c| {
                            bytes_first.extend_from_slice(c);
                            WriteStep::Taken
                        });
                        assert_eq!(
                            (v, bytes_first.as_slice(), bytes_second.as_slice()),
                            (InputVerdict::Accepted, b"\x1b[200~ok\x1b[201~".as_slice(), b"".as_slice())
                        );
                    }
                    (StateCase::Ended, OpCase::Paste) => {
                        let v = first.send_paste(win, modes, "ok", true, |c| {
                            bytes_first.extend_from_slice(c);
                            WriteStep::Taken
                        });
                        assert_eq!(
                            (v, bytes_first.is_empty(), first.pending_input_bytes()),
                            (InputVerdict::Ended { just_ended: false }, true, 0)
                        );
                    }

                    (StateCase::NotStarted | StateCase::Starting, OpCase::Interrupt) => {
                        first.send_paste(win, modes, "dropped-before-start", true, |_| WriteStep::NotNow);
                        let ctrl = TerminalMods { ctrl: true, ..TerminalMods::default() };
                        let v = first.send_key(win, modes, TerminalKey::Text("c"), ctrl, true, |_| WriteStep::NotNow);
                        assert_eq!((v, first.pending_input_bytes()), (Some(InputVerdict::Accepted), 1));
                        if state == StateCase::NotStarted {
                            first.begin_start(DEFAULT_TERMINAL_SIZE, true);
                        }
                        first.on_opened(LeaseGeneration::new(1), DEFAULT_TERMINAL_SIZE, |c| {
                            bytes_first.extend_from_slice(c);
                            WriteStep::Taken
                        });
                        assert_eq!(bytes_first, [0x03]);
                    }
                    (StateCase::Running, OpCase::Interrupt) => {
                        // First 16 KiB chunk taken, second chunk waits on NotNow; Ctrl+C drops waiting tail and sends 0x03.
                        let big = vec![b'a'; crate::TERMINAL_INPUT_CHUNK + 5];
                        let mut taken_chunks = 0usize;
                        first.accept_bytes(win, &big, false, true, |c| {
                            if taken_chunks == 0 {
                                taken_chunks += 1;
                                bytes_first.extend_from_slice(c);
                                WriteStep::Taken
                            } else {
                                WriteStep::NotNow
                            }
                        });
                        assert_eq!(first.pending_input_bytes(), 5);
                        let ctrl = TerminalMods { ctrl: true, ..TerminalMods::default() };
                        let v = first.send_key(win, modes, TerminalKey::Text("c"), ctrl, true, |c| {
                            bytes_first.extend_from_slice(c);
                            WriteStep::Taken
                        });
                        assert_eq!(v, Some(InputVerdict::Accepted));
                        assert_eq!(
                            (bytes_first.len(), bytes_first.last().copied(), first.pending_input_bytes()),
                            (crate::TERMINAL_INPUT_CHUNK + 1, Some(0x03), 0)
                        );
                    }
                    (StateCase::Ended, OpCase::Interrupt) => {
                        let ctrl = TerminalMods { ctrl: true, ..TerminalMods::default() };
                        let v = first.send_key(win, modes, TerminalKey::Text("c"), ctrl, true, |c| {
                            bytes_first.extend_from_slice(c);
                            WriteStep::Taken
                        });
                        assert_eq!(
                            (v, bytes_first.is_empty()),
                            (Some(InputVerdict::Ended { just_ended: false }), true)
                        );
                    }

                    (StateCase::NotStarted, OpCase::Resize) => {
                        let [s1, s2] =
                            [TerminalSize { columns: 100, rows: 30 }, TerminalSize { columns: 120, rows: 40 }];
                        assert!(!first.want_size(s1));
                        assert_eq!(first.begin_start(s2, true), Some(s2), "starts straight in the last size");
                    }
                    (StateCase::Starting, OpCase::Resize) => {
                        let wanted = TerminalSize { columns: 120, rows: 40 };
                        let mut screen = TerminalScreen::new(80, 24);
                        screen.bind_generation(LeaseGeneration::new(1));
                        assert!(!first.want_size(wanted));
                        assert_eq!(
                            first.on_opened(LeaseGeneration::new(1), DEFAULT_TERMINAL_SIZE, |_| WriteStep::NotNow),
                            Some(FlushOutcome::Ready)
                        );
                        // Round 1: PTY refuses resize, screen still receives Size(120x40).
                        let (tell1, acts1) = first.take_round(true, false).expect("round 1 due after Starting resize");
                        assert_eq!(tell1, Some(wanted));
                        assert!(screen.draw_round(LeaseGeneration::new(1), acts1, std::iter::empty()).is_some());
                        first.finish_round(LeaseGeneration::new(1), Some((wanted, ResizeStep::Refused)), &[], |_| {
                            WriteStep::NotNow
                        });
                        // Round 2: PTY accepts resize; both PTY and screen end at 120x40.
                        let (tell2, acts2) = first.take_round(true, false).expect("round 2 retries 120x40");
                        assert_eq!((tell2, acts2.is_empty()), (Some(wanted), true));
                        first.finish_round(LeaseGeneration::new(1), Some((wanted, ResizeStep::Applied)), &[], |_| {
                            WriteStep::NotNow
                        });
                        let view = screen.look();
                        assert_eq!((first.has_size(), view.columns, view.rows), (Some(wanted), 120, 40));
                    }
                    (StateCase::Running, OpCase::Resize) => {
                        let [s1, s2, s3] = [
                            TerminalSize { columns: 100, rows: 30 },
                            TerminalSize { columns: 110, rows: 35 },
                            TerminalSize { columns: 132, rows: 42 },
                        ];
                        assert!(first.want_size(s1));
                        assert_eq!(first.begin_round(true, false, true), Some(Some(s1)));
                        first.finish_round(LeaseGeneration::new(1), Some((s1, ResizeStep::Refused)), &[], |_| {
                            WriteStep::NotNow
                        });
                        // Two more resizes before retry: ONLY the LAST size s3 is retried!
                        first.want_size(s2);
                        first.want_size(s3);
                        assert_eq!(first.begin_round(true, false, false), Some(Some(s3)));
                        first.finish_round(LeaseGeneration::new(1), Some((s3, ResizeStep::Applied)), &[], |_| {
                            WriteStep::NotNow
                        });
                        assert_eq!((first.has_size(), first.begin_round(true, false, false)), (Some(s3), None));
                    }
                    (StateCase::Ended, OpCase::Resize) => {
                        assert!(!first.want_size(TerminalSize { columns: 100, rows: 30 }));
                        assert_eq!(first.begin_round(true, false, false), None);
                    }

                    (StateCase::NotStarted | StateCase::Starting, OpCase::ChunkBackpressure) => {
                        let two_chunks = vec![b'x'; crate::TERMINAL_INPUT_CHUNK + 5];
                        first.accept_bytes(win, &two_chunks, false, true, |_| WriteStep::NotNow);
                        if state == StateCase::NotStarted {
                            first.begin_start(DEFAULT_TERMINAL_SIZE, true);
                        }
                        let mut taken_one = false;
                        assert_eq!(
                            first.on_opened(LeaseGeneration::new(1), DEFAULT_TERMINAL_SIZE, |c| {
                                if !taken_one {
                                    taken_one = true;
                                    bytes_first.extend_from_slice(c);
                                    WriteStep::Taken
                                } else {
                                    WriteStep::NotNow
                                }
                            }),
                            Some(FlushOutcome::Ready)
                        );
                        assert_eq!((bytes_first.len(), first.pending_input_bytes()), (crate::TERMINAL_INPUT_CHUNK, 5));
                        assert_eq!(
                            first.flush_input(|c| {
                                bytes_first.extend_from_slice(c);
                                WriteStep::Taken
                            }),
                            FlushOutcome::Ready
                        );
                        assert_eq!((bytes_first.as_slice(), first.pending_input_bytes()), (two_chunks.as_slice(), 0));
                    }
                    (StateCase::Running, OpCase::ChunkBackpressure) => {
                        let two_chunks = vec![b'y'; crate::TERMINAL_INPUT_CHUNK + 5];
                        let mut taken_one = false;
                        let v = first.accept_bytes(win, &two_chunks, false, true, |c| {
                            if !taken_one {
                                taken_one = true;
                                bytes_first.extend_from_slice(c);
                                WriteStep::Taken
                            } else {
                                WriteStep::NotNow
                            }
                        });
                        assert_eq!(
                            (v, bytes_first.len(), first.pending_input_bytes()),
                            (InputVerdict::Accepted, crate::TERMINAL_INPUT_CHUNK, 5)
                        );
                        first.flush_input(|c| {
                            bytes_first.extend_from_slice(c);
                            WriteStep::Taken
                        });
                        assert_eq!((bytes_first.as_slice(), first.pending_input_bytes()), (two_chunks.as_slice(), 0));
                    }
                    (StateCase::Ended, OpCase::ChunkBackpressure) => {
                        assert_eq!(first.flush_input(|_| WriteStep::Taken), FlushOutcome::SessionEnded);
                        assert!(bytes_first.is_empty());
                    }

                    (StateCase::NotStarted | StateCase::Starting, OpCase::WriteRefused) => {
                        first.accept_bytes(win, b"wait", false, true, |_| WriteStep::NotNow);
                        if state == StateCase::NotStarted {
                            first.begin_start(DEFAULT_TERMINAL_SIZE, true);
                        }
                        // Post-start UnknownWrite reports the originating window and never replays the slice.
                        assert_eq!(
                            first.on_opened(LeaseGeneration::new(1), DEFAULT_TERMINAL_SIZE, |_| WriteStep::Unknown),
                            Some(FlushOutcome::UnknownWrite(win))
                        );
                        assert_eq!((bytes_first.is_empty(), first.pending_input_bytes()), (true, 0));
                    }
                    (StateCase::Running, OpCase::WriteRefused) => {
                        let v = first.accept_bytes(win, b"keep-all", false, true, |_| WriteStep::NotNow);
                        assert_eq!(
                            (v, bytes_first.is_empty(), first.pending_input_bytes()),
                            (InputVerdict::Accepted, true, 8)
                        );
                        // Retry after NotNow delivers every byte once; Unknown reports window and never replays.
                        first.flush_input(|c| {
                            bytes_first.extend_from_slice(c);
                            WriteStep::Taken
                        });
                        assert_eq!((bytes_first.as_slice(), first.pending_input_bytes()), (b"keep-all".as_slice(), 0));
                        let u = first.accept_bytes(win, b"ambiguous", false, true, |_| WriteStep::Unknown);
                        assert_eq!((u, first.pending_input_bytes()), (InputVerdict::WriteFailed, 0));
                        // Round answer UnknownWrite also surfaces through RoundOutcome.
                        let round_u =
                            first.finish_round(LeaseGeneration::new(1), None, b"\x1b[1;1R", |_| WriteStep::Unknown);
                        assert_eq!(round_u, Some(RoundOutcome { flush: FlushOutcome::UnknownWrite(win) }));
                    }
                    (StateCase::Ended, OpCase::WriteRefused) => {
                        let v = first.accept_bytes(win, b"none", false, true, |_| WriteStep::NotNow);
                        assert_eq!(
                            (v, bytes_first.is_empty(), first.pending_input_bytes()),
                            (InputVerdict::Ended { just_ended: false }, true, 0)
                        );
                    }

                    (StateCase::NotStarted | StateCase::Starting | StateCase::Running, OpCase::ProgramEnds) => {
                        first.accept_bytes(win, b"queued", false, true, |_| WriteStep::NotNow);
                        assert!(first.mark_ended(), "transitions to Ended once");
                        assert!(!first.mark_ended(), "second mark_ended is a no-op");
                        assert_eq!((first.is_ended(), first.pending_input_bytes()), (true, 0));
                    }
                    (StateCase::Ended, OpCase::ProgramEnds) => {
                        assert!(!first.mark_ended());
                        assert_eq!(first.pending_input_bytes(), 0);
                    }

                    (_, OpCase::Close) => {
                        if state != StateCase::Ended {
                            first.accept_bytes(win, b"pending", false, true, |_| WriteStep::NotNow);
                        }
                        assert_eq!(first.take_lease_for_release(), Some(lease(1, 1)));
                        assert_eq!(first.take_lease_for_release(), None, "lease is let go once");
                        assert_eq!((first.is_ended(), first.pending_input_bytes()), (true, 0));
                    }

                    (_, OpCase::SecondTerminal) => {
                        first.accept_bytes(win, b"for-one", false, true, |_| WriteStep::NotNow);
                        second.accept_bytes(win, b"for-two", false, true, |c| {
                            bytes_second.extend_from_slice(c);
                            WriteStep::Taken
                        });
                        if state == StateCase::NotStarted {
                            first.begin_start(DEFAULT_TERMINAL_SIZE, true);
                        }
                        if matches!(state, StateCase::NotStarted | StateCase::Starting) {
                            first.on_opened(LeaseGeneration::new(1), DEFAULT_TERMINAL_SIZE, |c| {
                                bytes_first.extend_from_slice(c);
                                WriteStep::Taken
                            });
                        } else if state == StateCase::Running {
                            first.flush_input(|c| {
                                bytes_first.extend_from_slice(c);
                                WriteStep::Taken
                            });
                        }
                        let expected_first: &[u8] = if state == StateCase::Ended { b"" } else { b"for-one" };
                        assert_eq!(bytes_first.as_slice(), expected_first);
                        assert_eq!(bytes_second.as_slice(), b"for-two");

                        // Reused LeaseId(1) at generation 2 rejects late round/answers and screen output of generation 1.
                        let (mut reused, mut bytes_reused) = make_in_state(StateCase::Running, 1, 2);
                        let stale = reused.finish_round(LeaseGeneration::new(1), None, b"\x1b[1;1R", |c| {
                            bytes_reused.extend_from_slice(c);
                            WriteStep::Taken
                        });
                        assert_eq!((stale, bytes_reused.is_empty()), (None, true));
                        let mut screen = TerminalScreen::new(80, 24);
                        screen.bind_generation(LeaseGeneration::new(2));
                        assert!(!screen.accepts_generation(LeaseGeneration::new(1)));
                        assert!(screen.accepts_generation(LeaseGeneration::new(2)));
                    }
                }
            }
        }
    }

    #[test]
    fn ime_composition_stays_bound_to_its_origin_terminal_across_tab_switches() {
        let lease_a = lease(1, 1);
        let lease_b = lease(2, 2);
        let mut comp = TerminalComposition::default();
        assert_eq!(
            comp.handle(TerminalImeEvent::Preedit("ni"), false, Some(lease_a.clone()), Some(lease_a.clone())),
            TerminalImeAction::UpdateUi
        );
        assert_eq!(comp.owner(), Some(&lease_a));
        // Switching focus to B keeps the commit aimed at A (even after UI preedit overlay was cleared).
        assert_eq!(
            comp.handle(TerminalImeEvent::Commit("你"), false, Some(lease_b.clone()), Some(lease_b.clone())),
            TerminalImeAction::Commit { target: lease_a.clone(), text: "你" }
        );
        assert_eq!(comp.owner(), None);
        // Direct commit without preedit targets the focused terminal.
        assert_eq!(
            comp.handle(TerminalImeEvent::Commit("好"), false, Some(lease_b.clone()), Some(lease_b.clone())),
            TerminalImeAction::Commit { target: lease_b, text: "好" }
        );
    }
}
