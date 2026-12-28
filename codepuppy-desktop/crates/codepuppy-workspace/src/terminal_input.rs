//! What a key, a paste or the pointer says to the program of a terminal (writer `terminal-lease`): the
//! bytes xterm sends, in the form the program asked for. `None` and empty mean that the program is told
//! nothing, so the event is the window's.

use std::collections::VecDeque;

use codepuppy_contracts::entities::WindowId;

/// Maximum bytes handed to a PTY in one write so large pastes never exceed the PTY input buffer.
pub const TERMINAL_INPUT_CHUNK: usize = 16 * 1024;

/// Result of attempting to write one slice (`<= TERMINAL_INPUT_CHUNK`) to a terminal's PTY.
/// Matches the four answers of the platform PTY port: taken, not now, unknown, or ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteStep {
    /// The slice was accepted by the PTY.
    Taken,
    /// Zero bytes were accepted right now (`WouldBlock`, `Interrupted`, `TimedOut` while live);
    /// every untaken slice stays in order for the next attempt.
    NotNow,
    /// Whether the slice reached the PTY is unknown (ambiguous I/O failure): that slice is
    /// not replayed blindly, while any later queued entries remain waiting.
    Unknown,
    /// The PTY session has ended (`UnknownSession` or broken pipe): the queue is freed.
    Ended,
}

impl WriteStep {
    /// Classifies an operating-system I/O error from a PTY write without losing or blindly replaying bytes.
    pub const fn from_io_error(kind: std::io::ErrorKind) -> Self {
        use std::io::ErrorKind;
        match kind {
            ErrorKind::WouldBlock | ErrorKind::Interrupted | ErrorKind::TimedOut => Self::NotNow,
            ErrorKind::BrokenPipe | ErrorKind::ConnectionReset | ErrorKind::NotConnected => Self::Ended,
            _ => Self::Unknown,
        }
    }
}

/// Outcome of draining a [`TerminalInput`] queue against a PTY writer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlushOutcome {
    /// Every queued slice was accepted, or remaining slices wait behind backpressure / temporary refusal.
    Ready,
    /// One write failed with an unknown outcome; that slice was not replayed blindly. Carries the window that typed it.
    UnknownWrite(Option<WindowId>),
    /// The session ended; the queue was freed.
    SessionEnded,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct QueuedEntry {
    bytes: Vec<u8>,
    offset: usize,
    window: Option<WindowId>,
}

/// Ordered FIFO byte queue for one terminal's pending input (keys, pastes, mouse, wheel, and answers).
/// Each entry is kept whole in memory and handed to the PTY in [`TERMINAL_INPUT_CHUNK`] slices as room opens.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TerminalInput {
    entries: VecDeque<QueuedEntry>,
    pending: usize,
}

impl TerminalInput {
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn pending_bytes(&self) -> usize {
        self.pending
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.pending = 0;
    }

    /// Queues `bytes` from `window` as one FIFO entry to be delivered in [`TERMINAL_INPUT_CHUNK`] pieces.
    pub fn enqueue(&mut self, window: Option<WindowId>, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        self.pending = self.pending.saturating_add(bytes.len());
        self.entries.push_back(QueuedEntry { bytes: bytes.to_vec(), offset: 0, window });
    }

    /// Drops waiting input per today's rule and places `bytes` (such as Ctrl+C `\x03`) ahead of anything else.
    pub fn interrupt(&mut self, window: Option<WindowId>, bytes: &[u8]) {
        self.clear();
        if !bytes.is_empty() {
            self.pending = bytes.len();
            self.entries.push_front(QueuedEntry { bytes: bytes.to_vec(), offset: 0, window });
        }
    }

    /// The single flush path: drains queued entries in FIFO order in slices of at most [`TERMINAL_INPUT_CHUNK`]
    /// according to [`WriteStep`]: `NotNow` keeps all untaken slices in order, `Unknown` drops only the
    /// ambiguous slice and reports the originating window, and `Ended` frees the queue.
    pub fn flush_steps(&mut self, mut write: impl FnMut(&[u8]) -> WriteStep) -> FlushOutcome {
        while let Some(front) = self.entries.front_mut() {
            let end = (front.offset + TERMINAL_INPUT_CHUNK).min(front.bytes.len());
            let piece = &front.bytes[front.offset..end];
            let piece_len = piece.len();
            match write(piece) {
                WriteStep::Taken => {
                    front.offset = end;
                    self.pending = self.pending.saturating_sub(piece_len);
                    if front.offset >= front.bytes.len() {
                        self.entries.pop_front();
                    }
                }
                WriteStep::NotNow => return FlushOutcome::Ready,
                WriteStep::Unknown => {
                    let origin = front.window;
                    front.offset = end;
                    self.pending = self.pending.saturating_sub(piece_len);
                    if front.offset >= front.bytes.len() {
                        self.entries.pop_front();
                    }
                    return FlushOutcome::UnknownWrite(origin);
                }
                WriteStep::Ended => {
                    self.clear();
                    return FlushOutcome::SessionEnded;
                }
            }
        }
        FlushOutcome::Ready
    }
}

/// What the program of a terminal asked to be told, and how.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TerminalModes {
    /// Cursor keys are sent as `ESC O`, as full-screen programs ask for them.
    pub application_cursor: bool,
    /// A paste is marked as one.
    pub bracketed_paste: bool,
    /// The second screen, which has no lines above it, is shown.
    pub alternate_screen: bool,
    pub mouse: MouseReports,
    pub mouse_encoding: MouseEncoding,
}

/// What of the pointer the program hears of.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum MouseReports {
    #[default]
    None,
    Presses,
    PressesAndReleases,
    /// The pointer too while a button is down.
    Drags,
    Moves,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MouseEncoding {
    #[default]
    Bytes,
    Utf8,
    Sgr,
}

/// Modifiers a terminal knows. The command key is the window's.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TerminalMods {
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
}

impl TerminalMods {
    /// The parameter xterm adds to a key; `None` for a key alone.
    fn parameter(self) -> Option<u8> {
        let held = u8::from(self.shift) | u8::from(self.alt) << 1 | u8::from(self.ctrl) << 2;
        (held > 0).then_some(held + 1)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerminalKey<'a> {
    /// What the key types. With Ctrl or Alt the character the key has.
    Text(&'a str),
    Enter,
    Backspace,
    Tab,
    Escape,
    Up,
    Down,
    Right,
    Left,
    Home,
    End,
    PageUp,
    PageDown,
    Insert,
    Delete,
    Function(u8),
}

/// Domain decision for a key press directed at a focused terminal screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerminalKeyAction<'a> {
    /// Copy the terminal's current selection (`Cmd+C` or `Ctrl+Shift+C`).
    Copy,
    /// Send this terminal key and modifiers through the terminal's input queue.
    Send(TerminalKey<'a>, TerminalMods),
}

/// Classifies a terminal key press under platform modifiers (`logo` = Cmd/Super, `is_command` =
/// shortcut key event rather than typed text). Returns `None` when the key belongs to the window.
pub fn classify_key<'a>(
    key: TerminalKey<'a>,
    mods: TerminalMods,
    logo: bool,
    is_command: bool,
) -> Option<TerminalKeyAction<'a>> {
    let is_char = |wanted: char| matches!(key, TerminalKey::Text(t) if t.chars().eq([wanted]) || t.chars().eq([wanted.to_ascii_uppercase()]));
    if is_char('c') && (logo || (mods.ctrl && mods.shift)) {
        return Some(TerminalKeyAction::Copy);
    }
    if logo || (is_command && (!mods.ctrl || is_char('v'))) || (mods.ctrl && is_char('`')) {
        return None;
    }
    Some(TerminalKeyAction::Send(key, mods))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseAct {
    Press(MouseButton),
    Release(MouseButton),
    /// The pointer went to another cell, with this button down.
    Move(Option<MouseButton>),
    WheelUp,
    WheelDown,
}

/// The byte Ctrl makes of `typed`.
fn control(typed: &str) -> Option<u8> {
    let mut chars = typed.chars();
    let (only, None) = (chars.next()?, chars.next()) else { return None };
    match only.to_ascii_lowercase() {
        letter @ 'a'..='z' => Some(letter as u8 - b'a' + 1),
        ' ' | '@' | '2' => Some(0),
        '[' | '3' => Some(0x1b),
        '\\' | '4' => Some(0x1c),
        ']' | '5' => Some(0x1d),
        '^' | '6' => Some(0x1e),
        '_' | '-' | '/' | '7' => Some(0x1f),
        '?' | '8' => Some(0x7f),
        _ => None,
    }
}

/// `ESC [ number ~`, with the modifiers held.
fn numbered(number: u8, mods: TerminalMods) -> Vec<u8> {
    match mods.parameter() {
        Some(held) => format!("\x1b[{number};{held}~"),
        None => format!("\x1b[{number}~"),
    }
    .into_bytes()
}

/// `ESC [ letter`, or `ESC O letter` when `application` and nothing is held.
fn lettered(letter: char, mods: TerminalMods, application: bool) -> Vec<u8> {
    match mods.parameter() {
        Some(held) => format!("\x1b[1;{held}{letter}"),
        None if application => format!("\x1bO{letter}"),
        None => format!("\x1b[{letter}"),
    }
    .into_bytes()
}

impl TerminalModes {
    /// The bytes of `key`; `None` for one no terminal knows.
    pub fn key(self, key: TerminalKey<'_>, mods: TerminalMods) -> Option<Vec<u8>> {
        let cursor = |letter| Some(lettered(letter, mods, self.application_cursor));
        let plain = match key {
            TerminalKey::Up => return cursor('A'),
            TerminalKey::Down => return cursor('B'),
            TerminalKey::Right => return cursor('C'),
            TerminalKey::Left => return cursor('D'),
            TerminalKey::Home => return cursor('H'),
            TerminalKey::End => return cursor('F'),
            TerminalKey::Insert => return Some(numbered(2, mods)),
            TerminalKey::Delete => return Some(numbered(3, mods)),
            TerminalKey::PageUp => return Some(numbered(5, mods)),
            TerminalKey::PageDown => return Some(numbered(6, mods)),
            TerminalKey::Function(number @ 1..=4) => {
                return Some(lettered(char::from(b'P' + number - 1), mods, true));
            }
            TerminalKey::Function(number) => {
                // xterm numbers them with gaps.
                const NUMBERS: [u8; 16] = [15, 17, 18, 19, 20, 21, 23, 24, 25, 26, 28, 29, 31, 32, 33, 34];
                let known = usize::from(number).checked_sub(5).and_then(|index| NUMBERS.get(index));
                return known.map(|number| numbered(*number, mods));
            }
            TerminalKey::Tab if mods.shift => return Some(b"\x1b[Z".to_vec()),
            TerminalKey::Tab => vec![b'\t'],
            TerminalKey::Enter => vec![b'\r'],
            TerminalKey::Escape => vec![0x1b],
            TerminalKey::Backspace if mods.ctrl => vec![0x08],
            TerminalKey::Backspace => vec![0x7f],
            TerminalKey::Text("") => return None,
            TerminalKey::Text(typed) if mods.ctrl => vec![control(typed)?],
            TerminalKey::Text(typed) => typed.as_bytes().to_vec(),
        };
        Some(if mods.alt { [vec![0x1b], plain].concat() } else { plain })
    }

    /// The bytes of a paste. Its line ends are the return key; in a marked one no text can end the mark.
    pub fn paste(self, text: &str) -> Vec<u8> {
        let text = text.replace("\r\n", "\r").replace('\n', "\r");
        if self.bracketed_paste {
            format!("\x1b[200~{}\x1b[201~", text.replace('\x1b', "\u{241b}")).into_bytes()
        } else {
            text.into_bytes()
        }
    }

    /// Whether the program hears of `act`.
    pub fn hears(self, act: MouseAct) -> bool {
        self.mouse
            >= match act {
                MouseAct::Press(_) | MouseAct::WheelUp | MouseAct::WheelDown => MouseReports::Presses,
                MouseAct::Release(_) => MouseReports::PressesAndReleases,
                MouseAct::Move(Some(_)) => MouseReports::Drags,
                MouseAct::Move(None) => MouseReports::Moves,
            }
    }

    /// The bytes of `act` at the cell `column`, `row`, both from 0; `None` when the program does not hear
    /// of it, or its encoding cannot say a cell that far out.
    pub fn mouse(self, act: MouseAct, column: u16, row: u16, mods: TerminalMods) -> Option<Vec<u8>> {
        if !self.hears(act) {
            return None;
        }
        let of = |button| match button {
            MouseButton::Left => 0u32,
            MouseButton::Middle => 1,
            MouseButton::Right => 2,
        };
        let (button, released) = match act {
            MouseAct::Press(button) => (of(button), false),
            // Only SGR says which button it was.
            MouseAct::Release(button) if self.mouse_encoding == MouseEncoding::Sgr => (of(button), true),
            MouseAct::Release(_) => (3, true),
            MouseAct::Move(button) => (32 + button.map_or(3, of), false),
            MouseAct::WheelUp => (64, false),
            MouseAct::WheelDown => (65, false),
        };
        let held = u32::from(mods.shift) * 4 + u32::from(mods.alt) * 8 + u32::from(mods.ctrl) * 16;
        let (code, column, row) = (button + held, u32::from(column) + 1, u32::from(row) + 1);
        if self.mouse_encoding == MouseEncoding::Sgr {
            let end = if released { 'm' } else { 'M' };
            return Some(format!("\x1b[<{code};{column};{row}{end}").into_bytes());
        }
        let mut said = b"\x1b[M".to_vec();
        for value in [code, column, row] {
            let value = value + 32;
            match self.mouse_encoding {
                MouseEncoding::Utf8 => {
                    let letter = char::from_u32(value).filter(|_| value < 0x800)?;
                    said.extend(letter.encode_utf8(&mut [0; 4]).bytes());
                }
                MouseEncoding::Bytes | MouseEncoding::Sgr => said.push(u8::try_from(value).ok()?),
            }
        }
        Some(said)
    }

    /// The bytes of a wheel that turned `lines` lines (down when positive) over the cell `column`, `row`.
    /// Empty when the lines above are scrolled to instead: only a second screen, which has none, takes a
    /// wheel its program did not ask for, as cursor keys.
    pub fn wheel(self, lines: i32, column: u16, row: u16, mods: TerminalMods) -> Vec<u8> {
        let (act, key) =
            if lines > 0 { (MouseAct::WheelDown, TerminalKey::Down) } else { (MouseAct::WheelUp, TerminalKey::Up) };
        let one = if self.hears(act) {
            self.mouse(act, column, row, mods)
        } else if self.alternate_screen {
            self.key(key, TerminalMods::default())
        } else {
            None
        };
        one.unwrap_or_default().repeat(lines.unsigned_abs() as usize)
    }
}

#[cfg(test)]
mod tests {
    use std::io::ErrorKind;

    use super::*;

    const NONE: TerminalMods = TerminalMods { shift: false, alt: false, ctrl: false };
    const SHIFT: TerminalMods = TerminalMods { shift: true, ..NONE };
    const ALT: TerminalMods = TerminalMods { alt: true, ..NONE };
    const CTRL: TerminalMods = TerminalMods { ctrl: true, ..NONE };
    const SHELL: TerminalModes = TerminalModes {
        application_cursor: false,
        bracketed_paste: false,
        alternate_screen: false,
        mouse: MouseReports::None,
        mouse_encoding: MouseEncoding::Bytes,
    };

    fn said(modes: TerminalModes, key: TerminalKey<'_>, mods: TerminalMods) -> Option<String> {
        modes.key(key, mods).map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
    }

    /// As `infocmp xterm-256color` of macOS 26.3 has them (`kcuu1`, `khome`, `kich1`, `kf1`, `kf13`, `kNXT`, …).
    /// Only Backspace differs: it is the erase character of a new terminal there, `^?` in `stty -a`.
    #[test]
    fn a_key_is_what_the_terminal_database_says_it_is() {
        let application = TerminalModes { application_cursor: true, ..SHELL };
        let cases = [
            (application, TerminalKey::Up, NONE, "\x1bOA"),
            (application, TerminalKey::Home, NONE, "\x1bOH"),
            (application, TerminalKey::End, NONE, "\x1bOF"),
            (SHELL, TerminalKey::Up, NONE, "\x1b[A"),
            (SHELL, TerminalKey::Left, NONE, "\x1b[D"),
            (application, TerminalKey::Up, CTRL, "\x1b[1;5A"),
            (SHELL, TerminalKey::Right, ALT, "\x1b[1;3C"),
            (SHELL, TerminalKey::Insert, NONE, "\x1b[2~"),
            (SHELL, TerminalKey::Delete, NONE, "\x1b[3~"),
            (SHELL, TerminalKey::PageUp, NONE, "\x1b[5~"),
            (SHELL, TerminalKey::PageDown, SHIFT, "\x1b[6;2~"),
            (SHELL, TerminalKey::Function(1), NONE, "\x1bOP"),
            (SHELL, TerminalKey::Function(1), SHIFT, "\x1b[1;2P"),
            (SHELL, TerminalKey::Function(5), NONE, "\x1b[15~"),
            (SHELL, TerminalKey::Function(12), NONE, "\x1b[24~"),
            (SHELL, TerminalKey::Tab, SHIFT, "\x1b[Z"),
            (SHELL, TerminalKey::Backspace, NONE, "\x7f"),
            (SHELL, TerminalKey::Backspace, ALT, "\x1b\x7f"),
            (SHELL, TerminalKey::Enter, NONE, "\r"),
            (SHELL, TerminalKey::Escape, NONE, "\x1b"),
        ];
        for (modes, key, mods, expected) in cases {
            assert_eq!(said(modes, key, mods).as_deref(), Some(expected), "{key:?} with {mods:?}");
        }
        assert_eq!(said(SHELL, TerminalKey::Function(40), NONE), None);
    }

    #[test]
    fn what_is_typed_goes_as_it_is_and_ctrl_makes_a_control_byte() {
        assert_eq!(said(SHELL, TerminalKey::Text("中文é"), NONE).as_deref(), Some("中文é"));
        for (typed, byte) in [("c", 3), ("C", 3), ("d", 4), ("z", 26), (" ", 0), ("[", 27), ("\\", 28), ("_", 31)] {
            assert_eq!(SHELL.key(TerminalKey::Text(typed), CTRL), Some(vec![byte]), "ctrl {typed}");
        }
        assert_eq!(said(SHELL, TerminalKey::Text("b"), ALT).as_deref(), Some("\x1bb"));
        // Nothing a terminal knows: the window may have a use for it.
        assert_eq!(SHELL.key(TerminalKey::Text("中"), CTRL), None);
        assert_eq!(SHELL.key(TerminalKey::Text(""), NONE), None);
    }

    #[test]
    fn a_paste_ends_its_lines_as_return_does_and_cannot_leave_its_mark() {
        assert_eq!(SHELL.paste("a\r\nb\nc"), b"a\rb\rc");
        let marked = TerminalModes { bracketed_paste: true, ..SHELL };
        assert_eq!(marked.paste("a\nb"), b"\x1b[200~a\rb\x1b[201~");
        let hostile = String::from_utf8(marked.paste("x\x1b[201~\nrm")).unwrap_or_default();
        assert_eq!(hostile.matches("\x1b[201~").count(), 1);
        assert!(hostile.ends_with("rm\x1b[201~"), "{hostile:?}");
    }

    #[test]
    fn the_pointer_is_told_only_to_a_program_that_asked_and_in_its_encoding() {
        let press = MouseAct::Press(MouseButton::Left);
        assert_eq!(SHELL.mouse(press, 0, 0, NONE), None);
        // What `vim` with `mouse=a` asks for: 1002 and 1006.
        let vim = TerminalModes { mouse: MouseReports::Drags, mouse_encoding: MouseEncoding::Sgr, ..SHELL };
        let text = |act, mods| vim.mouse(act, 299, 9, mods).map(|bytes| String::from_utf8_lossy(&bytes).into_owned());
        assert_eq!(text(press, NONE).as_deref(), Some("\x1b[<0;300;10M"));
        assert_eq!(text(MouseAct::Release(MouseButton::Right), NONE).as_deref(), Some("\x1b[<2;300;10m"));
        assert_eq!(text(MouseAct::Move(Some(MouseButton::Left)), CTRL).as_deref(), Some("\x1b[<48;300;10M"));
        assert_eq!(text(MouseAct::Move(None), NONE), None);

        let bytes = TerminalModes { mouse: MouseReports::PressesAndReleases, ..SHELL };
        assert_eq!(bytes.mouse(press, 1, 2, NONE), Some(b"\x1b[M \"#".to_vec()));
        assert_eq!(bytes.mouse(MouseAct::Release(MouseButton::Left), 1, 2, NONE), Some(b"\x1b[M#\"#".to_vec()));
        assert_eq!(bytes.mouse(press, 299, 0, NONE), None, "one byte cannot say that cell");
        let utf8 = TerminalModes { mouse_encoding: MouseEncoding::Utf8, ..bytes };
        assert_eq!(utf8.mouse(press, 299, 0, NONE), Some("\x1b[M \u{14c}!".as_bytes().to_vec()));
    }

    #[test]
    fn a_wheel_scrolls_the_lines_above_unless_the_program_has_the_whole_screen() {
        assert_eq!(SHELL.wheel(-3, 0, 0, NONE), b"");
        // `less` asks for no pointer, but has the second screen.
        let less = TerminalModes { alternate_screen: true, application_cursor: true, ..SHELL };
        assert_eq!(less.wheel(2, 0, 0, NONE), b"\x1bOB\x1bOB");
        assert_eq!(less.wheel(-1, 0, 0, NONE), b"\x1bOA");
        let vim = TerminalModes { mouse: MouseReports::Drags, mouse_encoding: MouseEncoding::Sgr, ..less };
        assert_eq!(vim.wheel(1, 4, 5, NONE), b"\x1b[<65;5;6M");
        assert_eq!(vim.wheel(0, 4, 5, NONE), b"");
    }

    #[test]
    fn queued_terminal_input_streams_in_order_without_size_cap_and_interrupts_cleanly() {
        let win = Some(WindowId::new(1));
        let mut queue = TerminalInput::default();
        let paste = vec![b'a'; TERMINAL_INPUT_CHUNK * 3 + 5];
        queue.enqueue(win, &paste);
        queue.enqueue(win, b"\r");
        assert_eq!(queue.pending_bytes(), paste.len() + 1);

        let mut sent = Vec::new();
        let mut budget = TERMINAL_INPUT_CHUNK * 2;
        assert_eq!(
            queue.flush_steps(|chunk| {
                if chunk.len() > budget {
                    return WriteStep::from_io_error(ErrorKind::WouldBlock);
                }
                budget -= chunk.len();
                sent.extend_from_slice(chunk);
                WriteStep::Taken
            }),
            FlushOutcome::Ready
        );
        assert_eq!(sent.len(), TERMINAL_INPUT_CHUNK * 2);
        assert!(!queue.is_empty());

        // Large entries (>4 MiB) are accepted and stay queued behind earlier bytes.
        let large = vec![b'b'; 5 * 1024 * 1024];
        queue.enqueue(win, &large);
        assert_eq!(queue.pending_bytes(), (paste.len() + 1 - sent.len()) + large.len());

        assert_eq!(
            queue.flush_steps(|chunk| {
                sent.extend_from_slice(chunk);
                WriteStep::Taken
            }),
            FlushOutcome::Ready
        );
        assert!(queue.is_empty());
        assert_eq!(sent.len(), paste.len() + 1 + large.len());
        assert_eq!(&sent[paste.len()..paste.len() + 2], b"\rb");

        // Interrupt drops remaining pending bytes and places Ctrl+C first.
        queue.enqueue(win, &vec![b'z'; TERMINAL_INPUT_CHUNK * 4]);
        queue.interrupt(win, &[0x03]);
        let mut interrupted = Vec::new();
        assert_eq!(
            queue.flush_steps(|chunk| {
                interrupted.extend_from_slice(chunk);
                WriteStep::Taken
            }),
            FlushOutcome::Ready
        );
        assert_eq!(interrupted, [0x03]);

        // BrokenPipe frees the queue via real error classification.
        queue.enqueue(win, b"gone");
        assert_eq!(queue.flush_steps(|_| WriteStep::from_io_error(ErrorKind::BrokenPipe)), FlushOutcome::SessionEnded);
        assert!(queue.is_empty());
    }

    #[test]
    fn real_io_error_classification_preserves_interrupted_bytes_and_reports_unknown_without_replay() {
        let win = Some(WindowId::new(7));
        let mut queue = TerminalInput::default();
        queue.enqueue(win, b"hello ");
        queue.enqueue(win, b"world");

        // Interrupted & WouldBlock classify as NotNow: all bytes stay queued and arrive once on recovery.
        for kind in [ErrorKind::Interrupted, ErrorKind::WouldBlock, ErrorKind::TimedOut] {
            assert_eq!(queue.flush_steps(|_| WriteStep::from_io_error(kind)), FlushOutcome::Ready);
            assert_eq!(queue.pending_bytes(), 11, "{kind:?} must keep all untaken bytes in order");
        }
        let mut delivered = Vec::new();
        assert_eq!(
            queue.flush_steps(|chunk| {
                delivered.extend_from_slice(chunk);
                WriteStep::Taken
            }),
            FlushOutcome::Ready
        );
        assert_eq!(delivered, b"hello world");
        assert!(queue.is_empty());

        // Ambiguous I/O error classifies as Unknown: reports originating window and never replays that slice.
        queue.enqueue(win, b"ambiguous");
        queue.enqueue(win, b"after");
        assert_eq!(queue.flush_steps(|_| WriteStep::from_io_error(ErrorKind::Other)), FlushOutcome::UnknownWrite(win));
        let mut after = Vec::new();
        assert_eq!(
            queue.flush_steps(|chunk| {
                after.extend_from_slice(chunk);
                WriteStep::Taken
            }),
            FlushOutcome::Ready
        );
        assert_eq!(after, b"after", "ambiguous slice must not be replayed, later entry still delivers");
    }
}
