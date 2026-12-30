//! What the user wrote on lines of the changes of a turn. It waits in the draft's window and goes behind the next
//! message there, as the released client sends it (`stores/session-review-comments.ts`), and comes back with it when
//! it does not arrive. A message that calls something goes without them: of what may be a call they stay until it is
//! known that it was none, and are gone then unless they were changed meanwhile. They are kept with the draft.

use std::collections::{BTreeMap, BTreeSet};

use codepuppy_contracts::entities::{MessageId, SessionId, WindowId};
use codepuppy_contracts::primitives::Sha256Digest;
use codepuppy_contracts::session::{
    ChangeSide, CommentId, CommentedLine, PromptPartSnapshotV1, PromptSubmissionSnapshot, SentComment,
};

use crate::{DraftKey, SessionService, Snapshot, slash_call};

/// What the user wrote on one line.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(from = "crate::unsent::PersistedComment", into = "crate::unsent::PersistedComment")]
pub struct ReviewComment {
    pub id: CommentId,
    /// Which of its texts this is.
    pub(crate) revision: u32,
    pub line: CommentedLine,
    pub note: String,
}

/// A comment that is being written: whose draft it is of, the line it was begun on, whatever the window shows and the
/// file becomes meanwhile, the comment it began from as that was, and its text. The [`SessionService`] has the one of
/// every window, and nobody else has any of it.
///
/// Whatever ends the writing, be it another line, a closed window or the end of the application, asks
/// [one rule](SessionService::put_comment_down): words the user wrote are a comment of that draft from then on, and
/// words that are as they were are nothing new, also when the comment they are from went with a message.
///
/// When the application is gone at once nobody asks it. The words are kept with the drafts, and are those of a closed
/// window in the next run until one [goes on](SessionService::goes_on_writing) with them.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(from = "crate::unsent::PersistedWriting", into = "crate::unsent::PersistedWriting")]
pub struct CommentWriting {
    pub(crate) draft: DraftKey,
    pub line: CommentedLine,
    /// The comment as it was when this was begun; a new one is none yet.
    pub(crate) began: Option<ReviewComment>,
    pub text: String,
}

impl CommentWriting {
    /// The comment that gets this text; a new one is none yet.
    pub fn of(&self) -> Option<CommentId> {
        self.began.as_ref().map(|comment| comment.id)
    }

    /// Whether it is about the changes of `session`.
    pub fn is_in(&self, session: &SessionId) -> bool {
        self.draft.session.as_ref() == Some(session)
    }

    fn is_of(&self, draft: &DraftKey, id: Option<CommentId>) -> bool {
        self.draft == *draft && self.of() == id
    }

    /// Whether the user wrote something that is nowhere else.
    pub(crate) fn has_new_words(&self) -> bool {
        let note = self.text.trim();
        !note.is_empty() && self.began.as_ref().is_none_or(|began| began.note != note)
    }
}

/// How much of a comment its name says.
const NAMED: usize = 24;

impl ReviewComment {
    /// What it is called over the message: its file, its line and how it begins.
    pub fn label(&self) -> String {
        let file = self.line.path.rsplit('/').next().unwrap_or_default();
        let note = self.note.split_whitespace().collect::<Vec<_>>().join(" ");
        let begins: String = note.chars().take(NAMED).collect();
        let more = if begins.len() < note.len() { "…" } else { "" };
        format!("{file}:{} · \"{}{more}\"", self.line.line, begins.trim_end())
    }

    pub(crate) fn is_same_revision(&self, other: &ReviewComment) -> bool {
        (self.id, self.revision) == (other.id, other.revision)
    }
}

/// A comment restored from a sent message so it can return above the composer during an edit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RestoredComment {
    pub(crate) line: CommentedLine,
    pub(crate) note: String,
}

/// The comments a message takes along, each as it was then.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Claim {
    pub(crate) taken: Vec<ReviewComment>,
    /// Whether they really go with it: what looks like a call is only known once the engine was asked.
    pub(crate) is_sure: bool,
    /// Those about lines of an older turn.
    pub(crate) outdated: BTreeSet<CommentId>,
}

impl Claim {
    pub fn is_empty(&self) -> bool {
        self.taken.is_empty()
    }

    pub(crate) fn len(&self) -> usize {
        self.taken.len()
    }

    pub(crate) fn taken(&self) -> &[ReviewComment] {
        &self.taken
    }

    /// It without what went along with `other`. One that was rewritten since did not.
    pub(crate) fn without(&self, other: &Claim) -> Claim {
        let is_there = |one: &ReviewComment| other.is_sure && other.taken.iter().any(|sent| sent.is_same_revision(one));
        Claim { taken: self.taken.iter().filter(|comment| !is_there(comment)).cloned().collect(), ..self.clone() }
    }

    /// How the model reads it, behind the other parts of its message.
    pub(crate) fn part(&self) -> Option<PromptPartSnapshotV1> {
        let told = self.taken.iter().map(|comment| told(comment, self.outdated.contains(&comment.id)));
        joined(told.collect()).map(|text| PromptPartSnapshotV1::Text { text })
    }

    /// Those that go with it for sure, as they are in the chat once it has the message.
    pub(crate) fn as_sent(&self) -> Vec<SentComment> {
        match self.part().filter(|_| self.is_sure) {
            Some(PromptPartSnapshotV1::Text { text }) => said(&text).1,
            _ => Vec::new(),
        }
    }
}

/// The claims of messages the engine has while it is not known whether they called something, by message.
pub(crate) type OpenClaims = BTreeMap<MessageId, (DraftKey, Claim)>;

fn joined(told: Vec<String>) -> Option<String> {
    (!told.is_empty()).then(|| format!("{OPENS}\n{}\n{CLOSES}", told.join("\n")))
}

const OPENS: &str = "<review-comments>";
const CLOSES: &str = "</review-comments>";

pub(crate) fn is_comments(part: &PromptPartSnapshotV1) -> bool {
    matches!(part, PromptPartSnapshotV1::Text { text } if text.starts_with(OPENS) && text.ends_with(CLOSES))
}

/// One comment, as the model reads it.
fn told(ReviewComment { line, note, .. }: &ReviewComment, is_outdated: bool) -> String {
    let CommentedLine { path, side, line: number, is_changed, text, excerpt, .. } = line;
    let (side, change) = match side {
        ChangeSide::New => ("new", "add"),
        ChangeSide::Old => ("old", "del"),
    };
    let kind = if *is_changed { change } else { "context" };
    let outdated = if is_outdated { ", outdated" } else { "" };
    let mut told = vec![format!("- {path}:{number} ({side}, {kind}{outdated})"), format!("  > {text}")];
    if let Some(excerpt) = excerpt {
        // Nothing in the lines ends the fence around them.
        let longest = excerpt.split(|sign| sign != '`').map(str::len).max().unwrap_or_default();
        let fence = "`".repeat(longest.max(2) + 1);
        told.push(format!("  hunk:\n  {fence}diff"));
        told.extend(excerpt.split('\n').map(|line| format!("  {line}")));
        told.push(format!("  {fence}"));
    }
    let mut lines = note.split('\n');
    told.push(format!("  note: {}", lines.next().unwrap_or_default()));
    told.extend(lines.map(|line| format!("    {line}")));
    told.join("\n")
}

/// One comment parsed from a `<review-comments>` block with all metadata needed to display or restore it.
struct ParsedComment {
    sent: SentComment,
    side: ChangeSide,
    is_changed: bool,
    excerpt: Option<String>,
}

/// The comments [`told`] wrote as `block`. `None` for anything else.
fn read_parsed(block: &str) -> Option<Vec<ParsedComment>> {
    let mut lines = block.split('\n').peekable();
    let mut comments = Vec::new();
    while let Some(place) = lines.next() {
        let (place, kind) = place.strip_prefix("- ")?.strip_suffix(')')?.rsplit_once(" (")?;
        let (path, number) = place.rsplit_once(':')?;
        let (kind_head, is_outdated) = match kind.strip_suffix(", outdated") {
            Some(head) => (head, true),
            None => (kind, false),
        };
        let (side, is_changed) = match kind_head {
            "new, add" => (ChangeSide::New, true),
            "old, del" => (ChangeSide::Old, true),
            "new, context" => (ChangeSide::New, false),
            "old, context" => (ChangeSide::Old, false),
            _ => (ChangeSide::New, true),
        };
        let text = lines.next()?.strip_prefix("  > ")?;
        let mut said = lines.next()?;
        let mut excerpt = None;
        if said == "  hunk:" {
            let fence = lines.next()?.strip_suffix("diff")?;
            let mut hunk = Vec::new();
            let mut closed = false;
            for line in lines.by_ref() {
                if line == fence {
                    closed = true;
                    break;
                }
                hunk.push(line.strip_prefix("  ").unwrap_or(line));
            }
            if !closed {
                return None;
            }
            excerpt = Some(hunk.join("\n"));
            said = lines.next()?;
        }
        let mut note = said.strip_prefix("  note: ")?.to_owned();
        while let Some(more) = lines.next_if(|line| line.starts_with("    ")) {
            note.extend(["\n", &more[4..]]);
        }
        let (path, text) = (path.to_owned(), text.to_owned());
        let sent = SentComment { path, line: number.parse().ok()?, text, note, is_outdated };
        comments.push(ParsedComment { sent, side, is_changed, excerpt });
    }
    Some(comments)
}

fn split_comments(text: &str) -> Option<(&str, Vec<ParsedComment>)> {
    let block = text.strip_suffix(CLOSES)?.strip_suffix('\n')?;
    // No line of a comment begins like the block does: the last one that does begins it.
    let (before, block) = match block.rsplit_once(&format!("\n{OPENS}\n")) {
        Some(parted) => parted,
        None => ("", block.strip_prefix(OPENS)?.strip_prefix('\n')?),
    };
    Some((before, read_parsed(block)?))
}

/// What the user wrote in the message `text`, and the comments that went behind it. What only looks like those is
/// something the user wrote.
pub fn said(text: &str) -> (&str, Vec<SentComment>) {
    match split_comments(text) {
        Some((before, parsed)) => (before, parsed.into_iter().map(|c| c.sent).collect()),
        None => (text, Vec::new()),
    }
}

/// Like [`said`], restoring the [`CommentedLine`] details so the comments can return above the composer during edit.
pub(crate) fn said_with_lines<'a>(text: &'a str, turn: &MessageId) -> (&'a str, Vec<RestoredComment>) {
    match split_comments(text) {
        Some((before, parsed)) => {
            let restored = parsed
                .into_iter()
                .map(|ParsedComment { sent, side, is_changed, excerpt }| {
                    let patch = Sha256Digest::hash_bytes(excerpt.as_deref().unwrap_or(&sent.text).as_bytes());
                    let line = CommentedLine {
                        path: sent.path,
                        side,
                        line: sent.line,
                        is_changed,
                        text: sent.text,
                        excerpt,
                        turn: turn.clone(),
                        patch,
                    };
                    RestoredComment { line, note: sent.note }
                })
                .collect();
            (before, restored)
        }
        None => (text, Vec::new()),
    }
}

/// `submission` as it goes to what it calls: without the comments.
pub(crate) fn without_comments(submission: &PromptSubmissionSnapshot) -> PromptSubmissionSnapshot {
    let mut submission = submission.clone();
    submission.parts.retain(|part| !is_comments(part));
    submission
}

impl Snapshot {
    /// What the user wrote on lines and did not send from the draft of `key`, in the order it was written.
    pub fn comments_of(&self, key: &DraftKey) -> &[ReviewComment] {
        self.comments.get(key).map(Vec::as_slice).unwrap_or_default()
    }

    /// The comment `window` writes.
    pub fn writing_in(&self, window: WindowId) -> Option<&CommentWriting> {
        self.writing.get(&window)
    }

    /// The comment `window` writes about the changes of `session`.
    pub fn writing_on(&self, window: WindowId, session: &SessionId) -> Option<&CommentWriting> {
        self.writing_in(window).filter(|writing| writing.is_in(session))
    }

    /// The comments that go along with the next message from the draft of `key`, as the model reads them.
    /// `is_outdated` says which lines are of an older turn. `None` without any.
    pub fn comments_text(&self, key: &DraftKey, is_outdated: &dyn Fn(&CommentedLine) -> bool) -> Option<String> {
        let comments = self.comments_of(key).iter();
        let told: Vec<String> = comments.map(|comment| told(comment, is_outdated(&comment.line))).collect();
        joined(told)
    }

    /// The comments that go along with a message that says `text` from the draft of `key`.
    pub(crate) fn claimed(&self, key: &DraftKey, text: &str, is_outdated: &dyn Fn(&CommentedLine) -> bool) -> Claim {
        let outdated = self.comments_of(key).iter().filter(|comment| is_outdated(&comment.line));
        let outdated = outdated.map(|comment| comment.id).collect();
        Claim { taken: self.comments_of(key).to_vec(), is_sure: slash_call(text).is_none(), outdated }
    }

    /// The comments of `claim` are over the composer of `key` no more, except what was changed since.
    pub(crate) fn without_comments_of(&mut self, key: &DraftKey, claim: &Claim) {
        let is_taken = |comment: &ReviewComment| claim.taken.iter().any(|taken| taken.is_same_revision(comment));
        self.change_comments(key, |comments| comments.retain(|comment| !is_taken(comment)));
    }

    pub(crate) fn clear_comments(&mut self, key: &DraftKey) {
        self.comments.remove(key);
    }

    pub(crate) fn change_comments(&mut self, key: &DraftKey, change: impl FnOnce(&mut Vec<ReviewComment>)) {
        let mut comments = self.comments.remove(key).unwrap_or_default();
        change(&mut comments);
        if !comments.is_empty() {
            self.comments.insert(key.clone(), comments);
        }
    }
}

impl SessionService {
    /// The user wrote `note` on `line`, for the next message from the draft of `key`.
    pub fn comment(&mut self, key: &DraftKey, line: CommentedLine, note: String) -> CommentId {
        self.comments_written += 1;
        let id = CommentId(self.comments_written);
        self.snapshot.change_comments(key, |comments| comments.push(ReviewComment { id, revision: 0, line, note }));
        self.keep_draft(key);
        id
    }

    /// The comments `lines` that went along with a message nobody here sent are the user's from here on.
    pub(crate) fn claims_again(&mut self, lines: Vec<RestoredComment>) -> Claim {
        let ours = lines.into_iter().map(|RestoredComment { line, note }| {
            self.comments_written += 1;
            ReviewComment { id: CommentId(self.comments_written), revision: 0, line, note }
        });
        Claim { taken: ours.collect(), is_sure: true, outdated: BTreeSet::new() }
    }

    /// Those of `comments` that are not over the composer of `key` are there again, before the others or behind them.
    pub(crate) fn comments_come_back(&mut self, key: &DraftKey, mut comments: Vec<ReviewComment>, is_before: bool) {
        self.snapshot.change_comments(key, |now| {
            comments.retain(|old| !now.iter().any(|comment| comment.id == old.id));
            let at = if is_before { 0 } else { now.len() };
            now.splice(at..at, comments);
        });
    }

    /// The comment `id` says `note` now.
    pub fn rewrite_comment(&mut self, key: &DraftKey, id: CommentId, note: String) {
        self.snapshot.change_comments(key, |comments| {
            let written = comments.iter_mut().find(|comment| comment.id == id && comment.note != note);
            if let Some(comment) = written {
                comment.note = note;
                comment.revision += 1;
            }
        });
        self.keep_draft(key);
    }

    /// The window of `draft` writes on `line` of the changes there: a new comment, or the one with the id `of`. What it
    /// wrote before is put down, and the one it writes already goes on.
    pub fn begin_comment(&mut self, draft: DraftKey, line: CommentedLine, of: Option<CommentId>) {
        let before = self.snapshot.writing_in(draft.window);
        if before.is_some_and(|before| before.is_of(&draft, of) && before.line == line) {
            return;
        }
        self.put_comment_down(draft.window);
        let began = self.snapshot.comments_of(&draft).iter().find(|comment| Some(comment.id) == of).cloned();
        let text = began.as_ref().map(|comment| comment.note.clone()).unwrap_or_default();
        self.snapshot.writing.insert(draft.window, CommentWriting { draft, line, began, text });
    }

    /// The comment `window` writes says `text` now.
    pub fn type_comment(&mut self, window: WindowId, text: String) {
        self.snapshot.writing.entry(window).and_modify(|writing| writing.text = text);
    }

    /// `window` writes its comment no more, and what the user wrote is with its line from now on: as a new comment also
    /// when the one it changes went with a message meanwhile. Without a word it is none, and what is as it was when it
    /// was begun changes nothing.
    pub fn put_comment_down(&mut self, window: WindowId) -> Option<CommentWriting> {
        let writing = self.give_up_comment(window)?;
        if !writing.has_new_words() {
            return Some(writing);
        }
        let note = writing.text.trim();
        let there = self.snapshot.comments_of(&writing.draft).iter().find(|comment| Some(comment.id) == writing.of());
        match there.map(|comment| comment.id) {
            Some(id) => self.rewrite_comment(&writing.draft, id, note.to_owned()),
            None => drop(self.comment(&writing.draft, writing.line.clone(), note.to_owned())),
        }
        Some(writing)
    }

    /// `window` writes its comment no more, and nothing becomes of it.
    pub fn give_up_comment(&mut self, window: WindowId) -> Option<CommentWriting> {
        self.snapshot.writing.remove(&window)
    }

    /// The user ends the comment that `window` writes: it `is_kept`, or nothing becomes of it. One without a word is none
    /// to keep yet, and stays open.
    pub fn end_comment(&mut self, window: WindowId, is_kept: bool) -> Option<CommentWriting> {
        let writing = self.snapshot.writing.get(&window)?;
        match is_kept {
            true if writing.text.trim().is_empty() => None,
            true => self.put_comment_down(window),
            false => self.give_up_comment(window),
        }
    }

    /// Nobody goes on with `writing` for now: it is of a window that is closed.
    pub(crate) fn leave_writing(&mut self, writing: CommentWriting) {
        let free = (0..=u64::MAX).rev().map(WindowId::new).find(|window| !self.closed.contains(window));
        let Some(window) = free else { return };
        self.closed.insert(window);
        let draft = DraftKey { window, ..writing.draft };
        self.snapshot.writing.insert(window, CommentWriting { draft, ..writing });
    }

    /// The window of `key` shows its chat. It goes on with a comment that was being written there when an earlier run was
    /// gone at once, unless it writes one already.
    pub(crate) fn goes_on_writing(&mut self, key: &DraftKey) {
        let is_left = |(window, writing): &(&WindowId, &CommentWriting)| {
            self.closed.contains(window) && writing.draft.session == key.session
        };
        if self.closed.contains(&key.window) || self.snapshot.writing.contains_key(&key.window) {
            return;
        }
        let left = self.snapshot.writing.iter().find(is_left).map(|(window, _)| *window);
        if let Some(writing) = left.and_then(|window| self.snapshot.writing.remove(&window)) {
            self.snapshot.writing.insert(key.window, CommentWriting { draft: key.clone(), ..writing });
        }
    }

    /// The application ends: [`Self::put_comment_down`] in every window. What none of them went on with stays as it is.
    pub fn put_comments_down(&mut self) {
        let windows = self.snapshot.writing.keys().filter(|window| !self.closed.contains(window));
        let windows: Vec<WindowId> = windows.copied().collect();
        windows.into_iter().for_each(|window| drop(self.put_comment_down(window)));
    }

    /// The user takes the comment `id` of the draft of `key` away, and with it what is being changed in it there.
    pub fn remove_comment(&mut self, key: &DraftKey, id: CommentId) {
        self.snapshot.writing.retain(|_, writing| !writing.is_of(key, Some(id)));
        self.snapshot.change_comments(key, |comments| comments.retain(|comment| comment.id != id));
        self.keep_draft(key);
    }

    /// The engine has the message `message` from the draft of `key`, and with it what `claim` says.
    pub(crate) fn comments_sent(&mut self, message: &MessageId, key: &DraftKey, claim: Claim) {
        if claim.is_sure {
            self.snapshot.without_comments_of(key, &claim);
        } else if !claim.is_empty() {
            self.open_claims.insert(message.clone(), (key.clone(), claim));
        }
    }

    /// The answer to the message `message` says whether it called something; `None` when it says nothing. What was
    /// called has no comments.
    pub(crate) fn message_called(&mut self, message: &MessageId, called: Option<bool>) {
        let Some(called) = called else { return };
        let sent = self.snapshot.submissions.get_mut(message).map(|record| &mut record.comments);
        if let Some(claim) = sent {
            match called {
                true => *claim = Claim::default(),
                false => claim.is_sure = true,
            }
        }
        if let Some((key, claim)) = self.open_claims.remove(message).filter(|_| !called) {
            self.comments_sent(message, &key, Claim { is_sure: true, ..claim });
        }
    }

    /// What was written in `since` is behind what there is.
    pub(crate) fn comments_join(&mut self, since: BTreeMap<DraftKey, Vec<ReviewComment>>) {
        for (key, comments) in since {
            for ReviewComment { line, note, .. } in comments {
                self.comment(&key, line, note);
            }
        }
    }
}
