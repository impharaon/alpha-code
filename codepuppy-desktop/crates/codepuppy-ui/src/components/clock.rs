//! The clock of a window: the words that say how long something goes on already. They go on by the second without
//! the page being made again, and only while something goes on and the window is seen.

use std::collections::BTreeMap;
use std::rc::Rc;

use rune::{LiveText, Tx, WakeKey};

const SECOND_MS: i64 = 1000;

/// Wakes the window when its words go on.
const NEXT_SECOND: WakeKey = WakeKey::new(0x7365_636f_6e64);

/// Says how long something goes on that began so many milliseconds ago.
pub(crate) type Says = Rc<dyn Fn(i64) -> String>;

/// Minutes and seconds, as a clock that runs shows them. The minutes never become hours.
pub(crate) fn running_time(millis: i64) -> String {
    let seconds = millis.max(0) / SECOND_MS;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

struct Words {
    since: i64,
    says: Says,
    shown: LiveText,
    /// The drawing of the window they stood in last.
    drawn: u64,
}

impl Words {
    fn at(&self, now: i64) -> String {
        (self.says)((now - self.since).max(0))
    }
}

#[derive(Default)]
pub(super) struct Clock {
    /// The whole second it is: all words of all windows go on together, and none of them leaves one out.
    now: i64,
    /// How often the window was drawn.
    drawings: u64,
    is_set: bool,
    words: BTreeMap<String, Words>,
}

impl Clock {
    /// The window is drawn again, at `now`.
    pub fn redrawn(&mut self, now: i64) {
        self.drawings += 1;
        self.now = whole(now);
    }

    /// The words `key` of the window that is drawn, about what goes on since `since`.
    pub fn words(&mut self, key: &str, since: i64, says: Says) -> LiveText {
        let shown = self.words.remove(key).map_or_else(|| LiveText::new(""), |words| words.shown);
        let words = Words { since, says, shown, drawn: self.drawings };
        words.shown.set_instant(words.at(self.now));
        let shown = words.shown.clone();
        self.words.insert(key.to_owned(), words);
        shown
    }

    /// Lets the words go on, and has the window woken when they do the next time.
    pub fn go_on(&mut self, tx: &mut Tx) {
        let drawings = self.drawings;
        self.words.retain(|_, words| words.drawn == drawings);
        if self.words.is_empty() || !tx.window_visible() {
            if std::mem::take(&mut self.is_set) {
                tx.cancel_wake(NEXT_SECOND);
            }
            return;
        }
        self.now = whole(tx.unix_ms());
        for words in self.words.values() {
            words.shown.set_instant(words.at(self.now));
        }
        self.is_set = true;
        tx.wake_at_unix_key(NEXT_SECOND, self.now + SECOND_MS);
    }
}

fn whole(now: i64) -> i64 {
    now - now.rem_euclid(SECOND_MS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_running_clock_counts_minutes_and_never_hours() {
        let shown = [-5, 0, 999, 1000, 59_999, 60_000, 754_000, 3_725_000].map(running_time);
        assert_eq!(shown, ["0:00", "0:00", "0:00", "0:01", "0:59", "1:00", "12:34", "62:05"]);
    }
}
