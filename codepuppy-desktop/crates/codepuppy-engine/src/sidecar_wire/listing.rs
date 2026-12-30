//! What the assistant's tools are told of the list of packages and of how each of them is: what is installed and what can
//! be, what of it fits a search, and what the user would do next (`packages/ext/host/shared/extension-status-projection.ts`).
//! No value of a key stands in it.

use std::collections::BTreeSet;
use std::fmt::Display;

use codepuppy_contracts::entities::InstallScope;
use codepuppy_extensions::definition::{ConnectorDefinition, PackageDefinition};
use codepuppy_extensions::key::PackageKey;
use codepuppy_extensions::standing::{ConnectorWait, PackageRuntimeState, Standing};

use super::{
    HubReasonCode, HubRowScope, HubStateReason, HubStateWord, HubStatusItem, HubStatusReply, HubStatusRequest, HubView,
    HubViewReply, HubViewRequest, HubViewRow, StatusObservation,
};

/// An installed package as the list has it.
#[derive(Clone, Debug)]
pub struct ListedPackage<'a> {
    pub key: &'a PackageKey,
    pub name: String,
    pub description: String,
    /// The user has it on.
    pub is_on: bool,
    pub standing: &'a Standing,
    /// It counts in the folder that was asked about.
    pub is_here: bool,
    /// Those of its connectors that are on.
    pub connectors: Vec<ConnectorDefinition>,
}

/// `none`, or the names of the secrets `connectors` take.
fn authorization(connectors: &[ConnectorDefinition]) -> String {
    let names: BTreeSet<&str> =
        connectors.iter().flat_map(|connector| &connector.needs.secrets).map(String::as_str).collect();
    if names.is_empty() {
        return String::from("none");
    }
    format!("secret:{}", names.into_iter().collect::<Vec<_>>().join(","))
}

/// How a package that stands so is told in the list, and why it is not more than that.
fn state(state: PackageRuntimeState, is_here: bool) -> (HubStateWord, Option<HubStateReason>) {
    use PackageRuntimeState as Is;
    let because = |code, detail: Option<&str>| Some(HubStateReason { code, detail: detail.map(str::to_owned) });
    let not_loaded = |why| (HubStateWord::Installed, because(HubReasonCode::NotLoaded, Some(why)));
    match state {
        Is::Disabled => (HubStateWord::Installed, because(HubReasonCode::Disabled, None)),
        _ if !is_here => not_loaded("This package applies to another project"),
        Is::Works => (HubStateWord::Available, None),
        Is::Active => not_loaded("no engine that runs has confirmed it yet"),
        Is::PendingReload => (HubStateWord::ReloadPending, because(HubReasonCode::ReloadWaiting, None)),
        Is::NotLoaded => (HubStateWord::ReloadPending, because(HubReasonCode::ReloadFailed, None)),
        Is::Failed => not_loaded("its connector does not work"),
        Is::NeedsAuth(_) => not_loaded("needs authorization"),
        Is::NeedsConsent(_) => not_loaded("needs the user's consent"),
        Is::Quarantined(_) => not_loaded("stopped after crashes"),
    }
}

impl HubViewRow {
    pub fn installed(package: ListedPackage<'_>) -> Self {
        let ListedPackage { key, name, description, is_on, standing, is_here, connectors } = package;
        let (state, state_reason) = state(standing.state(), is_here);
        Self {
            scope: Some(match key.scope {
                InstallScope::Global => HubRowScope::Global,
                InstallScope::Project { .. } => HubRowScope::Project,
            }),
            installed: true,
            enabled: is_on,
            state,
            state_reason,
            ..Self::of(key.id.as_str(), name, description, &connectors)
        }
    }

    /// What the catalog has.
    pub fn offered(package: &PackageDefinition, language: &str) -> Self {
        let text = package.text(language);
        Self::of(package.id.as_str(), text.name.clone(), text.description.clone(), &package.connectors)
    }

    fn of(id: &str, display_name: String, description: String, connectors: &[ConnectorDefinition]) -> Self {
        Self {
            id: id.to_owned(),
            scope: None,
            name: id.to_owned(),
            kind: String::from("package"),
            display_name,
            description,
            installed: false,
            enabled: false,
            state: HubStateWord::NotInstalled,
            state_reason: None,
            authorization: authorization(connectors),
            price_note: None,
            agent_note: None,
        }
    }

    /// Whether it says `query` somewhere, which is written in small letters.
    fn says(&self, query: &str) -> bool {
        [&self.id, &self.name, &self.display_name, &self.description]
            .into_iter()
            .any(|text| text.to_lowercase().contains(query))
    }
}

fn unread(why: impl Display) -> String {
    format!("package ledger unreadable: {why}")
}

impl HubViewReply {
    /// What `request` asks for of what is `installed` and what is `offered` besides. `why_unread` says why nobody can
    /// tell what is installed; without a catalog nobody knows what else there is.
    pub fn of(
        request: &HubViewRequest,
        installed: Vec<HubViewRow>,
        offered: impl IntoIterator<Item = HubViewRow>,
        why_unread: Option<impl Display>,
        has_catalog: bool,
    ) -> Self {
        let no_catalog = || String::from("catalog unavailable: it was not refreshed since the app started");
        let warnings = why_unread.map(unread).into_iter().chain((!has_catalog).then(no_catalog)).collect();
        let query = request.query.as_deref().map(|query| query.trim().to_lowercase()).unwrap_or_default();
        let is_there: BTreeSet<String> = installed.iter().map(|row| row.id.clone()).collect();
        let offered = offered.into_iter().filter(|row| !is_there.contains(&row.id));
        let rows = installed.into_iter().chain(offered).filter(|row| row.says(&query)).collect();
        Self::View { view: HubView { directory: request.directory.clone(), rows, warnings } }
    }
}

impl HubStatusRequest {
    /// Whether it asks about the package `id`, by its own name or by that of one of its `parts`, which are told by their
    /// ids and kinds. One that names neither asks about all.
    pub fn is_about<'a>(&self, id: &str, parts: impl Iterator<Item = (&'a str, &'a str)> + Clone) -> bool {
        let is_named = |asked: &str| asked == id || parts.clone().any(|(part, _)| part == asked);
        self.package_id.as_deref().is_none_or(is_named)
            && self.kind.as_deref().is_none_or(|asked| parts.clone().any(|(_, kind)| kind == asked))
    }
}

impl HubStatusReply {
    pub fn unread(why: impl Display) -> Self {
        Self::Failed { error: unread(why) }
    }
}

impl HubStatusItem {
    /// That of the installed package `key`, which the user knows as `name`; `connects` is whether it has a connector.
    pub fn of(key: &PackageKey, name: String, standing: &Standing, connects: bool) -> Self {
        let (state, actions) = status(standing, connects);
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

fn status(standing: &Standing, connects: bool) -> (&'static str, &'static [&'static str]) {
    use PackageRuntimeState as Is;
    match standing.state() {
        Is::Disabled => ("disabled", &["details"]),
        Is::Quarantined(_) => ("startup_isolated", &["details", "retry"]),
        Is::NeedsConsent(_) | Is::NotLoaded => ("error", &["details", "retry"]),
        Is::NeedsAuth(ConnectorWait::Key) => ("needs_config", &["configure", "get_api_key"]),
        Is::NeedsAuth(ConnectorWait::SignIn) => ("needs_auth", &["authorize"]),
        Is::PendingReload | Is::Active => ("unknown", &["details"]),
        Is::Failed if standing.is_signed_in => ("authorized_disconnected", &["reconnect", "reauthorize"]),
        Is::Failed => ("error", &["reconnect", "details"]),
        Is::Works => match (connects, standing.is_signed_in) {
            (false, _) => ("enabled", &["details"]),
            (true, true) => ("enabled", &["reconnect", "reauthorize", "details"]),
            (true, false) => ("enabled", &["reconnect", "details"]),
        },
    }
}
