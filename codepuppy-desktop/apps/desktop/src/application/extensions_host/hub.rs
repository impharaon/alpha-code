//! What the engine's own tools are told of the packages: what is installed, what can be, and how each is.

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
        let items = view.packages.iter().filter(asked).map(|row| {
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
        });
        HubStatusReply::Items { items: items.collect() }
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

    /// The plan an install card shows. The wire has no shape for one yet, so a known package is told
    /// it is unavailable rather than unknown.
    pub fn hub_install_subject(&self, request: &HubInstallSubjectRequest) -> HubInstallSubjectReply {
        let known = match &request.subject {
            InstallSubjectRef::Reference(id) => {
                self.shelf.packages().iter().any(|offer| offer.definition.id.as_str() == id)
            }
            InstallSubjectRef::Created(_) => true,
        };
        HubInstallSubjectReply::failed(if known {
            InstallSubjectFailure::Unavailable
        } else {
            InstallSubjectFailure::UnknownEntry
        })
    }
}
