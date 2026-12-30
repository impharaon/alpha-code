//! When the login shell of the user is asked what it exports ([`codepuppy_platform::login_shell`]): by the first
//! engine, before anything is started for the user. What it said is kept in the data root, so only the very first
//! start waits for it (`packages/ui-mac/src/main/shell-env-cache.ts`).

use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use codepuppy_contracts::layout::{LayoutKey, ResolvedDataLayout};
use codepuppy_contracts::storage::{Confidentiality, RawReadOutcome};
use codepuppy_platform::{LoginShell, ShellExports};
use codepuppy_storage::{ClearWriterKind, read_raw, write_durable};
use serde::{Deserialize, Serialize};

use super::PlatformWriteHardening;
use super::local::clear_gate_for_root;
use crate::runtime::Crew;

/// What a shell said last.
#[derive(Serialize, Deserialize)]
struct Kept {
    shell: PathBuf,
    exports: ShellExports,
}

impl Kept {
    /// What `shell` said, as the file `at` has it. Another shell reads other files.
    fn of(shell: &LoginShell, at: &Path) -> Option<ShellExports> {
        let Ok(RawReadOutcome::Bytes(bytes)) = read_raw(at) else { return None };
        let kept: Self = serde_json::from_slice(&bytes).ok()?;
        (kept.shell == shell.program()).then_some(kept.exports)
    }

    /// One that could not be kept is asked for again by the next start.
    fn keep(shell: &LoginShell, exports: &ShellExports, at: &Path) {
        let kept = Self { shell: shell.program().to_path_buf(), exports: exports.clone() };
        // Users export keys too.
        let Ok(bytes) = serde_json::to_vec(&kept) else { return };
        write_durable(at, &bytes, Confidentiality::OwnerOnly, &PlatformWriteHardening).ok();
    }
}

static ASKED: Mutex<Option<PathBuf>> = Mutex::new(None);

/// Evicts cached login-shell variables from process memory and resets the per-process ask flag so
/// launches after a data clear re-query the user's shell instead of reusing wiped cache exports.
pub(crate) fn clear_cached() {
    *ASKED.lock().unwrap_or_else(PoisonError::into_inner) = None;
    ShellExports::default().count();
}

/// Has what `shell` exports count for everything this process starts for the user from now on. The first call of
/// this process waits for the shell, unless it is known what that said last: then it is asked beside the caller,
/// for the next engine. One that says nothing in time is not asked again before the next start of the
/// application. `is_waited_for` tells whether the caller still wants to know. Not from a frame.
pub(super) fn ask(layout: &ResolvedDataLayout, shell: LoginShell, is_waited_for: impl Fn() -> bool, crew: &Crew) {
    let mut asked = ASKED.lock().unwrap_or_else(PoisonError::into_inner);
    let at = layout.path(LayoutKey::ShellEnv);
    if asked.as_deref() != Some(layout.root())
        && ask_with(layout.root(), at, shell, is_waited_for, ShellExports::count, crew)
    {
        *asked = Some(layout.root().to_path_buf());
    }
}

/// [`ask`] with what `shell` said last in the file `at` under `root`; `count` is told what it exports. `false`
/// when the caller gave up or a data clear cancelled it before it was known, or nobody of `crew` asks it now: then the
/// next start asks.
fn ask_with(
    root: &Path,
    at: &Path,
    shell: LoginShell,
    is_waited_for: impl Fn() -> bool,
    count: impl Fn(ShellExports) + Send + 'static,
    crew: &Crew,
) -> bool {
    let Some(writer) = clear_gate_for_root(root).enter(ClearWriterKind::Shell) else {
        return false;
    };
    if let Some(kept) = Kept::of(&shell, at) {
        if !writer.is_current() {
            return false;
        }
        count(kept);
        let (at, asks) = (at.to_path_buf(), crew.clone());
        let again = move || {
            if let Some(exports) = shell.ask(|| writer.is_current() && !asks.is_closed()) {
                writer.run_if_current(|| {
                    Kept::keep(&shell, &exports, &at);
                    count(exports);
                });
            }
            drop(writer);
        };
        return crew.begin(again, |_| ());
    }
    if let Some(exports) = shell.ask(|| is_waited_for() && writer.is_current()) {
        return writer
            .run_if_current(|| {
                Kept::keep(&shell, &exports, at);
                count(exports);
            })
            .is_some();
    }
    is_waited_for() && writer.is_current()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::sync::Arc;
    use std::thread;
    use std::time::{Duration, Instant};

    use codepuppy_platform::{HostTarget, host_target};
    use serde_json::{Value, json};

    use super::super::terminals::tests::sh;
    use super::*;

    /// A shell of the user at `home`, which counts how often it is asked and says what lies in `says`.
    const SHELL: &str = r#"mkdir -p "$1/kept" && cat >"$1/shell" <<'END' && chmod 755 "$1/shell" && "$1/shell" warm
#!/bin/sh
[ "$1" = warm ] && exit 0
echo x >>"$HOME/asked"
until [ -e "$HOME/says" ]; do sleep 0.02; done
A=$(cat "$HOME/says") /usr/bin/env -0
END"#;

    struct User {
        home: PathBuf,
        shell: LoginShell,
        counted: Arc<Mutex<Vec<Value>>>,
        crew: Crew,
    }

    impl User {
        fn new() -> Self {
            let home = PathBuf::from(
                sh("cd \"$1\" && cd \"$(mktemp -d ./cp-login-shell.XXXXXX)\" && pwd -P", &std::env::temp_dir())
                    .trim_end(),
            );
            assert!(home.to_str().unwrap().contains("/cp-login-shell."));
            sh(SHELL, &home);
            let shell = LoginShell::at(home.join("shell"), &home, Vec::new()).unwrap();
            Self { home, shell, counted: Arc::default(), crew: Crew::new("test-login-shell", 4) }
        }

        fn at(&self) -> PathBuf {
            self.home.join("kept/shell-env.json")
        }

        /// The next start of the application asks.
        fn ask(&self, is_waited_for: bool) -> bool {
            let counted = Arc::clone(&self.counted);
            let count = move |exports| {
                let exports: Value = serde_json::to_value(exports).unwrap();
                counted.lock().unwrap().push(exports["A"].clone());
            };
            ask_with(&self.home, &self.at(), self.shell.clone(), || is_waited_for, count, &self.crew)
        }

        fn counted(&self) -> Vec<Value> {
            self.counted.lock().unwrap().clone()
        }

        fn until(&self, what: &str, done: impl Fn(&Self) -> bool) {
            let deadline = Instant::now() + Duration::from_secs(20);
            while !done(self) {
                assert!(Instant::now() < deadline, "{what}: {:?}", self.counted());
                thread::sleep(Duration::from_millis(5));
            }
        }
    }

    impl Drop for User {
        fn drop(&mut self) {
            sh("rm -r \"$1\"", &self.home);
        }
    }

    #[test]
    fn only_the_first_start_waits_for_the_shell_and_the_others_go_by_what_it_said_last() {
        if host_target() == HostTarget::Windows {
            return;
        }
        let user = User::new();
        sh("printf 1 >\"$1/says\"", &user.home);
        assert!(user.ask(true));
        assert_eq!(user.counted(), [json!("1")]);
        let mode = sh("ls -l \"$1\"", &user.at());
        assert!(mode.starts_with("-rw-------"), "{mode}");

        // It takes its time, and nobody waits for it.
        sh("rm \"$1/says\"", &user.home);
        assert!(user.ask(true));
        assert_eq!(user.counted(), [json!("1"), json!("1")]);
        sh("printf 2 >\"$1/new\" && mv \"$1/new\" \"$1/says\"", &user.home);
        user.until("what it says now", |user| user.counted().last() == Some(&json!("2")));
        assert!(user.ask(true));
        user.until("the start after it", |user| user.counted()[2..] == [json!("2"), json!("2"), json!("2")]);
        assert_eq!(sh("cat \"$1/asked\"", &user.home), "x\n".repeat(3));
    }

    /// Red where the shell counts as asked although nobody asks it: what the user changed since would be unknown for as long as
    /// the application runs.
    #[test]
    fn a_shell_nobody_can_ask_beside_a_start_is_asked_by_the_next_one() {
        if host_target() == HostTarget::Windows {
            return;
        }
        let mut user = User::new();
        sh("printf 1 >\"$1/says\"", &user.home);
        assert!(user.ask(true));
        sh("printf 2 >\"$1/new\" && mv \"$1/new\" \"$1/says\"", &user.home);
        let asks = std::mem::replace(&mut user.crew, Crew::new("test-nobody", 0));
        assert!(!user.ask(true), "it is still to be asked");
        assert_eq!(user.counted(), [json!("1"), json!("1")], "this start goes by what it said last");
        user.crew = asks;
        assert!(user.ask(true));
        user.until("what it says now", |user| user.counted().last() == Some(&json!("2")));
    }

    #[test]
    fn a_shell_that_says_nothing_leaves_nothing_behind_and_another_one_is_asked_itself() {
        if host_target() == HostTarget::Windows {
            return;
        }
        let user = User::new();
        assert!(!user.ask(false), "the start was given up, the next one asks");
        assert_eq!((user.counted(), sh("ls \"$1/kept\"", &user.home)), (Vec::new(), String::new()));
        sh("printf 1 >\"$1/says\"", &user.home);
        assert!(user.ask(true));
        let another = LoginShell::at("/no/such/shell".into(), &user.home, Vec::new()).unwrap();
        let not_that = |_| panic!("the other shell said that");
        assert!(ask_with(&user.home, &user.at(), another, || true, not_that, &user.crew));
        assert!(Kept::of(&user.shell, &user.at()).is_some());
    }

    #[test]
    fn a_data_clear_stops_slow_login_shell_from_resurrecting_shell_env() {
        if host_target() == HostTarget::Windows {
            return;
        }
        use codepuppy_storage::ClearGate;
        use codepuppy_workspace::ClearLevel;

        use crate::composition::local::register_clear_gate;

        let user = User::new();
        let gate = ClearGate::new();
        let _reg = register_clear_gate(&user.home, Arc::clone(&gate));
        sh("printf 1 >\"$1/says\"", &user.home);
        assert!(user.ask(true));
        assert!(user.at().exists());

        // Start a slow background refresh while kept/shell-env.json exists, then run a clear through ClearGate.
        sh("rm \"$1/says\"", &user.home);
        assert!(user.ask(true));
        gate.begin_scope(ClearLevel::Data);
        assert!(
            gate.wait_for_scope(ClearLevel::Data, Instant::now() + Duration::from_secs(5)).is_empty(),
            "login-shell must stop"
        );
        sh("rm -f \"$1/kept/shell-env.json\"", &user.home);
        gate.end_scope();
        // Even if the shell produces output later, it was cancelled and must not resurrect shell-env.json.
        sh("printf 2 >\"$1/new\" && mv \"$1/new\" \"$1/says\"", &user.home);
        thread::sleep(Duration::from_millis(100));
        assert!(!user.at().exists(), "login-shell must not resurrect state/shell-env.json after clear");
    }

    #[test]
    fn a_data_clear_evicts_cached_shell_exports_from_the_running_process() {
        if host_target() == HostTarget::Windows {
            return;
        }
        use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, EngineStorageRoots};
        use codepuppy_workspace::{ClearLevel, ClearPhase};

        let user = User::new();
        let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(user.home.clone()).unwrap() };
        let resolved = codepuppy_storage::resolve_data_layout(&layout).unwrap();
        let shell_env = resolved.path(LayoutKey::ShellEnv);
        let exports: ShellExports =
            serde_json::from_value(json!({ "CP_TEST_STALE_PROXY": "http://stale.proxy:8080" })).unwrap();
        Kept::keep(&user.shell, &exports, shell_env);

        let composed = crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
        let host = crate::desktop_host(&composed, None).unwrap();
        sh("printf fresh >\"$1/says\"", &user.home);
        super::ask(&resolved, user.shell.clone(), || true, &user.crew);
        assert_eq!(
            codepuppy_platform::user_variable("CP_TEST_STALE_PROXY").and_then(|v| v.into_string().ok()).as_deref(),
            Some("http://stale.proxy:8080")
        );

        let window = host.open_window(crate::Surface::Settings).window();
        let done = host.clear_within(window, ClearLevel::Data, Duration::from_secs(5));
        assert!(matches!(done, ClearPhase::Completed { .. }), "{done:?}");
        assert_eq!(
            codepuppy_platform::user_variable("CP_TEST_STALE_PROXY"),
            None,
            "data clear must evict stale shell exports from process memory too"
        );
    }
}
