//! What the engine's own tools are told of the packages: what is installed, what can be and what fits a search, and how
//! each is, with what it waits for and which part of it keeps it from working.

use codepuppy_engine::sidecar_wire::{
    HubDiagnosticsRequest, MissingKey, PackageAuthorizationReply, PackageAuthorizationRequest, PackageDiagnosis,
    PartDiagnosis, Readiness, SearchResult, SourcesSearchReply, SourcesSearchRequest,
};
use codepuppy_extensions::assistant::{Asked, Place};
use codepuppy_extensions::connection::missing_keys;
use codepuppy_extensions::wants::wants;

use super::*;

impl ExtensionsHost {
    /// `none`, or the names of the secrets a package's connectors take, never their values.
    fn authorization_word(connectors: &[ConnectorDefinition]) -> String {
        let names: BTreeSet<&str> =
            connectors.iter().flat_map(|connector| &connector.needs.secrets).map(String::as_str).collect();
        if names.is_empty() {
            return String::from("none");
        }
        format!("secret:{}", names.into_iter().collect::<Vec<_>>().join(","))
    }

    /// What is installed and what can be, as the engine's own tools list it for `request`.
    pub fn hub_view(&self, request: &HubViewRequest, language: &str) -> HubViewReply {
        let mut warnings = Vec::new();
        if let Some(error) = self.store.unavailable_error() {
            warnings.push(format!("package ledger unreadable: {error}"));
        }
        if self.shelf.packages().is_empty() {
            warnings.push(String::from("catalog unavailable: it was not refreshed since the app started"));
        }
        let view = self.view();
        let reason = |code, detail: Option<&str>| Some(HubStateReason { code, detail: detail.map(str::to_owned) });
        let installed = view.packages.iter().map(|row| {
            let package = &row.package;
            let elsewhere = !counts_at(package, &request.directory);
            let not_loaded = |why| (HubStateWord::Installed, reason(HubReasonCode::NotLoaded, Some(why)));
            let (state, state_reason) = match row.standing.state() {
                PackageRuntimeState::Disabled => (HubStateWord::Installed, reason(HubReasonCode::Disabled, None)),
                _ if elsewhere => not_loaded("This package applies to another project"),
                PackageRuntimeState::Works => (HubStateWord::Available, None),
                PackageRuntimeState::Active => not_loaded("no engine that runs has confirmed it yet"),
                PackageRuntimeState::PendingReload => {
                    (HubStateWord::ReloadPending, reason(HubReasonCode::ReloadWaiting, None))
                }
                PackageRuntimeState::NotLoaded => {
                    (HubStateWord::ReloadPending, reason(HubReasonCode::ReloadFailed, None))
                }
                PackageRuntimeState::Failed => not_loaded("its connector does not work"),
                PackageRuntimeState::NeedsAuth(_) => not_loaded("needs authorization"),
                PackageRuntimeState::NeedsConsent(_) => not_loaded("needs the user's consent"),
                PackageRuntimeState::Quarantined(_) => not_loaded("stopped after crashes"),
            };
            let (display_name, description) = self.texts(package, language);
            let connectors = self.runtime_package(&package.key).map(connectors_of).unwrap_or_default();
            HubViewRow {
                id: package.key.id.as_str().to_owned(),
                scope: Some(match package.key.scope {
                    InstallScope::Global => HubRowScope::Global,
                    InstallScope::Project { .. } => HubRowScope::Project,
                }),
                name: package.key.id.as_str().to_owned(),
                kind: String::from("package"),
                display_name,
                description,
                installed: true,
                enabled: package.enabled,
                state,
                state_reason,
                authorization: Self::authorization_word(&connectors),
                price_note: None,
                agent_note: None,
            }
        });
        let present = |id: &PackageId| view.packages.iter().any(|row| &row.package.key.id == id);
        let offered = view.catalog.iter().filter(|offer| !present(&offer.definition.id)).map(|offer| {
            let text = offer.definition.text(language);
            HubViewRow {
                id: offer.definition.id.as_str().to_owned(),
                scope: None,
                name: offer.definition.id.as_str().to_owned(),
                kind: String::from("package"),
                display_name: text.name.clone(),
                description: text.description.clone(),
                installed: false,
                enabled: false,
                state: HubStateWord::NotInstalled,
                state_reason: None,
                authorization: Self::authorization_word(&offer.definition.connectors),
                price_note: None,
                agent_note: None,
            }
        });
        let query = request.query.as_deref().map(|query| query.trim().to_lowercase()).unwrap_or_default();
        let matches = |row: &HubViewRow| {
            [&row.id, &row.name, &row.display_name, &row.description]
                .into_iter()
                .any(|text| text.to_lowercase().contains(&query))
        };
        let rows = installed.chain(offered).filter(matches).collect();
        HubViewReply::View { view: HubView { directory: request.directory.clone(), rows, warnings } }
    }

    /// The state and next actions of the packages that apply at `request.directory`, in the words of
    /// `extension-status-projection.ts`.
    pub fn hub_status(&self, request: &HubStatusRequest, language: &str) -> HubStatusReply {
        if let Some(error) = self.store.unavailable_error() {
            return HubStatusReply::Failed { error: format!("package ledger unreadable: {error}") };
        }
        let asked = |row: &&PackageView| {
            let package = &row.package;
            let id = request.package_id.as_deref();
            let kind = request.kind.as_deref();
            counts_at(package, &request.directory)
                && id.is_none_or(|id| {
                    package.key.id.as_str() == id || package.components.iter().any(|component| component.entry_id == id)
                })
                && kind.is_none_or(|kind| package.components.iter().any(|component| component.kind.word() == kind))
        };
        let view = self.view();
        let items = view.packages.iter().filter(asked).map(|row| self.status_of(row, language));
        HubStatusReply::Items { items: items.collect() }
    }

    fn status_of(&self, row: &PackageView, language: &str) -> HubStatusItem {
        let (state, actions) = Self::status_words(row);
        HubStatusItem {
            package_id: row.package.key.id.as_str().to_owned(),
            scope_key: row.package.key.project().unwrap_or_default().to_owned(),
            name: Some(self.texts(&row.package, language).0),
            state: state.to_owned(),
            actions: actions.iter().map(|action| (*action).to_owned()).collect(),
            operation: String::from("idle"),
            observation: StatusObservation::Current,
        }
    }

    fn status_words(row: &PackageView) -> (&'static str, &'static [&'static str]) {
        let is_signed_in = row.standing.is_signed_in;
        match row.standing.state() {
            PackageRuntimeState::Disabled => ("disabled", &["details"]),
            PackageRuntimeState::Quarantined(_) => ("startup_isolated", &["details", "retry"]),
            PackageRuntimeState::NeedsConsent(_) | PackageRuntimeState::NotLoaded => ("error", &["details", "retry"]),
            PackageRuntimeState::NeedsAuth(ConnectorWait::Key) => ("needs_config", &["configure", "get_api_key"]),
            PackageRuntimeState::NeedsAuth(ConnectorWait::SignIn) => ("needs_auth", &["authorize"]),
            PackageRuntimeState::PendingReload | PackageRuntimeState::Active => ("unknown", &["details"]),
            PackageRuntimeState::Failed if is_signed_in => ("authorized_disconnected", &["reconnect", "reauthorize"]),
            PackageRuntimeState::Failed => ("error", &["reconnect", "details"]),
            PackageRuntimeState::Works => match (row.connectors.is_empty(), is_signed_in) {
                (true, _) => ("enabled", &["details"]),
                (false, true) => ("enabled", &["reconnect", "reauthorize", "details"]),
                (false, false) => ("enabled", &["reconnect", "details"]),
            },
        }
    }

    /// What each of the places the assistant looks in has of what is looked for.
    pub fn search_sources(
        &mut self,
        request: &SourcesSearchRequest,
        search: String,
        language: &str,
    ) -> SourcesSearchReply {
        let asked = Asked::everywhere(|place| match place {
            Place::Catalog => self.shelf.search(&request.query, language),
        });
        self.searches.went_to(&search, &asked);
        let is_on = |id: &PackageId| {
            let rows = self.committed.packages.iter().filter(|row| row.key.id == *id);
            rows.filter(|row| counts_at(row, &request.directory))
                .map(|row| row.enabled)
                .reduce(|one, other| one || other)
        };
        SourcesSearchReply::Found { result: SearchResult::of(search, request.query.clone(), asked, is_on) }
    }

    /// What the user has set of an installed package and what it still wants of them. What they typed is not in it, and
    /// neither is a key it does without.
    pub fn package_authorization(
        &self,
        request: &PackageAuthorizationRequest,
        language: &str,
    ) -> PackageAuthorizationReply {
        let rows = self.committed.packages.iter().filter(|row| row.key.id.as_str() == request.package_id);
        // One for all projects before those of single ones.
        let row = rows.min_by_key(|row| row.project_path.is_some());
        let Some((row, package)) = row.and_then(|row| Some((row, self.runtime_package(&row.key)?))) else {
            return PackageAuthorizationReply::failed(String::from("Package is not installed"));
        };
        let unmet = self.unmet(&row.key);
        let connectors = connectors_of(package).into_iter().filter_map(|connector| {
            let is_waiting = unmet.iter().any(|(own, needs)| *own == connector && needs.login.is_some())
                || self.works(&row.key, package, entry_of(package, &connector)?) == Some(Works::NeedsSignIn);
            Some((connector, is_waiting))
        });
        let rows = options_of(package, is_package_on(row), self.committed.secrets.of(&row.key));
        let settings = settings(package.option_defs.as_ref(), &package.secrets).into_iter();
        let settings = settings.zip(rows).map(|(setting, row)| (setting, row.value != OptionValue::Unset));
        let wants = wants(connectors, settings, &package.secrets);
        PackageAuthorizationReply::of(package, &self.texts(row, language).0, wants)
    }

    /// How the packages are that count in the folder `request` names, or all of them, each with its parts.
    pub fn diagnosed(
        &self,
        request: &HubDiagnosticsRequest,
        language: &str,
        at: UtcTimestamp,
    ) -> Vec<PackageDiagnosis> {
        let counts = |row: &&PackageView| {
            request.directory.as_deref().is_none_or(|directory| counts_at(&row.package, directory))
        };
        self.view().packages.iter().filter(counts).map(|row| self.diagnosis_of(row, language, at)).collect()
    }

    fn diagnosis_of(&self, row: &PackageView, language: &str, at: UtcTimestamp) -> PackageDiagnosis {
        let (key, package) = (&row.package.key, self.runtime_package(&row.package.key));
        let unmet = self.unmet(key);
        let secrets = package.map(|package| package.secrets.as_slice()).unwrap_or_default();
        let missing = |part: Option<&str>| MissingKey::all_of(missing_keys(&unmet, part, secrets));
        // Its publisher lists them for the package as a whole.
        let tools = row.package.facts.tools.len();
        let read = self.loads.read(key, self.present());
        let entries = package.into_iter().flat_map(|package| package.entries.iter().map(move |entry| (package, entry)));
        let parts = entries.filter_map(|(package, entry)| {
            let id = id_of(entry)?;
            let connector = row.connectors.iter().find(|connector| connector.entry_id == id);
            let own = || row.standing.of_part(read, self.works(key, package, entry));
            let standing = connector.map_or_else(own, |connector| connector.standing).if_on(entry.enabled);
            PartDiagnosis::of(entry, Readiness::of(&standing, missing(Some(id)), tools, connector.is_some()))
        });
        let readiness = Readiness::of(&row.standing, missing(None), tools, !row.connectors.is_empty());
        let (status, is_on) = (self.status_of(row, language), row.package.enabled);
        PackageDiagnosis::of(status, is_on, at.epoch_millis().unsigned_abs(), readiness, parts.collect())
    }
}
