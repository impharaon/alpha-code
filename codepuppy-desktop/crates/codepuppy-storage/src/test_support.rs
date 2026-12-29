//! Shared scratch roots and a recording hardening for this crate's unit tests.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, ResolvedDataLayout};

use crate::io::WriteHardening;
use crate::resolve_data_layout;

#[derive(Default)]
pub struct Counting {
    pub restricted: AtomicUsize,
    pub synced: AtomicUsize,
}

impl Counting {
    pub fn restricted(&self) -> usize {
        self.restricted.load(Ordering::SeqCst)
    }
}

impl WriteHardening for Counting {
    fn restrict_to_owner(&self, _path: &Path) -> io::Result<()> {
        self.restricted.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    fn sync_directory(&self, _directory: &Path) -> io::Result<()> {
        self.synced.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

std::thread_local! {
    /// After how many names each of the next lists of what is in a folder breaks off, on this thread.
    static BREAKS_OFF: RefCell<VecDeque<usize>> = const { RefCell::new(VecDeque::new()) };
    /// Whether every one of them does, and how many did.
    static UNLISTED: Cell<Option<usize>> = const { Cell::new(None) };
}

/// What another program does with the next file this thread moves aside: right before that, or right after it.
type Meanwhile = Box<dyn FnOnce(&Path)>;

std::thread_local! {
    static AROUND_THE_MOVE: RefCell<Option<(bool, Meanwhile)>> = const { RefCell::new(None) };
}

/// Lets `another` in right before the next file is moved aside on this thread, or right after it when `is_moved`.
pub fn at_the_next_move(is_moved: bool, another: impl FnOnce(&Path) + 'static) {
    AROUND_THE_MOVE.set(Some((is_moved, Box::new(another))));
}

/// The file at `path` is moved aside now, or `is_moved`.
pub fn around_the_move(path: &Path, is_moved: bool) {
    let another = AROUND_THE_MOVE.with_borrow_mut(|next| next.take_if(|(after, _)| *after == is_moved));
    if let Some((_, another)) = another {
        another(path);
    }
}

/// Until the answer is called nobody can say on this thread what is in any folder, while each file is read and written
/// as ever. The answer says how often somebody asked.
pub fn unlisted() -> impl FnOnce() -> usize {
    UNLISTED.set(Some(0));
    || UNLISTED.take().unwrap_or_default()
}

/// The next list of what is in a folder that this thread asks for breaks off after `names`.
pub fn next_list_breaks_off(names: usize) {
    BREAKS_OFF.with(|all| all.borrow_mut().push_back(names));
}

/// `entries` of a folder as its disk hands them out, which [may fail on the way](next_list_breaks_off).
pub fn breaking_off(entries: impl Iterator<Item = io::Result<OsString>>) -> impl Iterator<Item = io::Result<OsString>> {
    let unlisted = UNLISTED.get();
    UNLISTED.set(unlisted.map(|asked| asked + 1));
    let breaks_off = unlisted.map(|_| 0).or_else(|| BREAKS_OFF.with(|all| all.borrow_mut().pop_front()));
    let failure = breaks_off.map(|_| Err(io::Error::from(io::ErrorKind::Other)));
    entries.take(breaks_off.unwrap_or(usize::MAX)).chain(failure)
}

pub struct Root(pub PathBuf);

impl Drop for Root {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[allow(clippy::unwrap_used)]
pub fn root(name: &str) -> (Root, ResolvedDataLayout, Arc<Counting>) {
    let path = std::env::temp_dir().join(format!("cp-storage-unit-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&path);
    let layout =
        resolve_data_layout(&DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(path.clone()).unwrap() })
            .unwrap();
    (Root(path), layout, Arc::new(Counting::default()))
}

/// Puts something that is no file in the place of the one at `path`, so that nobody can say what it held, until the
/// answer is called.
#[allow(clippy::unwrap_used)]
pub fn out_of_reach(path: &Path) -> impl FnOnce() + use<> {
    let (path, aside) = (path.to_path_buf(), path.ancestors().nth(2).unwrap().join("out-of-reach"));
    fs::rename(&path, &aside).unwrap();
    fs::create_dir(&path).unwrap();
    move || {
        fs::remove_dir(&path).unwrap();
        fs::rename(&aside, &path).unwrap();
    }
}

/// The repository root, for published sources and samples.
pub fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

/// Runs `script` with Bun from `packages/ext`, so it imports the published TypeScript sources, with
/// `env` set, and returns the JSON it prints. Bun is found through `BUN`, else on the `PATH`; without it
/// the check fails rather than passing unrun.
#[allow(clippy::unwrap_used, clippy::panic)]
pub fn published_script(script: &str, env: &[(&str, &Path)]) -> serde_json::Value {
    let bun = std::env::var_os("BUN").unwrap_or_else(|| "bun".into());
    let mut command = std::process::Command::new(&bun);
    command.args(["-e", script]).current_dir(repo().join("packages/ext"));
    for (name, value) in env {
        command.env(name, value);
    }
    let output = command.output().unwrap_or_else(|error| panic!("the published sources need Bun ({bun:?}): {error}"));
    assert!(output.status.success(), "script failed: {}", String::from_utf8_lossy(&output.stderr));
    serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|_| panic!("script printed {}", String::from_utf8_lossy(&output.stdout)))
}
