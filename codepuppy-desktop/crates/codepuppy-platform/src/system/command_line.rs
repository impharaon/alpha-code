//! The command `codepuppy` in a terminal: it opens the application, or a folder in it.
//!
//! As in the released client it is a small script in `~/.local/bin`, which needs no password, and a file of
//! somebody else of that name is never replaced. The script finds the application where it was when it was
//! written: one that was moved since is repaired by installing it again.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::SystemFailure;
use super::new_file::put_in_place;
use crate::{HostTarget, host_target};

pub const COMMAND: &str = "codepuppy";
/// Says that the file is ours.
const MARKER: &str = "# codepuppy-cli launcher v1";
/// The link that opens a folder, before its percent-encoded path.
const OPENS_FOLDER: &str = "codepuppy://chat?directory=";

/// The command in a terminal. Used on a lane.
pub trait CommandLinePort: Send + Sync {
    /// `Unsupported`: this system has no such command, or the application lies in no bundle. `NotPermitted`:
    /// there is a file nobody may read.
    fn state(&self) -> Result<CommandLineState, SystemFailure>;
    /// Installs or repairs it. `NotPermitted` also when the file belongs to somebody else.
    fn install(&self) -> Result<(), SystemFailure>;
    /// Takes it away, if it is ours.
    fn remove(&self) -> Result<(), SystemFailure>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommandLineState {
    /// `on_path` is whether a terminal looks in its folder. `None` when the shell of the user did not say.
    Ready {
        file: PathBuf,
        on_path: Option<bool>,
    },
    Missing,
    /// It is ours, but opens another copy of the application or cannot be run.
    Broken,
    /// A file of somebody else.
    Taken(PathBuf),
}

/// The `PATH` of a terminal, as it is now. `None` when nobody can say.
type SearchPath = Arc<dyn Fn() -> Option<String> + Send + Sync>;

/// The script in the folder for the programs of one user.
#[derive(Clone)]
pub struct CommandLineTool {
    bundle: Option<PathBuf>,
    folder: PathBuf,
    search_path: SearchPath,
}

impl CommandLineTool {
    /// `program` is the running application, `folder` is `~/.local/bin` and `search_path` says the `PATH` of a
    /// terminal, which nobody asks for while there is no command.
    pub fn new(
        program: &Path,
        folder: PathBuf,
        search_path: impl Fn() -> Option<String> + Send + Sync + 'static,
    ) -> Self {
        let is_bundle = |part: &&Path| part.extension().is_some_and(|extension| extension == "app");
        let bundle = program.ancestors().find(is_bundle).filter(|_| host_target() == HostTarget::MacOs);
        Self { bundle: bundle.map(Path::to_path_buf), folder, search_path: Arc::new(search_path) }
    }

    fn file(&self) -> PathBuf {
        self.folder.join(COMMAND)
    }

    fn script(&self) -> Result<String, SystemFailure> {
        let bundle = self.bundle.as_deref().ok_or(SystemFailure::Unsupported)?;
        let bundle = bundle.to_str().ok_or(SystemFailure::Unsupported)?.replace('\'', r"'\''");
        // The path goes byte by byte: what a shell takes for a letter depends on the language it runs in.
        Ok(format!(
            r#"#!/bin/sh
{MARKER}
APP='{bundle}'
if [ "$#" -eq 0 ]; then exec /usr/bin/open -a "$APP"; fi
DIR=$(unset CDPATH; cd -- "$1" 2>/dev/null && pwd -P) || {{ echo "codepuppy: not a directory: $1" >&2; exit 1; }}
ENCODED=$(printf '%s' "$DIR" | /usr/bin/od -An -v -tx1 | /usr/bin/tr -d ' \n' | /usr/bin/sed 's/../%&/g')
exec /usr/bin/open -a "$APP" "{OPENS_FOLDER}$ENCODED"
"#
        ))
    }
}

impl CommandLinePort for CommandLineTool {
    fn state(&self) -> Result<CommandLineState, SystemFailure> {
        let script = self.script()?;
        let file = self.file();
        let is_nothing = |error: &io::Error| error.kind() == io::ErrorKind::NotFound && !file.is_symlink();
        let there = match fs::read(&file) {
            Err(error) if is_nothing(&error) => return Ok(CommandLineState::Missing),
            // Whose it is cannot be said.
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => return Err(error.into()),
            there => there.ok().and_then(|bytes| String::from_utf8(bytes).ok()),
        };
        match there.filter(|text| text.lines().any(|line| line == MARKER)) {
            None => Ok(CommandLineState::Taken(file)),
            Some(ours) if ours == script && is_runnable(&file) => {
                let looks_there = |path: String| std::env::split_paths(&path).any(|folder| folder == self.folder);
                let on_path = (self.search_path)().map(looks_there);
                Ok(CommandLineState::Ready { file, on_path })
            }
            Some(_) => Ok(CommandLineState::Broken),
        }
    }

    fn install(&self) -> Result<(), SystemFailure> {
        let script = self.script()?;
        if matches!(self.state()?, CommandLineState::Taken(_)) {
            return Err(SystemFailure::NotPermitted);
        }
        fs::create_dir_all(&self.folder)?;
        Ok(put_in_place(&self.file(), |beside, mut file| {
            file.write_all(script.as_bytes()).and_then(|()| make_runnable(beside))
        })?)
    }

    fn remove(&self) -> Result<(), SystemFailure> {
        match self.state()? {
            CommandLineState::Missing | CommandLineState::Taken(_) => Ok(()),
            CommandLineState::Ready { .. } | CommandLineState::Broken => Ok(fs::remove_file(self.file())?),
        }
    }
}

#[cfg(unix)]
fn is_runnable(file: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(file).is_ok_and(|file| file.permissions().mode() & 0o100 != 0)
}

#[cfg(unix)]
fn make_runnable(file: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(file, fs::Permissions::from_mode(0o755))
}

#[cfg(not(unix))]
fn is_runnable(file: &Path) -> bool {
    file.is_file()
}

#[cfg(not(unix))]
fn make_runnable(_: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
#[cfg(target_os = "macos")]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;

    use codepuppy_workspace::{DeepLinkRoute, parse_deep_link};

    use super::*;

    /// A home folder with an application, and what stands in for the system that opens it.
    struct Home(PathBuf);

    impl Home {
        fn new(name: &str) -> Self {
            let home = std::env::temp_dir().join(format!("codepuppy-command-{name}-{}", std::process::id()));
            fs::create_dir_all(&home).unwrap();
            Self(home)
        }

        fn folder(&self) -> PathBuf {
            self.0.join(".local/bin")
        }

        fn tool(&self, application: &str) -> CommandLineTool {
            let search_path = format!("/usr/bin:{}", self.folder().display());
            CommandLineTool::new(&self.0.join(application).join("Contents/MacOS/x"), self.folder(), move || {
                Some(search_path.clone())
            })
        }

        fn allow(&self, file: &Path, mode: u32) {
            fs::set_permissions(file, fs::Permissions::from_mode(mode)).unwrap();
        }
    }

    impl Drop for Home {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).ok();
        }
    }

    #[test]
    fn the_command_is_installed_repaired_and_removed() {
        let home = Home::new("life");
        let file = home.folder().join(COMMAND);
        let (old, tool) = (home.tool("Old.app"), home.tool("It's Code Puppy.app"));
        assert_eq!(tool.state(), Ok(CommandLineState::Missing));
        old.install().unwrap();
        assert_eq!(tool.state(), Ok(CommandLineState::Broken), "it opens another copy");
        tool.install().unwrap();
        let ready = Ok(CommandLineState::Ready { file: file.clone(), on_path: Some(true) });
        assert_eq!(tool.state(), ready);
        home.allow(&file, 0o644);
        assert_eq!(tool.state(), Ok(CommandLineState::Broken), "it cannot be run");
        tool.install().unwrap();
        assert_eq!(tool.state(), ready);
        for (said, on_path) in [(Some("/usr/bin:/bin"), Some(false)), (None, None)] {
            let search_path = Arc::new(move || said.map(str::to_owned));
            let elsewhere = CommandLineTool { search_path, ..tool.clone() };
            assert_eq!(elsewhere.state(), Ok(CommandLineState::Ready { file: file.clone(), on_path }));
        }
        tool.remove().unwrap();
        tool.remove().unwrap();
        assert_eq!(tool.state(), Ok(CommandLineState::Missing));
        assert_eq!(fs::read_dir(home.folder()).unwrap().count(), 0, "nothing is left beside it");
    }

    #[test]
    fn a_file_of_somebody_else_stays_and_a_closed_folder_says_so() {
        let home = Home::new("taken");
        let file = home.folder().join(COMMAND);
        let tool = home.tool("Code Puppy.app");
        fs::create_dir_all(home.folder()).unwrap();
        fs::write(&file, "#!/bin/sh\necho mine\n").unwrap();
        assert_eq!(tool.state(), Ok(CommandLineState::Taken(file.clone())));
        assert_eq!(tool.install(), Err(SystemFailure::NotPermitted));
        tool.remove().unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "#!/bin/sh\necho mine\n");
        fs::remove_file(&file).unwrap();

        home.allow(&home.folder(), 0o500);
        assert_eq!(tool.install(), Err(SystemFailure::NotPermitted));
        home.allow(&home.folder(), 0o700);
        let bare = CommandLineTool::new(&home.0.join("target/debug/x"), home.folder(), || None);
        assert_eq!(bare.state(), Err(SystemFailure::Unsupported), "no bundle to open");
    }

    /// The real script, found through `PATH` by a real shell; only what it hands to the system goes to a
    /// stand-in.
    #[test]
    fn the_command_opens_the_folder_it_is_given() {
        let home = Home::new("runs");
        let application = home.0.join("It's Code Puppy.app");
        home.tool("It's Code Puppy.app").install().unwrap();
        let said = home.0.join("said");
        let opener = home.0.join("open");
        fs::write(&opener, format!("#!/bin/sh\nfor word; do echo \"$word\"; done > '{}'\n", said.display())).unwrap();
        home.allow(&opener, 0o755);
        let file = home.folder().join(COMMAND);
        let script = fs::read_to_string(&file).unwrap();
        assert_eq!(script.matches("/usr/bin/open ").count(), 2);
        fs::write(&file, script.replace("/usr/bin/open ", &format!("'{}' ", opener.display()))).unwrap();
        let project = home.0.join("项目 a&b");
        fs::create_dir(&project).unwrap();
        let run = |words: &[&str]| {
            let path = format!("{}:/usr/bin:/bin", home.folder().display());
            let mut command = Command::new("/bin/sh");
            command.args(["-c", "exec codepuppy \"$@\"", "sh"]).args(words).env("PATH", path).current_dir(&home.0);
            // With it `cd` says where it went.
            command.env("CDPATH", &home.0).output().unwrap()
        };

        assert!(run(&["项目 a&b"]).status.success());
        let words = fs::read_to_string(&said).unwrap();
        let words: Vec<_> = words.lines().collect();
        assert_eq!(words[..2], ["-a", application.to_str().unwrap()]);
        let directory = Some(fs::canonicalize(&project).unwrap().to_str().unwrap().to_owned());
        let opens = DeepLinkRoute::OpenChat { directory, session_id: None, prompt: None };
        assert_eq!(parse_deep_link(words[2]), Ok(opens));

        assert!(run(&[]).status.success());
        assert_eq!(fs::read_to_string(&said).unwrap(), format!("-a\n{}\n", application.display()));
        let refused = run(&["missing"]);
        assert_eq!(refused.status.code(), Some(1));
        assert_eq!(String::from_utf8_lossy(&refused.stderr), "codepuppy: not a directory: missing\n");
    }

    /// Two copies of the application install their command at once: one of them is there, whole.
    #[test]
    fn two_installations_at_once_leave_one_of_the_two_commands() {
        let home = Home::new("at-once");
        let tools = ["Old.app", "New.app"].map(|application| home.tool(application));
        for _ in 0..200 {
            std::thread::scope(|scope| {
                let started = tools.each_ref().map(|tool| scope.spawn(|| tool.install()));
                assert_eq!(started.map(|one| one.join().unwrap()), [Ok(()), Ok(())]);
            });
            let there = fs::read_to_string(home.folder().join(COMMAND)).unwrap();
            assert!(tools.iter().any(|tool| tool.script().unwrap() == there), "{there}");
            assert_eq!(fs::read_dir(home.folder()).unwrap().count(), 1, "nothing is left beside it");
        }
    }

    #[test]
    fn a_command_that_cannot_be_read_is_nobody_elses() {
        let home = Home::new("closed");
        let (file, tool) = (home.folder().join(COMMAND), home.tool("Code Puppy.app"));
        tool.install().unwrap();
        home.allow(&file, 0o000);
        assert_eq!(tool.state(), Err(SystemFailure::NotPermitted));
        assert_eq!(tool.install(), Err(SystemFailure::NotPermitted));
        assert_eq!(tool.remove(), Err(SystemFailure::NotPermitted), "it is still there");
        home.allow(&file, 0o755);
        tool.remove().unwrap();
        assert_eq!(tool.state(), Ok(CommandLineState::Missing));
    }

    #[test]
    fn the_command_is_written_through_no_link() {
        let home = Home::new("link");
        let other = home.0.join("other");
        fs::create_dir_all(home.folder()).unwrap();
        fs::write(&other, "kept").unwrap();
        let known = home.folder().join(format!("{COMMAND}.{}.tmp", std::process::id()));
        std::os::unix::fs::symlink(&other, &known).unwrap();
        home.tool("Code Puppy.app").install().unwrap();
        assert_eq!(fs::read_to_string(&other).unwrap(), "kept");
    }
}
