//! What the code of a plugin is prepared with that needs packages of npm, or is written in TypeScript ([`CodeTools`]):
//! the npm and the Node this application carries, in a folder that is gone with the answer. They run as the user does,
//! once that agreed to the code, and only fetch and read: no script of a package runs.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use codepuppy_extensions::conversion::plugin::{Node, Tree};
use codepuppy_extensions::host_code::{CodeTools, HostCodeRefusal, Workplace};
use codepuppy_extensions::mirrors::{DownloadMirrors, NamedByUser, OwnSettings};
use serde_json::Value;

use crate::addon_runners::AddonRunners;
use crate::filesystem::{installed_git, read_named_file};
use crate::network::user_proxy;
use crate::plugin_sources::{OwnFolder, captured};
use crate::process::ProcessSpec;
use crate::proxy::LOOPBACK_HOSTS;
use crate::subprocess::printed_or_complained;
use crate::user_variable;

/// How long npm may take for all a plugin needs, and Node to read what is there.
const FETCH: Duration = Duration::from_secs(600);
const READ: Duration = Duration::from_secs(60);
/// More than either has to say.
const PRINTED: usize = 1024 * 1024;
const SETTINGS_MAX: u64 = 1024 * 1024;
/// What the user tells npm beside its files: from where, by which file, and whom to trust. A package names variables in
/// the settings it brings, so npm gets no others but those the settings of the user name, and these only where the package
/// brings none.
const TOLD: [&str; 9] = [
    "HOME",
    "PATH",
    "npm_config_registry",
    "NPM_CONFIG_REGISTRY",
    "npm_config_userconfig",
    "NPM_CONFIG_USERCONFIG",
    "NODE_EXTRA_CA_CERTS",
    "SSL_CERT_FILE",
    "LANG",
];

/// What a variable of the user says.
type Variable = dyn Fn(&str) -> Option<String> + Send + Sync;

/// [`CodeTools`] with the programs of this application.
pub struct SystemCodeTools {
    /// They are read through before their first use, so not until somebody needs them.
    runners: Box<dyn Fn() -> Option<AddonRunners> + Send + Sync>,
    read_jsonc: fn(&[u8]) -> Option<Value>,
    variable: Box<Variable>,
}

impl SystemCodeTools {
    pub fn new(
        runners: impl Fn() -> Option<AddonRunners> + Send + Sync + 'static,
        read_jsonc: fn(&[u8]) -> Option<Value>,
    ) -> Arc<Self> {
        let variable = |name: &str| user_variable(name)?.into_string().ok();
        Arc::new(Self { runners: Box::new(runners), read_jsonc, variable: Box::new(variable) })
    }
}

/// One folder, with what runs in it.
struct OwnPlace<'a> {
    /// Where it really is: Node names what it finds by that.
    folder: PathBuf,
    runners: AddonRunners,
    mirrors: Option<DownloadMirrors>,
    variable: &'a Variable,
    /// What the settings of the user name, and a folder for those lines of them.
    named: Option<(NamedByUser, OwnFolder)>,
    _own: OwnFolder,
}

fn said(error: &io::Error) -> String {
    error.to_string()
}

/// Puts `tree`, which has no links, into `folder`.
fn unpacked(folder: &Path, tree: &Tree) -> io::Result<()> {
    for (path, node) in tree {
        let path = Path::new(path);
        if !path.components().all(|part| matches!(part, Component::Normal(_))) {
            return Err(io::ErrorKind::InvalidFilename.into());
        }
        let place = folder.join(path);
        match node {
            Node::Folder { .. } => fs::create_dir_all(place)?,
            Node::File { content, .. } => {
                place.parent().map_or(Ok(()), fs::create_dir_all)?;
                fs::write(place, content)?;
            }
            Node::Link { .. } => return Err(io::ErrorKind::InvalidInput.into()),
        }
    }
    Ok(())
}

impl CodeTools for SystemCodeTools {
    fn unpack(&self, tree: &Tree, mirrors: Option<&DownloadMirrors>) -> Result<Box<dyn Workplace + '_>, String> {
        let runners = (self.runners)().ok_or("this application carries no npm")?;
        let own = OwnFolder::create().map_err(|error| said(&error))?;
        let folder = fs::canonicalize(&own.0).map_err(|error| said(&error))?;
        unpacked(&folder, tree).map_err(|error| said(&error))?;
        let file = |path: &Path| String::from_utf8(read_named_file(path, SETTINGS_MAX).ok()?.1).ok();
        let variable = self.variable.as_ref();
        let user = OwnSettings { folder: &folder, variable: &variable, file: &file };
        let mirrors = mirrors.map(|mirrors| mirrors.left_open_by(&user));
        let brings_settings = fs::symlink_metadata(folder.join(".npmrc")).is_ok();
        let alias = folder.file_name().and_then(OsStr::to_str).filter(|_| !brings_settings);
        let named = alias.and_then(|alias| user.named_to_npm(alias)).map(|named| {
            let place = OwnFolder::create()?;
            fs::write(place.0.join("npmrc"), &named.lines)?;
            io::Result::Ok((named, place))
        });
        let named = named.transpose().map_err(|error| said(&error))?;
        Ok(Box::new(OwnPlace { folder, runners, mirrors, variable, named, _own: own }))
    }

    fn read_jsonc(&self, content: &[u8]) -> Option<Value> {
        (self.read_jsonc)(content)
    }
}

impl OwnPlace<'_> {
    fn run(
        &self,
        arguments: &[&OsStr],
        variables: &BTreeMap<String, String>,
        time: Duration,
    ) -> Result<Vec<u8>, String> {
        let spec = ProcessSpec::new(&self.runners.node, &self.folder).inherit_env(&["TMPDIR", "SYSTEMROOT", "TEMP"]);
        let spec = arguments.iter().fold(spec, |spec, argument| spec.arg(argument));
        let spec = variables.iter().fold(spec, |spec, (name, value)| spec.env(name, value));
        printed_or_complained(&spec, time, PRINTED).map_err(|complaint| {
            let complaint = String::from_utf8_lossy(&complaint).trim().to_owned();
            if complaint.is_empty() { String::from("it did not finish in time") } else { complaint }
        })
    }

    /// What npm is told of this computer.
    fn variables(&self) -> BTreeMap<String, String> {
        let own = |name: &&str| Some(((*name).to_owned(), (self.variable)(name)?));
        let mut told: BTreeMap<_, _> = TOLD.iter().filter_map(own).collect();
        if let Ok(Some(proxy)) = user_proxy() {
            let address = proxy.url.expose_secret();
            told.extend(["HTTPS_PROXY", "HTTP_PROXY"].map(|name| (name.to_owned(), address.to_owned())));
            // A registry of the user's own may listen on this computer.
            told.insert(String::from("NO_PROXY"), [LOOPBACK_HOSTS, &proxy.bypass.join(",")].join(","));
        }
        self.mirrors.iter().for_each(|mirrors| mirrors.tell(&mut told));
        // What npm starts for a package that is in a repository hears it only so.
        told.insert(String::from("npm_config_ignore_scripts"), String::from("true"));
        let kept = self.runners.own.join("npm").into_os_string().into_string().ok();
        told.extend(kept.map(|kept| (String::from("npm_config_cache"), kept)));
        if let Some((named, place)) = &self.named {
            // Their own settings count as before, below the lines of them npm can read with these names.
            told.remove("NPM_CONFIG_USERCONFIG");
            let settings =
                [("npm_config_userconfig", &place.0.join("npmrc")), ("npm_config_globalconfig", &named.file)];
            told.extend(
                settings.iter().filter_map(|(name, file)| Some(((*name).to_owned(), file.to_str()?.to_owned()))),
            );
            told.extend(named.variables.iter().map(|(name, says)| (name.clone(), says.expose_secret().clone())));
        }
        told
    }
}

impl Workplace for OwnPlace<'_> {
    fn npm(&self, arguments: &[&str]) -> Result<(), String> {
        let named = |name: &str, value: Option<PathBuf>| {
            let mut text = OsString::from(format!("--{name}="));
            text.push(value.unwrap_or_default());
            text
        };
        // Neither program is one the settings of a package may choose.
        let own =
            [named("prefix", Some(self.folder.clone())), named("git", installed_git()), named("node-options", None)];
        let program = self.runners.npx_cli.with_file_name("npm-cli.js");
        let arguments = arguments.iter().map(OsStr::new).chain(own.iter().map(OsString::as_os_str));
        let arguments: Vec<_> = [program.as_os_str()].into_iter().chain(arguments).collect();
        let ended = self.run(&arguments, &self.variables(), FETCH).map(drop);
        // What a variable of the user says could stand in there.
        ended.map_err(|why| if self.named.is_some() { String::from("npm failed") } else { why })
    }

    fn node(&self, program: &str, arguments: &[&str]) -> Result<String, String> {
        let own = ["--input-type=module", "--no-warnings", "--eval", program, "--"];
        let arguments: Vec<_> = own.iter().chain(arguments).map(OsStr::new).collect();
        self.run(&arguments, &BTreeMap::new(), READ).map(|printed| String::from_utf8_lossy(&printed).into_owned())
    }

    fn tree(&self) -> Result<Tree, HostCodeRefusal> {
        captured(&self.folder).map_err(|error| match error.kind() {
            io::ErrorKind::FileTooLarge => HostCodeRefusal::TooLarge,
            _ => HostCodeRefusal::Unready(said(&error)),
        })
    }
}

#[cfg(all(test, unix))]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
