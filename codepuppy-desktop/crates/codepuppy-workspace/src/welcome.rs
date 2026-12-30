//! Whether the user is led through the first steps. Whoever opens the application for the first time is, at every
//! start until they leave the guide once.

/// What is known of it. It is looked up once in the life of a process.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Welcome {
    /// Nobody looked yet, so nobody is led anywhere.
    #[default]
    Unread,
    Asked,
    /// The user is led now.
    Due,
    /// The user left the guide in this run, which is still to be kept.
    Left,
    Over,
}

impl Welcome {
    /// Whether somebody still has to look what was kept of it.
    pub const fn is_unread(self) -> bool {
        matches!(self, Self::Unread)
    }

    pub const fn is_due(self) -> bool {
        matches!(self, Self::Due)
    }

    /// Somebody looks now.
    pub fn asked(&mut self) {
        if self.is_unread() {
            *self = Self::Asked;
        }
    }

    /// `was_left` says whether the user left the guide in this or an earlier run, `None` that it could not be read:
    /// whoever may have seen it is not welcomed as somebody new.
    pub fn told(&mut self, was_left: Option<bool>) {
        if *self == Self::Asked {
            *self = if was_left == Some(false) { Self::Due } else { Self::Over };
        }
    }

    /// The user leaves the guide. Returns whether they were led until now.
    pub fn leave(&mut self) -> bool {
        let is_led = self.is_due();
        if is_led {
            *self = Self::Left;
        } else if !self.is_left() {
            *self = Self::Over;
        }
        is_led
    }

    /// Whether it is still to be kept that the user left the guide.
    pub const fn is_left(self) -> bool {
        matches!(self, Self::Left)
    }

    /// Somebody keeps now that the user left it.
    pub fn kept(&mut self) {
        if self.is_left() {
            *self = Self::Over;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn somebody_new_is_led_until_they_leave_it_once() {
        let mut welcome = Welcome::default();
        assert!(welcome.is_unread() && !welcome.is_due());
        welcome.told(Some(false));
        assert!(!welcome.is_due(), "nobody looked");
        welcome.asked();
        assert!(!welcome.is_unread() && !welcome.is_due(), "one look is enough, and nothing is shown before it ends");
        welcome.told(Some(false));
        assert!(welcome.is_due());
        assert!(welcome.leave() && !welcome.is_due());
        assert!(!welcome.leave() && welcome.is_left(), "it is to be kept until somebody does");
        welcome.kept();
        assert!(!welcome.leave() && !welcome.is_left(), "it is kept once");
        welcome.asked();
        welcome.told(Some(false));
        assert!(!welcome.is_due(), "and does not come back in this run");
    }

    #[test]
    fn who_was_here_or_may_have_been_is_not_somebody_new() {
        for was_left in [Some(true), None] {
            let mut welcome = Welcome::default();
            welcome.asked();
            welcome.told(was_left);
            assert_eq!(welcome, Welcome::Over, "{was_left:?}");
            assert!(!welcome.leave());
        }
    }
}
