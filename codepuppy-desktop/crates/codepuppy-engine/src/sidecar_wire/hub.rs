//! What the assistant's tools ask about packages beside the list of them, and what they are told: what a search found,
//! what an install brings along and what became of it, what a package still wants, and how all of them are
//! (`packages/ext/host/main/codepuppy-sidecar-messages.ts`, `packages/ext/host/shared/{plugin-source-wire,
//! plugin-install,extension-status-projection}.ts`). The engine drops a whole answer for one member it does not know,
//! and nothing in one says more than that: no path, no value of a key and no words of a service.

use std::collections::{BTreeMap, BTreeSet};

use codepuppy_contracts::entities::{InstallScope, PackageId};
use codepuppy_contracts::primitives::Sha256Digest;
use codepuppy_extensions::admission::LedgerEntryKind;
use codepuppy_extensions::assistant::{Author, InstallPlan, PackageKind, Publisher, Reaches};
use codepuppy_extensions::chat_install::{ChatInstall, ChatInstallFailure, InstallFailure, Told};
use codepuppy_extensions::connector_failure::ConnectorFailure;
use codepuppy_extensions::container::DockerState;
use codepuppy_extensions::definition::ConnectorDefinition;
use codepuppy_extensions::governance::InstallSubject;
use codepuppy_extensions::key::PackageKey;
use codepuppy_extensions::provenance::SourceKind;
use codepuppy_extensions::settings::SettingKind;
use codepuppy_extensions::sources::search::{self, Stage};
use codepuppy_extensions::sources::searched;
use codepuppy_extensions::standing::{ConnectorWait, Held, PackageRuntimeState, Standing, Works};
use codepuppy_extensions::wants::{Want, Wanted};
use codepuppy_storage::{RuntimeEntry, RuntimePackage};
use serde::{Deserialize, Serialize};

use super::{
    HostReply, HubReasonCode, HubRowScope, HubStateReason, HubStateWord, HubStatusItem, HubStatusRequest, HubView,
    HubViewRequest, HubViewRow, InstallSubjectFailure, JsonDocument, StatusObservation,
};

const fn kind_word(kind: PackageKind) -> &'static str {
    match kind {
        PackageKind::Connector => "mcp",
        PackageKind::Skill => "skill",
        PackageKind::Agent => "agent",
        PackageKind::Package => "plugin",
    }
}

// ── the list of them, and how each is ───────────────────────────────────────────────────────

/// `none`, or the names of the keys the `connectors` of a package take, never what those are.
fn keys_word(connectors: &[ConnectorDefinition]) -> String {
    let names: BTreeSet<&str> =
        connectors.iter().flat_map(|connector| &connector.needs.secrets).map(String::as_str).collect();
    if names.is_empty() {
        return String::from("none");
    }
    format!("secret:{}", names.into_iter().collect::<Vec<_>>().join(","))
}

impl HubViewRow {
    /// The package `id` with its `connectors`, that nobody installed: what it is called and what it says of itself.
    pub fn of(id: &PackageId, (name, description): (String, String), connectors: &[ConnectorDefinition]) -> Self {
        Self {
            id: id.as_str().to_owned(),
            scope: None,
            name: id.as_str().to_owned(),
            kind: String::from("package"),
            display_name: name,
            description,
            installed: false,
            enabled: false,
            state: HubStateWord::NotInstalled,
            state_reason: None,
            authorization: keys_word(connectors),
            price_note: None,
            agent_note: None,
        }
    }

    /// The same once it is installed for `scope`, and stands so. Where it does not count for whoever asks, because it `is_here`
    /// for another project, that is all there is to say of it.
    #[must_use]
    pub fn installed(self, scope: &InstallScope, standing: &Standing, is_here: bool) -> Self {
        let not_loaded = |why| (HubStateWord::Installed, Some((HubReasonCode::NotLoaded, Some(why))));
        let (state, reason) = match standing.state() {
            PackageRuntimeState::Disabled => (HubStateWord::Installed, Some((HubReasonCode::Disabled, None))),
            _ if !is_here => not_loaded("This package applies to another project"),
            PackageRuntimeState::Works => (HubStateWord::Available, None),
            PackageRuntimeState::Active => not_loaded("no engine that runs has confirmed it yet"),
            PackageRuntimeState::PendingReload => {
                (HubStateWord::ReloadPending, Some((HubReasonCode::ReloadWaiting, None)))
            }
            PackageRuntimeState::NotLoaded => (HubStateWord::ReloadPending, Some((HubReasonCode::ReloadFailed, None))),
            PackageRuntimeState::Failed => not_loaded("its connector does not work"),
            PackageRuntimeState::NeedsAuth(_) => not_loaded("needs authorization"),
            PackageRuntimeState::NeedsConsent(_) => not_loaded("needs the user's consent"),
            PackageRuntimeState::Quarantined(_) => not_loaded("stopped after crashes"),
        };
        Self {
            scope: Some(match scope {
                InstallScope::Global => HubRowScope::Global,
                InstallScope::Project { .. } => HubRowScope::Project,
            }),
            installed: true,
            enabled: standing.is_on,
            state,
            state_reason: reason.map(|(code, why)| HubStateReason { code, detail: why.map(str::to_owned) }),
            ..self
        }
    }
}

impl HubView {
    /// Those of `rows` that have the words `request` looks for in what they are called or say of themselves.
    pub fn of(request: &HubViewRequest, rows: impl IntoIterator<Item = HubViewRow>, warnings: Vec<String>) -> Self {
        let query = request.query.as_deref().map(|query| query.trim().to_lowercase()).unwrap_or_default();
        let fits = |row: &HubViewRow| {
            let said = [&row.id, &row.name, &row.display_name, &row.description];
            said.into_iter().any(|text| text.to_lowercase().contains(&query))
        };
        Self { directory: request.directory.clone(), rows: rows.into_iter().filter(fits).collect(), warnings }
    }
}

impl HubStatusRequest {
    /// Whether it asks for the package `id` with these `parts`, each by its kind and its id: by what either is called and by
    /// the kind of a part. One that says neither asks for all of them.
    pub fn is_about(&self, id: &PackageId, parts: &[(LedgerEntryKind, &str)]) -> bool {
        let (named, kind) = (self.package_id.as_deref(), self.kind.as_deref());
        named.is_none_or(|named| named == id.as_str() || parts.iter().any(|(_, part)| *part == named))
            && kind.is_none_or(|kind| parts.iter().any(|(own, _)| own.word() == kind))
    }
}

impl HubStatusItem {
    /// How the package `key` is that is called `name` and stands so, and what the user can do about it, in the words of
    /// `extension-status-projection.ts`.
    pub fn of(key: &PackageKey, name: String, standing: &Standing, has_connectors: bool) -> Self {
        let is_signed_in = standing.is_signed_in;
        let (state, actions): (_, &[&str]) = match standing.state() {
            PackageRuntimeState::Disabled => ("disabled", &["details"]),
            PackageRuntimeState::Quarantined(_) => ("startup_isolated", &["details", "retry"]),
            PackageRuntimeState::NeedsConsent(_) | PackageRuntimeState::NotLoaded => ("error", &["details", "retry"]),
            PackageRuntimeState::NeedsAuth(ConnectorWait::Key) => ("needs_config", &["configure", "get_api_key"]),
            PackageRuntimeState::NeedsAuth(ConnectorWait::SignIn) => ("needs_auth", &["authorize"]),
            PackageRuntimeState::PendingReload | PackageRuntimeState::Active => ("unknown", &["details"]),
            PackageRuntimeState::Failed if is_signed_in => ("authorized_disconnected", &["reconnect", "reauthorize"]),
            PackageRuntimeState::Failed => ("error", &["reconnect", "details"]),
            PackageRuntimeState::Works => match (has_connectors, is_signed_in) {
                (false, _) => ("enabled", &["details"]),
                (true, true) => ("enabled", &["reconnect", "reauthorize", "details"]),
                (true, false) => ("enabled", &["reconnect", "details"]),
            },
        };
        Self {
            package_id: key.id.as_str().to_owned(),
            scope_key: key.project().unwrap_or_default().to_owned(),
            name: Some(name),
            state: state.to_owned(),
            actions: actions.iter().map(|action| (*action).to_owned()).collect(),
            operation: String::from("idle"),
            observation: StatusObservation::Current,
        }
    }
}

// ── searching ───────────────────────────────────────────────────────────────────────────────

/// Looks for packages in every place there are some.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct SourcesSearchRequest {
    pub directory: String,
    pub query: String,
}

/// A place there are packages.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum PackagePlace {
    Catalog,
    ClaudeMarketplace,
    CodexMarketplace,
    OpencodeNpm,
    McpRegistry,
}

impl PackagePlace {
    /// Where what came by `kind` is looked for. What somebody brought by themselves is nowhere else.
    const fn of(kind: SourceKind) -> Self {
        match kind {
            SourceKind::ClaudeMarket => Self::ClaudeMarketplace,
            SourceKind::CodexMarket => Self::CodexMarketplace,
            SourceKind::Npm => Self::OpencodeNpm,
            SourceKind::Registry => Self::McpRegistry,
            SourceKind::Catalog | SourceKind::Own | SourceKind::Folder | SourceKind::Git => Self::Catalog,
        }
    }
}

/// Why one of them says nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum PlaceFault {
    Network,
    Http,
    Format,
}

/// What came of asking one of them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "kebab-case")]
pub enum PlaceAsked {
    Ok { source: PackagePlace, matched: usize, skipped: usize },
    Failed { source: PackagePlace, reason: PlaceFault, detail: String },
}

impl PlaceAsked {
    /// What came of asking the catalog, where so many fit; `None` where there is none to look in.
    fn catalog(matched: Option<usize>) -> Self {
        let source = PackagePlace::Catalog;
        matched.map_or_else(
            || {
                let detail = String::from("Customization catalog is unavailable");
                Self::Failed { source, reason: PlaceFault::Format, detail }
            },
            |matched| Self::Ok { source, matched, skipped: 0 },
        )
    }

    /// What came of asking another place. One that did not say all it has did not answer, whatever it said so far.
    fn of(told: &search::Told<'_>) -> Self {
        let source = PackagePlace::of(told.from.kind());
        let late = || (PlaceFault::Network, String::from("the source did not finish in time"));
        let failed = told.failed.map(|failed| {
            let reason = match failed.stage() {
                Stage::Connection => PlaceFault::Network,
                Stage::Status => PlaceFault::Http,
                Stage::Content => PlaceFault::Format,
            };
            (reason, failed.why.to_string())
        });
        match failed.or_else(|| told.is_asking.then(late)) {
            Some((reason, detail)) => Self::Failed { source, reason, detail },
            None => Self::Ok { source, matched: told.found, skipped: told.skipped },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
struct InstalledAs {
    package_id: String,
    enabled: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
struct AppPlace {
    bundle_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct ImageRef {
    image: String,
}

/// Whose it is, as far as its place vouches for that.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
enum Account {
    Github { account: String },
    Domain { domain: String },
}

impl Account {
    /// A name that anybody may have given themselves says nothing.
    fn of(author: Author) -> Option<Self> {
        match author {
            Author::GitHub(account) => Some(Self::Github { account }),
            Author::Domain(domain) => Some(Self::Domain { domain }),
            Author::Named(_) => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
struct Upstream {
    #[serde(skip_serializing_if = "Option::is_none")]
    repository: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    server_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    npm: Option<String>,
}

impl Upstream {
    /// Of the `version` that came of `source`.
    fn of(version: Option<String>, source: Option<&serde_json::Value>) -> Self {
        let said = |field: &str| {
            let said = source?.get(field)?.as_str()?;
            (!said.is_empty()).then(|| said.to_owned())
        };
        let is_of_npm = said("kind").as_deref() == Some("npm");
        let (repository, path, server_name) = (said("repository"), said("pluginPath"), said("serverName"));
        Self { repository, path, server_name, version, npm: said("locator").filter(|_| is_of_npm) }
    }
}

/// A package a search found (`CandidateV1`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Candidate {
    id: String,
    source: PackagePlace,
    name: String,
    display_name: String,
    description: String,
    kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    same_as: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    installed: Option<InstalledAs>,
    #[serde(skip_serializing_if = "Option::is_none")]
    publisher: Option<Account>,
    #[serde(skip_serializing_if = "Option::is_none")]
    runs: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    needs_login: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    setup: Option<JsonDocument>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    loopback_ports: Vec<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    app_endpoints: Option<AppPlace>,
    #[serde(skip_serializing_if = "Option::is_none")]
    container: Option<ImageRef>,
    upstream: Upstream,
}

impl From<searched::Candidate> for Candidate {
    fn from(candidate: searched::Candidate) -> Self {
        let searched::Candidate { found, installed, same_as } = candidate;
        let as_installed =
            |(id, enabled): (PackageId, bool)| InstalledAs { package_id: id.as_str().to_owned(), enabled };
        Self {
            upstream: Upstream::of(found.version, found.source.as_ref()),
            id: found.id,
            source: PackagePlace::of(found.from),
            name: found.name,
            display_name: found.shown.name,
            description: found.shown.description,
            kind: kind_word(found.kind),
            same_as,
            installed: installed.map(as_installed),
            publisher: found.publisher.and_then(Account::of),
            runs: found.is_hosted.map(|is_hosted| if is_hosted { "cloud" } else { "local" }),
            needs_login: found.is_hosted.map(|_| found.needs_sign_in || found.needs_key),
            setup: found.setup.map(JsonDocument),
            loopback_ports: found.ports,
            app_endpoints: found.app.map(|bundle_id| AppPlace { bundle_id }),
            container: found.image.map(|image| ImageRef { image }),
        }
    }
}

/// What a search found (`SourceSearchResultV1`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchResult {
    pub search_id: String,
    pub query: String,
    pub sources: Vec<PlaceAsked>,
    pub candidates: Vec<Candidate>,
    /// How it is with Docker, where one of them runs in it.
    #[serde(skip_serializing_if = "Option::is_none")]
    docker: Option<&'static str>,
}

impl SearchResult {
    /// What the search `search_id` for `query` came to: so many `in_catalog`, `None` where there is none to look in, and
    /// what the other places `told`. A place that did not answer is said as well, so that what is only there is not
    /// taken for missing.
    pub fn of<'a>(
        search_id: String,
        query: String,
        in_catalog: Option<usize>,
        told: impl IntoIterator<Item = search::Told<'a>>,
        candidates: Vec<searched::Candidate>,
    ) -> Self {
        let elsewhere = told.into_iter().map(|told| PlaceAsked::of(&told));
        Self {
            search_id,
            query,
            sources: [PlaceAsked::catalog(in_catalog)].into_iter().chain(elsewhere).collect(),
            candidates: candidates.into_iter().map(Candidate::from).collect(),
            docker: None,
        }
    }

    #[must_use]
    fn with_docker(self, state: impl FnOnce() -> Option<DockerState>) -> Self {
        let is_wanted = self.candidates.iter().any(|candidate| candidate.container.is_some());
        let docker = is_wanted.then(state).flatten().map(|state| match state {
            DockerState::Answers => "ready",
            DockerState::Stopped | DockerState::Unclear => "not-running",
            DockerState::Missing => "not-installed",
        });
        Self { docker, ..self }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum SourcesSearchReply {
    Found { result: SearchResult },
    Failed { error: String },
}

impl HostReply {
    /// What a search found with how it is with Docker, for which nobody asks unless something of it runs there. Any other
    /// answer stays as it is.
    #[must_use]
    pub fn with_docker(self, state: impl FnOnce() -> Option<DockerState>) -> Self {
        match self {
            Self::SourcesSearch(SourcesSearchReply::Found { result }) => {
                Self::SourcesSearch(SourcesSearchReply::Found { result: result.with_docker(state) })
            }
            other => other,
        }
    }
}

// ── what an install is of, and what became of it ────────────────────────────────────────────

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct Contents {
    #[serde(skip_serializing_if = "is_none")]
    connectors: usize,
    #[serde(skip_serializing_if = "is_none")]
    skills: usize,
    #[serde(skip_serializing_if = "is_none")]
    agents: usize,
    #[serde(skip_serializing_if = "is_none")]
    commands: usize,
    #[serde(skip_serializing_if = "is_none")]
    tools: usize,
}

#[allow(clippy::trivially_copy_pass_by_ref, reason = "serde hands it over so")]
const fn is_none(count: &usize) -> bool {
    *count == 0
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case", rename_all_fields = "camelCase")]
enum Connects {
    Ports { name: String, ports: Vec<u16> },
    App { bundle_id: String, name: String },
    Container { image: String },
}

/// What a card says of an install (`InstallSubjectV1`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct InstallSubjectShown {
    name: String,
    source: PackagePlace,
    kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    contents: Option<Contents>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    needs: Vec<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    publisher: Option<&'static str>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    connects: Vec<Connects>,
}

impl From<InstallPlan> for InstallSubjectShown {
    fn from(plan: InstallPlan) -> Self {
        let InstallPlan { connectors, skills, agents, commands, tools, .. } = plan;
        let contents = Contents { connectors, skills, agents, commands, tools };
        let needs = [plan.needs_sign_in.then_some("sign-in"), plan.needs_key.then_some("key")];
        let connects = plan.reaches.into_iter().map(|reaches| match reaches {
            Reaches::Ports { name, ports } => Connects::Ports { name, ports },
            Reaches::App { identifier } => Connects::App { name: identifier.clone(), bundle_id: identifier },
            Reaches::Container { image } => Connects::Container { image },
        });
        Self {
            name: plan.name,
            source: PackagePlace::Catalog,
            kind: kind_word(plan.kind),
            contents: (connectors + skills + agents + commands + tools > 0).then_some(contents),
            needs: needs.into_iter().flatten().collect(),
            publisher: plan.publisher.map(|publisher| match publisher {
                Publisher::CodePuppy => "codepuppy",
                Publisher::Official => "official",
                Publisher::Community => "community",
            }),
            connects: connects.collect(),
        }
    }
}

/// Reply to an install-subject request: what the card is to say, with the digest of the very definition that would be
/// installed, or why nobody can say.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(untagged, rename_all_fields = "camelCase")]
pub enum HubInstallSubjectReply {
    Shown { ok: bool, subject: Box<InstallSubjectShown>, reference_digest: String },
    Failed { ok: bool, code: InstallSubjectFailure },
}

impl From<ChatInstallFailure> for InstallSubjectFailure {
    fn from(failure: ChatInstallFailure) -> Self {
        match failure {
            ChatInstallFailure::UnknownId => Self::UnknownEntry,
            _ => Self::Unavailable,
        }
    }
}

impl HubInstallSubjectReply {
    pub fn shown(plan: InstallPlan, definition: &Sha256Digest) -> Self {
        Self::Shown { ok: true, subject: Box::new(plan.into()), reference_digest: definition.to_prefixed() }
    }

    pub const fn failed(code: InstallSubjectFailure) -> Self {
        Self::Failed { ok: false, code }
    }
}

/// Asks what became of the install a tool gave this name.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HubRequestQuery {
    pub request_id: String,
}

/// A part of an installed package, by what the engine calls it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledPart {
    pub kind: &'static str,
    pub host_name: String,
    pub source_name: String,
}

impl InstalledPart {
    /// Those of the installed `package` the engine has a name for.
    pub fn all_of(package: &RuntimePackage) -> Vec<Self> {
        let parts = package.entries.iter().filter_map(|entry| {
            Some(Self {
                kind: LedgerEntryKind::of_word(entry.text("kind")?)?.word(),
                host_name: entry.host_name.clone()?,
                source_name: entry.text("sourceName")?.to_owned(),
            })
        });
        parts.collect()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct PackageOrigin {
    kind: PackagePlace,
}

/// How an install ended (`InstallOutcomeV1`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(untagged, rename_all_fields = "camelCase")]
enum InstallOutcome {
    Installed {
        ok: bool,
        package_id: String,
        display_name: String,
        source: PackageOrigin,
        installed: Vec<InstalledPart>,
        not_running: [&'static str; 0],
        #[serde(skip_serializing_if = "Option::is_none")]
        already_installed: Option<bool>,
    },
    Failed {
        ok: bool,
        code: &'static str,
        detail: String,
    },
}

/// How far an install is (`HubRequestRecord`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HubRequestRecord {
    request_id: String,
    stage: &'static str,
    display_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    package_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    outcome: Option<InstallOutcome>,
}

impl HubRequestRecord {
    /// How the install goes that a tool asked for as `request`. `parts` are those of what is installed.
    pub fn of<Q, E: InstallFailure + Clone>(
        request: String,
        install: &ChatInstall<Q, E>,
        parts: impl FnOnce(&InstallSubject) -> Vec<InstalledPart>,
    ) -> Self {
        let record = Self::submitted(request, install.name.clone());
        match install.goes.told() {
            Told::OnItsWay => record,
            Told::Installed { subject, was_there } => record.installed(&subject.id, parts(subject), was_there),
            Told::Failed(failure, detail) => record.failed(failure, detail),
        }
    }

    /// The install of the package called `name` that a tool asked for as `request` is under way.
    pub const fn submitted(request: String, name: String) -> Self {
        Self { request_id: request, stage: "submitted", display_name: name, package_id: None, outcome: None }
    }

    /// It is there with its `parts`; `was_there` says that it was before anybody asked for it.
    pub fn installed(self, package: &PackageId, parts: Vec<InstalledPart>, was_there: bool) -> Self {
        let id = package.as_str().to_owned();
        let outcome = InstallOutcome::Installed {
            ok: true,
            package_id: id.clone(),
            display_name: self.display_name.clone(),
            source: PackageOrigin { kind: PackagePlace::Catalog },
            installed: parts,
            not_running: [],
            already_installed: was_there.then_some(true),
        };
        Self { stage: "committed", package_id: Some(id), outcome: Some(outcome), ..self }
    }

    /// Nothing was installed.
    pub fn failed(self, failure: ChatInstallFailure, detail: String) -> Self {
        let outcome = InstallOutcome::Failed { ok: false, code: failure.code(), detail };
        Self { stage: "failed", outcome: Some(outcome), ..self }
    }
}

/// Reply to a [`HubRequestQuery`]; without a record nobody asked for an install of that name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum HubRequestReply {
    Known { record: Option<HubRequestRecord> },
    Failed { error: String },
}

// ── what a package wants of the user ────────────────────────────────────────────────────────

/// Asks what an installed package still wants before all of it works.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageAuthorizationRequest {
    pub package_id: String,
}

/// Which part wants it, and what that is called.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WantedBy {
    pub component_id: String,
    pub prerequisite_id: String,
    pub service_name: String,
    pub label: String,
}

/// One thing it wants (`PackageAuthorizationItemV1`). Nothing the user typed is in it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case", rename_all_fields = "camelCase")]
pub enum AuthorizationItem {
    Option {
        #[serde(flatten)]
        by: WantedBy,
        key: String,
        #[serde(rename = "type")]
        value: &'static str,
        description: String,
        required: bool,
        sensitive: bool,
        configured: bool,
    },
    Secret {
        #[serde(flatten)]
        by: WantedBy,
        saved: bool,
    },
    McpOauth {
        #[serde(flatten)]
        by: WantedBy,
        authenticated: bool,
        status: &'static str,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(untagged, rename_all_fields = "camelCase")]
enum AuthorizationResult {
    Known { ok: bool, package_id: String, items: Vec<AuthorizationItem> },
    Failed { ok: bool, reason: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PackageAuthorizationReply {
    result: AuthorizationResult,
}

/// What a package as a whole is called where a part of it is meant.
const WHOLE: &str = "$package";

impl AuthorizationItem {
    /// What the installed `package`, which the user knows as `name`, wants.
    fn of(want: Want, package: &RuntimePackage, name: &str) -> Self {
        let Want { part, id, label, is_there, what } = want;
        let entry = package.entries.iter().find(|entry| part.is_some() && entry.text("id") == part.as_deref());
        let service_name = entry.and_then(|entry| entry.host_name.as_deref()).unwrap_or(name).to_owned();
        let component_id = part.unwrap_or_else(|| WHOLE.to_owned());
        let by = |prerequisite_id| WantedBy { component_id, prerequisite_id, service_name, label };
        match what {
            Wanted::SignIn => {
                let status = if is_there { "connected" } else { "needs_auth" };
                Self::McpOauth { by: by(id), authenticated: is_there, status }
            }
            Wanted::Key => Self::Secret { by: by(id), saved: is_there },
            Wanted::Option { kind, help, required, sensitive } => Self::Option {
                by: by(format!("{}#option:{id}", package.package_id)),
                key: id,
                value: match kind {
                    SettingKind::Text => "string",
                    SettingKind::Number => "number",
                    SettingKind::Switch => "boolean",
                },
                description: help,
                required,
                sensitive,
                configured: is_there,
            },
        }
    }
}

impl PackageAuthorizationReply {
    /// What the installed `package`, which the user knows as `name`, `wants` of them.
    pub fn of(package: &RuntimePackage, name: &str, wants: Vec<Want>) -> Self {
        let items = wants.into_iter().map(|want| AuthorizationItem::of(want, package, name));
        Self::known(package.package_id.clone(), items.collect())
    }

    pub const fn known(package_id: String, items: Vec<AuthorizationItem>) -> Self {
        Self { result: AuthorizationResult::Known { ok: true, package_id, items } }
    }

    pub const fn failed(reason: String) -> Self {
        Self { result: AuthorizationResult::Failed { ok: false, reason } }
    }
}

// ── the diagnosis ───────────────────────────────────────────────────────────────────────────

/// Asks how this application and its packages are, for `directory` or for all of them.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct HubDiagnosticsRequest {
    #[serde(default)]
    pub directory: Option<String>,
}

/// A key a connector waits for, by its name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct MissingKey {
    pub id: String,
    pub label: String,
}

impl MissingKey {
    /// All of `keys`, which are the names by the ids.
    pub fn all_of(keys: BTreeMap<String, String>) -> Vec<Self> {
        keys.into_iter().map(|(id, label)| Self { id, label }).collect()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", rename_all_fields = "camelCase")]
enum AccountState {
    NotRequired,
    Authenticated,
    NeedsAuth,
    NeedsApiKey { missing_keys: Vec<MissingKey> },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", rename_all_fields = "camelCase")]
enum ConnectionState {
    NotApplicable,
    Connected { tool_count: usize },
    Disconnected { can_reconnect: bool },
    Tripped { error: &'static str },
    Inapplicable { reason: &'static str },
}

/// How far a package or a part of it is (`ExtensionReadiness`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Readiness {
    auth: AccountState,
    connection: ConnectionState,
    loaded: &'static str,
}

impl Readiness {
    /// That of what stands as `standing`, waits for the keys `missing` and is said to have `tools`; `connects` is
    /// whether it has a connector at all.
    pub fn of(standing: &Standing, missing: Vec<MissingKey>, tools: usize, connects: bool) -> Self {
        let auth = match standing.needs() {
            Some(ConnectorWait::Key) => AccountState::NeedsApiKey { missing_keys: missing },
            Some(ConnectorWait::SignIn) => AccountState::NeedsAuth,
            None if standing.is_signed_in => AccountState::Authenticated,
            None => AccountState::NotRequired,
        };
        let is_broken = matches!(standing.allowed, Err(Held::Broken(_)));
        let connection = match standing.works {
            _ if is_broken => ConnectionState::Tripped { error: "quarantined" },
            _ if !standing.is_on || !connects => ConnectionState::NotApplicable,
            Works::Yes => ConnectionState::Connected { tool_count: tools },
            Works::Failed(Some(ConnectorFailure::FolderNoRepository)) => {
                ConnectionState::Inapplicable { reason: "not_git_repo" }
            }
            Works::Failed(_) => ConnectionState::Disconnected { can_reconnect: true },
            Works::Unseen | Works::Loading | Works::NotLoaded | Works::NeedsSignIn => ConnectionState::NotApplicable,
        };
        let loaded = match (standing.allowed, standing.works) {
            (Err(Held::Broken(_)), _) => "tripped",
            (Err(Held::Unagreed(_)), _) | (Ok(()), Works::NotLoaded) => "failed",
            _ if !standing.is_on => "not_applicable",
            (Ok(()), Works::Unseen | Works::Loading) => "unknown",
            (Ok(()), Works::Yes | Works::Failed(_) | Works::NeedsSignIn) => "loaded",
        };
        Self { auth, connection, loaded }
    }
}

/// A part of a package in the diagnosis.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PartDiagnosis {
    pub component_id: String,
    pub kind: &'static str,
    pub enabled: bool,
    pub name: String,
    #[serde(flatten)]
    pub is: Readiness,
}

impl PartDiagnosis {
    /// That of `entry`, which `is` so far; `None` for one of a kind a diagnosis does not know (`COMPONENT_KINDS` of
    /// `extension-status-projection.ts`).
    pub fn of(entry: &RuntimeEntry, is: Readiness) -> Option<Self> {
        use LedgerEntryKind as Kind;
        let kind = Kind::of_word(entry.text("kind")?)?;
        let is_known = match kind {
            Kind::Skill | Kind::Agent | Kind::Command | Kind::Mcp | Kind::Cloud | Kind::HostPlugin => true,
            Kind::Hook | Kind::Lsp | Kind::Monitor | Kind::OutputStyle => false,
        };
        let name = entry.text("sourceName")?;
        is_known.then_some(Self {
            component_id: entry.text("id")?.to_owned(),
            kind: kind.word(),
            enabled: entry.enabled,
            name: entry.host_name.as_deref().unwrap_or(name).to_owned(),
            is,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct Idle {
    kind: &'static str,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct Display {
    state: String,
    actions: Vec<String>,
}

/// A package in the diagnosis (`ExtensionStatusProjectionV1`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageDiagnosis {
    v: u8,
    package_id: String,
    scope_key: String,
    revision: u8,
    observed_at: u64,
    installed: bool,
    enabled: bool,
    operation: Idle,
    readiness: Readiness,
    components: Vec<PartDiagnosis>,
    observation: StatusObservation,
    display: Display,
    #[serde(skip_serializing_if = "Option::is_none")]
    display_name: Option<String>,
}

impl PackageDiagnosis {
    /// What the status of a package says, seen at `observed_at` (in milliseconds since 1970), with how far it and its
    /// parts are.
    pub fn of(
        status: HubStatusItem,
        is_on: bool,
        observed_at: u64,
        readiness: Readiness,
        components: Vec<PartDiagnosis>,
    ) -> Self {
        Self {
            v: 1,
            package_id: status.package_id,
            scope_key: status.scope_key,
            revision: 0,
            observed_at,
            installed: true,
            enabled: is_on,
            operation: Idle { kind: "idle" },
            readiness,
            components,
            observation: status.observation,
            display: Display { state: status.state, actions: status.actions },
            display_name: status.name,
        }
    }
}

/// The engine could not mask the secrets of something it was about to show, and what it did then
/// (`packages/ext/src/secret-diagnostics.ts`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UnmaskedSecret {
    /// In milliseconds since 1970.
    at: u64,
    event: String,
    phase: String,
    error_code: String,
    source_kind: String,
    outcome: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool: Option<String>,
}

impl UnmaskedSecret {
    /// The one `line` tells of, which an engine printed `at` that time. Whatever says more than the names of such a
    /// failure is none.
    pub fn told_in(line: &str, at: u64) -> Option<Self> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Told {
            event: String,
            phase: String,
            error_code: String,
            source_kind: String,
            outcome: String,
            #[serde(default)]
            tool: Option<String>,
        }
        let (_, said) = line.split_once("[@codepuppy/ext] ")?;
        let Told { event, phase, error_code, source_kind, outcome, tool } = serde_json::from_str(said).ok()?;
        let is_name = |word: &str, longest: usize, signs: &[u8]| {
            (1..=longest).contains(&word.len())
                && word.bytes().all(|sign| sign.is_ascii_alphanumeric() || signs.contains(&sign))
        };
        // The engine takes the whole report for none where one of these has another sign.
        let are_names = [&phase, &error_code, &source_kind, &outcome].into_iter().all(|word| is_name(word, 64, b"_.-"));
        let is_told = event == "secret-mask.failed" && are_names && tool.iter().all(|tool| is_name(tool, 256, b"_.:-"));
        is_told.then_some(Self { at, event, phase, error_code, source_kind, outcome, tool })
    }
}

/// How this application and its packages are (`ExtensionDiagnosticsReport`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DiagnosticsReport {
    pub version: String,
    pub channel: String,
    pub os: String,
    pub extensions: Vec<PackageDiagnosis>,
    pub diagnostics: Vec<UnmaskedSecret>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum HubDiagnosticsReply {
    Report { report: DiagnosticsReport },
    Failed { error: String },
}
