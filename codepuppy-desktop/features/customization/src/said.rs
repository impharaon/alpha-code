//! What the page tells of the presses of its window: that one is on its way, and for a while what the last ended in.

use codepuppy_contracts::ports::MonotonicInstant;
use codepuppy_ui::components::{Toast, ToastLook};
use codepuppy_ui::{ChoiceLabel, Message};

use crate::NoticeView;

/// What a press ended in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Said {
    pub look: ToastLook,
    pub message: Message,
    /// What the message names or counts.
    pub about: Option<ChoiceLabel>,
}

impl Said {
    pub const fn new(look: ToastLook, message: Message) -> Self {
        Self { look, message, about: None }
    }

    /// The same with what the message names or counts.
    pub fn about(self, about: impl Into<ChoiceLabel>) -> Self {
        Self { about: Some(about.into()), ..self }
    }

    /// That `message` was done with what is called `name`.
    pub fn done(message: Message, name: String) -> Self {
        Self::new(ToastLook::Success, message).about(name)
    }

    /// That the package called `name` is installed: one that `was_there` already is a newer one now.
    pub fn installed(name: String, was_there: bool) -> Self {
        Self::done(if was_there { Message::CustomizationUpdated } else { Message::CustomizationAdded }, name)
    }
}

impl NoticeView {
    /// The one the page has room for: that something is on its way, or else what keeps `standing` until it is mended,
    /// or else what was `said`.
    pub fn first(said: Option<Self>, standing: Option<Self>) -> Option<Self> {
        if said.as_ref().is_some_and(|said| said.look == ToastLook::Busy) { said } else { standing.or(said) }
    }
}

/// What the last press of a window ended in, and since when the page shows it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Told {
    said: Option<Said>,
    since: Option<MonotonicInstant>,
}

impl Told {
    /// `said` is told from now on. A press that ended without a word leaves what is told as it is.
    pub fn tell(&mut self, said: Option<Said>) {
        if said.is_some() {
            *self = Self { said, since: None };
        }
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// What the page says. While something is on its way that has no place of its own to say so (`is_busy`), it is that.
    pub fn notice(&self, is_busy: bool) -> Option<Said> {
        if is_busy { Some(Said::new(ToastLook::Busy, Message::CommonLoading)) } else { self.said.clone() }
    }

    /// Takes back what was told long enough by `now`. Whether there was something.
    pub fn forget(&mut self, now: MonotonicInstant) -> bool {
        let Some(said) = &self.said else { return false };
        let Some(seconds) = Toast::new("", said.look, said.message).seconds() else { return false };
        let since = *self.since.get_or_insert(now);
        let is_over = now.saturating_elapsed_since(since) >= u64::from(seconds) * 1_000_000_000;
        if is_over {
            self.clear();
        }
        is_over
    }

    /// What was told before is told again, unless there is something newer.
    pub fn take_back(&mut self, left: Self) {
        if self.said.is_none() {
            self.tell(left.said);
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    const fn at(millis: u64) -> MonotonicInstant {
        MonotonicInstant::from_nanos(millis * 1_000_000)
    }

    fn told(look: ToastLook) -> Told {
        let mut told = Told::default();
        told.tell(Some(Said::new(look, Message::CommonSaved)));
        told
    }

    #[test]
    fn what_a_press_ended_in_is_told_for_as_long_as_the_page_shows_it() {
        let mut told = self::told(ToastLook::Success);
        // It counts from when somebody first looked, and not from when it was said.
        assert!(!told.forget(at(9_000)) && !told.forget(at(12_999)));
        assert!(told.notice(false).is_some());
        assert!(told.forget(at(13_000)));
        assert_eq!((told.notice(false), told.forget(at(20_000))), (None, false));
        let mut stays = self::told(ToastLook::Busy);
        assert!(!stays.forget(at(0)) && !stays.forget(at(3_600_000)), "it goes on");
    }

    #[test]
    fn another_word_takes_its_place_and_is_told_from_the_beginning() {
        let mut told = self::told(ToastLook::Success);
        assert!(!told.forget(at(0)));
        told.tell(None);
        assert_eq!(told.notice(false).unwrap().message, Message::CommonSaved, "nothing was said");
        told.tell(Some(Said::installed(String::from("Notes"), false)));
        assert!(!told.forget(at(5_000)) && !told.forget(at(8_999)));
        assert!(told.forget(at(9_000)));
    }

    #[test]
    fn that_something_is_on_its_way_comes_before_what_was_said_and_does_not_end_it() {
        let told = self::told(ToastLook::Success);
        assert_eq!(told.notice(true), Some(Said::new(ToastLook::Busy, Message::CommonLoading)));
        assert_eq!(told.notice(false), Some(Said::new(ToastLook::Success, Message::CommonSaved)));
    }

    #[test]
    fn what_was_told_before_comes_back_only_where_nothing_was_said_since() {
        let mut told = Told::default();
        let mut left = self::told(ToastLook::Success);
        left.forget(at(0));
        told.take_back(left.clone());
        assert!(!told.forget(at(5_000)) && told.notice(false).is_some(), "it begins anew");
        let mut newer = self::told(ToastLook::Error);
        newer.take_back(left);
        assert_eq!(newer.notice(false).unwrap().look, ToastLook::Error);
    }

    #[test]
    fn what_keeps_standing_is_told_unless_something_is_on_its_way() {
        let view = |look, words: Message| Some(NoticeView { look, words: words.into() });
        let (busy, said) =
            (view(ToastLook::Busy, Message::CommonLoading), view(ToastLook::Success, Message::CommonSaved));
        let standing = || view(ToastLook::Warning, Message::AppKeychainUnavailable);
        assert_eq!(NoticeView::first(busy.clone(), standing()), busy);
        assert_eq!(NoticeView::first(said.clone(), standing()), standing());
        assert_eq!(NoticeView::first(None, standing()), standing());
        assert_eq!((NoticeView::first(said.clone(), None), NoticeView::first(None, None)), (said, None));
    }

    #[test]
    fn an_install_says_whether_the_package_was_there() {
        let said = |was_there| Said::installed(String::from("Notes"), was_there);
        assert_eq!(said(false), Said::done(Message::CustomizationAdded, String::from("Notes")));
        assert_eq!(said(true), Said::done(Message::CustomizationUpdated, String::from("Notes")));
    }
}
