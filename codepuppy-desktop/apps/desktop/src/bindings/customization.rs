//! Customization Center binding: projects the extensions host's published view (the ledger's
//! committed rows, their runtime state and the supervisor's quarantine) into the Customization
//! Center page. The ledger, its recovery and admission belong to the extensions host; this binding
//! decides nothing.

use codepuppy_contracts::entities::{InstallScope, ProjectId};
use codepuppy_extensions::governance::PackageRuntimeState;
use codepuppy_storage::packages_db::{LedgerComponentKind, LedgerPackage};
use feature_customization::{
    CatalogItemCard, ConnectorRowView, ConnectorTransport, CustomizationChannel, ItemRef, QuarantineBannerView,
    QuarantinedEntry, RuntimeStatus, ViewProps,
};

use crate::application::extensions_host::{ExtensionsView, PackageView};
use crate::windows::CustomizationWindow;

const fn status(state: PackageRuntimeState, awaits_project_trust: bool) -> RuntimeStatus {
    match state {
        PackageRuntimeState::Active => RuntimeStatus::Enabled,
        PackageRuntimeState::Disabled => RuntimeStatus::Disabled,
        PackageRuntimeState::NeedsAuth => RuntimeStatus::NeedsAuth,
        PackageRuntimeState::NeedsConsent if awaits_project_trust => RuntimeStatus::NeedsProjectTrust,
        PackageRuntimeState::NeedsConsent => RuntimeStatus::NeedsConsent,
        PackageRuntimeState::Quarantined(_) => RuntimeStatus::Quarantined,
        PackageRuntimeState::PendingReload => RuntimeStatus::PendingReload,
    }
}

/// The Customization Center of `window`, for the project open in its chat.
pub fn props(view: &ExtensionsView, window: &CustomizationWindow, project: Option<&ProjectId>) -> ViewProps {
    let item = |package: &LedgerPackage| ItemRef { id: package.key.id.clone(), scope: package.key.scope.clone() };
    let wanted = |package: &LedgerPackage| {
        let kind = match window.channel {
            CustomizationChannel::Skills => LedgerComponentKind::Skill,
            CustomizationChannel::Agents => LedgerComponentKind::Agent,
            CustomizationChannel::Connectors => LedgerComponentKind::Mcp,
            CustomizationChannel::Packages => return true,
        };
        package.components.iter().any(|component| component.kind == kind)
    };
    let describe = |package: &LedgerPackage| {
        package.components.iter().map(|component| component.name.as_str()).collect::<Vec<_>>().join(" · ")
    };
    let mut props = ViewProps { channel: window.channel, selected: window.selected.clone(), ..ViewProps::default() };
    for PackageView { package, state, connector, awaits_project_trust, .. } in
        view.packages.iter().filter(|row| wanted(&row.package))
    {
        if window.channel == CustomizationChannel::Connectors {
            let transport = connector.map_or(ConnectorTransport::Stdio, |facts| facts.transport);
            props.connectors.push(ConnectorRowView {
                item: item(package),
                name: package.key.id.as_str().to_owned(),
                description: describe(package),
                transport,
                status: status(*state, *awaits_project_trust),
            });
        } else {
            props.installed.push(CatalogItemCard {
                item: item(package),
                name: package.key.id.as_str().to_owned(),
                description: describe(package),
                status: status(*state, *awaits_project_trust),
            });
        }
    }
    props.quarantine = QuarantineBannerView {
        entries: view
            .packages
            .iter()
            .filter(|row| row.quarantined)
            .map(|row| &row.package)
            .map(|package| QuarantinedEntry { item: item(package), name: package.key.id.as_str().to_owned() })
            .collect(),
    };
    props.project_trust = project
        .filter(|project| {
            view.packages.iter().any(|row| {
                matches!(&row.package.key.scope, InstallScope::Project { project_id } if project_id == *project)
                    && row.awaits_project_trust
            })
        })
        .cloned();
    props
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn needs_consent_distinguishes_project_trust_from_permission_consent() {
        assert_eq!(status(PackageRuntimeState::NeedsConsent, true), RuntimeStatus::NeedsProjectTrust);
        assert_eq!(status(PackageRuntimeState::NeedsConsent, false), RuntimeStatus::NeedsConsent);
    }
}
