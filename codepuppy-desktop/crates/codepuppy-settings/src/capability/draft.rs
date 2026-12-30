//! What a window typed over the capability document and has not stored: which text it is an edit of, and what is
//! left of it once a save of it ended.

use super::{CapabilityDocument, CapabilityEditError, ClashingPlace};

/// A text typed over the capability document.
#[derive(Clone, PartialEq, Eq)]
pub struct CapabilityDraft {
    /// The document it is an edit of: what [`super::CapabilityEditService::replace`] brings it together by.
    base: String,
    text: String,
    clashes: Vec<ClashingPlace>,
}

/// How the text a window shows of the capability document stands to the stored one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextStanding {
    /// It is what is stored.
    Stored,
    /// It says something else.
    Edited,
    /// It is on its way to the disk.
    Saving,
}

impl CapabilityDocument {
    /// How a text stands to this document that was typed over it as `draft`, and that is on its way to the disk where it
    /// `is_saving`. Taken back to what is stored it is no edit any more.
    pub fn standing_of(&self, draft: Option<&CapabilityDraft>, is_saving: bool) -> TextStanding {
        match draft {
            _ if is_saving => TextStanding::Saving,
            Some(draft) if draft.text != self.text => TextStanding::Edited,
            _ => TextStanding::Stored,
        }
    }
}

impl std::fmt::Debug for CapabilityDraft {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // A server entry may hold a credential the user typed: only the places are shown.
        f.debug_struct("CapabilityDraft").field("clashes", &self.clashes).finish_non_exhaustive()
    }
}

impl CapabilityDraft {
    /// `text` as it was typed over the document `shown`.
    pub const fn over(shown: String, text: String) -> Self {
        Self { base: shown, text, clashes: Vec::new() }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// Where the last save of it found the document changed otherwise since.
    pub fn clashes(&self) -> &[ClashingPlace] {
        &self.clashes
    }

    /// It says `text` now, and stays an edit of what it was typed over.
    pub fn type_on(&mut self, text: String) {
        self.text = text;
    }

    /// Hands it over to be stored: what it is an edit of, and what it says. Of an earlier save nothing holds any more.
    pub fn hand_over(&mut self) -> (String, String) {
        self.clashes.clear();
        (self.base.clone(), self.text.clone())
    }

    /// What is left to be stored now that the save of `handed` ended with `saved`.
    #[must_use]
    pub fn after(mut self, handed: String, saved: &Result<(), CapabilityEditError>) -> Option<Self> {
        let is_all = self.text == handed;
        match saved {
            Ok(()) if is_all => return None,
            // What was typed since is an edit of what was handed over.
            Ok(()) => self = Self::over(handed, self.text),
            Err(CapabilityEditError::Clash(clash)) => {
                self.clashes.clone_from(&clash.places);
                if is_all {
                    // The user sees what is stored: saving again is their answer to that.
                    self.base.clone_from(&clash.stored);
                    self.text.clone_from(&clash.text);
                }
            }
            Err(_) => {}
        }
        Some(self)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use codepuppy_contracts::primitives::RevisionToken;

    use super::super::{CapabilityClash, Written};
    use super::*;

    fn clash() -> CapabilityEditError {
        let place = ClashingPlace { name: "model".into(), stored: Some("\"c\"".into()), typed: Some("\"b\"".into()) };
        let (stored, text) = (String::from("{ model: c, share }"), String::from("{ model: b, share }"));
        CapabilityEditError::Clash(Box::new(CapabilityClash { stored, text, places: vec![place] }))
    }

    /// A draft over `a` that said `b` when it was handed over, and says `now` as the save ends with `saved`.
    fn after(now: &str, saved: Result<(), CapabilityEditError>) -> Option<(String, String, usize)> {
        let mut draft = CapabilityDraft::over("a".into(), String::new());
        draft.type_on("b".into());
        let (base, handed) = draft.hand_over();
        assert_eq!((base.as_str(), handed.as_str()), ("a", "b"));
        draft.type_on(now.into());
        let mut left = draft.after(handed, &saved)?;
        let places = left.clashes().len();
        let (base, text) = left.hand_over();
        assert!(left.clashes().is_empty(), "the next save says anew what it meets");
        Some((base, text, places))
    }

    fn left(base: &str, text: &str, places: usize) -> Option<(String, String, usize)> {
        Some((base.to_owned(), text.to_owned(), places))
    }

    #[test]
    fn a_text_is_an_edit_while_it_says_something_else_than_what_is_stored() {
        let stored = CapabilityDocument {
            revision: RevisionToken::of_bytes(b"{ model: c }"),
            text: String::from("{ model: c }"),
            is_usable: true,
            written: Written::default(),
        };
        let typed = |text: &str| CapabilityDraft::over(stored.text.clone(), text.to_owned());
        assert_eq!(stored.standing_of(None, false), TextStanding::Stored);
        assert_eq!(stored.standing_of(Some(&typed("{ model: b }")), false), TextStanding::Edited);
        assert_eq!(stored.standing_of(Some(&typed("{ model: c }")), false), TextStanding::Stored, "it was taken back");
        for text in ["{ model: b }", "{ model: c }"] {
            assert_eq!(stored.standing_of(Some(&typed(text)), true), TextStanding::Saving);
        }
    }

    #[test]
    fn what_was_typed_since_a_save_stays_as_an_edit_of_what_was_handed_over() {
        assert_eq!(after("b", Ok(())), None);
        assert_eq!(after("bc", Ok(())), left("b", "bc", 0));
    }

    #[test]
    fn a_refused_text_stays_an_edit_of_what_it_was_typed_over() {
        for now in ["b", "bc"] {
            assert_eq!(after(now, Err(CapabilityEditError::InvalidText)), left("a", now, 0));
        }
    }

    #[test]
    fn saving_again_answers_a_clash_the_user_has_seen_and_no_other() {
        assert_eq!(after("b", Err(clash())), left("{ model: c, share }", "{ model: b, share }", 1));
        // What was typed meanwhile never saw what is stored: it meets it again.
        assert_eq!(after("bc", Err(clash())), left("a", "bc", 1));
    }
}
