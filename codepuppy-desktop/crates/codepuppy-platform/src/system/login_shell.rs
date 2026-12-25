//! What a terminal of this user would have: their own shell is asked, as the released client asks it
//! (`packages/ui-mac/src/main/shell-env.ts`). An application the system opened has none of it.
//!
//! The files the shell reads at its start are run for that. They run where they can write nothing and reach
//! nobody: only what the shell says counts.

use std::ffi::OsString;
use std::path::Path;
use std::time::Duration;

use crate::fence::SANDBOX_EXEC;
use crate::pty::{PtySessionSpec, PtySize, interactive_shell};
use crate::subprocess::{RunError, ToolRun, run};
use crate::{HostTarget, host_target, user_home};

/// How long the shell has to say it.
const SAID_WITHIN: Duration = Duration::from_secs(5);
const SAID_CAP: usize = 1024 * 1024;

const WRITES_NOTHING: &str =
    "(version 1)(allow default)(deny network*)(deny file-write*)(allow file-write* (subpath \"/dev\"))";

/// The folders a new terminal looks for programs in; `None` when the shell does not say. Used on a lane.
pub fn search_path() -> Option<String> {
    if host_target() != HostTarget::MacOs {
        return None;
    }
    let home = user_home().ok()?;
    let shell = interactive_shell(&home, PtySize { columns: 80, rows: 24 });
    // The one that reads less is asked when the first does not run, and not when it hangs.
    match ask(&shell, "-il") {
        Err(RunError::TimedOut) => None,
        Ok(Some(said)) => Some(said),
        Ok(None) | Err(_) => ask(&shell, "-l").ok().flatten(),
    }
}

fn ask(shell: &PtySessionSpec, starts_as: &str) -> Result<Option<String>, RunError> {
    let mut args: Vec<OsString> = ["-p", WRITES_NOTHING, "/usr/bin/env", "-i"].map(OsString::from).to_vec();
    args.extend(shell.env.iter().map(|(name, value)| {
        let mut set = name.clone();
        set.push("=");
        set.push(value);
        set
    }));
    args.push(shell.program.clone().into());
    args.extend([starts_as, "-c", "/usr/bin/env -0"].map(OsString::from));
    let program = Path::new(SANDBOX_EXEC);
    let said = run(ToolRun { program, args, stdin: Vec::new(), timeout: SAID_WITHIN, stdout_cap: SAID_CAP })?;
    let said = said.status.success().then(|| String::from_utf8_lossy(&said.stdout).into_owned());
    Ok(said.and_then(|said| path_in(&said).map(str::to_owned)))
}

/// `PATH` in what `env -0` said. The files of the shell may have said something before.
fn path_in(said: &str) -> Option<&str> {
    let mut entries = said.split('\0').filter_map(|entry| entry.rsplit('\n').next());
    entries.find_map(|entry| entry.strip_prefix("PATH="))
}

#[cfg(test)]
#[cfg(target_os = "macos")]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn a_shell_says_what_its_files_set_and_they_write_nothing() {
        let home = std::env::temp_dir().join(format!("codepuppy-login-shell-{}", std::process::id()));
        fs::create_dir_all(&home).unwrap();
        let written = home.join("written");
        let rc = format!("echo hello; echo x > '{}'; export PATH=\"$HOME/.local/bin:$PATH\"\n", written.display());
        fs::write(home.join(".zshrc"), rc).unwrap();
        let env = [("HOME", home.to_str().unwrap()), ("PATH", "/usr/bin:/bin")];
        let shell = |program: &str| PtySessionSpec {
            program: program.into(),
            env: env.map(|(name, value)| (name.into(), value.into())).to_vec(),
            ..interactive_shell(&home, PtySize { columns: 80, rows: 24 })
        };
        let said = ask(&shell("/bin/zsh"), "-il").unwrap();
        let said = said.expect("zsh answers");
        assert!(said.starts_with(&format!("{}/.local/bin:", home.display())), "{said}");
        assert!(!written.exists(), "a file was written");
        // A shell that only logs in reads fewer files.
        let less = ask(&shell("/bin/zsh"), "-l").unwrap().unwrap();
        assert!(!less.contains(".local/bin"), "{less}");
        assert_eq!(ask(&shell("/usr/bin/false"), "-il"), Ok(None));
        fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn what_is_said_before_it_does_not_count() {
        assert_eq!(path_in("welcome\nPATH=/a:/b\0HOME=/x\0"), Some("/a:/b"));
        assert_eq!(path_in("MANPATH=/m\0PATH=/a\0"), Some("/a"));
        assert_eq!(path_in("nothing"), None);
    }
}
