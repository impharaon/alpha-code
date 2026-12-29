//! The files of a page of HTML that is drawn for the assistant: the page itself, what lies beside it, the folder its
//! pictures go to and the place of a design. The programs of the engine can write nearly all of these folders, so no
//! link is followed to write, and nothing is written where the engine that asks may not write itself.

use std::fs;
use std::io::{self, Read, Write};
use std::path::{Component, MAIN_SEPARATOR, Path, PathBuf};

use codepuppy_contracts::primitives::Sha256Digest;
use codepuppy_preview::{BesidePage, PageFiles, PageNeighbours, PageOrder, is_design_target};

use crate::fs_identity::{ContainmentError, open_contained_file, resolve_contained_file};
use crate::own_files::{self, real};

/// The files of one request.
pub struct PageRequestFiles<'a> {
    /// The project as the request names it, and where it really is.
    named: PathBuf,
    project: PathBuf,
    /// The page as seen from there; `None` for one that is not in it.
    page: Option<PathBuf>,
    target: Option<PathBuf>,
    /// The folders its pictures go to, one in the other.
    job: [String; 4],
    may_write: &'a dyn Fn(&Path) -> bool,
}

impl<'a> PageRequestFiles<'a> {
    /// Those of `order` in the project `directory`. Its pictures go to a folder `id` of their own in the folder `work`
    /// of the project.
    pub fn new(
        directory: &str,
        order: &PageOrder,
        [work, id]: [&str; 2],
        may_write: &'a dyn Fn(&Path) -> bool,
    ) -> io::Result<Self> {
        let named = PathBuf::from(directory);
        let project = real(&named)?;
        let page = Path::new(&order.source);
        let page = page.strip_prefix(&named).or_else(|_| page.strip_prefix(&project)).ok();
        Ok(Self {
            page: page.filter(|page| is_plain(page)).map(Path::to_path_buf),
            target: order.target.as_ref().map(PathBuf::from),
            job: [work.to_owned(), order.check.clone(), order.revision.to_string(), id.to_owned()],
            named,
            project,
            may_write,
        })
    }

    /// What the page finds beside it.
    pub fn beside(&self) -> BesidePage {
        let folder = self.page.as_ref().and_then(|page| page.parent()).map(|folder| self.project.join(folder));
        BesidePage::new(Box::new(PageFolder(folder.and_then(|folder| real(&folder).ok()))))
    }

    /// The real folder of the picture of a design, and its name there.
    fn place(&self) -> Result<(PathBuf, PathBuf), String> {
        let refused = || String::from("invalid design PNG target");
        let target = self.target.as_ref().ok_or_else(refused)?;
        let (Some(folder), Some(name)) = (target.parent(), target.file_name()) else { return Err(refused()) };
        let folder = real(folder).map_err(|error| error.to_string())?;
        let place = folder.join(name);
        let page = self.page.as_ref().and_then(|page| real(&self.project.join(page)).ok()).ok_or_else(refused)?;
        let text = |path: &Path| path.to_str().map(|path| path.replace(MAIN_SEPARATOR, "/")).ok_or_else(refused);
        let is_one = is_design_target(&text(&self.project)?, &text(&page)?, &text(&place)?);
        if is_one { Ok((folder, place)) } else { Err(refused()) }
    }
}

fn is_plain(path: &Path) -> bool {
    !path.as_os_str().is_empty() && path.components().all(|part| matches!(part, Component::Normal(_)))
}

/// The regular file at `path` in the real folder `folder`, or what is wrong with it, in the words the document tools
/// have for that (`resolveWorkspaceFile`).
fn read(folder: &Path, path: &Path) -> Result<Vec<u8>, &'static str> {
    const GONE: &str = "not-found";
    if !is_plain(path) {
        return Err("invalid-path");
    }
    if fs::symlink_metadata(folder.join(path)).map_err(|_| GONE)?.is_symlink() {
        return Err("symlink");
    }
    let refused = |why| match why {
        ContainmentError::Missing | ContainmentError::Io(_) => GONE,
        ContainmentError::Outside => "escapes-workspace",
        ContainmentError::NotAFile => "not-a-file",
    };
    let found = resolve_contained_file(folder, path).map_err(refused)?;
    if found.root != folder {
        return Err("escapes-workspace");
    }
    let (mut file, _) = open_contained_file(&found).map_err(refused)?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).map_err(|_| GONE)?;
    Ok(bytes)
}

/// The folder a page is in.
struct PageFolder(Option<PathBuf>);

impl PageNeighbours for PageFolder {
    fn file(&self, path: &str) -> Option<Vec<u8>> {
        read(self.0.as_ref()?, Path::new(path)).ok()
    }
}

impl PageFiles for PageRequestFiles<'_> {
    fn source(&self) -> Result<Vec<u8>, String> {
        read(&self.project, self.page.as_deref().unwrap_or(Path::new(""))).map_err(str::to_owned)
    }

    fn prepare(&self) -> Result<(), String> {
        let [work, ..] = &self.job;
        if !(self.may_write)(&self.project.join(work)) {
            return Err(String::from("document work root is a protected location"));
        }
        if self.target.is_some() {
            self.place()?;
        }
        if !(self.may_write)(&self.job.iter().fold(self.project.clone(), |folder, name| folder.join(name))) {
            return Err(String::from("document job directory is a protected location"));
        }
        // Those that are there already. The others are made with the first picture.
        let mut folder = self.project.clone();
        for name in &self.job {
            if fs::symlink_metadata(folder.join(name)).is_err() {
                break;
            }
            folder = own_files::kept_folder(&folder, name).map_err(|error| error.to_string())?;
        }
        Ok(())
    }

    fn lies_there(&self) -> Option<Sha256Digest> {
        let (_, place) = self.place().ok()?;
        fs::symlink_metadata(&place).ok()?;
        let link = fs::read_link(&place).map(|to| to.into_os_string().into_encoded_bytes());
        let file = |_| read(&self.project, place.strip_prefix(&self.project).unwrap_or(&place));
        // What cannot be read is what it was for as long as that is so.
        Some(Sha256Digest::hash_bytes(&link.or_else(file).unwrap_or_else(|why| why.as_bytes().to_vec())))
    }

    fn put_design(&self, png: &[u8], if_so: &dyn Fn() -> bool) -> Result<Sha256Digest, String> {
        let said = |error: io::Error| error.to_string();
        // Once more: the page took its time.
        let (folder, place) = self.place()?;
        let [.., id] = &self.job;
        let temporary = folder.join(format!(".{id}.png"));
        if ![&temporary, &place].into_iter().all(|path| (self.may_write)(path)) {
            return Err(String::from("design PNG target is a protected location"));
        }
        let written = fs::File::options().write(true).create_new(true).open(&temporary);
        let written = written.and_then(|mut file| file.write_all(png)).map_err(said);
        let placed = written.and_then(|()| {
            let refused = || String::from("the design may not take its place any more");
            if if_so() { fs::rename(&temporary, &place).map_err(said) } else { Err(refused()) }
        });
        if placed.is_err() {
            fs::remove_file(&temporary).ok();
        }
        placed?;
        let there = place.strip_prefix(&self.project).ok().and_then(|place| read(&self.project, place).ok());
        there.map(|there| Sha256Digest::hash_bytes(&there)).ok_or_else(|| String::from("design output was not created"))
    }

    fn put(&self, name: &str, bytes: &[u8]) -> Result<String, String> {
        let said = |error: io::Error| error.to_string();
        let own = |folder: PathBuf, name: &String| own_files::own_folder(&folder, name);
        let folder = self.job.iter().try_fold(self.project.clone(), own).map_err(said)?;
        own_files::put(&folder, name, bytes).map_err(said)?;
        let named = self.job.iter().fold(self.named.clone(), |folder, name| folder.join(name)).join(name);
        named.to_str().map(str::to_owned).ok_or_else(|| String::from("a document path is not Unicode"))
    }
}

#[cfg(all(test, unix))]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
