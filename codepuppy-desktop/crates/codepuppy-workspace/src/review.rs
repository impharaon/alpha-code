//! What the last turn of a chat changed, file by file. The engine compared the files before and after the
//! turn; nothing is compared again here, its patches are only taken apart.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use codepuppy_contracts::primitives::Sha256Digest;
use codepuppy_contracts::session::ChangeSide;

use crate::files::{GitChangeKind, GitLineKind};
use crate::review_lines::{NotesOf, ReviewNote};
use crate::sha256::sha256;

/// One file a turn changed, as the engine says it. The path begins at the top of the repository.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TurnPatch {
    pub path: String,
    pub kind: GitChangeKind,
    pub additions: u32,
    pub deletions: u32,
    /// The unified diff of the whole file, or of what is near its changes.
    pub patch: String,
}

/// The same file as the user reviews it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewFile {
    /// The way to it from the open folder, which `../` leads out of. No other file has the same.
    pub path: String,
    /// What it is called: its place below the open folder, or in the repository when it does not lie in there.
    pub name: String,
    pub outside: bool,
    pub kind: GitChangeKind,
    pub additions: u32,
    pub deletions: u32,
    /// The digest of its patch: another one says that the file changed again.
    pub patch: Sha256Digest,
    /// How large it is now, in bytes; `None` when it is not there, or not below the open folder.
    pub size: Option<u64>,
    pub body: ReviewBody,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReviewBody {
    Segments(Vec<ReviewSegment>),
    /// Too much to be taken apart; the counts still say how much.
    TooLarge,
    /// A picture, an empty file, or a patch that names no line.
    NoText,
}

/// Lines that belong together, in the order of the file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReviewSegment {
    /// Nobody changed these. `lines` is empty where the patch leaves them out.
    Same { count: usize, lines: Vec<ReviewLine> },
    /// A block of lines that went and lines that came instead.
    Changed(Vec<ReviewLine>),
}

/// A line with its number before and after the turn; one that came or went has only one of them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewLine {
    pub kind: GitLineKind,
    pub old: Option<u32>,
    pub new: Option<u32>,
    pub text: Arc<str>,
}

/// The longest patch that is taken apart.
const PATCH_BYTES: usize = 1_500_000;
const PATCH_LINES: usize = 20_000;

impl ReviewFile {
    /// `changed` as somebody sees it whose folder is at `prefix` of the repository.
    pub fn new(changed: TurnPatch, prefix: &str) -> ReviewFile {
        let TurnPatch { path, kind, additions, deletions, patch } = changed;
        let (outside, name) = match path.strip_prefix(prefix) {
            Some(below) => (false, below.to_owned()),
            None => (true, path.clone()),
        };
        let path = if outside { way_out(prefix, &path) } else { name.clone() };
        let (digest, body) = (sha256(patch.as_bytes()), body_of(&patch));
        ReviewFile { path, name, outside, kind, additions, deletions, patch: digest, size: None, body }
    }

    /// How many blocks of changed lines there are.
    pub fn blocks(&self) -> usize {
        let ReviewBody::Segments(segments) = &self.body else { return 0 };
        segments.iter().filter(|segment| matches!(segment, ReviewSegment::Changed(_))).count()
    }
}

/// The way from the folder at `prefix` of a repository to its file at `path`, which is not in there.
fn way_out(prefix: &str, path: &str) -> String {
    let both = prefix.split_inclusive('/').zip(path.split_inclusive('/'));
    let shared: usize = both.take_while(|(folder, part)| folder == part).map(|(folder, _)| folder.len()).sum();
    "../".repeat(prefix[shared..].matches('/').count()) + &path[shared..]
}

/// Lines of an unchanged run that one press shows.
const RUN_LINES: usize = 400;
/// Two sides need this much room, in points.
pub const REVIEW_SPLIT_WIDTH: u32 = 360;

/// How a window reads the changes of a turn. A file that is closed forgets how far it was read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReviewView {
    pub split: bool,
    open: BTreeSet<String>,
    /// How often a run was opened further, by its file and its segment.
    unfolded: BTreeMap<(String, usize), usize>,
    /// The block gone to last, by its file.
    at: BTreeMap<String, usize>,
}

impl ReviewView {
    pub fn is_open(&self, file: &ReviewFile) -> bool {
        self.open.contains(&file.path)
    }

    /// Whether there is nothing left to open.
    pub fn is_all_open(&self, files: &[ReviewFile]) -> bool {
        files.iter().all(|file| self.is_open(file))
    }

    /// Opens or closes `file`.
    pub fn toggle(&mut self, file: &ReviewFile) {
        if !self.open.insert(file.path.clone()) {
            self.close(&file.path);
        }
    }

    /// Opens every one of `files`, or closes them once all are open.
    pub fn toggle_all(&mut self, files: &[ReviewFile]) {
        if self.is_all_open(files) {
            files.iter().for_each(|file| self.close(&file.path));
        } else {
            self.open.extend(files.iter().map(|file| file.path.clone()));
        }
    }

    fn close(&mut self, path: &str) {
        self.open.remove(path);
        self.at.remove(path);
        self.unfolded.retain(|(of, _), _| of != path);
    }

    /// Shows more of the unchanged run that is `segment` of `file`.
    pub fn unfold(&mut self, file: &ReviewFile, segment: usize) {
        *self.unfolded.entry((file.path.clone(), segment)).or_default() += 1;
    }

    pub fn open(&mut self, file: &ReviewFile) {
        self.open.insert(file.path.clone());
    }

    /// Opens `file` as far as the line that has the number `line` on `side`. Whether there is one.
    pub fn show(&mut self, file: &ReviewFile, side: ChangeSide, line: u32) -> bool {
        self.open(file);
        let Some((segment, place)) = file.place_of(side, line) else { return false };
        let presses = self.unfolded.entry((file.path.clone(), segment)).or_default();
        *presses = (*presses).max(place / RUN_LINES + 1);
        true
    }

    /// Goes to the next changed block of `file`, or to the one before. It stays at the first and the last.
    pub fn go(&mut self, file: &ReviewFile, onwards: bool) {
        let at = self.block(file);
        let next = if onwards { (at + 1).min(file.blocks().saturating_sub(1)) } else { at.saturating_sub(1) };
        self.at.insert(file.path.clone(), next);
    }

    /// The block of `file` that was gone to last.
    pub fn block(&self, file: &ReviewFile) -> usize {
        self.at.get(&file.path).copied().unwrap_or_default().min(file.blocks().saturating_sub(1))
    }

    /// `files` row by row, with `notes` under their lines, on two sides when the window asked for them and there
    /// is `room`.
    pub fn rows<'a>(&self, files: &'a [ReviewFile], notes: &[ReviewNote], room: bool) -> Vec<ReviewRow<'a>> {
        let mut rows = Vec::new();
        for (at, file) in files.iter().enumerate() {
            let mut add = |segment, shown| rows.push(ReviewRow { file: at, segment, shown });
            add(None, ReviewShown::File(file));
            if !self.is_open(file) {
                continue;
            }
            let segments = match &file.body {
                ReviewBody::Segments(segments) => segments,
                ReviewBody::TooLarge => {
                    add(None, ReviewShown::TooLarge);
                    continue;
                }
                ReviewBody::NoText => {
                    add(None, ReviewShown::NoText);
                    continue;
                }
            };
            if file.blocks() > 1 {
                add(None, ReviewShown::Blocks { at: self.block(file), count: file.blocks() });
            }
            let two_sides = self.split && room;
            let notes = NotesOf::new(&file.path, notes);
            for (segment, found) in segments.iter().enumerate() {
                let mut add = |shown| {
                    let under = notes.under(&shown);
                    add(Some(segment), shown);
                    under.into_iter().for_each(|under| add(Some(segment), under));
                };
                match found {
                    ReviewSegment::Same { count, lines } => {
                        let presses = self.unfolded.get(&(file.path.clone(), segment)).copied().unwrap_or_default();
                        let lines = &lines[..lines.len().min(presses.saturating_mul(RUN_LINES))];
                        for line in lines {
                            add(if two_sides {
                                ReviewShown::Pair(Some(line), Some(line))
                            } else {
                                ReviewShown::Line(line)
                            });
                        }
                        let count = count - lines.len();
                        if count > 0 {
                            add(ReviewShown::Fold {
                                count,
                                opens: matches!(found, ReviewSegment::Same { lines, .. } if !lines.is_empty()),
                            });
                        }
                    }
                    ReviewSegment::Changed(lines) if two_sides => {
                        let side = |kind| lines.iter().filter(move |line| line.kind == kind);
                        let (mut gone, mut come) = (side(GitLineKind::Removed), side(GitLineKind::Added));
                        loop {
                            match (gone.next(), come.next()) {
                                (None, None) => break,
                                (gone, come) => add(ReviewShown::Pair(gone, come)),
                            }
                        }
                    }
                    ReviewSegment::Changed(lines) => lines.iter().for_each(|line| add(ReviewShown::Line(line))),
                }
            }
        }
        rows
    }
}

/// One row of a review, and what it is a row of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewRow<'a> {
    /// Its file, by its place among the changed ones.
    pub file: usize,
    /// Its segment of the file; the head and what belongs to all of it has none.
    pub segment: Option<usize>,
    pub shown: ReviewShown<'a>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReviewShown<'a> {
    File(&'a ReviewFile),
    /// The changed block that was gone to last, of `count`.
    Blocks {
        at: usize,
        count: usize,
    },
    Line(&'a ReviewLine),
    /// The same place before and after the turn.
    Pair(Option<&'a ReviewLine>, Option<&'a ReviewLine>),
    /// What is written about the line above, by the places among the notes.
    Notes(Vec<usize>),
    /// The same under a pair, before and after the turn.
    PairNotes([Vec<usize>; 2]),
    /// Unchanged lines that are not shown. The patch may not say what they are; it `opens` when it does.
    Fold {
        count: usize,
        opens: bool,
    },
    TooLarge,
    NoText,
}

/// The first row of block `block` of the file at `file`.
pub fn block_row(files: &[ReviewFile], rows: &[ReviewRow<'_>], file: usize, block: usize) -> Option<usize> {
    let ReviewBody::Segments(segments) = &files.get(file)?.body else { return None };
    let changed = |(at, segment): (usize, &ReviewSegment)| matches!(segment, ReviewSegment::Changed(_)).then_some(at);
    let segment = segments.iter().enumerate().filter_map(changed).nth(block)?;
    rows.iter().position(|row| row.file == file && row.segment == Some(segment))
}

fn body_of(patch: &str) -> ReviewBody {
    if patch.len() > PATCH_BYTES || patch.split('\n').nth(PATCH_LINES).is_some() {
        return ReviewBody::TooLarge;
    }
    match segments_of(patch) {
        Some(segments) if !segments.is_empty() => ReviewBody::Segments(segments),
        _ => ReviewBody::NoText,
    }
}

/// The segments of the one file `patch` is about; `None` when it is about several or its counts are wrong.
fn segments_of(patch: &str) -> Option<Vec<ReviewSegment>> {
    let mut segments = Vec::new();
    let mut lines = patch.split_terminator('\n');
    // The next line there was before the turn, and whether the file was named already.
    let (mut old, mut is_named) = (1_u32, false);
    while let Some(line) = lines.next() {
        if line.starts_with("+++ ") && std::mem::replace(&mut is_named, true) {
            return None;
        }
        let Some(((old_from, mut old_left), (new_from, mut new_left))) = hunk_header(line) else { continue };
        // A patch that is not of the whole file leaves out what is between its hunks.
        let left_out = old_from.checked_sub(old)?;
        if left_out > 0 {
            segments.push(ReviewSegment::Same { count: usize::try_from(left_out).ok()?, lines: Vec::new() });
        }
        old = old_from;
        let mut new = new_from;
        while old_left > 0 || new_left > 0 {
            let line = lines.next()?;
            let (kind, text) = match line.chars().next() {
                Some('+') => (GitLineKind::Added, &line[1..]),
                Some('-') => (GitLineKind::Removed, &line[1..]),
                Some(' ') => (GitLineKind::Context, &line[1..]),
                None => (GitLineKind::Context, ""),
                // "\ No newline at end of file"
                Some('\\') => continue,
                Some(_) => return None,
            };
            let next = |at: &mut u32, left: &mut u32| -> Option<u32> {
                *left = left.checked_sub(1)?;
                *at += 1;
                Some(*at - 1)
            };
            let was = if kind == GitLineKind::Added { None } else { Some(next(&mut old, &mut old_left)?) };
            let is = if kind == GitLineKind::Removed { None } else { Some(next(&mut new, &mut new_left)?) };
            let text = Arc::from(text.strip_suffix('\r').unwrap_or(text));
            push(&mut segments, ReviewLine { kind, old: was, new: is, text });
        }
    }
    Some(segments)
}

/// Adds `line` to the segment it belongs to.
fn push(segments: &mut Vec<ReviewSegment>, line: ReviewLine) {
    match (segments.last_mut(), line.kind) {
        (Some(ReviewSegment::Same { count, lines }), GitLineKind::Context) if !lines.is_empty() => {
            *count += 1;
            lines.push(line);
        }
        (Some(ReviewSegment::Changed(lines)), GitLineKind::Added | GitLineKind::Removed) => lines.push(line),
        (_, GitLineKind::Context) => segments.push(ReviewSegment::Same { count: 1, lines: vec![line] }),
        (_, GitLineKind::Added | GitLineKind::Removed) => segments.push(ReviewSegment::Changed(vec![line])),
    }
}

/// The first line and the number of lines of both sides, as `@@ -1,2 +1,3 @@` says them.
fn hunk_header(line: &str) -> Option<((u32, u32), (u32, u32))> {
    let (old, rest) = line.strip_prefix("@@ -")?.split_once(" +")?;
    let (new, _) = rest.split_once(" @@")?;
    let side = |text: &str| -> Option<(u32, u32)> {
        let (from, count) = match text.split_once(',') {
            Some((from, count)) => (from.parse::<u32>().ok()?, count.parse::<u32>().ok()?),
            None => (text.parse::<u32>().ok()?, 1),
        };
        // A side without lines is named by the line before it.
        Some((if count == 0 { from + 1 } else { from }, count))
    };
    Some((side(old)?, side(new)?))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn reviewed(patch: &str) -> ReviewFile {
        let path = String::from("site/src/a.rs");
        ReviewFile::new(
            TurnPatch { path, kind: GitChangeKind::Modified, additions: 1, deletions: 1, patch: patch.to_owned() },
            "site/",
        )
    }

    /// Every line as its numbers, its sign and its text; a segment is one string.
    fn shown(file: &ReviewFile) -> Vec<String> {
        let number = |at: Option<u32>| at.map_or(String::from("-"), |at| at.to_string());
        let line = |line: &ReviewLine| {
            let sign = match line.kind {
                GitLineKind::Context => ' ',
                GitLineKind::Added => '+',
                GitLineKind::Removed => '-',
            };
            format!("{}/{}{sign}{}", number(line.old), number(line.new), line.text)
        };
        let ReviewBody::Segments(segments) = &file.body else { panic!("{:?}", file.body) };
        let segment = |segment: &ReviewSegment| match segment {
            ReviewSegment::Same { count, lines } => {
                format!("{count}: {}", lines.iter().map(line).collect::<Vec<_>>().join("|"))
            }
            ReviewSegment::Changed(lines) => lines.iter().map(line).collect::<Vec<_>>().join("|"),
        };
        segments.iter().map(segment).collect()
    }

    /// The patch git prints for a whole file, with lines that look like its own signs.
    #[test]
    fn a_patch_is_taken_apart_into_what_stayed_and_what_changed() {
        let patch = "diff --git a/site/src/a.rs b/site/src/a.rs\nindex 1..2 100644\n--- a/site/src/a.rs\n\
                     +++ b/site/src/a.rs\n@@ -1,5 +1,5 @@ fn main\n one\r\n---- two\n++++ zwei\n three\n\n-five\n\
                     \\ No newline at end of file\n+fünf\n";
        let file = reviewed(patch);
        assert_eq!((file.path.as_str(), file.outside, file.blocks()), ("src/a.rs", false, 2));
        let same = "2: 3/3 three|4/4 ";
        assert_eq!(shown(&file), ["1: 1/1 one", "2/----- two|-/2++++ zwei", same, "5/--five|-/5+fünf"]);
    }

    #[test]
    fn what_a_patch_leaves_out_is_counted_and_a_new_file_begins_at_its_first_line() {
        let cut = "--- a/a\n+++ b/a\n@@ -3 +3,2 @@\n three\n+more\n@@ -10,2 +11,1 @@\n ten\n-eleven\n";
        assert_eq!(shown(&reviewed(cut)), ["2: ", "1: 3/3 three", "-/4+more", "6: ", "1: 10/11 ten", "11/--eleven"]);
        let new = "--- /dev/null\n+++ b/a\n@@ -0,0 +1,2 @@\n+one\n+two\n";
        assert_eq!(shown(&reviewed(new)), ["-/1+one|-/2+two"]);
        let gone = "--- a/a\n+++ /dev/null\n@@ -1 +0,0 @@\n-one\n";
        assert_eq!(shown(&reviewed(gone)), ["1/--one"]);
    }

    #[test]
    fn a_patch_without_lines_with_too_many_or_with_wrong_counts_shows_none() {
        let body = |patch: &str| reviewed(patch).body;
        for none in [
            "",
            "Binary files a/a.png and b/a.png differ\n",
            "--- a/a\n+++ b/a\n@@ -1,3 +1,1 @@\n one\n",
            "--- a/a\n+++ b/a\n@@ -1 +1 @@\n one\n--- a/b\n+++ b/b\n@@ -1 +1 @@\n-one\n+two\n",
            "@@ -2 +2 @@\n-two\n+zwei\n@@ -1 +1 @@\n-one\n+eins\n",
        ] {
            assert_eq!(body(none), ReviewBody::NoText, "{none}");
        }
        let long = format!("@@ -0,0 +1,{PATCH_LINES} @@\n{}", "+\n".repeat(PATCH_LINES));
        assert_eq!(body(&long), ReviewBody::TooLarge);
        assert_eq!(body(&format!("@@ -0,0 +1 @@\n+{}\n", "x".repeat(PATCH_BYTES))), ReviewBody::TooLarge);
        let most = format!("@@ -0,0 +1,{} @@\n{}", PATCH_LINES - 2, "+\n".repeat(PATCH_LINES - 2));
        assert!(matches!(body(&most), ReviewBody::Segments(_)));
        // A file of the repository that is not in the folder keeps its name, and is another one than that in there.
        for (path, way) in
            [("a", "../../a"), ("site/a", "../a"), ("other/src/a", "../../other/src/a"), ("site/src/a", "a")]
        {
            let (kind, patch) = (GitChangeKind::Added, String::new());
            let changed = TurnPatch { path: path.to_owned(), kind, additions: 0, deletions: 0, patch };
            let file = ReviewFile::new(changed, "site/src/");
            let name = if way == "a" { "a" } else { path };
            assert_eq!((file.path.as_str(), file.name.as_str(), file.outside), (way, name, way != "a"));
        }
    }

    /// Every row in short: its kind, and what it says.
    fn read(view: &ReviewView, files: &[ReviewFile], room: bool) -> Vec<String> {
        let line = |line: Option<&ReviewLine>| line.map_or(String::from("."), |line| line.text.to_string());
        let shown = |row: ReviewRow<'_>| match row.shown {
            ReviewShown::File(file) => format!("# {}", file.path),
            ReviewShown::Blocks { at, count } => format!("{at}/{count}"),
            ReviewShown::Line(one) => line(Some(one)),
            ReviewShown::Pair(old, new) => format!("{}|{}", line(old), line(new)),
            ReviewShown::Fold { count, opens } => format!("{count} {opens}"),
            ReviewShown::Notes(_) | ReviewShown::PairNotes(_) => String::from("notes"),
            ReviewShown::TooLarge => String::from("too large"),
            ReviewShown::NoText => String::from("no text"),
        };
        view.rows(files, &[], room).into_iter().map(shown).collect()
    }

    #[test]
    fn a_window_opens_files_and_runs_goes_from_block_to_block_and_reads_two_sides() {
        let same: String = (1..=500).map(|at| format!(" s{at}\n")).collect();
        let patch = format!("@@ -1,502 +1,503 @@\n-a\n+b\n+c\n{same}-y\n+z\n");
        let files = [reviewed(&patch), ReviewFile { path: String::from("b"), ..reviewed("") }];
        let mut view = ReviewView::default();
        assert_eq!(read(&view, &files, true), ["# src/a.rs", "# b"]);
        view.toggle(&files[0]);
        let folded = ["# src/a.rs", "0/2", "a", "b", "c", "500 true", "y", "z", "# b"];
        assert_eq!((read(&view, &files, true), view.is_all_open(&files)), (folded.map(str::to_owned).to_vec(), false));
        // Two sides need room; without it the lines stand under each other.
        view.split = true;
        assert_eq!(read(&view, &files, false), folded);
        assert_eq!(read(&view, &files, true), ["# src/a.rs", "0/2", "a|b", ".|c", "500 true", "y|z", "# b"]);
        view.split = false;
        // A press shows so many lines and says how many are left.
        view.unfold(&files[0], 1);
        let rows = read(&view, &files, true);
        assert_eq!((rows.len(), rows[5].as_str(), rows[405].as_str()), (408 + 1, "s1", "100 true"));
        view.unfold(&files[0], 1);
        assert_eq!(read(&view, &files, true).len(), 508);
        // It goes no further than the last block and no further back than the first.
        let place = |view: &ReviewView| block_row(&files, &view.rows(&files, &[], true), 0, view.block(&files[0]));
        assert_eq!(place(&view), Some(2));
        view.go(&files[0], true);
        view.go(&files[0], true);
        assert_eq!((view.block(&files[0]), place(&view)), (1, Some(505)));
        view.go(&files[0], false);
        view.go(&files[0], false);
        assert_eq!(view.block(&files[0]), 0);
        view.go(&files[0], true);
        // Closed and opened again it starts anew.
        view.toggle_all(&files);
        assert!(view.is_all_open(&files) && read(&view, &files, true).last().is_some_and(|row| row == "no text"));
        view.toggle_all(&files);
        assert_eq!(read(&view, &files, true), ["# src/a.rs", "# b"]);
        view.toggle(&files[0]);
        assert_eq!(read(&view, &files, true), folded);
        // The place of a block that a later look does not have any more is the last one there is.
        view.go(&files[0], true);
        assert_eq!(view.block(&files[1]), 0);
        // What the patch leaves out cannot be opened.
        let cut = [reviewed("@@ -9 +9 @@\n-a\n+b\n")];
        assert_eq!(read(&view, &cut, true)[1..], ["8 false", "a", "b"]);
    }
}
