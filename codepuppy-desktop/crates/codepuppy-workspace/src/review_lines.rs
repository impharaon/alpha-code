//! The lines of a review the user writes about: what a line is, how it is found again, and what is written under it.
//! The rules are those of the released client (`session-rail/review/review-core.ts` and `review-panel.tsx`).

use std::collections::BTreeMap;
use std::sync::Arc;

use codepuppy_contracts::entities::MessageId;
use codepuppy_contracts::primitives::Sha256Digest;
use codepuppy_contracts::session::{ChangeSide, CommentedLine};

use crate::files::GitLineKind;
use crate::review::{ReviewBody, ReviewFile, ReviewLine, ReviewRow, ReviewSegment, ReviewShown, TurnPatch};

/// What the last turn of a chat changed, as the engine says it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TurnPatches {
    /// The message that opened the turn; there is none without a turn.
    pub opened: Option<MessageId>,
    pub files: Vec<TurnPatch>,
}

/// The same as the user reviews it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TurnReview {
    pub opened: Option<MessageId>,
    pub files: Arc<[ReviewFile]>,
}

/// A line something is written under.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewNote {
    pub path: String,
    pub side: ChangeSide,
    pub line: u32,
}

/// How many unchanged lines go along on either side of what was commented.
const AROUND: usize = 3;

impl ReviewLine {
    /// The number of the line on `side`; it is not there if it came or went on the other one.
    pub fn on(&self, side: ChangeSide) -> Option<u32> {
        match side {
            ChangeSide::Old => self.old,
            ChangeSide::New => self.new,
        }
    }

    /// The side the line is written about on where both stand under each other.
    pub const fn side(&self) -> ChangeSide {
        match self.kind {
            GitLineKind::Removed => ChangeSide::Old,
            GitLineKind::Added | GitLineKind::Context => ChangeSide::New,
        }
    }
}

impl TurnReview {
    /// The line that has the number `line` on `side` of the file at `path`, for a comment on it. `None` when these are
    /// not the changes it was shown among: the file as `patch` says, of `turn`.
    pub fn commented(
        &self,
        turn: &MessageId,
        (path, patch): (&str, &Sha256Digest),
        side: ChangeSide,
        line: u32,
    ) -> Option<CommentedLine> {
        let is_shown = |file: &&ReviewFile| file.path == path && file.patch == *patch;
        let file = self.files.iter().find(is_shown).filter(|_| self.opened.as_ref() == Some(turn))?;
        let (found, excerpt) = file.excerpt(side, line)?;
        Some(CommentedLine {
            path: file.path.clone(),
            side,
            line,
            is_changed: found.kind != GitLineKind::Context,
            text: found.text.to_string(),
            excerpt: Some(excerpt),
            turn: turn.clone(),
            patch: file.patch,
        })
    }

    /// Whether `line` is still what it was: nobody asked for more since, and its file did not change again.
    pub fn still_has(&self, line: &CommentedLine) -> bool {
        self.opened.as_ref() == Some(&line.turn)
            && self.files.iter().any(|file| file.path == line.path && file.patch == line.patch)
    }
}

impl ReviewFile {
    /// The segment with the line that has the number `line` on `side`, and the place of it there.
    pub(crate) fn place_of(&self, side: ChangeSide, line: u32) -> Option<(usize, usize)> {
        let ReviewBody::Segments(segments) = &self.body else { return None };
        segments.iter().enumerate().find_map(|(at, segment)| {
            let place = lines_of(segment).iter().position(|found| found.on(side) == Some(line))?;
            Some((at, place))
        })
    }

    /// The line that has the number `line` on `side`, and it with the block it changed in and a few lines around
    /// that, as a unified diff.
    fn excerpt(&self, side: ChangeSide, line: u32) -> Option<(&ReviewLine, String)> {
        let ReviewBody::Segments(segments) = &self.body else { return None };
        let (at, place) = self.place_of(side, line)?;
        let lines = lines_of(&segments[at]);
        let around: Vec<&ReviewLine> = match &segments[at] {
            ReviewSegment::Same { .. } => {
                lines[place.saturating_sub(AROUND)..lines.len().min(place + AROUND + 1)].iter().collect()
            }
            ReviewSegment::Changed(_) => {
                let beside = |at: Option<usize>| at.and_then(|at| segments.get(at)).map(lines_of).unwrap_or_default();
                let (before, after) = (beside(at.checked_sub(1)), beside(Some(at + 1)));
                let before = &before[before.len().saturating_sub(AROUND)..];
                before.iter().chain(lines).chain(&after[..after.len().min(AROUND)]).collect()
            }
        };
        // How many lines there were on either side before the excerpt.
        let mut before = [0, 0];
        for segment in &segments[..at] {
            match segment {
                ReviewSegment::Same { count, .. } => before = before.map(|lines| lines + count),
                ReviewSegment::Changed(lines) => {
                    before[0] += lines.iter().filter(|line| line.old.is_some()).count();
                    before[1] += lines.iter().filter(|line| line.new.is_some()).count();
                }
            }
        }
        let [old, new] = [(ChangeSide::Old, before[0]), (ChangeSide::New, before[1])].map(|(side, before)| {
            let mut numbers = around.iter().filter_map(|line| line.on(side));
            let first = numbers.next();
            // A side without lines is named by the line before it.
            (first.map_or(before, |first| first as usize), first.map_or(0, |_| numbers.count() + 1))
        });
        let mut excerpt = format!("@@ -{},{} +{},{} @@", old.0, old.1, new.0, new.1);
        for line in &around {
            let sign = match line.kind {
                GitLineKind::Context => ' ',
                GitLineKind::Added => '+',
                GitLineKind::Removed => '-',
            };
            excerpt.push('\n');
            excerpt.push(sign);
            excerpt.push_str(&line.text);
        }
        Some((&lines[place], excerpt))
    }
}

/// The lines of `segment` the patch has.
fn lines_of(segment: &ReviewSegment) -> &[ReviewLine] {
    match segment {
        ReviewSegment::Same { lines, .. } | ReviewSegment::Changed(lines) => lines,
    }
}

/// Which notes are under which line of one file, by the side and the number.
pub(crate) struct NotesOf(BTreeMap<(ChangeSide, u32), Vec<usize>>);

impl NotesOf {
    pub fn new(path: &str, notes: &[ReviewNote]) -> NotesOf {
        let mut found = BTreeMap::<_, Vec<usize>>::new();
        for (at, note) in notes.iter().enumerate().filter(|(_, note)| note.path == path) {
            found.entry((note.side, note.line)).or_default().push(at);
        }
        NotesOf(found)
    }

    /// The notes on `side` of `line`.
    fn on(&self, side: ChangeSide, line: Option<&ReviewLine>) -> &[usize] {
        let at = line.and_then(|line| line.on(side)).map(|at| (side, at));
        at.and_then(|at| self.0.get(&at)).map(Vec::as_slice).unwrap_or_default()
    }

    /// What stands under `shown`, if anything. A line that did not change is on both sides.
    pub fn under<'a>(&self, shown: &ReviewShown<'_>) -> Option<ReviewShown<'a>> {
        match shown {
            ReviewShown::Line(line) => {
                let sides = [ChangeSide::Old, ChangeSide::New].map(|side| self.on(side, Some(line)));
                Some(sides.concat()).filter(|notes| !notes.is_empty()).map(ReviewShown::Notes)
            }
            ReviewShown::Pair(old, new) => {
                let sides = [self.on(ChangeSide::Old, *old).to_vec(), self.on(ChangeSide::New, *new).to_vec()];
                (!sides.concat().is_empty()).then_some(ReviewShown::PairNotes(sides))
            }
            _ => None,
        }
    }
}

/// The row that has the line with the number `line` on `side` of the file at `file`.
pub fn line_row(rows: &[ReviewRow<'_>], file: usize, side: ChangeSide, line: u32) -> Option<usize> {
    let has = |found: Option<&ReviewLine>| found.is_some_and(|found| found.on(side) == Some(line));
    rows.iter().position(|row| {
        row.file == file
            && match row.shown {
                ReviewShown::Line(found) => has(Some(found)),
                ReviewShown::Pair(old, new) => has(if side == ChangeSide::Old { old } else { new }),
                _ => false,
            }
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::files::GitChangeKind;
    use crate::review::ReviewView;

    /// The turn `turn` changed `a.rs` as `patch` says.
    fn review(turn: &str, patch: &str) -> TurnReview {
        let (path, kind) = (String::from("a.rs"), GitChangeKind::Modified);
        let changed = TurnPatch { path, kind, additions: 0, deletions: 0, patch: patch.to_owned() };
        TurnReview {
            opened: Some(MessageId::new(turn).unwrap()),
            files: [ReviewFile::new(changed, "")].into_iter().collect(),
        }
    }

    /// The line of `review` as it is pressed there.
    fn pressed(review: &TurnReview, side: ChangeSide, line: u32) -> Option<CommentedLine> {
        review.commented(review.opened.as_ref()?, ("a.rs", &review.files[0].patch), side, line)
    }

    const PATCH: &str =
        "@@ -2,9 +2,9 @@\n two\n three\n four\n five\n-six\n+sechs\n+sieben\n seven\n eight\n nine\n-ten\n";

    #[test]
    fn a_line_goes_along_with_its_block_and_a_few_lines_around_it() {
        let review = review("msg_1", PATCH);
        let excerpt = |side, line| pressed(&review, side, line).map(|line| line.excerpt.unwrap());
        let block = "@@ -3,7 +3,8 @@\n three\n four\n five\n-six\n+sechs\n+sieben\n seven\n eight\n nine";
        for (side, line) in [(ChangeSide::Old, 6), (ChangeSide::New, 6), (ChangeSide::New, 7)] {
            assert_eq!(excerpt(side, line).as_deref(), Some(block));
        }
        // An unchanged line has only the unchanged ones beside it.
        assert_eq!(excerpt(ChangeSide::New, 3).as_deref(), Some("@@ -2,4 +2,4 @@\n two\n three\n four\n five"));
        assert_eq!(excerpt(ChangeSide::Old, 7).as_deref(), Some("@@ -7,3 +8,3 @@\n seven\n eight\n nine"));
        assert_eq!(excerpt(ChangeSide::Old, 10).as_deref(), Some("@@ -7,4 +8,3 @@\n seven\n eight\n nine\n-ten"));
        // What the patch leaves out is not there, and neither is a line of the other side.
        assert_eq!((excerpt(ChangeSide::New, 1), excerpt(ChangeSide::Old, 11)), (None, None));
        let (turn, patch) = (review.opened.clone().unwrap(), review.files[0].patch);
        assert_eq!(review.commented(&turn, ("b.rs", &patch), ChangeSide::New, 3), None);
    }

    #[test]
    fn a_side_without_lines_is_named_by_the_line_before() {
        let new = review("msg_1", "@@ -0,0 +1,2 @@\n+one\n+two\n");
        let line = pressed(&new, ChangeSide::New, 2).unwrap();
        assert_eq!(line.excerpt.as_deref(), Some("@@ -0,0 +1,2 @@\n+one\n+two"));
        assert_eq!((line.text.as_str(), line.is_changed, line.turn.as_str()), ("two", true, "msg_1"));
        let cut = review("msg_1", "@@ -9,1 +8,0 @@\n-gone\n");
        let line = pressed(&cut, ChangeSide::Old, 9).unwrap();
        assert_eq!(line.excerpt.as_deref(), Some("@@ -9,1 +8,0 @@\n-gone"));
    }

    #[test]
    fn a_line_is_of_its_turn_and_of_its_file_as_it_was() {
        let before = review("msg_1", PATCH);
        let line = pressed(&before, ChangeSide::New, 7).unwrap();
        assert!(before.still_has(&line));
        assert!(!review("msg_2", PATCH).still_has(&line), "another turn");
        assert!(!review("msg_1", "@@ -1 +1 @@\n-a\n+b\n").still_has(&line), "another patch");
        let none = TurnReview { files: [].into(), ..before };
        assert!(!none.still_has(&line), "the file is as it was before the turn again");
        // What was pressed there is found among those changes alone.
        let press = |now: &TurnReview| now.commented(&line.turn, ("a.rs", &line.patch), ChangeSide::New, 7);
        assert_eq!(press(&review("msg_1", PATCH)), Some(line.clone()));
        let other = "@@ -2,9 +2,9 @@\n two\n three\n four\n five\n-six\n+sechs\n+acht\n seven\n eight\n nine\n-ten\n";
        assert_eq!([review("msg_2", PATCH), review("msg_1", other), none].map(|now| press(&now)), [None, None, None]);
    }

    /// Every row in short.
    fn read(view: &ReviewView, files: &[ReviewFile], notes: &[ReviewNote], room: bool) -> Vec<String> {
        let text = |line: Option<&ReviewLine>| line.map_or(String::from("."), |line| line.text.to_string());
        let rows = view.rows(files, notes, room);
        let shown = |row: &ReviewRow<'_>| match &row.shown {
            ReviewShown::Line(line) => text(Some(line)),
            ReviewShown::Pair(old, new) => format!("{}|{}", text(*old), text(*new)),
            ReviewShown::Notes(notes) => format!("{notes:?}"),
            ReviewShown::PairNotes([old, new]) => format!("{old:?}|{new:?}"),
            ReviewShown::Fold { count, .. } => format!("{count} more"),
            _ => String::from("#"),
        };
        rows.iter().map(shown).collect()
    }

    #[test]
    fn what_is_written_stands_under_its_line_on_one_side_and_on_two() {
        let review = review("msg_1", "@@ -1,2 +1,3 @@\n-a\n+b\n+c\n same\n");
        let note = |side, line| ReviewNote { path: String::from("a.rs"), side, line };
        let (old, new) = (ChangeSide::Old, ChangeSide::New);
        let notes = [note(new, 1), note(old, 1), note(new, 3), note(old, 2), note(new, 1), note(new, 9)];
        let mut view = ReviewView::default();
        view.show(&review.files[0], new, 3);
        // Both sides of an unchanged line are the same line here.
        let under = ["#", "a", "[1]", "b", "[0, 4]", "c", "same", "[3, 2]"];
        assert_eq!(read(&view, &review.files, &notes, true), under);
        view.split = true;
        let beside = ["#", "a|b", "[1]|[0, 4]", ".|c", "same|same", "[3]|[2]"];
        assert_eq!(read(&view, &review.files, &notes, true), beside);
        assert_eq!(read(&view, &review.files, &notes, false), under);
        let elsewhere = [ReviewNote { path: String::from("b.rs"), ..note(new, 1) }];
        assert_eq!(read(&view, &review.files, &elsewhere, false).len(), 5);
    }

    #[test]
    fn a_line_far_down_an_unchanged_run_is_brought_out_of_it() {
        let same: String = (2..=1000).map(|at| format!(" s{at}\n")).collect();
        let review = review("msg_1", &format!("@@ -1,1000 +1,1000 @@\n-a\n+b\n{same}"));
        let files = &review.files;
        let mut view = ReviewView::default();
        let row = |view: &ReviewView, line| line_row(&view.rows(files, &[], true), 0, ChangeSide::New, line);
        assert_eq!(row(&view, 401), None);
        assert!(view.show(&files[0], ChangeSide::New, 401));
        assert_eq!((row(&view, 401), row(&view, 402)), (Some(402), None), "one press shows so many");
        assert!(view.show(&files[0], ChangeSide::New, 402));
        assert_eq!((row(&view, 402), row(&view, 801)), (Some(403), Some(802)));
        // What is shown already stays, and a line there is not opens the file.
        assert!(view.show(&files[0], ChangeSide::New, 2));
        assert!(row(&view, 801).is_some());
        let mut other = ReviewView::default();
        assert!(!other.show(&files[0], ChangeSide::New, 5000));
        assert!(other.is_open(&files[0]));
    }
}
