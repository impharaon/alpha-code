//! What a window makes of the project of its chat, and of one that cannot be read.

use std::fs;
use std::path::PathBuf;

use codepuppy_workspace::FOLDER_ENTRIES;

use super::*;

/// A folder that is gone with the test.
struct Folder(PathBuf);

impl Drop for Folder {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).ok();
    }
}

/// Wherever it is that something of it cannot be read, nobody says that it brings less.
#[test]
#[cfg(unix)]
fn what_cannot_be_read_of_a_project_is_not_that_it_brings_nothing() {
    use std::os::unix::fs::PermissionsExt;
    let root = fs::canonicalize(std::env::temp_dir()).unwrap();
    let root = Folder(root.join(format!("cp-project-reads-{}", std::process::id())));
    let project = root.0.join("project");
    let own = project.join(PROJECT_FOLDER);
    let (settings, plugins) = (own.join(PROJECT_SETTINGS), own.join(PROJECT_PLUGINS));
    fs::create_dir_all(&plugins).unwrap();
    fs::write(&settings, r#"{"mcp":{"notes":{"type":"local","command":["notes"]}}}"#).unwrap();
    fs::write(plugins.join("sync.js"), "").unwrap();
    let folder = CanonicalDirectory::new(project.to_str().unwrap()).unwrap();
    let brings = || {
        let found = read_project(&folder)?;
        Ok::<_, Unread>(found.map(|(_, found)| (found.connectors.len(), found.plugins.len())))
    };
    assert_eq!(brings(), Ok(Some((1, 1))));
    let closed = [&root.0, &project, &own, &settings, &plugins].map(|place| (place, 0o000));
    // Their names can be listed, and nothing more is known of them.
    for (place, mode) in closed.into_iter().chain([(&plugins, 0o444)]) {
        let before = fs::metadata(place).unwrap().permissions();
        fs::set_permissions(place, fs::Permissions::from_mode(mode)).unwrap();
        let seen = brings();
        fs::set_permissions(place, before).unwrap();
        assert_eq!(seen, Err(Unread), "{} {mode:o}", place.display());
    }
    for more in 0..FOLDER_ENTRIES {
        fs::write(plugins.join(format!("{more}.js")), "").unwrap();
    }
    assert_eq!(brings(), Err(Unread), "there are more than are listed");

    fs::remove_dir_all(&plugins).unwrap();
    fs::write(&settings, "{").unwrap();
    assert_eq!(brings(), Ok(Some((0, 0))), "the engine takes nothing of such settings either");
    fs::remove_dir_all(&own).unwrap();
    assert_eq!(brings(), Ok(Some((0, 0))));
    fs::remove_dir_all(&project).unwrap();
    assert_eq!(brings(), Ok(None));
}

/// A window looks at a project once, and after a while again at one that could not be read, which it says once. A
/// question that is there by then is answered first.
#[test]
fn a_project_that_could_not_be_read_is_looked_at_again_while_nothing_is_asked() {
    let at = |seconds: u64| MonotonicInstant::from_nanos(seconds * 1_000_000_000);
    let [here, elsewhere] = ["/here", "/elsewhere"].map(|path| CanonicalDirectory::new(path).unwrap());
    let mut project = ProjectAsked::default();
    assert!(project.is_due(at(0)), "nobody looked at it yet");
    (project.entered, project.is_asked) = (Some(here.clone()), true);
    let unread = || Err(CustomizationError::ProjectUnread);
    assert!(project.was_read(&here, unread(), at(1)));
    assert_eq!([5, 6].map(|now| project.is_due(at(now))), [false, true]);
    assert!(!project.was_read(&here, unread(), at(6)), "it was said before");
    assert!(project.is_due(at(11)));

    let identity = DirectoryIdentity { canonical: "/here".into(), device: 1, inode: 1 };
    let (id, asks) = (ProjectId::new("here").unwrap(), Asks::ToRun(Vec::new()));
    let of = AskedProject { project: id, folder: here, language: "en" };
    (project.question, project.is_asked) = (Some(of.asked(identity, asks)).into(), true);
    assert!(!project.is_due(at(20)));
    assert!(project.is_in(Some(&elsewhere)), "what it asked is over");
    assert_eq!(project, ProjectAsked::default());
}
