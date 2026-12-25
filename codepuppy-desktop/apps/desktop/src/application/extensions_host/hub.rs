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
        if let Ledger::Unavailable(error) = &self.ledger {
            warnings.push(format!("package ledger unreadable: {error}"));
        }
        if self.shelf.packages.is_empty() {
            warnings.push(String::from("catalog unavailable: it was not refreshed since the app started"));
        }
        let view = self.view();
        let reason = |code, detail: Option<&str>| Some(HubStateReason { code, detail: detail.map(str::to_owned) });
        let installed = view.packages.iter().map(|row| {
            let package = &row.package;
            let elsewhere = package.project_path.as_ref().is_some_and(|path| path.as_str() != request.directory);
            let (state, state_reason) = match row.state {
                PackageRuntimeState::Disabled => (HubStateWord::Installed, reason(HubReasonCode::Disabled, None)),
                _ if elsewhere => (
                    HubStateWord::Installed,
                    reason(HubReasonCode::NotLoaded, Some("This package applies to another project")),
                ),
                PackageRuntimeState::Active => (HubStateWord::Available, None),
                PackageRuntimeState::PendingReload => {
                    let why =
                        if row.failed_to_load { HubReasonCode::ReloadFailed } else { HubReasonCode::ReloadWaiting };
                    (HubStateWord::ReloadPending, reason(why, None))
                }
                PackageRuntimeState::NeedsAuth => {
                    (HubStateWord::Installed, reason(HubReasonCode::NotLoaded, Some("needs authorization")))
                }
                PackageRuntimeState::NeedsConsent => {
                    (HubStateWord::Installed, reason(HubReasonCode::NotLoaded, Some("needs the user's consent")))
                }
                PackageRuntimeState::Quarantined(_) => {
                    (HubStateWord::Installed, reason(HubReasonCode::NotLoaded, Some("stopped after crashes")))
                }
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
        if let Ledger::Unavailable(error) = &self.ledger {
            return HubStatusReply::Failed { error: format!("package ledger unreadable: {error}") };
        }
        let asked = |row: &&PackageView| {
            let package = &row.package;
            let id = request.package_id.as_deref();
            let kind = request.kind.as_deref();
            package.project_path.as_ref().is_none_or(|path| path.as_str() == request.directory)
                && id.is_none_or(|id| {
                    package.key.id.as_str() == id || package.components.iter().any(|component| component.entry_id == id)
                })
                && kind.is_none_or(|kind| package.components.iter().any(|component| kind_word(component.kind) == kind))
        };
        let view = self.view();
        let items = view.packages.iter().filter(asked).map(|row| {
            let (state, actions) = self.status_words(row);
            HubStatusItem {
                package_id: row.package.key.id.as_str().to_owned(),
                scope_key: scope_key(&row.package.key.scope).to_owned(),
                name: Some(self.texts(&row.package, language).0),
                state: state.to_owned(),
                actions: actions.iter().map(|action| (*action).to_owned()).collect(),
                operation: String::from("idle"),
                observation: StatusObservation::Current,
            }
        });
        HubStatusReply::Items { items: items.collect() }
    }

    fn status_words(&self, row: &PackageView) -> (&'static str, &'static [&'static str]) {
        let authorized = !self.connections_of(&row.package.key).is_empty();
        match row.state {
            PackageRuntimeState::Disabled => ("disabled", &["details"]),
            PackageRuntimeState::Quarantined(_) => ("startup_isolated", &["details", "retry"]),
            PackageRuntimeState::NeedsConsent => ("error", &["details", "retry"]),
            PackageRuntimeState::NeedsAuth if row.trouble == Some(PackageTrouble::NeedsKey) => {
                ("needs_config", &["configure", "get_api_key"])
            }
            PackageRuntimeState::NeedsAuth => ("needs_auth", &["authorize"]),
            PackageRuntimeState::PendingReload => ("unknown", &["details"]),
            PackageRuntimeState::Active => match (row.connector, authorized) {
                (Some(ConnectorHealth::Failed), true) => ("authorized_disconnected", &["reconnect", "reauthorize"]),
                (Some(ConnectorHealth::Failed), false) => ("error", &["reconnect", "details"]),
                (Some(ConnectorHealth::Starting), _) => ("connecting", &["details"]),
                (Some(ConnectorHealth::Connected), true) => ("enabled", &["reconnect", "reauthorize", "details"]),
                (Some(ConnectorHealth::Connected), false) => ("enabled", &["reconnect", "details"]),
                (_, true) => ("enabled", &["reauthorize", "details"]),
                (_, false) => ("enabled", &["details"]),
            },
        }
    }

    /// The plan an install card shows. The wire has no shape for one yet, so a known package is told
    /// it is unavailable rather than unknown.
    pub fn hub_install_subject(&self, request: &HubInstallSubjectRequest) -> HubInstallSubjectReply {
        let known = match &request.subject {
            InstallSubjectRef::Reference(id) => {
                self.shelf.packages.iter().any(|offer| offer.definition.id.as_str() == id)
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

/// The kernel's word for a component kind.
const fn kind_word(kind: LedgerComponentKind) -> &'static str {
    match kind {
        LedgerComponentKind::Skill => "skill",
        LedgerComponentKind::Agent => "agent",
        LedgerComponentKind::Command => "command",
        LedgerComponentKind::Mcp => "mcp",
        LedgerComponentKind::Hook => "hook",
        LedgerComponentKind::Lsp => "lsp",
        LedgerComponentKind::Monitor => "monitor",
        LedgerComponentKind::OutputStyle => "output-style",
        LedgerComponentKind::HostPlugin => "opencode-plugin",
        LedgerComponentKind::Cloud => "cloud",
    }
}
