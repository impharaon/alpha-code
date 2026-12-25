//! A connector that works in an application of this computer: where the application listens now, and what is
//! missing when it cannot be reached (design `connector-local-reach` §4.4).
//!
//! An application is its bundle, by the identifier in it. What listens counts as the application when its program
//! lies in the bundle, unless this app started it itself or commands of an engine could have written the bundle:
//! then the connector would be let to whatever somebody put there.

use std::collections::BTreeSet;

use serde_json::Value;

/// The application a connector works in, as its package names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NeededApp<'a> {
    pub identifier: &'a str,
    /// What the user knows it by.
    pub name: &'a str,
    /// The ports the connector always goes to.
    pub ports: Vec<u16>,
}

impl<'a> NeededApp<'a> {
    /// The one the connector `entry` of a package needs, if it needs one.
    pub fn of(entry: &'a Value) -> Option<Self> {
        let text = |pointer| entry.pointer(pointer).and_then(Value::as_str);
        let ports = entry.get("loopbackPorts").and_then(Value::as_array).into_iter().flatten();
        Some(Self {
            identifier: text("/appEndpoints/bundleId").or_else(|| text("/localApp/bundleId"))?,
            name: text("/localApp/name").or_else(|| text("/sourceName")).unwrap_or_default(),
            ports: ports.filter_map(|port| u16::try_from(port.as_u64()?).ok()).collect(),
        })
    }
}

/// One program that runs for this user, and where it listens on this computer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RunningProgram {
    pub executable: String,
    /// It is this process, or was started by it.
    pub is_ours: bool,
    pub ports: Vec<u16>,
    pub sockets: Vec<String>,
}

/// Where an application listens.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AppPlacesNow {
    pub ports: BTreeSet<u16>,
    pub sockets: BTreeSet<String>,
}

/// How it is with an application a connector works in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AppState {
    Missing,
    Closed,
    /// It is open and does not listen: what the connector needs is switched off in it.
    Silent,
    /// It is open and does not listen, and another program does where the connector expects it.
    Displaced {
        port: u16,
    },
    /// Where it does. One that found its port taken may have gone to the next, which the connector then hears of.
    Listens(AppPlacesNow),
}

impl AppState {
    /// What a connector that needs the application fails at, by the name it goes by where only a label may stand.
    pub const fn fault(&self) -> Option<&'static str> {
        match self {
            Self::Missing => Some("app_missing"),
            Self::Closed => Some("app_closed"),
            Self::Silent => Some("app_silent"),
            Self::Displaced { .. } => Some("app_displaced"),
            Self::Listens(_) => None,
        }
    }
}

/// The folder of the application `executable` is a part of: the outermost bundle, which holds its helpers too.
pub fn bundle_of(executable: &str) -> Option<&str> {
    let mut end = 0;
    for part in executable.split('/') {
        let start = end;
        end += part.len();
        let is_bundle =
            part.len() > 4 && part.get(part.len() - 4..).is_some_and(|end| end.eq_ignore_ascii_case(".app"));
        if start > 0 && is_bundle {
            return executable.get(..end);
        }
        end += 1;
    }
    None
}

/// How it is with one application while `running` runs. `is_it` tells whether a bundle is the application, and
/// `is_installed` whether it is anywhere on this computer. `expected` are the ports the connector always goes to;
/// it is not helped then by a socket the application has for itself.
pub fn state_of(
    running: &[RunningProgram],
    expected: &[u16],
    is_it: impl Fn(&str) -> bool,
    is_installed: impl FnOnce() -> bool,
) -> AppState {
    let is_of_it = |program: &&RunningProgram| !program.is_ours && bundle_of(&program.executable).is_some_and(&is_it);
    let mut own = running.iter().filter(is_of_it).peekable();
    if own.peek().is_none() {
        return if is_installed() { AppState::Closed } else { AppState::Missing };
    }
    let mut now = AppPlacesNow::default();
    for program in own {
        now.ports.extend(program.ports.iter().filter(|port| **port != 0));
        now.sockets.extend(program.sockets.iter().cloned());
    }
    if !now.ports.is_empty() || (expected.is_empty() && !now.sockets.is_empty()) {
        return AppState::Listens(now);
    }
    let is_taken = |port: &&u16| running.iter().any(|program| program.ports.contains(port));
    expected.iter().find(is_taken).map_or(AppState::Silent, |port| AppState::Displaced { port: *port })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use serde_json::json;

    use super::*;

    const APP: &str = "/Applications/Drawing.app";

    fn program(executable: &str, ports: &[u16]) -> RunningProgram {
        RunningProgram { executable: executable.to_owned(), ports: ports.to_vec(), ..RunningProgram::default() }
    }

    #[test]
    fn a_connector_names_the_application_it_works_in() {
        let entry =
            json!({ "sourceName": "blender", "appEndpoints": { "bundleId": "org.blender" }, "loopbackPorts": [9876] });
        let app = NeededApp { identifier: "org.blender", name: "blender", ports: vec![9876] };
        assert_eq!(NeededApp::of(&entry), Some(app));
        let entry = json!({ "sourceName": "draws", "localApp": { "name": "Drawing", "bundleId": "org.drawing" } });
        assert_eq!(
            NeededApp::of(&entry),
            Some(NeededApp { identifier: "org.drawing", name: "Drawing", ports: vec![] })
        );
        assert_eq!(NeededApp::of(&json!({ "sourceName": "draws", "localApp": { "name": "Drawing" } })), None);
    }

    #[test]
    fn a_helper_belongs_to_the_application_it_lies_in() {
        for (executable, bundle) in [
            ("/Applications/Docker.app/Contents/MacOS/com.docker.backend", Some("/Applications/Docker.app")),
            (
                "/Applications/Outer.app/Contents/Helpers/Inner.app/Contents/MacOS/inner",
                Some("/Applications/Outer.app"),
            ),
            ("/Users/me/Drawing.APP/Contents/MacOS/drawing", Some("/Users/me/Drawing.APP")),
            ("/usr/local/bin/node", None),
            ("/opt/.app/bin/node", None),
            ("drawing.app/Contents/MacOS/drawing", None),
        ] {
            assert_eq!(bundle_of(executable), bundle, "{executable}");
        }
    }

    #[test]
    fn an_application_is_reached_where_it_listens_itself_and_what_is_missing_is_told_apart() {
        let state = |running: &[RunningProgram], expected: &[u16], is_installed: bool| {
            state_of(running, expected, |bundle| bundle == APP, || is_installed)
        };
        let own = |ports: &[u16]| program(&format!("{APP}/Contents/MacOS/drawing"), ports);
        let listens = |ports: &[u16]| {
            AppState::Listens(AppPlacesNow { ports: ports.iter().copied().collect(), sockets: BTreeSet::new() })
        };
        let other = program("/usr/local/bin/node", &[9876]);

        assert_eq!(state(&[], &[], false), AppState::Missing);
        assert_eq!(state(std::slice::from_ref(&other), &[], true), AppState::Closed);
        assert_eq!(state(&[own(&[])], &[], true), AppState::Silent);
        assert_eq!(state(&[own(&[]), own(&[5, 4, 0]), own(&[4])], &[], true), listens(&[4, 5]));
        // Another program is where the connector goes, and the application is nowhere, or has gone to the next port.
        assert_eq!(state(&[own(&[]), other.clone()], &[9876], true), AppState::Displaced { port: 9876 });
        assert_eq!(state(&[own(&[9877]), other], &[9876], true), listens(&[9877]));

        // What this app started is not the application, whatever its program is.
        let ours = RunningProgram { is_ours: true, ..own(&[5]) };
        assert_eq!(state(&[ours], &[], true), AppState::Closed);
        let at_a_socket = RunningProgram { sockets: vec!["/tmp/drawing.sock".to_owned()], ..own(&[]) };
        let sockets = BTreeSet::from(["/tmp/drawing.sock".to_owned()]);
        assert_eq!(state(std::slice::from_ref(&at_a_socket), &[9876], true), AppState::Silent);
        assert_eq!(
            state(&[at_a_socket], &[], true),
            AppState::Listens(AppPlacesNow { ports: BTreeSet::new(), sockets })
        );
    }
}
