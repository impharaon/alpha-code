//! The times of a recording between the words of an answer, `[12:30]` or `[1:02:03]`, as the released client finds and
//! draws them (`design-system/rich/media-time.ts`, `.ui-ts`).

use std::ops::Range;

use rune::{LinkPaint, Span, SpanBox};

use super::blocks::Page;
use super::parse::Words;
use crate::i18n::Message;
use crate::tokens::{radius, weight};

/// The room at the sides of a time, and above and under it: it is 20 points high.
pub(super) const TIME_SIDE: f32 = 6.0;
const TIME_EDGE: f32 = 3.0;

/// A time between the words.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct Time {
    pub place: Range<usize>,
    /// Which time of the whole text it is.
    pub number: usize,
    /// The second it says.
    pub second: u32,
}

/// The next time in `text` that begins at `from` or later, with its brackets, and the second it says.
pub(super) fn next_time(text: &str, mut from: usize) -> Option<(Range<usize>, u32)> {
    loop {
        let start = from + text[from..].find('[')?;
        let said = &text[start + 1..];
        let said = &said[..said.find(|letter: char| !(letter.is_ascii_digit() || letter == ':')).unwrap_or(said.len())];
        let end = start + 1 + said.len();
        match second(said).filter(|_| text[end..].starts_with(']')) {
            Some(second) => return Some((start..end + 1, second)),
            None => from = start + 1,
        }
    }
}

/// The second `said` names. Without hours there may be more than sixty minutes.
fn second(said: &str) -> Option<u32> {
    let number = |part: &str, longest: usize| part.parse().ok().filter(|_: &u32| part.len() <= longest);
    let parts: Vec<&str> = said.split(':').collect();
    let (hours, minutes, seconds) = match parts[..] {
        [minutes, seconds] => (0, number(minutes, 3)?, seconds),
        [hours, minutes, seconds] => (number(hours, 2)?, number(minutes, 3).filter(|minutes| *minutes < 60)?, seconds),
        _ => return None,
    };
    let seconds = number(seconds, 2).filter(|second| seconds.len() == 2 && *second < 60)?;
    Some(hours * 3600 + minutes * 60 + seconds)
}

/// A time as it is said: `1:05`, `1:02:03`.
fn said(second: u32) -> String {
    let [hours, minutes, seconds] = [second / 3600, second / 60 % 60, second % 60];
    if hours > 0 { format!("{hours}:{minutes:02}:{seconds:02}") } else { format!("{minutes}:{seconds:02}") }
}

/// The key of `time` in the text `key`.
fn time_key(key: &str, time: &Time) -> String {
    format!("{key}:time{}@{}", time.number, time.second)
}

/// The second that a pressed link with this key names, if it is a time.
pub(super) fn second_of(link: &str) -> Option<usize> {
    link.rsplit_once(":time")?.1.split_once('@')?.1.parse().ok()
}

impl Page<'_> {
    /// The times in `words`, if they can be pressed.
    pub(super) fn times<'w>(&self, words: &'w Words) -> &'w [Time] {
        if self.has_times { &words.times } else { &[] }
    }

    /// How `time` looks among other letters, and what is around it.
    pub(super) fn time_span(&self, time: &Time) -> Span {
        let size = self.draw.theme.typography.caption;
        Span::new(time.place.start, time.place.end).size(size).weight(weight::MEDIUM)
    }

    pub(super) fn time_box(&self) -> SpanBox {
        let ground = self.draw.palette().muted_background.color();
        SpanBox::new().bg(ground).pad(TIME_SIDE).vpad(TIME_EDGE).radius(radius::XS)
    }

    /// What a press on `time` is told by, and what it is called for who does not see it.
    pub(super) fn time_link(&self, time: &Time, ring: LinkPaint) -> rune::Link {
        let label = self.draw.catalog.filled(Message::AnswerTime, &said(time.second));
        rune::Link::new(time.place.clone(), time_key(self.key, time)).label(label).focused(ring)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The released client's own example (`design-system.test.ts`), and what is almost a time.
    #[test]
    fn a_time_stands_in_brackets_and_has_less_than_sixty_seconds() {
        let found = |text: &str| {
            let mut found = Vec::new();
            let mut from = 0;
            while let Some((place, second)) = next_time(text, from) {
                from = place.end;
                found.push((text[place].to_owned(), second));
            }
            found
        };
        let times = [("[00:05]", 5), ("[12:30]", 750), ("[1:02:03]", 3723)];
        let times = times.map(|(time, second)| (time.to_owned(), second));
        assert_eq!(found("开场 [00:05] 报价在 [12:30],结论 [1:02:03];[9:99] 不算"), times);
        assert_eq!(found("[[90:00]"), [("[90:00]".to_owned(), 5400)]);
        assert_eq!(found("[1:60:00] [1:2] [123:45:00] [1234:00] [:30] [1:] [] [12:30 12:30 [1:02:03:04] ["), []);
        assert_eq!([5, 65, 750, 3723].map(said), ["0:05", "1:05", "12:30", "1:02:03"]);
    }
}
