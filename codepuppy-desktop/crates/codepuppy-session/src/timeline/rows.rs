//! The messages of a timeline and the index of the rows a page shows of them.
//!
//! One part is one row. A message is found by its id, and the rows before it are summed in a tree over
//! the messages (a Fenwick tree), so neither finding a row nor moving the rows after a changed message
//! walks the history. A change is told to the index by the message it was made in. The sequence of the
//! last write of a part is the revision of its row. Every message and part that is looked at is
//! counted ([`SessionTimeline::visits`]): what a page costs is observed, not assumed.

use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};

use codepuppy_contracts::entities::MessageId;

use super::{MessageRole, PartContent, ResolvedAnchor, ScrollAnchor, SessionTimeline, TimelineMessage, TimelinePart};

/// Nominal height of one row. A scroll position is kept as a message and a pixel offset from its top,
/// and a page moves by whole rows: a row inside a message is as many rows of this height below its top.
const ROW_PX: i32 = 24;

/// One row of a timeline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimelineRow<'a> {
    pub message: &'a TimelineMessage,
    pub part: &'a TimelinePart,
}

impl TimelineRow<'_> {
    /// Whether a turn begins with it.
    pub fn begins_turn(&self) -> bool {
        begins_turn(self.message) && self.message.parts.first().is_some_and(|first| first.id == self.part.id)
    }
}

/// How many rows some messages have.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct RowCount {
    all: usize,
    /// Those of them that show reasoning.
    reasoning: usize,
}

impl RowCount {
    fn of(parts: &[TimelinePart]) -> Self {
        let reasoning = parts.iter().filter(|part| !is_shown(part, false)).count();
        Self { all: parts.len(), reasoning }
    }

    const fn plus(self, other: Self) -> Self {
        Self { all: self.all + other.all, reasoning: self.reasoning + other.reasoning }
    }

    /// `self`, which includes `other`, without it.
    const fn minus(self, other: Self) -> Self {
        Self { all: self.all - other.all, reasoning: self.reasoning - other.reasoning }
    }

    const fn shown(self, reasoning: bool) -> usize {
        if reasoning { self.all } else { self.all - self.reasoning }
    }
}

/// Whether `part` is a row of a page that shows reasoning or, without `reasoning`, does not.
const fn is_shown(part: &TimelinePart, reasoning: bool) -> bool {
    reasoning || !matches!(part.content, PartContent::Reasoning(_))
}

/// How much was looked at. It is no part of what a timeline says, so timelines are equal without it.
#[derive(Debug, Default)]
struct Visits(AtomicU64);

impl Visits {
    fn count(&self, looked_at: usize) {
        self.0.fetch_add(u64::try_from(looked_at).unwrap_or(u64::MAX), Ordering::Relaxed);
    }
}

impl Clone for Visits {
    fn clone(&self) -> Self {
        Self(AtomicU64::new(self.0.load(Ordering::Relaxed)))
    }
}

impl PartialEq for Visits {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for Visits {}

/// Whether a turn begins with `message`: with what the user said, or with what a shortened chat goes on from.
fn begins_turn(message: &TimelineMessage) -> bool {
    let is_summary = |part: &TimelinePart| matches!(part.content, PartContent::CompactionSummary(_));
    message.role == MessageRole::User || message.parts.first().is_some_and(is_summary)
}

/// The messages in timeline order, each once, with the index of their rows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Messages {
    list: Vec<TimelineMessage>,
    /// Where each message is in `list`.
    places: BTreeMap<MessageId, usize>,
    /// Entry `i` sums the rows of the messages from `i & (i + 1)` to `i`.
    sums: Vec<RowCount>,
    visits: Visits,
}

impl Messages {
    pub(super) fn all(&self) -> &[TimelineMessage] {
        self.visits.count(self.list.len());
        &self.list
    }

    /// The message at `place` and those after it.
    pub(super) fn since(&self, place: usize) -> &[TimelineMessage] {
        let messages = self.list.get(place..).unwrap_or_default();
        self.visits.count(messages.len());
        messages
    }

    pub(super) fn place(&self, id: &MessageId) -> Option<usize> {
        self.visits.count(1);
        self.places.get(id).copied()
    }

    pub(super) fn get(&self, id: &MessageId) -> Option<&TimelineMessage> {
        self.list.get(self.place(id)?)
    }

    /// Puts `message` after the others and returns its place. There is none of its id yet.
    pub(super) fn push(&mut self, message: TimelineMessage) -> usize {
        let place = self.list.len();
        let mut sum = RowCount::of(&message.parts);
        let (first, mut end) = (place & (place + 1), place);
        while end > first {
            self.visits.count(1);
            sum = sum.plus(self.sums[end - 1]);
            end &= end - 1;
        }
        self.visits.count(1 + message.parts.len());
        self.sums.push(sum);
        self.places.insert(message.id.clone(), place);
        self.list.push(message);
        place
    }

    /// Has `change` change the message at `place`, but for its id, and counts its rows again.
    pub(super) fn edit<T>(&mut self, place: usize, change: impl FnOnce(&mut TimelineMessage) -> T) -> Option<T> {
        let message = self.list.get_mut(place)?;
        let before = RowCount::of(&message.parts);
        let changed = change(message);
        let after = RowCount::of(&message.parts);
        self.visits.count(1 + after.all);
        if before != after {
            let mut entry = place;
            while let Some(sum) = self.sums.get_mut(entry) {
                self.visits.count(1);
                *sum = sum.minus(before).plus(after);
                entry |= entry + 1;
            }
        }
        Some(changed)
    }

    /// Takes the message `id` out. The ones after it move up.
    pub(super) fn remove(&mut self, id: &MessageId) {
        let Some(place) = self.place(id) else { return };
        let after = self.list.split_off(place);
        self.sums.truncate(place);
        self.places.remove(id);
        for message in after.into_iter().skip(1) {
            self.push(message);
        }
    }

    /// Takes all of them out, for a history that replaces them.
    pub(super) fn take(&mut self) -> Vec<TimelineMessage> {
        self.places.clear();
        self.sums.clear();
        std::mem::take(&mut self.list)
    }

    /// The rows of the messages before `place`.
    fn before(&self, place: usize) -> RowCount {
        let (mut sum, mut end) = (RowCount::default(), place.min(self.sums.len()));
        while end > 0 {
            self.visits.count(1);
            sum = sum.plus(self.sums[end - 1]);
            end &= end - 1;
        }
        sum
    }

    /// The message that has row `row` and which of its shown rows that is; the end of the list when there
    /// are not as many.
    fn at(&self, row: usize, reasoning: bool) -> (usize, usize) {
        let (mut place, mut left) = (0, row);
        let mut step = self.sums.len().checked_ilog2().map_or(0, |depth| 1 << depth);
        while step > 0 {
            if let Some(sum) = self.sums.get(place + step - 1).map(|sum| sum.shown(reasoning)) {
                self.visits.count(1);
                if sum <= left {
                    left -= sum;
                    place += step;
                }
            }
            step >>= 1;
        }
        (place, left)
    }
}

/// What a page shows. Reasoning has rows only for a page with `reasoning`.
impl SessionTimeline {
    /// The messages, the first one first. Only those that are taken are looked at.
    pub fn from_the_first(&self) -> impl Iterator<Item = &TimelineMessage> {
        self.messages.list.iter().inspect(|_| self.messages.visits.count(1))
    }

    /// The messages of the turn from `id` on. Only those that are taken are looked at.
    pub fn turn_from(&self, id: &MessageId) -> impl Iterator<Item = &TimelineMessage> {
        let place = self.messages.place(id).unwrap_or(self.messages.list.len());
        let messages = self.messages.list.iter().skip(place).inspect(|_| self.messages.visits.count(1));
        let of_turn = messages.enumerate().take_while(|(index, message)| *index == 0 || !begins_turn(message));
        of_turn.map(|(_, message)| message)
    }

    pub fn row_count(&self, reasoning: bool) -> usize {
        self.messages.before(self.messages.list.len()).shown(reasoning)
    }

    /// The rows `wanted`, in order: no other part is read but those beside them in their messages.
    pub fn rows(&self, wanted: Range<usize>, reasoning: bool) -> Vec<TimelineRow<'_>> {
        let (place, skipped) = self.messages.at(wanted.start, reasoning);
        let visits = &self.messages.visits;
        let messages = self.messages.list.iter().skip(place).inspect(|_| visits.count(1));
        let parts = messages.flat_map(|message| message.parts.iter().map(move |part| TimelineRow { message, part }));
        let shown = parts.inspect(|_| visits.count(1)).filter(|row| is_shown(row.part, reasoning));
        shown.skip(skipped).take(wanted.len()).collect()
    }

    /// The first row in view for `anchor`. `None` keeps the newest rows in view, as does a pinned message
    /// that left the timeline.
    pub fn first_row(&self, anchor: &ScrollAnchor, reasoning: bool) -> Option<usize> {
        let ResolvedAnchor::Message { index, offset_px } = self.resolve_anchor(anchor) else { return None };
        let parts = &self.messages.list.get(index)?.parts;
        let above = usize::try_from(offset_px.saturating_neg() / ROW_PX).unwrap_or(0);
        let above = &parts[..above.min(parts.len().saturating_sub(1))];
        self.messages.visits.count(above.len());
        Some(self.messages.before(index).plus(RowCount::of(above)).shown(reasoning))
    }

    /// The anchor that keeps `row` first in view.
    pub fn anchor_at(&self, row: usize, reasoning: bool) -> ScrollAnchor {
        let (place, row) = self.messages.at(row, reasoning);
        let Some(message) = self.messages.list.get(place) else { return ScrollAnchor::FollowTail };
        self.messages.visits.count(message.parts.len());
        let mut shown = message.parts.iter().enumerate().filter(|(_, part)| is_shown(part, reasoning));
        let above = shown.nth(row).map_or(0, |(part, _)| i32::try_from(part).unwrap_or(i32::MAX));
        let offset_px = above.saturating_mul(ROW_PX).saturating_neg();
        ScrollAnchor::PinnedMessage { message_id: message.id.clone(), offset_px }
    }

    /// How many messages, parts and sums of the index were looked at so far, to read this timeline or to
    /// change it.
    pub fn visits(&self) -> u64 {
        self.messages.visits.0.load(Ordering::Relaxed)
    }
}
