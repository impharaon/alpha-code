//! The pictures that stand in the chats themselves. One is read when a window shows it, held while one does, and let go
//! when none does any more.

use std::collections::{BTreeMap, BTreeSet};

use codepuppy_contracts::entities::CanonicalDirectory;
use codepuppy_contracts::primitives::Sha256Digest;

use crate::image::{Picture, pixels_of};
use crate::office::CancellationToken;

/// The most bytes the file of such a picture has.
pub const MAX_SHELF_BYTES: u64 = 20 * 1024 * 1024;

/// The file of a picture. Another one that took its place since is another picture.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ShelfPicture {
    pub folder: CanonicalDirectory,
    /// From the folder on.
    pub path: String,
    /// What it was when it was made, where that is known.
    pub made: Option<Sha256Digest>,
}

/// What there is of one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OnShelf {
    /// It is being read.
    Reading,
    Drawn {
        picture: Picture,
        /// Whether its file is still what was made.
        is_as_made: bool,
    },
    /// The file is not there, or is no picture.
    Missing,
}

impl OnShelf {
    /// What the `bytes` of the file of `which` are.
    pub fn of(which: &ShelfPicture, bytes: Option<&[u8]>) -> Self {
        let drawn = bytes.and_then(|bytes| {
            let picture = pixels_of(bytes, &CancellationToken::default())?;
            let is_as_made = which.made.is_some_and(|made| made == Sha256Digest::hash_bytes(bytes));
            Some(Self::Drawn { picture, is_as_made })
        });
        drawn.unwrap_or(Self::Missing)
    }

    /// Whether what lies there is the picture that was made, for whoever only knows where it was to be. A name of its own
    /// is of that one alone. At a place that was asked for (`is_place_named`) something else can lie.
    pub const fn is_the_one(&self, is_place_named: bool) -> bool {
        matches!(self, Self::Drawn { is_as_made, .. } if *is_as_made || !is_place_named)
    }
}

#[derive(Debug, Default)]
pub struct PictureShelf {
    held: BTreeMap<ShelfPicture, OnShelf>,
}

impl PictureShelf {
    /// The windows show `shown` and nothing else. Returns those that are to be read.
    #[must_use]
    pub fn show(&mut self, shown: BTreeSet<ShelfPicture>) -> Vec<ShelfPicture> {
        self.held.retain(|which, _| shown.contains(which));
        let new: Vec<_> = shown.into_iter().filter(|which| !self.held.contains_key(which)).collect();
        self.held.extend(new.iter().map(|which| (which.clone(), OnShelf::Reading)));
        new
    }

    /// Takes what was read of `which`. Returns whether a window still shows it.
    pub fn take(&mut self, which: &ShelfPicture, read: OnShelf) -> bool {
        self.held.get_mut(which).map(|held| *held = read).is_some()
    }

    /// Those that are not there may be by now: they are read again when they are shown the next time.
    pub fn look_again(&mut self) {
        self.held.retain(|_, held| *held != OnShelf::Missing);
    }

    pub fn get(&self, which: &ShelfPicture) -> Option<&OnShelf> {
        self.held.get(which)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn picture(path: &str) -> ShelfPicture {
        ShelfPicture { folder: CanonicalDirectory::new("/project").unwrap(), path: path.to_owned(), made: None }
    }

    #[test]
    fn a_picture_is_read_once_while_it_is_shown_and_let_go_after() {
        let (one, other) = (picture("a.png"), picture("b.png"));
        let both = || BTreeSet::from([one.clone(), other.clone()]);
        let mut shelf = PictureShelf::default();
        assert_eq!(shelf.show(both()), [one.clone(), other.clone()]);
        assert_eq!((shelf.show(both()), shelf.get(&one)), (Vec::new(), Some(&OnShelf::Reading)));

        assert!(shelf.take(&one, OnShelf::Missing) && shelf.take(&other, OnShelf::of(&other, Some(b"no picture"))));
        assert_eq!((shelf.show(both()), shelf.get(&other)), (Vec::new(), Some(&OnShelf::Missing)));
        // It was fetched since.
        shelf.look_again();
        assert_eq!(shelf.show(both()), [one.clone(), other.clone()]);

        assert_eq!((shelf.show(BTreeSet::new()), shelf.get(&one)), (Vec::new(), None));
        assert!(!shelf.take(&one, OnShelf::Missing), "nobody shows it any more");
        assert_eq!(shelf.get(&one), None);
    }

    /// A PNG of one white point.
    const POINT: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00,
        0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00,
        0x0B, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0xF8, 0x0F, 0x04, 0x00, 0x09, 0xFB, 0x03, 0xFD, 0xFB, 0x5E,
        0x6B, 0x2B, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];

    #[test]
    fn the_file_is_shown_as_it_is_now_and_says_whether_that_is_what_was_made() {
        let made = |bytes: &[u8]| ShelfPicture { made: Some(Sha256Digest::hash_bytes(bytes)), ..picture("a.png") };
        for (which, expected) in
            [(made(POINT), true), (made(b"before it was changed"), false), (picture("a.png"), false)]
        {
            let read = OnShelf::of(&which, Some(POINT));
            let found = match read {
                OnShelf::Drawn { picture, is_as_made } => Some((picture.width, picture.height, is_as_made)),
                OnShelf::Reading | OnShelf::Missing => None,
            };
            assert_eq!(found, Some((1, 1, expected)));
        }
        assert_eq!(OnShelf::of(&made(POINT), None), OnShelf::Missing);
    }

    #[test]
    fn what_lies_at_a_place_that_was_asked_for_is_the_picture_only_when_it_is_what_was_made() {
        let is = |on_shelf: &OnShelf| [false, true].map(|is_named| on_shelf.is_the_one(is_named));
        let made = ShelfPicture { made: Some(Sha256Digest::hash_bytes(POINT)), ..picture("a.png") };
        assert_eq!(is(&OnShelf::of(&made, Some(POINT))), [true, true]);
        assert_eq!(is(&OnShelf::of(&picture("a.png"), Some(POINT))), [true, false]);
        assert_eq!([is(&OnShelf::Reading), is(&OnShelf::Missing)], [[false, false]; 2]);
    }
}
