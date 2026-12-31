use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use codepuppy_contracts::entities::{AccountEpoch, EngineGeneration, PreviewResourceRef, WorkspaceId};
use codepuppy_contracts::primitives::EpochFence;
use codepuppy_preview::{MAX_PREVIEW_BYTES, PreviewReadPort, ReadGrant, ResolvedLocation};

use super::*;
use crate::preview_read::PlatformPreviewReader;

/// A fresh directory under the system temp directory, removed on drop.
struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Self {
        // Cases run side by side, and two of them may take the same tag.
        static MADE: AtomicU32 = AtomicU32::new(0);
        let (process, nth) = (std::process::id(), MADE.fetch_add(1, Ordering::Relaxed));
        let dir = std::env::temp_dir().join(format!("cp-platform-fs-{tag}-{process}-{nth}"));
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

#[test]
fn two_cases_of_the_same_name_have_a_folder_each() {
    let (one, other) = (Scratch::new("twice"), Scratch::new("twice"));
    drop(other);
    assert!(one.path().is_dir(), "the end of one case took the folder of another");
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

    // To another file inside the root: stays readable (decided 12-25).
    let other = scratch.path().join("other.txt");
    std::fs::write(&other, b"other").unwrap();
    std::fs::remove_file(&file).unwrap();
    std::os::unix::fs::symlink(&other, &file).unwrap();
    assert_eq!(reader.read_chunks(&authorised).unwrap().concat(), b"other");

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

    // One that has to be made yet is told by what it will be made in.
    let new = |name: &str| plan_directory(link.join(name).to_str().unwrap());
    let planned = new("a/b").unwrap();
    assert_eq!(planned.canonical_dir.as_str(), real.join("a/b").to_str().unwrap());
    assert_eq!((planned.device_id, planned.inode_id, planned.is_there), (direct.device_id, direct.inode_id, false));
    assert_eq!(plan_directory(real.to_str().unwrap()).unwrap(), direct);
    assert_eq!(new("a/../../b"), Err(DirectoryStatFailure::Unreadable));
    assert_eq!(plan_directory(scratch.path().join("file/a").to_str().unwrap()), Err(DirectoryStatFailure::Unreadable));
    assert!(make_directory(&planned.canonical_dir) && new("a/b").unwrap().is_there);
    // By now somebody put a link there.
    let elsewhere = CanonicalDirectory::new(link.join("c").to_str().unwrap()).unwrap();
    assert!(!make_directory(&elsewhere) && !real.join("c").exists());
}

fn root(scratch: &Scratch) -> CanonicalDirectory {
    CanonicalDirectory::new(scratch.path().to_str().unwrap()).unwrap()
}

fn put(scratch: &Scratch, relative: &str, content: &str) {
    let file = scratch.path().join(relative);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, content).unwrap();
}

/// The rows as `depth path`, a folder with a trailing `/`.
fn tree(scratch: &Scratch, expanded: &[&str]) -> Vec<String> {
    let expanded = expanded.iter().map(|path| (*path).to_owned()).collect();
    let rows = list_tree(&root(scratch), &expanded).unwrap();
    let row = |row: TreeRow| match row.kind {
        TreeRowKind::Folder => format!("{} {}/", row.depth, row.path),
        TreeRowKind::File => format!("{} {}", row.depth, row.path),
        TreeRowKind::Omitted { count, .. } => format!("{} … +{count}", row.depth),
        TreeRowKind::Unreadable => format!("{} {} unreadable", row.depth, row.path),
    };
    rows.into_iter().map(row).collect()
}

#[test]
fn a_nested_folder_of_the_same_name_is_listed_under_its_own_path_once() {
    let scratch = Scratch::new("tree");
    put(&scratch, "src/src/main.rs", "");
    put(&scratch, "src/B.rs", "");
    put(&scratch, "src/a.rs", "");
    put(&scratch, "README.md", "");
    put(&scratch, ".git/config", "");
    put(&scratch, ".env", "");
    assert_eq!(tree(&scratch, &[]), ["0 src/", "0 .env", "0 README.md"]);
    // `src/src/src` was what a doubled join asked for (#1942); a folder that is not there adds nothing.
    let expanded = ["src", "src/src", "src/src/src", "gone"];
    let expected = ["0 src/", "1 src/src/", "2 src/src/main.rs", "1 src/a.rs", "1 src/B.rs", "0 .env", "0 README.md"];
    assert_eq!(tree(&scratch, &expanded), expected);
    // A folder inside a closed one stays out of sight.
    assert_eq!(tree(&scratch, &["src/src"]), ["0 src/", "0 .env", "0 README.md"]);
}

#[test]
fn a_long_folder_is_cut_and_says_how_much_is_missing() {
    let scratch = Scratch::new("long");
    for index in 0..FOLDER_ENTRIES + 3 {
        std::fs::write(scratch.path().join(format!("{index:05}")), b"").unwrap();
    }
    let rows = list_tree(&root(&scratch), &BTreeSet::new()).unwrap();
    assert_eq!(rows.len(), FOLDER_ENTRIES + 1);
    assert_eq!(rows.last().unwrap().kind, TreeRowKind::Omitted { count: 3, more: true });
}

#[test]
fn larger_limits_list_the_rest_in_the_same_order_until_nothing_is_left_out() {
    let scratch = Scratch::new("batches");
    for index in 0..7 {
        put(&scratch, &format!("many/{index}"), "");
    }
    put(&scratch, "last", "");
    let expanded = BTreeSet::from([String::from("many")]);
    let listed = |folder: usize, rows: usize| {
        let limits = BTreeMap::from([(String::from("many"), folder)]);
        let rows = list_tree_with_limits(&root(&scratch), &expanded, &limits, rows).unwrap();
        let shown = |row: TreeRow| match row.kind {
            TreeRowKind::Omitted { count, more: true } => format!("{}+{count}", row.path),
            _ => row.path,
        };
        rows.into_iter().map(shown).collect::<Vec<_>>()
    };
    // Cut by the folder's own limit.
    assert_eq!(listed(2, 100), ["many", "many/0", "many/1", "many/+5", "last"]);
    assert_eq!(listed(4, 100), ["many", "many/0", "many/1", "many/2", "many/3", "many/+3", "last"]);
    // Cut by the rows of the whole tree: every folder says what it lacks.
    assert_eq!(listed(7, 3), ["many", "many/0", "many/1", "many/+5", "+1"]);
    let whole = listed(7, 9);
    assert_eq!((whole.len(), whole.last().unwrap().as_str()), (9, "last"));
    assert_eq!(listed(usize::MAX, usize::MAX), whole);
}

#[cfg(unix)]
#[test]
fn a_link_out_of_the_workspace_is_never_followed() {
    let (scratch, outside) = (Scratch::new("links"), Scratch::new("links-outside"));
    put(&scratch, "real/inside.txt", "inside");
    put(&outside, "secret.txt", "secret");
    let link = |target: &Path, name: &str| std::os::unix::fs::symlink(target, scratch.path().join(name)).unwrap();
    link(&scratch.path().join("real"), "alias");
    link(outside.path(), "away");
    link(&outside.path().join("secret.txt"), "note");
    let expected = ["0 alias/", "1 alias/inside.txt", "0 real/", "0 away", "0 note"];
    assert_eq!(tree(&scratch, &["alias", "away"]), expected);

    let read = |path: &str| read_pinned_file(&root(&scratch), path, 1024);
    assert_eq!(read("alias/inside.txt").unwrap(), b"inside");
    for path in ["note", "away/secret.txt", "../secret.txt", "/etc/hosts", "real/../../x", ""] {
        assert_eq!(read(path), Err(PreviewReadError::NotContained), "{path}");
    }
    // The workspace's own directory replaced by a link is another directory.
    let moved = CanonicalDirectory::new(scratch.path().join("away").to_str().unwrap()).unwrap();
    assert_eq!(list_tree(&moved, &BTreeSet::new()), Err(ContainmentError::Outside));
    assert_eq!(read_pinned_file(&moved, "secret.txt", 1024), Err(PreviewReadError::NotContained));
}

#[cfg(unix)]
#[test]
fn a_file_for_an_edit_is_read_whole_and_says_why_it_was_not() {
    let (scratch, outside) = (Scratch::new("edited"), Scratch::new("edited-outside"));
    put(&scratch, "docs/note.md", "12345");
    put(&outside, "secret.txt", "secret");
    let link = |target: &Path, name: &str| std::os::unix::fs::symlink(target, scratch.path().join(name)).unwrap();
    link(&scratch.path().join("docs"), "alias");
    link(outside.path(), "away");
    let read = |path: &str| PlatformWorkspaceFs.read(&root(&scratch), path);
    assert_eq!(read("alias/note.md").unwrap(), b"12345");
    assert_eq!(read("docs/gone.md"), Err(FileFailure::Missing));
    assert_eq!(read("docs"), Err(FileFailure::NotAFile));
    for path in ["away/secret.txt", "../secret.txt", "/etc/hosts", ""] {
        assert_eq!(read(path), Err(FileFailure::Outside), "{path}");
        assert_eq!(PlatformWorkspaceFs.place(&root(&scratch), path), Err(FileFailure::Outside), "{path}");
    }
    let closed = std::os::unix::fs::PermissionsExt::from_mode(0o000);
    std::fs::set_permissions(scratch.path().join("docs/note.md"), closed).unwrap();
    assert_eq!(read("docs/note.md"), Err(FileFailure::NoPermission));

    // Where a file lies really, also while it is not there; a link out of the folder never is a way.
    let place = |path: &str| PlatformWorkspaceFs.place(&root(&scratch), path);
    assert_eq!(place("alias/note.md").as_deref(), Ok("docs/note.md"));
    assert_eq!(place("alias/new.md").as_deref(), Ok("docs/new.md"));
    assert_eq!(place("alias/deep/er/new.md").as_deref(), Ok("docs/deep/er/new.md"));
    assert_eq!(place("away/new.txt"), Err(FileFailure::Outside));
    let folder = |name: &str| CanonicalDirectory::new(scratch.path().join(name).to_str().unwrap()).unwrap();
    assert_eq!(PlatformWorkspaceFs.place(&folder("nowhere"), "a.txt"), Err(FileFailure::Missing));
    assert_eq!(PlatformWorkspaceFs.place(&folder("away"), "a.txt"), Err(FileFailure::Outside));
}

#[test]
fn a_pinned_file_is_delivered_whole_or_not_at_all() {
    let scratch = Scratch::new("pinned");
    put(&scratch, "docs/note.md", "12345");
    let read = |path: &str, ceiling| read_pinned_file(&root(&scratch), path, ceiling);
    assert_eq!(read("docs/note.md", 5).unwrap(), b"12345");
    assert_eq!(read("docs/note.md", 4), Err(PreviewReadError::TooLarge));
    assert_eq!(read("docs", 5), Err(PreviewReadError::NotAFile));
    assert_eq!(read("docs/gone.md", 5), Err(PreviewReadError::NotFound));
}

#[test]
fn a_file_the_user_names_is_read_where_its_links_lead_and_never_cut() {
    let (scratch, elsewhere) = (Scratch::new("named"), Scratch::new("named-elsewhere"));
    put(&elsewhere, "agents/reviewer.md", "12345");
    let real = elsewhere.path().join("agents/reviewer.md");
    assert_eq!(read_named_file(&real, 5), Ok((real.clone(), b"12345".to_vec())));
    assert_eq!(read_named_file(&real, 4), Err(PreviewReadError::TooLarge));
    assert_eq!(read_named_file(elsewhere.path(), 5), Err(PreviewReadError::NotAFile));
    assert_eq!(read_named_file(&scratch.path().join("gone"), 5), Err(PreviewReadError::NotFound));
    #[cfg(unix)]
    {
        let link = scratch.path().join("reviewer.md");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert_eq!(read_named_file(&link, 5), Ok((real, b"12345".to_vec())));
    }
}

#[test]
fn a_folder_is_read_whole_or_not_at_all() {
    let scratch = Scratch::new("folder");
    let files = [("SKILL.md", "# a"), ("scripts/lib/run.sh", "run"), ("scripts/.env", "")];
    for (path, content) in files {
        put(&scratch, path, content);
    }
    put(&scratch, ".git/HEAD", "ref");
    crate::make_executable(&scratch.path().join("scripts/lib/run.sh")).unwrap();
    let read = files.map(|(path, content)| (path.to_owned(), content.as_bytes().to_vec()));
    let programs = if cfg!(unix) { vec![String::from("scripts/lib/run.sh")] } else { Vec::new() };
    let expected = FolderFiles { files: BTreeMap::from(read), programs: programs.into_iter().collect() };
    // Three files, two folders, six bytes.
    assert_eq!(read_folder(scratch.path(), 5, 6), Ok(expected));
    assert_eq!(read_folder(scratch.path(), 4, 6), Err(PreviewReadError::TooLarge));
    assert_eq!(read_folder(scratch.path(), 5, 5), Err(PreviewReadError::TooLarge));
    assert_eq!(read_folder(&scratch.path().join("gone"), 5, 6), Err(PreviewReadError::NotFound));
    #[cfg(unix)]
    {
        // A file from outside the folder is not the folder's to give.
        std::os::unix::fs::symlink("/etc/hosts", scratch.path().join("hosts")).unwrap();
        assert_eq!(read_folder(scratch.path(), 9, 1 << 20), Err(PreviewReadError::NotContained));
    }
}

/// A repository with one commit of `files`, made by the git under test.
fn repository(tag: &str, files: &[(&str, &str)]) -> (Scratch, WorkspaceGit) {
    let scratch = Scratch::new(tag);
    for (path, content) in files {
        put(&scratch, path, content);
    }
    let git = WorkspaceGit::new(root(&scratch)).unwrap();
    let identity = ["-c", "user.name=Test", "-c", "user.email=test@example.invalid", "-c", "commit.gpgSign=false"];
    for args in [&["init", "-q"][..], &["add", "-A"], &[&identity[..], &["commit", "-qm", "first"]].concat()] {
        assert!(git.run(args, GIT_WRITE_TIMEOUT).unwrap().0.success(), "{args:?}");
    }
    (scratch, git)
}

/// Minimal `FileReplacePort` stub for `codepuppy-platform` unit tests: exercises `WorkspaceGit::revert_with`'s
/// `WriteToPath` callback and `ExpectedTarget` contract without duplicating `codepuppy-storage`'s executor.
struct TestGitStore;

impl FileReplacePort for TestGitStore {
    fn replace(
        &self,
        _: &CanonicalDirectory,
        _: &str,
        _: Option<&[u8]>,
        _: &[u8],
    ) -> Result<(), codepuppy_contracts::primitives::MutationFailure<FileFailure>> {
        Ok(())
    }

    fn commit_file(&self, request: &mut FileCommitRequest<'_>, files: &dyn FolderFilesPort) -> CommitOutcome {
        let CommitSource::WriteToPath(writer) = &mut request.source else {
            return CommitOutcome::Failed(FileFailure::Device);
        };
        let target = Path::new(request.root.as_str()).join(request.place);
        let Some(parent) = target.parent() else { return CommitOutcome::Failed(FileFailure::Outside) };
        if !parent.exists() {
            if !matches!(request.expected, ExpectedTarget::Absent) {
                return CommitOutcome::Changed {
                    match_kind: codepuppy_workspace::TargetMatch::Absent,
                    unproven: Vec::new(),
                };
            }
            if let Err(err) = std::fs::create_dir_all(parent) {
                return CommitOutcome::Failed(failure_of(err.kind()));
            }
        }
        let staged = parent.join(format!(".test-git-stage-{}", std::process::id()));
        let _ = std::fs::remove_file(&staged);
        if let Err(err) = std::fs::File::create(&staged) {
            return CommitOutcome::Failed(failure_of(err.kind()));
        }
        if let Err(err) = writer(&staged) {
            let _ = std::fs::remove_file(&staged);
            return CommitOutcome::Failed(err);
        }
        let observed = match std::fs::symlink_metadata(&target) {
            Err(err) if err.kind() == ErrorKind::NotFound => codepuppy_workspace::TargetState::Absent,
            Err(err) => {
                let _ = std::fs::remove_file(&staged);
                return CommitOutcome::Failed(failure_of(err.kind()));
            }
            Ok(meta) if meta.is_dir() => codepuppy_workspace::TargetState::OtherObject {
                kind: ObjectKind::Directory,
                version: Some(FileVersion::Digest(RevisionToken::of_bytes(b"a folder"))),
            },
            Ok(meta) if meta.file_type().is_symlink() => {
                let link = std::fs::read_link(&target).unwrap();
                let bytes = link.into_os_string().into_encoded_bytes();
                codepuppy_workspace::TargetState::OtherObject {
                    kind: ObjectKind::Symlink,
                    version: Some(FileVersion::Digest(RevisionToken::of_bytes(&[b"a link to ", &*bytes].concat()))),
                }
            }
            Ok(meta) => {
                let stamp = files.git_stamp(&target, &target);
                let digest = std::fs::File::open(&target).ok().and_then(|mut f| {
                    let mut hasher = codepuppy_contracts::primitives::Sha256Hasher::new();
                    let mut buf = [0u8; 64 * 1024];
                    loop {
                        match std::io::Read::read(&mut f, &mut buf) {
                            Ok(0) => return Some(RevisionToken::from_digest(hasher.finalize())),
                            Ok(n) => hasher.update(&buf[..n]),
                            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                            Err(_) => return None,
                        }
                    }
                });
                codepuppy_workspace::TargetState::RegularFile {
                    identity: files.object_facts(&target).and_then(|f| f.identity),
                    bytes: meta.len(),
                    digest,
                    stamp,
                }
            }
        };
        let m = codepuppy_workspace::compare_target(&request.expected, &observed);
        if m.is_conflict() {
            let _ = std::fs::remove_file(&staged);
            return CommitOutcome::Changed { match_kind: m, unproven: Vec::new() };
        }
        match std::fs::rename(&staged, &target) {
            Ok(()) => CommitOutcome::Saved { new_identity: None, unproven: Vec::new() },
            Err(err) => {
                let _ = std::fs::remove_file(&staged);
                CommitOutcome::Failed(failure_of(err.kind()))
            }
        }
    }
}

/// The system says which file a program can still write into, by the file and not by its name: one that is moved aside
/// while it is open, and neither one that is only read nor the new one at its place.
#[cfg(target_os = "macos")]
#[test]
fn a_file_a_program_can_still_write_into_is_known_wherever_it_was_moved() {
    let scratch = Scratch::new("still-open");
    let [file, moved] = ["a.txt", "moved.txt"].map(|name| scratch.path().join(name));
    let is_open = || [&file, &moved].map(|path| PlatformWorkspaceFs.is_open_to_write(path));
    std::fs::write(&file, "one").unwrap();
    let reads = std::fs::File::open(&file).unwrap();
    assert_eq!(is_open(), [false, false], "it is only read");
    let writes = std::fs::OpenOptions::new().append(true).open(&file).unwrap();
    assert_eq!(is_open(), [true, false]);
    std::fs::rename(&file, &moved).unwrap();
    std::fs::write(&file, "two").unwrap();
    assert_eq!(is_open(), [false, true]);
    drop((reads, writes));
    assert_eq!(is_open(), [false, false]);
}

/// A program that is started has a copy of all this process has open until it begins. One is held in that moment here:
/// what was closed meanwhile is open to nobody, and a save would keep the version before beside the file for nothing.
#[cfg(target_os = "macos")]
#[test]
#[allow(unsafe_code)]
fn a_program_that_has_not_begun_yet_writes_into_nothing_that_was_closed_here() {
    use std::io::{Read, Write};
    use std::os::unix::process::CommandExt;

    let scratch = Scratch::new("not-begun");
    let file = scratch.path().join("a.txt");
    let writes = std::fs::File::create(&file).unwrap();
    let (mut here, there) = std::os::unix::net::UnixStream::pair().unwrap();
    let starts = std::thread::spawn(move || {
        let mut program = std::process::Command::new("/usr/bin/true");
        let waits = move || (&there).write_all(b"1").and_then(|()| (&there).read_exact(&mut [0]));
        // SAFETY: before the program begins it only writes one byte and reads one.
        unsafe { program.pre_exec(waits) };
        program.status()
    });
    here.read_exact(&mut [0]).unwrap();
    drop(writes);
    let is_open = PlatformWorkspaceFs.is_open_to_write(&file);
    // It goes on before anything is held against it, so that it is not left behind.
    here.write_all(b"1").unwrap();
    assert!(starts.join().unwrap().unwrap().success());
    assert!(!is_open);
}

/// What is not committed is looked through first, whichever folder of the repository was chosen, and the last commit
/// once nothing is open. A file git does not know stays here.
#[test]
fn what_is_to_be_looked_through_is_what_is_open_or_else_the_last_commit() {
    let (scratch, git) = repository("review", &[("src/a.txt", "one\n"), ("b.txt", "b\n")]);
    assert_eq!(git.to_review(), Ok(None), "the first commit follows on none");
    put(&scratch, "src/a.txt", "two\n");
    put(&scratch, "secret.txt", "not for anybody\n");
    let below = WorkspaceGit::new(CanonicalDirectory::new(format!("{}/src", git.root.as_str())).unwrap()).unwrap();
    for git in [&git, &below] {
        let (of, changes) = git.to_review().unwrap().unwrap();
        assert_eq!(of, ReviewOf::Uncommitted);
        assert!(changes.contains("-one\n+two\n") && !changes.contains("secret"), "{changes}");
    }
    let identity = ["-c", "user.name=Test", "-c", "user.email=test@example.invalid", "-c", "commit.gpgSign=false"];
    let commit = [&identity[..], &["commit", "-qam", "second"]].concat();
    assert!(git.run(&commit, GIT_WRITE_TIMEOUT).unwrap().0.success());
    let (of, changes) = git.to_review().unwrap().unwrap();
    assert_eq!((of, changes.contains("-one\n+two\n")), (ReviewOf::LastCommit, true), "{changes}");

    let plain = Scratch::new("review-none");
    let nowhere = WorkspaceGit::new(root(&plain)).unwrap().to_review();
    assert_eq!(nowhere, Err(GitError::NoRepository));
}

fn git_revert(git: &WorkspaceGit, path: &str, seen: Option<&RevisionToken>) -> Result<(), GitError> {
    git.revert_with(path, seen, &TestGitStore, &PlatformWorkspaceFs)
}

/// Does this to the file at `path` as the list shows it now.
fn act(
    git: &WorkspaceGit,
    action: fn(&WorkspaceGit, &str, Option<&RevisionToken>) -> Result<(), GitError>,
    path: &str,
) -> Result<(), GitError> {
    let change = git.changes().unwrap().into_iter().find(|change| change.path == path).unwrap();
    action(git, path, change.seen.as_ref())
}

fn listed(git: &WorkspaceGit) -> Vec<(String, GitChangeKind, u32, u32)> {
    let changes = git.changes().unwrap().into_iter();
    changes.map(|change| (change.path, change.kind, change.additions.unwrap(), change.deletions)).collect()
}

/// What git leaves behind may keep its pipes, and is not waited for.
#[cfg(unix)]
#[test]
fn git_is_heard_to_its_end_though_its_pipes_stay_open() {
    use std::os::unix::fs::PermissionsExt;

    use crate::process::{Left, within};
    let (scratch, mut git) = repository("held", &[("a.txt", "a\n")]);
    put(&scratch, "a.txt", "b\n");
    let changed = listed(&git);
    assert_eq!(changed.len(), 1);
    let left = Left::new("git");
    let leaves = left.folder().join("git");
    let script = format!("#!/bin/sh\n{}\nexec '{}' \"$@\"\n", left.silent(":"), git.git.display());
    std::fs::write(&leaves, script).unwrap();
    std::fs::set_permissions(&leaves, std::fs::Permissions::from_mode(0o755)).unwrap();
    git.git = leaves;
    assert_eq!(within(move || listed(&git)), Some(changed));
}

/// The file is larger than any pipe, and its filter reads nothing of it. Git ends with whoever feeds it still at it.
fn unread_by_its_filter(tag: &str) -> (Scratch, WorkspaceGit, Option<RevisionToken>) {
    let (scratch, git) = repository(tag, &[("a.txt", "a\n"), (".gitattributes", "a.txt filter=own\n")]);
    put(&scratch, "a.txt", &"b".repeat(2_000_000));
    let seen = git.changes().unwrap().remove(0).seen;
    for (name, value) in [("filter.own.clean", "echo kept"), ("filter.own.required", "true")] {
        assert!(git.run(&["config", name, value], GIT_READ_TIMEOUT).unwrap().0.success());
    }
    (scratch, git, seen)
}

/// Whether it fails or not, what it left behind holds the pipe the file is fed through and reads nothing.
#[cfg(unix)]
#[test]
fn git_that_has_ended_is_not_waited_for_though_nobody_reads_the_file_it_was_fed() {
    use std::os::unix::fs::PermissionsExt;

    use crate::process::{Left, within};
    for (tag, then, says, staged) in
        [("unread-fails", "exit 1", Err(GitError::Refused), "a\n"), ("unread-ends", ":", Ok(()), "kept\n")]
    {
        let (_scratch, mut git, seen) = unread_by_its_filter(tag);
        let left = Left::new(tag);
        let real = git.git.clone();
        let script = format!(
            "#!/bin/sh\ncase \" $* \" in *' hash-object '*) exec 3<&0; {}; {then} ;; esac\nexec '{}' \"$@\"\n",
            left.silent(":"),
            real.display()
        );
        let stands_in = left.folder().join("git");
        std::fs::write(&stands_in, script).unwrap();
        std::fs::set_permissions(&stands_in, std::fs::Permissions::from_mode(0o755)).unwrap();
        git.git = stands_in;
        let ended = within(move || (git.stage("a.txt", seen.as_ref()), git));
        let (said, mut git) = ended.expect("it waits for whoever feeds git");
        assert_eq!(said, says, "{tag}");
        git.git = real;
        assert_eq!(git.run(&["show", ":a.txt"], GIT_READ_TIMEOUT).unwrap().1, staged.as_bytes(), "{tag}");
    }
}

/// A filter takes of a file what it needs. All of the file is compared with what the user saw nevertheless.
#[test]
fn a_large_file_whose_filter_does_not_read_it_is_staged_only_as_it_was_seen() {
    let (scratch, git, seen) = unread_by_its_filter("unread");
    let staged = || git.run(&["show", ":a.txt"], GIT_READ_TIMEOUT).unwrap().1;
    put(&scratch, "a.txt", &"c".repeat(2_000_000));
    assert_eq!(git.stage("a.txt", seen.as_ref()), Err(GitError::Changed));
    assert_eq!(staged(), b"a\n");
    put(&scratch, "a.txt", &"b".repeat(2_000_000));
    git.stage("a.txt", seen.as_ref()).unwrap();
    assert_eq!(staged(), b"kept\n");
}

/// The contracts carry no path that is not UTF-8. That one is left out, and those after it are listed as they are.
#[test]
fn a_path_that_is_no_text_leaves_the_other_changes_as_they_are() {
    let (_scratch, git) = repository("no-text", &[("a.txt", "a\n"), ("b.txt", "b\n"), ("z.txt", "z\n")]);
    let blob = String::from_utf8(git.run(&["rev-parse", ":a.txt"], GIT_READ_TIMEOUT).unwrap().1).unwrap();
    // No file of that name can lie in a folder of a Mac; the index has one from another computer.
    let entry = [format!("100644 {}\ta", blob.trim()).as_bytes(), b"\xff.txt\0"].concat();
    let mut index = std::process::Command::new("git");
    let index = index.args(["update-index", "--add", "-z", "--index-info"]).current_dir(git.root.as_str());
    let mut index = index.stdin(std::process::Stdio::piped()).spawn().unwrap();
    std::io::Write::write_all(&mut index.stdin.take().unwrap(), &entry).unwrap();
    assert!(index.wait().unwrap().success());
    std::fs::write(Path::new(git.root.as_str()).join("b.txt"), "2\n").unwrap();
    std::fs::remove_file(Path::new(git.root.as_str()).join("z.txt")).unwrap();
    let changed = [("b.txt", GitChangeKind::Modified, 1, 1), ("z.txt", GitChangeKind::Deleted, 0, 1)];
    assert_eq!(listed(&git), changed.map(|(path, kind, added, deleted)| (path.to_owned(), kind, added, deleted)));
}

#[test]
fn changes_are_listed_shown_staged_and_reverted_one_file_at_a_time() {
    use GitChangeKind::{Added, Deleted, Modified};
    let files = [("src/lib.rs", "one\ntwo\nthree\n"), ("old.txt", "old\n"), ("报告 [1].md", "甲\n"), ("1.md", "x\n")];
    let (scratch, git) = repository("changes", &files);
    assert_eq!(listed(&git), []);

    put(&scratch, "src/lib.rs", "one\n2\nthree\nfour\n");
    put(&scratch, "报告 [1].md", "乙\n");
    put(&scratch, "new/file.txt", "a\nb");
    std::fs::remove_file(scratch.path().join("old.txt")).unwrap();
    let all = [
        ("new/file.txt", Added, 2, 0),
        ("old.txt", Deleted, 0, 1),
        ("src/lib.rs", Modified, 2, 1),
        ("报告 [1].md", Modified, 1, 1),
    ]
    .map(|(path, kind, added, deleted)| (path.to_owned(), kind, added, deleted));
    assert_eq!(listed(&git), all);

    let hunks = git.hunks("src/lib.rs").unwrap();
    assert_eq!(hunks.len(), 1);
    assert_eq!(hunks[0].header, "@@ -1,3 +1,4 @@");
    let lines: Vec<_> = hunks[0].lines.iter().map(|(kind, text)| (*kind, text.as_str())).collect();
    let expected = [
        (GitLineKind::Context, "one"),
        (GitLineKind::Removed, "two"),
        (GitLineKind::Added, "2"),
        (GitLineKind::Context, "three"),
        (GitLineKind::Added, "four"),
    ];
    assert_eq!(lines, expected);
    assert_eq!(git.hunks("new/file.txt").unwrap()[0].lines.len(), 2, "a new file is shown whole");
    assert_eq!(git.hunks("old.txt").unwrap()[0].lines, [(GitLineKind::Removed, String::from("old"))]);

    // `[1]` is a name here, not a pattern that would also reach `1.md`.
    act(&git, git_revert, "报告 [1].md").unwrap();
    assert_eq!(std::fs::read_to_string(scratch.path().join("报告 [1].md")).unwrap(), "甲\n");
    act(&git, WorkspaceGit::stage, "src/lib.rs").unwrap();
    act(&git, WorkspaceGit::stage, "old.txt").unwrap();
    assert_eq!(listed(&git), all[..1], "what is staged differs from the working tree no more");
    // Reverting puts back what was staged, not the last commit.
    put(&scratch, "src/lib.rs", "gone\n");
    act(&git, git_revert, "src/lib.rs").unwrap();
    assert_eq!(std::fs::read_to_string(scratch.path().join("src/lib.rs")).unwrap(), "one\n2\nthree\nfour\n");

    assert_eq!(act(&git, git_revert, "new/file.txt"), Err(GitError::Refused));
    assert!(scratch.path().join("new/file.txt").exists(), "reverting a new file never deletes it");
}

#[test]
fn what_was_saved_since_a_change_was_listed_is_neither_put_back_nor_staged() {
    let (scratch, git) = repository("since", &[("a.txt", "a\n"), ("gone.txt", "gone\n"), ("large.bin", "large\n")]);
    let read = |path: &str| std::fs::read_to_string(scratch.path().join(path)).unwrap();
    let seen = |path: &str| git.changes().unwrap().into_iter().find(|change| change.path == path).unwrap().seen;
    let staged = |path: &str| git.run(&["show", &format!(":{path}")], GIT_READ_TIMEOUT).unwrap().1;

    put(&scratch, "a.txt", "mine\n");
    let drawn = seen("a.txt");
    // As long as before.
    put(&scratch, "a.txt", "ours\n");
    assert_eq!(git_revert(&git, "a.txt", drawn.as_ref()), Err(GitError::Changed));
    assert_eq!(git.stage("a.txt", drawn.as_ref()), Err(GitError::Changed));
    assert_eq!((read("a.txt").as_str(), &*staged("a.txt")), ("ours\n", &b"a\n"[..]));
    // Written again as it was, it is what was seen.
    put(&scratch, "a.txt", "mine\n");
    git.stage("a.txt", drawn.as_ref()).unwrap();
    assert_eq!(&*staged("a.txt"), b"mine\n");

    // A file that was deleted when it was listed, and is there again or has a folder in its place.
    std::fs::remove_file(scratch.path().join("gone.txt")).unwrap();
    assert_eq!(seen("gone.txt"), None);
    put(&scratch, "gone.txt", "new\n");
    assert_eq!(git_revert(&git, "gone.txt", None), Err(GitError::Changed));
    std::fs::remove_file(scratch.path().join("gone.txt")).unwrap();
    put(&scratch, "gone.txt/kept", "kept\n");
    assert_eq!(git_revert(&git, "gone.txt", None), Err(GitError::Changed));
    assert_eq!(read("gone.txt/kept"), "kept\n");
    git.stage("gone.txt", None).unwrap();

    // One that is too large to be read for the list.
    let large = |last: u8| {
        let mut file = std::fs::File::create(scratch.path().join("large.bin")).unwrap();
        file.set_len(SEEN_BYTES + 1).unwrap();
        std::io::Write::write_all(&mut file, &[last]).unwrap();
    };
    large(1);
    let drawn = seen("large.bin");
    large(2);
    assert_eq!(git.stage("large.bin", drawn.as_ref()), Err(GitError::Changed));
    git_revert(&git, "large.bin", seen("large.bin").as_ref()).unwrap();
    assert_eq!(read("large.bin"), "large\n");
}

/// Git may be at work on a file for long, as the filters of a repository do what they like. Here they have another
/// program save it at that moment: that text is still there, and nothing says it was put back or staged.
#[test]
fn what_is_saved_while_git_works_on_a_file_stays() {
    let files = [("a.txt", "a\n"), ("gone.txt", "gone\n"), (".gitattributes", "*.txt filter=slow\n")];
    let (scratch, git) = repository("meanwhile", &files);
    let place = |path: &str| scratch.path().join(path);
    let read = |path: &str| std::fs::read_to_string(place(path)).unwrap();
    let seen = |path: &str| git.changes().unwrap().into_iter().find(|change| change.path == path).unwrap().seen;
    let saves = |kind: &str, path: &str| {
        let filter = format!("cat; echo theirs > {path}.new; mv {path}.new {path}");
        assert!(git.run(&["config", &format!("filter.slow.{kind}"), &filter], GIT_READ_TIMEOUT).unwrap().0.success());
    };
    put(&scratch, "a.txt", "mine\n");
    let drawn = seen("a.txt");
    saves("smudge", "a.txt");
    assert_eq!(git_revert(&git, "a.txt", drawn.as_ref()), Err(GitError::Changed));
    assert_eq!(read("a.txt"), "theirs\n");
    std::fs::remove_file(place("gone.txt")).unwrap();
    saves("smudge", "gone.txt");
    assert_eq!(git_revert(&git, "gone.txt", None), Err(GitError::Changed));
    assert_eq!(read("gone.txt"), "theirs\n");
    put(&scratch, "a.txt", "mine\n");
    saves("clean", "a.txt");
    assert_eq!(git.stage("a.txt", drawn.as_ref()), Err(GitError::Changed));
    assert_eq!(read("a.txt"), "theirs\n");
    let left: Vec<_> = std::fs::read_dir(scratch.path()).unwrap().map(|entry| entry.unwrap().file_name()).collect();
    assert!(!left.iter().any(|name| name.to_string_lossy().starts_with(".codepuppy")), "{left:?}");
}

/// What is put back is the file as git has it, and not only its text.
#[cfg(unix)]
#[test]
fn a_file_that_is_put_back_is_as_git_has_it() {
    use std::os::unix::fs::PermissionsExt;
    let files =
        [("run.sh", "one\n"), ("deep/er/gone.txt", "gone\n"), ("a.txt", "a\n"), (".gitattributes", "a.txt eol=crlf\n")];
    let (scratch, git) = repository("as-git-has-it", &files);
    let place = |path: &str| scratch.path().join(path);
    let runs = |path: &str, may: bool| {
        std::fs::set_permissions(place(path), PermissionsExt::from_mode(if may { 0o755 } else { 0o644 })).unwrap();
    };
    let is_run = |path: &str| std::fs::metadata(place(path)).unwrap().permissions().mode() & 0o111 != 0;
    runs("run.sh", true);
    act(&git, WorkspaceGit::stage, "run.sh").unwrap();
    runs("run.sh", false);
    runs("a.txt", true);
    put(&scratch, "a.txt", "mine\n");
    std::fs::remove_dir_all(place("deep")).unwrap();
    for path in ["run.sh", "a.txt", "deep/er/gone.txt"] {
        act(&git, git_revert, path).unwrap();
    }
    assert_eq!((is_run("run.sh"), is_run("a.txt")), (true, false));
    assert_eq!(std::fs::read(place("a.txt")).unwrap(), b"a\r\n");
    assert_eq!(std::fs::read(place("deep/er/gone.txt")).unwrap(), b"gone\n");
    assert_eq!(listed(&git), []);
}

#[test]
fn git_never_reaches_outside_the_workspace_or_into_its_own_storage() {
    let (scratch, git) = repository("contained", &[("inner/a.txt", "a\n"), ("b.txt", "b\n")]);
    // The workspace is a folder of the repository: the rest of the repository is not part of it.
    let inner = CanonicalDirectory::new(scratch.path().join("inner").to_str().unwrap()).unwrap();
    let inner = WorkspaceGit::new(inner).unwrap();
    put(&scratch, "inner/a.txt", "changed\n");
    put(&scratch, "b.txt", "changed\n");
    assert_eq!(listed(&inner), [(String::from("a.txt"), GitChangeKind::Modified, 1, 1)]);
    assert_eq!((git.prefix(), inner.prefix()), (Ok(String::new()), Ok(String::from("inner/"))));
    for path in ["../b.txt", "/etc/hosts", ".git/config", "sub/.GIT/config", "", "."] {
        for refused in [inner.stage(path, None), git_revert(&inner, path, None), inner.hunks(path).map(drop)] {
            assert_eq!(refused, Err(GitError::Outside), "{path}");
        }
    }
    assert_eq!(std::fs::read_to_string(scratch.path().join("b.txt")).unwrap(), "changed\n");
    assert_eq!(git.changes().unwrap().len(), 2);

    let plain = Scratch::new("no-repository");
    let outside = WorkspaceGit::new(root(&plain)).unwrap();
    assert_eq!(outside.changes(), Err(GitError::NoRepository));
    assert_eq!(outside.prefix(), Err(GitError::NoRepository));
}

/// Git says the same of a folder without a repository and of a repository it cannot read.
#[test]
fn a_repository_git_cannot_read_is_not_taken_for_none() {
    let (scratch, git) = repository("unread", &[("inner/a.txt", "a\n")]);
    put(&scratch, "inner/a.txt", "changed\n");
    let inner = WorkspaceGit::new(CanonicalDirectory::new(scratch.path().join("inner").to_str().unwrap()).unwrap());
    let inner = inner.unwrap();
    let says = || [git.changes().map(drop), inner.changes().map(drop), inner.prefix().map(drop)];
    assert_eq!(says(), [Ok(()); 3]);
    let storage = scratch.path().join(".git");
    let head = std::fs::read(storage.join("HEAD")).unwrap();
    std::fs::write(storage.join("HEAD"), "\0").unwrap();
    assert_eq!(says(), [Err(GitError::Refused); 3], "its head is broken");
    std::fs::write(storage.join("HEAD"), head).unwrap();
    assert_eq!(says(), [Ok(()); 3]);
    // A worktree whose repository went away.
    let away = scratch.path().join("away");
    std::fs::rename(&storage, &away).unwrap();
    std::fs::write(&storage, "gitdir: /nowhere/at/all\n").unwrap();
    assert_eq!(says(), [Err(GitError::Refused); 3], "what it belongs to is not there");
    std::fs::remove_file(&storage).unwrap();
    // Git keeps nothing in these.
    assert_eq!(says(), [Err(GitError::NoRepository); 3]);
    std::fs::create_dir(&storage).unwrap();
    assert_eq!(says(), [Err(GitError::NoRepository); 3]);
}

#[cfg(unix)]
#[test]
fn a_file_behind_a_link_out_of_the_workspace_is_neither_staged_nor_reverted() {
    let (scratch, git) = repository("linked", &[("folder/a.txt", "a\n")]);
    let away = Scratch::new("linked-away");
    put(&away, "a.txt", "theirs\n");
    std::fs::remove_dir_all(scratch.path().join("folder")).unwrap();
    std::os::unix::fs::symlink(away.path(), scratch.path().join("folder")).unwrap();
    assert_eq!(git.stage("folder/a.txt", None), Err(GitError::Outside));
    assert_eq!(git_revert(&git, "folder/a.txt", None), Err(GitError::Outside));
    assert_eq!(std::fs::read_to_string(away.path().join("a.txt")).unwrap(), "theirs\n");
}

#[test]
fn a_repository_cannot_make_the_desktop_run_its_commands_by_being_looked_at() {
    let (scratch, git) = repository("commands", &[("a.txt", "a\n"), (".gitattributes", "*.txt diff=evil\n")]);
    let mark = scratch.path().join(".git/ran");
    let command = format!("touch '{}'; cat", mark.display());
    for key in ["diff.external", "diff.evil.textconv", "diff.evil.command", "core.fsmonitor"] {
        assert!(git.run(&["config", key, &command], GIT_WRITE_TIMEOUT).unwrap().0.success());
    }
    put(&scratch, "a.txt", "b\n");
    assert_eq!(listed(&git).len(), 1);
    assert_eq!(git.hunks("a.txt").unwrap().len(), 1);
    assert!(!mark.exists());
}

#[test]
fn a_long_diff_is_cut_and_says_how_much_is_missing() {
    let mut diff = String::from("diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -0,0 +1,2005 @@\n");
    diff.extend((0..DIFF_LINES + 5).map(|_| "+line\n"));
    diff.push_str("\\ No newline at end of file\n");
    let hunks = parse_hunks(&diff);
    assert_eq!(hunks[0].lines.len(), DIFF_LINES);
    assert_eq!(hunks[1], GitHunk { header: String::from("… +5"), lines: Vec::new() });
    let wide = format!("@@ -1 +1 @@\n+{}\n", "宽".repeat(DIFF_LINE_CHARS + 1));
    assert_eq!(parse_hunks(&wide)[0].lines[0].1.chars().count(), DIFF_LINE_CHARS + 1);
}

/// A file the user may not read is there: it is neither gone nor broken.
#[cfg(unix)]
#[test]
fn a_file_closed_to_the_user_is_told_from_one_that_cannot_be_read() {
    use std::os::unix::fs::PermissionsExt;

    let scratch = Scratch::new("closed-files");
    let (folder, file) = (scratch.path().join("closed"), scratch.path().join("closed/note.md"));
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(&file, b"note").unwrap();
    let allow = |path: &Path, mode| std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    let reader = PlatformPreviewReader::default();
    let read = || reader.read_chunks(&grant(scratch.path(), &file));
    allow(&file, 0o000);
    assert_eq!(read(), Err(PreviewReadError::NoPermission));
    assert_eq!(read_named_file(&file, 9), Err(PreviewReadError::NoPermission));
    allow(&file, 0o600);
    allow(&folder, 0o000);
    let closed = (read(), read_folder(scratch.path(), 9, 9));
    allow(&folder, 0o700);
    assert_eq!(closed, (Err(PreviewReadError::NoPermission), Err(PreviewReadError::NoPermission)));
    assert_eq!(read().unwrap().concat(), b"note");
}

/// (d) Dangling symlink: place_below must resolve the symlink target (rejecting escapes, pointing inside for interior).
#[cfg(unix)]
#[test]
fn repro_d_dangling_symlink_place_resolves_target_and_blocks_escape() {
    let (scratch, outside) = (Scratch::new("dangling"), Scratch::new("dangling-outside"));
    std::os::unix::fs::symlink(outside.path().join("escape.txt"), scratch.path().join("escape.txt")).unwrap();
    std::os::unix::fs::symlink(scratch.path().join("sub/target.txt"), scratch.path().join("link.txt")).unwrap();
    assert_eq!(
        PlatformWorkspaceFs.place(&root(&scratch), "escape.txt"),
        Err(FileFailure::Outside),
        "dangling symlink outside workspace must be rejected"
    );
    assert_eq!(
        PlatformWorkspaceFs.place(&root(&scratch), "link.txt").as_deref(),
        Ok("sub/target.txt"),
        "dangling symlink inside workspace must resolve to its target"
    );
}

#[cfg(target_os = "macos")]
#[test]
fn copy_attributes_preserves_xattr_and_resource_fork_without_touching_data() {
    let scratch = Scratch::new("xattr-rsrc");
    let orig = scratch.path().join("orig.sh");
    let copy = scratch.path().join("copy.sh");
    std::fs::write(&orig, "old\n").unwrap();
    std::fs::write(&copy, "new\n").unwrap();
    assert!(
        std::process::Command::new("/usr/bin/xattr")
            .args(["-w", "user.codepuppy.test", "kept"])
            .arg(&orig)
            .status()
            .unwrap()
            .success()
    );
    std::fs::write(format!("{}/..namedfork/rsrc", orig.display()), b"rsrc-payload").unwrap();
    PlatformWorkspaceFs.copy_attributes(&orig, &copy);
    assert_eq!(std::fs::read_to_string(&copy).unwrap(), "new\n");
    let xval =
        std::process::Command::new("/usr/bin/xattr").args(["-p", "user.codepuppy.test"]).arg(&copy).output().unwrap();
    assert!(xval.status.success());
    assert_eq!(String::from_utf8_lossy(&xval.stdout).trim(), "kept");
    assert_eq!(std::fs::read(format!("{}/..namedfork/rsrc", copy.display())).unwrap(), b"rsrc-payload");
}

#[test]
fn repro_20000_untracked_files_budget_caps_opens_and_does_not_block_other_actions() {
    let (scratch, git) = repository("many-untracked", &[("kept.txt", "kept\n")]);
    let dir = scratch.path().join("u");
    std::fs::create_dir_all(&dir).unwrap();
    for i in 0..20_000usize {
        std::fs::write(dir.join(format!("f{i:05}.txt")), "x\n").unwrap();
    }
    let root_dir = root(&scratch);
    let (tx, rx) = std::sync::mpsc::channel::<Box<dyn FnOnce() + Send>>();
    let worker = std::thread::spawn(move || {
        while let Ok(job) = rx.recv() {
            job();
        }
    });
    let (started_tx, started_rx) = std::sync::mpsc::channel();
    let (res_tx, res_rx) = std::sync::mpsc::channel();
    let git_lane = git.clone();
    tx.send(Box::new(move || {
        started_tx.send(()).unwrap();
        TEST_SEEN_OPENS.with(|c| c.set(0));
        let listed = git_lane.changes().unwrap();
        let opens = TEST_SEEN_OPENS.with(std::cell::Cell::get);
        res_tx.send((listed, opens)).unwrap();
    }))
    .unwrap();
    started_rx.recv_timeout(Duration::from_secs(10)).expect("changes worker did not start");
    let queued_at = Instant::now();
    let (wait_tx, wait_rx) = std::sync::mpsc::channel();
    tx.send(Box::new(move || {
        let bytes = PlatformWorkspaceFs.read(&root_dir, "kept.txt").unwrap();
        wait_tx.send((bytes, queued_at.elapsed())).unwrap();
    }))
    .unwrap();
    drop(tx);
    let (listed, opens) = res_rx.recv_timeout(Duration::from_secs(30)).expect("changes timed out");
    let (kept_bytes, waited) = wait_rx.recv_timeout(Duration::from_secs(10)).expect("queued read timed out");
    worker.join().unwrap();
    assert_eq!(kept_bytes, b"kept\n");
    assert_eq!(listed.len(), 20_000, "no file may be missing from the changes list");
    assert!(
        opens <= SEEN_FILES,
        "20,000 untracked files must not open every file past budget: opens={opens}, other_file_action_waited_ms={}",
        waited.as_millis()
    );
    // An unread file beyond the budget keeps its name and its drawn-list stat_revision stamp: untouched can be staged,
    // externally modified after listing is rejected. Its lines were not counted, which is not to have none.
    let beyond = listed.iter().find(|c| c.path == "u/f19999.txt").unwrap();
    assert_eq!((beyond.kind, beyond.additions, beyond.deletions), (GitChangeKind::Added, None, 0));
    git.stage(&beyond.path, beyond.seen.as_ref()).unwrap();
    let changed_beyond = listed.iter().find(|c| c.path == "u/f19998.txt").unwrap();
    put(&scratch, &changed_beyond.path, "written-later\n");
    assert_eq!(git.stage(&changed_beyond.path, changed_beyond.seen.as_ref()), Err(GitError::Changed));

    // Once the byte budget (64 MiB) is exhausted, even 0-byte untracked files are never opened.
    let (scratch_b, git_b) = repository("byte-budget", &[("k.txt", "k\n")]);
    std::fs::write(scratch_b.path().join("00-fill.bin"), vec![b'B'; SEEN_BYTES as usize]).unwrap();
    for i in 0..50usize {
        std::fs::write(scratch_b.path().join(format!("z{i:02}.txt")), b"").unwrap();
    }
    TEST_SEEN_OPENS.with(|c| c.set(0));
    let listed_b = git_b.changes().unwrap();
    let opens_b = TEST_SEEN_OPENS.with(std::cell::Cell::get);
    assert_eq!(listed_b.len(), 51, "all 51 untracked files stay listed");
    assert_eq!(opens_b, 1, "nothing is opened once SEEN_BYTES is exhausted (not even 0-byte files)");
}

/// The same for every change of a long list: whatever its place is, what another program saved since the list was drawn
/// stays, and what nobody touched can be put back.
#[test]
fn what_was_saved_since_a_long_list_was_drawn_stays_whatever_its_place_in_the_list_is() {
    let names: Vec<String> = (0..SEEN_FILES + 3).map(|at| format!("f{at:03}.txt")).collect();
    let files: Vec<(&str, &str)> = names.iter().map(|name| (name.as_str(), "staged\n")).collect();
    let (scratch, git) = repository("long-list", &files);
    for name in &names {
        put(&scratch, name, "mine\n");
    }
    let listed = git.changes().unwrap();
    assert_eq!(listed.len(), names.len());
    let read = |path: &str| std::fs::read_to_string(scratch.path().join(path)).unwrap();
    let staged = |path: &str| git.run(&["show", &format!(":{path}")], GIT_READ_TIMEOUT).unwrap().1;
    // Check 1-based files 1, 256 (last inside open budget), 257 (first past budget), 258 (untouched), and 259 (last).
    let [first, f256, f257, untouched, f259] =
        [0, SEEN_FILES - 1, SEEN_FILES, SEEN_FILES + 1, SEEN_FILES + 2].map(|at| &listed[at]);
    let after = [first, f256, f257, f259].map(|change| {
        put(&scratch, &change.path, "theirs\n");
        (git_revert(&git, &change.path, change.seen.as_ref()), read(&change.path))
    });
    let stays = || (Err(GitError::Changed), String::from("theirs\n"));
    assert_eq!(after, [stays(), stays(), stays(), stays()], "files 1, 256, 257, and 259 of {}", listed.len());
    for change in [f256, f257, f259] {
        assert_eq!(git.stage(&change.path, change.seen.as_ref()), Err(GitError::Changed));
        assert_eq!(&*staged(&change.path), b"staged\n", "git index retains staged version of {}", change.path);
    }
    git_revert(&git, &untouched.path, untouched.seen.as_ref()).unwrap();
    assert_eq!(read(&untouched.path), "staged\n");
}

/// A file beyond the byte budget (`SEEN_BYTES`) is never opened during listing yet still carries its drawn-list
/// `stat_revision` stamp, so neither `revert` nor `stage` silently overwrites/stages what another program wrote since.
#[test]
fn what_was_saved_after_byte_budget_exhausted_stays_on_revert_and_stage() {
    let (scratch, git) = repository(
        "byte-budget-conflict",
        &[("00-fill.bin", "init\n"), ("z-changed.txt", "staged\n"), ("z-untouched.txt", "staged\n")],
    );
    std::fs::write(scratch.path().join("00-fill.bin"), vec![b'F'; SEEN_BYTES as usize]).unwrap();
    put(&scratch, "z-changed.txt", "mine\n");
    put(&scratch, "z-untouched.txt", "mine\n");
    put(&scratch, "u-changed.txt", "new-mine\n");
    put(&scratch, "u-untouched.txt", "new-ok\n");

    TEST_SEEN_OPENS.with(|c| c.set(0));
    let listed = git.changes().unwrap();
    let opens = TEST_SEEN_OPENS.with(std::cell::Cell::get);
    assert_eq!(opens, 1, "only the first file exhausting SEEN_BYTES may be opened");
    let find = |path: &str| listed.iter().find(|c| c.path == path).unwrap().clone();
    let (z_changed, z_untouched) = (find("z-changed.txt"), find("z-untouched.txt"));
    let (u_changed, u_untouched) = (find("u-changed.txt"), find("u-untouched.txt"));

    put(&scratch, "z-changed.txt", "theirs-after-bytes\n");
    put(&scratch, "u-changed.txt", "theirs-untracked-after-bytes\n");
    assert_eq!(
        git_revert(&git, &z_changed.path, z_changed.seen.as_ref()),
        Err(GitError::Changed),
        "revert after byte budget must reject external write"
    );
    assert_eq!(std::fs::read_to_string(scratch.path().join("z-changed.txt")).unwrap(), "theirs-after-bytes\n");
    assert_eq!(
        git.stage(&z_changed.path, z_changed.seen.as_ref()),
        Err(GitError::Changed),
        "stage of tracked file after byte budget must reject external write"
    );
    assert_eq!(
        git.stage(&u_changed.path, u_changed.seen.as_ref()),
        Err(GitError::Changed),
        "stage of untracked file after byte budget must reject external write"
    );
    assert_eq!(
        std::fs::read_to_string(scratch.path().join("u-changed.txt")).unwrap(),
        "theirs-untracked-after-bytes\n"
    );
    assert_eq!(git.run(&["show", ":z-changed.txt"], GIT_READ_TIMEOUT).unwrap().1, b"staged\n");
    assert!(git.run(&["ls-files", "--", "u-changed.txt"], GIT_READ_TIMEOUT).unwrap().1.is_empty());

    git_revert(&git, &z_untouched.path, z_untouched.seen.as_ref()).unwrap();
    assert_eq!(std::fs::read_to_string(scratch.path().join("z-untouched.txt")).unwrap(), "staged\n");
    git.stage(&u_untouched.path, u_untouched.seen.as_ref()).unwrap();
}

/// On files beyond the 256-file open budget (file 257 and 259), a same-length in-place overwrite —
/// including one that restores the previous `mtime` (`cp -p`, `rsync -t`, `touch -r`) — is detected
/// via `ctime` so neither `revert` nor `stage` loses the external bytes.
#[cfg(unix)]
#[test]
fn stamped_same_length_and_mtime_restored_edits_stay_on_revert_and_stage() {
    use std::io::Write;

    let names: Vec<String> = (0..SEEN_FILES + 3).map(|at| format!("f{at:03}.txt")).collect();
    let files: Vec<(&str, &str)> = names.iter().map(|name| (name.as_str(), "staged\n")).collect();
    let (scratch, git) = repository("same-len-ctime", &files);
    for name in &names {
        put(&scratch, name, "mine01\n");
    }
    let listed = git.changes().unwrap();
    assert_eq!(listed.len(), SEEN_FILES + 3);
    let read = |path: &str| std::fs::read_to_string(scratch.path().join(path)).unwrap();
    let staged = |path: &str| git.run(&["show", &format!(":{path}")], GIT_READ_TIMEOUT).unwrap().1;

    // 1-based file 257 (index 256, first beyond open budget): same length (7 B), normal mtime advance.
    let f257 = &listed[SEEN_FILES];
    let p257 = scratch.path().join(&f257.path);
    std::thread::sleep(Duration::from_millis(5));
    let mut file257 = std::fs::OpenOptions::new().write(true).open(&p257).unwrap();
    file257.write_all(b"same02\n").unwrap();
    drop(file257);
    assert_eq!(git_revert(&git, &f257.path, f257.seen.as_ref()), Err(GitError::Changed));
    assert_eq!(git.stage(&f257.path, f257.seen.as_ref()), Err(GitError::Changed));
    assert_eq!(read(&f257.path), "same02\n");
    assert_eq!(&*staged(&f257.path), b"staged\n");

    // 1-based file 259 (index 258, last): same length (7 B) AND mtime explicitly restored to original.
    let f259 = &listed[SEEN_FILES + 2];
    let p259 = scratch.path().join(&f259.path);
    let orig_mtime = std::fs::symlink_metadata(&p259).unwrap().modified().unwrap();
    std::thread::sleep(Duration::from_millis(5));
    let mut file259 = std::fs::OpenOptions::new().write(true).open(&p259).unwrap();
    file259.write_all(b"back03\n").unwrap();
    file259.sync_all().unwrap();
    file259.set_modified(orig_mtime).unwrap();
    drop(file259);
    assert_eq!(std::fs::symlink_metadata(&p259).unwrap().modified().unwrap(), orig_mtime);
    assert_eq!(
        git_revert(&git, &f259.path, f259.seen.as_ref()),
        Err(GitError::Changed),
        "revert must reject same-length overwrite with restored mtime via ctime"
    );
    assert_eq!(
        git.stage(&f259.path, f259.seen.as_ref()),
        Err(GitError::Changed),
        "stage must reject same-length overwrite with restored mtime via ctime"
    );
    assert_eq!(read(&f259.path), "back03\n");
    assert_eq!(&*staged(&f259.path), b"staged\n");
}

/// Codex Finding 4: when another writer modifies the file between `stage`'s check and git reading it,
/// `stage` returns `Err(GitError::Changed)` AND the unseen content must NEVER enter `.git/index`
/// (`git show :file` stays as before), while another process's index changes to other paths stay intact.
#[test]
fn repro_codex_4_stage_conflict_never_puts_unseen_content_into_git_index() {
    let files = [("a.txt", "staged-a\n"), ("other.txt", "staged-other\n"), (".gitattributes", "a.txt filter=race\n")];
    let (scratch, git) = repository("codex-4-stage-index", &files);
    put(&scratch, "a.txt", "seen-a\n");
    put(&scratch, "other.txt", "next-other\n");
    let listed = git.changes().unwrap();
    let seen_a = listed.iter().find(|c| c.path == "a.txt").unwrap().seen.clone();
    let seen_other = listed.iter().find(|c| c.path == "other.txt").unwrap().seen.clone();

    // Another caller stages `other.txt` into the index first; that index update must survive.
    git.stage("other.txt", seen_other.as_ref()).unwrap();
    let index_bytes = |path: &str| git.run(&["show", &format!(":{path}")], GIT_READ_TIMEOUT).unwrap().1;
    assert_eq!(index_bytes("other.txt"), b"next-other\n");

    // Editor overwrites `a.txt` with `unseen-b\n` while git's clean filter runs on `a.txt`.
    let filter = "printf 'unseen-b\\n' > a.txt.tmp && mv a.txt.tmp a.txt && cat a.txt";
    assert!(git.run(&["config", "filter.race.clean", filter], GIT_READ_TIMEOUT).unwrap().0.success());

    assert_eq!(git.stage("a.txt", seen_a.as_ref()), Err(GitError::Changed));
    assert_eq!(std::fs::read_to_string(scratch.path().join("a.txt")).unwrap(), "unseen-b\n");
    assert_eq!(
        index_bytes("a.txt"),
        b"staged-a\n",
        "unseen content must never enter .git/index when stage reports Changed"
    );
    assert_eq!(index_bytes("other.txt"), b"next-other\n", "other index changes must stay");

    // Once the user refreshes and sees `unseen-b\n` (with normal clean filter), staging stages `unseen-b\n`
    // for that path only while `other.txt` stays as staged.
    assert!(git.run(&["config", "filter.race.clean", "cat"], GIT_READ_TIMEOUT).unwrap().0.success());
    let seen_b = git.changes().unwrap().into_iter().find(|c| c.path == "a.txt").unwrap().seen;
    git.stage("a.txt", seen_b.as_ref()).unwrap();
    assert_eq!(index_bytes("a.txt"), b"unseen-b\n");
    assert_eq!(index_bytes("other.txt"), b"next-other\n");

    // Also verify staging inside a subdirectory workspace (`prefix == "sub/"`) updates `:sub/sub.txt`.
    put(&scratch, "sub/sub.txt", "sub-seen\n");
    let sub_root = CanonicalDirectory::new(scratch.path().join("sub").to_str().unwrap()).unwrap();
    let sub_git = WorkspaceGit::new(sub_root).unwrap();
    let sub_seen = sub_git.changes().unwrap().into_iter().find(|c| c.path == "sub.txt").unwrap().seen;
    sub_git.stage("sub.txt", sub_seen.as_ref()).unwrap();
    assert_eq!(index_bytes("sub/sub.txt"), b"sub-seen\n");
}

/// With `core.fileMode=false`, Git ignores the working-tree executable bit and keeps the existing index mode;
/// `stage` must do the same so `git diff --cached --summary` stays empty.
#[cfg(unix)]
#[test]
fn repro_gap_2_stage_respects_core_filemode_false() {
    use std::os::unix::fs::PermissionsExt;

    let (scratch, git) = repository("core-filemode-false", &[("plain.sh", "one\n"), ("exec.sh", "exec1\n")]);
    let set_mode = |path: &str, mode: u32| {
        std::fs::set_permissions(scratch.path().join(path), PermissionsExt::from_mode(mode)).unwrap();
    };
    // Commit `exec.sh` as 100755 while fileMode is still enabled, then turn `core.fileMode` off.
    set_mode("exec.sh", 0o755);
    assert!(git.run(&["add", "exec.sh"], GIT_READ_TIMEOUT).unwrap().0.success());
    assert!(
        git.run(&["-c", "user.name=T", "-c", "user.email=t@e", "commit", "-qm", "exec"], GIT_READ_TIMEOUT)
            .unwrap()
            .0
            .success()
    );
    assert!(git.run(&["config", "core.fileMode", "false"], GIT_READ_TIMEOUT).unwrap().0.success());

    // Flip executable bits on disk AND edit content so both files are staged with `core.fileMode=false`.
    set_mode("plain.sh", 0o755);
    put(&scratch, "plain.sh", "two\n");
    set_mode("exec.sh", 0o644);
    put(&scratch, "exec.sh", "exec2\n");

    let listed = git.changes().unwrap();
    let seen = |path: &str| listed.iter().find(|c| c.path == path).unwrap().seen.clone();
    git.stage("plain.sh", seen("plain.sh").as_ref()).unwrap();
    git.stage("exec.sh", seen("exec.sh").as_ref()).unwrap();

    let summary = git.run(&["diff", "--cached", "--summary"], GIT_READ_TIMEOUT).unwrap().1;
    assert_eq!(String::from_utf8_lossy(&summary), "", "with core.fileMode=false, stage must keep existing index modes");
    assert_eq!(git.run(&["show", ":plain.sh"], GIT_READ_TIMEOUT).unwrap().1, b"two\n");
    assert_eq!(git.run(&["show", ":exec.sh"], GIT_READ_TIMEOUT).unwrap().1, b"exec2\n");
}

#[cfg(unix)]
#[test]
fn planned_path_resolves_symlinks_preserves_new_plain_leaves_and_refuses_relative_or_parent_hops_in_missing_tail() {
    let (scratch, target) = (Scratch::new("planned-src"), Scratch::new("planned-dst"));
    let real_dst = std::fs::canonicalize(target.path()).unwrap().to_str().unwrap().to_owned();
    let real_src = std::fs::canonicalize(scratch.path()).unwrap().to_str().unwrap().to_owned();
    std::fs::write(target.path().join("known.txt"), b"ok").unwrap();
    std::os::unix::fs::symlink(target.path(), scratch.path().join("way")).unwrap();

    assert_eq!(planned_path("relative/a.txt"), None);
    assert_eq!(
        planned_path(&format!("{real_src}/way/known.txt")).as_deref(),
        Some(format!("{real_dst}/known.txt").as_str())
    );
    assert_eq!(
        planned_path(&format!("{real_src}/way/new/deep.txt")).as_deref(),
        Some(format!("{real_dst}/new/deep.txt").as_str())
    );
    assert_eq!(planned_path(&format!("{real_src}/missing/../escape.txt")), None);
}

#[test]
fn submodule_stage_and_revert_compare_the_shown_commit_and_keep_what_is_not_committed_in_it() {
    let (scratch, git) = repository("submodule-version", &[("root.txt", "root\n")]);
    let sub_dir = scratch.path().join("sub");
    std::fs::create_dir_all(&sub_dir).unwrap();
    let sub_root = CanonicalDirectory::new(sub_dir.to_str().unwrap()).unwrap();
    let sub_git = WorkspaceGit::new(sub_root).unwrap();
    let commit_sub = |body: &str, msg: &str| -> String {
        std::fs::write(sub_dir.join("lib.txt"), body).unwrap();
        assert!(sub_git.run(&["add", "lib.txt"], GIT_READ_TIMEOUT).unwrap().0.success());
        assert!(
            sub_git
                .run(
                    &["-c", "user.name=T", "-c", "user.email=t@e", "-c", "commit.gpgSign=false", "commit", "-qm", msg],
                    GIT_READ_TIMEOUT,
                )
                .unwrap()
                .0
                .success()
        );
        parse_git_oid(&sub_git.read(&["rev-parse", "HEAD"]).unwrap()).unwrap()
    };
    assert!(sub_git.run(&["init", "-q"], GIT_READ_TIMEOUT).unwrap().0.success());
    let c0 = commit_sub("v0\n", "c0");
    assert!(git.run(&["add", "sub"], GIT_READ_TIMEOUT).unwrap().0.success());
    assert!(
        git.run(
            &["-c", "user.name=T", "-c", "user.email=t@e", "-c", "commit.gpgSign=false", "commit", "-qm", "add-sub"],
            GIT_READ_TIMEOUT,
        )
        .unwrap()
        .0
        .success()
    );

    // Submodule moves to C1 and is listed; before stage/revert it moves again to C2.
    let c1 = commit_sub("v1\n", "c1");
    let seen_c1 = git.changes().unwrap().into_iter().find(|c| c.path == "sub").unwrap().seen;
    let c2 = commit_sub("v2\n", "c2");
    let head = || parse_git_oid(&sub_git.read(&["rev-parse", "HEAD"]).unwrap()).unwrap();
    let staged_sub = || {
        let line = git.read(&["ls-files", "-s", "--", "sub"]).unwrap();
        parse_git_oid(line[7..].split(|b| *b == b' ' || *b == b'\t').next().unwrap()).unwrap()
    };
    assert_eq!(
        (git_revert(&git, "sub", seen_c1.as_ref()), git.stage("sub", seen_c1.as_ref())),
        (Err(GitError::Changed), Err(GitError::Changed)),
    );
    assert_eq!((head().as_str(), staged_sub().as_str()), (c2.as_str(), c0.as_str()));

    // Once C2 itself is shown, put back restores the submodule to staged C0; staging shown C1 stages C1.
    let seen_c2 = git.changes().unwrap().into_iter().find(|c| c.path == "sub").unwrap().seen;
    git_revert(&git, "sub", seen_c2.as_ref()).unwrap();
    assert_eq!(head(), c0);
    assert!(sub_git.run(&["checkout", "-q", "--detach", &c1], GIT_READ_TIMEOUT).unwrap().0.success());
    let seen_c1_again = git.changes().unwrap().into_iter().find(|c| c.path == "sub").unwrap().seen;
    git.stage("sub", seen_c1_again.as_ref()).unwrap();
    assert_eq!(staged_sub(), c1);

    // What is not committed in it is shown nowhere: put back leaves it as it is and says so. Its commit can be staged
    // all the same, and a file git does not know is in nobody's way.
    let shown = || git.changes().unwrap().into_iter().find(|c| c.path == "sub").unwrap().seen;
    assert!(sub_git.run(&["checkout", "-q", "--detach", &c2], GIT_READ_TIMEOUT).unwrap().0.success());
    std::fs::write(sub_dir.join("lib.txt"), "dirty\n").unwrap();
    assert_eq!(git_revert(&git, "sub", shown().as_ref()), Err(GitError::Refused));
    assert_eq!(
        (std::fs::read_to_string(sub_dir.join("lib.txt")).unwrap().as_str(), head(), staged_sub()),
        ("dirty\n", c2.clone(), c1.clone()),
    );
    assert_eq!((git.stage("sub", shown().as_ref()), staged_sub()), (Ok(()), c2.clone()));
    std::fs::write(sub_dir.join("lib.txt"), "v2\n").unwrap();
    std::fs::write(sub_dir.join("build.log"), "built\n").unwrap();
    assert!(sub_git.run(&["checkout", "-q", "--detach", &c1], GIT_READ_TIMEOUT).unwrap().0.success());
    assert_eq!((git_revert(&git, "sub", shown().as_ref()), head()), (Ok(()), c2));
    assert_eq!(std::fs::read_to_string(sub_dir.join("build.log")).unwrap(), "built\n");

    // The staged commit has files where the user keeps their own by now, which the shown one ignores: put back leaves
    // all of it as it is and says so, and goes on once they are out of the way.
    let commit_all = |message: &str| {
        let identity = ["-c", "user.name=T", "-c", "user.email=t@e", "-c", "commit.gpgSign=false"];
        for args in [&["add", "-A"][..], &[&identity[..], &["commit", "-qm", message]].concat()] {
            assert!(sub_git.run(args, GIT_WRITE_TIMEOUT).unwrap().0.success(), "{args:?}");
        }
        head()
    };
    std::fs::write(sub_dir.join("local.env"), "example\n").unwrap();
    std::fs::write(sub_dir.join("cache"), "one file\n").unwrap();
    let tracked = commit_all("with an example");
    assert_eq!(git.stage("sub", shown().as_ref()), Ok(()));
    std::fs::remove_file(sub_dir.join("local.env")).unwrap();
    std::fs::remove_file(sub_dir.join("cache")).unwrap();
    std::fs::write(sub_dir.join(".gitignore"), "local.env\ncache\n").unwrap();
    let ignoring = commit_all("the example is gone");
    let own = [sub_dir.join("local.env"), sub_dir.join("cache/kept.txt")];
    for place in &own {
        std::fs::create_dir_all(place.parent().unwrap()).unwrap();
        std::fs::write(place, "the user's\n").unwrap();
        let refused = git_revert(&git, "sub", shown().as_ref());
        let kept = std::fs::read_to_string(place).ok();
        assert_eq!(
            (refused, head(), kept.as_deref()),
            (Err(GitError::Refused), ignoring.clone(), Some("the user's\n"))
        );
        std::fs::remove_file(place).unwrap();
    }
    std::fs::remove_dir(sub_dir.join("cache")).unwrap();
    assert_eq!((git_revert(&git, "sub", shown().as_ref()), head()), (Ok(()), tracked));

    // One that is gone comes back as git keeps it, and so does one a file has taken the place of.
    std::fs::rename(&sub_dir, scratch.path().join("away")).unwrap();
    assert_eq!((git_revert(&git, "sub", None), sub_dir.is_dir()), (Ok(()), true));
    std::fs::remove_dir(&sub_dir).unwrap();
    std::fs::write(&sub_dir, "a file").unwrap();
    assert_eq!((git_revert(&git, "sub", shown().as_ref()), sub_dir.is_dir()), (Ok(()), true));
}

#[test]
fn beyond_budget_files_without_ctime_refuse_stage_and_revert_instead_of_losing_same_mtime_edits() {
    use std::io::Write;

    crate::fs_identity::without_ctime_in_tests(|| {
        let names: Vec<String> = (0..SEEN_FILES + 2).map(|at| format!("f{at:03}.txt")).collect();
        let files: Vec<(&str, &str)> = names.iter().map(|name| (name.as_str(), "staged\n")).collect();
        let (scratch, git) = repository("no-ctime-budget", &files);
        for name in &names {
            put(&scratch, name, "abc\n");
        }
        let listed = git.changes().unwrap();
        let (within, beyond_revert, beyond_stage) = (&listed[0], &listed[SEEN_FILES], &listed[SEEN_FILES + 1]);

        // Within the reading budget, bytes were hashed so same-length restored-mtime edit is detected as Changed,
        // and an untouched file within budget still reverts and stages normally.
        git_revert(&git, &within.path, within.seen.as_ref()).unwrap();
        assert_eq!(std::fs::read_to_string(scratch.path().join(&within.path)).unwrap(), "staged\n");

        // Beyond the reading budget without ctime (Windows), overwriting "abc\n" -> "xyz\n" with restored mtime
        // cannot be compared against listing time: neither revert nor stage may touch or stage "xyz\n".
        for change in [beyond_revert, beyond_stage] {
            let p = scratch.path().join(&change.path);
            let orig_mtime = std::fs::symlink_metadata(&p).unwrap().modified().unwrap();
            let mut f = std::fs::OpenOptions::new().write(true).open(&p).unwrap();
            f.write_all(b"xyz\n").unwrap();
            f.sync_all().unwrap();
            f.set_modified(orig_mtime).unwrap();
        }
        let r_revert = git_revert(&git, &beyond_revert.path, beyond_revert.seen.as_ref());
        let r_stage = git.stage(&beyond_stage.path, beyond_stage.seen.as_ref());
        let disk_revert = std::fs::read_to_string(scratch.path().join(&beyond_revert.path)).unwrap();
        let staged_bytes = git.run(&["show", &format!(":{}", beyond_stage.path)], GIT_READ_TIMEOUT).unwrap().1;
        assert_eq!(
            (r_revert, disk_revert.as_str(), r_stage, &*staged_bytes),
            (Err(GitError::Refused), "xyz\n", Err(GitError::Refused), &b"staged\n"[..]),
        );
    });

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let (scratch, git) = repository("unreadable-seen", &[("tracked.txt", "staged\n")]);
        put(&scratch, "unreadable.txt", "mine\n");
        let p = scratch.path().join("unreadable.txt");
        std::fs::set_permissions(&p, PermissionsExt::from_mode(0o000)).unwrap();
        let seen = git.changes().unwrap().into_iter().find(|c| c.path == "unreadable.txt").unwrap().seen;
        std::fs::set_permissions(&p, PermissionsExt::from_mode(0o644)).unwrap();
        assert_eq!(
            (git_revert(&git, "unreadable.txt", seen.as_ref()), git.stage("unreadable.txt", seen.as_ref())),
            (Err(GitError::Refused), Err(GitError::Refused)),
        );
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "mine\n");
    }
}
