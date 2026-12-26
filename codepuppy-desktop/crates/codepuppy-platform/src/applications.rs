//! The applications of this computer by the identifier in their bundle. What a bundle says of itself counts;
//! where it lies and what its file is called are only hints for the search.

use std::collections::HashMap;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, SystemTime};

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

    /// The identifier `bundle` has. `None` for what is no application.
    pub fn identifier(&self, bundle: &Path) -> Option<String> {
        let written = fs::metadata(description(bundle)).and_then(|file| file.modified()).ok()?;
        let known = self.known.lock().unwrap_or_else(PoisonError::into_inner).get(bundle).cloned();
        if let Some((_, identifier)) = known.filter(|(at, _)| *at == written) {
            return identifier;
        }
        let identifier = value(bundle, "CFBundleIdentifier");
        let mut known = self.known.lock().unwrap_or_else(PoisonError::into_inner);
        known.insert(bundle.to_owned(), (written, identifier.clone()));
        identifier
    }

    /// The copies of the application `identifier` on this computer. `name` is what its file may be called where
    /// the index does not know of it.
    pub fn installed(&self, identifier: &str, name: &str) -> Vec<PathBuf> {
        let plain = |byte: u8| byte.is_ascii_alphanumeric() || b".-".contains(&byte);
        if host_target() != HostTarget::MacOs || !identifier.bytes().all(plain) {
            return Vec::new();
        }
        let mut places = if self.is_indexed { indexed(identifier) } else { Vec::new() };
        let file = format!("{name}.app");
        places.extend(self.folders.iter().map(|folder| folder.join(&file)));
        let mut found: Vec<PathBuf> = Vec::new();
        for place in places {
            if !found.contains(&place) && self.identifier(&place).as_deref() == Some(identifier) {
                found.push(place);
            }
        }
        found
    }

    /// Opens the application `identifier` behind what the user looks at. `false` when the system did not.
    pub fn open_behind(identifier: &str) -> bool {
        host_target() == HostTarget::MacOs && ran(OPENER, &["-g", "-b", identifier], OPENS_WITHIN).is_some()
    }
}

fn description(bundle: &Path) -> PathBuf {
    bundle.join("Contents").join("Info.plist")
}

fn value(bundle: &Path, key: &str) -> Option<String> {
    let printed =
        ran(PROPERTY_LISTS, &["-extract", key, "raw", "-o", "-", description(bundle).to_str()?], TOLD_WITHIN)?;
    Some(printed.trim().to_owned()).filter(|value| !value.is_empty())
}

fn indexed(identifier: &str) -> Vec<PathBuf> {
    let printed = ran(SPOTLIGHT, &[&format!("kMDItemCFBundleIdentifier == \"{identifier}\"")], TOLD_WITHIN);
    let printed = printed.unwrap_or_default();
    printed.lines().map(str::trim).filter(|line| line.ends_with(".app")).map(PathBuf::from).collect()
}

/// What `program` prints, when it did what it was asked.
fn ran(program: &str, args: &[&str], within: Duration) -> Option<String> {
    let args = args.iter().map(OsString::from).collect();
    let tool =
        ToolRun { program: Path::new(program), args, stdin: Vec::new(), timeout: within, stdout_cap: PRINTED_CAP };
    let ended = run(tool).ok().filter(|ended| ended.status.success())?;
    String::from_utf8(ended.stdout).ok()
}
