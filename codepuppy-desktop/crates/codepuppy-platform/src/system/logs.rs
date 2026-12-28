//! The logs as one archive the user can hand on.
//!
//! As in the released client: what was written during the last day, no file above 50 MB and no heap snapshot.
//! It hands the files on as they are. Here every line goes through [`SharedText`] first, and a file that is
//! no text, which nothing can be taken out of, is only named.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use codepuppy_contracts::ports::ClockPort;
use codepuppy_workspace::FileReplacePort;
use serde::Serialize;

use super::files::CopyPlace;
use super::new_file::{own_names, with_own_name};
use super::{SystemFailure, files};
use crate::redaction::{KnownPrivate, SharedText};
use crate::subprocess::{ToolRun, run, windows_system_tool};
use crate::{HostTarget, host_target, restrict_directory_to_owner};

const WINDOW: Duration = Duration::from_secs(24 * 60 * 60);
const LARGEST: u64 = 50 * 1024 * 1024;
const PACKED_WITHIN: Duration = Duration::from_secs(300);
/// What is looked at to tell a text from anything else.
const BEGINNING: usize = 8 * 1024;

/// Hands the logs on. Used on a lane.
pub trait LogArchivePort: Send + Sync {
    /// Packs the logs of `folders`, each under its name, and `about` into the file `to`, in the place of
    /// what was there. A folder that does not exist has no logs. `Taken`: something came there since the user
    /// chose, and stays.
    fn export(
        &self,
        folders: &[(&str, &Path)],
        about: &BTreeMap<&str, String>,
        to: &CopyPlace,
    ) -> Result<ExportedLogs, SystemFailure>;
}

/// What an archive holds. `manifest.json` in it says the same.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportedLogs {
    pub files: Vec<String>,
    /// Those that are no text or too large, and the files and folders that could not be read.
    pub left_out: Vec<String>,
}

#[derive(Serialize)]
struct Manifest<'a> {
    about: BTreeMap<&'a str, String>,
    #[serde(flatten)]
    logs: &'a ExportedLogs,
}

thread_local! {
    static EXPORT_KNOWN: RefCell<Option<KnownPrivate>> = const { RefCell::new(None) };
}

/// Runs `f` with additional known private values (account names, project folders, data root) applied by
/// [`SystemLogArchive`] on the current thread during diagnostic export.
pub fn with_export_known<R>(known: KnownPrivate, f: impl FnOnce() -> R) -> R {
    struct Reset(Option<KnownPrivate>);
    impl Drop for Reset {
        fn drop(&mut self) {
            EXPORT_KNOWN.with(|slot| *slot.borrow_mut() = self.0.take());
        }
    }
    let previous = EXPORT_KNOWN.with(|slot| slot.borrow_mut().replace(known));
    let _reset = Reset(previous);
    f()
}

/// Packs with the archiver of this system. The Windows side has not run yet.
pub struct SystemLogArchive {
    scratch: PathBuf,
    clock: Arc<dyn ClockPort>,
    store: Option<Arc<dyn FileReplacePort>>,
}

impl SystemLogArchive {
    /// `scratch` is a folder of the application alone, in which every export has one of its own. What is
    /// written there has been gone through already, and does not stay.
    pub fn new(scratch: PathBuf, clock: Arc<dyn ClockPort>) -> Self {
        Self { scratch, clock, store: None }
    }

    pub fn with_store(self, store: Arc<dyn FileReplacePort>) -> Self {
        Self { store: Some(store), ..self }
    }

    /// Has the archive in `own`, a folder nobody else uses, before it is copied to `to`.
    fn pack(
        &self,
        own: &Path,
        folders: &[(&str, &Path)],
        about: &BTreeMap<&str, String>,
        to: &CopyPlace,
    ) -> Result<ExportedLogs, SystemFailure> {
        let staged = own.join("staged");
        fs::create_dir(&staged)?;
        let now = Duration::from_millis(u64::try_from(self.clock.now_utc().epoch_millis()).unwrap_or(0));
        let since = UNIX_EPOCH + now.saturating_sub(WINDOW);
        let mut known = KnownPrivate::from_os();
        if let Some(root) = self.scratch.parent().and_then(Path::parent) {
            known.folders.push(root.to_path_buf());
        }
        for (_, folder) in folders {
            known.folders.push((*folder).to_path_buf());
        }
        EXPORT_KNOWN.with(|slot| {
            if let Some(extra) = slot.borrow().clone() {
                known.merge(extra);
            }
        });
        let mut logs = ExportedLogs::default();
        for (name, folder) in folders {
            let place_of = |found: &Path| {
                let inner = found.strip_prefix(folder).ok().filter(|inner| !inner.as_os_str().is_empty());
                inner.map_or_else(|| PathBuf::from(name), |inner| Path::new(name).join(inner))
            };
            let shown = |found: &Path| place_of(found).to_string_lossy().replace('\\', "/");
            let Recent { files, left_out } = recent_below(folder, since);
            logs.left_out.extend(left_out.iter().map(|left| shown(left)));
            for file in files {
                let (place, shown) = (place_of(&file), shown(&file));
                match File::open(&file).and_then(open_text) {
                    Ok(Some(text)) => {
                        write_scrubbed(text, &staged.join(&place), &known)?;
                        logs.files.push(shown);
                    }
                    Ok(None) | Err(_) => logs.left_out.push(shown),
                }
            }
        }
        let about = about.iter().map(|(name, text)| (*name, scrubbed(text, &known))).collect();
        let manifest = serde_json::to_vec_pretty(&Manifest { about, logs: &logs });
        fs::write(staged.join("manifest.json"), manifest.map_err(|_| SystemFailure::Unknown)?)?;
        let archive = own.join("packed.zip");
        archive_folder(&staged, &archive)?;
        files::copy_to(&archive, to, self.store.as_deref())?;
        Ok(logs)
    }
}

impl LogArchivePort for SystemLogArchive {
    fn export(
        &self,
        folders: &[(&str, &Path)],
        about: &BTreeMap<&str, String>,
        to: &CopyPlace,
    ) -> Result<ExportedLogs, SystemFailure> {
        fs::create_dir_all(&self.scratch)?;
        restrict_directory_to_owner(&self.scratch)?;
        self.clear_what_others_left()?;
        let (own, ()) = with_own_name(&self.scratch, |own| fs::create_dir(own))?;
        let packed = self.pack(&own, folders, about, to);
        fs::remove_dir_all(&own)?;
        packed
    }
}

impl SystemLogArchive {
    /// Exports that were broken off, which ended with their process.
    fn clear_what_others_left(&self) -> io::Result<()> {
        for left in fs::read_dir(&self.scratch)? {
            let left = left?;
            if left.file_name().to_string_lossy().starts_with(&own_names()) {
                continue;
            }
            let is_folder = left.file_type().is_ok_and(|kind| kind.is_dir());
            match if is_folder { fs::remove_dir_all(left.path()) } else { fs::remove_file(left.path()) } {
                // Another export that begins now was faster.
                Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
                _ => {}
            }
        }
        Ok(())
    }
}

/// `text` gone through as one: a private key has several lines.
fn scrubbed(text: &str, known: &KnownPrivate) -> String {
    let mut shared = SharedText::with_known(known);
    text.lines().map(|line| shared.scrub(line)).collect::<Vec<_>>().join("\n")
}

/// What is below a folder of logs.
#[derive(Default)]
struct Recent {
    files: Vec<PathBuf>,
    /// The logs above [`LARGEST`], the folders nobody may look into, and what cannot be asked how old it is.
    left_out: Vec<PathBuf>,
}

/// The logs below `folder` that were written after `since`, by name. A link is not followed: it may lead to
/// what is no log. A folder that is not there has none.
fn recent_below(folder: &Path, since: std::time::SystemTime) -> Recent {
    let mut found = Recent::default();
    let mut folders = vec![folder.to_path_buf()];
    while let Some(folder) = folders.pop() {
        let entries = match fs::read_dir(&folder).and_then(Iterator::collect::<io::Result<Vec<_>>>) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(_) => {
                found.left_out.push(folder);
                continue;
            }
            Ok(entries) => entries,
        };
        for path in entries.into_iter().map(|entry| entry.path()) {
            let about = match fs::symlink_metadata(&path) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(_) => {
                    found.left_out.push(path);
                    continue;
                }
                Ok(about) => about,
            };
            let is_recent = about.modified().is_ok_and(|written| written >= since);
            let is_snapshot = path.extension().is_some_and(|extension| extension == "heapsnapshot");
            if about.is_dir() {
                folders.push(path);
            } else if about.is_file() && is_recent && !is_snapshot {
                if about.len() <= LARGEST { &mut found.files } else { &mut found.left_out }.push(path);
            }
        }
    }
    found.files.sort();
    found.left_out.sort();
    found
}

/// The lines of `file`, if it is a text.
fn open_text(file: File) -> io::Result<Option<BufReader<File>>> {
    let mut text = BufReader::with_capacity(BEGINNING, file);
    let is_text = !text.fill_buf()?.contains(&0);
    Ok(is_text.then_some(text))
}

fn write_scrubbed(mut text: BufReader<File>, to: &Path, known: &KnownPrivate) -> io::Result<()> {
    if let Some(folder) = to.parent() {
        fs::create_dir_all(folder)?;
    }
    let mut out = BufWriter::new(File::create(to)?);
    let mut shared = SharedText::with_known(known);
    let mut line = Vec::new();
    while text.read_until(b'\n', &mut line)? > 0 {
        let whole = String::from_utf8_lossy(&line);
        let bare = whole.trim_end_matches(['\n', '\r']);
        out.write_all(shared.scrub(bare).as_bytes())?;
        out.write_all(whole[bare.len()..].as_bytes())?;
        line.clear();
    }
    out.into_inner().map_err(io::IntoInnerError::into_error)?.sync_all()
}

/// Packs what is in `folder` into the new file `archive`.
fn archive_folder(folder: &Path, archive: &Path) -> Result<(), SystemFailure> {
    let (program, words, places) = match host_target() {
        HostTarget::MacOs => {
            let words: &[&str] = &["-c", "-k", "--norsrc", "--noextattr", "--noacl"];
            (PathBuf::from("/usr/bin/ditto"), words, vec![folder.as_os_str(), archive.as_os_str()])
        }
        HostTarget::Windows => {
            let places = vec![archive.as_os_str(), "-C".as_ref(), folder.as_os_str(), ".".as_ref()];
            (windows_system_tool("tar.exe"), &["-a", "-c", "-f"][..], places)
        }
        HostTarget::Linux | HostTarget::Other => return Err(SystemFailure::Unsupported),
    };
    let args = words.iter().map(AsRef::as_ref).chain(places).map(Into::into).collect();
    match run(ToolRun { program: &program, args, stdin: Vec::new(), timeout: PACKED_WITHIN, stdout_cap: 0 }) {
        Ok(packed) if packed.status.success() => Ok(()),
        _ => Err(SystemFailure::Unknown),
    }
}

#[cfg(test)]
#[cfg(target_os = "macos")]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;
    use std::time::SystemTime;

    use super::*;
    use crate::SystemClock;

    struct Root(PathBuf);

    impl Root {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!("codepuppy-logs-{name}-{}", std::process::id()));
            fs::create_dir_all(root.join("host/run-1")).unwrap();
            Self(root)
        }

        fn write(&self, file: &str, bytes: impl AsRef<[u8]>) -> File {
            fs::write(self.0.join(file), bytes).unwrap();
            File::options().write(true).open(self.0.join(file)).unwrap()
        }

        fn export(&self, to: &Path) -> Result<ExportedLogs, SystemFailure> {
            let (host, none) = (self.0.join("host"), self.0.join("none"));
            let about = BTreeMap::from([("version", String::from("0.4.0")), ("user", String::from("13800138000"))]);
            let archive = SystemLogArchive::new(self.0.join("scratch"), Arc::new(SystemClock::new()));
            let to = CopyPlace::chosen_now(to.to_owned());
            let exported = archive.export(&[("host", &host), ("engine", &none)], &about, &to);
            assert_eq!(fs::read_dir(self.0.join("scratch")).unwrap().count(), 0, "nothing is left behind");
            exported
        }
    }

    impl Drop for Root {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).ok();
        }
    }

    #[test]
    fn an_archive_holds_the_logs_of_a_day_without_what_nobody_else_may_read() {
        let root = Root::new("day");
        root.write("host/main.log", "started\napiKey=abc123 for 13800138000\n已连接\n");
        root.write("host/run-1/engine.log", "GET https://ann:pw@a.example/v1 failed: Bearer tok-1");
        root.write("host/dump.dmp", b"MDMP\0\0sk-ant-0123456789".as_slice());
        root.write("host/page.heapsnapshot", "{}");
        root.write("host/endless.log", "x").set_len(LARGEST + 1).unwrap();
        let old = SystemTime::now() - WINDOW - Duration::from_secs(60);
        root.write("host/yesterday.log", "x").set_modified(old).unwrap();
        root.write("secrets.json", "{}");
        std::os::unix::fs::symlink(root.0.join("secrets.json"), root.0.join("host/linked.log")).unwrap();
        root.write("host/closed.log", "x").set_permissions(fs::Permissions::from_mode(0o000)).unwrap();

        let to = root.0.join("日志.zip");
        fs::write(&to, "an older one").unwrap();
        let exported = root.export(&to).unwrap();
        assert_eq!(exported.files, ["host/main.log", "host/run-1/engine.log"]);
        assert_eq!(exported.left_out, ["host/endless.log", "host/closed.log", "host/dump.dmp"]);

        let opened = root.0.join("opened");
        let ditto = Command::new("/usr/bin/ditto").args(["-x", "-k"]).args([&to, &opened]).status();
        assert!(ditto.unwrap().success());
        let read = |file: &str| fs::read_to_string(opened.join(file)).unwrap();
        assert_eq!(read("host/main.log"), "started\napiKey=[REDACTED] for [REDACTED]\n已连接\n");
        let engine = read("host/run-1/engine.log");
        assert_eq!(engine, "GET https://[REDACTED]@a.example/v1 failed: Bearer [REDACTED]");
        let manifest: serde_json::Value = serde_json::from_str(&read("manifest.json")).unwrap();
        assert_eq!(manifest["about"], serde_json::json!({ "version": "0.4.0", "user": "[REDACTED]" }));
        assert_eq!(manifest["leftOut"], serde_json::json!(exported.left_out));
        let mut names: Vec<_> = fs::read_dir(&opened).unwrap().map(|entry| entry.unwrap().file_name()).collect();
        names.sort();
        assert_eq!(names, ["host", "manifest.json"]);
    }

    #[test]
    fn an_archive_leaves_no_user_name_project_path_or_file_name_anywhere() {
        let root = Root::new("redacted-paths");
        root.write(
            "host/main.log",
            "failed at /Users/zora_kestrel/nebula-ledger/quarterly-plan.md:12: for zora.kestrel@acme.example\n",
        );
        root.write(
            "host/run-1/engine.log",
            r#"{"cwd":"/Users/zora_kestrel/nebula-ledger","file":"quarterly-plan.md","user":"zora_kestrel"}"#,
        );
        let to = root.0.join("diag.zip");
        let (host, none) = (root.0.join("host"), root.0.join("none"));
        let about = BTreeMap::from([
            ("version", String::from("0.4.0")),
            ("account", String::from("zora.kestrel@acme.example")),
            ("workspace", String::from("/Users/zora_kestrel/nebula-ledger")),
        ]);
        let archive = SystemLogArchive::new(root.0.join("scratch"), Arc::new(SystemClock::new()));
        archive.export(&[("host", &host), ("engine", &none)], &about, &CopyPlace::chosen_now(to.clone())).unwrap();

        let opened = root.0.join("opened");
        let ditto = Command::new("/usr/bin/ditto").args(["-x", "-k"]).args([&to, &opened]).status();
        assert!(ditto.unwrap().success());
        for rel in ["host/main.log", "host/run-1/engine.log", "manifest.json"] {
            let text = fs::read_to_string(opened.join(rel)).unwrap();
            for leak in ["zora_kestrel", "zora.kestrel@acme.example", "nebula-ledger", "quarterly-plan.md"] {
                assert!(!text.contains(leak), "{rel} leaked {leak:?}:\n{text}");
            }
        }
        assert!(fs::read_to_string(opened.join("host/main.log")).unwrap().contains("[REDACTED]:12:"));
    }

    #[test]
    fn a_place_that_cannot_be_written_says_so_and_gets_nothing() {
        let root = Root::new("closed");
        root.write("host/main.log", "started\n");
        let closed = root.0.join("closed");
        fs::create_dir(&closed).unwrap();
        fs::set_permissions(&closed, fs::Permissions::from_mode(0o500)).unwrap();
        assert_eq!(root.export(&closed.join("a.zip")), Err(SystemFailure::NotPermitted));
        assert_eq!(root.export(&root.0.join("gone/a.zip")), Err(SystemFailure::Gone));
        assert_eq!(fs::read_dir(&closed).unwrap().count(), 0);
    }

    #[test]
    fn two_exports_at_once_hand_on_their_own_logs() {
        let roots = ["one", "two"].map(Root::new);
        for (at, root) in roots.iter().enumerate() {
            // Enough for both to be under way together.
            for file in 0..60 {
                root.write(&format!("host/{at}-{file}.log"), format!("written by {at}\n").repeat(2_000));
            }
        }
        let scratch = roots[0].0.join("scratch");
        let exported: Vec<ExportedLogs> = std::thread::scope(|scope| {
            let started = roots.each_ref().map(|root| {
                let archive = SystemLogArchive::new(scratch.clone(), Arc::new(SystemClock::new()));
                let (host, to) = (root.0.join("host"), CopyPlace::chosen_now(root.0.join("logs.zip")));
                scope.spawn(move || archive.export(&[("host", host.as_path())], &BTreeMap::new(), &to).unwrap())
            });
            started.into_iter().map(|one| one.join().unwrap()).collect()
        });
        for (root, exported) in roots.iter().zip(&exported) {
            let opened = root.0.join("opened");
            let ditto =
                Command::new("/usr/bin/ditto").args(["-x", "-k"]).args([&root.0.join("logs.zip"), &opened]).status();
            assert!(ditto.unwrap().success());
            let mut names: Vec<String> = fs::read_dir(opened.join("host"))
                .unwrap()
                .map(|entry| format!("host/{}", entry.unwrap().file_name().to_string_lossy()))
                .collect();
            names.sort();
            assert_eq!((names.len(), &names), (60, &exported.files), "it holds what it says");
        }
        assert_eq!(fs::read_dir(&scratch).unwrap().count(), 0, "nothing is left behind");
    }

    #[test]
    fn a_folder_that_cannot_be_read_is_named_as_left_out() {
        let root = Root::new("unreadable");
        root.write("host/main.log", "started\n");
        root.write("host/run-1/engine.log", "started\n");
        let opens = |folder: &str, mode| {
            fs::set_permissions(root.0.join(folder), fs::Permissions::from_mode(mode)).unwrap();
        };
        let exported = |folder: &str| {
            opens(folder, 0o000);
            let exported = root.export(&root.0.join("logs.zip"));
            opens(folder, 0o700);
            exported.unwrap()
        };
        let within = exported("host/run-1");
        assert_eq!((within.files, within.left_out), (vec!["host/main.log".into()], vec!["host/run-1".into()]));
        let whole = exported("host");
        assert_eq!((whole.files, whole.left_out), (Vec::new(), vec![String::from("host")]));
    }

    #[test]
    fn a_text_about_the_application_is_gone_through_as_a_whole() {
        let root = Root::new("about");
        let key = "seen:\n-----BEGIN PRIVATE KEY-----\nMIIEvgIBADAN\n-----END PRIVATE KEY-----\nend";
        let about = BTreeMap::from([("diagnosis", key.to_owned())]);
        let to = root.0.join("logs.zip");
        let archive = SystemLogArchive::new(root.0.join("scratch"), Arc::new(SystemClock::new()));
        archive.export(&[], &about, &CopyPlace::chosen_now(to.clone())).unwrap();
        let opened = root.0.join("opened");
        let ditto = Command::new("/usr/bin/ditto").args(["-x", "-k"]).args([&to, &opened]).status();
        assert!(ditto.unwrap().success());
        let manifest: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(opened.join("manifest.json")).unwrap()).unwrap();
        assert_eq!(manifest["about"]["diagnosis"], "seen:\n[REDACTED]\n\n\nend");
    }
}
