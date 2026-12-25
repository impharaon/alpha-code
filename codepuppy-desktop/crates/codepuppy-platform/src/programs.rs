//! The programs the user installed, by the files they really are. None of them is run to find it: what stands in
//! for a developer tool that is not installed would ask the user to install all of them.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::subprocess::{ToolRun, run};
use crate::{HostTarget, host_target, user_variable};

/// Where the package managers put programs, whether or not a `PATH` leads there (`POSIX_PROBE_DIRS` and
/// `POSIX_PROBE_HOME_DIRS` of the published desktop).
const FOLDERS: [&str; 3] = ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"];
const FOLDER_IN_HOME: &str = ".local/bin";
/// What a file holds that only stands in for a developer tool.
const STAND_IN: &[u8] = b"__xcrun_shim";
/// Says where the developer tools are, and asks nothing.
const DEVELOPER_TOOLS: &str = "/usr/bin/xcode-select";
const TOLD_WITHIN: Duration = Duration::from_secs(10);

/// The program the user calls `name`, or the one at that path, for the user whose home is `home`. `None` when it
/// is not there. It reads the disk.
pub fn locate_program(name: &str, home: &Path) -> Option<PathBuf> {
    let path = user_variable("PATH").unwrap_or_default();
    let folders = std::env::split_paths(&path).collect::<Vec<_>>().into_iter();
    let folders: Vec<_> = if host_target() == HostTarget::Windows {
        folders.collect()
    } else {
        let known = FOLDERS.iter().map(PathBuf::from).chain([home.join(FOLDER_IN_HOME)]);
        folders.chain(known).collect()
    };
    locate(name, &folders, developer_tools)
}

fn locate(name: &str, folders: &[PathBuf], developer_tools: impl Fn() -> Option<PathBuf>) -> Option<PathBuf> {
    if Path::new(name).is_absolute() {
        return is_program(Path::new(name)).then(|| fs::canonicalize(name).ok())?;
    }
    let plain = |byte: u8| byte.is_ascii_alphanumeric() || b"._-".contains(&byte);
    if name.is_empty() || !name.bytes().all(plain) {
        return None;
    }
    let names = match host_target() {
        // What stands in for git there is no program of its own.
        HostTarget::Windows if name == "git" => vec![String::from("git.exe")],
        HostTarget::Windows => ["", ".exe", ".cmd", ".bat"].map(|end| format!("{name}{end}")).to_vec(),
        HostTarget::MacOs | HostTarget::Linux | HostTarget::Other => vec![name.to_owned()],
    };
    let places = folders.iter().filter(|folder| folder.is_absolute());
    let mut places = places.flat_map(|folder| names.iter().map(move |name| folder.join(name)));
    places.find_map(|place| {
        let real = is_program(&place).then(|| fs::canonicalize(place).ok())??;
        if host_target() != HostTarget::MacOs || !stands_in(&real) {
            return Some(real);
        }
        // It works only when the tools are installed, and then this is the tool.
        let tool = developer_tools()?.join("usr/bin").join(name);
        Some(if is_program(&tool) { fs::canonicalize(tool).ok()? } else { real })
    })
}

#[cfg(unix)]
fn is_program(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path).is_ok_and(|file| file.is_file() && file.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn is_program(path: &Path) -> bool {
    path.is_file()
}

/// Whether `program` only stands in for a developer tool. Such a file is small.
fn stands_in(program: &Path) -> bool {
    let is_small = fs::metadata(program).is_ok_and(|file| file.len() < 1024 * 1024);
    is_small && fs::read(program).is_ok_and(|bytes| bytes.windows(STAND_IN.len()).any(|part| part == STAND_IN))
}

/// The folder of the developer tools, if they are installed.
fn developer_tools() -> Option<PathBuf> {
    let tool = ToolRun {
        program: Path::new(DEVELOPER_TOOLS),
        args: vec!["-p".into()],
        stdin: Vec::new(),
        timeout: TOLD_WITHIN,
        stdout_cap: 4096,
    };
    let told = run(tool).ok().filter(|told| told.status.success())?;
    let folder = PathBuf::from(String::from_utf8(told.stdout).ok()?.trim());
    (folder.is_absolute() && folder.is_dir()).then_some(folder)
}

#[cfg(all(test, target_os = "macos"))]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::os::unix::fs::{PermissionsExt, symlink};

    use super::*;
    use crate::ShellExports;

    /// An application that was started from the Finder has no `PATH` of its own to what the user installed.
    #[test]
    fn a_program_is_looked_for_where_a_terminal_of_the_user_finds_it() {
        const NAME: &str = "cp-a-tool-of-the-user";
        let home = std::env::temp_dir().join(format!("cp-programs-of-the-user-{}", std::process::id()));
        fs::create_dir_all(home.join("go/bin")).unwrap();
        let home = fs::canonicalize(home).unwrap();
        let tool = home.join("go/bin").join(NAME);
        fs::write(&tool, "program").unwrap();
        fs::set_permissions(&tool, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(locate_program(NAME, &home), None);
        let says = serde_json::json!({ "PATH": format!("{}:/usr/bin", home.join("go/bin").display()) });
        serde_json::from_value::<ShellExports>(says).unwrap().count();
        let found = locate_program(NAME, &home);
        ShellExports::default().count();
        assert_eq!(found, Some(tool));
        fs::remove_dir_all(&home).ok();
    }

    #[test]
    fn a_program_is_the_file_it_really_is_and_what_stands_in_for_a_tool_is_none() {
        let root = std::env::temp_dir().join(format!("cp-programs-{}", std::process::id()));
        fs::remove_dir_all(&root).ok();
        for folder in ["first", "second", "cellar", "tools/usr/bin"] {
            fs::create_dir_all(root.join(folder)).unwrap();
        }
        let root = fs::canonicalize(root).unwrap();
        let write = |name: &str, content: &str, mode| {
            fs::write(root.join(name), content).unwrap();
            fs::set_permissions(root.join(name), fs::Permissions::from_mode(mode)).unwrap();
        };
        write("first/rg", "not a program", 0o644);
        write("cellar/rg", "program", 0o755);
        symlink(root.join("cellar/rg"), root.join("second/rg")).unwrap();
        write("first/git", "..__xcrun_shim..", 0o755);
        write("second/git", "the user's own", 0o755);
        let folders = [PathBuf::from("relative"), root.join("first"), root.join("second")];
        let found = |name: &str, tools: Option<&str>| locate(name, &folders, || Some(root.join(tools?)));
        assert_eq!(found("rg", None), Some(root.join("cellar/rg")));
        assert_eq!(found("git", None), Some(root.join("second/git")), "without the tools the next one counts");
        assert_eq!(found("git", Some("tools")), Some(root.join("first/git")));
        write("tools/usr/bin/git", "the tool", 0o755);
        assert_eq!(found("git", Some("tools")), Some(root.join("tools/usr/bin/git")));
        let absolute = root.join("second/rg");
        assert_eq!(found(absolute.to_str().unwrap(), None), Some(root.join("cellar/rg")));
        for none in ["", "docker", "../first/git", "a b", root.join("first/rg").to_str().unwrap()] {
            assert_eq!(found(none, None), None, "{none}");
        }
        fs::remove_dir_all(&root).ok();
    }
}
