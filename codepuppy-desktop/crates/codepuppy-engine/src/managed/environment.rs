//! The command line and environment of an engine process.
//!
//! Every shell and tool server the engine starts inherits this environment, so nothing passes
//! unless it is named here. Credentials travel in the start message instead.

use std::ffi::OsString;
use std::path::Path;

use codepuppy_platform::package_managers::{Variables, told_by_the_user};
use codepuppy_platform::proxy::{LOOPBACK_HOSTS, NO_PROXY_VARIABLES, PROXY_VARIABLES, proxy_variables};
use codepuppy_platform::{HostTarget, ProcessSpec, host_target, user_variable};

use super::{ManagedEngineSpec, ManagedNodeRuntime};

/// What the engine, git and the user's shell need of the variables of the user. The names are those of
/// `packages/ext/host/main/sidecar-env.ts`; beside them passes what the user tells their package managers.
const PASSED: &[&str] = &[
    "PATH",
    "USER",
    "LOGNAME",
    "SHELL",
    "TMPDIR",
    "TERM",
    "COLORTERM",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "LC_COLLATE",
    "LC_MESSAGES",
    "LC_MONETARY",
    "LC_NUMERIC",
    "LC_TIME",
    "TZ",
    "GOENV",
    "GOPATH",
    "GOBIN",
    "BUN_INSTALL",
    // The path of a socket.
    "SSH_AUTH_SOCK",
    "NODE_ENV",
    "NODE_OPTIONS",
    "NODE_EXTRA_CA_CERTS",
    "XDG_CONFIG_HOME",
];
/// Without these Node, `cmd.exe` and their children do not run on Windows.
const PASSED_ON_WINDOWS: &[&str] = &["SystemRoot", "COMSPEC", "PATHEXT", "APPDATA", "windir"];

/// What a package manager runs with that this process starts for a shell of the engine.
pub struct OutsideVariables {
    /// Brew and the commands of the extensions: what the shell has, the caches of its tools included.
    pub of_the_engine: Variables,
    /// An installer: the user's own, so that it installs where they would find it.
    pub of_the_user: Variables,
}

/// The environments outside the fence of the engine of `spec`.
pub fn outside_variables(spec: &ManagedEngineSpec) -> OutsideVariables {
    outside(spec, user_variable)
}

fn outside(spec: &ManagedEngineSpec, ambient: impl Fn(&str) -> Option<OsString>) -> OutsideVariables {
    const USERS: [&str; 3] = ["XDG_DATA_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME"];
    let named = |all: Vec<(&'static str, OsString)>| -> Variables {
        all.into_iter().map(|(name, value)| (name.into(), value)).collect()
    };
    let mut of_the_engine = named(variables(spec, &ambient));
    let caches = spec.package_manager_environment.entries();
    of_the_engine.extend(caches.map(|(name, place)| (name.into(), place.into())));
    let mut of_the_user = named(passed(&ambient));
    of_the_user.insert("HOME".into(), spec.home.clone().into());
    of_the_user.extend(USERS.into_iter().filter_map(|name| Some((name.into(), ambient(name)?))));
    OutsideVariables { of_the_engine, of_the_user }
}

/// What passes of the variables of the user, which `ambient` reads.
fn passed(ambient: impl Fn(&str) -> Option<OsString>) -> Vec<(&'static str, OsString)> {
    let system = if host_target() == HostTarget::Windows { PASSED_ON_WINDOWS } else { &[] };
    let named = PASSED.iter().chain(system).filter_map(|name| ambient(name).map(|value| (*name, value)));
    named.chain(told_by_the_user(&ambient)).collect()
}

/// The environment of the engine process; `ambient` reads the variables of the user.
fn variables(spec: &ManagedEngineSpec, ambient: impl Fn(&str) -> Option<OsString>) -> Vec<(&'static str, OsString)> {
    let windows = host_target() == HostTarget::Windows;
    let mut all = passed(|name| {
        let value = ambient(name);
        if name == "PATH" { with_search_tool(value, &spec.entry) } else { value }
    });
    all.push(("HOME", spec.home.clone().into()));
    if windows {
        all.push(("USERPROFILE", spec.home.clone().into()));
    }
    let storage = &spec.bootstrap.paths.engine_storage;
    all.push(("XDG_DATA_HOME", storage.data_home.clone().into()));
    all.push(("XDG_CACHE_HOME", storage.cache_home.clone().into()));
    all.push(("XDG_STATE_HOME", storage.state_home.clone().into()));
    all.push(("OPENCODE_CONFIG_DIR", storage.config.clone().into()));

    // Loopback is never proxied: the engine's own port is there.
    if let Some(port) = spec.bootstrap.egress_proxy_port {
        // The policy proxy is the only way out, so the user's exceptions do not apply either.
        let proxied = proxy_variables(port, spec.egress_credential.as_ref());
        all.extend(proxied.into_iter().map(|(name, value)| (name, value.into())));
    } else {
        all.extend(PROXY_VARIABLES.iter().filter_map(|name| ambient(name).map(|value| (*name, value))));
        for name in NO_PROXY_VARIABLES {
            let mut value = ambient(name).filter(|value| !value.is_empty()).map_or_else(OsString::new, |mut value| {
                value.push(",");
                value
            });
            value.push(LOOPBACK_HOSTS);
            all.push((name, value));
        }
    }
    if let ManagedNodeRuntime::ElectronAsNode(_) = spec.runtime {
        all.push(("ELECTRON_RUN_AS_NODE", "1".into()));
    }
    all
}

/// Where the installation has the search tool the engine works with, beside its entry.
const SEARCH_TOOL: &str = "ripgrep";

/// `path` with the search tool of the installation at `entry` behind everything the user has, if it carries one.
fn with_search_tool(path: Option<OsString>, entry: &Path) -> Option<OsString> {
    let tool = Some(entry.with_file_name(SEARCH_TOOL)).filter(|folder| folder.is_dir());
    let Some(tool) = tool else { return path };
    let own = path.unwrap_or_default();
    let folders = std::env::split_paths(&own).filter(|folder| !folder.as_os_str().is_empty()).chain([tool]);
    std::env::join_paths(folders).ok().or(Some(own))
}

/// The process that runs `bridge` with the engine's entry.
pub(super) fn process(spec: &ManagedEngineSpec, bridge: &str) -> ProcessSpec {
    process_of(spec, bridge, user_variable)
}

/// The same for a user whose variables `ambient` reads.
pub(super) fn process_of(
    spec: &ManagedEngineSpec,
    bridge: &str,
    ambient: impl Fn(&str) -> Option<OsString>,
) -> ProcessSpec {
    let (ManagedNodeRuntime::Node(program) | ManagedNodeRuntime::ElectronAsNode(program)) = &spec.runtime;
    let command = ProcessSpec::new(program, &spec.working_directory)
        .arg("--eval")
        // In front of the script, so that the engine finds nothing new among its arguments.
        .arg(format!("// {}\n{bridge}", spec.root_mark))
        .arg("--")
        .arg(spec.entry.as_os_str());
    // The options of the user are for their own programs: the bridge has them for what the engine starts.
    let of_the_bridge = |name| if name == "NODE_OPTIONS" { "CODEPUPPY_NODE_OPTIONS" } else { name };
    variables(spec, ambient).into_iter().fold(command, |command, (name, value)| command.env(of_the_bridge(name), value))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::super::PackageManagerEnvironment;
    use super::super::tests::spec;
    use super::*;
    use crate::sidecar_wire::tests::storage;

    fn read(all: &[(&str, OsString)], name: &str) -> Option<String> {
        all.iter().find(|(known, _)| *known == name).map(|(_, value)| value.to_str().unwrap().to_owned())
    }

    #[test]
    fn an_engine_inherits_the_named_variables_and_its_own_directories_only() {
        let spec = spec("/u");
        let ambient = [
            ("PATH", "/usr/bin"),
            ("HOME", "/somebody/else"),
            ("XDG_DATA_HOME", "/somebody/else/data"),
            ("OPENCODE_CONFIG_DIR", "/somebody/else/config"),
            ("NO_PROXY", "intranet.example"),
            ("HTTPS_PROXY", "http://proxy.example:3128"),
        ];
        let asked = std::cell::RefCell::new(Vec::new());
        let all = variables(&spec, |name| {
            asked.borrow_mut().push(name.to_owned());
            ambient.iter().find(|(known, _)| *known == name).map(|(_, value)| value.into())
        });
        for name in asked.borrow().iter() {
            let secret = ["KEY", "TOKEN", "SECRET", "PASSWORD", "CREDENTIAL"].iter().any(|word| name.contains(word));
            assert!(!secret && !name.starts_with("CODEPUPPY_"), "{name} must not be passed on");
        }
        assert_eq!(read(&all, "PATH").as_deref(), Some("/usr/bin"));
        assert_eq!(read(&all, "HOME").as_deref(), Some("/u/home"));
        let storage = &spec.bootstrap.paths.engine_storage;
        for (name, path) in [
            ("XDG_DATA_HOME", &storage.data_home),
            ("XDG_CACHE_HOME", &storage.cache_home),
            ("XDG_STATE_HOME", &storage.state_home),
            ("OPENCODE_CONFIG_DIR", &storage.config),
        ] {
            assert_eq!(read(&all, name).as_deref(), path.to_str(), "{name}");
        }
        assert_eq!(read(&all, "HTTPS_PROXY").as_deref(), Some("http://proxy.example:3128"));
        assert_eq!(read(&all, "NO_PROXY").as_deref(), Some("intranet.example,127.0.0.1,localhost,::1"));
        assert_eq!(read(&all, "no_proxy").as_deref(), Some("127.0.0.1,localhost,::1"));
        assert_eq!(read(&all, "ELECTRON_RUN_AS_NODE"), None);
    }

    #[test]
    fn the_search_tool_of_the_installation_comes_behind_whatever_the_user_has() {
        let engine = std::env::temp_dir().join(format!("cp-search-tool-{}", std::process::id()));
        std::fs::create_dir_all(engine.join("ripgrep")).unwrap();
        let entry = engine.join("sidecar.js");
        let tool = engine.join("ripgrep").to_str().unwrap().to_owned();
        let path = |own: Option<&str>, entry: &Path| with_search_tool(own.map(OsString::from), entry);
        assert_eq!(path(Some("/usr/bin:/bin"), &entry), Some(format!("/usr/bin:/bin:{tool}").into()));
        assert_eq!(path(None, &entry), Some(tool.into()));
        std::fs::remove_dir_all(&engine).unwrap();
        assert_eq!(path(Some("/usr/bin"), &entry), Some("/usr/bin".into()), "an installation without one");
    }

    #[test]
    fn the_policy_proxy_replaces_every_proxy_the_user_had() {
        let mut spec = spec("/u");
        spec.bootstrap.egress_proxy_port = Some(47011);
        spec.runtime = ManagedNodeRuntime::ElectronAsNode("/app/Electron".into());
        let all = variables(&spec, |name| Some(format!("ambient {name}").into()));
        for name in PROXY_VARIABLES {
            assert_eq!(read(&all, name).as_deref(), Some("http://127.0.0.1:47011"), "{name}");
        }
        for name in NO_PROXY_VARIABLES {
            assert_eq!(read(&all, name).as_deref(), Some(LOOPBACK_HOSTS), "{name}");
        }
        assert_eq!(read(&all, "ELECTRON_RUN_AS_NODE").as_deref(), Some("1"));
    }

    #[test]
    fn outside_the_fence_an_installer_has_what_the_user_set_and_brew_what_the_engine_has() {
        let mut spec = spec("/u");
        let caches = [(String::from("NPM_CONFIG_CACHE"), String::from("/data/npm"))];
        spec.package_manager_environment = PackageManagerEnvironment::new(caches.into()).unwrap();
        let ambient = |name: &str| {
            let set = ["PATH", "XDG_DATA_HOME", "HTTPS_PROXY", "OPENCODE_CONFIG_DIR", "SECRET"].contains(&name);
            set.then(|| OsString::from(format!("own {name}")))
        };
        let OutsideVariables { of_the_engine, of_the_user } = outside(&spec, ambient);
        let read = |all: &Variables, name: &str| all.get(&OsString::from(name)).cloned();
        for (name, engine, user) in [
            ("PATH", Some("own PATH".into()), Some("own PATH".into())),
            ("HOME", Some("/u/home".into()), Some("/u/home".into())),
            ("XDG_DATA_HOME", Some(storage("/u").data_home.into()), Some("own XDG_DATA_HOME".into())),
            ("NPM_CONFIG_CACHE", Some("/data/npm".into()), None),
            ("SECRET", None, None),
        ] {
            assert_eq!((read(&of_the_engine, name), read(&of_the_user, name)), (engine, user), "{name}");
        }
        assert_eq!(read(&of_the_user, "OPENCODE_CONFIG_DIR"), None);
    }

    #[test]
    fn the_engine_shows_the_policy_proxy_its_own_credential_and_nothing_prints_it() {
        let mut spec = spec("/u");
        spec.bootstrap.egress_proxy_port = Some(47011);
        spec.egress_credential = Some(codepuppy_contracts::primitives::Redacted::new("5e55".repeat(16)));
        let all = variables(&spec, |_| None);
        for name in PROXY_VARIABLES {
            let expected = format!("http://cp:{}@127.0.0.1:47011", "5e55".repeat(16));
            assert_eq!(read(&all, name), Some(expected), "{name}");
        }
        for name in NO_PROXY_VARIABLES {
            assert_eq!(read(&all, name).as_deref(), Some(LOOPBACK_HOSTS), "{name}");
        }
        let printed = format!("{spec:?} {:?}", process(&spec, "bridge"));
        assert!(!printed.contains("5e55"), "{printed}");
    }
}
