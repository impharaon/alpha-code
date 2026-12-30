//! Customization Center binding: projects the extensions host's published view (the ledger's
//! committed rows, their runtime state and the supervisor's quarantine) into the Customization
//! Center page. The ledger, its recovery and admission belong to the extensions host; this binding
//! decides nothing.

use codepuppy_automation::LocalZone;
use codepuppy_contracts::entities::{CanonicalDirectory, InstallScope, PackageId, ProjectId};
use codepuppy_contracts::primitives::{Redacted, UtcTimestamp};
use codepuppy_contracts::session::NetLayer;
use codepuppy_extensions::admission::LedgerEntryKind;
use codepuppy_extensions::builtin::{AGENTS, BuiltinEdit, BuiltinPolicy, COMMANDS, is_agent};
use codepuppy_extensions::call_log::{CallEnd, ConnectorCall};
use codepuppy_extensions::catalog::ReadingState;
use codepuppy_extensions::connector_failure::ConnectorFailure;
use codepuppy_extensions::connector_verdict::Verdict;
use codepuppy_extensions::facts::{self, ComponentFacts, PackageFacts, SupportTier};
use codepuppy_extensions::foreign::{
    EntryOutcome, ForeignKind, ForeignScope, ForeignTool, UnimportableReason, UnmappedField, UnmappedFieldKind, Unread,
};
use codepuppy_extensions::foreign_import::{
    ForeignBatchOutcome, ForeignConflictKind, ForeignImportPhase, ForeignRowProjection, ForeignRowState,
};
use codepuppy_extensions::key::PackageKey;
use codepuppy_extensions::language_service::LanguageState;
use codepuppy_extensions::own_connector::OwnConnectorRefusal;
use codepuppy_extensions::sign_in::SignInTo;
use codepuppy_extensions::skill_consent::{AskedSkill, SkillKey, SkillScope};
use codepuppy_extensions::sources::newer::Checked;
use codepuppy_extensions::standing::{ConnectorWait, PackageRuntimeState, Standing, Unagreed, Works};
use codepuppy_models::BaseUrlRejection;
use codepuppy_settings::{
    KnownEntries, WrittenAgent, WrittenEffect, WrittenKind, WrittenMode, WrittenRef, WrittenRule,
};
use codepuppy_storage::packages_db::LedgerPackage;
use codepuppy_ui::components::{Status, ToastLook};
use codepuppy_ui::i18n::I18nCatalog;
use codepuppy_ui::{ChoiceLabel, Locale, Message};
use feature_customization::{
    AboutPackage, AccountOf, Builtin, BuiltinChange, BuiltinView, CallView, CallsView, ConnectorNeed, ConnectorView,
    ConsentPrompt, CustomizationChannel, ForeignImportView, ForeignPhase, ForeignRowStatus, ForeignRowView,
    InstallPrompt, InstalledPackage, ItemRef, NoticeView, Offer, OwnConnectorField, OwnConnectorView, PartKind,
    PartText, PartView, ProjectTrust, Reach, Reading, RuleView, RuntimeStatus, Said, Shown, SkillPrompt, SkillRef,
    Support, ToolRule, ToolsView, UnreadView, ViewProps, Written, WrittenView,
};

use super::automation::past_label;
use super::chat_installs::runs_itself;
use super::connector_start;
use super::package_tools::{self, KnownTools};
use super::settings::not_loaded;
use super::sources;
use crate::application::extensions_host::{ConsentView, ExtensionsView, HeldConnector, PackageView};
use crate::application::{CustomizationWindow, ForeignFailure, language};
use crate::windows::dots;

mod fields;

/// What `package` is called in `language`; never by its id as it stands, which says where it is from too.
pub fn name_of(package: &LedgerPackage, language: &str) -> String {
    let named = package.texts.as_ref().map(|texts| texts.text(language).name.trim());
    let id = package.key.id.as_str();
    let bare = id.split_once(':').map_or(id, |(_, name)| name);
    named.filter(|name| !name.is_empty()).unwrap_or(bare).to_owned()
}

/// What the package `id` is called in `locale`: as installed, asked for, or offered in the catalog.
pub fn package_name(view: &ExtensionsView, id: &PackageId, locale: Locale) -> String {
    let language = language(locale);
    if let Some(row) = view.packages.iter().find(|row| row.package.key.id == *id) {
        return name_of(&row.package, language);
    }
    let asked = view.consents.values().map(|asked| &asked.definition);
    let mut asked = asked.chain(view.requested.iter().map(|asked| &asked.definition));
    let offered = || view.catalog.iter().map(|offer| &offer.definition).find(|offer| offer.id == *id);
    let definition = asked.find(|asked| asked.id == *id).map(AsRef::as_ref).or_else(offered);
    definition.map_or_else(|| id.as_str().to_owned(), |definition| definition.text(language).name.clone())
}

/// Toast translation for a connection-test [`Verdict`].
pub fn verdict_notice(verdict: Verdict) -> Said {
    match verdict {
        Verdict::Healthy => Said::new(ToastLook::Success, Message::CustomizationConnectorHealthy),
        Verdict::NeedsAuth => Said::new(ToastLook::Warning, Message::CustomizationNeedsAuth),
        Verdict::Unknown => Said::new(ToastLook::Error, Message::CustomizationCannotTest),
        Verdict::Failed(failure) => match failure.and_then(failure_words) {
            Some(reason) => Said::new(ToastLook::Error, Message::CustomizationTestFailedBecause).about(reason),
            None => Said::new(ToastLook::Error, Message::CustomizationConnectorFailed),
        },
    }
}

/// What a check for something newer came to.
pub fn checked_notice(checked: Checked) -> Said {
    let (look, message, count) = match checked {
        Checked::Newer(newer) => (ToastLook::Info, Message::CustomizationUpdatesFound, newer),
        Checked::Unreached(away) => (ToastLook::Error, Message::CustomizationUnreached, away),
        Checked::Gone(gone) => (ToastLook::Info, Message::CustomizationNotListed, gone),
        Checked::Current => return Said::new(ToastLook::Success, Message::CustomizationUpToDate),
    };
    Said::new(look, message).about(count.to_string())
}

/// Toast translation for a settled [`ForeignBatchOutcome`].
pub fn foreign_outcome_notice(outcome: ForeignBatchOutcome) -> Option<Said> {
    let (look, message, imported) = match outcome {
        ForeignBatchOutcome::AllSucceeded { imported: 0 } => return None,
        ForeignBatchOutcome::AllSucceeded { imported } => {
            (ToastLook::Success, Message::CustomizationForeignImported, imported)
        }
        ForeignBatchOutcome::Partial { imported, .. } => {
            (ToastLook::Warning, Message::CustomizationForeignPartial, imported)
        }
        ForeignBatchOutcome::AllFailed { .. } => {
            return Some(Said::new(ToastLook::Error, Message::CustomizationForeignAllFailed));
        }
    };
    Some(Said::new(look, message).about(imported.to_string()))
}

/// The status of a package or a connector on the page, for the word the domain has for it.
pub(super) const fn status(state: PackageRuntimeState) -> RuntimeStatus {
    match state {
        PackageRuntimeState::Active => RuntimeStatus::Enabled,
        PackageRuntimeState::Works => RuntimeStatus::Ready,
        PackageRuntimeState::Failed => RuntimeStatus::Failed,
        PackageRuntimeState::Disabled => RuntimeStatus::Disabled,
        PackageRuntimeState::NeedsAuth(ConnectorWait::Key) => RuntimeStatus::NeedsKey,
        PackageRuntimeState::NeedsAuth(ConnectorWait::SignIn) => RuntimeStatus::NeedsAuth,
        PackageRuntimeState::NeedsConsent(Unagreed::Project) => RuntimeStatus::NeedsProjectTrust,
        PackageRuntimeState::NeedsConsent(Unagreed::ProjectDenied | Unagreed::Code) => RuntimeStatus::NeedsConsent,
        PackageRuntimeState::Quarantined(_) => RuntimeStatus::Quarantined,
        PackageRuntimeState::PendingReload => RuntimeStatus::PendingReload,
        PackageRuntimeState::NotLoaded => RuntimeStatus::NotLoaded,
    }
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
        (LedgerEntryKind::Mcp, CustomizationChannel::Connectors),
        (LedgerEntryKind::Skill, CustomizationChannel::Skills),
        (LedgerEntryKind::Agent, CustomizationChannel::Agents),
    ];
    let page = pages.into_iter().find(|(kind, _)| has(*kind));
    page.map_or(CustomizationChannel::Packages, |(_, channel)| channel)
}

/// Whether the page `channel` lists `package`.
pub fn lists(channel: CustomizationChannel, package: &LedgerPackage) -> bool {
    let kind = match channel {
        CustomizationChannel::Skills => LedgerEntryKind::Skill,
        CustomizationChannel::Agents => LedgerEntryKind::Agent,
        CustomizationChannel::Connectors => LedgerEntryKind::Mcp,
        CustomizationChannel::Packages => return true,
    };
    package.components.iter().any(|component| component.kind == kind)
}

const fn reading(state: ReadingState) -> Reading {
    match state {
        ReadingState::Loading => Reading::Loading,
        ReadingState::Failed => Reading::Failed,
        ReadingState::Known => Reading::Known,
    }
}

/// What of the host the page shows, beside what is the window's own.
pub struct Known<'a> {
    pub view: &'a ExtensionsView,
    /// What the user wrote into the configuration themselves.
    pub written: &'a KnownEntries,
    /// How far the installed packages were read.
    pub ledger: ReadingState,
    pub catalog: ReadingState,
    /// The project that is open in the chat of the window.
    pub project: Option<(ProjectId, CanonicalDirectory)>,
    /// What the window was asked to agree to.
    pub asked: Option<&'a ConsentView>,
    /// The tools of the package the window shows, once they are asked for.
    pub tools: Option<KnownTools<'a>>,
    pub is_signed_in: bool,
    pub is_checking: bool,
    /// The time, and what the clock on the wall makes of it.
    pub clock: (UtcTimestamp, &'a LocalZone),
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
pub(super) fn first_line(text: &str) -> String {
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
        ConnectorFailure::Net(NetLayer::Timeout) => Message::CustomizationFailureTimeout,
        ConnectorFailure::Http => Message::CustomizationFailureHttp,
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
    ConnectorView {
        transport: held.transport,
        status: status(held.standing.state()),
        needs: held.standing.needs().map(|needs| match needs {
            ConnectorWait::Key => ConnectorNeed::Key,
            ConnectorWait::SignIn => ConnectorNeed::SignIn,
        }),
        is_signed_in: held.standing.is_signed_in,
        is_unconfirmed: held.is_unconfirmed,
        failed_at: held.standing.works.failure().and_then(failure_words),
    }
}

/// What the user wrote into the configuration themselves, by name. An agent that is called like one of the engine is a
/// change of that, which is listed as such.
fn written(known: &Known<'_>, say: &I18nCatalog) -> Vec<WrittenView> {
    let view = |entry, description: &str, is_on, works| WrittenView {
        entry,
        description: first_line(description),
        status: status(Standing::of_written(is_on, works).state()),
        failed_at: works.failure().and_then(failure_words),
        start: None,
        wants_sign_in: false,
        is_signed_in: false,
        is_unconfirmed: false,
    };
    let (own, folder) = (known.written.entries(), known.project.as_ref().map(|(_, folder)| folder.as_str()));
    let connectors = own.connectors.iter().map(|own| {
        let entry = Written::Connector(own.name.clone());
        let Some(state) = known.view.written.get(&own.name) else { return view(entry, "", own.is_on, Works::Unseen) };
        let (works, start) = state.in_folder(folder);
        WrittenView {
            start: start.and_then(|start| connector_start::view(start, say)),
            wants_sign_in: state.wants_sign_in(folder),
            is_signed_in: state.is_signed_in,
            is_unconfirmed: state.is_unconfirmed,
            ..view(entry, "", own.is_on, works)
        }
    });
    let agents = own.agents.iter().filter(|own| !is_agent(&own.name));
    let agents = agents.map(|own| view(Written::Agent(own.name.clone()), &own.description, own.is_on, Works::Unseen));
    let mut entries: Vec<_> = connectors.chain(agents).collect();
    entries.sort_by_cached_key(|own| own.entry.name().to_lowercase());
    entries
}

/// What an agent of the user's own says of itself, for its page.
fn written_text(agent: &WrittenAgent) -> PartText {
    let rule = |own: &WrittenRule| RuleView {
        tool: own.tool.clone(),
        pattern: (own.resource != "*").then(|| own.resource.clone()),
        rule: match own.effect {
            WrittenEffect::Allow => ToolRule::Allowed,
            WrittenEffect::Ask => ToolRule::Asked,
            WrittenEffect::Deny => ToolRule::Denied,
        },
    };
    PartText {
        instruction: agent.instruction.clone(),
        rules: agent.rules.iter().map(rule).collect(),
        mode: Some(match agent.mode {
            WrittenMode::Primary => Message::CustomizationModePrimary,
            WrittenMode::Subagent => Message::CustomizationModeSubagent,
            WrittenMode::All => Message::CustomizationModeAll,
        }),
        model: agent.model.clone(),
        effort: agent.variant.clone(),
        turns: agent.steps,
        ..PartText::default()
    }
}

/// The connector the page asks something of the account with, as the extensions domain names it.
pub fn account_of(of: AccountOf) -> SignInTo {
    match of {
        AccountOf::Package { item: ItemRef { id, scope }, part } => SignInTo::Package(PackageKey { id, scope }, part),
        AccountOf::Written(name) => SignInTo::Written(name),
    }
}

/// What the page calls `entry`, as the settings domain does.
pub fn written_ref(entry: &Written) -> WrittenRef {
    let (kind, name) = match entry {
        Written::Connector(name) => (WrittenKind::Connector, name),
        Written::Agent(name) => (WrittenKind::Agent, name),
    };
    WrittenRef { kind, name: name.clone() }
}

/// `documents` is whether the document runtime of this app is there, where that is known.
fn about(
    facts: &PackageFacts,
    (name, description): (String, &str),
    documents: Option<bool>,
    is_on: impl Fn(&str) -> bool,
) -> AboutPackage {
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
        has_documents: documents.filter(|_| facts.needs_document_runtime),
        tools: facts.tools.clone(),
        keys: facts.keys.clone(),
        parts,
        name,
    }
}

/// How each language service of a package does, in the words of the released client.
fn services(say: &I18nCatalog, services: &[(String, LanguageState)]) -> Option<String> {
    let each = services.iter().map(|(name, state)| {
        let words = match state {
            LanguageState::On => say.text(Message::CustomizationLanguageOn).to_owned(),
            LanguageState::NoProgram(program) => say.filled(Message::CustomizationLanguageNoProgram, program),
            LanguageState::NotStarted(why) => say.filled(Message::CustomizationLanguageNotStarted, why),
            LanguageState::NotUnderstood(why) => say.filled(Message::CustomizationLanguageNotUnderstood, why),
            LanguageState::Works => say.text(Message::CustomizationLanguageWorks).to_owned(),
        };
        format!("{name} · {words}")
    });
    let and = if say.locale() == Locale::ZhCn { "；" } else { "; " };
    (!services.is_empty()).then(|| each.collect::<Vec<_>>().join(and))
}

fn installed(row: &PackageView, known: &Known<'_>, window: &CustomizationWindow) -> InstalledPackage {
    let package = &row.package;
    let language = language(known.locale);
    let description = package.texts.as_ref().map(|texts| texts.text(language).description.as_str());
    let (name, description) = (name_of(package, language), description.unwrap_or_default());
    let documents = known.view.has_document_runtime;
    let mut about = about(&package.facts, (name, description), documents, |part| package.has_on(part));
    for part in &mut about.parts {
        part.connector = row.connectors.iter().find(|held| held.entry_id == part.id).map(connector);
    }
    let mut shelf = known.view.shelf.iter().flatten();
    let newer = window.sources().newer(&package.key, &package.manifest_digest);
    InstalledPackage {
        item: ItemRef { id: package.key.id.clone(), scope: package.key.scope.clone() },
        about,
        status: status(row.standing.state()),
        services: services(&I18nCatalog::new(known.locale), &row.services),
        has_options: !row.options.is_empty(),
        update: row.update.as_deref().or(newer).map(str::to_owned),
        is_checking: window.sources().checks(&package.key),
        is_from_catalog: package.is_from_catalog,
        origin: sources::origin(&package.facts.provenance),
        not_running: package.facts.provenance.not_running.iter().map(sources::not_running).collect(),
        is_withdrawn: row.is_withdrawn,
        runs_code: package.runs_code(),
        place: shelf.position(|id| *id == package.key.id),
        is_busy: window.is_busy_with(&package.key),
    }
}

/// More of the part with the id `part` in `package`, for its own page.
fn part_text(package: &LedgerPackage, part: &str) -> PartText {
    let mut parts = package.facts.components.iter();
    let Some(facts) = parts.find(|facts| facts.id == part) else { return PartText::default() };
    let rule = |own: &facts::RuleFacts| RuleView {
        tool: own.tool.clone(),
        pattern: own.pattern.clone(),
        rule: match own.rule {
            facts::ToolRule::Allowed => ToolRule::Allowed,
            facts::ToolRule::Asked => ToolRule::Asked,
            facts::ToolRule::Denied => ToolRule::Denied,
        },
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
        skills: agent.skills.iter().map(|name| package.facts.skill_title(name).to_owned()).collect(),
        mode: None,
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
    let rows = || view.packages.iter().filter(|row| row.package.key.counts_with(project));
    let mut packages: Vec<_> = rows().map(|row| (installed(row, known, window), row)).collect();
    packages.sort_by_cached_key(|(package, _)| package.about.name.to_lowercase());

    let shown = window
        .selected()
        .and_then(|item| view.package(&item.id, &item.scope))
        .filter(|row| row.package.key.counts_with(project));
    let mut options = shown.map(|row| row.options.clone()).unwrap_or_default();
    for option in &mut options {
        let draft = window.option_draft(&option.key).map(Redacted::expose_secret);
        option.draft = draft.map(|draft| if option.sensitive { dots(draft) } else { draft.clone() });
    }
    let part = match (shown, window.shown()) {
        (Some(row), Shown::Part { part, .. }) => part_text(&row.package, part),
        (_, Shown::Written(name)) => {
            let mut agents = known.written.entries().agents.iter();
            agents.find(|own| own.name == *name).map(written_text).unwrap_or_default()
        }
        _ => PartText::default(),
    };

    let is_new = |id: &PackageId| view.package(id, &InstallScope::Global).is_none();
    let listed: Vec<_> = view.catalog.iter().filter(|offer| is_new(&offer.definition.id)).collect();
    let offers = listed.iter().map(|offer| {
        let (id, text) = (&offer.definition.id, offer.definition.text(language));
        Offer {
            package: id.clone(),
            about: about(&offer.facts, (text.name.clone(), &text.description), view.has_document_runtime, |_| true),
            place: view.shelf.iter().flatten().position(|own| own == id).unwrap_or(usize::MAX),
            is_busy: window.waits_for(id),
        }
    });

    let say = I18nCatalog::new(*locale);
    let known_here: Vec<_> = packages.iter().map(|(_, row)| (&row.package.key.id, &*row.package.facts)).collect();
    let known_listed: Vec<_> = listed.iter().map(|offer| (&offer.definition.id, &offer.facts)).collect();
    let outside = sources::outside(&say, window, &known_here, &known_listed);
    let said = window.notice().map(|said| NoticeView {
        look: said.look,
        words: match said.about {
            Some(ChoiceLabel::Message(about)) => say.filled(said.message, say.text_or_key(about)).into(),
            Some(ChoiceLabel::Text(about)) => say.filled(said.message, &about).into(),
            None => said.message.into(),
        },
    });
    let no_key_store = NoticeView { look: ToastLook::Warning, words: Message::AppKeychainUnavailable.into() };
    let notice = NoticeView::first(said, view.key_store_unavailable.then_some(no_key_store));
    let consent = known.asked.map(|asked| {
        let text = asked.definition.text(language);
        ConsentPrompt {
            item: ItemRef { id: asked.key.id.clone(), scope: asked.key.scope.clone() },
            name: text.name.clone(),
            description: text.description.clone(),
            runs_code: asked.definition.host_code,
            fields: asked.fields.iter().map(|own| fields::line(&say, own)).collect(),
            notes: asked.notices.iter().map(|notice| sources::note(&say, notice)).collect(),
        }
    });
    let unseen = window.sources().asks().map(|(key, unseen)| {
        let item = ItemRef { id: key.id.clone(), scope: key.scope.clone() };
        ConsentPrompt::of_command(&say, item, package_name(view, &key.id, *locale), [&unseen.place, &unseen.command])
    });
    let requested = view.requested.first().map(|asked| {
        let text = asked.definition.text(language);
        InstallPrompt {
            notes: asked.notices.iter().map(|notice| sources::note(&say, notice)).collect(),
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
    // Only what was looked at can be trusted.
    let trust = |project: &ProjectId| match window.project_known() {
        Some(_) => Some(ProjectTrust::Offered(project.clone())),
        None => window.is_project_unread().then_some(ProjectTrust::Unread),
    };
    let ledger =
        if view.is_unsure && known.ledger == ReadingState::Known { ReadingState::Failed } else { known.ledger };
    ViewProps {
        locale: *locale,
        channel: window.channel(),
        shown: window.shown().clone(),
        search: window.search().to_owned(),
        installed: packages.into_iter().map(|(package, _)| package).collect(),
        ledger: reading(ledger),
        written: written(known, &say),
        written_unread: known
            .written
            .why_not()
            .map(|why| UnreadView { why: not_loaded(why, &say), is_unknown: !known.written.is_known() }),
        builtin: if known.ledger == ReadingState::Known { builtin(&view.builtin) } else { Vec::new() },
        builtin_text: window.builtin_text().to_owned(),
        offers: offers.collect(),
        catalog: reading(known.catalog),
        project: known
            .project
            .as_ref()
            .map(|(_, directory)| directory.as_str().rsplit('/').next().unwrap_or_default().to_owned()),
        is_signed_in: known.is_signed_in,
        is_checking: known.is_checking,
        tab: window.tab(),
        tools: shown.zip(known.tools.as_ref()).map(|(row, tools)| ToolsView {
            query: window.tools.query.clone(),
            only: window.tools.only.clone(),
            list: package_tools::list(&row.package, tools, say, language),
        }),
        calls: window.calls().is_open().then(|| calls(&say, known, window, shown)),
        part,
        dialog: window.dialog(),
        import_path: window.import_input().to_owned(),
        own_connector: own_connector(window),
        sources: sources::view(&say, window),
        outside,
        foreign: foreign_import_view(&say, known, window),
        options,
        project_trust: project.filter(|project| view.awaits_trust(project)).and_then(trust),
        is_not_loaded: view.is_not_loaded,
        notice,
        consent: unseen.or(consent),
        requested,
        skills: view.skills.iter().filter_map(prompt).collect(),
        cloud_tasks: Vec::new(),
    }
}

/// The calls of the package `shown` that `window` is turned to.
fn calls(say: &I18nCatalog, known: &Known<'_>, window: &CustomizationWindow, shown: Option<&PackageView>) -> CallsView {
    let (now, zone) = known.clock;
    let title = |call: &ConnectorCall| {
        let called =
            |row: &PackageView| package_tools::called(&row.package, known.tools.as_ref(), call, language(known.locale));
        shown.map_or_else(|| call.tool.clone(), called)
    };
    let row = |call: &ConnectorCall| {
        let (word, status, took) = match call.end {
            CallEnd::Running => (Message::CustomizationCallRunning, Status::Running, None),
            CallEnd::Done(took) => (Message::CustomizationCallDone, Status::Success, took),
            CallEnd::Failed(took) => (Message::CustomizationCallFailed, Status::Error, took),
        };
        CallView {
            at: past_label(call.at, now, zone, known.locale),
            tool: title(call),
            went: (word, status),
            took: took.map(|took| say.took(took)).unwrap_or_default(),
        }
    };
    let log = window.calls();
    CallsView {
        rows: log.calls().iter().map(row).collect(),
        has_more: log.has_more(),
        is_reading: log.is_reading(),
        is_unread: log.is_unread(),
    }
}

/// What `window` typed of a connector of the user's own.
fn own_connector(window: &CustomizationWindow) -> OwnConnectorView {
    let typed = window.own_connector();
    OwnConnectorView {
        is_remote: typed.is_remote,
        name: typed.name.clone(),
        command: typed.command.clone(),
        address: typed.address.clone(),
        settings: typed.settings.clone(),
        secrets: typed.shown_secrets(),
        refused: window.own_refused().map(own_refusal),
        is_busy: window.adds_own(),
    }
}

/// The field that keeps it from being added, and why.
const fn own_refusal(refusal: OwnConnectorRefusal<BaseUrlRejection>) -> (OwnConnectorField, Message) {
    let field = match refusal {
        OwnConnectorRefusal::Name => OwnConnectorField::Name,
        OwnConnectorRefusal::Command => OwnConnectorField::Command,
        OwnConnectorRefusal::Settings => OwnConnectorField::Settings,
        OwnConnectorRefusal::Secrets => OwnConnectorField::Secrets,
        OwnConnectorRefusal::Address(why) => {
            let why = match why {
                BaseUrlRejection::InvalidUrl | BaseUrlRejection::EmbeddedCredentials => {
                    Message::CustomizationOwnAddressInvalid
                }
                BaseUrlRejection::NotHttps => Message::CustomizationOwnAddressHttps,
                BaseUrlRejection::Loopback => Message::CustomizationOwnAddressLocal,
                BaseUrlRejection::HostShape => Message::CustomizationOwnAddressHost,
                BaseUrlRejection::Port => Message::CustomizationOwnAddressPort,
            };
            return (OwnConnectorField::Address, why);
        }
    };
    (field, Message::CustomizationOwnRefused)
}

fn unimportable_words(say: &I18nCatalog, reason: &UnimportableReason) -> ChoiceLabel {
    match reason {
        UnimportableReason::FileTooLarge { .. } => Message::CustomizationForeignReasonTooLarge.into(),
        UnimportableReason::Unread(Unread::NoPermission) => Message::WorkspaceFileNoPermission.into(),
        UnimportableReason::Unread(Unread::Device) => Message::WorkspaceDiskFailed.into(),
        UnimportableReason::InvalidUtf8 => Message::CustomizationForeignReasonUtf8.into(),
        UnimportableReason::InvalidJson => Message::CustomizationForeignReasonJson.into(),
        UnimportableReason::InvalidToml => Message::CustomizationForeignReasonToml.into(),
        UnimportableReason::InvalidFrontmatter => Message::CustomizationForeignReasonFrontmatter.into(),
        UnimportableReason::InvalidPath => Message::CustomizationForeignReasonPath.into(),
        UnimportableReason::EmptyDefinition => Message::CustomizationForeignReasonEmpty.into(),
        UnimportableReason::MissingInstructions => Message::CustomizationForeignReasonInstructions.into(),
        UnimportableReason::MissingReferencedFile { path } => {
            say.filled(Message::CustomizationForeignReasonMissingFile, path).into()
        }
        UnimportableReason::MissingFolder { path } => {
            say.filled(Message::CustomizationForeignReasonMissingFolder, path).into()
        }
        UnimportableReason::Source(why) => super::sources::reason(say, why).into(),
        UnimportableReason::UnsupportedTransport { transport } => {
            say.filled(Message::CustomizationForeignReasonTransport, transport).into()
        }
        UnimportableReason::MissingEndpoint => Message::CustomizationForeignReasonMissingEndpoint.into(),
        UnimportableReason::AmbiguousEndpoint => Message::CustomizationForeignReasonAmbiguousEndpoint.into(),
        UnimportableReason::InvalidField { field } => {
            say.filled(Message::CustomizationForeignReasonInvalidField, field).into()
        }
        UnimportableReason::RejectedPackage(_) => Message::CustomizationForeignReasonRejected.into(),
    }
}

const fn conflict_message(conflict: ForeignConflictKind) -> Message {
    match conflict {
        ForeignConflictKind::AlreadyInstalled => Message::CustomizationForeignConflictInstalled,
        ForeignConflictKind::OtherSource => Message::CustomizationForeignConflictOther,
        ForeignConflictKind::UserAndProject => Message::CustomizationForeignConflictScope,
        ForeignConflictKind::BuiltinCommand => Message::CustomizationForeignConflictBuiltin,
    }
}

fn unmapped_words(say: &I18nCatalog, field: &UnmappedField) -> ChoiceLabel {
    let message = match field.kind {
        UnmappedFieldKind::UnsupportedCapability => Message::CustomizationForeignUnmappedCapability,
        UnmappedFieldKind::UnsupportedSetting => Message::CustomizationForeignUnmappedSetting,
        UnmappedFieldKind::UnknownField => Message::CustomizationForeignUnmappedField,
    };
    say.filled(message, &field.field).into()
}

fn foreign_failure_words(say: &I18nCatalog, failure: ForeignFailure, name: &str) -> ChoiceLabel {
    match failure {
        ForeignFailure::KeyStoreUnavailable => Message::CustomizationForeignFailKeyStore.into(),
        ForeignFailure::SecretTooLarge => Message::CustomizationForeignFailSecretTooLarge.into(),
        ForeignFailure::ComponentConflict => Message::CustomizationForeignFailConflict.into(),
        ForeignFailure::ProjectClosed => Message::CustomizationForeignFailProjectClosed.into(),
        ForeignFailure::WriteFailed => Message::CustomizationForeignFailWrite.into(),
        ForeignFailure::InvalidDefinition => Message::CustomizationForeignFailInvalid.into(),
        ForeignFailure::Changed => Message::CustomizationForeignFailChanged.into(),
        ForeignFailure::Removed => say.filled(Message::CustomizationRemoved, name).into(),
    }
}

fn foreign_row(say: &I18nCatalog, known: &Known<'_>, row: ForeignRowProjection<'_>) -> ForeignRowView {
    let entry = row.entry;
    let tool = match entry.tool {
        ForeignTool::ClaudeCode => Message::CustomizationForeignClaude,
        ForeignTool::Codex => Message::CustomizationForeignCodex,
    };
    let scope = match entry.scope {
        ForeignScope::User => Message::CustomizationForeignScopeUser,
        ForeignScope::Project => Message::CustomizationForeignScopeProject,
    };
    let kind = match entry.kind {
        ForeignKind::McpServer => Message::CustomizationForeignKindMcp,
        ForeignKind::Agent => Message::CustomizationForeignKindAgent,
        ForeignKind::Command => Message::CustomizationForeignKindCommand,
        ForeignKind::Skill => Message::CustomizationForeignKindSkill,
        ForeignKind::Plugin => Message::CustomizationForeignKindPlugin,
    };
    let status = match row.state {
        ForeignRowState::Unimportable(reason) => ForeignRowStatus::Unimportable(unimportable_words(say, reason)),
        ForeignRowState::Imported => ForeignRowStatus::Imported,
        ForeignRowState::Changed => ForeignRowStatus::Changed,
        ForeignRowState::New => ForeignRowStatus::New,
        ForeignRowState::OwnCode { is_changed } => ForeignRowStatus::OwnCode { is_changed },
    };
    let runs_itself = match &entry.outcome {
        EntryOutcome::Importable(item) => runs_itself(&item.runs_itself, say),
        EntryOutcome::Unimportable(_) => None,
    };
    let mut notes: Vec<ChoiceLabel> = runs_itself.map(ChoiceLabel::Text).into_iter().collect();
    notes.extend(row.conflicts.into_iter().map(|c| ChoiceLabel::from(conflict_message(c))));
    notes.extend(row.missing_env.iter().map(|var| say.filled(Message::CustomizationForeignMissingEnv, var).into()));
    notes.extend(row.unmapped_fields.iter().map(|field| unmapped_words(say, field)));
    let live_status = entry
        .identity
        .package_id()
        .zip(row.install_scope)
        .and_then(|(id, scope)| known.view.state_of(&id, &scope))
        .map(self::status);
    ForeignRowView {
        name: entry.name.clone(),
        install_name: entry.install_name.clone(),
        tool,
        scope,
        kind,
        source_file: entry.source_file.clone(),
        status,
        selected: row.selected,
        disabled_in_source: row.disabled_in_source,
        allowed_tools: row.allowed_tools,
        notes,
        failure: row.failure.map(|failure| foreign_failure_words(say, failure, &entry.name)),
        live_status,
    }
}

const fn foreign_phase(phase: ForeignImportPhase) -> ForeignPhase {
    match phase {
        ForeignImportPhase::Idle => ForeignPhase::Idle,
        ForeignImportPhase::Loading => ForeignPhase::Loading,
        ForeignImportPhase::Ready => ForeignPhase::Ready,
        ForeignImportPhase::Importing => ForeignPhase::Importing,
    }
}

fn foreign_import_view(say: &I18nCatalog, known: &Known<'_>, window: &CustomizationWindow) -> ForeignImportView {
    let session = window.foreign();
    let rows = session.rows().into_iter().map(|row| foreign_row(say, known, row)).collect();
    ForeignImportView { phase: foreign_phase(session.phase()), rows }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn needs_consent_distinguishes_project_trust_from_permission_consent() {
        let of = |what| status(PackageRuntimeState::NeedsConsent(what));
        assert_eq!(of(Unagreed::Project), RuntimeStatus::NeedsProjectTrust);
        assert_eq!([of(Unagreed::Code), of(Unagreed::ProjectDenied)], [RuntimeStatus::NeedsConsent; 2]);
    }

    #[test]
    fn only_a_package_that_needs_the_document_runtime_tells_whether_it_is_there() {
        let told = |binding: &str, documents| {
            let connector = json!({
                "kind": "mcp", "id": "mcp:one", "sourceName": "one", "transport": "stdio",
                "command": [[{ "binding": binding }], ["word"]],
            });
            let facts = PackageFacts::of(&json!({ "entries": [connector] }));
            about(&facts, (String::from("one"), ""), documents, |_| true).has_documents
        };
        for documents in [None, Some(false), Some(true)] {
            assert_eq!(told("bundledOfficePython", documents), documents);
            assert_eq!(told("bundledNode", documents), None);
        }
    }
}
