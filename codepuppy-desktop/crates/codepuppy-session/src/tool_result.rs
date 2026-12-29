//! What a tool of ours gave, made ready for its step: no secret is in it and nothing that only a terminal understands.
//! As much of it shows at once as in the released client (`cards/tool-card-model.ts`). What that one leaves out for good
//! is kept, up to what it reads at all, for a user who asks for it.
//!
//! Whether a step shows it is not said here: [`ToolDisplaySnapshotV1::from_report`] drops it with everything else of a
//! tool nobody vouches for.
//!
//! [`ToolDisplaySnapshotV1::from_report`]: crate::ToolDisplaySnapshotV1::from_report

use std::sync::Arc;

use codepuppy_contracts::session::{
    AnsweredQuestion, ChangedRow, Excerpt, FileFate, FoundLine, FoundPage, GivenFile, GivenFrom, PlannedTask, StepFile,
    StepResult, TaskState,
};

use crate::tool_display::{REDACTED, is_invisible_format, sanitize, scrub_secrets};

/// How many characters of a text are read.
const READ_CHARS: usize = 64_000;
/// How many characters and lines of what a command wrote show at once, and how many characters of an error.
const SHOWN_CHARS: usize = 16_000;
const SHOWN_LINES: usize = 400;
const ERROR_CHARS: usize = 4_000;
/// How long a change is at most that is shown line by line, and how many of its rows show at once.
const CHANGE_CHARS: usize = 200_000;
const CHANGE_LINES: usize = 4_000;
const SHOWN_ROWS: usize = 160;
/// How many lines of a file that was written show at once.
const WRITTEN_LINES: usize = 2;
/// How many files and found lines show at once, how many pages, and how many of either are read.
const SHOWN_FILES: usize = 50;
const SHOWN_PAGES: usize = 8;
const READ_ITEMS: usize = 500;
/// How long one of them is at most.
const ITEM_CHARS: usize = 400;
/// How many files a call gives at most, how many are looked at for that, how many a task gives, and how long the name of
/// one is at most.
const CALL_FILES: usize = 6;
const READ_FILES: usize = 50;
const TASK_FILES: usize = 12;
const NAME_CHARS: usize = 200;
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

/// What was said of a turn that failed. A service may repeat the key it refused, and where on this computer something is
/// does not help the user here.
pub fn said_of_failure(text: &str) -> String {
    let (read, _) = readable(text);
    let text = scrub_secrets(&plain(read));
    let shown = text.char_indices().nth(ERROR_CHARS).map_or(&*text, |(end, _)| &text[..end]);
    let ends = |letter: char| letter.is_whitespace() || "\"'`()[]<>=,;".contains(letter);
    let words = shown.split_inclusive(ends).map(|word| match word.trim_end_matches(ends) {
        place if is_place_here(place) => format!("{REDACTED}{}", &word[place.len()..]),
        _ => word.to_owned(),
    });
    words.collect()
}

/// Whether `word` names a place of this computer by its whole path.
fn is_place_here(word: &str) -> bool {
    const ROOTS: [&str; 14] = [
        "users",
        "home",
        "private",
        "var",
        "tmp",
        "volumes",
        "opt",
        "library",
        "applications",
        "system",
        "root",
        "mnt",
        "etc",
        "usr",
    ];
    let path = match word.as_bytes() {
        [drive, b':', b'/' | b'\\', ..] => return drive.is_ascii_alphabetic(),
        [b'~', b'/' | b'\\', ..] => return true,
        [b'/' | b'\\', ..] => &word[1..],
        _ => return word.starts_with("file://"),
    };
    let first = path.split(['/', '\\']).next().unwrap_or_default().to_ascii_lowercase();
    ROOTS.contains(&&*first)
}

/// What was changed in a file: `patches` is how the tool wrote it down, `rows` takes that apart. A change that is too
/// long for a step is not taken apart at all.
pub fn changed(patches: &[&str], (added, removed): (u32, u32), rows: impl FnOnce() -> Vec<ChangedRow>) -> StepResult {
    let is_long = |patch: &&str| patch.len() > CHANGE_CHARS || patch.split('\n').nth(CHANGE_LINES).is_some();
    let rows = (!patches.iter().any(is_long)).then(|| {
        let mut is_in_key = false;
        let rows = rows().into_iter().map(|row| match row {
            ChangedRow::Line { change, old, new, text } => {
                ChangedRow::Line { change, old, new, text: line_of_change(&text, &mut is_in_key).into() }
            }
            ChangedRow::Gap => ChangedRow::Gap,
        });
        list(rows.collect(), SHOWN_ROWS, false)
    });
    StepResult::Changed { rows, added, removed }
}

/// One line of a change. A private key goes over many of them, and each has to keep its place.
fn line_of_change(text: &str, is_in_key: &mut bool) -> String {
    const MARK: &str = "PRIVATE KEY-----";
    let was_in_key = *is_in_key;
    if let Some(at) = text.rfind(MARK) {
        *is_in_key = text[..at].rfind("-----").is_some_and(|begins| text[begins..].starts_with("-----BEGIN "));
    }
    if was_in_key { REDACTED.to_owned() } else { scrub_secrets(&plain(text)) }
}

/// The file at `path`, which was written as `text`.
pub fn written(path: &str, text: &str) -> StepResult {
    let (read, _) = readable(text);
    let lines = read.split_terminator('\n').count();
    StepResult::Written { path: place(path), text: excerpt(text, SHOWN_CHARS, WRITTEN_LINES), lines }
}

/// The files that were changed together, each with how many lines came and went.
pub fn files_changed<'a>(files: impl IntoIterator<Item = (&'a str, FileFate, u32, u32)>) -> StepResult {
    let file = |(path, fate, added, removed)| StepFile { path: place(path), fate: Some((fate, added, removed)) };
    StepResult::Files(list(files.into_iter().map(file).collect(), SHOWN_FILES, false))
}

/// The list of tasks as the assistant wrote it last.
pub fn tasks<'a>(tasks: impl IntoIterator<Item = (&'a str, TaskState)>) -> StepResult {
    let task = |(words, state)| PlannedTask { words: item(words), state };
    StepResult::Tasks(tasks.into_iter().take(READ_ITEMS).map(task).collect())
}

/// What the user was asked: each question with the options it had and what was answered to it.
pub fn answered<'a>(asked: impl IntoIterator<Item = (&'a str, Vec<&'a str>, Vec<&'a str>)>) -> StepResult {
    let whole = |words: &str| scrub_secrets(plain(readable(words).0).trim());
    let question = |(question, options, answers): (&str, Vec<&str>, Vec<&str>)| AnsweredQuestion {
        question: whole(question),
        options: options.iter().take(READ_ITEMS).map(|words| (item(words), answers.contains(words))).collect(),
        own: answers.iter().filter(|words| !options.contains(words)).take(READ_ITEMS).map(|own| whole(own)).collect(),
    };
    StepResult::Answers(asked.into_iter().take(READ_ITEMS).map(question).collect())
}

/// The files at `paths`, which were found or are in the folder that was read. `is_short` when the tool left some out.
pub fn files_found<'a>(paths: impl IntoIterator<Item = &'a str>, is_short: bool) -> StepResult {
    let mut paths = paths.into_iter();
    let files = paths.by_ref().take(READ_ITEMS).map(|path| StepFile { path: place(path), fate: None }).collect();
    StepResult::Files(list(files, SHOWN_FILES, is_short || paths.next().is_some()))
}

/// The lines `rows` that were found when somebody looked for `pattern`. Where it stands in them is only marked when it
/// stands there letter by letter: the pattern comes from the model and is run by nobody here.
pub fn lines_found(rows: impl IntoIterator<Item = FoundLine>, pattern: &str, is_short: bool) -> StepResult {
    let mut rows = rows.into_iter();
    let shown = rows.by_ref().take(READ_ITEMS).map(|row| match row {
        FoundLine::File(path) => FoundLine::File(place(&path)),
        FoundLine::Line { number, text, .. } => {
            let text = item(&text);
            let hits = text.match_indices(pattern).filter(|(_, hit)| !hit.is_empty());
            let hits = hits.map(|(at, hit)| at..at + hit.len()).collect();
            FoundLine::Line { number, text: text.into(), hits }
        }
    });
    let shown = shown.collect();
    StepResult::Lines(list(shown, SHOWN_FILES, is_short || rows.next().is_some()))
}

/// The pages a search found, by address and title. What has no address of the web is left out.
pub fn pages_found<'a>(pages: impl IntoIterator<Item = (&'a str, Option<&'a str>)>) -> StepResult {
    let mut found: Vec<FoundPage> = Vec::new();
    for (url, title) in pages.into_iter().take(READ_ITEMS) {
        let Some((url, address, host)) = address_of(url) else { continue };
        if found.iter().any(|page| page.url == url) {
            continue;
        }
        let title =
            title.map(|title| item(title.trim())).filter(|title| !title.is_empty() && !title.starts_with("http"));
        found.push(FoundPage { url, title, address, host });
    }
    StepResult::Pages(list(found, SHOWN_PAGES, false))
}

/// The files a call gave, each with where it stands in what the call answered, its media type and the path or the name it
/// goes by. `None` without any.
pub fn files_given<'a>(files: impl IntoIterator<Item = (usize, &'a str, Option<&'a str>)>) -> Option<StepResult> {
    let file = |(index, mime, name): (usize, &str, Option<&str>)| {
        let name = name.map(name_of).filter(|name| !name.is_empty()).unwrap_or_else(|| sanitize(mime, NAME_CHARS));
        (!mime.is_empty()).then(|| GivenFile { index, name, from: GivenFrom::Call { mime: mime.to_owned() } })
    };
    let files: Vec<GivenFile> = files.into_iter().take(READ_FILES).filter_map(file).take(CALL_FILES).collect();
    (!files.is_empty()).then(|| StepResult::Given(files.into()))
}

/// The files the task `run` of the cloud made, each by its id there and its name. `None` without any.
pub fn files_of_task<'a>(run: &str, files: impl IntoIterator<Item = (Option<&'a str>, &'a str)>) -> Option<StepResult> {
    let file = |(index, (id, name)): (usize, (Option<&str>, &str))| {
        let from = GivenFrom::Task { run: run.to_owned(), id: id.map(str::to_owned) };
        Some(GivenFile { index, name: name_of(name), from }).filter(|file| !file.name.is_empty())
    };
    let files: Vec<GivenFile> = files.into_iter().enumerate().filter_map(file).take(TASK_FILES).collect();
    (!files.is_empty() && !run.is_empty()).then(|| StepResult::Given(files.into()))
}

/// What the file at `path` is called. Where it is on this computer is not said.
fn name_of(path: &str) -> String {
    let name = path.trim().trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or_default();
    sanitize(&scrub_secrets(&sanitize(name, usize::MAX)), NAME_CHARS)
}

/// Where `url` leads without the name and password of anybody, how it is shown, and whose page it is.
fn address_of(url: &str) -> Option<(String, String, String)> {
    let url = url.trim();
    let scheme = ["https://", "http://"].into_iter().find(|scheme| url.starts_with(scheme))?;
    if url.chars().count() > ITEM_CHARS * 5 || url.chars().any(|letter| letter.is_whitespace() || letter.is_control()) {
        return None;
    }
    let rest = &url[scheme.len()..];
    let (site, place) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
    let site = site.rsplit('@').next().filter(|site| !site.is_empty())?;
    let shown = place.split(['?', '#']).next().unwrap_or_default().trim_end_matches('/');
    let shown = item(&format!("{scheme}{site}{shown}"));
    let whole = format!("{scheme}{site}{place}");
    // A page whose address is a secret opens without it.
    let whole = if scrub_secrets(&whole) == whole { whole } else { shown.clone() };
    Some((whole, shown, site.strip_prefix("www.").unwrap_or(site).to_owned()))
}

/// One of many on a line of its own.
fn item(text: &str) -> String {
    let text = scrub_secrets(plain(text).replace('\n', " ").trim_end());
    match text.char_indices().nth(ITEM_CHARS) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text,
    }
}

fn list<T>(all: Vec<T>, first: usize, is_cut: bool) -> Excerpt<[T]> {
    Excerpt { first: all.len().min(first), all: all.into(), is_cut }
}

/// The path of a file as it is shown: in the home of the user it begins there.
fn place(path: &str) -> String {
    let path = scrub_secrets(&sanitize(path, usize::MAX));
    let mut parts = path.splitn(4, ['/', '\\']);
    let (drive, homes, _user, below) = (parts.next(), parts.next(), parts.next(), parts.next());
    let is_home = drive.is_some_and(|drive| drive.is_empty() || drive.ends_with(':'))
        && homes.is_some_and(|homes| matches!(homes, "Users" | "home"));
    match below.filter(|_| is_home) {
        Some(below) => format!("~/{below}"),
        None => path,
    }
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
