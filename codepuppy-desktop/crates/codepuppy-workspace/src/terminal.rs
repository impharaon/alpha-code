//! The screen of one terminal (writer `terminal-lease`): what its program wrote, as the cells a user
//! sees, with the lines above it, what is selected of them and the answers the program waits for. The
//! screen itself is `vt100`'s; this adds what a user and a program ask of a terminal beside it.

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::ops::Range;
use std::sync::{Arc, Mutex, PoisonError};

use codepuppy_contracts::entities::{WindowId, WorkspaceId};
use codepuppy_contracts::primitives::{LeaseGeneration, LeaseId, LeaseOwner, ResourceLease};
use codepuppy_contracts::terminal::{
    CursorShape, TerminalColor, TerminalCursor, TerminalLine, TerminalLook, TerminalPoint, TerminalRange, TerminalRun,
    TerminalView,
};
use vt100::{Cell, Color, CursorStyle, MouseProtocolEncoding, MouseProtocolMode, Parser, Screen};

use crate::terminal_links::{self as links, NamedLinks};
use crate::terminal_rows::{Mark, Place, Rewrap, SPARE, write_look, write_place};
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
/// A character that takes two columns has to fit. The published terminal gets no narrower either.
pub const NARROWEST_TERMINAL: u16 = 2;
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
    /// The pointer is over this column and row of the screen, or over none.
    Point(Option<(u16, u16)>),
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
    Press {
        at: TerminalPoint,
        row: u16,
        clicks: u8,
        mods: TerminalMods,
    },
    Drag {
        at: TerminalPoint,
        row: u16,
        beyond: i8,
        mods: TerminalMods,
    },
    Release {
        at: TerminalPoint,
        row: u16,
        dragged: bool,
        open_link: bool,
        mods: TerminalMods,
    },
    SecondaryPress {
        column: u16,
        row: u16,
    },
    Move {
        column: u16,
        row: u16,
    },
    /// It is no longer over the terminal.
    Leave,
    Wheel {
        column: u16,
        row: u16,
        lines: i16,
        mods: TerminalMods,
    },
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
    /// The cell the screen was last told the pointer is over.
    pointed: Option<(u16, u16)>,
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
            pointed: None,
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

    /// Queues a screen action for the next draw round. Of sizes and of places of the pointer only the last one counts.
    pub fn queue_act(&mut self, act: TerminalScreenAct) {
        let kind = std::mem::discriminant(&act);
        if matches!(act, TerminalScreenAct::Size(_) | TerminalScreenAct::Point(_)) {
            self.waiting_acts.retain(|queued| std::mem::discriminant(queued) != kind);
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
                self.point(Some((at.column, row)));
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
                self.point(Some((column, row)));
            }
            TerminalPointerInput::Leave => self.point(None),
            TerminalPointerInput::Wheel { column, row, lines, mods } => {
                match self.send_wheel(window, shown.modes, lines, (column, row, mods), has_pty, &mut write) {
                    WheelAction::ScrollScreen(lines) => self.queue_act(TerminalScreenAct::Scroll(lines)),
                    WheelAction::Sent(v) => record(Some(v)),
                }
            }
        }
        PointerOutcome { verdict, has_screen_work: !self.waiting_acts.is_empty() }
    }

    /// Tells the screen which cell the pointer is over, if that is another one.
    fn point(&mut self, cell: Option<(u16, u16)>) {
        if std::mem::replace(&mut self.pointed, cell) != cell {
            self.queue_act(TerminalScreenAct::Point(cell));
        }
    }

    /// Records the latest size requested for this terminal. When that changed for one that has a screen to read, running
    /// or ended, coalesces a screen resize action and returns `true`.
    pub fn want_size(&mut self, size: TerminalSize) -> bool {
        let changed = self.wanted_size != size;
        if changed {
            self.wanted_size = size;
            self.size_refusals = 0;
        }
        let is_seen = changed && matches!(self.phase, TerminalPhase::Running | TerminalPhase::Ended);
        if is_seen {
            self.queue_act(TerminalScreenAct::Size(size));
        }
        is_seen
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
    links: NamedLinks,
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
        if let [b"8", params, address @ ..] = given {
            return self.links.begin(params, address);
        }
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

/// Where a program is in a sequence, as the reader of the screen has it, while its letters stand for lines or it writes
/// in a link.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Within {
    #[default]
    Text,
    Escape,
    /// After `ESC` and a byte one more belongs to.
    Pair,
    Control,
    /// A title or an address, which a bell ends too.
    Named,
    /// Another string nobody sees.
    Hidden,
}

/// The characters the letters from `` ` `` to `~` stand for in the line drawing set of a VT100.
const DRAWN: [char; 31] = [
    '◆', '▒', '␉', '␌', '␍', '␊', '°', '±', '␤', '␋', '┘', '┐', '┌', '└', '┼', '⎺', '⎻', '─', '⎼', '⎽', '├', '┤', '┴',
    '┬', '│', '≤', '≥', 'π', '≠', '£', '·',
];

/// What ends a string: the screen knows of a link, or of its end, behind one of these.
const ENDS: [u8; 4] = [0x07, 0x18, 0x1a, 0x1b];

impl Within {
    /// Where it is behind `character`.
    const fn after(self, character: char) -> Self {
        match (self, character) {
            (_, '\x1b') => Self::Escape,
            (_, '\x18' | '\x1a') => Self::Text,
            (Self::Escape, '[') => Self::Control,
            (Self::Escape, ']') => Self::Named,
            (Self::Escape, 'P' | 'X' | '^' | '_') => Self::Hidden,
            (Self::Escape, ' '..='/') => Self::Pair,
            (Self::Escape | Self::Pair, '0'..='~') | (Self::Control, '@'..='~') | (Self::Named, '\x07') => Self::Text,
            (within, _) => within,
        }
    }
}

/// Cells next to each other: their line, and the first and last column.
type InLine = (u64, u16, u16);

/// One terminal's screen and the lines above it.
pub struct TerminalScreen {
    parser: Parser<Asked>,
    within: Within,
    /// The last byte written was a `(`: the next may choose a set of characters.
    after_paren: bool,
    /// The first bytes of a character whose others did not arrive yet.
    cut: Vec<u8>,
    /// The link of the last character, whose cell has no number yet: an accent may follow.
    unnumbered: Option<u64>,
    from: Option<TerminalPoint>,
    /// First and last place selected, both of them included.
    selected: Option<(TerminalPoint, TerminalPoint)>,
    /// The column and row in sight the pointer is over.
    pointed: Option<(u16, u16)>,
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
        let columns = cells(columns.max(NARROWEST_TERMINAL));
        let parser = Parser::new_with_callbacks(cells(rows), columns, TERMINAL_LINES, Asked::default());
        let mut screen = Self {
            parser,
            within: Within::Text,
            after_paren: false,
            cut: Vec::new(),
            unnumbered: None,
            from: None,
            selected: None,
            pointed: None,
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
            TerminalScreenAct::Point(cell) => self.pointed = cell,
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
        // The screen says which set of characters is chosen, and which link is open, only once it has read that, so it
        // reads up to there first.
        let mut after_paren = std::mem::take(&mut self.after_paren);
        let is_end = |byte: &u8| std::mem::replace(&mut after_paren, *byte == b'(') || ENDS.contains(byte);
        bytes.split_inclusive(is_end).for_each(|part| self.show(part));
        self.after_paren = after_paren;
        if self.parser.callbacks().links.is_full() {
            self.forget_links();
        }
        let screen = self.parser.screen_mut();
        screen.set_scrollback(0);
        if screen.alternate_screen() != was_alternate {
            self.select(TerminalSelect::Nothing);
        }
        std::mem::take(&mut self.parser.callbacks_mut().answers)
    }

    /// Has the screen read `bytes`. By itself it does not note that a line goes on in the next row when what goes there is
    /// a character of two columns that found one left: that column is filled first.
    fn show(&mut self, bytes: &[u8]) {
        let asked = self.parser.callbacks();
        let is_followed = asked.draws || asked.links.open().is_some();
        if !is_followed {
            // When it is from here on, this is where the program is.
            self.within = if bytes.ends_with(b"\x1b") { Within::Escape } else { Within::Text };
            if self.cut.is_empty() && bytes.is_ascii() {
                return self.parser.process(bytes);
            }
        }
        let mut whole = std::mem::take(&mut self.cut);
        whole.extend_from_slice(bytes);
        self.cut = whole.split_off(whole.len() - unfinished(&whole));
        for part in whole.utf8_chunks() {
            let (text, mut shown) = (part.valid(), 0);
            for (at, character) in text.char_indices().filter(|(_, character)| is_followed || !character.is_ascii()) {
                self.parser.process(&text.as_bytes()[shown..at]);
                shown = at;
                if links::is_digit(character) {
                    // Nobody would see it, and it is none of ours.
                    shown += character.len_utf8();
                    continue;
                }
                if is_followed && let Some(line) = self.follow(character) {
                    self.parser.process(line.encode_utf8(&mut [0; 4]).as_bytes());
                    shown += character.len_utf8();
                    continue;
                }
                let screen = self.parser.screen();
                if screen.cursor_position().1 + 1 == screen.size().1.get() && columns_of(character) == 2 {
                    self.parser.process(SPARE.encode_utf8(&mut [0; 4]).as_bytes());
                }
            }
            self.parser.process(&text.as_bytes()[shown..]);
            self.parser.process(part.invalid());
        }
    }

    /// Follows the program to `character`, which is the next one the screen reads. Returns the line it stands for, if it
    /// does. In a link each cell gets the number of it, behind all that belongs to its character. What the screen repeats
    /// by itself (`CSI b`) gets none.
    fn follow(&mut self, character: char) -> Option<char> {
        let was = self.within;
        self.within = was.after(character);
        let is_seen = was == Within::Text && !character.is_control();
        let letter = u8::try_from(character).ok().and_then(|letter| letter.checked_sub(b'`'));
        let line = letter.and_then(|letter| DRAWN.get(usize::from(letter)));
        let line = line.filter(|_| is_seen && self.parser.callbacks().draws).copied();
        let has_cell = is_seen && (character.is_ascii() || columns_of(character) > 0);
        if has_cell || !is_seen {
            self.number();
        }
        if (was, character) == (Within::Escape, 'c') {
            // The program begins anew.
            self.parser.callbacks_mut().links.end();
        }
        if has_cell {
            self.unnumbered = self.parser.callbacks().links.open();
        }
        line
    }

    /// Gives the last cell the number of its link, if it is to have one.
    fn number(&mut self) {
        if let Some(link) = self.unnumbered.take() {
            self.parser.process(links::digits(link).as_bytes());
        }
    }

    /// Forgets the addresses of what is not there any more, on either screen or above.
    fn forget_links(&mut self) {
        // As for another width, the reader may be in the middle of a sequence.
        let mut last = Parser::new(cells(1), cells(1), 0);
        std::mem::swap(last.screen_mut(), self.parser.screen_mut());
        let (other, back) = (b"\x1b[?47h", b"\x1b[?47l");
        let turns = if last.screen().alternate_screen() { [back, other] } else { [other, back] };
        let mut used = BTreeSet::new();
        for turn in turns {
            each_row(last.screen_mut(), 0, usize::MAX, numbered_line_of, |_, line| {
                used.extend(line.runs.iter().filter_map(|run| links::number_in(&run.text)));
            });
            last.process(turn);
        }
        std::mem::swap(last.screen_mut(), self.parser.screen_mut());
        self.parser.callbacks_mut().links.keep(&used);
    }

    /// Gives the screen another size. In another width its lines are cut anew, and those above it; what was selected and
    /// what was in sight stay so. A second screen is only cut off or filled up: its program draws it again.
    pub fn resize(&mut self, columns: u16, rows: u16) {
        self.number();
        let columns = columns.max(NARROWEST_TERMINAL);
        let screen = self.parser.screen();
        let (had, scrolled) = (screen.size().1, screen.scrollback());
        // Its last column has a character, and the next one goes to the next row.
        let is_full = screen.cursor_position().1 >= had.get();
        let top = self.first();
        self.parser.set_size(cells(rows), had);
        let top = if columns != had.get() || is_full { self.rewrap(columns, is_full, top) } else { top };
        if scrolled > 0 {
            let gone = self.parser.callbacks().gone;
            let screen = self.parser.screen_mut();
            let above = usize::try_from(top.saturating_sub(gone)).unwrap_or(usize::MAX);
            screen.set_scrollback(screen.scrollback_len().saturating_sub(above));
        }
    }

    /// Puts the lines in rows of `columns`, on a new screen for which everything else is as on the last, and returns
    /// where the line `top` is now. Of the lines above none gets lost for want of room: only new ones push them out.
    fn rewrap(&mut self, columns: u16, is_full: bool, top: u64) -> u64 {
        // Another reader speaks to the screen: this one may be in the middle of a sequence.
        let mut last = Parser::new(cells(1), cells(1), 0);
        std::mem::swap(last.screen_mut(), self.parser.screen_mut());
        let screen = last.screen();
        let ((rows, had), is_second) = (screen.size(), screen.alternate_screen());
        let (rows, look, modes) = (rows.get(), screen.attributes_formatted(), screen.input_mode_formatted());
        let hides = screen.hide_cursor();
        // Where it is, and where it returns to.
        let cursors = |last: &mut Parser| {
            let at = last.screen().cursor_position();
            last.process(b"\x1b8");
            [at, last.screen().cursor_position()]
        };
        let second = is_second.then(|| {
            let lines: Vec<TerminalLine> = (0..rows).map(|row| numbered_line_of(last.screen(), row)).collect();
            let cursors = cursors(&mut last);
            last.process(b"\x1b[?47l");
            (lines, cursors)
        });
        let [(row, column), kept] = cursors(&mut last);
        let kept_look = last.screen().attributes_formatted();

        let (gone, above) = (self.parser.callbacks().gone, last.screen().scrollback_len());
        let on_screen = |(row, column): (u16, u16)| Place { row: above + usize::from(row), column };
        let column = if is_full && !is_second { had.get() } else { column };
        let of_line = |line: u64, column| match line.checked_sub(gone) {
            Some(row) => Mark::at(Place { row: usize::try_from(row).unwrap_or(usize::MAX), column }),
            None => Mark::at(Place::default()),
        };
        let of_point =
            |point: Option<TerminalPoint>| point.map_or(Mark::at(Place::default()), |at| of_line(at.line, at.column));
        let selected =
            [self.from, self.selected.map(|(from, _)| from), self.selected.map(|(_, last)| last)].map(of_point);
        let [from, first, until] = selected;
        let cursor = Mark::cursor(on_screen((row, column)));
        let marks =
            [cursor, Mark::at(on_screen(kept)), Mark::at(on_screen((0, 0))), of_line(top, 0), from, first, until];
        let mut made = Rewrap::new(columns, marks);
        let is_written = |row: &u16| !line_of(last.screen(), *row).runs.is_empty();
        let used = (row..rows).rev().find(is_written).unwrap_or(row);
        each_row(last.screen_mut(), 0, above + usize::from(used), numbered_line_of, |_, line| made.take(line));

        // The cursor stays as far from the bottom as it was, but for the rows its lines take more than before.
        let [cursor, _, start, ..] = made.places();
        let grown = (cursor.row - start.row).saturating_sub(usize::from(row));
        let below = usize::from(rows - 1 - row).saturating_sub(grown);
        let empty = (cursor.row + below).saturating_sub(made.last_row());
        let (mut text, total, [cursor, kept, _, top, from, first, until]) = made.end(empty);
        let above = total.saturating_sub(usize::from(rows));
        let on_screen =
            |place: Place| Place { row: place.row.saturating_sub(above), column: place.column.min(columns - 1) };
        write_place(&mut text, on_screen(kept));
        text.push_str(&kept_look);
        text.push_str("\x1b7");
        write_place(&mut text, on_screen(cursor));
        if let Some((lines, [at, kept])) = second {
            text.push_str("\x1b[?47h");
            for (row, line) in lines.iter().enumerate() {
                for piece in pieces(line).filter(|piece| piece.last() < columns) {
                    write_place(&mut text, Place { row, column: piece.column });
                    write_look(&mut text, piece.look);
                    text.push_str(piece.text);
                }
            }
            let place = |(row, column): (u16, u16)| Place { row: usize::from(row), column: column.min(columns - 1) };
            write_place(&mut text, place(kept));
            text.push_str(&kept_look);
            text.push_str("\x1b7");
            write_place(&mut text, place(at));
        }
        for part in [look.as_str(), modes.as_str(), if hides { "\x1b[?25l" } else { "" }] {
            text.push_str(part);
        }
        let mut new = Parser::new(cells(rows), cells(columns), above.max(TERMINAL_LINES));
        new.process(text.as_bytes());
        std::mem::swap(new.screen_mut(), self.parser.screen_mut());
        let point = |place: Place| TerminalPoint { line: gone + place.row as u64, column: place.column };
        self.from = self.from.filter(|_| !is_second).map(|_| point(from));
        self.selected = self.selected.filter(|_| !is_second).map(|_| (point(first), point(until)));
        point(top).line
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

    /// The address at `point` that the user can open.
    pub fn link_at(&mut self, point: TerminalPoint) -> Option<String> {
        self.link(point).map(|(link, _)| link)
    }

    /// The address at `point`, and the cells of it: a line, and the first and last column there. Where a program named one,
    /// it is that, whatever stands there.
    fn link(&mut self, point: TerminalPoint) -> Option<(String, Vec<InLine>)> {
        let mut link = None;
        self.each_numbered(point.line, 1, |(_, from, last), number, _| {
            link = link.or((from..=last).contains(&point.column).then_some(number));
        });
        let named = link.and_then(|link| Some((link, self.parser.callbacks().links.address(link)?)));
        let Some((link, address)) = named else { return self.written_link(point) };
        let address = can_open(address).then(|| address.to_owned())?;
        let (first, rows) = (self.first(), self.parser.screen().size().0.get());
        let mut cells = Vec::new();
        self.each_numbered(first, rows, |cell, number, links| {
            cells.extend(links.is_same(link, number).then_some(cell));
        });
        Some((address, joined(cells)))
    }

    /// The address that is written at `point`, which may go on from the row above or in the one below, and its cells.
    fn written_link(&mut self, point: TerminalPoint) -> Option<(String, Vec<InLine>)> {
        // A row with another character than those of an address: none goes through it.
        let ends = |row: &TerminalLine| pieces(row).any(|piece| !piece.text.chars().all(is_of_link));
        let (mut line, mut row) = (point.line, self.row(point.line));
        while line > 0 {
            let above = self.row(line - 1);
            if !above.wraps {
                break;
            }
            (line, row) = (line - 1, above);
            if ends(&row) {
                break;
            }
        }
        let (mut text, mut at, mut cells) = (String::new(), None, Vec::new());
        loop {
            let mut next = 0;
            for piece in pieces(&row) {
                text.extend(std::iter::repeat_n(' ', usize::from(piece.column.saturating_sub(next))));
                next = piece.last() + 1;
                if line == point.line && (piece.column..next).contains(&point.column) {
                    at = Some(text.len());
                }
                cells.push((text.len(), line, piece.column, piece.last()));
                text.push_str(piece.text);
            }
            if !row.wraps || (line > point.line && ends(&row)) {
                break;
            }
            line += 1;
            row = self.row(line);
        }
        let found = link_in(&text, at?)?;
        let cells = cells.into_iter().filter(|(at, ..)| found.contains(at));
        let cells = joined(cells.map(|(_, line, from, last)| (line, from, last)));
        Some((text[found].to_owned(), cells))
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
        let link = self.pointed_link();
        let screen = self.parser.screen();
        let (rows, columns) = screen.size();
        let (rows, columns) = (rows.get(), columns.get());
        let (above, scrolled) = (screen.scrollback_len(), screen.scrollback());
        let first = self.first();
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
            link,
        });
        Arc::clone(&self.view)
    }

    /// The address under the pointer, as far as it is in sight.
    fn pointed_link(&mut self) -> Vec<TerminalRange> {
        let screen = self.parser.screen();
        let (rows, first) = (u64::from(screen.size().0.get()), self.first());
        let Some((column, row)) = self.pointed.filter(|(_, row)| u64::from(*row) < rows) else { return Vec::new() };
        let found = self.link(TerminalPoint { line: first + u64::from(row), column });
        let ranges = found.into_iter().flat_map(|(_, ranges)| ranges);
        let in_sight = |(line, from, last): InLine| {
            let row = line.checked_sub(first).filter(|row| *row < rows)?;
            Some(TerminalRange { row: u16::try_from(row).ok()?, from, until: last + 1 })
        };
        ranges.filter_map(in_sight).collect()
    }

    /// Has `each` hear of every cell with the number of a link in the `rows` lines from `first` on.
    fn each_numbered(&mut self, first: u64, rows: u16, mut each: impl FnMut(InLine, u64, &NamedLinks)) {
        let (screen, asked) = self.parser.screen_and_callbacks_mut();
        let Some(row) = first.checked_sub(asked.gone).and_then(|row| usize::try_from(row).ok()) else { return };
        each_row(screen, row, row.saturating_add(usize::from(rows) - 1), numbered_line_of, |row, line| {
            for piece in pieces(line) {
                if let Some(number) = links::number_in(piece.text) {
                    each((asked.gone + row as u64, piece.column, piece.last()), number, &asked.links);
                }
            }
        });
    }

    /// The first line in sight.
    fn first(&self) -> u64 {
        let screen = self.parser.screen();
        self.parser.callbacks().gone + (screen.scrollback_len() - screen.scrollback()) as u64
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
        let row_of = |line: u64| usize::try_from(line.saturating_sub(gone)).unwrap_or(usize::MAX);
        if last >= gone {
            let each = |row: usize, line: &TerminalLine| each(gone + row as u64, line);
            each_row(self.parser.screen_mut(), row_of(first), row_of(last), line_of, each);
        }
    }
}

/// Has `each` read the rows of `screen` from `first` to `last`, counted from the first one above it, as far as there are,
/// each as `read` has it.
fn each_row(
    screen: &mut Screen,
    first: usize,
    last: usize,
    read: fn(&Screen, u16) -> TerminalLine,
    mut each: impl FnMut(usize, &TerminalLine),
) {
    let in_sight = screen.scrollback();
    let (above, rows) = (screen.scrollback_len(), usize::from(screen.size().0.get()));
    let (mut next, end) = (first, last.saturating_add(1).min(above + rows));
    while next < end {
        let top = next.min(above);
        screen.set_scrollback(above - top);
        let until = (top + rows).min(end);
        for row in next..until {
            each(row, &read(screen, u16::try_from(row - top).unwrap_or(u16::MAX)));
        }
        next = until;
    }
    screen.set_scrollback(in_sight);
}

/// How many bytes at the end of `bytes` begin a character that goes on.
fn unfinished(bytes: &[u8]) -> usize {
    let begins = |byte: &u8| !(0x80..0xc0).contains(byte);
    let Some(back) = bytes.iter().rev().take(4).position(begins).map(|at| at + 1) else { return 0 };
    let takes = match bytes[bytes.len() - back] {
        0xc2..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf4 => 4,
        _ => 1,
    };
    if takes > back { back } else { 0 }
}

/// How many columns the screen gives `character`: none when it belongs to the one before it.
fn columns_of(character: char) -> u16 {
    let mut screen = Parser::new(cells(1), cells(4), 0);
    screen.process(b"x");
    screen.process(character.encode_utf8(&mut [0; 4]).as_bytes());
    screen.screen().cursor_position().1 - 1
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

/// The row as it is seen.
fn line_of(screen: &Screen, row: u16) -> TerminalLine {
    read_line(screen, row, false)
}

/// The row with the number of its link in the text of every cell that has one.
fn numbered_line_of(screen: &Screen, row: u16) -> TerminalLine {
    read_line(screen, row, true)
}

fn read_line(screen: &Screen, row: u16, has_numbers: bool) -> TerminalLine {
    let mut runs: Vec<TerminalRun> = Vec::new();
    // Between two words of a line that goes on, a blank at the end of the row counts.
    let wraps = screen.row_wrapped(row);
    for column in 0..screen.size().1.get() {
        // A line above the screen ends where its text does.
        let Some(cell) = screen.cell(row, column) else { break };
        if cell.is_wide_continuation() || cell.contents().starts_with(SPARE) {
            continue;
        }
        let text = match cell.contents() {
            "" => Cow::Borrowed(" "),
            contents if has_numbers => Cow::Borrowed(contents),
            contents => links::seen(contents),
        };
        let look = look_of(cell);
        let is_plain = text.len() == 1;
        match runs.last_mut() {
            Some(run) if is_plain && run.look == look && run.text.is_ascii() && run.column + run.columns == column => {
                run.text.push_str(&text);
                run.columns += 1;
            }
            _ if text == " " && !shows_blank(look) && !(wraps && cell.has_contents()) => {}
            _ => runs.push(TerminalRun {
                column,
                columns: if cell.is_wide() { 2 } else { 1 },
                text: text.into_owned(),
                look,
            }),
        }
    }
    // Nor does a blank at the end count that is in a link.
    while !wraps && runs.pop_if(|run| links::seen(&run.text) == " " && !shows_blank(run.look)).is_some() {}
    if let Some(run) = runs.last_mut().filter(|run| !wraps && !shows_blank(run.look) && run.text.is_ascii()) {
        run.text.truncate(run.text.trim_end().len());
        run.columns = u16::try_from(run.text.len()).unwrap_or(run.columns);
    }
    TerminalLine { runs, wraps }
}

/// What stands in one cell, or in the two a wide character takes.
#[derive(Clone, Copy)]
pub(crate) struct Piece<'a> {
    pub(crate) column: u16,
    pub(crate) columns: u16,
    pub(crate) text: &'a str,
    pub(crate) look: TerminalLook,
}

impl Piece<'_> {
    /// The last column it takes.
    pub(crate) const fn last(&self) -> u16 {
        self.column + self.columns - 1
    }
}

pub(crate) fn pieces(row: &TerminalLine) -> impl Iterator<Item = Piece<'_>> {
    row.runs.iter().flat_map(|run| {
        let letters = if run.text.is_ascii() { run.text.len() } else { 0 };
        let look = run.look;
        let letter = move |at: usize| {
            Some(Piece { column: run.column + at as u16, columns: 1, text: run.text.get(at..=at)?, look })
        };
        let whole = (letters == 0).then_some(Piece { column: run.column, columns: run.columns, text: &run.text, look });
        (0..letters).filter_map(letter).chain(whole)
    })
}

/// What an address begins with that the user can open: a page or a letter.
const SCHEMES: [&str; 3] = ["https://", "http://", "mailto:"];

/// Which of [`SCHEMES`] `text` begins with.
fn scheme_of(text: &str) -> Option<&'static str> {
    let begins = |scheme: &&&str| text.get(..scheme.len()).is_some_and(|start| start.eq_ignore_ascii_case(scheme));
    SCHEMES.iter().find(begins).copied()
}

/// Whether the user can open an address a program gave.
fn can_open(address: &str) -> bool {
    scheme_of(address).is_some_and(|scheme| address.len() > scheme.len())
}

/// Cells next to each other as one.
fn joined(cells: impl IntoIterator<Item = InLine>) -> Vec<InLine> {
    let mut joined: Vec<InLine> = Vec::new();
    for (line, from, last) in cells {
        match joined.last_mut().filter(|before| before.0 == line && before.2 + 1 == from) {
            Some(before) => before.2 = last,
            None => joined.push((line, from, last)),
        }
    }
    joined
}

const fn is_of_link(c: char) -> bool {
    c.is_ascii_alphanumeric()
        || matches!(
            c,
            '_' | '-' | '.' | '~' | ':' | '/' | '?' | '#' | '@' | '!' | '$' | '&' | '*' | '+' | ',' | ';' | '=' | '%'
        )
}

/// Where in `text` the address is that has the byte `at`. The punctuation behind one is not part of it, and one of
/// eight characters or fewer is none.
fn link_in(text: &str, at: usize) -> Option<Range<usize>> {
    let mut from = 0;
    while let Some(rest) = text.get(from..) {
        let Some(scheme) = scheme_of(rest) else {
            from += rest.chars().next()?.len_utf8();
            continue;
        };
        let end = rest.find(|c| !is_of_link(c)).unwrap_or(rest.len());
        let link = rest[..end].trim_end_matches(|c| ".,;!?)]".contains(c));
        let place = from..from + link.len();
        if place.contains(&at) {
            return (link.len() > 8 && link.len() > scheme.len()).then_some(place);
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
        assert_eq!(addresses(&mut whole), addresses(&mut cut));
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
        assert_eq!((screen.look().columns, screen.look().rows), (NARROWEST_TERMINAL, 1));
    }

    /// All rows, how many of them are above the screen, and the row and column of the cursor there.
    fn whole(screen: &mut TerminalScreen) -> (Vec<String>, usize, Option<(u16, u16)>) {
        let above = screen.look().above;
        let mut all = Vec::new();
        screen.read(0, u64::MAX, |_, line| all.push(line.text()));
        (all, above, screen.look().cursor.map(|cursor| (cursor.row, cursor.column)))
    }

    /// The rows and the cursor are those of the core of the published terminal (`ghostty-web` 83c0a07, asked with the same
    /// bytes and the same sizes).
    #[test]
    fn in_another_width_lines_are_cut_anew_as_in_the_published_terminal() {
        type Sizes<'a> = &'a [((u16, u16), &'a [&'a str], usize, (u16, u16))];
        let path = "/usr/local/lib/node_modules/some/long/path\r\n$ ls";
        let path_sizes: Sizes = &[
            ((20, 5), &["/usr/local/lib/node_", "modules/some/long/pa", "th", "$ ls", ""], 0, (3, 4)),
            ((12, 5), &["/usr/local/l", "ib/node_modu", "les/some/lon", "g/path", "$ ls"], 0, (4, 4)),
            ((30, 5), &["/usr/local/lib/node_modules/so", "me/long/path", "$ ls", "", ""], 0, (2, 4)),
            ((20, 5), &["/usr/local/lib/node_", "modules/some/long/pa", "th", "$ ls", ""], 0, (3, 4)),
        ];
        let chinese = "这是一段很长的中文文字需要换行显示\r\n$ ";
        let chinese_sizes: Sizes = &[
            ((20, 5), &["这是一段很长的中文文", "字需要换行显示", "$", "", ""], 0, (2, 2)),
            ((11, 5), &["这是一段很", "长的中文文", "字需要换行", "显示", "$"], 0, (4, 2)),
            ((7, 5), &["这是一", "段很长", "的中文", "文字需", "要换行", "显示", "$"], 2, (4, 2)),
            ((20, 5), &["这是一段很长的中文文", "字需要换行显示", "$", "", ""], 0, (2, 2)),
        ];
        // A cleared screen stays below the lines above it.
        let cleared = "1\r\n2\r\n3\r\n4\r\n5\r\n6\r\n7\r\n\x1b[H\x1b[2J$ abcdefg";
        let cleared_sizes: Sizes = &[
            ((10, 5), &["1", "2", "3", "$ abcdefg", "", "", "", ""], 3, (0, 9)),
            ((5, 5), &["1", "2", "3", "$ abc", "defg", "", "", ""], 3, (1, 4)),
            ((10, 5), &["1", "2", "3", "$ abcdefg", "", "", ""], 2, (1, 9)),
        ];
        let within = "$ abcdefghijklmno\x1b[A\x1b[3D";
        let within_sizes: Sizes = &[
            ((10, 5), &["$ abcdefgh", "ijklmno", "", "", ""], 0, (0, 4)),
            ((5, 5), &["$ abc", "defgh", "ijklm", "no", ""], 0, (0, 4)),
            ((17, 5), &["$ abcdefghijklmno", "", "", "", ""], 0, (0, 4)),
        ];
        let full = "h1\r\nh2\r\nh3\r\naaaaaaaaaabbbbb\r\n$ x";
        let full_sizes: Sizes = &[
            ((10, 4), &["h1", "h2", "h3", "aaaaaaaaaa", "bbbbb", "$ x"], 2, (3, 3)),
            ((20, 4), &["h1", "h2", "h3", "aaaaaaaaaabbbbb", "$ x"], 1, (3, 3)),
            ((5, 4), &["h1", "h2", "h3", "aaaaa", "aaaaa", "bbbbb", "$ x"], 3, (3, 3)),
            ((10, 4), &["h1", "h2", "h3", "aaaaaaaaaa", "bbbbb", "$ x"], 2, (3, 3)),
        ];
        // Another height too. Lines come down from above, and go there, as there is room.
        let lower = "1\r\n2\r\n3\r\nabcdefgh\r\n5\r\n$ x";
        let lower_sizes: Sizes = &[
            ((10, 6), &["1", "2", "3", "abcdefgh", "5", "$ x"], 0, (5, 3)),
            ((5, 3), &["1", "2", "3", "abcde", "fgh", "5", "$ x"], 4, (2, 3)),
            ((10, 6), &["1", "2", "3", "abcdefgh", "5", "$ x"], 0, (5, 3)),
        ];
        let gap = "ab\x1b[9Gzcdef\r\n$ ";
        let gap_sizes: Sizes = &[
            ((10, 3), &["ab      zc", "def", "$"], 0, (2, 2)),
            ((5, 3), &["ab", "   zc", "def", "$"], 1, (2, 2)),
            ((20, 3), &["ab      zcdef", "$", ""], 0, (1, 2)),
        ];
        let below = "abcdefghijkl\r\n$ \r\n\r\nzz\x1b[3;4H";
        let below_sizes: Sizes = &[
            ((10, 6), &["abcdefghij", "kl", "$", "", "zz", ""], 0, (2, 3)),
            ((5, 6), &["abcde", "fghij", "kl", "$", "", "zz"], 0, (3, 3)),
        ];
        for (written, sizes) in [
            (path, path_sizes),
            (chinese, chinese_sizes),
            (cleared, cleared_sizes),
            (within, within_sizes),
            (full, full_sizes),
            (lower, lower_sizes),
            (gap, gap_sizes),
            (below, below_sizes),
        ] {
            let (columns, rows) = sizes[0].0;
            let mut screen = TerminalScreen::new(columns, rows);
            screen.feed(written.as_bytes());
            for ((columns, rows), lines, above, cursor) in sizes {
                screen.resize(*columns, *rows);
                let lines = lines.iter().map(|line| (*line).to_owned()).collect();
                assert_eq!(whole(&mut screen), (lines, *above, Some(*cursor)), "{written:?} in {columns} columns");
            }
        }
    }

    /// Lines of every length, with wide characters and colours in them, are the same in a width whether they were written
    /// in it or came to it, by whatever way.
    #[test]
    fn a_width_shows_what_was_written_in_it_and_in_another_alike() {
        let words = [
            "cargo build",
            " ",
            "中文",
            "\x1b[32mok\x1b[m",
            "é",
            "\x1b[1;44m宽 字\x1b[m",
            "/a/long/path",
            "─",
            "👩",
            "x",
        ];
        let mut seed = 7_usize;
        let mut next = |below: usize| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345) % (1 << 31);
            (seed >> 8) % below
        };
        // A blank that ends a line is none.
        let mut line = || (0..next(9)).map(|_| words[next(words.len())]).collect::<String>().trim_end().to_owned();
        let lines: Vec<String> = (0..300).map(|_| line()).collect();
        let written = format!("{}\r\n$", lines.join("\r\n"));
        let shown = |screen: &mut TerminalScreen| {
            let mut all = Vec::new();
            screen.read(0, u64::MAX, |_, line| all.push(line.clone()));
            (all, screen.look().cursor)
        };
        let in_width = |columns: u16| {
            let mut screen = TerminalScreen::new(columns, 8);
            screen.feed(written.as_bytes());
            shown(&mut screen)
        };
        let mut screen = TerminalScreen::new(30, 8);
        screen.feed(written.as_bytes());
        for columns in [7, 2, 13, 80, 3, 30, 31] {
            screen.resize(columns, 8);
            assert_eq!(shown(&mut screen), in_width(columns), "{columns} columns");
        }
    }

    #[test]
    fn what_a_program_goes_on_with_after_another_width_is_as_if_nothing_had_happened() {
        // In the middle of a sequence and of a character, in a colour, at the end of a full row.
        let mut screen = TerminalScreen::new(10, 4);
        screen.feed("\x1b[31mabcdefghij\x1b[1;3".as_bytes());
        screen.resize(20, 4);
        screen.feed(b"4mk\xe4\xb8");
        screen.resize(6, 4);
        screen.feed(b"\xad!\r\n\x1b[6 q\x1b[?1h$");
        let line = screen.look();
        assert_eq!(rows(&mut screen), ["abcdef", "ghijk", "中!", "$"]);
        let (red, blue) = (&line.lines[1].runs[0], &line.lines[1].runs[1]);
        assert_eq!((red.text.as_str(), red.look.foreground, red.look.bold), ("ghij", TerminalColor::Indexed(1), false));
        assert_eq!((blue.text.as_str(), blue.look.foreground, blue.look.bold), ("k", TerminalColor::Indexed(4), true));
        // How it wants keys, and its cursor.
        screen.resize(9, 4);
        assert!(screen.modes().application_cursor);
        assert_eq!(screen.look().cursor.map(|cursor| (cursor.shape, cursor.blinks)), Some((CursorShape::Bar, false)));
        screen.feed(b"\x1b[?25l");
        screen.resize(8, 4);
        assert_eq!(screen.look().cursor, None);
    }

    #[test]
    fn a_program_with_a_screen_of_its_own_draws_that_again_and_finds_the_shell_in_the_new_width() {
        let mut screen = TerminalScreen::new(10, 4);
        screen.feed(b"main line that wraps\r\n$ v\x1b[?1049h\x1b[Hits line that wraps\x1b[2;3H");
        screen.resize(5, 4);
        assert_eq!(rows(&mut screen), ["its l", "hat w", "", ""], "its rows are cut off, not cut anew");
        assert_eq!(screen.look().cursor.map(|cursor| (cursor.row, cursor.column)), Some((1, 2)));
        assert!(screen.modes().alternate_screen);
        screen.feed(b"\x1b[?1049l");
        assert_eq!(rows(&mut screen), ["line", "that", "wraps", "$ v"]);
        assert_eq!(screen.look().cursor.map(|cursor| (cursor.row, cursor.column)), Some((3, 3)), "behind the prompt");
    }

    #[test]
    fn what_was_selected_and_what_was_in_sight_stay_so_in_another_width() {
        let mut screen = TerminalScreen::new(10, 4);
        let lines: String = (0..30).map(|line| format!("line {line} 中文 goes on\r\n")).collect();
        screen.feed(lines.as_bytes());
        screen.scroll(17);
        let first = screen.look();
        assert_eq!(first.lines[0].text(), "line 20 中");
        screen.select(TerminalSelect::From(TerminalPoint { line: first.first, column: 5 }));
        screen.select(TerminalSelect::To(TerminalPoint { line: first.first + 1, column: 6 }));
        assert_eq!(screen.selected_text(), "20 中文 goes");
        for columns in [6, 24, 9, 10] {
            screen.resize(columns, 4);
            assert_eq!(screen.selected_text(), "20 中文 goes", "{columns} columns");
            assert!(screen.look().lines[0].text().starts_with("line"), "{columns}: {:?}", rows(&mut screen));
            assert!(screen.look().scrolled > 0 && !screen.look().selected.is_empty());
        }
        // Another height moves neither.
        screen.resize(10, 6);
        assert_eq!((screen.selected_text().as_str(), rows(&mut screen)[0].as_str()), ("20 中文 goes", "line 20 中"));
    }

    /// However narrow it got, nothing that was kept is gone when it is wide again; new lines alone push out old ones.
    #[test]
    fn a_narrow_terminal_loses_no_line() {
        let mut screen = TerminalScreen::new(100, 24);
        let lines: String =
            (0..TERMINAL_LINES).map(|line| format!("{line:05} {}\r\n", "0123456789".repeat(8))).collect();
        screen.feed(lines.as_bytes());
        let before = whole(&mut screen);
        screen.resize(20, 24);
        let narrow = screen.look();
        assert_eq!(narrow.above, (TERMINAL_LINES + 1) * 5 - 4 - 24);
        screen.feed(b"one\r\nmore\r\n");
        assert_eq!(screen.look().above, narrow.above, "two went for the two that came");
        screen.resize(100, 24);
        let after = whole(&mut screen);
        assert_eq!((after.0.len(), after.0[1].as_str()), (before.0.len() + 2, before.0[1].as_str()));
    }

    #[test]
    fn a_line_of_wide_characters_is_one_line_however_it_was_cut() {
        let mut screen = TerminalScreen::new(7, 4);
        screen.feed("路径是中文的一行\r\n第二行".as_bytes());
        assert_eq!(rows(&mut screen), ["路径是", "中文的", "一行", "第二行"]);
        screen.select(TerminalSelect::From(at(0, 0)));
        screen.select(TerminalSelect::To(at(3, 5)));
        assert_eq!(screen.selected_text(), "路径是中文的一行\n第二行");
        // Ended there by the program, it is none.
        let mut ended = TerminalScreen::new(7, 4);
        ended.feed("abcdef\r\n中文".as_bytes());
        ended.resize(20, 4);
        assert_eq!(rows(&mut ended), ["abcdef", "中文", "", ""]);
    }

    #[test]
    fn the_address_under_the_pointer_is_named_while_a_press_opens_it() {
        let mut screen = TerminalScreen::new(20, 5);
        screen.feed(b"go https://example.com/a?b=1. ssh://example.com/ab\r\n");
        let mut point = |cell| {
            screen.apply_act(TerminalScreenAct::Point(cell));
            screen.look().link.clone()
        };
        let link = [TerminalRange { row: 0, from: 3, until: 20 }, TerminalRange { row: 1, from: 0, until: 8 }];
        assert_eq!(point(Some((5, 0))), link);
        assert_eq!(point(Some((7, 1))), link, "all of it, wherever the pointer is");
        for cell in [Some((0, 0)), Some((8, 1)), Some((12, 1)), Some((4, 4)), Some((4, 9)), None] {
            assert_eq!(point(cell), [], "{cell:?}");
        }
        // It follows what is under the pointer, not the place.
        assert_eq!(point(Some((5, 0))), link);
        screen.feed(b"\r\n\r\n");
        assert_eq!(
            screen.look().link,
            [TerminalRange { row: 0, from: 0, until: 8 }],
            "one row of it is still in sight"
        );
        screen.feed(b"\r\n");
        assert_eq!(screen.look().link, []);
        screen.scroll(2);
        assert_eq!(screen.look().link, link);
        screen.resize(40, 5);
        screen.scroll(5);
        assert_eq!(screen.look().link, [TerminalRange { row: 0, from: 3, until: 28 }]);
    }

    /// What a program writes to have `text` stand for `address`.
    fn linked(params: &str, address: &str, text: &str) -> String {
        format!("\x1b]8;{params};{address}\x1b\\{text}\x1b]8;;\x1b\\")
    }

    const PAGE: &str = "https://example.com/pull/12";
    const OTHER: &str = "http://example.com/";

    /// The address every cell of the rows in sight has: `p`, `o` or another letter, a blank for none.
    fn addresses(screen: &mut TerminalScreen) -> Vec<String> {
        let view = screen.look();
        let mut of = |line, column| match screen.link_at(at(line, column)).as_deref() {
            Some(PAGE) => 'p',
            Some(OTHER) => 'o',
            Some(_) => '?',
            None => ' ',
        };
        let mut row = |line| (0..view.columns).map(|column| of(line, column)).collect::<String>();
        (view.first..).take(usize::from(view.rows)).map(|line| row(line).trim_end().to_owned()).collect()
    }

    #[test]
    fn a_text_a_program_gives_an_address_opens_that() {
        // As `gh` and `ls --hyperlink` write them, the second ended by a bell. A `;` is part of an address.
        let many = "https://example.com/a;b=1;c";
        let said = format!("see {} ok\r\n\x1b]8;;{many}\x07m\x1b[1mn\x1b]8;;\x07x", linked("", PAGE, "#12 中é"));
        let mut screen = screen(&said);
        assert_eq!(rows(&mut screen), ["see #12 中é ok", "mnx", "", "", ""], "of the address nothing is seen");
        assert_eq!(addresses(&mut screen), ["    ppppppp", "??", "", "", ""]);
        // Wherever what the program writes is cut.
        for cut in 0..said.len() {
            let mut in_two = TerminalScreen::new(20, 5);
            drop([&said.as_bytes()[..cut], &said.as_bytes()[cut..]].map(|part| in_two.feed(part)));
            assert_eq!(in_two.look(), screen.look(), "cut at {cut}");
            assert_eq!(addresses(&mut in_two), addresses(&mut screen), "cut at {cut}");
        }
        assert_eq!(screen.link_at(at(1, 1)).as_deref(), Some(many));
        // It has the line and the pointer of a written address, and is selected as any other text.
        screen.apply_act(TerminalScreenAct::Point(Some((9, 0))));
        assert_eq!(screen.look().link, [TerminalRange { row: 0, from: 4, until: 11 }]);
        screen.select(TerminalSelect::Row(at(0, 5)));
        assert_eq!(screen.selected_text(), "see #12 中é ok");
        let window = WindowId::new(1);
        let asked = screen.apply_act(TerminalScreenAct::OpenLink(window, at(0, 4)));
        assert_eq!(asked, Some((window, TerminalScreenAsk::OpenLink(PAGE.to_owned()))));
    }

    #[test]
    fn only_what_the_user_can_open_is_a_link_whatever_stands_there() {
        let shown = "https://a.com/b";
        for (address, opens) in [
            ("HTTPS://example.com", true),
            ("mailto:a@example.com", true),
            ("file:///etc/hosts", false),
            ("ssh://example.com", false),
            ("https://", false),
            ("codepuppy://chat", false),
        ] {
            let mut screen = screen(&linked("", address, shown));
            screen.apply_act(TerminalScreenAct::Point(Some((3, 0))));
            let line = [TerminalRange { row: 0, from: 0, until: 15 }];
            assert_eq!(screen.link_at(at(0, 3)).as_deref(), opens.then_some(address));
            assert_eq!(screen.look().link, if opens { &line[..] } else { &[] }, "{address}");
        }
        // One too long is none, and then what is written counts.
        let mut screen = screen(&linked("", &format!("https://{}", "a".repeat(2_100)), shown));
        assert_eq!(screen.link_at(at(0, 3)).as_deref(), Some(shown));
    }

    #[test]
    fn a_link_goes_where_its_line_goes_and_is_gone_with_its_text() {
        let two = format!("{} {}\r\n", linked("", PAGE, "abcdef"), linked("", OTHER, "gh"));
        for (then, left) in [
            ("", "pppppp oo"),
            ("\x1b[HXY", "  pppp oo"),
            ("\x1b[1;4H\x1b[K", "ppp"),
            ("\x1b[1;2H\x1b[2X", "p  ppp oo"),
            ("\x1b[1;2H\x1b[2P", "pppp oo"),
            ("\x1b[1;2H\x1b[2@", "p  ppppp oo"),
            ("\x1b[1;7H中", "pppppp  o"),
            ("\x1b[2J", ""),
            ("\x1b[Habcdef", "       oo"),
            ("\x1b[?1049h", ""),
            ("\x1b[?1049hx\x1b[?1049l", "pppppp oo"),
            ("\x1b[H\x1b[L", ""),
            ("\x1b[H\x1b[L\x1b[M", "pppppp oo"),
        ] {
            assert_eq!(addresses(&mut screen(&format!("{two}{then}")))[0], left, "{then:?}");
        }
        // On its own screen a program has links too, and up with the lines go those of the shell.
        let mut screen = screen(&format!("\x1b[?1049h\x1b[2;3H{}", linked("", OTHER, "x")));
        assert_eq!(addresses(&mut screen), ["", "  o", "", "", ""]);
        screen.feed(format!("\x1b[?1049l{two}").as_bytes());
        (0..9).for_each(|_| drop(screen.feed(b"more\r\n")));
        assert_eq!(addresses(&mut screen), [""; 5]);
        screen.scroll(100);
        assert_eq!(addresses(&mut screen), ["pppppp oo", "", "", "", ""]);
    }

    #[test]
    fn in_another_width_a_link_is_on_the_same_text() {
        let said = format!("go to {} now\r\n{}  \r\n", linked("", PAGE, "the 中文 page"), linked("", OTHER, "end "));
        let wide = ["      ppppppppppppp", "ooo"];
        let mut screen = TerminalScreen::new(28, 5);
        screen.feed(said.as_bytes());
        assert_eq!(addresses(&mut screen)[..2], wide);
        // `中` finds one column left and goes to the next row.
        screen.resize(11, 8);
        assert_eq!(rows(&mut screen)[..4], ["go to the", "中文 page n", "ow", "end"]);
        assert_eq!(addresses(&mut screen)[..4], ["      pppp", "ppppppppp", "", "ooo"]);
        screen.apply_act(TerminalScreenAct::Point(Some((8, 1))));
        let line = [TerminalRange { row: 0, from: 6, until: 10 }, TerminalRange { row: 1, from: 0, until: 9 }];
        assert_eq!(screen.look().link, line, "all of it, wherever it goes on");
        for (columns, rows) in [(3, 5), (2, 9), (13, 5), (28, 5)] {
            screen.resize(columns, rows);
        }
        screen.scroll(100);
        assert_eq!(addresses(&mut screen)[..2], wide);
    }

    #[test]
    fn a_program_goes_on_in_its_link_after_another_width() {
        let mut screen = TerminalScreen::new(10, 4);
        screen.feed(format!("\x1b]8;;{PAGE}\x1b\\abcdefghij").as_bytes());
        screen.resize(6, 4);
        screen.feed(b"kl\x1b]8;;\x1b\\mn");
        assert_eq!(rows(&mut screen), ["abcdef", "ghijkl", "mn", ""]);
        assert_eq!(addresses(&mut screen), ["pppppp", "pppppp", "", ""]);
        // A second screen is cut off with what is on it, and the first is cut anew.
        screen.feed(format!("\x1b[?1049h\x1b[2;1H{}", linked("", OTHER, "abcd")).as_bytes());
        screen.resize(3, 4);
        assert_eq!(addresses(&mut screen), ["", "ooo", "", ""]);
        screen.feed(b"\x1b[?1049l");
        assert_eq!(rows(&mut screen), ["def", "ghi", "jkl", "mn"]);
        assert_eq!(addresses(&mut screen), ["ppp", "ppp", "ppp", ""]);
    }

    #[test]
    fn a_line_goes_under_all_parts_the_program_joined_and_under_no_other() {
        let part = |params, text| linked(params, PAGE, text);
        let (one, two) = (part("id=a", "one"), part("", "two"));
        let (on, elsewhere) = (part("x=y:id=a", "on"), linked("id=a", OTHER, "one"));
        let mut screen = screen(&format!("{one} | {two}\r\n{on} | {two}\r\n{elsewhere}"));
        let mut point = |column, row| {
            screen.apply_act(TerminalScreenAct::Point(Some((column, row))));
            screen.look().link.clone()
        };
        let range = |row, from, until| TerminalRange { row, from, until };
        assert_eq!(point(1, 0), [range(0, 0, 3), range(1, 0, 2)]);
        assert_eq!(point(0, 1), [range(0, 0, 3), range(1, 0, 2)]);
        assert_eq!(point(7, 0), [range(0, 6, 9)], "the same address alone joins nothing");
        assert_eq!(point(0, 2), [range(2, 0, 3)]);
        assert_eq!(point(4, 0), []);
    }

    #[test]
    fn a_link_changes_nothing_of_what_is_seen() {
        // Accents, a heart that takes two columns only with the mark behind it, lines drawn with letters, a title, a
        // character of two columns that finds one left, and one only programs have, which nobody would see.
        let said =
            "e\u{301}\u{323}x \u{2764}\u{fe0f}y \x1b(0lqk\x1b(B \x1b]0;中\x07\x1b[1mbold\x1b[m abc中d\u{e0abc}ef";
        let mut plain = screen(said);
        let mut in_link = screen(&linked("", PAGE, said));
        assert_eq!(in_link.look(), plain.look());
        let seen = ["e\u{301}\u{323}x \u{2764}\u{fe0f}y ┌─┐ bold abc", "中def"];
        assert_eq!(rows(&mut plain)[..2], seen);
        assert_eq!(addresses(&mut in_link)[..2], ["p".repeat(19), "p".repeat(5)]);
        in_link.resize(33, 5);
        plain.resize(33, 5);
        assert_eq!(in_link.look(), plain.look());
        assert_eq!(addresses(&mut in_link)[0], "p".repeat(24));
        // A program that was cut off leaves its link open. The one that begins the terminal anew ends it.
        in_link.feed(format!("\x1b]8;;{PAGE}\x1b\\open\x1bcanew").as_bytes());
        assert_eq!((rows(&mut in_link)[0].as_str(), in_link.link_at(at(0, 1))), ("anew", None));
    }

    /// What a program gives does not add up: the addresses of texts that are gone go, and no other, on either screen.
    #[test]
    fn a_program_that_goes_on_giving_addresses_leaves_the_others_as_they_are() {
        let mut screen = TerminalScreen::new(20, 5);
        screen.feed(format!("{}\r\n", linked("", PAGE, "first")).as_bytes());
        (0..5).for_each(|_| drop(screen.feed(b"more\r\n")));
        screen.feed(format!("\x1b[?1049h{}", linked("", OTHER, "second")).as_bytes());
        let long = format!("https://example.com/{}", "a".repeat(2_000));
        let again = format!("\x1b[3;1H{}", linked("", &long, "again")).repeat(100);
        let mut most = 0;
        for _ in 0..85 {
            screen.feed(again.as_bytes());
            most = most.max(screen.parser.callbacks().links.count());
        }
        assert!((8_000..8_100).contains(&most), "{most} of 8,500 at a time");
        assert_eq!(addresses(&mut screen), ["oooooo", "", "?????", "", ""]);
        assert_eq!(screen.link_at(at(2, 4)), Some(long));
        screen.feed(b"\x1b[?1049l");
        screen.scroll(100);
        assert_eq!(addresses(&mut screen)[0], "ppppp");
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
                        // Its screen stays readable, so it is cut anew too. There is no program to tell.
                        let wanted = TerminalSize { columns: 100, rows: 30 };
                        assert!(first.want_size(wanted));
                        assert_eq!(first.take_round(true, false), Some((None, vec![TerminalScreenAct::Size(wanted)])));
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

    /// The screen hears of every other cell the pointer comes to, and of the last one only when it is behind. The program
    /// hears of it when it asked to.
    #[test]
    fn a_pointer_that_moves_is_told_to_the_screen_and_to_a_program_that_asked() {
        let (mut first, _) = make_in_state(StateCase::Running, 1, 1);
        let mut told = Vec::new();
        let mut hear = |first: &mut TerminalInstance, shown: &TerminalShown, input| {
            let write = |bytes: &[u8]| {
                told.extend_from_slice(bytes);
                WriteStep::Taken
            };
            first.handle_pointer(WindowId::new(1), shown, input, true, write).has_screen_work
        };
        let to = |column, row| TerminalPointerInput::Move { column, row };
        let mut shown = TerminalShown::default();
        assert!(hear(&mut first, &shown, to(3, 1)) && hear(&mut first, &shown, to(4, 1)));
        assert_eq!(first.take_round(true, false), Some((None, vec![TerminalScreenAct::Point(Some((4, 1)))])));
        assert!(!hear(&mut first, &shown, to(4, 1)), "it is there already");
        first.finish_round(LeaseGeneration::new(1), None, &[], |_| WriteStep::Taken);
        let mut screen = TerminalScreen::new(20, 5);
        screen.feed(b"\x1b[?1003h\x1b[?1006h");
        shown.modes = screen.modes();
        hear(&mut first, &shown, to(5, 1));
        assert!(hear(&mut first, &shown, TerminalPointerInput::Leave));
        assert_eq!(first.take_round(true, false), Some((None, vec![TerminalScreenAct::Point(None)])));
        assert_eq!(String::from_utf8(told).unwrap(), "\x1b[<35;6;2M");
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
