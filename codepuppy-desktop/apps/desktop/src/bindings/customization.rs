//! Customization Center binding: projects the extensions ledger's committed rows, the runtime
//! projection and the supervisor's quarantine into the Customization Center page. The ledger, its
//! recovery and admission belong to the extensions host; this binding decides nothing.

use codepuppy_contracts::entities::{InstallScope, ProjectId};
use codepuppy_extensions::governance::PackageRuntimeState;
use codepuppy_storage::packages_db::{LedgerComponentKind, LedgerPackage};
use feature_customization::{
    CatalogItemCard, ConnectorRowView, ConnectorTransport, CustomizationChannel, ItemRef, QuarantineBannerView,
    QuarantinedEntry, RuntimeStatus, ViewProps,
};

use crate::application::extensions_host::ExtensionsHost;
use crate::windows::CustomizationWindow;

const fn status(state: PackageRuntimeState) -> RuntimeStatus {
    match state {
        PackageRuntimeState::Active => RuntimeStatus::Enabled,
        PackageRuntimeState::Disabled => RuntimeStatus::Disabled,
        PackageRuntimeState::NeedsAuth => RuntimeStatus::NeedsAuth,
        PackageRuntimeState::NeedsConsent => RuntimeStatus::NeedsProjectTrust,
        PackageRuntimeState::Quarantined(_) => RuntimeStatus::Quarantined,
        PackageRuntimeState::PendingReload => RuntimeStatus::PendingReload,
    }
}

/// The Customization Center of `window`, for the project open in its chat.
pub fn props(host: &ExtensionsHost, window: &CustomizationWindow, project: Option<&ProjectId>) -> ViewProps {
    let installed = host.installed().unwrap_or_default();
    let projection = host.projection();
    let status_of = |package: &LedgerPackage| {
        projection
            .packages
            .iter()
            .find(|row| row.package.id == package.key.id && row.package.scope == package.key.scope)
            .map_or(RuntimeStatus::Disabled, |row| status(row.state))
    };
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
    for package in installed.iter().filter(|package| wanted(package)) {
        if window.channel == CustomizationChannel::Connectors {
            let transport = host.connector(&package.key.id).map_or(ConnectorTransport::Stdio, |facts| facts.transport);
            props.connectors.push(ConnectorRowView {
                item: item(package),
                name: package.key.id.as_str().to_owned(),
                description: describe(package),
                transport,
                status: status_of(package),
            });
        } else {
            props.installed.push(CatalogItemCard {
                item: item(package),
                name: package.key.id.as_str().to_owned(),
                description: describe(package),
                status: status_of(package),
            });
        }
    }
    props.quarantine = QuarantineBannerView {
        entries: installed
            .iter()
            .filter(|package| host.is_quarantined(&package.key.id))
            .map(|package| QuarantinedEntry { item: item(package), name: package.key.id.as_str().to_owned() })
            .collect(),
    };
    props.project_trust = project
        .filter(|project| {
            installed.iter().any(|package| {
                matches!(&package.key.scope, InstallScope::Project { project_id } if project_id == *project)
                    && host.awaits_project_trust(package)
            })
        })
        .cloned();
    props
}
