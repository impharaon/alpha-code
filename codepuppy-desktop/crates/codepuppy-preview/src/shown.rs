//! What pages show of the files that go with a message: how large each is, and a picture small. A file is read once, off
//! the frame and one after the other, and what is known of it is kept for as long as a page shows it.

use std::collections::{BTreeMap, BTreeSet};

use crate::image::{PictureRoom, SmallPicture, decode_small};

/// What there is to show of a file. Nothing, when it could not be read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileLook {
    /// How many bytes it has; `None` for a folder, too.
    pub bytes: Option<u64>,
    /// `None` for a file that is no picture, or one whose pixels cannot be had.
    pub picture: Option<SmallPicture>,
}

impl FileLook {
    /// The look of a picture that `content` is, where it is seen in `rooms`.
    pub fn of_picture(content: &[u8], rooms: &[PictureRoom]) -> FileLook {
        FileLook { bytes: u64::try_from(content.len()).ok(), picture: decode_small(content, rooms) }
    }
}

/// A file a page shows.
#[derive(Clone, Copy, Debug)]
pub struct ShownFile<'a> {
    /// What the page calls it.
    pub name: &'a str,
    /// What it was called until now, by the page it comes from.
    pub before: &'a str,
    /// Whether it can be read at all just now.
    pub is_in_reach: bool,
}

/// The looks of the files the pages show, each by the name they have for it.
#[derive(Debug, Default)]
pub struct ShownFiles {
    /// `None` while it is being read.
    looks: BTreeMap<String, Option<FileLook>>,
}

impl ShownFiles {
    /// The pages show `shown` and no other file. Names the one that is to be read next: it is taken to be read from now
    /// on. `None` while another one is, and when there is none.
    pub fn follow(&mut self, shown: &[ShownFile<'_>]) -> Option<String> {
        for file in shown.iter().filter(|file| !file.before.is_empty()) {
            let known = self.looks.get(file.before).filter(|look| look.is_some()).cloned();
            if let Some(look) = known.filter(|_| !self.looks.contains_key(file.name)) {
                self.looks.insert(file.name.to_owned(), look);
            }
        }
        let names: BTreeSet<&str> = shown.iter().map(|file| file.name).collect();
        self.looks.retain(|name, look| look.is_none() || names.contains(name.as_str()));
        if self.looks.values().any(Option::is_none) {
            return None;
        }
        let next = shown.iter().find(|file| file.is_in_reach && !self.looks.contains_key(file.name))?;
        self.looks.insert(next.name.to_owned(), None);
        Some(next.name.to_owned())
    }

    /// The file `name` looks like this. No page may show it any more: the next [`Self::follow`] forgets it then.
    pub fn is_read(&mut self, name: String, look: FileLook) {
        self.looks.insert(name, Some(look));
    }

    /// The file `name` was not read after all, or is another one by now.
    pub fn forget(&mut self, name: &str) {
        self.looks.remove(name);
    }

    /// What could not be read may be there again.
    pub fn retry(&mut self) {
        self.looks.retain(|_, look| *look != Some(FileLook::default()));
    }

    /// `None` until the file `name` was read.
    pub fn look(&self, name: &str) -> Option<&FileLook> {
        self.looks.get(name)?.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str) -> ShownFile<'_> {
        ShownFile { name, before: name, is_in_reach: true }
    }

    fn look(bytes: u64) -> FileLook {
        FileLook { bytes: Some(bytes), picture: None }
    }

    #[test]
    fn files_are_read_once_and_one_after_the_other() {
        let mut files = ShownFiles::default();
        let far = ShownFile { is_in_reach: false, ..file("far") };
        let shown = [far, file("a"), file("b")];
        assert_eq!(files.follow(&shown).as_deref(), Some("a"));
        assert_eq!((files.follow(&shown), files.look("a")), (None, None), "it is being read");
        files.is_read(String::from("a"), look(1));
        assert_eq!(files.follow(&shown).as_deref(), Some("b"));
        assert_eq!(files.look("a"), Some(&look(1)));
        files.is_read(String::from("b"), FileLook::default());
        assert_eq!(files.follow(&shown), None, "one that cannot be read is not read again and again");
        assert_eq!(files.follow(&[file("far"), file("a")]).as_deref(), Some("far"), "it is in reach now");
        files.is_read(String::from("far"), look(3));

        files.retry();
        assert_eq!(files.follow(&shown).as_deref(), Some("b"), "but as soon as it may be there again");
        files.is_read(String::from("b"), look(2));
        files.forget("a");
        assert_eq!(files.follow(&shown).as_deref(), Some("a"), "and one that is another by now");
    }

    #[test]
    fn a_file_is_forgotten_with_the_last_page_that_shows_it() {
        let mut files = ShownFiles::default();
        files.follow(&[file("a")]);
        assert_eq!(files.follow(&[file("b")]), None, "the one that is being read is waited for");
        files.is_read(String::from("a"), look(1));
        assert_eq!(files.follow(&[file("b")]).as_deref(), Some("b"));
        assert_eq!(files.look("a"), None);
        files.is_read(String::from("b"), look(2));
        assert_eq!((files.follow(&[]), files.look("b")), (None, None));
    }

    /// The file a message is written with has another name once the message went out, and is there to see all the while.
    #[test]
    fn a_file_with_another_name_is_not_read_again() {
        let mut files = ShownFiles::default();
        files.follow(&[file("draft")]);
        let sent = ShownFile { before: "draft", ..file("sent") };
        assert_eq!(files.follow(&[sent]), None);
        files.is_read(String::from("draft"), look(1));
        assert_eq!(files.follow(&[sent]), None);
        assert_eq!((files.look("sent"), files.look("draft")), (Some(&look(1)), None));
        // Another one may stand at the same address since.
        files.follow(&[sent, file("draft")]);
        files.is_read(String::from("draft"), look(2));
        files.follow(&[sent, file("draft")]);
        assert_eq!(files.look("sent"), Some(&look(1)));
    }

    #[test]
    fn a_picture_that_is_none_still_says_how_large_it_is() {
        assert_eq!(FileLook::of_picture(b"no picture", &[PictureRoom::Whole(8, 8)]), look(10));
    }
}
