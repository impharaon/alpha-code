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
    changes.map(|change| (change.path, change.kind, change.additions, change.deletions)).collect()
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
    act(&git, WorkspaceGit::revert, "报告 [1].md").unwrap();
    assert_eq!(std::fs::read_to_string(scratch.path().join("报告 [1].md")).unwrap(), "甲\n");
    act(&git, WorkspaceGit::stage, "src/lib.rs").unwrap();
    act(&git, WorkspaceGit::stage, "old.txt").unwrap();
    assert_eq!(listed(&git), all[..1], "what is staged differs from the working tree no more");
    // Reverting puts back what was staged, not the last commit.
    put(&scratch, "src/lib.rs", "gone\n");
    act(&git, WorkspaceGit::revert, "src/lib.rs").unwrap();
    assert_eq!(std::fs::read_to_string(scratch.path().join("src/lib.rs")).unwrap(), "one\n2\nthree\nfour\n");

    assert_eq!(act(&git, WorkspaceGit::revert, "new/file.txt"), Err(GitError::Refused));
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
    assert_eq!(git.revert("a.txt", drawn.as_ref()), Err(GitError::Changed));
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
    assert_eq!(git.revert("gone.txt", None), Err(GitError::Changed));
    std::fs::remove_file(scratch.path().join("gone.txt")).unwrap();
    put(&scratch, "gone.txt/kept", "kept\n");
    assert_eq!(git.revert("gone.txt", None), Err(GitError::Changed));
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
    git.revert("large.bin", seen("large.bin").as_ref()).unwrap();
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
    assert_eq!(git.revert("a.txt", drawn.as_ref()), Err(GitError::Changed));
    assert_eq!(read("a.txt"), "theirs\n");
    std::fs::remove_file(place("gone.txt")).unwrap();
    saves("smudge", "gone.txt");
    assert_eq!(git.revert("gone.txt", None), Err(GitError::Changed));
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
        act(&git, WorkspaceGit::revert, path).unwrap();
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
        for refused in [inner.stage(path, None), inner.revert(path, None), inner.hunks(path).map(drop)] {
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

#[cfg(unix)]
#[test]
fn a_file_behind_a_link_out_of_the_workspace_is_neither_staged_nor_reverted() {
    let (scratch, git) = repository("linked", &[("folder/a.txt", "a\n")]);
    let away = Scratch::new("linked-away");
    put(&away, "a.txt", "theirs\n");
    std::fs::remove_dir_all(scratch.path().join("folder")).unwrap();
    std::os::unix::fs::symlink(away.path(), scratch.path().join("folder")).unwrap();
    assert_eq!(git.stage("folder/a.txt", None), Err(GitError::Outside));
    assert_eq!(git.revert("folder/a.txt", None), Err(GitError::Outside));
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

#[cfg(target_os = "macos")]
struct ExfatVolume {
    scratch: Scratch,
    dmg: PathBuf,
    mount: PathBuf,
}

#[cfg(target_os = "macos")]
impl ExfatVolume {
    fn new(tag: &str) -> Self {
        let scratch = Scratch::new(tag);
        let mount = scratch.path().join("mnt");
        let dmg = scratch.path().join("disk.dmg");
        std::fs::create_dir_all(&mount).unwrap();
        let created = std::process::Command::new("/usr/bin/hdiutil")
            .args(["create", "-quiet", "-size", "8m", "-fs", "ExFAT", "-volname", "CPGITEXFAT", "-ov"])
            .arg(&dmg)
            .status()
            .unwrap();
        assert!(created.success(), "hdiutil create exfat failed");
        let attached = std::process::Command::new("/usr/bin/hdiutil")
            .args(["attach", "-quiet", "-nobrowse", "-noautoopen", "-mountpoint"])
            .arg(&mount)
            .arg(&dmg)
            .status()
            .unwrap();
        assert!(attached.success(), "hdiutil attach exfat failed");
        Self { scratch, dmg, mount }
    }
}

#[cfg(target_os = "macos")]
impl Drop for ExfatVolume {
    fn drop(&mut self) {
        for force in [false, true] {
            let mut cmd = std::process::Command::new("/usr/bin/hdiutil");
            cmd.args(["detach", "-quiet"]);
            if force {
                cmd.arg("-force");
            }
            if cmd.arg(&self.mount).status().is_ok_and(|s| s.success()) {
                break;
            }
        }
        let _ = std::fs::remove_file(&self.dmg);
        let _ = &self.scratch;
    }
}

/// (b) On a real exFAT volume where exchange returns ENOTSUP, `git revert` must not fall back to `git checkout`
/// and overwrite a write that arrives while git is running.
#[cfg(target_os = "macos")]
#[test]
fn repro_b_git_revert_on_real_exfat_does_not_run_blind_checkout() {
    let volume = ExfatVolume::new("git-repro-b");
    let repo_dir = volume.mount.join("repo");
    std::fs::create_dir_all(&repo_dir).unwrap();
    std::fs::write(repo_dir.join("a.txt"), "staged\n").unwrap();
    std::fs::write(repo_dir.join(".gitattributes"), "*.txt filter=slow\n").unwrap();
    let git = WorkspaceGit::new(CanonicalDirectory::new(repo_dir.to_str().unwrap()).unwrap()).unwrap();
    let identity = ["-c", "user.name=Test", "-c", "user.email=test@example.invalid", "-c", "commit.gpgSign=false"];
    for args in [&["init", "-q"][..], &["add", "-A"], &[&identity[..], &["commit", "-qm", "first"]].concat()] {
        assert!(git.run(args, GIT_WRITE_TIMEOUT).unwrap().0.success(), "{args:?}");
    }
    std::fs::write(repo_dir.join("a.txt"), "mine\n").unwrap();
    let seen = git.changes().unwrap().into_iter().find(|c| c.path == "a.txt").unwrap().seen;
    // First filter run (cat-file) leaves a.txt alone; a second run (only happens if put_back falls back to checkout!)
    // writes "theirs\n" right while checkout runs.
    let marker = volume.scratch.path().join("filter-calls");
    let filter =
        format!("if [ -f '{m}' ]; then printf 'theirs\\n' > a.txt; else touch '{m}'; fi; cat", m = marker.display());
    assert!(git.run(&["config", "filter.slow.smudge", &filter], GIT_READ_TIMEOUT).unwrap().0.success());
    let result = git.revert("a.txt", seen.as_ref());
    // If put_back fell back to `git checkout`, the filter ran twice and checkout overwrote "theirs\n" with "staged\n"!
    assert_eq!(result, Ok(()), "single cat-file pass should commit without running git checkout");
    assert_eq!(std::fs::read_to_string(repo_dir.join("a.txt")).unwrap(), "staged\n");
    // Now verify that when a concurrent writer DOES modify a.txt during the first (and only) cat-file pass on exFAT,
    // it is NOT overwritten!
    std::fs::write(repo_dir.join("a.txt"), "mine2\n").unwrap();
    let seen2 = git.changes().unwrap().into_iter().find(|c| c.path == "a.txt").unwrap().seen;
    let overwrite_during_cat = "printf 'theirs-exfat\\n' > a.txt; cat";
    assert!(git.run(&["config", "filter.slow.smudge", overwrite_during_cat], GIT_READ_TIMEOUT).unwrap().0.success());
    assert_eq!(git.revert("a.txt", seen2.as_ref()), Err(GitError::Changed));
    assert_eq!(std::fs::read_to_string(repo_dir.join("a.txt")).unwrap(), "theirs-exfat\n");
}

/// (b2) Second part of (b) for git revert on exFAT: even if fallback runs `checkout`, a concurrent writer
/// between `is_as_seen` and `checkout` is overwritten today.
#[cfg(target_os = "macos")]
#[test]
fn repro_b_git_revert_on_real_exfat_loses_write_during_checkout_fallback() {
    let volume = ExfatVolume::new("git-repro-b2");
    let repo_dir = volume.mount.join("repo");
    std::fs::create_dir_all(&repo_dir).unwrap();
    std::fs::write(repo_dir.join("a.txt"), "staged\n").unwrap();
    std::fs::write(repo_dir.join(".gitattributes"), "*.txt filter=slow\n").unwrap();
    let git = WorkspaceGit::new(CanonicalDirectory::new(repo_dir.to_str().unwrap()).unwrap()).unwrap();
    let identity = ["-c", "user.name=Test", "-c", "user.email=test@example.invalid", "-c", "commit.gpgSign=false"];
    for args in [&["init", "-q"][..], &["add", "-A"], &[&identity[..], &["commit", "-qm", "first"]].concat()] {
        assert!(git.run(args, GIT_WRITE_TIMEOUT).unwrap().0.success(), "{args:?}");
    }
    std::fs::write(repo_dir.join("a.txt"), "mine\n").unwrap();
    let seen = git.changes().unwrap().into_iter().find(|c| c.path == "a.txt").unwrap().seen;
    let count = volume.scratch.path().join("count");
    let filter = format!(
        "printf x >> '{c}'; if [ \"$(wc -c < '{c}')\" -ge 2 ]; then printf 'theirs-lost-to-checkout\\n' > a.txt; fi; cat",
        c = count.display()
    );
    assert!(git.run(&["config", "filter.slow.smudge", &filter], GIT_READ_TIMEOUT).unwrap().0.success());
    let result = git.revert("a.txt", seen.as_ref());
    let runs = std::fs::read_to_string(&count).unwrap_or_default().len();
    assert_eq!(runs, 1, "git checkout fallback must not run on exFAT (filter ran {runs} times, result={result:?})");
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

/// (a) A third program writes to `a.txt` between `exchange` and rollback in `WorkspaceGit::revert`:
/// guarded rollback through `CommitMachine` must preserve the third writer (never clobber with `rename`).
#[cfg(target_os = "macos")]
#[test]
fn repro_a_git_revert_third_writer_between_exchange_and_rollback_is_lost_today() {
    let (scratch, git) = repository("git-repro-a", &[("a.txt", "staged\n")]);
    let place = scratch.path().join("a.txt");
    std::fs::write(&place, "mine\n").unwrap();
    let seen = git.changes().unwrap().into_iter().find(|c| c.path == "a.txt").unwrap().seen;

    // Simulate Program B writing "theirs-1\n" immediately before exchange, and Program C writing "theirs-2\n"
    // immediately after exchange (before rollback inspects `Target`).
    let calls = std::sync::atomic::AtomicUsize::new(0);
    let result = git.put_back_with("a.txt", seen.as_ref(), false, |one, other| {
        if calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
            let tmp = other.with_file_name(".prog-b");
            std::fs::write(&tmp, "theirs-1\n")?;
            std::fs::rename(&tmp, other)?;
            exchange(one, other)?;
            let tmp2 = other.with_file_name(".prog-c");
            std::fs::write(&tmp2, "theirs-2\n")?;
            std::fs::rename(&tmp2, other)?;
            return Ok(());
        }
        exchange(one, other)
    });
    assert_eq!(result, Err(GitError::Changed));
    assert_eq!(std::fs::read_to_string(&place).unwrap(), "theirs-2\n", "third writer must not be lost");
    let left: Vec<_> = std::fs::read_dir(scratch.path())
        .unwrap()
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|name| name.starts_with(codepuppy_workspace::COMMIT_TEMP_PREFIX))
        .collect();
    assert!(left.is_empty(), "no temp files may remain: {left:?}");

    // Also test a third writer racing in at the exact moment of the rollback exchange itself!
    std::fs::write(&place, "mine-again\n").unwrap();
    let seen2 = git.changes().unwrap().into_iter().find(|c| c.path == "a.txt").unwrap().seen;
    let calls2 = std::sync::atomic::AtomicUsize::new(0);
    let result2 = git.put_back_with("a.txt", seen2.as_ref(), false, |one, other| {
        let n = calls2.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if n == 0 {
            std::fs::write(other, "theirs-1\n")?;
        } else if n == 1 {
            std::fs::write(other, "theirs-2\n")?;
        }
        exchange(one, other)
    });
    assert_eq!(result2, Err(GitError::Changed));
    assert_eq!(std::fs::read_to_string(&place).unwrap(), "theirs-2\n");
    assert_eq!(calls2.load(std::sync::atomic::Ordering::SeqCst), 3, "bounced theirs-2 back cleanly");
}

/// (8) Large file (50 MB) and permissions, extended attributes, and resource fork behavior on macOS APFS.
#[cfg(target_os = "macos")]
#[test]
fn large_file_and_metadata_behavior_through_platform_fs_and_git() {
    use std::os::unix::fs::PermissionsExt;

    let (scratch, git) = repository("meta-and-50mb", &[("script.sh", "echo old\n"), ("big.bin", "small\n")]);
    let script = scratch.path().join("script.sh");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o750)).unwrap();
    let xattr_ok = std::process::Command::new("/usr/bin/xattr")
        .args(["-w", "user.codepuppy.test", "kept"])
        .arg(&script)
        .status()
        .unwrap()
        .success();
    assert!(xattr_ok);
    let rsrc_path = format!("{}/..namedfork/rsrc", script.display());
    std::fs::write(&rsrc_path, b"rsrc-payload").unwrap();

    // Permissions are preserved by `keep_permissions` on replace (same as baseline); xattrs/rsrc follow
    // the new inode on temp-file swap (same as baseline).
    let copy = scratch.path().join("copy.sh");
    std::fs::write(&copy, "echo new\n").unwrap();
    crate::pty::keep_permissions(&script, &copy).unwrap();
    assert_eq!(std::fs::metadata(&copy).unwrap().permissions().mode() & 0o777, 0o750);
    std::fs::remove_file(&copy).unwrap();

    // 50 MB file revert via Git uses streaming hash + real APFS renamex_swap cleanly.
    let big = scratch.path().join("big.bin");
    std::fs::write(&big, vec![b'X'; 50 * 1024 * 1024]).unwrap();
    let seen = git.changes().unwrap().into_iter().find(|c| c.path == "big.bin").unwrap().seen;
    assert!(seen.is_some());
    git.revert("big.bin", seen.as_ref()).unwrap();
    assert_eq!(std::fs::read(&big).unwrap(), b"small\n");
    let left: Vec<_> = std::fs::read_dir(scratch.path())
        .unwrap()
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|name| name.starts_with(codepuppy_workspace::COMMIT_TEMP_PREFIX))
        .collect();
    assert!(left.is_empty(), "no temp files left after 50 MB revert: {left:?}");
}
