//! A connector that works in an application of this computer: where the application listens now, and what is
//! missing when it cannot be reached (design `connector-local-reach` §4.4).
//!
//! An application is its bundle, by the identifier in it. What listens counts as the application when its program
//! lies in the bundle, unless this app started it itself or commands of an engine could have written the bundle:
//! then the connector would be let to whatever somebody put there.

use std::collections::{BTreeMap, BTreeSet};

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
    /// The system did not say all of it: whose it is, or where it listens.
    pub is_unclear: bool,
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

/// Where a connector is let to on this computer while it starts. For one that `is_contained` that is where `docker`
/// answers, whichever application it needs: it waits for nothing else. Any other is let to where `app` listens. `None`
/// where the system does not say what runs.
pub fn let_to(
    is_contained: bool,
    docker: impl FnOnce() -> Option<String>,
    app: impl FnOnce() -> Option<AppState>,
) -> Option<AppPlacesNow> {
    if is_contained {
        return Some(AppPlacesNow { sockets: docker().into_iter().collect(), ..AppPlacesNow::default() });
    }
    // One that listens nowhere is let to nothing, and the connector says so itself.
    app().map(|state| if let AppState::Listens(places) = state { places } else { AppPlacesNow::default() })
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
/// `is_installed` whether it is anywhere on this computer, each `None` when that could not be read. `expected` are the
/// ports the connector always goes to; it is not helped then by a socket the application has for itself. `None` when
/// what could not be read may be the application: it is let to nothing then, and nothing is said to be missing.
pub fn state_of(
    running: &[RunningProgram],
    expected: &[u16],
    is_it: impl Fn(&str) -> Option<bool>,
    is_installed: impl FnOnce() -> Option<bool>,
) -> Option<AppState> {
    let mut known = BTreeMap::new();
    let (mut is_open, mut is_unclear, mut now) = (false, false, AppPlacesNow::default());
    for program in running.iter().filter(|program| !program.is_ours) {
        let Some(bundle) = bundle_of(&program.executable) else { continue };
        match *known.entry(bundle).or_insert_with(|| is_it(bundle)) {
            Some(true) if !program.is_unclear => {
                is_open = true;
                now.ports.extend(program.ports.iter().filter(|port| **port != 0));
                now.sockets.extend(program.sockets.iter().cloned());
            }
            Some(false) => {}
            Some(true) | None => is_unclear = true,
        }
    }
    if !now.ports.is_empty() || (expected.is_empty() && !now.sockets.is_empty()) {
        return Some(AppState::Listens(now));
    }
    if is_unclear {
        return None;
    }
    if !is_open {
        return is_installed().map(|is_here| if is_here { AppState::Closed } else { AppState::Missing });
    }
    let is_taken = |port: &&u16| running.iter().any(|program| program.ports.contains(port));
    Some(expected.iter().find(is_taken).map_or(AppState::Silent, |port| AppState::Displaced { port: *port }))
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
            state_of(running, expected, |bundle| Some(bundle == APP), || Some(is_installed)).unwrap()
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

    /// Where the system did not say it, the application is let to nothing, and is not said to be closed or missing.
    #[test]
    fn what_could_not_be_read_is_not_said_to_be_missing_and_opens_nothing() {
        let own = program(&format!("{APP}/Contents/MacOS/drawing"), &[5]);
        let unclear = RunningProgram { is_unclear: true, ..own.clone() };
        let (is_it, installed) = (|bundle: &str| Some(bundle == APP), || Some(true));
        assert_eq!(state_of(std::slice::from_ref(&unclear), &[], is_it, installed), None);
        let listens = AppState::Listens(AppPlacesNow { ports: BTreeSet::from([5]), sockets: BTreeSet::new() });
        assert_eq!(state_of(&[unclear, own.clone()], &[], is_it, installed), Some(listens));
        assert_eq!(state_of(&[own], &[], |_| None, installed), None, "which application it is");
        assert_eq!(state_of(&[], &[], is_it, || None), None, "whether it is on this computer");
    }

    /// It never hears of the other: what a container is let to on this computer is not the application it is made for.
    #[test]
    fn a_connector_is_let_to_where_its_application_listens_and_one_in_a_container_to_docker_alone() {
        let sockets =
            |socket: &str| AppPlacesNow { sockets: BTreeSet::from([socket.to_owned()]), ..Default::default() };
        let nobody = || unreachable!("nobody asks for that");
        let listens = || Some(AppState::Listens(sockets("/tmp/app.sock")));
        assert_eq!(let_to(false, nobody, listens), Some(sockets("/tmp/app.sock")));
        for listens_nowhere in [AppState::Missing, AppState::Closed, AppState::Silent, AppState::Displaced { port: 5 }]
        {
            assert_eq!(let_to(false, nobody, || Some(listens_nowhere)), Some(AppPlacesNow::default()));
        }
        assert_eq!(let_to(false, nobody, || None), None, "the system does not say what runs");
        let nobody = || unreachable!("nobody asks for that");
        assert_eq!(let_to(true, || Some(String::from("/docker.sock")), nobody), Some(sockets("/docker.sock")));
        assert_eq!(let_to(true, || None, nobody), Some(AppPlacesNow::default()), "no Docker answers");
    }
}
