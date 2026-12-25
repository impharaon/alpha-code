//! Customization Center binding: projects the extensions host's published view (the ledger's
//! committed rows, their runtime state and the supervisor's quarantine) into the Customization
//! Center page. The ledger, its recovery and admission belong to the extensions host; this binding
//! decides nothing.

use codepuppy_contracts::entities::{InstallScope, ProjectId};
use codepuppy_contracts::primitives::Redacted;
use codepuppy_extensions::admission::LedgerEntryKind;
use codepuppy_extensions::conversion::ConversionNotice;
use codepuppy_extensions::definition::PackageDefinition;
use codepuppy_extensions::governance::PackageRuntimeState;
use codepuppy_extensions::skill_consent::{AskedSkill, SkillKey, SkillScope};
use codepuppy_storage::packages_db::{LedgerComponentKind, LedgerPackage};
use feature_customization::{
    CatalogItemCard, ConnectorRowView, ConnectorTransport, ConsentPrompt, CustomizationChannel, InstallPrompt, ItemRef,
    QuarantineBannerView, QuarantinedEntry, RuntimeStatus, SkillPrompt, SkillRef, ViewProps,
};

use crate::application::CustomizationWindow;
use crate::application::extensions_host::{ConsentView, ExtensionsView, PackageView};
use crate::windows::dots;

/// What `package` is called in `language`; never by its id as it stands, which says where it is from too.
pub fn name_of(package: &LedgerPackage, language: &str) -> String {
    let named = package.texts.as_ref().map(|texts| texts.text(language).name.trim());
    let id = package.key.id.as_str();
    let bare = id.split_once(':').map_or(id, |(_, name)| name);
    named.filter(|name| !name.is_empty()).unwrap_or(bare).to_owned()
}

/// Whether `package` is there where the project `project` is open: for all projects, or for this one.
pub(super) fn is_here(package: &LedgerPackage, project: Option<&ProjectId>) -> bool {
    match &package.key.scope {
        InstallScope::Global => true,
        InstallScope::Project { project_id } => Some(project_id) == project,
    }
}

pub(super) const fn status(state: PackageRuntimeState, awaits_project_trust: bool) -> RuntimeStatus {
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

/// One line for something a conversion could not carry over: where it was and what it was about.
fn note(notice: &ConversionNotice) -> String {
    let about = if notice.message.trim().is_empty() { &notice.code } else { &notice.message };
    if notice.path.trim().is_empty() { about.clone() } else { format!("{}: {about}", notice.path) }
}

/// The content of a skill the user can agree to; `None` while nothing of it was read.
pub fn skill_ref(asked: &AskedSkill) -> Option<SkillRef> {
    let AskedSkill { key: SkillKey { scope, server, uri }, content, revision, .. } = asked;
    let project = match scope {
        SkillScope::Global => None,
        SkillScope::Project(project) => Some(project.clone()),
    };
    let (server, uri) = (server.clone(), uri.clone());
    Some(SkillRef { project, server, uri, content: (*content)?, revision: *revision })
}

/// The page of the Customization Center that has `package`: the first of those it has something for.
pub fn channel_of(package: &LedgerPackage) -> CustomizationChannel {
    let has = |kind| package.components.iter().any(|component| component.kind == kind);
    let pages = [
        (LedgerComponentKind::Mcp, CustomizationChannel::Connectors),
        (LedgerComponentKind::Skill, CustomizationChannel::Skills),
        (LedgerComponentKind::Agent, CustomizationChannel::Agents),
    ];
    let page = pages.into_iter().find(|(kind, _)| has(*kind));
    page.map_or(CustomizationChannel::Packages, |(_, channel)| channel)
}

/// Whether the page `channel` lists `package`.
pub fn lists(channel: CustomizationChannel, package: &LedgerPackage) -> bool {
    let kind = match channel {
        CustomizationChannel::Skills => LedgerComponentKind::Skill,
        CustomizationChannel::Agents => LedgerComponentKind::Agent,
        CustomizationChannel::Connectors => LedgerComponentKind::Mcp,
        CustomizationChannel::Packages => return true,
    };
    package.components.iter().any(|component| component.kind == kind)
}

/// The Customization Center of `window`, for the project open in its chat and what the window was
/// `asked` to agree to. Package texts are shown in `language`.
pub fn props(
    view: &ExtensionsView,
    window: &CustomizationWindow,
    project: Option<&ProjectId>,
    asked: Option<&ConsentView>,
    language: &str,
) -> ViewProps {
    let item = |package: &LedgerPackage| ItemRef { id: package.key.id.clone(), scope: package.key.scope.clone() };
    let describe = |package: &LedgerPackage| {
        package.components.iter().map(|component| component.name.as_str()).collect::<Vec<_>>().join(" · ")
    };
    let mut props = ViewProps {
        channel: window.channel(),
        selected: window.selected().cloned(),
        import_path: window.import_input().to_owned(),
        ..ViewProps::default()
    };
    for PackageView { package, state, connector, transport, awaits_project_trust, options, .. } in
        view.packages.iter().filter(|row| lists(window.channel(), &row.package))
    {
        if window.selected() == Some(&item(package)) {
            props.options.clone_from(options);
            for option in &mut props.options {
                let draft = window.option_draft(&option.key).map(Redacted::expose_secret);
                option.draft = draft.map(|draft| if option.sensitive { dots(draft) } else { draft.clone() });
            }
        }
        if window.channel() == CustomizationChannel::Connectors {
            let reported = connector.map(|facts| facts.transport);
            let transport = transport.or(reported).unwrap_or(ConnectorTransport::Stdio);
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
    let offered = |definition: &PackageDefinition| {
        let kind = match window.channel() {
            CustomizationChannel::Skills => LedgerEntryKind::Skill,
            CustomizationChannel::Agents => LedgerEntryKind::Agent,
            CustomizationChannel::Connectors => LedgerEntryKind::Mcp,
            CustomizationChannel::Packages => return true,
        };
        definition.entries.iter().any(|entry| entry.kind == kind)
    };
    props.catalog = view
        .catalog
        .iter()
        .map(|offer| &offer.definition)
        .filter(|definition| offered(definition))
        .map(|definition| {
            let text = definition.text(language);
            CatalogItemCard {
                item: ItemRef { id: definition.id.clone(), scope: InstallScope::Global },
                name: text.name.clone(),
                description: text.description.clone(),
                status: if definition.host_code { RuntimeStatus::NeedsConsent } else { RuntimeStatus::Disabled },
            }
        })
        .collect();
    props.notice = window.notice();
    props.consent = asked.map(|asked| {
        let text = asked.definition.text(language);
        ConsentPrompt {
            item: ItemRef { id: asked.key.id.clone(), scope: asked.key.scope.clone() },
            name: text.name.clone(),
            description: text.description.clone(),
            notes: asked.notices.iter().map(note).collect(),
        }
    });
    props.requested = view.requested.first().map(|asked| {
        let text = asked.definition.text(language);
        InstallPrompt {
            request: asked.request.clone(),
            name: text.name.clone(),
            description: text.description.clone(),
            package: asked.definition.id.clone(),
            directory: asked.directory.as_ref().map(|directory| directory.as_str().to_owned()),
            runs_code: asked.definition.host_code,
        }
    });
    let prompt = |asked: &AskedSkill| {
        let AskedSkill { name, server_name, description, .. } = asked.clone();
        Some(SkillPrompt { skill: skill_ref(asked)?, name, server_name, description })
    };
    props.skills = view.skills.iter().filter_map(prompt).collect();
    props.unserved_shell.clone_from(&view.unserved_shell);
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
