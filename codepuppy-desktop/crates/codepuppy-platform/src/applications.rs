//! The applications of this computer by the identifier in their bundle. What a bundle says of itself counts;
//! where it lies and what its file is called are only hints for the search.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, SystemTime};
use std::{fs, io};

use crate::subprocess::{ToolRun, run};
use crate::{HostTarget, host_target};

/// Reads one value of a property list, whatever form it is in.
const PROPERTY_LISTS: &str = "/usr/bin/plutil";
/// The index of the system.
const SPOTLIGHT: &str = "/usr/bin/mdfind";
const OPENER: &str = "/usr/bin/open";
const TOLD_WITHIN: Duration = Duration::from_secs(5);
/// The system says that it began to open an application, not that it is open.
const OPENS_WITHIN: Duration = Duration::from_secs(10);
/// More than the paths of all copies of one application.
const PRINTED_CAP: usize = 256 * 1024;

/// Reads bundles, and remembers each until its description changes.
pub struct Applications {
    /// Where applications are put.
    folders: Vec<PathBuf>,
    /// Whether the index of the system is asked, which knows of every folder of this computer.
    is_indexed: bool,
    known: Mutex<HashMap<PathBuf, (SystemTime, Option<String>)>>,
}

impl Applications {
    /// For the user whose home is `home`.
    pub fn new(home: &Path) -> Self {
        let folders = vec![PathBuf::from("/Applications"), home.join("Applications")];
        Self { folders, is_indexed: true, known: Mutex::default() }
    }

    /// Those in `folder`, and no others.
    pub fn only_in(folder: PathBuf) -> Self {
        Self { folders: vec![folder], is_indexed: false, known: Mutex::default() }
    }

    /// The identifier `bundle` has. `None` for what is no application; an error when what it says of itself could not
    /// be read, which is not remembered.
    pub fn identifier(&self, bundle: &Path) -> io::Result<Option<String>> {
        let description = bundle.join("Contents").join("Info.plist");
        let written = match fs::metadata(&description).and_then(|file| file.modified()) {
            Err(error) if matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory) => {
                return Ok(None);
            }
            written => written?,
        };
        let known = self.known.lock().unwrap_or_else(PoisonError::into_inner).get(bundle).cloned();
        if let Some((_, identifier)) = known.filter(|(at, _)| *at == written) {
            return Ok(identifier);
        }
        let identifier = value(fs::read(&description)?, "CFBundleIdentifier")?;
        let mut known = self.known.lock().unwrap_or_else(PoisonError::into_inner);
        known.insert(bundle.to_owned(), (written, identifier.clone()));
        Ok(identifier)
    }

    /// Whether a copy of the application `identifier` that `counts` is on this computer. `name` is what its file may be
    /// called where the index does not know of it. `None` when none was found and not everything could be read.
    pub fn is_installed(&self, identifier: &str, name: &str, counts: impl Fn(&Path) -> bool) -> Option<bool> {
        let plain = |byte: u8| byte.is_ascii_alphanumeric() || b".-".contains(&byte);
        if host_target() != HostTarget::MacOs || !identifier.bytes().all(plain) {
            return Some(false);
        }
        let indexed = if self.is_indexed { indexed(identifier) } else { Ok(Vec::new()) };
        let mut is_all_read = indexed.is_ok();
        let file = format!("{name}.app");
        let usual = self.folders.iter().map(|folder| folder.join(&file));
        for place in indexed.unwrap_or_default().into_iter().chain(usual) {
            match self.identifier(&place) {
                Ok(found) if found.as_deref() == Some(identifier) && counts(&place) => return Some(true),
                Ok(_) => {}
                Err(_) => is_all_read = false,
            }
        }
        is_all_read.then_some(false)
    }

    /// Opens the application `identifier` behind what the user looks at. `false` when the system did not.
    pub fn open_behind(identifier: &str) -> bool {
        let opened = || ran(OPENER, &["-g", "-b", identifier], Vec::new(), OPENS_WITHIN);
        host_target() == HostTarget::MacOs && matches!(opened(), Ok(Some(_)))
    }
}

/// What the property list `described` has for `key`.
fn value(described: Vec<u8>, key: &str) -> io::Result<Option<String>> {
    let printed = ran(PROPERTY_LISTS, &["-extract", key, "raw", "-o", "-", "-"], described, TOLD_WITHIN)?;
    Ok(printed.map(|printed| printed.trim().to_owned()).filter(|value| !value.is_empty()))
}

fn indexed(identifier: &str) -> io::Result<Vec<PathBuf>> {
    let asked = format!("kMDItemCFBundleIdentifier == \"{identifier}\"");
    let printed = ran(SPOTLIGHT, &[&asked], Vec::new(), TOLD_WITHIN)?;
    let printed = printed.ok_or_else(|| io::Error::other("the index was not searched"))?;
    Ok(printed.lines().map(str::trim).filter(|line| line.ends_with(".app")).map(PathBuf::from).collect())
}

/// What `program` prints of what it was `given`, `None` when it said that it cannot do what it was asked. An error when
/// it did not come to say anything.
fn ran(program: &str, args: &[&str], given: Vec<u8>, within: Duration) -> io::Result<Option<String>> {
    let args = args.iter().map(OsString::from).collect();
    let tool = ToolRun { program: Path::new(program), args, stdin: given, timeout: within, stdout_cap: PRINTED_CAP };
    let ended = run(tool).map_err(|error| io::Error::other(format!("{error:?}")))?;
    if ended.truncated || ended.status.code().is_none() {
        return Err(io::Error::other("it did not say all of it"));
    }
    Ok(ended.status.success().then_some(ended.stdout).and_then(|printed| String::from_utf8(printed).ok()))
}
