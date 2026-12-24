//! The logs as one archive the user can hand on.
//!
//! As in the released client: what was written during the last day, no file above 50 MB and no heap snapshot.
//! It hands the files on as they are. Here every line goes through [`SharedText`] first, and a file that is
//! no text, which nothing can be taken out of, is only named.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use codepuppy_contracts::ports::ClockPort;
use serde::Serialize;

use super::{SystemFailure, files};
use crate::redaction::SharedText;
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
    /// what is there. A folder that does not exist has no logs.
    fn export(
        &self,
        folders: &[(&str, &Path)],
        about: &BTreeMap<&str, String>,
        to: &Path,
    ) -> Result<ExportedLogs, SystemFailure>;
}

/// What an archive holds. `manifest.json` in it says the same.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportedLogs {
    pub files: Vec<String>,
    /// Those that are no text or could not be read.
    pub left_out: Vec<String>,
}

#[derive(Serialize)]
struct Manifest<'a> {
    about: BTreeMap<&'a str, String>,
    #[serde(flatten)]
    logs: &'a ExportedLogs,
}

/// Packs with the archiver of this system. The Windows side has not run yet.
#[derive(Debug)]
pub struct SystemLogArchive<C> {
    scratch: PathBuf,
    clock: C,
}

impl<C: ClockPort> SystemLogArchive<C> {
    /// `scratch` is a folder of the application alone. What is written there has been gone through already,
    /// and does not stay.
    pub fn new(scratch: PathBuf, clock: C) -> Self {
        Self { scratch, clock }
    }

    fn pack(
        &self,
        folders: &[(&str, &Path)],
        about: &BTreeMap<&str, String>,
        to: &Path,
    ) -> Result<ExportedLogs, SystemFailure> {
        let staged = self.scratch.join("staged");
        fs::create_dir_all(&staged)?;
        restrict_directory_to_owner(&self.scratch)?;
        let now = Duration::from_millis(u64::try_from(self.clock.now_utc().epoch_millis()).unwrap_or(0));
        let since = UNIX_EPOCH + now.saturating_sub(WINDOW);
        let mut logs = ExportedLogs::default();
        for (name, folder) in folders {
            for file in recent_below(folder, since) {
                let Ok(inner) = file.strip_prefix(folder) else { continue };
                let place = Path::new(name).join(inner);
                let shown = place.to_string_lossy().replace('\\', "/");
                match File::open(&file).and_then(open_text) {
                    Ok(Some(text)) => {
                        write_scrubbed(text, &staged.join(&place))?;
                        logs.files.push(shown);
                    }
                    Ok(None) | Err(_) => logs.left_out.push(shown),
                }
            }
        }
        let scrubbed = |text: &String| text.lines().map(|line| SharedText::default().scrub(line)).collect();
        let about = about.iter().map(|(name, text)| (*name, scrubbed(text))).collect();
        let manifest = serde_json::to_vec_pretty(&Manifest { about, logs: &logs });
        fs::write(staged.join("manifest.json"), manifest.map_err(|_| SystemFailure::Unknown)?)?;
        let archive = self.scratch.join("packed.zip");
        archive_folder(&staged, &archive)?;
        files::copy_to(&archive, to)?;
        Ok(logs)
    }
}

impl<C: ClockPort> LogArchivePort for SystemLogArchive<C> {
    fn export(
        &self,
        folders: &[(&str, &Path)],
        about: &BTreeMap<&str, String>,
        to: &Path,
    ) -> Result<ExportedLogs, SystemFailure> {
        // One that was broken off may have left something.
        self.clear()?;
        let packed = self.pack(folders, about, to);
        self.clear().and(packed)
    }
}

impl<C> SystemLogArchive<C> {
    fn clear(&self) -> Result<(), SystemFailure> {
        match fs::remove_dir_all(&self.scratch) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error.into()),
            _ => Ok(()),
        }
    }
}

/// The logs below `folder` that were written after `since`, by name. A link is not followed: it may lead to
/// what is no log.
fn recent_below(folder: &Path, since: std::time::SystemTime) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut folders = vec![folder.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
            let Ok(about) = entry.metadata() else { continue };
            let is_recent = about.modified().is_ok_and(|written| written >= since);
            let is_snapshot = entry.path().extension().is_some_and(|extension| extension == "heapsnapshot");
            if about.is_dir() {
                folders.push(entry.path());
            } else if about.is_file() && is_recent && !is_snapshot && about.len() <= LARGEST {
                found.push(entry.path());
            }
        }
    }
    found.sort();
    found
}

/// The lines of `file`, if it is a text.
fn open_text(file: File) -> io::Result<Option<BufReader<File>>> {
    let mut text = BufReader::with_capacity(BEGINNING, file);
    let is_text = !text.fill_buf()?.contains(&0);
    Ok(is_text.then_some(text))
}

fn write_scrubbed(mut text: BufReader<File>, to: &Path) -> io::Result<()> {
    if let Some(folder) = to.parent() {
        fs::create_dir_all(folder)?;
    }
    let mut out = BufWriter::new(File::create(to)?);
    let mut shared = SharedText::default();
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
            let archive = SystemLogArchive::new(self.0.join("scratch"), SystemClock::new());
            let exported = archive.export(&[("host", &host), ("engine", &none)], &about, to);
            assert!(!self.0.join("scratch").exists(), "nothing is left behind");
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
        assert_eq!(exported.left_out, ["host/closed.log", "host/dump.dmp"]);

        let opened = root.0.join("opened");
        let ditto = Command::new("/usr/bin/ditto").args(["-x", "-k"]).args([&to, &opened]).status();
        assert!(ditto.unwrap().success());
        let read = |file: &str| fs::read_to_string(opened.join(file)).unwrap();
        assert_eq!(read("host/main.log"), "started\napiKey=[REDACTED] for [REDACTED]\n已连接\n");
        let engine = read("host/run-1/engine.log");
        assert_eq!(engine, "GET https://[REDACTED]@a.example/v1 failed: Bearer [REDACTED]");
        let manifest: serde_json::Value = serde_json::from_str(&read("manifest.json")).unwrap();
        assert_eq!(manifest["about"], serde_json::json!({ "version": "0.4.0", "user": "[REDACTED]" }));
        assert_eq!(manifest["leftOut"], serde_json::json!(["host/closed.log", "host/dump.dmp"]));
        let mut names: Vec<_> = fs::read_dir(&opened).unwrap().map(|entry| entry.unwrap().file_name()).collect();
        names.sort();
        assert_eq!(names, ["host", "manifest.json"]);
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
}
