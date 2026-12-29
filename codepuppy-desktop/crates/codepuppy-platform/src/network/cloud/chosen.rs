//! Reads the files a user chose in a project for the cloud ([`codepuppy_cloud::chosen_files`]).

use std::io::Read;
use std::path::{Path, PathBuf};

use codepuppy_cloud::chosen_files::{ChosenFile, FilesRefusal, MAX_BYTES, MAX_FILES};
use codepuppy_contracts::entities::CanonicalDirectory;

use super::output::ProjectFolder;
use crate::fs_identity::{open_contained_file, resolve_contained_file};

/// The files `chosen` of the project the user opened as `folder`, and where that really is. One that lies elsewhere, or that
/// is a link to another file, is none of its files, and then nothing is read.
pub fn chosen_files(folder: &Path, chosen: &[PathBuf]) -> Result<(CanonicalDirectory, Vec<ChosenFile>), FilesRefusal> {
    if chosen.len() > MAX_FILES {
        return Err(FilesRefusal::TooMany);
    }
    let root = ProjectFolder::open(folder).and_then(|project| project.canonical_directory());
    let root = root.map_err(|_| FilesRefusal::Unread)?;
    let real = Path::new(root.as_str());
    let mut left = MAX_BYTES;
    let mut read = |path: &PathBuf| -> Option<Result<ChosenFile, FilesRefusal>> {
        let below = path.strip_prefix(folder).or_else(|_| path.strip_prefix(real)).ok()?;
        let found = resolve_contained_file(real, below).ok().filter(|found| found.file == real.join(below))?;
        let names: Option<Vec<&str>> = below.components().map(|part| part.as_os_str().to_str()).collect();
        let mut bytes = Vec::new();
        open_contained_file(&found).ok()?.0.take(left.saturating_add(1)).read_to_end(&mut bytes).ok()?;
        let Some(rest) = left.checked_sub(u64::try_from(bytes.len()).ok()?) else {
            return Some(Err(FilesRefusal::TooMuch));
        };
        left = rest;
        Some(Ok(ChosenFile { path: names?.join("/"), bytes }))
    };
    let files = chosen.iter().map(|path| read(path).unwrap_or(Err(FilesRefusal::Unread))).collect::<Result<_, _>>()?;
    Ok((root, files))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn only_files_of_the_chosen_project_are_read() {
        let place = std::env::temp_dir().join(format!("cp-chosen-{}", std::process::id()));
        std::fs::remove_dir_all(&place).ok();
        let project = place.join("project");
        std::fs::create_dir_all(project.join("src")).unwrap();
        std::fs::write(project.join("src/main.rs"), "fn main() {}").unwrap();
        std::fs::write(place.join("elsewhere.txt"), "mine").unwrap();
        let read = |paths: &[PathBuf]| {
            chosen_files(&project, paths)
                .map(|(_, files)| files.into_iter().map(|file| (file.path, file.bytes)).collect())
        };
        let main = project.join("src/main.rs");
        assert_eq!(
            read(std::slice::from_ref(&main)),
            Ok(vec![(String::from("src/main.rs"), b"fn main() {}".to_vec())])
        );
        // Where the folder really is, as a dialog may name it.
        let real = std::fs::canonicalize(&main).unwrap();
        assert_eq!(read(&[real]).map(|files: Vec<_>| files.len()), Ok(1));
        for refused in
            [place.join("elsewhere.txt"), project.join("../elsewhere.txt"), project.join("src"), project.join("no")]
        {
            assert_eq!(read(&[main.clone(), refused.clone()]), Err(FilesRefusal::Unread), "{}", refused.display());
        }
        #[cfg(unix)]
        for (link, to) in [("src/out.txt", place.join("elsewhere.txt")), ("src/in.txt", main.clone())] {
            std::os::unix::fs::symlink(to, project.join(link)).unwrap();
            assert_eq!(read(&[project.join(link)]), Err(FilesRefusal::Unread), "{link}");
        }
        std::fs::remove_dir_all(&place).unwrap();
    }
}
