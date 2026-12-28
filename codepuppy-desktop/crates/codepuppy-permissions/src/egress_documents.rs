//! The two egress documents of the desktop data root, in the format V1 writes.
//!
//! **Sites** (`EgressSitesDocument` in `network-egress-wire.ts`): the destinations the user allowed for
//! good, one [`EgressGrantRecord`] each. **Passes** (`EgressPass`): one line for every connection that
//! nobody authorised by name and that a session policy let through, and one for what became of it.
//!
//! Both are read strictly. A document this build cannot read is an error and never an empty list, so
//! its owner never writes over it.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use codepuppy_contracts::entities::{CanonicalDirectory, SessionId};

use crate::egress_cua::{EgressDestination, EgressSiteRule, normalize_egress_host};
use crate::press::Needed;
use crate::public_suffix::registered_domain;
use crate::rules::{RuleEffect, SavedAt};

/// The only supported version of the sites document.
pub const EGRESS_SITES_VERSION: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum EgressDocumentError {
    #[error("the egress document cannot be read")]
    Unreadable,
    #[error("this host cannot be remembered as a site")]
    InvalidSite,
}

/// How a site names its hosts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EgressSiteKind {
    /// A registrable domain; V1 lets it cover its subdomains.
    Domain,
    /// Exactly this host.
    Host,
}

/// One remembered site.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "SiteWire")]
pub struct EgressSite {
    kind: EgressSiteKind,
    value: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SiteWire {
    kind: EgressSiteKind,
    value: String,
}

impl TryFrom<SiteWire> for EgressSite {
    type Error = EgressDocumentError;

    fn try_from(wire: SiteWire) -> Result<Self, Self::Error> {
        Self::new(wire.kind, &wire.value)
    }
}

impl EgressSite {
    /// The site that allowing `host` for good covers: the domain its owner registered with every name below it,
    /// or `host` alone where there is none.
    pub fn of(host: &str) -> Result<Self, EgressDocumentError> {
        match registered_domain(host) {
            Some(domain) => Self::new(EgressSiteKind::Domain, domain),
            None => Self::new(EgressSiteKind::Host, host),
        }
    }

    /// A site of a host as it is compared: lower case, no port. An IPv6 address has no spelling the
    /// document accepts.
    pub fn new(kind: EgressSiteKind, host: &str) -> Result<Self, EgressDocumentError> {
        let normal = normalize_egress_host(host).map_err(|_| EgressDocumentError::InvalidSite)?;
        if normal != host || normal.contains(':') {
            return Err(EgressDocumentError::InvalidSite);
        }
        Ok(Self { kind, value: normal })
    }

    pub const fn kind(&self) -> EgressSiteKind {
        self.kind
    }

    pub fn value(&self) -> &str {
        &self.value
    }

    /// The rule this site admits connections by, on every port.
    pub fn rule(&self) -> Result<EgressSiteRule, EgressDocumentError> {
        let rule = match self.kind {
            EgressSiteKind::Domain => EgressSiteRule::whole_site(&self.value),
            EgressSiteKind::Host => EgressSiteRule::new(&self.value, None, RuleEffect::Allow),
        };
        rule.map_err(|_| EgressDocumentError::InvalidSite)
    }
}

/// A site and when the user allowed it.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EgressGrantRecord {
    pub site: EgressSite,
    pub at: SavedAt,
}

/// `YYYY-MM-DDTHH:MM:SS[.mmm]Z`, the only time these documents hold.
fn utc_time(at: &SavedAt) -> bool {
    let text = at.as_str().as_bytes();
    let separators = text.get(10) == Some(&b'T') && matches!(text.get(19), Some(b'.' | b'Z'));
    text.first().is_some_and(u8::is_ascii_digit) && separators && text.len() <= 24 && text.last() == Some(&b'Z')
}

/// The remembered sites.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EgressSitesDocument {
    sites: Vec<EgressGrantRecord>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SitesWire {
    v: u32,
    sites: Vec<EgressGrantRecord>,
}

impl EgressSitesDocument {
    pub fn decode(bytes: &[u8]) -> Result<Self, EgressDocumentError> {
        let wire: SitesWire = serde_json::from_slice(bytes).map_err(|_| EgressDocumentError::Unreadable)?;
        let mut seen = BTreeSet::new();
        let sound = wire.sites.iter().all(|record| utc_time(&record.at) && seen.insert(&record.site));
        if wire.v != EGRESS_SITES_VERSION || !sound {
            return Err(EgressDocumentError::Unreadable);
        }
        Ok(Self { sites: wire.sites })
    }

    pub fn encode(&self) -> Result<Vec<u8>, EgressDocumentError> {
        let wire = SitesWire { v: EGRESS_SITES_VERSION, sites: self.sites.clone() };
        let mut bytes = serde_json::to_vec(&wire).map_err(|_| EgressDocumentError::Unreadable)?;
        bytes.push(b'\n');
        Ok(bytes)
    }

    pub fn sites(&self) -> &[EgressGrantRecord] {
        &self.sites
    }

    /// Remembers `site`; allowing it again only renews its time.
    pub fn remember(&mut self, site: EgressSite, at: SavedAt) {
        self.forget(&site);
        self.sites.push(EgressGrantRecord { site, at });
    }

    /// Which entry an answer needs that allows `site`: the one there is, or one made `at` that time.
    pub fn needs(&self, site: EgressSite, at: SavedAt) -> Needed<EgressGrantRecord> {
        match self.sites.iter().find(|record| record.site == site) {
            Some(there) => Needed { found: vec![there.clone()], ..Needed::default() },
            None => Needed { added: vec![EgressGrantRecord { site, at }], ..Needed::default() },
        }
    }

    /// Adds what of `needed` was not there, unless its site came since.
    pub fn add(&mut self, needed: &Needed<EgressGrantRecord>) {
        for record in &needed.added {
            if !self.sites.iter().any(|there| there.site == record.site) {
                self.sites.push(record.clone());
            }
        }
    }

    /// Takes back what of `added` still stands as it was added.
    pub fn rollback_added(&mut self, added: &Needed<EgressGrantRecord>) -> bool {
        let before = self.sites.len();
        self.sites.retain(|record| !added.added.contains(record));
        self.sites.len() < before
    }

    /// Whether `site` was remembered.
    pub fn forget(&mut self, site: &EgressSite) -> bool {
        let before = self.sites.len();
        self.sites.retain(|record| record.site != *site);
        self.sites.len() < before
    }
}

/// The permission mode of a session that let a connection through.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EgressPassTier {
    Allow,
    Unsandboxed,
}

/// One session of one engine generation, in its directory.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EgressSessionRef {
    pub generation: u64,
    #[serde(rename = "sessionID")]
    pub session: SessionId,
    pub directory: CanonicalDirectory,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EgressPassSession {
    pub session: EgressSessionRef,
    pub tier: EgressPassTier,
}

/// Why connections nobody authorised by name pass now: every session at work runs in a mode that lets
/// them through.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct EgressPassBasis {
    sessions: Vec<EgressPassSession>,
    tier_revision: u64,
}

impl EgressPassBasis {
    /// `None` without a session: then nothing vouches for the connection.
    pub fn new(sessions: Vec<EgressPassSession>, tier_revision: u64) -> Option<Self> {
        (!sessions.is_empty()).then_some(Self { sessions, tier_revision })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
enum PassEvent {
    #[serde(rename = "egress.policy-pass")]
    PolicyPass,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum PassGround {
    AllowAll,
}

/// Which of the sessions opened a connection cannot be told from the connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
enum PassAttribution {
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "DestinationWire")]
struct PassDestination {
    host: String,
    port: u16,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DestinationWire {
    host: String,
    port: u16,
}

impl TryFrom<DestinationWire> for PassDestination {
    type Error = EgressDocumentError;

    fn try_from(wire: DestinationWire) -> Result<Self, Self::Error> {
        EgressDestination::new(&wire.host, wire.port).map_err(|_| EgressDocumentError::Unreadable)?;
        Ok(Self { host: wire.host, port: wire.port })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum PassEnd {
    /// A proxy carries it by its name. That it ends at a public address was not shown.
    Unseen,
}

/// The audit record of one connection a policy let through.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EgressPassRecord {
    event: PassEvent,
    id: String,
    at: SavedAt,
    destination: PassDestination,
    basis: PassGround,
    attribution: PassAttribution,
    sessions: Vec<EgressPassSession>,
    tier_revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    end: Option<PassEnd>,
}

/// The id of connection `number` of the run `run`, sixteen bytes that name it.
fn id_of(run: [u8; 16], number: u64) -> String {
    let hex: String = run.iter().map(|byte| format!("{byte:02x}")).collect();
    let part = |from: usize, to: usize| hex.get(from..to).unwrap_or_default();
    let run = [part(0, 8), part(8, 12), part(12, 16), part(16, 20), part(20, 32)].join("-");
    format!("{run}:{number}")
}

/// `<uuid>:<n>`: the run and the number of the connection in it.
fn pass_id(text: &str) -> bool {
    let Some((run, number)) = text.split_once(':') else { return false };
    let groups: Vec<&str> = run.split('-').collect();
    let lengths = groups.iter().map(|group| group.len()).eq([8, 4, 4, 4, 12]);
    let hex = |byte: u8| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte);
    lengths
        && groups.iter().all(|group| group.bytes().all(hex))
        && !number.is_empty()
        && !number.starts_with('0')
        && number.bytes().all(|byte| byte.is_ascii_digit())
}

impl EgressPassRecord {
    /// The record of connection `number` of the run `run`.
    pub fn new(
        run: [u8; 16],
        number: u64,
        at: SavedAt,
        destination: &EgressDestination,
        basis: &EgressPassBasis,
    ) -> Self {
        Self {
            event: PassEvent::PolicyPass,
            id: id_of(run, number),
            at,
            destination: PassDestination { host: destination.host().to_owned(), port: destination.port() },
            basis: PassGround::AllowAll,
            attribution: PassAttribution::Unknown,
            sessions: basis.sessions.clone(),
            tier_revision: basis.tier_revision,
            end: None,
        }
    }

    /// The same, of a connection whose end nobody here sees.
    #[must_use]
    pub fn to_an_unseen_end(self) -> Self {
        Self { end: Some(PassEnd::Unseen), ..self }
    }

    pub const fn is_end_unseen(&self) -> bool {
        self.end.is_some()
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn host(&self) -> &str {
        &self.destination.host
    }

    pub const fn port(&self) -> u16 {
        self.destination.port
    }

    pub const fn at(&self) -> &SavedAt {
        &self.at
    }

    fn sound(&self) -> bool {
        pass_id(&self.id) && utc_time(&self.at) && !self.sessions.is_empty()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
enum DialEvent {
    #[serde(rename = "egress.connect")]
    Connect,
}

/// What became of a connection that was let through.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EgressDialResult {
    Connected,
    Unreachable,
    TimedOut,
    ProxyUnreachable,
    ProxyRefused,
    ProxyLogin,
    ProxyUnsupported,
    ProxyLoop,
}

/// What became of the connection whose pass has the same id.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EgressDialRecord {
    event: DialEvent,
    id: String,
    result: EgressDialResult,
}

impl EgressDialRecord {
    /// Of connection `number` of the run `run`.
    pub fn new(run: [u8; 16], number: u64, result: EgressDialResult) -> Self {
        Self { event: DialEvent::Connect, id: id_of(run, number), result }
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub const fn result(&self) -> EgressDialResult {
        self.result
    }
}

/// One line of the log.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum EgressLogRecord {
    Pass(EgressPassRecord),
    Dial(EgressDialRecord),
}

impl EgressLogRecord {
    pub const fn as_pass(&self) -> Option<&EgressPassRecord> {
        match self {
            Self::Pass(pass) => Some(pass),
            Self::Dial(_) => None,
        }
    }

    fn sound(&self) -> bool {
        match self {
            Self::Pass(pass) => pass.sound(),
            Self::Dial(dial) => pass_id(&dial.id),
        }
    }

    /// What no other line has.
    fn key(&self) -> (bool, &str) {
        match self {
            Self::Pass(pass) => (true, &pass.id),
            Self::Dial(dial) => (false, &dial.id),
        }
    }
}

/// The lines of a log. An unfinished last one is what a crash left of a write: it is dropped, and everything before
/// it stands.
pub fn read_log(log: &[u8]) -> Result<Vec<EgressLogRecord>, EgressDocumentError> {
    let complete = log.iter().rposition(|byte| *byte == b'\n').map_or(0, |end| end + 1);
    let lines = log.get(..complete).unwrap_or_default().split_inclusive(|byte| *byte == b'\n');
    lines
        .map(|line| serde_json::from_slice::<EgressLogRecord>(line).ok().filter(EgressLogRecord::sound))
        .collect::<Option<_>>()
        .ok_or(EgressDocumentError::Unreadable)
}

/// The passes among them.
pub fn read_passes(log: &[u8]) -> Result<Vec<EgressPassRecord>, EgressDocumentError> {
    Ok(read_log(log)?.iter().filter_map(EgressLogRecord::as_pass).cloned().collect())
}

/// What makes a log hold more.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogLines {
    /// How many bytes of the log are whole records. What follows them goes.
    pub end: usize,
    /// What is written after them.
    pub lines: Vec<u8>,
}

/// The lines that add `records` to `log`; those it holds already are not added again.
pub fn log_lines(log: &[u8], records: &[EgressLogRecord]) -> Result<LogLines, EgressDocumentError> {
    let held = read_log(log)?;
    let known: BTreeSet<_> = held.iter().map(EgressLogRecord::key).collect();
    let end = log.iter().rposition(|byte| *byte == b'\n').map_or(0, |end| end + 1);
    let mut lines = Vec::new();
    for record in records.iter().filter(|record| !known.contains(&record.key())) {
        serde_json::to_writer(&mut lines, record).map_err(|_| EgressDocumentError::Unreadable)?;
        lines.push(b'\n');
    }
    Ok(LogLines { end, lines })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::entities::{AccountEpoch, EngineGeneration};
    use codepuppy_contracts::primitives::EpochFence;

    use super::*;
    use crate::egress_cua::EgressPolicy;

    const AT: &str = "2026-12-22T09:11:45.120Z";

    fn at(text: &str) -> SavedAt {
        SavedAt::parse(text).unwrap()
    }

    fn host(value: &str) -> EgressSite {
        EgressSite::new(EgressSiteKind::Host, value).unwrap()
    }

    #[test]
    fn remembered_sites_read_and_write_as_v1_does() {
        let v1 = concat!(
            r#"{"v":1,"sites":[{"site":{"kind":"domain","value":"example.com"},"at":"2026-09-24T01:02:03.004Z"},"#,
            r#"{"site":{"kind":"host","value":"203.0.113.9"},"at":"2026-09-24T01:02:03Z"}]}"#,
            "\n"
        );
        let mut document = EgressSitesDocument::decode(v1.as_bytes()).unwrap();
        assert_eq!(document.encode().unwrap(), v1.as_bytes());
        document.remember(host("api.example.org"), at(AT));
        document.remember(host("203.0.113.9"), at(AT));
        let order: Vec<&str> = document.sites().iter().map(|record| record.site.value()).collect();
        assert_eq!(order, ["example.com", "api.example.org", "203.0.113.9"], "allowed again, saved once");
        assert!(document.forget(&host("api.example.org")) && !document.forget(&host("api.example.org")));
        assert!(!document.forget(&host("example.com")), "a host is not the domain of the same name");
    }

    #[test]
    fn an_unsound_sites_document_is_an_error_and_not_an_empty_list() {
        let entry = r#"{"site":{"kind":"host","value":"a.dev"},"at":"2026-09-24T01:02:03Z"}"#;
        for bad in [
            String::new(),
            String::from("[]"),
            format!(r#"{{"v":2,"sites":[{entry}]}}"#),
            format!(r#"{{"v":1,"sites":[{entry}],"x":1}}"#),
            format!(r#"{{"v":1,"sites":[{entry},{entry}]}}"#),
            format!(r#"{{"v":1,"sites":[{}]}}"#, entry.replace("03Z", "03+08:00")),
            format!(r#"{{"v":1,"sites":[{}]}}"#, entry.replace("T01:02:03Z", "")),
            format!(r#"{{"v":1,"sites":[{}]}}"#, entry.replace("a.dev", "*.dev")),
            format!(r#"{{"v":1,"sites":[{}]}}"#, entry.replace("a.dev", "A.dev")),
            format!(r#"{{"v":1,"sites":[{}]}}"#, entry.replace("a.dev", "::1")),
        ] {
            assert_eq!(EgressSitesDocument::decode(bad.as_bytes()), Err(EgressDocumentError::Unreadable), "{bad}");
        }
    }

    /// The samples of `network-egress-sites.test.ts`.
    #[test]
    fn a_remembered_site_admits_every_name_of_its_owner_and_no_other() {
        let (account_epoch, engine_generation) = (AccountEpoch::new(1), EngineGeneration::new(1));
        let fence = EpochFence { account_epoch, engine_generation, workspace_id: None };
        let admits = |allowed: &str, host: &str| {
            let rule = EgressSite::of(allowed).unwrap().rule().unwrap();
            let policy = EgressPolicy::new(fence.clone(), [rule], 1).unwrap();
            [443, 8443].map(|port| {
                let effect = policy.effective_effect(&EgressDestination::new(host, port).unwrap());
                effect == Some(RuleEffect::Allow)
            }) == [true; 2]
        };
        for (allowed, host) in [
            ("a.example.com", "b.example.com"),
            ("a.example.com", "example.com"),
            ("a.example.com", "A.EXAMPLE.COM"),
            ("sts.amazonaws.com", "amazonaws.com"),
            ("www.alice.github.io", "alice.github.io"),
            ("8.8.8.8", "8.8.8.8"),
            ("localhost", "localhost"),
        ] {
            assert!(admits(allowed, host), "{allowed} covers {host}");
        }
        for (allowed, host) in [
            ("a.example.com", "otherexample.com"),
            ("alice.github.io", "bob.github.io"),
            ("alice.github.io", "github.io"),
            ("github.io", "alice.github.io"),
            ("com.cn", "example.com.cn"),
            ("sts.amazonaws.com", "victim.s3.amazonaws.com"),
            ("8.8.8.8", "a.8.8.8.8"),
        ] {
            assert!(!admits(allowed, host), "{allowed} does not cover {host}");
        }
        let kinds = ["a.example.com", "github.io"].map(|host| EgressSite::of(host).unwrap().kind());
        assert_eq!(kinds, [EgressSiteKind::Domain, EgressSiteKind::Host]);
    }

    fn basis() -> EgressPassBasis {
        let session = EgressSessionRef {
            generation: 3,
            session: SessionId::new("ses_000000000001").unwrap(),
            directory: CanonicalDirectory::new("/work/repo").unwrap(),
        };
        EgressPassBasis::new(vec![EgressPassSession { session, tier: EgressPassTier::Allow }], 7).unwrap()
    }

    fn pass(number: u64) -> EgressPassRecord {
        let destination = EgressDestination::new("example.com", 443).unwrap();
        EgressPassRecord::new([0xab; 16], number, at(AT), &destination, &basis())
    }

    /// The log after `records`, and it alone.
    fn log(records: impl IntoIterator<Item = EgressPassRecord>) -> Vec<u8> {
        log_lines(b"", &records.into_iter().map(EgressLogRecord::Pass).collect::<Vec<_>>()).unwrap().lines
    }

    #[test]
    fn a_pass_is_one_line_as_v1_writes_it() {
        let line = concat!(
            r#"{"event":"egress.policy-pass","id":"abababab-abab-abab-abab-abababababab:1","at":"2026-12-22T09:11:45.120Z","#,
            r#""destination":{"host":"example.com","port":443},"basis":"allow-all","attribution":{"kind":"unknown"},"#,
            r#""sessions":[{"session":{"generation":3,"sessionID":"ses_000000000001","directory":"/work/repo"},"tier":"allow"}],"#,
            r#""tierRevision":7}"#,
            "\n"
        );
        assert_eq!(String::from_utf8(log([pass(1)])).unwrap(), line);
        assert_eq!(read_passes(line.as_bytes()).unwrap(), [pass(1)]);
        assert!(EgressPassBasis::new(Vec::new(), 7).is_none(), "nothing vouches without a session");
    }

    /// An end nobody here saw is said, and what became of the connection is a line of its own.
    #[test]
    fn an_unseen_end_and_what_became_of_a_connection_are_written_beside_the_pass() {
        let unseen = pass(1).to_an_unseen_end();
        let dial = EgressDialRecord::new([0xab; 16], 1, EgressDialResult::ProxyUnreachable);
        let records = [EgressLogRecord::Pass(unseen.clone()), EgressLogRecord::Dial(dial)];
        let log = log_lines(b"", &records).unwrap().lines;
        let text = String::from_utf8(log.clone()).unwrap();
        let (first, second) = text.split_once('\n').unwrap();
        assert!(first.ends_with(r#""tierRevision":7,"end":"unseen"}"#), "{first}");
        let result =
            r#"{"event":"egress.connect","id":"abababab-abab-abab-abab-abababababab:1","result":"proxy-unreachable"}"#;
        assert_eq!(second, format!("{result}\n"));
        assert_eq!(read_log(&log).unwrap(), records);
        assert_eq!(read_passes(&log).unwrap(), [unseen], "a result is no second pass");
        assert!(log_lines(&log, &records).unwrap().lines.is_empty(), "each is known by itself");
        let half = log_lines(first.as_bytes(), &records[1..]).unwrap();
        assert_eq!((half.end, half.lines.is_empty()), (0, false));
    }

    #[test]
    fn an_unfinished_last_line_is_repaired_and_a_broken_record_never_overwritten() {
        let whole = log([pass(1), pass(2)]);
        let torn = [&whole, br#"{"event":"egress.pol"#.as_slice()].concat();
        assert_eq!(read_passes(&torn).unwrap().len(), 2);
        let added = log_lines(&torn, &[pass(2), pass(3)].map(EgressLogRecord::Pass)).unwrap();
        assert_eq!(added.end, whole.len(), "what a crash left goes");
        assert_eq!(read_passes(&added.lines).unwrap(), [pass(3)], "a known pass is not added again");

        let line = String::from_utf8(log([pass(1)])).unwrap();
        for broken in [
            String::from("{}\n"),
            line.replace("\"port\":443", "\"port\":0"),
            line.replace(":1\"", ":01\""),
            line.replace("\"tierRevision\"", "\"other\""),
            line.replace("\"tier\":\"allow\"", "\"tier\":\"ask\""),
        ] {
            let added = log_lines(broken.as_bytes(), &[EgressLogRecord::Pass(pass(9))]);
            assert_eq!(added, Err(EgressDocumentError::Unreadable), "{broken}");
        }
    }
}
