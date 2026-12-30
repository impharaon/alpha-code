//! What engines said that their host is still to take in.

use std::collections::VecDeque;
use std::sync::Mutex;

use crate::client::wire::lock;

/// What was said and nobody took in yet, the oldest first.
///
/// Whoever hears an engine reads its pipe and must not wait, so somebody else takes in what needs the disk. Nothing
/// begins a thread here: it is [kept](Self::keep) first and somebody is asked to come for it then. Where nobody can, it
/// stays, and whoever comes next takes all there is. An engine that runs gives a sign of life every few seconds.
pub struct Untaken<T>(Mutex<VecDeque<T>>);

impl<T> Default for Untaken<T> {
    fn default() -> Self {
        Self(Mutex::default())
    }
}

impl<T> Untaken<T> {
    pub fn keep(&self, said: T) {
        lock(&self.0).push_back(said);
    }

    pub fn is_empty(&self) -> bool {
        lock(&self.0).is_empty()
    }

    /// The oldest, which nobody else takes in from now on. Several may come at once: what takes one of them long keeps the
    /// others from nothing.
    pub fn take_next(&self) -> Option<T> {
        lock(&self.0).pop_front()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Red where what nobody came for is gone with whoever was asked to come: the page would wait for a word that was said.
    #[test]
    fn what_nobody_came_for_is_taken_once_by_whoever_comes_next() {
        let said = Untaken::default();
        let come = |takes: &mut dyn FnMut(&str)| {
            while let Some(next) = said.take_next() {
                takes(next);
            }
        };
        said.keep("loaded");
        assert!(!said.is_empty(), "nobody could come");
        said.keep("taken over");
        said.keep("stopped");
        let mut taken = Vec::new();
        come(&mut |first| {
            // It is long at that one, and another one comes meanwhile.
            taken.push(first.to_owned());
            said.keep("said later");
            come(&mut |next| taken.push(next.to_owned()));
        });
        assert_eq!((taken.join(", "), said.is_empty()), ("loaded, taken over, stopped, said later".to_owned(), true));
    }
}
