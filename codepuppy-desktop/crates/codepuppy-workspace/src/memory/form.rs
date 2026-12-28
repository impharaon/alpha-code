//! The form of one memory file: a head of `key: value` lines between two `---` lines, and the text below it. The user
//! writes and edits such files by hand, so everything is read: a file without a head is a memory that belongs nowhere
//! yet, and lines of the head this application does not know are kept as they are.

use codepuppy_contracts::primitives::{RevisionToken, UtcTimestamp};

use super::{Memory, MemoryContextKey, MemoryId, MemoryItem, MemoryScope, MemoryState};
use crate::sha256::sha256;

const FENCE: &str = "---";
const USER_PRIVATE: &str = "user-private";
const UNASSIGNED: &str = "unassigned";
const PROJECT: &str = "project:";
const CANDIDATE: &str = "candidate";
const ACTIVE: &str = "active";
pub(super) const SUFFIX: &str = ".md";
/// What a title gives to the name of its file at most, and what a file is called whose title gives nothing.
const MAX_SLUG: usize = 40;
const NAMELESS: &str = "memory";

/// The lines of the head this application reads.
#[derive(Default)]
struct Head {
    id: Option<String>,
    title: Option<String>,
    scope: Option<String>,
    state: Option<String>,
    /// Every other line, for the user or another application.
    rest: Vec<String>,
}

/// One line of text: line breaks become spaces.
fn one_line(text: &str) -> String {
    text.split(['\r', '\n']).map(str::trim).filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" ")
}

/// A line `name: value` of the head, parted behind the colon; one that is indented or a list belongs to the line above
/// it.
fn name_of(line: &str) -> Option<(&str, &str)> {
    let (name, value) = line.split_at(line.find(':')? + 1);
    let is_name = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-');
    let word = name.trim_end_matches(':');
    (!word.is_empty() && !word.starts_with('-') && word.bytes().all(is_name)).then(|| (name, value.trim()))
}

/// Splits `text` into its head and what is below it. Without one `name: value` line between the two fences they are no
/// head but rules the user drew.
fn split(text: &str) -> (Head, String) {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text).replace("\r\n", "\n");
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let is_fence = |line: &&str| line.trim_end() == FENCE;
    let end = lines.first().filter(|line| is_fence(line)).and_then(|_| lines.iter().skip(1).position(is_fence));
    let head = end.map_or(&[][..], |end| &lines[1..=end]);
    if !head.iter().any(|line| name_of(line).is_some()) {
        return (Head::default(), text);
    }
    let mut read = Head::default();
    for line in head {
        let value = |value: &str| Some(value.to_owned()).filter(|value| !value.is_empty());
        match name_of(line) {
            Some(("id:", id)) => read.id = value(id),
            Some(("title:", title)) => read.title = value(title),
            Some(("scope:", scope)) => read.scope = value(scope),
            Some(("state:", state)) => read.state = value(state),
            _ => read.rest.push(line.trim_end().to_owned()),
        }
    }
    (read, lines[head.len() + 2..].concat())
}

fn scope_of(head: &Head) -> MemoryScope {
    match head.scope.as_deref() {
        Some(USER_PRIVATE) => MemoryScope::UserPrivate,
        Some(scope) => {
            let key = scope.strip_prefix(PROJECT).and_then(MemoryContextKey::of_project);
            key.map_or(MemoryScope::Unassigned, MemoryScope::Project)
        }
        None => MemoryScope::Unassigned,
    }
}

/// The first heading of `body`.
fn heading(body: &str) -> Option<&str> {
    let words = |line: &'_ str| -> Option<usize> { line.strip_prefix('#')?.starts_with([' ', '\t']).then_some(1) };
    let mut headings = body.lines().filter_map(|line| Some(line.get(words(line)?..)?.trim()));
    headings.find(|words| !words.is_empty())
}

/// The identity of a file that names none, or one another file has already: by its name, so it stays the same.
pub(super) fn id_of_name(name: &str) -> MemoryId {
    MemoryId(format!("path-{}", &sha256(name.as_bytes()).to_hex()[..16]))
}

/// The memory the file `name` holds; `is_taken` says which identities other files have.
pub(super) fn read(
    name: &str,
    text: &str,
    revision: RevisionToken,
    updated_at: UtcTimestamp,
    is_taken: impl Fn(&MemoryId) -> bool,
) -> Memory {
    let (head, body) = split(text);
    let scope = scope_of(&head);
    let named = head.title.or_else(|| heading(&body).map(str::to_owned));
    let title = named.unwrap_or_else(|| name.strip_suffix(SUFFIX).unwrap_or(name).to_owned());
    // A copy of a file names the identity of the first one.
    let id = head.id.map(MemoryId).filter(|id| !is_taken(id)).unwrap_or_else(|| id_of_name(name));
    let state = if head.state.as_deref() == Some(CANDIDATE) { MemoryState::Candidate } else { MemoryState::Active };
    let item = MemoryItem { id, title, scope, state, revision, updated_at, utc_offset: 0, file: name.to_owned() };
    Memory { item, body, rest: head.rest }
}

/// The file that holds `memory`.
pub(super) fn write(memory: &Memory) -> String {
    let Memory { item, body, rest } = memory;
    let scope = match &item.scope {
        MemoryScope::UserPrivate => USER_PRIVATE.to_owned(),
        MemoryScope::Project(key) => format!("{PROJECT}{}", key.as_str()),
        MemoryScope::Unassigned => UNASSIGNED.to_owned(),
    };
    let state = if item.state == MemoryState::Candidate { CANDIDATE } else { ACTIVE };
    let title = one_line(&item.title);
    let mut text = format!("{FENCE}\nid: {}\ntitle: {title}\nscope: {scope}\nstate: {state}\n", item.id.0);
    rest.iter().for_each(|line| text += &format!("{line}\n"));
    text += &format!("{FENCE}\n{body}");
    if !body.ends_with('\n') {
        text.push('\n');
    }
    text
}

/// What a new file of a memory called `title` is named, with the identity it has.
pub(super) fn file_name(title: &str, id: &MemoryId) -> String {
    let is_word = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit();
    let lower = title.to_ascii_lowercase();
    let words: Vec<&str> = lower.split(|c| !is_word(c)).filter(|word| !word.is_empty()).collect();
    let mut slug = words.join("-");
    slug.truncate(MAX_SLUG);
    let slug = if slug.is_empty() { NAMELESS } else { slug.as_str() };
    format!("{slug}-{}{SUFFIX}", id.0.get(..8).unwrap_or(&id.0))
}
