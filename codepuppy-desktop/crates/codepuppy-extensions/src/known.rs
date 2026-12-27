//! A value that is read from somewhere, and what holds of it while it cannot be read. That is not that there is
//! nothing: what the user changed would be undone, and the next change would be written over what they had. What was
//! read last holds on. Where nothing was read so far it depends on what it is: nobody gave a permission then, and
//! anything else is as the app comes. Whoever goes by it says that it could not be read and reads it again at the next
//! occasion.

/// It cannot be read now.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("it could not be read")]
pub struct Unread;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Known<T> {
    holds: T,
    /// It was read once, or has what holds until it is.
    is_set: bool,
    is_unread: bool,
}

impl<T> Known<T> {
    /// Takes in what a `read` gave, or what holds `until_read` where none gave anything so far. Returns whether it is
    /// news that it cannot be read, which the user is told once.
    pub fn take<E>(&mut self, read: Result<T, E>, until_read: impl FnOnce() -> T) -> bool {
        let was_unread = self.is_unread;
        match read {
            Ok(holds) => *self = Self::from(holds),
            Err(_) => {
                if !std::mem::replace(&mut self.is_set, true) {
                    self.holds = until_read();
                }
                self.is_unread = true;
            }
        }
        self.is_unread && !was_unread
    }

    pub const fn get(&self) -> &T {
        &self.holds
    }

    pub const fn get_mut(&mut self) -> &mut T {
        &mut self.holds
    }

    pub const fn is_unread(&self) -> bool {
        self.is_unread
    }
}

impl<T> From<T> for Known<T> {
    fn from(holds: T) -> Self {
        Self { holds, is_set: true, is_unread: false }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_cannot_be_read_is_as_it_was_read_last_or_what_holds_until_it_is_and_is_told_once() {
        let mut offered = Known::<Vec<&str>>::default();
        assert_eq!((offered.get().len(), offered.is_unread()), (0, false), "nobody read it yet");
        let until_read = || vec!["nothing runs"];
        let mut take = |read: Result<_, Unread>| {
            let is_news = offered.take(read, until_read);
            (offered.get().join(" "), offered.is_unread(), is_news)
        };
        let is = |holds: &str, is_unread, is_news| (holds.to_owned(), is_unread, is_news);
        assert_eq!(take(Err(Unread)), is("nothing runs", true, true));
        assert_eq!(take(Err(Unread)), is("nothing runs", true, false));
        assert_eq!(take(Ok(vec!["notes"])), is("notes", false, false));
        assert_eq!(take(Err(Unread)), is("notes", true, true), "it was read last");
        assert_eq!(take(Ok(Vec::new())), is("", false, false), "now there is nothing");
        assert_eq!(take(Err(Unread)), is("", true, true));
    }
}
