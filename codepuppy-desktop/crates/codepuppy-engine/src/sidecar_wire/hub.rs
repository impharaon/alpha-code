//! What the assistant's tools ask about packages beside the list of them, and what they are told: what a search found,
//! what an install brings along and what became of it, what a package still wants, and how all of them are
//! (`packages/ext/host/main/codepuppy-sidecar-messages.ts`, `packages/ext/host/shared/{plugin-source-wire,
//! plugin-install,extension-status-projection}.ts`). The engine drops a whole answer for one member it does not know,
//! and nothing in one says more than that: no path, no value of a key and no words of a service.

use codepuppy_contracts::entities::PackageId;
use codepuppy_contracts::primitives::Sha256Digest;
use codepuppy_extensions::assistant::{Found, InstallPlan, PackageKind, Publisher, Reaches};
use codepuppy_extensions::chat_install::ChatInstallFailure;
use codepuppy_extensions::connector_failure::ConnectorFailure;
use codepuppy_extensions::standing::{ConnectorWait, Held, Standing, Works};
use serde::{Deserialize, Serialize};

use super::{HubStatusItem, InstallSubjectFailure, JsonDocument, StatusObservation};

const fn kind_word(kind: PackageKind) -> &'static str {
    match kind {
        PackageKind::Connector => "mcp",
        PackageKind::Skill => "skill",
        PackageKind::Agent => "agent",
        PackageKind::Package => "plugin",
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

/// Why one of them says nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum PlaceFault {
    Network,
    Format,
}

/// What came of asking one of them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "kebab-case")]
pub enum PlaceAsked {
    Ok { source: PackagePlace, matched: usize, skipped: usize },
    Failed { source: PackagePlace, reason: PlaceFault, detail: String },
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

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct Upstream {
    version: String,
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
    installed: Option<InstalledAs>,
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

impl Candidate {
    /// `found` in the catalog; `installed` says whether it is on, where it is installed.
    pub fn of(found: Found, installed: Option<bool>) -> Self {
        let id = found.id.as_str().to_owned();
        Self {
            installed: installed.map(|enabled| InstalledAs { package_id: id.clone(), enabled }),
            id,
            source: PackagePlace::Catalog,
            name: found.name,
            display_name: found.shown.name,
            description: found.shown.description,
            kind: kind_word(found.kind),
            runs: found.is_hosted.map(|is_hosted| if is_hosted { "cloud" } else { "local" }),
            needs_login: found.is_hosted.map(|_| found.needs_login),
            setup: found.setup.map(JsonDocument),
            loopback_ports: found.ports,
            app_endpoints: found.app.map(|bundle_id| AppPlace { bundle_id }),
            container: found.image.map(|image| ImageRef { image }),
            upstream: Upstream { version: found.version },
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
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum SourcesSearchReply {
    Found { result: SearchResult },
    Failed { error: String },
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

impl PackageAuthorizationReply {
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
