//! What the engine's own tools are told of the packages: what is installed, what can be and what fits a search, and how
//! each is, with what it waits for and which part of it keeps it from working.

use codepuppy_engine::sidecar_wire::{
    AuthorizationItem, Candidate, HubDiagnosticsRequest, MissingKey, PackageAuthorizationReply,
    PackageAuthorizationRequest, PackageDiagnosis, PackagePlace, PartDiagnosis, PlaceAsked, PlaceFault, Readiness,
    SearchResult, SourcesSearchReply, SourcesSearchRequest, WantedBy,
};
use codepuppy_extensions::assistant;

use super::*;

/// Where there are packages besides the catalog. This app looks in none of them.
const ELSEWHERE: [PackagePlace; 4] = [
    PackagePlace::ClaudeMarketplace,
    PackagePlace::CodexMarketplace,
    PackagePlace::OpencodeNpm,
    PackagePlace::McpRegistry,
];

/// The kinds of parts a diagnosis knows (`COMPONENT_KINDS` of `extension-status-projection.ts`).
const DIAGNOSED: [LedgerComponentKind; 6] = [
    LedgerComponentKind::Skill,
    LedgerComponentKind::Agent,
    LedgerComponentKind::Command,
    LedgerComponentKind::Mcp,
    LedgerComponentKind::Cloud,
    LedgerComponentKind::HostPlugin,
];

/// What is wanted of the user for the secret `id` of `package`: which part wants it, and what it is called.
fn secret_of<'a>(package: &'a RuntimePackage, id: &str) -> (Option<&'a str>, Option<&'a str>) {
    let mut needs = package.secrets.iter();
    let need = needs.find(|need| need.get("id").and_then(Value::as_str) == Some(id));
    let text = |field: &str| need.and_then(|need| need.get(field)).and_then(Value::as_str);
    (text("componentId"), text("label").filter(|label| !label.is_empty()))
}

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

    /// The packages of the catalog that fit what is looked for, and that nobody looked anywhere else: what is only there
    /// is not taken for missing.
    pub fn search_sources(&self, request: &SourcesSearchRequest, search: String, language: &str) -> SourcesSearchReply {
        let is_offered = |package: &&Arc<CatalogPackage>| {
            !self.shelf.is_denied(&package.definition) && package.definition.check_names().is_ok()
        };
        let packages = self.shelf.packages().iter().filter(is_offered);
        let found = assistant::search(packages, &request.query, language);
        let catalog = if self.shelf.has_catalog() {
            PlaceAsked::Ok { source: PackagePlace::Catalog, matched: found.len(), skipped: 0 }
        } else {
            let detail = String::from("Customization catalog is unavailable");
            PlaceAsked::Failed { source: PackagePlace::Catalog, reason: PlaceFault::Format, detail }
        };
        let elsewhere = ELSEWHERE.into_iter().map(|source| PlaceAsked::Failed {
            source,
            reason: PlaceFault::Network,
            detail: String::from("This app does not search there"),
        });
        let installed = |id: &PackageId| {
            let rows = self.committed.packages.iter().filter(|row| row.key.id == *id);
            rows.filter(|row| counts_at(row, &request.directory))
                .map(|row| row.enabled)
                .reduce(|one, other| one || other)
        };
        let candidates = found.into_iter().map(|found| {
            let installed = installed(&found.id);
            Candidate::of(found, installed)
        });
        let result = SearchResult {
            search_id: search,
            query: request.query.clone(),
            candidates: candidates.collect(),
            sources: [catalog].into_iter().chain(elsewhere).collect(),
        };
        SourcesSearchReply::Found { result }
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
        let (own_name, id) = (self.texts(row, language).0, &request.package_id);
        let called = |part: &str| {
            let entry = package.entries.iter().find(|entry| id_of(entry) == Some(part));
            entry.and_then(|entry| entry.host_name.clone()).unwrap_or_else(|| own_name.clone())
        };
        let unmet = self.unmet(&row.key);
        let connectors = connectors_of(package).into_iter().filter_map(|connector| {
            let is_waiting = unmet.iter().any(|(own, needs)| *own == connector && needs.login.is_some())
                || self.works(&row.key, package, entry_of(package, &connector)?) == Some(Works::NeedsSignIn);
            let need = connector.needs.login.as_ref().map(|login| &login.service_id);
            (need.is_some() || is_waiting).then(|| AuthorizationItem::McpOauth {
                by: WantedBy {
                    prerequisite_id: need.unwrap_or(&connector.entry_id).clone(),
                    service_name: called(&connector.entry_id),
                    component_id: connector.entry_id.clone(),
                    label: connector.name.clone(),
                },
                authenticated: !is_waiting,
                status: if is_waiting { "needs_auth" } else { "connected" },
            })
        });
        let options = options_of(package, is_package_on(row), self.committed.secrets.of(&row.key));
        let options = options.into_iter().filter_map(|row| {
            let is_set = row.value != OptionValue::Unset;
            if let Some(secret) = row.key.strip_prefix("secret:") {
                let part = secret_of(package, secret).0.unwrap_or("$package").to_owned();
                let by = WantedBy {
                    prerequisite_id: secret.to_owned(),
                    service_name: called(&part),
                    component_id: part,
                    label: row.title,
                };
                return (is_set || row.required).then_some(AuthorizationItem::Secret { by, saved: is_set });
            }
            let key = row.key.strip_prefix("option:")?.to_owned();
            Some(AuthorizationItem::Option {
                by: WantedBy {
                    prerequisite_id: format!("{id}#option:{key}"),
                    service_name: own_name.clone(),
                    component_id: String::from("$package"),
                    label: row.title,
                },
                key,
                value: match row.kind {
                    OptionKind::Text => "string",
                    OptionKind::Number => "number",
                    OptionKind::Switch => "boolean",
                },
                description: row.help,
                required: row.required,
                sensitive: row.sensitive,
                configured: is_set,
            })
        });
        PackageAuthorizationReply::known(id.clone(), connectors.chain(options).collect())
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
        let missing = |part: Option<&str>| {
            let waiting = unmet.iter().filter(|(own, _)| part.is_none_or(|part| part == own.entry_id));
            let ids: BTreeSet<_> = waiting.flat_map(|(_, needs)| &needs.secrets).collect();
            let called = |id: &str| package.and_then(|package| secret_of(package, id).1).unwrap_or(id).to_owned();
            ids.into_iter().map(|id| MissingKey { id: id.clone(), label: called(id) }).collect()
        };
        // Its publisher lists them for the package as a whole.
        let tools = row.package.facts.tools.len();
        let read = self.loads.read(key, self.present());
        let entries = package.into_iter().flat_map(|package| package.entries.iter().map(move |entry| (package, entry)));
        let parts = entries.filter_map(|(package, entry)| {
            let text = |field: &str| entry.entry.get(field).and_then(Value::as_str);
            let (id, name) = (id_of(entry)?, text("sourceName")?);
            let kind = LedgerComponentKind::of_word(text("kind")?).filter(|kind| DIAGNOSED.contains(kind))?;
            let connector = row.connectors.iter().find(|connector| connector.entry_id == id);
            let own = || {
                let works = Works::of_package(read, [self.works(key, package, entry)]);
                Standing { waits: None, is_signed_in: false, works, ..row.standing }
            };
            let standing = connector.map_or_else(own, |connector| connector.standing);
            let standing = Standing { is_on: standing.is_on && entry.enabled, ..standing };
            Some(PartDiagnosis {
                component_id: id.to_owned(),
                kind: kind.word(),
                enabled: entry.enabled,
                name: entry.host_name.clone().unwrap_or_else(|| name.to_owned()),
                is: Readiness::of(&standing, missing(Some(id)), tools, connector.is_some()),
            })
        });
        let readiness = Readiness::of(&row.standing, missing(None), tools, !row.connectors.is_empty());
        let (status, is_on) = (self.status_of(row, language), row.package.enabled);
        PackageDiagnosis::of(status, is_on, at.epoch_millis().unsigned_abs(), readiness, parts.collect())
    }
}
