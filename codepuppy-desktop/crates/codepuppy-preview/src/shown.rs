//! What pages show of the files that go with a message: how large each is, and a picture small. A file is read once, off
//! the frame and one after the other, and what is known of it is kept for as long as a page shows it.

use std::collections::{BTreeMap, BTreeSet};

use codepuppy_contracts::entities::EngineGeneration;

use crate::image::{DrawMedia, PictureRoom, SmallPicture, decode_small};

/// The rooms a picture is seen in small, over the text and in a message, and the one it is seen in large: at two pixels a
/// point.
const SMALL: [PictureRoom; 2] = [PictureRoom::Covered(112, 112), PictureRoom::Whole(480, 360)];
const LARGE: [PictureRoom; 1] = [PictureRoom::Whole(1196, 2400)];

/// What there is to show of a file. Nothing, when it could not be read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileLook {
    /// How many bytes it has; `None` for a folder, too.
    pub bytes: Option<u64>,
    /// `None` for a file that is no picture, or one whose pixels cannot be had.
    pub picture: Option<SmallPicture>,
}

impl FileLook {
    /// The look of a picture that `content` is, as the pages show it small: [`decode_small`].
    pub fn of_picture(content: &[u8], draw: DrawMedia) -> FileLook {
        FileLook { bytes: u64::try_from(content.len()).ok(), picture: decode_small(content, &SMALL, draw) }
    }
}

/// A file a page shows.
#[derive(Clone, Copy, Debug)]
pub struct ShownFile<'a> {
    /// What the page calls it.
    pub name: &'a str,
    /// Its address, by which it was called until now. Empty for one that arrived with its message.
    pub before: &'a str,
    pub is_picture: bool,
    /// It is only being taken in, and may not go along.
    pub is_unsure: bool,
    /// Whether it can be read at all just now.
    pub is_in_reach: bool,
}

impl ShownFile<'_> {
    /// Whether there is anything to find out. How large one is that arrived is known.
    const fn needs_a_look(&self) -> bool {
        !self.is_unsure && (self.is_picture || !self.before.is_empty())
    }
}

/// What is to be found out about a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DueLook {
    /// How large the one at this address is.
    SizeAt(String),
    /// What the picture looks like small.
    Picture,
}

/// The looks of the files the pages show, each by the name they have for it.
#[derive(Debug, Default)]
pub struct ShownFiles {
    /// The engine that runs, which has the files that went out.
    engine: Option<EngineGeneration>,
    /// `None` while it is being read.
    looks: BTreeMap<String, Option<FileLook>>,
}

impl ShownFiles {
    /// The pages show `shown` and no other file, and the engine of `running` runs. Names the one that is to be read next:
    /// it is taken to be read from now on. `None` while another one is, and when there is none.
    pub fn follow(&mut self, running: EngineGeneration, shown: &[ShownFile<'_>]) -> Option<(String, DueLook)> {
        if self.engine.replace(running) != Some(running) {
            // This one may have what that before it had not.
            self.looks.retain(|_, look| *look != Some(FileLook::default()));
        }
        let shown: Vec<&ShownFile<'_>> = shown.iter().filter(|file| file.needs_a_look()).collect();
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
        let look = if next.is_picture { DueLook::Picture } else { DueLook::SizeAt(next.before.to_owned()) };
        Some((next.name.to_owned(), look))
    }

    /// The file `name` looks like this. No page may show it any more: the next [`Self::follow`] forgets it then.
    pub fn is_read(&mut self, name: String, look: FileLook) {
        self.looks.insert(name, Some(look));
    }

    /// The file `name` was not read after all, or is another one by now.
    pub fn forget(&mut self, name: &str) {
        self.looks.remove(name);
    }

    /// `None` until the file `name` was read.
    pub fn look(&self, name: &str) -> Option<&FileLook> {
        self.looks.get(name)?.as_ref()
    }
}

/// The picture somebody looks at large.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LargePicture {
    name: String,
    picture: Option<SmallPicture>,
}

impl LargePicture {
    /// The one the pages call `name`.
    pub const fn of(name: String) -> LargePicture {
        LargePicture { name, picture: None }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// `None` while there are only the pixels it has small.
    pub const fn picture(&self) -> Option<&SmallPicture> {
        self.picture.as_ref()
    }

    /// What there is to see large of a picture that `content` is.
    pub fn decode(content: &[u8], draw: DrawMedia) -> Option<SmallPicture> {
        decode_small(content, &LARGE, draw)
    }

    /// The picture `name` was read. It may be another one that is looked at by now.
    pub fn is_read(&mut self, name: &str, picture: Option<SmallPicture>) {
        if self.name == name {
            self.picture = picture;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image::Picture;

    fn file(name: &str) -> ShownFile<'_> {
        ShownFile { name, before: name, is_picture: false, is_unsure: false, is_in_reach: true }
    }

    fn look(bytes: u64) -> FileLook {
        FileLook { bytes: Some(bytes), picture: None }
    }

    const ONE: EngineGeneration = EngineGeneration::new(1);
    const TWO: EngineGeneration = EngineGeneration::new(2);

    /// The file that is read next while the engine of `running` runs.
    fn next(files: &mut ShownFiles, running: EngineGeneration, shown: &[ShownFile<'_>]) -> Option<String> {
        files.follow(running, shown).map(|(name, _)| name)
    }

    #[test]
    fn files_are_read_once_and_one_after_the_other() {
        let mut files = ShownFiles::default();
        let far = ShownFile { is_in_reach: false, ..file("far") };
        let shown = [far, file("a"), file("b")];
        assert_eq!(next(&mut files, ONE, &shown).as_deref(), Some("a"));
        assert_eq!((next(&mut files, ONE, &shown), files.look("a")), (None, None), "it is being read");
        files.is_read(String::from("a"), look(1));
        assert_eq!(next(&mut files, ONE, &shown).as_deref(), Some("b"));
        assert_eq!(files.look("a"), Some(&look(1)));
        files.is_read(String::from("b"), FileLook::default());
        assert_eq!(next(&mut files, ONE, &shown), None, "one that cannot be read is not read again and again");
        assert_eq!(next(&mut files, ONE, &[file("far"), file("a")]).as_deref(), Some("far"), "it is in reach now");
        files.is_read(String::from("far"), look(3));

        assert_eq!(next(&mut files, TWO, &shown).as_deref(), Some("b"), "but another engine may have it");
        files.is_read(String::from("b"), look(2));
        files.forget("a");
        assert_eq!(next(&mut files, TWO, &shown).as_deref(), Some("a"), "and one that is another by now");
    }

    #[test]
    fn a_file_is_forgotten_with_the_last_page_that_shows_it() {
        let mut files = ShownFiles::default();
        next(&mut files, ONE, &[file("a")]);
        assert_eq!(next(&mut files, ONE, &[file("b")]), None, "the one that is being read is waited for");
        files.is_read(String::from("a"), look(1));
        assert_eq!(next(&mut files, ONE, &[file("b")]).as_deref(), Some("b"));
        assert_eq!(files.look("a"), None);
        files.is_read(String::from("b"), look(2));
        assert_eq!((next(&mut files, ONE, &[]), files.look("b")), (None, None));
    }

    /// The file a message is written with has another name once the message went out, and is there to see all the while.
    #[test]
    fn a_file_with_another_name_is_not_read_again() {
        let mut files = ShownFiles::default();
        next(&mut files, ONE, &[file("draft")]);
        let sent = ShownFile { before: "draft", ..file("sent") };
        assert_eq!(next(&mut files, ONE, &[sent]), None);
        files.is_read(String::from("draft"), look(1));
        assert_eq!(next(&mut files, ONE, &[sent]), None);
        assert_eq!((files.look("sent"), files.look("draft")), (Some(&look(1)), None));
        // Another one may stand at the same address since.
        next(&mut files, ONE, &[sent, file("draft")]);
        files.is_read(String::from("draft"), look(2));
        next(&mut files, ONE, &[sent, file("draft")]);
        assert_eq!(files.look("sent"), Some(&look(1)));
    }

    #[test]
    fn only_a_file_something_is_not_known_of_is_read() {
        let arrived = ShownFile { before: "", ..file("arrived") };
        let table = [
            ("over the text", file("a"), true),
            ("while it is taken in", ShownFile { is_unsure: true, ..file("a") }, false),
            ("it arrived, and how large it is", arrived, false),
            ("a picture that arrived", ShownFile { is_picture: true, ..arrived }, true),
            ("which the engine still takes in", ShownFile { is_picture: true, is_unsure: true, ..arrived }, false),
        ];
        for (what, file, is_read) in table {
            assert_eq!(ShownFiles::default().follow(ONE, &[file]).is_some(), is_read, "{what}");
        }
        let picture = ShownFile { is_picture: true, ..arrived };
        assert_eq!(ShownFiles::default().follow(ONE, &[picture]), Some((String::from("arrived"), DueLook::Picture)));
        let size = DueLook::SizeAt(String::from("a"));
        assert_eq!(ShownFiles::default().follow(ONE, &[file("a")]), Some((String::from("a"), size)));
    }

    #[test]
    fn what_was_read_of_one_picture_is_not_shown_for_another() {
        let picture = |side| {
            let rgba = vec![9; 4 * side as usize * side as usize].into();
            Some(SmallPicture { picture: Picture { width: side, height: side, rgba }, size: (side, side) })
        };
        let mut looked = LargePicture::of(String::from("b"));
        looked.is_read("a", picture(1));
        assert_eq!((looked.name(), looked.picture()), ("b", None), "the one before was closed");
        looked.is_read("b", picture(2));
        assert_eq!(looked.picture(), picture(2).as_ref());
    }

    #[test]
    fn a_picture_that_is_none_still_says_how_large_it_is() {
        assert_eq!(FileLook::of_picture(b"no picture", |_, _| None), look(10));
        assert_eq!(LargePicture::decode(b"no picture", |_, _| None), None);
    }
}
