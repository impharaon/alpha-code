use std::path::PathBuf;

use codepuppy_contracts::entities::{AccountEpoch, EngineGeneration, PreviewResourceRef, WorkspaceId};
use codepuppy_contracts::primitives::EpochFence;
use codepuppy_preview::ResolvedLocation;

use super::*;

/// A fresh directory under the system temp directory, removed on drop.
struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("cp-platform-fs-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(std::fs::canonicalize(&dir).unwrap())
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn grant(root: &Path, real_path: &Path) -> ReadGrant {
    ReadGrant {
        resource: PreviewResourceRef::WorkspaceFile {
            workspace_id: WorkspaceId::new("ws_1").unwrap(),
            relative_path: String::from("unused-by-the-reader"),
        },
        fence: EpochFence {
            account_epoch: AccountEpoch::new(1),
            engine_generation: EngineGeneration::new(1),
            workspace_id: None,
        },
        location: Some(ResolvedLocation {
            root: CanonicalDirectory::new(root.to_str().unwrap()).unwrap(),
            real_path: real_path.to_str().unwrap().to_owned(),
        }),
    }
}

#[test]
fn a_granted_file_is_read_in_bounded_chunks() {
    let scratch = Scratch::new("chunks");
    let file = scratch.path().join("note.txt");
    let content: Vec<u8> = (0..=254u8).cycle().take(1000).collect();
    std::fs::write(&file, &content).unwrap();
    let chunks = PlatformPreviewReader::new(300).read_chunks(&grant(scratch.path(), &file)).unwrap();
    assert_eq!(chunks.iter().map(Vec::len).collect::<Vec<_>>(), vec![300, 300, 300, 100]);
    assert_eq!(chunks.concat(), content);

    let empty = scratch.path().join("empty.txt");
    std::fs::write(&empty, b"").unwrap();
    assert!(PlatformPreviewReader::default().read_chunks(&grant(scratch.path(), &empty)).unwrap().is_empty());
}

#[test]
fn a_missing_file_a_directory_and_an_unlocated_grant_read_nothing() {
    let scratch = Scratch::new("refusals");
    let reader = PlatformPreviewReader::default();
    assert_eq!(
        reader.read_chunks(&grant(scratch.path(), &scratch.path().join("gone"))),
        Err(PreviewReadError::NotFound)
    );
    std::fs::create_dir(scratch.path().join("folder")).unwrap();
    assert_eq!(
        reader.read_chunks(&grant(scratch.path(), &scratch.path().join("folder"))),
        Err(PreviewReadError::NotAFile)
    );
    let mut unlocated = grant(scratch.path(), &scratch.path().join("gone"));
    unlocated.location = None;
    assert_eq!(reader.read_chunks(&unlocated), Err(PreviewReadError::NotContained));
    let elsewhere = Scratch::new("refusals-elsewhere");
    let outside = elsewhere.path().join("secret.txt");
    std::fs::write(&outside, b"secret").unwrap();
    assert_eq!(reader.read_chunks(&grant(scratch.path(), &outside)), Err(PreviewReadError::NotContained));
    assert_eq!(
        reader.read_chunks(&grant(scratch.path(), scratch.path())),
        Err(PreviewReadError::NotContained),
        "the root itself is not a file inside it"
    );
}

#[test]
fn a_file_past_the_ceiling_is_refused_before_it_is_read() {
    let scratch = Scratch::new("ceiling");
    let file = scratch.path().join("big.bin");
    std::fs::write(&file, vec![7u8; 4097]).unwrap();
    let reader = PlatformPreviewReader::new(1024).with_ceiling(4096);
    assert_eq!(reader.read_chunks(&grant(scratch.path(), &file)), Err(PreviewReadError::TooLarge));
    assert_eq!(reader.with_ceiling(4097).read_chunks(&grant(scratch.path(), &file)).unwrap().concat().len(), 4097);
    assert_eq!(PlatformPreviewReader::default().with_ceiling(u64::MAX).ceiling(), MAX_PREVIEW_BYTES);
}

#[cfg(unix)]
#[test]
fn a_symlink_swapped_in_after_authorisation_reads_nothing() {
    let scratch = Scratch::new("swap");
    let elsewhere = Scratch::new("swap-elsewhere");
    let secret = elsewhere.path().join("id_rsa");
    std::fs::write(&secret, b"private key").unwrap();
    let file = scratch.path().join("note.txt");
    std::fs::write(&file, b"authorised").unwrap();
    let authorised = grant(scratch.path(), &file);
    let reader = PlatformPreviewReader::default();
    assert_eq!(reader.read_chunks(&authorised).unwrap().concat(), b"authorised");

    // Out of the root.
    std::fs::remove_file(&file).unwrap();
    std::os::unix::fs::symlink(&secret, &file).unwrap();
    assert_eq!(reader.read_chunks(&authorised), Err(PreviewReadError::NotContained));

    // To another file inside the root.
    let other = scratch.path().join("other.txt");
    std::fs::write(&other, b"other").unwrap();
    std::fs::remove_file(&file).unwrap();
    std::os::unix::fs::symlink(&other, &file).unwrap();
    assert_eq!(reader.read_chunks(&authorised), Err(PreviewReadError::NotContained));

    // A FIFO is never opened.
    std::fs::remove_file(&file).unwrap();
    let made = std::process::Command::new("/usr/bin/mkfifo").arg(&file).status().unwrap();
    assert!(made.success());
    assert_eq!(reader.read_chunks(&authorised), Err(PreviewReadError::NotAFile));
}

#[cfg(unix)]
#[test]
fn an_authorised_root_swapped_for_a_link_reads_nothing_of_the_other_directory() {
    let scratch = Scratch::new("root-swap");
    let elsewhere = Scratch::new("root-swap-elsewhere");
    std::fs::write(elsewhere.path().join("note.txt"), b"another directory's note").unwrap();
    let root = scratch.path().join("repo");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("note.txt"), b"authorised").unwrap();
    let authorised = grant(&root, &root.join("note.txt"));
    let reader = PlatformPreviewReader::default();
    assert_eq!(reader.read_chunks(&authorised).unwrap().concat(), b"authorised");

    // The root's own name now leads to a directory with a file of the same name.
    std::fs::rename(&root, scratch.path().join("repo.moved")).unwrap();
    std::os::unix::fs::symlink(elsewhere.path(), &root).unwrap();
    assert_eq!(reader.read_chunks(&authorised), Err(PreviewReadError::NotContained));
    // Even without that file, the root is refused before anything below it is looked at.
    std::fs::remove_file(elsewhere.path().join("note.txt")).unwrap();
    assert_eq!(reader.read_chunks(&authorised), Err(PreviewReadError::NotContained));

    std::fs::remove_file(&root).unwrap();
    assert_eq!(reader.read_chunks(&authorised), Err(PreviewReadError::NotFound), "a root that is gone");
}

#[cfg(unix)]
#[test]
fn workspace_paths_and_directory_targets_resolve_through_symlinks() {
    let scratch = Scratch::new("resolve");
    let real = scratch.path().join("repo");
    std::fs::create_dir(&real).unwrap();
    let link = scratch.path().join("link-to-repo");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let fs = PlatformWorkspaceFs;
    let resolved = fs.resolve_realpath(link.to_str().unwrap()).unwrap();
    assert_eq!(resolved.as_str(), real.to_str().unwrap());
    assert_eq!(fs.resolve_realpath(real.to_str().unwrap()).unwrap(), resolved);
    assert_eq!(fs.resolve_realpath("relative/repo"), Err(StorageFailure::NotAFile));
    assert_eq!(fs.resolve_realpath(scratch.path().join("missing").to_str().unwrap()), Err(StorageFailure::NotAFile));
    std::fs::write(scratch.path().join("file"), b"x").unwrap();
    assert_eq!(fs.resolve_realpath(scratch.path().join("file").to_str().unwrap()), Err(StorageFailure::NotAFile));

    let through_link = restat_directory(link.to_str().unwrap()).unwrap();
    let direct = restat_directory(real.to_str().unwrap()).unwrap();
    assert_eq!(through_link, direct);
    assert_eq!(through_link.canonical_dir, resolved);
    assert_eq!(restat_directory(scratch.path().join("missing").to_str().unwrap()), Err(DirectoryStatFailure::Missing));
    assert_eq!(restat_directory("relative"), Err(DirectoryStatFailure::Unreadable));
}
