//! What a terminal session wrote, as text (writer `terminal-lease`). The workspace page shows lines, not a
//! screen: the line being written follows carriage returns, backspaces and erasing, so progress and
//! line editing read as they do on a terminal, and every other control sequence is left out.

use std::collections::VecDeque;

/// Lines of one terminal kept; the oldest go first.
pub const TERMINAL_LINES: usize = 1_000;
/// Cells of one line. A longer one continues on the next.
pub const TERMINAL_LINE_CELLS: usize = 1_000;
/// Longest control sequence read; a longer one is text that only looked like one.
const SEQUENCE_CHARS: usize = 256;
/// The second cell of a character that takes two.
const FILLER: char = '\0';

#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum Reading {
    #[default]
    Text,
    /// After `ESC`.
    Escape,
    /// After `ESC` and one of the bytes that name a character set: one more belongs to it.
    Charset,
    /// Inside `ESC [`, with its parameters.
    Control(String),
    /// Inside a title or another string nobody sees, until `BEL` or `ESC \`.
    Hidden { escape: bool },
}

/// The bounded text of one terminal.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TerminalText {
    lines: VecDeque<String>,
    line: Vec<char>,
    column: usize,
    reading: Reading,
    /// Bytes of a character whose end has not arrived.
    partial: Vec<u8>,
}

/// Cells `c` takes: two for the wide scripts and pictures, one otherwise.
const fn width(c: char) -> usize {
    match c as u32 {
        0x1100..=0x115f
        | 0x2e80..=0xa4cf
        | 0xac00..=0xd7a3
        | 0xf900..=0xfaff
        | 0xfe30..=0xfe6f
        | 0xff00..=0xff60
        | 0xffe0..=0xffe6
        | 0x1f300..=0x1f64f
        | 0x1f900..=0x1f9ff
        | 0x20000..=0x3fffd => 2,
        _ => 1,
    }
}

impl TerminalText {
    /// Takes the next bytes the session wrote; they may end in the middle of anything.
    pub fn feed(&mut self, bytes: &[u8]) {
        let mut pending = std::mem::take(&mut self.partial);
        pending.extend_from_slice(bytes);
        let mut rest = pending.as_slice();
        loop {
            match std::str::from_utf8(rest) {
                Ok(text) => return text.chars().for_each(|c| self.take(c)),
                Err(error) => {
                    let (text, after) = rest.split_at(error.valid_up_to());
                    String::from_utf8_lossy(text).chars().for_each(|c| self.take(c));
                    let Some(wrong) = error.error_len() else {
                        self.partial = after.to_vec();
                        return;
                    };
                    self.take(char::REPLACEMENT_CHARACTER);
                    rest = &after[wrong..];
                }
            }
        }
    }

    /// Everything kept, without the blanks a program left at the end of a line.
    pub fn text(&self) -> String {
        let line: String = self.line.iter().filter(|cell| **cell != FILLER).collect();
        let mut text = String::new();
        for kept in &self.lines {
            text.push_str(kept);
            text.push('\n');
        }
        text.push_str(line.trim_end());
        text
    }

    fn take(&mut self, c: char) {
        match std::mem::take(&mut self.reading) {
            Reading::Text => self.shown(c),
            Reading::Escape => match c {
                '[' => self.reading = Reading::Control(String::new()),
                ']' | 'P' | 'X' | '^' | '_' => self.reading = Reading::Hidden { escape: false },
                '(' | ')' | '*' | '+' | '#' | '%' => self.reading = Reading::Charset,
                '\u{1b}' => self.reading = Reading::Escape,
                _ => {}
            },
            Reading::Charset => {}
            Reading::Control(mut parameters) => match c {
                '\u{40}'..='\u{7e}' => self.control(c, &parameters),
                '\u{1b}' => self.reading = Reading::Escape,
                _ if parameters.len() < SEQUENCE_CHARS => {
                    parameters.push(c);
                    self.reading = Reading::Control(parameters);
                }
                _ => {}
            },
            Reading::Hidden { escape } => match c {
                '\u{7}' => {}
                '\\' if escape => {}
                _ => self.reading = Reading::Hidden { escape: c == '\u{1b}' },
            },
        }
    }

    fn shown(&mut self, c: char) {
        match c {
            '\u{1b}' => self.reading = Reading::Escape,
            '\n' => self.end_line(),
            '\r' => self.column = 0,
            '\u{8}' => self.column = self.column.saturating_sub(1),
            '\t' => {
                let stop = (self.column / 8 + 1) * 8;
                while self.column < stop.min(TERMINAL_LINE_CELLS) {
                    if self.column == self.line.len() {
                        self.line.push(' ');
                    }
                    self.column += 1;
                }
            }
            _ if c.is_control() => {}
            _ => self.put(c),
        }
    }

    fn put(&mut self, c: char) {
        if self.column + width(c) > TERMINAL_LINE_CELLS {
            self.end_line();
        }
        for cell in std::iter::once(c).chain(std::iter::repeat_n(FILLER, width(c) - 1)) {
            // The cursor may have moved past the end of the line.
            while self.line.len() <= self.column {
                self.line.push(' ');
            }
            // Half of a wide character cannot stay behind.
            if self.line[self.column] == FILLER && cell != FILLER && self.column > 0 {
                self.line[self.column - 1] = ' ';
            }
            if self.line.get(self.column + 1) == Some(&FILLER) {
                self.line[self.column + 1] = ' ';
            }
            self.line[self.column] = cell;
            self.column += 1;
        }
    }

    fn end_line(&mut self) {
        let line: String = self.line.drain(..).filter(|cell| *cell != FILLER).collect();
        self.lines.push_back(line.trim_end().to_owned());
        if self.lines.len() > TERMINAL_LINES {
            self.lines.pop_front();
        }
        self.column = 0;
    }

    /// One `ESC [ … final` sequence. Those that move between lines have nothing to move on here.
    fn control(&mut self, last: char, parameters: &str) {
        let first = parameters.split(';').next().unwrap_or_default();
        let count = first.parse::<usize>().unwrap_or(1).clamp(1, TERMINAL_LINE_CELLS);
        match last {
            'C' => self.column = (self.column + count).min(TERMINAL_LINE_CELLS),
            'D' => self.column = self.column.saturating_sub(count),
            'G' => self.column = count - 1,
            'K' => match first {
                "1" => self.line.iter_mut().take(self.column + 1).for_each(|cell| *cell = ' '),
                "2" => self.line.clear(),
                _ => self.line.truncate(self.column),
            },
            'P' => {
                let from = self.column.min(self.line.len());
                let until = (from + count).min(self.line.len());
                self.line.drain(from..until);
            }
            // The screen was cleared: what was above it is gone from sight there too.
            'J' if matches!(first, "2" | "3") => {
                self.lines.clear();
                self.line.clear();
                self.column = 0;
            }
            'J' => self.line.truncate(self.column),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(written: &str) -> String {
        let mut whole = TerminalText::default();
        whole.feed(written.as_bytes());
        // However the bytes are cut, they read the same.
        let mut cut = TerminalText::default();
        written.as_bytes().iter().for_each(|byte| cut.feed(&[*byte]));
        assert_eq!(whole, cut);
        whole.text()
    }

    #[test]
    fn a_shell_prompt_reads_as_it_does_on_a_terminal() {
        // What `zsh -f -i` wrote on macOS 26.3 for `tty` with `TERM=dumb`, its line-end mark included.
        let mark = format!("%{}\r \r\r", " ".repeat(79));
        let written =
            format!("{mark}host% \u{1b}[?2004htty\u{1b}[?2004l\r\r\n/dev/ttys009\r\n{mark}host% \u{1b}[?2004h");
        assert_eq!(read(&written), "host% tty\n/dev/ttys009\nhost%");
    }

    #[test]
    fn progress_and_line_editing_replace_what_they_overwrite() {
        assert_eq!(read("10%\r55%\r100% done\r\n"), "100% done\n");
        assert_eq!(read("longer\rab\u{1b}[K"), "ab");
        assert_eq!(read("abc\u{8}\u{8}X"), "aXc");
        assert_eq!(read("abcdef\u{1b}[4D\u{1b}[2Pg"), "abgf");
        assert_eq!(read("a\tb"), "a       b");
        assert_eq!(read("中文\u{8}\u{8}  "), "中", "a wide character is erased as the two cells it takes");
        assert_eq!(read("中\u{8}x"), " x");
    }

    #[test]
    fn colours_titles_and_unknown_bytes_leave_no_trace() {
        assert_eq!(read("\u{1b}[1;31mred\u{1b}[0m \u{1b}]0;title\u{7}a\u{1b}]8;;x\u{1b}\\b\u{1b}(Bc\u{7}"), "red abc");
        assert_eq!(read("old\r\nscreen\u{1b}[2J\u{1b}[Hnew"), "new");
        let mut text = TerminalText::default();
        text.feed(b"a\xffb\xe4\xb8");
        assert_eq!(text.text(), "a\u{fffd}b");
        text.feed(b"\xad");
        assert_eq!(text.text(), "a\u{fffd}b中");
    }

    #[test]
    fn old_lines_go_and_an_endless_line_is_continued() {
        let mut text = TerminalText::default();
        for line in 0..TERMINAL_LINES + 5 {
            text.feed(format!("{line}\r\n").as_bytes());
        }
        assert!(text.text().starts_with("5\n6\n"));
        assert_eq!(text.text().lines().count(), TERMINAL_LINES);
        text.feed("x".repeat(TERMINAL_LINE_CELLS + 2).as_bytes());
        assert!(text.text().ends_with("x\nxx"));
    }
}
