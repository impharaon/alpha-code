//! The proxy the user sends the traffic of this computer through: what leaves the fence of an engine goes
//! that way, as every other program the user starts does (`network-egress-upstream.ts`).

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use codepuppy_contracts::primitives::Redacted;

use crate::subprocess::{ToolRun, run};
use crate::{HostTarget, host_target};

/// Tells the settings of the network that are in force on macOS.
const SETTINGS_TOOL: &str = "/usr/sbin/scutil";
/// It answers in a few milliseconds. What asks for the proxy goes on without one after that.
const SETTINGS_WITHIN: Duration = Duration::from_secs(1);
const SETTINGS_CAP: usize = 64 * 1024;

/// The proxy of the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserProxy {
    /// Its address, which may hold a name and a password.
    pub url: Redacted<String>,
    /// The hosts that are reached without it, each as `NO_PROXY` names it.
    pub bypass: Vec<String>,
}

/// The proxy the variables of this process name, as a terminal of the user has them; without any, the one
/// the user set up in macOS. `None` when there is none, or one only a program with a resolver of its own can
/// use: a script that finds the proxy for each address, or SOCKS alone. It may take a moment.
pub fn user_proxy() -> Option<UserProxy> {
    let read = |name: &str| std::env::var(name).ok();
    of_variables(read).or_else(|| if host_target() == HostTarget::MacOs { of_settings(&settings()?) } else { None })
}

/// One address serves both kinds of connections: that of the encrypted ones, which nearly all are.
fn of_variables(read: impl Fn(&str) -> Option<String>) -> Option<UserProxy> {
    let set = |name: &str| read(name).map(|value| value.trim().to_owned()).filter(|value| !value.is_empty());
    let either = |upper: &str| set(upper).or_else(|| set(&upper.to_ascii_lowercase()));
    let url = ["HTTPS_PROXY", "ALL_PROXY", "HTTP_PROXY"].into_iter().find_map(either)?;
    let bypass = either("NO_PROXY").unwrap_or_default();
    let bypass = bypass.split([',', ' ']).filter(|host| !host.is_empty()).map(str::to_owned).collect();
    Some(UserProxy { url: Redacted::new(url), bypass })
}

fn settings() -> Option<String> {
    let tool = ToolRun {
        program: Path::new(SETTINGS_TOOL),
        args: vec!["--proxy".into()],
        stdin: Vec::new(),
        timeout: SETTINGS_WITHIN,
        stdout_cap: SETTINGS_CAP,
    };
    let output = run(tool).ok().filter(|output| output.status.success() && !output.truncated)?;
    String::from_utf8(output.stdout).ok()
}

/// What `scutil --proxy` prints: one `name : value` in a line, and the exceptions numbered from 0.
fn of_settings(printed: &str) -> Option<UserProxy> {
    let lines = printed.lines().filter_map(|line| line.trim().split_once(" : "));
    let settings: BTreeMap<&str, &str> = lines.collect();
    let of_kind = |kind: &str| {
        let read = |part: &str| settings.get(format!("{kind}{part}").as_str()).copied();
        let host = read("Proxy").filter(|host| read("Enable") == Some("1") && !host.is_empty())?;
        let port = read("Port")?.parse::<u16>().ok().filter(|port| *port != 0)?;
        let host = if host.contains(':') { format!("[{host}]") } else { host.to_owned() };
        Some(format!("http://{host}:{port}"))
    };
    let url = of_kind("HTTPS").or_else(|| of_kind("HTTP"))?;
    let exceptions = (0..).map_while(|at: usize| settings.get(at.to_string().as_str()));
    // `NO_PROXY` has a domain with everything in it as `.local`, and no word for every plain name.
    let bypass = exceptions.filter(|host| **host != "<local>").map(|host| host.trim_start_matches('*').to_owned());
    Some(UserProxy { url: Redacted::new(url), bypass: bypass.filter(|host| !host.is_empty()).collect() })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// `scutil --proxy` of macOS 26.3.1 on 2026-12-24, with the proxy of the system settings switched on.
    const PRINTED: &str = "<dictionary> {
  ExceptionsList : <array> {
    0 : 127.0.0.1
    1 : 192.168.0.0/16
    2 : 10.0.0.0/8
    3 : 172.16.0.0/12
    4 : localhost
    5 : *.local
    6 : *.crashlytics.com
    7 : <local>
  }
  FTPPassive : 1
  HTTPEnable : 1
  HTTPPort : 7897
  HTTPProxy : 127.0.0.1
  HTTPSEnable : 1
  HTTPSPort : 7897
  HTTPSProxy : 127.0.0.1
  ProxyAutoConfigEnable : 0
  SOCKSEnable : 1
  SOCKSPort : 7897
  SOCKSProxy : 127.0.0.1
}
";

    fn shown(proxy: Option<UserProxy>) -> Option<(String, Vec<String>)> {
        proxy.map(|proxy| (proxy.url.expose_secret().clone(), proxy.bypass))
    }

    #[test]
    fn the_settings_of_macos_name_the_proxy_and_what_is_reached_without_it() {
        let bypass =
            ["127.0.0.1", "192.168.0.0/16", "10.0.0.0/8", "172.16.0.0/12", "localhost", ".local", ".crashlytics.com"];
        let bypass = bypass.map(str::to_owned).to_vec();
        assert_eq!(shown(of_settings(PRINTED)), Some((String::from("http://127.0.0.1:7897"), bypass.clone())));
        let switched_off =
            PRINTED.replace("HTTPSEnable : 1", "HTTPSEnable : 0").replace("HTTPPort : 7897", "HTTPPort : 8080");
        assert_eq!(shown(of_settings(&switched_off)), Some((String::from("http://127.0.0.1:8080"), bypass)));
        assert_eq!(of_settings(&switched_off.replace("HTTPEnable : 1", "HTTPEnable : 0")), None, "SOCKS alone");
        assert_eq!(of_settings("<dictionary> {\n}\n"), None);
    }

    #[test]
    fn a_proxy_of_the_variables_comes_before_that_of_the_settings() {
        let of = |set: &[(&str, &str)]| {
            shown(of_variables(|name| {
                set.iter().find(|(known, _)| *known == name).map(|(_, value)| (*value).to_owned())
            }))
        };
        let proxy =
            |url: &str, bypass: &[&str]| Some((url.to_owned(), bypass.iter().map(|host| (*host).to_owned()).collect()));
        let clash = [("http_proxy", "http://h:1"), ("https_proxy", "http://s:2"), ("all_proxy", "socks5://a:3")];
        assert_eq!(of(&clash), proxy("http://s:2", &[]));
        assert_eq!(
            of(&[("HTTP_PROXY", "http://h:1"), ("no_proxy", "intranet.example, .corp")]),
            proxy("http://h:1", &["intranet.example", ".corp"])
        );
        assert_eq!(of(&[("HTTPS_PROXY", " "), ("NO_PROXY", "x")]), None);
    }
}
