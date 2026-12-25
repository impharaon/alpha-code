//! Customization Center binding: projects the extensions host's published view (the ledger's
//! committed rows, their runtime state and the supervisor's quarantine) into the Customization
//! Center page. The ledger, its recovery and admission belong to the extensions host; this binding
//! decides nothing.

use codepuppy_contracts::entities::{CanonicalDirectory, InstallScope, PackageId, ProjectId};
use codepuppy_contracts::primitives::Redacted;
use codepuppy_extensions::admission::LedgerEntryKind;
use codepuppy_extensions::builtin::{AGENTS, BuiltinEdit, BuiltinPolicy, COMMANDS};
use codepuppy_extensions::connector_failure::{ConnectorFailure, NetLayer};
use codepuppy_extensions::conversion::ConversionNotice;
use codepuppy_extensions::facts::{self, ComponentFacts, PackageFacts, SupportTier};
use codepuppy_extensions::governance::{ConnectorHealth, PackageRuntimeState};
use codepuppy_extensions::skill_consent::{AskedSkill, SkillKey, SkillScope};
use codepuppy_storage::packages_db::{LedgerComponentKind, LedgerPackage};
use codepuppy_ui::i18n::I18nCatalog;
use codepuppy_ui::{ChoiceLabel, Locale, Message};
use feature_customization::{
    AboutPackage, Builtin, BuiltinChange, BuiltinView, ConnectorView, ConsentPrompt, CustomizationChannel,
    InstallPrompt, InstalledPackage, ItemRef, NoticeView, Offer, PartKind, PartText, PartView, Reach, Reading,
    RuleView, RuntimeStatus, Shown, SkillPrompt, SkillRef, Standing, Support, ToolRule, ViewProps,
};

use crate::application::extensions_host::{ConnectorWait, ConsentView, ExtensionsView, HeldConnector, PackageView};
use crate::application::{CustomizationWindow, language};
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

/// How `package` stands.
pub(super) const fn status_of(package: &PackageView) -> RuntimeStatus {
    match package.state {
        PackageRuntimeState::PendingReload if package.failed_to_load => RuntimeStatus::NotLoaded,
        state => status(state, package.awaits_project_trust),
    }
}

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

/// What of the host the page shows, beside what is the window's own.
pub struct Known<'a> {
    pub view: &'a ExtensionsView,
    /// How far the installed packages were read.
    pub ledger: Reading,
    pub catalog: Reading,
    /// The project that is open in the chat of the window.
    pub project: Option<(ProjectId, CanonicalDirectory)>,
    /// What the window was asked to agree to.
    pub asked: Option<&'a ConsentView>,
    pub is_signed_in: bool,
    pub is_checking: bool,
    pub locale: Locale,
}

const fn kind_of(kind: LedgerEntryKind) -> PartKind {
    match kind {
        LedgerEntryKind::Mcp => PartKind::Connector,
        LedgerEntryKind::Skill | LedgerEntryKind::Command => PartKind::Skill,
        LedgerEntryKind::Agent => PartKind::Agent,
        LedgerEntryKind::Cloud => PartKind::Cloud,
        LedgerEntryKind::Hook
        | LedgerEntryKind::Lsp
        | LedgerEntryKind::Monitor
        | LedgerEntryKind::OutputStyle
        | LedgerEntryKind::HostPlugin => PartKind::Other,
    }
}

/// The words of the released client for a cloud task that is published without any.
fn cloud_words(id: &str) -> Option<(Message, Message)> {
    Some(match id {
        "cloud:code-review" => (Message::CustomizationCloudReview, Message::CustomizationCloudReviewDetail),
        "cloud:research" => (Message::CustomizationCloudResearch, Message::CustomizationCloudResearchDetail),
        "cloud:docs" => (Message::CustomizationCloudDocs, Message::CustomizationCloudDocsDetail),
        _ => return None,
    })
}

/// The first line of `text`, which is all a card has room for.
fn first_line(text: &str) -> String {
    text.trim().lines().next().unwrap_or_default().trim_end().to_owned()
}

fn part(facts: &ComponentFacts, is_on: bool) -> PartView {
    let title = facts.title.as_deref().map(str::trim).filter(|title| !title.is_empty()).unwrap_or(&facts.name);
    let (title, description) = match cloud_words(&facts.id) {
        Some((title, description)) => (title.into(), description.into()),
        None => (ChoiceLabel::from(title.to_owned()), first_line(&facts.description).into()),
    };
    PartView {
        id: facts.id.clone(),
        kind: kind_of(facts.kind),
        name: facts.name.clone(),
        title,
        description,
        is_on,
        sends: facts.sends.clone(),
        minutes: facts.minutes,
        reach: facts.reach.as_ref().map(|reach| match reach {
            facts::Reach::Program(command) => Reach::Program(command.clone()),
            facts::Reach::Address(address) => Reach::Address(address.clone()),
        }),
        connector: None,
    }
}

/// What the user reads about what a connector failed at, as the released client says it (`mcpFailureReason`).
pub const fn failure_words(failure: ConnectorFailure) -> Option<Message> {
    Some(match failure {
        ConnectorFailure::Net(NetLayer::Policy) => Message::CustomizationFailurePolicy,
        ConnectorFailure::Net(NetLayer::Dns) => Message::CustomizationFailureDns,
        ConnectorFailure::Net(NetLayer::Tcp) => Message::CustomizationFailureTcp,
        ConnectorFailure::Net(NetLayer::ConnectTimeout) => Message::CustomizationFailureConnectTimeout,
        ConnectorFailure::Net(NetLayer::TlsSilent) => Message::CustomizationFailureTlsSilent,
        ConnectorFailure::Net(NetLayer::TlsFailed) => Message::CustomizationFailureTlsFailed,
        ConnectorFailure::Net(NetLayer::TlsCertificate) => Message::CustomizationFailureTlsCertificate,
        ConnectorFailure::Net(NetLayer::Http) => Message::CustomizationFailureHttp,
        ConnectorFailure::Net(NetLayer::Timeout) => Message::CustomizationFailureTimeout,
        ConnectorFailure::NothingServes => Message::CustomizationFailureNothingServes,
        ConnectorFailure::FolderMissing => Message::CustomizationFailureFolder,
        ConnectorFailure::FolderNoRepository => Message::CustomizationFailureRepository,
        ConnectorFailure::ProgramMissing => Message::CustomizationFailureProgram,
        ConnectorFailure::DockerMissing => Message::CustomizationFailureDockerMissing,
        ConnectorFailure::DockerStopped => Message::CustomizationFailureDockerStopped,
        ConnectorFailure::NotDownloaded => Message::CustomizationFailureDownload,
        ConnectorFailure::AppMissing => Message::CustomizationFailureAppMissing,
        ConnectorFailure::AppClosed => Message::CustomizationFailureAppClosed,
        ConnectorFailure::AppSilent => Message::CustomizationFailureAppSilent,
        ConnectorFailure::AppDisplaced => Message::CustomizationFailureAppDisplaced,
        ConnectorFailure::NotStarted => Message::CustomizationFailureStart,
        ConnectorFailure::StartTimeout => Message::CustomizationFailureStartTimeout,
        ConnectorFailure::SignIn
        | ConnectorFailure::ClientInvalid
        | ConnectorFailure::ClientUnknown
        | ConnectorFailure::Denied
        | ConnectorFailure::Expired => Message::CustomizationFailureSignIn,
        ConnectorFailure::Protocol => Message::CustomizationFailureProtocol,
        ConnectorFailure::Broken => Message::CustomizationFailureBroken,
        ConnectorFailure::Cancelled => return None,
    })
}

fn connector(held: &HeldConnector) -> ConnectorView {
    let standing = match (held.waits, held.health) {
        (Some(ConnectorWait::Key), _) => Standing::NeedsKey,
        (Some(ConnectorWait::SignIn), _) | (None, Some(ConnectorHealth::NeedsAuth)) => Standing::NeedsSignIn,
        (None, Some(ConnectorHealth::Failed)) => Standing::Failed(held.failure.and_then(failure_words)),
        (None, _) => Standing::Fine,
    };
    ConnectorView { transport: held.transport, standing }
}

fn about(facts: &PackageFacts, name: String, description: &str, is_on: impl Fn(&str) -> bool) -> AboutPackage {
    let parts = facts.components.iter().map(|facts| part(facts, is_on(&facts.id))).collect();
    AboutPackage {
        description: first_line(description),
        version: facts.version.clone(),
        author: facts.author.clone(),
        support: match facts.support {
            SupportTier::FirstParty => Support::FirstParty,
            SupportTier::Curated => Support::Curated,
            SupportTier::Community => Support::Community,
        },
        is_reviewed: facts.is_reviewed,
        category: facts.category.clone(),
        licence: facts.licence.clone(),
        programs: facts.programs.clone(),
        tools: facts.tools.clone(),
        keys: facts.keys.clone(),
        parts,
        name,
    }
}

fn installed(row: &PackageView, known: &Known<'_>, window: &CustomizationWindow) -> InstalledPackage {
    let package = &row.package;
    let language = language(known.locale);
    let description = package.texts.as_ref().map(|texts| texts.text(language).description.as_str());
    let is_on = |id: &str| package.components.iter().any(|part| part.entry_id == id && part.enabled);
    let mut about = about(&package.facts, name_of(package, language), description.unwrap_or_default(), is_on);
    for part in &mut about.parts {
        part.connector = row.connectors.iter().find(|held| held.entry_id == part.id).map(connector);
    }
    let mut shelf = known.view.shelf.iter().flatten();
    InstalledPackage {
        item: ItemRef { id: package.key.id.clone(), scope: package.key.scope.clone() },
        about,
        status: status_of(row),
        needs_key: row.needs_key(),
        has_options: !row.options.is_empty(),
        update: row.update.clone(),
        is_from_catalog: package.is_from_catalog,
        is_withdrawn: row.is_withdrawn,
        runs_code: package.components.iter().any(|part| part.kind == LedgerComponentKind::HostPlugin),
        place: shelf.position(|id| *id == package.key.id),
        is_busy: window.waits_for(&package.key.id),
    }
}

/// More of the part with the id `part` in `package`, for its own page.
fn part_text(package: &LedgerPackage, part: &str) -> PartText {
    let parts = &package.facts.components;
    let Some(facts) = parts.iter().find(|facts| facts.id == part) else { return PartText::default() };
    let rule = |own: &facts::RuleFacts| RuleView {
        tool: own.tool.clone(),
        pattern: own.pattern.clone(),
        rule: match own.rule {
            facts::ToolRule::Allowed => ToolRule::Allowed,
            facts::ToolRule::Asked => ToolRule::Asked,
            facts::ToolRule::Denied => ToolRule::Denied,
        },
    };
    let title = |name: &String| {
        let skill = parts.iter().find(|part| part.kind == LedgerEntryKind::Skill && part.name == *name);
        skill.and_then(|skill| skill.title.clone()).unwrap_or_else(|| name.clone())
    };
    let agent = &facts.agent;
    PartText {
        instruction: facts.instruction.clone(),
        files: facts.files.clone(),
        rules: facts.rules.iter().map(rule).collect(),
        model: agent.model.clone(),
        effort: agent.effort.clone(),
        memory: agent.memory.clone(),
        turns: agent.turns,
        skills: agent.skills.iter().map(title).collect(),
    }
}

/// The abilities the engine brings itself in the order of the page, with what the user changed about them.
pub fn builtin(policy: &BuiltinPolicy) -> Vec<BuiltinView> {
    let agents = AGENTS.into_iter().map(|name| BuiltinView {
        ability: Builtin::Agent(name.to_owned()),
        is_hidden: policy.hidden.contains(name),
        is_disabled: policy.disabled.contains(name),
        text: policy.instructions.get(name).cloned(),
    });
    let commands = COMMANDS.into_iter().map(|name| BuiltinView {
        ability: Builtin::Command(name.to_owned()),
        is_hidden: false,
        is_disabled: false,
        text: policy.templates.get(name).cloned(),
    });
    agents.chain(commands).collect()
}

/// The change of the page as the extensions domain takes it.
pub fn builtin_edit(change: BuiltinChange) -> BuiltinEdit {
    match change {
        BuiltinChange::Hide { agent, is_hidden } => BuiltinEdit::Hide { agent, is_hidden },
        BuiltinChange::Disable { agent, is_disabled } => BuiltinEdit::Disable { agent, is_disabled },
        BuiltinChange::Rewrite { ability: Builtin::Agent(agent), text } => BuiltinEdit::Instruct { agent, text },
        BuiltinChange::Rewrite { ability: Builtin::Command(command), text } => BuiltinEdit::Template { command, text },
        BuiltinChange::Defaults => BuiltinEdit::Reset,
    }
}

/// The Customization Center of `window`.
pub fn props(known: &Known<'_>, window: &CustomizationWindow) -> ViewProps {
    let Known { view, locale, .. } = known;
    let language = language(*locale);
    let project = known.project.as_ref().map(|(project, _)| project);
    let is_here = |scope: &InstallScope| match scope {
        InstallScope::Global => true,
        InstallScope::Project { project_id } => Some(project_id) == project,
    };
    let rows = || view.packages.iter().filter(|row| is_here(&row.package.key.scope));
    let mut packages: Vec<_> = rows().map(|row| installed(row, known, window)).collect();
    packages.sort_by_cached_key(|package| package.about.name.to_lowercase());

    let shown = window.selected();
    let shown = rows()
        .find(|row| shown.is_some_and(|item| row.package.key.id == item.id && row.package.key.scope == item.scope));
    let mut options = shown.map(|row| row.options.clone()).unwrap_or_default();
    for option in &mut options {
        let draft = window.option_draft(&option.key).map(Redacted::expose_secret);
        option.draft = draft.map(|draft| if option.sensitive { dots(draft) } else { draft.clone() });
    }
    let part = match (shown, window.shown()) {
        (Some(row), Shown::Part { part, .. }) => part_text(&row.package, part),
        _ => PartText::default(),
    };

    let is_there = |id: &PackageId| {
        view.packages.iter().any(|row| row.package.key.id == *id && row.package.key.scope == InstallScope::Global)
    };
    let offers = view.catalog.iter().filter(|offer| !is_there(&offer.definition.id)).map(|offer| {
        let (id, text) = (&offer.definition.id, offer.definition.text(language));
        Offer {
            package: id.clone(),
            about: about(&offer.facts, text.name.clone(), &text.description, |_| true),
            place: view.shelf.iter().flatten().position(|own| own == id).unwrap_or(usize::MAX),
            is_busy: window.waits_for(id),
        }
    });

    let say = I18nCatalog::new(*locale);
    let notice = window.notice().map(|said| NoticeView {
        look: said.look,
        words: match said.about {
            Some(ChoiceLabel::Message(about)) => say.filled(said.message, say.text_or_key(about)).into(),
            Some(ChoiceLabel::Text(about)) => say.filled(said.message, &about).into(),
            None => said.message.into(),
        },
    });
    let consent = known.asked.map(|asked| {
        let text = asked.definition.text(language);
        ConsentPrompt {
            item: ItemRef { id: asked.key.id.clone(), scope: asked.key.scope.clone() },
            name: text.name.clone(),
            description: text.description.clone(),
            runs_code: asked.definition.host_code,
            notes: asked.notices.iter().map(note).collect(),
        }
    });
    let requested = view.requested.first().map(|asked| {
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
    let awaits_trust = |project: &&ProjectId| {
        view.packages.iter().any(|row| {
            matches!(&row.package.key.scope, InstallScope::Project { project_id } if project_id == *project)
                && row.awaits_project_trust
        })
    };
    ViewProps {
        locale: *locale,
        channel: window.channel(),
        shown: window.shown().clone(),
        search: window.search().to_owned(),
        installed: packages,
        ledger: known.ledger,
        builtin: if known.ledger == Reading::Known { builtin(&view.builtin) } else { Vec::new() },
        builtin_text: window.builtin_text().to_owned(),
        offers: offers.collect(),
        catalog: known.catalog,
        project: known
            .project
            .as_ref()
            .map(|(_, directory)| directory.as_str().rsplit('/').next().unwrap_or_default().to_owned()),
        is_signed_in: known.is_signed_in,
        is_checking: known.is_checking,
        tab: window.tab(),
        part,
        dialog: window.dialog(),
        import_path: window.import_input().to_owned(),
        options,
        project_trust: project.filter(awaits_trust).cloned(),
        is_not_loaded: view.is_not_loaded,
        notice,
        consent,
        requested,
        skills: view.skills.iter().filter_map(prompt).collect(),
        cloud_tasks: Vec::new(),
    }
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
