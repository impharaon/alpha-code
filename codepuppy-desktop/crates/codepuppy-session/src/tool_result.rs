//! What a tool of ours gave, made ready for its step: no secret is in it and nothing that only a terminal understands.
//! As much of it shows at once as in the released client (`cards/tool-card-model.ts`). What that one leaves out for good
//! is kept, up to what it reads at all, for a user who asks for it.
//!
//! Whether a step shows it is not said here: [`ToolDisplaySnapshotV1::from_report`] drops it with everything else of a
//! tool nobody vouches for.
//!
//! [`ToolDisplaySnapshotV1::from_report`]: crate::ToolDisplaySnapshotV1::from_report

use std::sync::Arc;

use codepuppy_contracts::session::{Excerpt, StepResult};

use crate::tool_display::{is_invisible_format, scrub_secrets};

/// How many characters of a text are read.
const READ_CHARS: usize = 64_000;
/// How many characters and lines of what a command wrote show at once, and how many characters of an error.
const SHOWN_CHARS: usize = 16_000;
const SHOWN_LINES: usize = 400;
const ERROR_CHARS: usize = 4_000;
/// A text is cut at a space at most this many characters before its end, so that no half of a secret is left that
/// nothing recognises.
const LOOK_BACK: usize = 512;

/// What a command wrote, and the code it ended with.
pub fn wrote(text: &str, exit: Option<i64>) -> StepResult {
    StepResult::Wrote { text: excerpt(text, SHOWN_CHARS, SHOWN_LINES), exit }
}

/// Why a call did not work, in the words of the tool.
pub fn error(text: &str) -> Excerpt<str> {
    excerpt(text, ERROR_CHARS, usize::MAX)
}

fn excerpt(raw: &str, chars: usize, lines: usize) -> Excerpt<str> {
    let (read, is_cut) = readable(raw);
    let text = scrub_secrets(&plain(read));
    let text = text.trim_end();
    let after = |found: Option<(usize, char)>| found.map_or(text.len(), |(at, _)| at);
    let line = text.match_indices('\n').nth(lines.saturating_sub(1)).map_or(text.len(), |(at, _)| at);
    Excerpt { first: after(text.char_indices().nth(chars)).min(line), all: Arc::from(text), is_cut }
}

/// As much of `raw` as is read, and whether that is not all of it.
fn readable(raw: &str) -> (&str, bool) {
    let Some((end, _)) = raw.char_indices().nth(READ_CHARS) else { return (raw, false) };
    let read = &raw[..end];
    let window = read.char_indices().nth_back(LOOK_BACK - 1).map_or(0, |(at, _)| at);
    let at = read[window..].rfind(char::is_whitespace).map_or(window, |at| window + at);
    (&read[..at], true)
}

/// `text` as it is read: without the signs that colour a terminal, and of a line that was written over only what
/// stood there last.
fn plain(text: &str) -> String {
    let text = without_escapes(text);
    let mut plain = String::with_capacity(text.len());
    for (number, line) in text.split('\n').enumerate() {
        if number > 0 {
            plain.push('\n');
        }
        let line = line.trim_end_matches('\r');
        let last = line.rsplit('\r').next().unwrap_or(line);
        plain.extend(
            last.chars().filter(|letter| !is_invisible_format(*letter) && (*letter == '\t' || !letter.is_control())),
        );
    }
    plain
}

/// `text` without the sequences that begin with an escape: `ESC [ … letter`, `ESC ] … BEL` and the short ones.
fn without_escapes(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut letters = text.chars().peekable();
    while let Some(letter) = letters.next() {
        if letter != '\u{1b}' {
            plain.push(letter);
            continue;
        }
        match letters.next_if(|next| *next != '\n') {
            Some('[') => while letters.next_if(|next| !matches!(next, '@'..='~' | '\n')).is_some() {},
            Some(']' | 'P' | '_' | '^') => {
                while letters.next_if(|next| !matches!(next, '\u{7}' | '\u{1b}' | '\n')).is_some() {}
                letters.next_if(|next| *next == '\u{1b}');
            }
            Some('(' | ')' | '#') => {}
            _ => continue,
        }
        letters.next_if(|next| *next != '\n');
    }
    plain
}
