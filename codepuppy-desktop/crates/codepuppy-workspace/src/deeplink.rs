//! `codepuppy://` deep links: a closed set of typed routes and the queue that holds them until a
//! window can take them.
//!
//! Grammar: `codepuppy://<route>[/<path>][?<name>=<value>&...]` with percent-encoded values.
//!
//! | Link | Route |
//! | --- | --- |
//! | `codepuppy://chat?directory=…&session=…&prompt=…` | [`DeepLinkRoute::OpenChat`] |
//! | `codepuppy://extensions?tab=…&package=…` | [`DeepLinkRoute::OpenExtensions`] |
//! | `codepuppy://automations?id=…&run=…` | [`DeepLinkRoute::OpenAutomations`] |
//! | `codepuppy://settings?section=…` | [`DeepLinkRoute::OpenSettings`] |
//! | `codepuppy://auth/callback?state=…&code=…` | [`DeepLinkRoute::AuthCallback`] |
//!
//! Every parameter is optional except the two of the auth callback; unknown or repeated
//! parameters, other schemes, oversized links, traversal and control characters are refused.
//! The auth callback is never queued: it goes straight to the account flow.

use std::collections::VecDeque;

use codepuppy_contracts::entities::{
    AutomationId, AutomationRunId, CanonicalDirectory, IdError, PackageId, SessionId, WindowId,
};
use codepuppy_contracts::primitives::Redacted;
use serde::Deserialize;
use serde::de::IntoDeserializer;
use serde::de::value::{Error as ValueError, StrDeserializer};

/// Longest accepted link, in bytes.
pub const MAX_DEEP_LINK_BYTES: usize = 4096;
/// Links held while no window is ready.
pub const DEEP_LINK_QUEUE_CAPACITY: usize = 32;

const SCHEME: &str = "codepuppy";

/// Customization Center section a link can open.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ExtensionDeepLinkTab {
    Connectors,
    Skills,
    Agents,
    Packages,
}

/// Settings section a link can open.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SettingsSectionId {
    General,
    Appearance,
    Notifications,
    Shortcuts,
    Account,
    Models,
    ToolsNetwork,
    Memory,
    Runtimes,
    Diagnostics,
}

/// A decoded deep link.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeepLinkRoute {
    OpenChat {
        directory: Option<String>,
        session_id: Option<SessionId>,
        prompt: Option<String>,
    },
    OpenExtensions {
        tab: Option<ExtensionDeepLinkTab>,
        package_id: Option<PackageId>,
    },
    OpenAutomations {
        automation_id: Option<AutomationId>,
        run_id: Option<AutomationRunId>,
    },
    OpenSettings {
        section: Option<SettingsSectionId>,
    },
    /// OAuth/PKCE return. The authorization code is a credential and never prints.
    AuthCallback {
        state: String,
        code: Redacted<String>,
    },
}

/// Why a link was refused. No variant echoes the link: it may carry a credential.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DeepLinkError {
    #[error("the link exceeds {MAX_DEEP_LINK_BYTES} bytes")]
    TooLong,
    #[error("the link does not use the codepuppy scheme")]
    UnsupportedScheme,
    #[error("the link contains a control character or white space")]
    ControlCharacter,
    #[error("the link is malformed")]
    Malformed,
    #[error("the link tries to traverse paths")]
    PathTraversal,
    #[error("the link names no known route")]
    UnknownRoute,
    #[error("the link carries an unknown or repeated parameter")]
    UnknownParameter,
    #[error("the link is missing a required parameter")]
    MissingParameter,
    #[error("a link parameter has an invalid value")]
    InvalidParameter,
    #[error("too many links are waiting for a window")]
    QueueFull,
}

fn hex(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// The link to `run` of `automation`.
pub fn link_to_run(automation: &AutomationId, run: &AutomationRunId) -> String {
    let [id, run] = [automation.as_str(), run.as_str()].map(percent_encode);
    format!("{SCHEME}://automations?id={id}&run={run}")
}

/// What [`percent_decode`] makes `text` of.
fn percent_encode(text: &str) -> String {
    let encoded = |byte: u8| match byte {
        b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => char::from(byte).to_string(),
        _ => format!("%{byte:02X}"),
    };
    text.bytes().map(encoded).collect()
}

/// Strict percent-decoding into UTF-8; `+` stays a plus sign.
pub(crate) fn percent_decode(text: &str) -> Result<String, DeepLinkError> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let (Some(high), Some(low)) =
                (bytes.get(index + 1).copied().and_then(hex), bytes.get(index + 2).copied().and_then(hex))
            else {
                return Err(DeepLinkError::Malformed);
            };
            out.push((high << 4) | low);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(out).map_err(|_| DeepLinkError::Malformed)
}

/// A decoded value: control characters refused, except line breaks and tabs where allowed.
fn decoded_value(raw: &str, multiline: bool) -> Result<String, DeepLinkError> {
    let value = percent_decode(raw)?;
    let allowed = |c: char| multiline && matches!(c, '\n' | '\r' | '\t');
    if value.chars().any(|c| c.is_control() && !allowed(c)) {
        return Err(DeepLinkError::ControlCharacter);
    }
    Ok(value)
}

fn is_traversal(segment: &str) -> bool {
    segment == ".." || segment == "."
}

/// An absolute directory without `.` or `..` segments.
fn directory_value(raw: &str) -> Result<String, DeepLinkError> {
    let value = decoded_value(raw, false)?;
    if value.split(['/', '\\']).any(is_traversal) {
        return Err(DeepLinkError::PathTraversal);
    }
    let normalized = value.replace('\\', "/");
    let drive = normalized.as_bytes();
    let absolute = normalized.starts_with('/')
        || (drive.len() >= 3 && drive[0].is_ascii_alphabetic() && drive[1] == b':' && drive[2] == b'/');
    if absolute { Ok(value) } else { Err(DeepLinkError::InvalidParameter) }
}

/// Decodes one member of a closed, serde-named set (`kebab-case`, exact case).
fn closed<'de, T: Deserialize<'de>>(value: &'de str, refusal: DeepLinkError) -> Result<T, DeepLinkError> {
    let deserializer: StrDeserializer<'de, ValueError> = value.into_deserializer();
    T::deserialize(deserializer).map_err(|_| refusal)
}

fn closed_value<'de, T: Deserialize<'de>>(value: &'de str) -> Result<T, DeepLinkError> {
    closed(value, DeepLinkError::InvalidParameter)
}

/// The routes, named by the first part of the link.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum RouteName {
    Chat,
    Extensions,
    Automations,
    Settings,
    Auth,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum ChatParam {
    Directory,
    Session,
    Prompt,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum ExtensionsParam {
    Tab,
    Package,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum AutomationsParam {
    Id,
    Run,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum SettingsParam {
    Section,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum AuthParam {
    State,
    Code,
}

/// The query of one link, its names decoded into the route's closed parameter set `P`.
struct Query<'a, P> {
    pairs: Vec<(P, &'a str)>,
}

impl<'a, P: Copy + PartialEq + Deserialize<'a>> Query<'a, P> {
    fn parse(query: &'a str) -> Result<Self, DeepLinkError> {
        let mut pairs: Vec<(P, &str)> = Vec::new();
        for pair in query.split('&').filter(|pair| !pair.is_empty()) {
            let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
            let name: P = closed(name, DeepLinkError::UnknownParameter)?;
            if pairs.iter().any(|(seen, _)| *seen == name) {
                return Err(DeepLinkError::UnknownParameter);
            }
            pairs.push((name, value));
        }
        Ok(Self { pairs })
    }

    /// The raw value of `name`; an empty value counts as absent.
    fn raw(&self, name: P) -> Option<&'a str> {
        self.pairs.iter().find(|(seen, _)| *seen == name).map(|(_, value)| *value).filter(|value| !value.is_empty())
    }

    fn text(&self, name: P, multiline: bool) -> Result<Option<String>, DeepLinkError> {
        self.raw(name).map(|raw| decoded_value(raw, multiline)).transpose()
    }

    fn id<T>(&self, name: P, make: impl FnOnce(String) -> Result<T, IdError>) -> Result<Option<T>, DeepLinkError> {
        self.text(name, false)?.map(|value| make(value).map_err(|_| DeepLinkError::InvalidParameter)).transpose()
    }
}

/// The link to the chat `session` in `folder`, or in the folder of the window it lands in.
pub fn link_to_chat(session: &SessionId, folder: Option<&CanonicalDirectory>) -> String {
    let folder = folder.map(|folder| format!("directory={}&", percent_encode(folder.as_str()))).unwrap_or_default();
    format!("{SCHEME}://chat?{folder}session={}", percent_encode(session.as_str()))
}

/// Parses one link into its route.
pub fn parse_deep_link(link: &str) -> Result<DeepLinkRoute, DeepLinkError> {
    if link.len() > MAX_DEEP_LINK_BYTES {
        return Err(DeepLinkError::TooLong);
    }
    let Some((scheme, rest)) = link.split_once("://") else { return Err(DeepLinkError::UnsupportedScheme) };
    if !scheme.eq_ignore_ascii_case(SCHEME) {
        return Err(DeepLinkError::UnsupportedScheme);
    }
    if link.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(DeepLinkError::ControlCharacter);
    }
    if rest.contains('#') {
        return Err(DeepLinkError::Malformed);
    }
    let (target, query) = rest.split_once('?').unwrap_or((rest, ""));
    let (route, path) = match target.find('/') {
        Some(at) => target.split_at(at),
        None => (target, ""),
    };
    if route.contains(['@', ':']) {
        return Err(DeepLinkError::Malformed);
    }
    let mut segments = Vec::new();
    for raw in path.split('/').skip(1) {
        let segment = percent_decode(raw)?;
        if is_traversal(&segment) || segment.contains(['/', '\\']) {
            return Err(DeepLinkError::PathTraversal);
        }
        if segment.chars().any(char::is_control) {
            return Err(DeepLinkError::ControlCharacter);
        }
        segments.push(segment);
    }
    // `codepuppy://chat/` and `codepuppy://chat` are the same link.
    if segments.last().is_some_and(String::is_empty) {
        segments.pop();
    }
    let route = route.to_ascii_lowercase();
    let route: RouteName = closed(&route, DeepLinkError::UnknownRoute)?;
    let bare = segments.is_empty();
    match (route, segments.as_slice()) {
        (RouteName::Chat, _) if bare => {
            let query = Query::parse(query)?;
            Ok(DeepLinkRoute::OpenChat {
                directory: query.raw(ChatParam::Directory).map(directory_value).transpose()?,
                session_id: query.id(ChatParam::Session, SessionId::new)?,
                prompt: query.text(ChatParam::Prompt, true)?,
            })
        }
        (RouteName::Extensions, _) if bare => {
            let query = Query::parse(query)?;
            Ok(DeepLinkRoute::OpenExtensions {
                tab: query.raw(ExtensionsParam::Tab).map(closed_value).transpose()?,
                package_id: query.id(ExtensionsParam::Package, PackageId::new)?,
            })
        }
        (RouteName::Automations, _) if bare => {
            let query = Query::parse(query)?;
            Ok(DeepLinkRoute::OpenAutomations {
                automation_id: query.id(AutomationsParam::Id, AutomationId::new)?,
                run_id: query.id(AutomationsParam::Run, AutomationRunId::new)?,
            })
        }
        (RouteName::Settings, _) if bare => {
            let query = Query::parse(query)?;
            Ok(DeepLinkRoute::OpenSettings {
                section: query.raw(SettingsParam::Section).map(closed_value).transpose()?,
            })
        }
        (RouteName::Auth, [callback]) if callback == "callback" => {
            let query = Query::parse(query)?;
            let state = query.text(AuthParam::State, false)?.ok_or(DeepLinkError::MissingParameter)?;
            let code = query.text(AuthParam::Code, false)?.ok_or(DeepLinkError::MissingParameter)?;
            Ok(DeepLinkRoute::AuthCallback { state, code: Redacted::new(code) })
        }
        _ => Err(DeepLinkError::UnknownRoute),
    }
}

/// Where an ingested link went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ingested {
    /// A window is ready: deliver now.
    Deliver { window: WindowId, route: DeepLinkRoute },
    /// No window is ready yet; it waits in arrival order.
    Queued,
    /// The auth callback, for the account flow; never queued or replayed.
    Auth(DeepLinkRoute),
}

/// Holds links from the OS until a window is ready, then hands each one out exactly once, in
/// arrival order. The newest ready window takes the stream; when it goes, the one before it does.
#[derive(Clone, Debug, Default)]
pub struct DeepLinkQueue {
    pending: VecDeque<DeepLinkRoute>,
    ready: Vec<WindowId>,
}

impl DeepLinkQueue {
    /// The window links currently go to.
    pub fn target(&self) -> Option<WindowId> {
        self.ready.last().copied()
    }

    pub fn pending(&self) -> usize {
        self.pending.len()
    }

    /// Ingests one link from the OS (cold-start argument, second instance or open-url).
    pub fn ingest(&mut self, link: &str) -> Result<Ingested, DeepLinkError> {
        let route = parse_deep_link(link)?;
        if matches!(route, DeepLinkRoute::AuthCallback { .. }) {
            return Ok(Ingested::Auth(route));
        }
        if let Some(window) = self.target() {
            return Ok(Ingested::Deliver { window, route });
        }
        if self.pending.len() >= DEEP_LINK_QUEUE_CAPACITY {
            return Err(DeepLinkError::QueueFull);
        }
        self.pending.push_back(route);
        Ok(Ingested::Queued)
    }

    /// `window` can take links: it becomes the target and receives everything that waited, in
    /// arrival order. What it receives is gone from the queue, so nothing is replayed.
    pub fn mark_ready(&mut self, window: WindowId) -> Vec<DeepLinkRoute> {
        self.ready.retain(|ready| *ready != window);
        self.ready.push(window);
        self.pending.drain(..).collect()
    }

    /// `window` closed or reloaded: links go to the previous ready window, or wait.
    pub fn window_gone(&mut self, window: WindowId) {
        self.ready.retain(|ready| *ready != window);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn the_link_to_a_run_leads_to_it_whatever_its_task_is_called() {
        let (automation, run) =
            (AutomationId::new("日报 & 100%?id=x").unwrap(), AutomationRunId::new("run_0a").unwrap());
        let link = link_to_run(&automation, &run);
        let route = DeepLinkRoute::OpenAutomations { automation_id: Some(automation), run_id: Some(run) };
        assert_eq!(parse_deep_link(&link).unwrap(), route, "{link}");
    }

    #[test]
    fn the_link_to_a_chat_leads_to_it_in_its_folder() {
        let session = SessionId::new("ses_1").unwrap();
        let folder = CanonicalDirectory::new("/Users/me/日报 & 100%").unwrap();
        for folder in [Some(folder), None] {
            let link = link_to_chat(&session, folder.as_ref());
            let directory = folder.map(|folder| folder.as_str().to_owned());
            let route = DeepLinkRoute::OpenChat { directory, session_id: Some(session.clone()), prompt: None };
            assert_eq!(parse_deep_link(&link).unwrap(), route, "{link}");
        }
    }

    #[test]
    fn every_route_parses_into_its_typed_form() {
        assert_eq!(
            parse_deep_link("codepuppy://chat?directory=%2FUsers%2Fa%2Frepo&session=ses_1&prompt=fix%20it%0Aplease")
                .unwrap(),
            DeepLinkRoute::OpenChat {
                directory: Some(String::from("/Users/a/repo")),
                session_id: Some(SessionId::new("ses_1").unwrap()),
                prompt: Some(String::from("fix it\nplease")),
            }
        );
        assert_eq!(
            parse_deep_link("CodePuppy://Chat/").unwrap(),
            DeepLinkRoute::OpenChat { directory: None, session_id: None, prompt: None }
        );
        assert_eq!(
            parse_deep_link("codepuppy://extensions?tab=connectors&package=pkg.docs").unwrap(),
            DeepLinkRoute::OpenExtensions {
                tab: Some(ExtensionDeepLinkTab::Connectors),
                package_id: Some(PackageId::new("pkg.docs").unwrap()),
            }
        );
        assert_eq!(
            parse_deep_link("codepuppy://automations?id=auto_7").unwrap(),
            DeepLinkRoute::OpenAutomations { automation_id: Some(AutomationId::new("auto_7").unwrap()), run_id: None }
        );
        for (section, expected) in [
            ("runtimes", SettingsSectionId::Runtimes),
            ("tools-network", SettingsSectionId::ToolsNetwork),
            ("memory", SettingsSectionId::Memory),
        ] {
            assert_eq!(
                parse_deep_link(&format!("codepuppy://settings?section={section}")).unwrap(),
                DeepLinkRoute::OpenSettings { section: Some(expected) }
            );
        }
        assert_eq!(parse_deep_link("codepuppy://settings").unwrap(), DeepLinkRoute::OpenSettings { section: None });
        assert_eq!(
            parse_deep_link("codepuppy://chat?directory=C%3A%5Cwork%5Crepo").unwrap(),
            DeepLinkRoute::OpenChat { directory: Some(String::from("C:\\work\\repo")), session_id: None, prompt: None }
        );
    }

    #[test]
    fn the_auth_code_is_redacted_and_both_parameters_are_required() {
        let route = parse_deep_link("codepuppy://auth/callback?state=st_1&code=sk-very-secret").unwrap();
        let DeepLinkRoute::AuthCallback { state, code } = &route else { panic!("auth callback") };
        assert_eq!(state, "st_1");
        assert_eq!(code.expose_secret(), "sk-very-secret");
        assert!(!format!("{route:?}").contains("sk-very-secret"), "{route:?}");
        assert_eq!(parse_deep_link("codepuppy://auth/callback?state=st_1"), Err(DeepLinkError::MissingParameter));
        assert_eq!(parse_deep_link("codepuppy://auth/callback?code=x"), Err(DeepLinkError::MissingParameter));
        assert_eq!(parse_deep_link("codepuppy://auth/callback?state=&code=x"), Err(DeepLinkError::MissingParameter));
        assert_eq!(parse_deep_link("codepuppy://auth?state=s&code=c"), Err(DeepLinkError::UnknownRoute));
        assert_eq!(parse_deep_link("codepuppy://auth/other?state=s&code=c"), Err(DeepLinkError::UnknownRoute));
    }

    #[test]
    fn malicious_and_foreign_links_are_refused() {
        let long = format!("codepuppy://chat?prompt={}", "a".repeat(MAX_DEEP_LINK_BYTES));
        let cases: [(&str, DeepLinkError); 20] = [
            (long.as_str(), DeepLinkError::TooLong),
            ("opencode://new-session?directory=%2Frepo", DeepLinkError::UnsupportedScheme),
            ("https://codepuppy.test/chat", DeepLinkError::UnsupportedScheme),
            ("codepuppy:chat", DeepLinkError::UnsupportedScheme),
            ("codepuppy://chat?prompt=a b", DeepLinkError::ControlCharacter),
            ("codepuppy://chat?prompt=a\u{7}", DeepLinkError::ControlCharacter),
            ("codepuppy://chat?session=ses%0A1", DeepLinkError::ControlCharacter),
            ("codepuppy://chat?directory=%2Frepo%2F..%2Fetc", DeepLinkError::PathTraversal),
            ("codepuppy://chat?directory=..%5C..%5Cwindows", DeepLinkError::PathTraversal),
            ("codepuppy://settings/../chat", DeepLinkError::PathTraversal),
            ("codepuppy://settings/%2e%2e", DeepLinkError::PathTraversal),
            ("codepuppy://settings/a%2Fb", DeepLinkError::PathTraversal),
            ("codepuppy://chat?directory=relative%2Fpath", DeepLinkError::InvalidParameter),
            ("codepuppy://chat#frag", DeepLinkError::Malformed),
            ("codepuppy://user@chat", DeepLinkError::Malformed),
            ("codepuppy://chat?prompt=%zz", DeepLinkError::Malformed),
            ("codepuppy://chat?prompt=%ff", DeepLinkError::Malformed),
            ("codepuppy://chat?evil=1", DeepLinkError::UnknownParameter),
            ("codepuppy://chat?prompt=a&prompt=b", DeepLinkError::UnknownParameter),
            ("codepuppy://settings?section=secrets", DeepLinkError::InvalidParameter),
        ];
        for (link, expected) in cases {
            assert_eq!(parse_deep_link(link), Err(expected), "{link}");
        }
        assert_eq!(parse_deep_link("codepuppy://unknown"), Err(DeepLinkError::UnknownRoute));
        assert_eq!(parse_deep_link("codepuppy://chat/extra"), Err(DeepLinkError::UnknownRoute));
        assert_eq!(parse_deep_link("codepuppy://extensions?tab=Connectors"), Err(DeepLinkError::InvalidParameter));
    }

    #[test]
    fn links_wait_for_the_first_ready_window_and_drain_once_in_order() {
        let mut queue = DeepLinkQueue::default();
        assert_eq!(queue.ingest("codepuppy://settings?section=general").unwrap(), Ingested::Queued);
        assert_eq!(queue.ingest("codepuppy://automations").unwrap(), Ingested::Queued);
        let auth = queue.ingest("codepuppy://auth/callback?state=s&code=c").unwrap();
        assert!(matches!(auth, Ingested::Auth(DeepLinkRoute::AuthCallback { .. })), "auth never waits");
        assert_eq!(queue.pending(), 2);

        let drained = queue.mark_ready(WindowId::new(1));
        assert_eq!(
            drained,
            [
                DeepLinkRoute::OpenSettings { section: Some(SettingsSectionId::General) },
                DeepLinkRoute::OpenAutomations { automation_id: None, run_id: None },
            ]
        );
        assert!(queue.mark_ready(WindowId::new(2)).is_empty(), "a second ready window gets no replay");
        assert_eq!(
            queue.ingest("codepuppy://chat").unwrap(),
            Ingested::Deliver {
                window: WindowId::new(2),
                route: DeepLinkRoute::OpenChat { directory: None, session_id: None, prompt: None }
            }
        );
        queue.window_gone(WindowId::new(2));
        assert_eq!(queue.target(), Some(WindowId::new(1)), "the stream falls back to the earlier window");
        queue.window_gone(WindowId::new(1));
        assert_eq!(queue.ingest("codepuppy://chat").unwrap(), Ingested::Queued);
    }

    #[test]
    fn the_cold_start_buffer_is_bounded_and_refuses_rather_than_drops() {
        let mut queue = DeepLinkQueue::default();
        for _ in 0..DEEP_LINK_QUEUE_CAPACITY {
            assert_eq!(queue.ingest("codepuppy://chat").unwrap(), Ingested::Queued);
        }
        assert_eq!(queue.ingest("codepuppy://settings"), Err(DeepLinkError::QueueFull));
        assert_eq!(
            queue.ingest("codepuppy://auth/callback?state=s&code=c").map(|_| ()),
            Ok(()),
            "auth bypasses the buffer"
        );
        assert_eq!(queue.mark_ready(WindowId::new(1)).len(), DEEP_LINK_QUEUE_CAPACITY);
        assert_eq!(queue.ingest("codepuppy://nowhere"), Err(DeepLinkError::UnknownRoute));
    }
}
