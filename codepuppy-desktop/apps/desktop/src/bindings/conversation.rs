//! Conversation page binding: the session projection as the conversation page shows it. Of the history it
//! takes the turns around the place the page names, which the row index of the session finds. It decides
//! nothing; the approval card it shows is the approval desk's.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::Path;

use codepuppy_contracts::entities::{
    CanonicalDirectory, ConnectorCallRef, InboxItemId, MessageId, PartId, PreviewResourceRef, SessionId, ToolLocation,
    ToolOrigin,
};
use codepuppy_contracts::models::{EngineModelRef, ModelSource, SelectedInvalidReason};
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_contracts::primitives::UtcTimestamp;
use codepuppy_contracts::session::{
    ElicitationField, ElicitationFieldKind, ElicitationOwner, ElicitationPrompt, ElicitationTextFormat, FailureCause,
    InstallCall, PromptDelivery,
};
use codepuppy_engine::connector_runtime::{ConnectorTask, TaskConnection, TaskEnd, TaskStatus};
use codepuppy_engine::life::Delay;
use codepuppy_models::catalog_wire::ByokCatalogEntryV2;
use codepuppy_models::service::CatalogFacts;
use codepuppy_models::{ListFailure, ModelChoice, Payer, PlatformAccess, Snapshot as ModelsSnapshot};
use codepuppy_permissions::egress_documents::{EgressSite, EgressSiteKind};
use codepuppy_permissions::fingerprint::{ApprovalAction, ApprovalFacts, effective_risk};
use codepuppy_permissions::{FolderAccess, can_remember_request, remembers_all_project_edits};
use codepuppy_platform::package_managers::Work;
use codepuppy_preview::{Picture as PreviewPicture, connector_view_of};
use codepuppy_session::SubmissionState as SessionSubmission;
use codepuppy_session::composer::{
    AGENTS_COMMAND, CommandOrigin, ENGINE_AGENT, Offer, OfferGroup, OfferSection, PLAN_AGENT,
};
pub use codepuppy_session::prompt::address_in;
use codepuppy_session::prompt::file_url;
use codepuppy_session::record::{ChatFigures, ContextGroups, ContextSource, ContextUsage, SourceKind};
use codepuppy_session::timeline::{
    ExecutionStatus, MessageRole, PartContent, SessionTimeline, Span, TimelineRow, TurnFacts, TurnPhase,
};
use codepuppy_session::tool_display::{
    MAX_TOOL_TITLE_CHARS, ToolCallStatus, ToolDisplaySnapshotV1, ToolProvenance, VideoPhase, VideoProgress, VideoUnit,
    sanitize,
};
use codepuppy_session::{
    AttachmentRef, Called, CalledOf, DraftKey, Elicitation, ElicitationState, Helper, MadePicture, MovingChat,
    OnItsWay, OnItsWayPlace, ScrollAnchor, SetAside, Snapshot as SessionSnapshot, TranscriptPrefetchState, ViewportKey,
};
use codepuppy_ui::components::{CallLook, ChatStatus, OfferIcon, OfferLook, Picture, QuestionCall};
use codepuppy_ui::frame::TITLE_STATUS_KEY;
use codepuppy_ui::{I18nCatalog, IconName, Message};
use codepuppy_workspace::{HowMuch, TurnFile};
use feature_account::{Loaded, OverviewView};
use feature_conversation::{
    AgentView, ApprovalSubjectView, AskerView, ChatView, CheckpointView, ChipStatus, ConnectorCallView,
    ContextDetailView, ContextPartView, ContextSourceView, ContextView, ElicitationControl, ElicitationFieldView,
    ElicitationOptionView, ElicitationStatus, ElicitationView, ExecutionView, FileMuch, HelperView, InlineApprovalView,
    InstallView, LateEngine, MadePictureView, ModelListView, ModelRowView, ModelView, ModelsView, OfferGroupView,
    OfferLineView, OffersView, ParentView, ProviderView, PurseView, QueuedPromptView, RetryView, SendingView,
    StepProgress, StepSignIn, SubagentModelView, SubmissionState, TaskStateView, TaskView, TimeView, TimelineAnchor,
    TimelineItemView, TimelineRowView, TimelineScroll, ToolCardView, ToolSourceView, ToolStatusView, TurnErrorView,
    TurnFileView, TurnView, ViewProps, WaitsFor,
};
use feature_models::ByokProviderRow;

use crate::application::approval_desk::{ApprovalAsker, PendingApproval};
use crate::bindings::wall_time::WallTime;
use crate::bindings::{chat_installs, models as models_binding, providers as providers_binding};

mod files;

pub use files::{KnownFiles, find_task_files, large_picture, picture_route, show_files};

/// The segments of the canonical id of a tool, as they were before `canonicalToolIdentity` of
/// `packages/schema/src/tool-identity.ts` put them together: where it is registered, whose it is there and its
/// name. None has a sign that is not seen: whoever supplies a tool chose them.
fn segments(id: &str) -> [String; 3] {
    // The sign of the escapes last: it may stand before what looks like one.
    const ESCAPES: [(&str, &str); 6] =
        [("%3A", ":"), ("%2A", "*"), ("%3F", "?"), ("%5C", "\\"), ("%2F", "/"), ("%25", "%")];
    let plain = |part: &str| ESCAPES.iter().fold(part.to_owned(), |part, (escape, sign)| part.replace(escape, sign));
    let mut parts = id.splitn(3, ':').map(|part| sanitize(&plain(part), MAX_TOOL_TITLE_CHARS));
    std::array::from_fn(|_| parts.next().unwrap_or_default())
}

/// Whose tool `tool` is. `owner` is what it belongs to where it is registered.
fn tool_source(tool: &ToolDisplaySnapshotV1, owner: String) -> ToolSourceView {
    match (tool.provenance(), tool.origin) {
        (ToolProvenance::CodepuppyCloud, _) => ToolSourceView::Cloud,
        (ToolProvenance::Builtin, ToolOrigin::Builtin | ToolOrigin::BuiltinV2) => ToolSourceView::Builtin,
        (ToolProvenance::Builtin | ToolProvenance::Connector, _) => ToolSourceView::Bundled,
        (ToolProvenance::ThirdParty, ToolOrigin::Mcp) => ToolSourceView::Connector(owner),
        // The engine reported the call and not what the tool is.
        (ToolProvenance::ThirdParty, ToolOrigin::Plugin) if owner.is_empty() => ToolSourceView::Unknown,
        (ToolProvenance::ThirdParty, _) => ToolSourceView::Plugin,
    }
}

const fn tool_status(status: ToolCallStatus) -> ToolStatusView {
    match status {
        ToolCallStatus::Pending | ToolCallStatus::Running => ToolStatusView::Running,
        ToolCallStatus::Completed => ToolStatusView::Done,
        ToolCallStatus::Error => ToolStatusView::Error,
        ToolCallStatus::Unknown => ToolStatusView::Unknown,
        ToolCallStatus::NotRun => ToolStatusView::NotRun,
    }
}

fn chip_status(state: Option<&TranscriptPrefetchState>) -> ChipStatus {
    match state {
        None => ChipStatus::Plain,
        Some(TranscriptPrefetchState::Queued) => ChipStatus::Reading,
        Some(TranscriptPrefetchState::Transcribing { .. }) => ChipStatus::Transcribing,
        Some(TranscriptPrefetchState::Ready { .. }) => ChipStatus::TranscriptReady,
        Some(TranscriptPrefetchState::Failed { .. }) => ChipStatus::TranscriptFailed,
    }
}

/// The attachment that names the file at the absolute `path`. What kind of file it is follows from
/// its name.
pub fn file_attachment(path: &Path) -> AttachmentRef {
    AttachmentRef {
        mime: String::new(),
        url: file_url(&path.to_string_lossy()),
        filename: path.file_name().map(|name| name.to_string_lossy().into_owned()),
    }
}

/// The attachment of a picture that was pasted: it goes along as it is, because no file has it.
pub fn pasted_picture(png: &[u8], name: &str) -> AttachmentRef {
    let mime = String::from("image/png");
    AttachmentRef {
        url: format!("data:{mime};base64,{}", codepuppy_platform::crypto::encode_base64(png)),
        mime,
        filename: Some(name.to_owned()),
    }
}

/// The name of `offer` in the list of the composer and what it says of it, for a chat of `tier`.
pub fn offer_words(offer: &Offer, tier: PermissionTier, catalog: &I18nCatalog) -> (String, String) {
    let said = |name: Message, detail: Message| (catalog.text(name).to_owned(), catalog.text(detail).to_owned());
    match offer {
        Offer::Command(command) => {
            let own = || command.description.clone().unwrap_or_default();
            let known = own_words(&command.name).map(|known| catalog.text(known).to_owned());
            (format!("/{}", command.name), known.unwrap_or_else(own))
        }
        Offer::ManageAgents => (format!("/{AGENTS_COMMAND}"), catalog.text(Message::ComposerAgents).to_owned()),
        Offer::Attach => said(Message::ConversationAttach, Message::ComposerAttachDetail),
        Offer::OpenTerminal => said(Message::ComposerTerminal, Message::ComposerTerminalDetail),
        Offer::Plan { enabled: false, .. } => {
            (catalog.text(Message::ComposerPlan).to_owned(), catalog.tier_has_its_agent(tier))
        }
        Offer::Plan { on: true, .. } => said(Message::ComposerPlanOff, Message::ComposerPlanOffDetail),
        Offer::Plan { .. } => said(Message::ComposerPlan, Message::ComposerPlanDetail),
        Offer::Agent { name, on } => {
            let detail = if *on { Message::ComposerModeOn } else { Message::ComposerModeDetail };
            (catalog.agent_mode(name), catalog.text(detail).to_owned())
        }
        Offer::Subagent { name, description } => {
            let detail = match name.as_str() {
                "general" => catalog.text(Message::ComposerAgentGeneral).to_owned(),
                "explore" => catalog.text(Message::ComposerAgentExplore).to_owned(),
                _ => description.clone().unwrap_or_default(),
            };
            (format!("@{name}"), detail)
        }
        Offer::File { path } => (path.clone(), String::new()),
        Offer::Resource(resource) if resource.uri.contains('{') => {
            (resource.name.clone(), catalog.resource_template(&resource.server))
        }
        Offer::Resource(resource) => (resource.name.clone(), resource.server.clone()),
        Offer::Extensions => said(Message::ComposerExtensions, Message::ComposerExtensionsDetail),
    }
}

/// The sign of `offer`, and how its name is written.
const fn offer_look(offer: &Offer) -> (OfferIcon, OfferLook) {
    match offer {
        Offer::Command(command) => {
            let icon = match command.origin {
                CommandOrigin::Builtin => OfferIcon::Command,
                CommandOrigin::Skill => OfferIcon::Skill,
                CommandOrigin::Project => OfferIcon::Project,
                CommandOrigin::Connector => OfferIcon::Connector,
            };
            (icon, OfferLook::Typed)
        }
        Offer::ManageAgents => (OfferIcon::Command, OfferLook::Typed),
        Offer::Attach => (OfferIcon::Attach, OfferLook::Name),
        Offer::OpenTerminal => (OfferIcon::Terminal, OfferLook::Name),
        Offer::Plan { .. } | Offer::Agent { .. } => (OfferIcon::Mode, OfferLook::Name),
        Offer::Subagent { .. } => (OfferIcon::Agent, OfferLook::Typed),
        Offer::File { .. } => (OfferIcon::File, OfferLook::Path),
        Offer::Resource(_) => (OfferIcon::Resource, OfferLook::Name),
        Offer::Extensions => (OfferIcon::Extensions, OfferLook::Name),
    }
}

/// Where `offer` comes from, and whether that is the user. Whether a skill came with the application is only
/// known of those this page has words for.
fn offer_tag(offer: &Offer) -> (Option<Message>, bool) {
    let tag = match offer {
        Offer::Command(command) => match command.origin {
            CommandOrigin::Builtin => Message::ComposerFromBuiltin,
            CommandOrigin::Skill if own_words(&command.name).is_some() => Message::ComposerFromBuiltin,
            CommandOrigin::Skill => return (None, false),
            CommandOrigin::Project => Message::ComposerCommandsProject,
            CommandOrigin::Connector => Message::ComposerCommandsConnectors,
        },
        Offer::ManageAgents => Message::ComposerFromBuiltin,
        Offer::Subagent { name, .. } if matches!(name.as_str(), "general" | "explore") => Message::ComposerFromBuiltin,
        Offer::Subagent { .. } => Message::ComposerFromUser,
        Offer::Resource(_) => Message::ComposerCommandsConnectors,
        _ => return (None, false),
    };
    (Some(tag), tag == Message::ComposerFromUser)
}

/// What this application says of the command `name`, if it is one it knows.
fn own_words(name: &str) -> Option<Message> {
    Some(match name {
        "init" => Message::ComposerInit,
        "review" => Message::ComposerReview,
        "skill-creator" => Message::ComposerSkillCreator,
        "agent-creator" => Message::ComposerAgentCreator,
        "customize-codepuppy" => Message::ComposerCustomize,
        "integrate-project" => Message::ComposerIntegrate,
        "codepuppy-workspace" => Message::ComposerWorkspace,
        _ => return None,
    })
}

/// The open list of a composer as the page shows it.
pub fn offers_view(
    groups: &[OfferGroup],
    marked: usize,
    query: &str,
    tier: PermissionTier,
    catalog: &I18nCatalog,
) -> OffersView {
    let line = |offer: &Offer| {
        let (name, detail) = offer_words(offer, tier, catalog);
        let (icon, look) = offer_look(offer);
        let (tag, is_own) = offer_tag(offer);
        OfferLineView { icon, look, name, detail, tag, is_own, enabled: offer.is_enabled() }
    };
    let title = |section| match section {
        OfferSection::BuiltinCommands => Message::ComposerCommandsBuiltin,
        OfferSection::Skills => Message::ComposerCommandsSkills,
        OfferSection::ProjectCommands => Message::ComposerCommandsProject,
        OfferSection::ConnectorCommands => Message::ComposerCommandsConnectors,
        OfferSection::Add => Message::ComposerGroupAdd,
        OfferSection::Subagents => Message::ComposerGroupAgents,
        OfferSection::Files => Message::ComposerGroupFiles,
        OfferSection::Resources => Message::ComposerGroupResources,
        OfferSection::Extensions => Message::ComposerGroupExtensions,
    };
    let group = |group: &OfferGroup| {
        let is_unsearched = group.section == Some(OfferSection::Files) && query.is_empty();
        let hint = is_unsearched.then_some(match group.offers.is_empty() {
            true => Message::ComposerSearchFiles,
            false => Message::ComposerChangedFiles,
        });
        OfferGroupView { title: group.section.map(title), hint, lines: group.offers.iter().map(line).collect() }
    };
    let are_commands = |offer: &Offer| matches!(offer, Offer::Command(_) | Offer::ManageAgents);
    let are_mentions = !groups.iter().flat_map(|group| &group.offers).any(are_commands);
    OffersView { are_mentions, groups: groups.iter().map(group).collect(), marked }
}

/// Whether a tool's cards fold: those of commands and of file edits do.
fn folds(tool: &ToolDisplaySnapshotV1) -> bool {
    let foldable = ["shell", "bash", "edit", "write", "patch", "apply_patch", "multiedit"];
    let name = tool.canonical_id.as_str().rsplit(':').next();
    tool.origin == ToolOrigin::Builtin && name.is_some_and(|name| foldable.contains(&name))
}

/// The calls of a chat a window knows something of that the chat does not say.
#[derive(Clone, Copy)]
pub struct Calls<'a> {
    /// The folding cards the window opened.
    pub opened: &'a BTreeSet<PartId>,
    /// Those the user is asked about.
    pub asked: &'a BTreeSet<&'a PartId>,
    /// The models known here, for naming a subagent's work model.
    pub models: &'a ModelsSnapshot,
    /// Whether a child session of this chat currently waits for the user.
    pub child_waits: &'a dyn Fn(&SessionId) -> bool,
    /// The card of a call that looks for an extension or installs one.
    pub installs: &'a dyn Fn(&InstallCall) -> InstallView,
    /// How it is with a picture the cloud was asked for.
    pub picture: &'a dyn Fn(&MadePicture) -> feature_conversation::PictureStanding,
    /// The one of the connectors a call failed of, by these names, that the user has to sign in to.
    pub sign_in: &'a dyn Fn(&[String]) -> Option<StepSignIn>,
}

/// Display name of `model` from `models`, falling back to its raw id.
fn model_name(models: &ModelsSnapshot, model: &EngineModelRef) -> String {
    let is_it = |choice: &&ModelChoice| {
        (&choice.key.provider_id, &choice.key.model_id) == (&model.provider_id, &model.model_id)
    };
    let known = models.choices.iter().find(is_it).map(|choice| choice.name.clone());
    known.unwrap_or_else(|| model.model_id.as_str().to_owned())
}

/// What a page shows of `row`, which the turn that runs still writes if `is_writing`. It `called` something if the
/// user did.
fn timeline_row(
    row: TimelineRow<'_>,
    called: Option<Called<'_>>,
    chat: &SessionId,
    calls: Calls<'_>,
    is_writing: bool,
) -> TimelineRowView {
    TimelineRowView {
        part: row.part.id.clone(),
        message: row.message.id.clone(),
        is_users: row.message.role == MessageRole::User,
        begins_turn: row.begins_turn(),
        item: match (&row.part.content, called) {
            (PartContent::Text(text), Some(called)) => question_call(called, &text.text),
            _ => timeline_item(row, chat, calls, is_writing),
        },
    }
}

/// What `called` was and the text that was made of it.
fn question_call(called: Called<'_>, made: &str) -> TimelineItemView {
    let (made, comments) = codepuppy_session::said(made);
    let look = match called.of {
        CalledOf::Command => CallLook::Command,
        CalledOf::Skill => CallLook::Skill,
        CalledOf::Connector => CallLook::Connector,
    };
    let call = QuestionCall { look, name: called.name.to_owned(), said: called.said.to_owned() };
    TimelineItemView::Called { call, made: made.to_owned(), comments }
}

const fn time(span: Span) -> TimeView {
    TimeView { began: span.began, took: span.millis() }
}

/// How far a call is with a video.
fn video_progress(video: &VideoProgress) -> StepProgress {
    let does = match video.phase {
        VideoPhase::Preparing => Message::StepVideoPreparing,
        VideoPhase::Decoding => Message::StepVideoDecoding,
        VideoPhase::Transcribing => Message::StepVideoTranscribing,
        VideoPhase::Diarizing => Message::StepVideoDiarizing,
        VideoPhase::Frames => Message::StepVideoFrames,
        VideoPhase::Exporting => Message::StepVideoExporting,
        VideoPhase::Uploading => Message::StepVideoUploading,
        VideoPhase::Understanding => Message::StepVideoUnderstanding,
    };
    let count = |count: u64| match video.unit {
        VideoUnit::Bytes => super::dialog::size_text(count),
        VideoUnit::Millis => super::automation::clock_text(i64::try_from(count).unwrap_or(i64::MAX)),
        VideoUnit::Items => count.to_string(),
    };
    let amount = match (video.unit, video.total) {
        // One thing that is not done yet is nothing to count.
        (VideoUnit::Items, Some(1)) => String::new(),
        (_, Some(total)) => format!("{} / {}", count(video.done), count(total)),
        (_, None) => count(video.done),
    };
    StepProgress { does, amount }
}

fn tool_card(
    id: &PartId,
    tool: &ToolDisplaySnapshotV1,
    chat_model: Option<&EngineModelRef>,
    calls: Calls<'_>,
) -> ToolCardView {
    let [_, owner, name] = segments(tool.canonical_id.as_str());
    let subagent = tool.facts.subagent.as_deref();
    let work_model = subagent.and_then(|facts| facts.work_model.as_ref()).and_then(|work| {
        let is_same = chat_model
            .is_some_and(|chat| chat.provider_id == work.model.provider_id && chat.model_id == work.model.model_id);
        if is_same && work.instead_of.is_none() {
            return None;
        }
        let payer = match Payer::of(&work.model.provider_id) {
            Payer::Platform => Message::AccountMenuPlatform,
            Payer::User => Message::StepPayerUser,
        };
        Some(Box::new(SubagentModelView {
            model: model_name(calls.models, &work.model),
            payer,
            instead_of: work.instead_of.as_ref().map(|other| model_name(calls.models, other)),
        }))
    });
    ToolCardView {
        // What a tool calls itself is not its name.
        name: if name.is_empty() { String::from("?") } else { name },
        source: tool_source(tool, owner),
        summary: (!tool.is_metadata_only() && !tool.summary.is_empty()).then(|| tool.summary.clone()),
        file: tool.facts.file.as_deref().cloned(),
        purpose: tool.facts.purpose.as_deref().map(str::to_owned),
        error: tool.facts.error.clone(),
        cause: tool.facts.cause.as_deref().cloned(),
        result: tool.facts.result.clone(),
        work_model,
        chat: subagent.and_then(|facts| facts.child_session.clone()).map(Box::new),
        install: tool.facts.install.as_deref().map(|call| Box::new((calls.installs)(call))),
        progress: tool.facts.video.as_deref().map(|video| Box::new(video_progress(video))),
        sign_in: tool.facts.failed_connectors.as_ref().and_then(|failed| (calls.sign_in)(failed)).map(Box::new),
        is_remote: matches!(tool.location, ToolLocation::Remote { .. }),
        status: match tool_status(tool.status) {
            ToolStatusView::Running if calls.asked.contains(id) => ToolStatusView::Waiting,
            ToolStatusView::Running | ToolStatusView::Done
                if subagent.and_then(|facts| facts.child_session.as_ref()).is_some_and(calls.child_waits) =>
            {
                ToolStatusView::Waiting
            }
            status => status,
        },
        time: time(tool.facts.time),
        // The cloud is not asked for one before the user allowed it.
        picture: tool.facts.picture.as_ref().filter(|_| !calls.asked.contains(id)).map(|picture| {
            Box::new(MadePictureView { prompt: picture.prompt.clone(), standing: (calls.picture)(picture) })
        }),
        expanded: folds(tool).then(|| calls.opened.contains(id)),
        connector_calls: Vec::new(),
        tasks: Vec::new(),
        given: files::given(id, tool),
    }
}

/// A call of a connector in the `chat`, with the name of its view.
fn connector_call(chat: &SessionId, call: &ConnectorCallRef) -> ConnectorCallView {
    let view = call.view.as_ref().and_then(|_| connector_view_of(chat, &call.call_id));
    ConnectorCallView {
        call: call.call_id.clone(),
        connector: call.connector.clone(),
        icon: None,
        tool: sanitize(&call.tool, MAX_TOOL_TITLE_CHARS),
        view: view.map(|view_id| PreviewResourceRef::McpAppView { view_id }),
    }
}

/// Gives each call of a tool in `rows` the icon `icon_of` its connector and its name.
pub fn show_icons(rows: &mut [TimelineRowView], icon_of: impl Fn(&str, &str) -> Option<PreviewPicture>) {
    let cards = rows.iter_mut().filter_map(|row| match &mut row.item {
        TimelineItemView::ToolCard(card) => Some(card),
        _ => None,
    });
    for call in cards.flat_map(|card| &mut card.connector_calls) {
        let icon = icon_of(&call.connector, &call.tool);
        call.icon = icon.map(|PreviewPicture { width, height, rgba }| Picture { width, height, rgba });
    }
}

/// The most characters a card has of what a connector says of a task.
const MAX_TASK_WORDS: usize = 500;

/// How `task` of a call of `tool` stands. What is over is over, whatever the connection is; of what goes on, the first that the user
/// should know.
fn task_view(tool: &str, task: &ConnectorTask) -> TaskView {
    let words = |words: &Option<String>| {
        let words = sanitize(words.as_deref()?, MAX_TASK_WORDS);
        (!words.is_empty()).then_some(words)
    };
    let (is_done, status_message) = (task.status == TaskStatus::Completed, words(&task.status_message));
    TaskView {
        id: task.owner.id(),
        tool: tool.to_owned(),
        state: match (task.status, task.connection) {
            (TaskStatus::Completed, _) => TaskStateView::Done,
            (TaskStatus::Failed, _) if task.is_lost => TaskStateView::Lost,
            (TaskStatus::Failed, _) => TaskStateView::Failed,
            (TaskStatus::Cancelled, _) => TaskStateView::Cancelled,
            _ if task.cancel_requested => TaskStateView::Cancelling,
            _ if task.end == TaskEnd::Failed => TaskStateView::NotCancelled,
            // A wish the connector does not know of waits for it, and the user sees why.
            (TaskStatus::InputRequired, _) if task.end == TaskEnd::Settled => TaskStateView::NeedsInput,
            (_, TaskConnection::Reconnecting) => TaskStateView::Reconnecting,
            (_, TaskConnection::NeedsAuth) => TaskStateView::NeedsSignIn,
            (_, TaskConnection::Connected) if task.end == TaskEnd::Wanted => TaskStateView::Cancelling,
            (_, TaskConnection::Connected) => TaskStateView::Working,
        },
        is_ending: task.cancel_requested || task.end == TaskEnd::Wanted,
        percent: task.presentation.percent.filter(|_| !task.status.is_over()),
        detail: match task.status {
            TaskStatus::Completed | TaskStatus::Cancelled => None,
            TaskStatus::Failed => status_message,
            TaskStatus::Working | TaskStatus::InputRequired => words(&task.input_error).or(status_message),
        },
        result: if is_done { words(&task.presentation.result_summary) } else { None },
        made: match is_done {
            true => task.presentation.artifacts.iter().map(|made| sanitize(&made.name, MAX_TASK_WORDS)).collect(),
            false => Vec::new(),
        },
    }
}

/// Puts each of `tasks` under the call it goes on after.
pub fn show_tasks(rows: &mut [TimelineRowView], tasks: &[ConnectorTask]) {
    for row in rows {
        let TimelineItemView::ToolCard(card) = &mut row.item else { continue };
        let calls = &card.connector_calls;
        let of_it = tasks.iter().filter_map(|task| {
            let call = calls.iter().find(|call| call.call == task.owner.call)?;
            Some(task_view(&call.tool, task))
        });
        card.tasks = of_it.collect();
    }
}

fn timeline_item(row: TimelineRow<'_>, chat: &SessionId, calls: Calls<'_>, is_writing: bool) -> TimelineItemView {
    match &row.part.content {
        PartContent::Text(text) => match row.message.role {
            MessageRole::User => match codepuppy_session::said(&text.text) {
                (text, comments) if comments.is_empty() => TimelineItemView::UserText { text: text.to_owned() },
                (text, comments) => TimelineItemView::Commented { text: text.to_owned(), comments },
            },
            MessageRole::Assistant => {
                TimelineItemView::AssistantText { text: text.text.clone(), is_streaming: is_writing }
            }
        },
        PartContent::Reasoning(reasoning) => TimelineItemView::Reasoning {
            summary: reasoning.summary.clone(),
            time: time(reasoning.time),
            is_streaming: is_writing,
        },
        PartContent::ToolCall(call) => {
            let model = row.message.facts.model.as_ref();
            let card = tool_card(&row.part.id, &call.display, model, calls);
            let connector_calls = call.display.facts.connector_calls.iter().flat_map(|calls| calls.iter());
            let connector_calls = connector_calls.map(|call| connector_call(chat, call));
            TimelineItemView::ToolCard(ToolCardView { connector_calls: connector_calls.collect(), ..card })
        }
        PartContent::Attachment(attachment) => TimelineItemView::Attachment(files::arrived(attachment, &row.part.id)),
        PartContent::CompactionSummary(summary) => {
            TimelineItemView::CompactionSummary { summary: summary.summary.clone() }
        }
        PartContent::Stopped(stopped) => TimelineItemView::Stopped { by_user: stopped.by_user },
        PartContent::GoesOn => TimelineItemView::GoesOn,
        PartContent::TurnError(error) => TimelineItemView::TurnError(TurnErrorView {
            message: error.message.clone(),
            code: error.code.clone(),
            cause: error.cause.clone(),
            returns: None,
            own_key: row.message.facts.model.as_ref().is_some_and(|model| Payer::of(&model.provider_id) == Payer::User),
        }),
    }
}

/// The turns a page has over and under the first one in view, so that there is always more to scroll to. At its
/// end a chat has all of them over that.
const TURNS_ABOVE: usize = 4;
const TURNS_BELOW: usize = 6;
/// The most rows a page reads for them. Only a turn of thousands of steps is not whole then.
const MOST_ROWS: usize = 4096;

/// The rows of `timeline` a page has whose window is at `anchor`, with the place of the first. They are whole
/// turns: the steps of one stand behind one line, which tells how many there are.
fn rows_around(timeline: &SessionTimeline, total: usize, anchor: TimelineAnchor) -> (usize, Vec<TimelineRow<'_>>) {
    let least = feature_conversation::viewport(total, anchor);
    let (place, above, below) = match anchor {
        TimelineAnchor::FollowTail => (total, TURNS_ABOVE + TURNS_BELOW, 0),
        TimelineAnchor::Pinned { item } => (item, TURNS_ABOVE, TURNS_BELOW),
    };
    let mut rows = VecDeque::from(timeline.rows(least.clone()));
    let (mut start, mut end) = (least.start, least.end);
    // Where the turns begin that the page has, first those over the place, then those from there on.
    let begins = |rows: &VecDeque<TimelineRow<'_>>, start: usize| -> Vec<usize> {
        rows.iter().enumerate().filter(|(_, row)| row.begins_turn()).map(|(index, _)| start + index).collect()
    };
    // The last turn that begins at or before the first row there has to be, with enough turns between.
    let first = |begun: &[usize]| {
        let over = begun.iter().filter(|begin| **begin < place).count();
        let enough = over.checked_sub(above).and_then(|index| begun.get(index)).copied()?;
        begun.iter().copied().take_while(|begin| *begin <= least.start.min(enough)).last()
    };
    let after = |begun: &[usize]| {
        let mut under = begun.iter().copied().filter(|begin| *begin >= place);
        let enough = if below == 0 { least.end } else { under.nth(below)? };
        begun.iter().copied().find(|begin| *begin >= least.end.max(enough))
    };
    let mut chunk = 4;
    while start > 0 && rows.len() < MOST_ROWS && first(&begins(&rows, start)).is_none() {
        let from = start.saturating_sub(chunk);
        timeline.rows(from..start).into_iter().rev().for_each(|row| rows.push_front(row));
        (start, chunk) = (from, chunk * 2);
    }
    chunk = 4;
    while end < total && rows.len() < MOST_ROWS && after(&begins(&rows, start)).is_none() {
        let to = end.saturating_add(chunk).min(total);
        rows.extend(timeline.rows(end..to));
        (end, chunk) = (to, chunk * 2);
    }
    let begun = begins(&rows, start);
    let end = after(&begun).unwrap_or(end);
    let first = first(&begun).unwrap_or(start);
    rows.truncate(end - start);
    (first, rows.into_iter().skip(first - start).collect())
}

/// Puts the turns around the place `viewport` scrolled to in its chat on `page`.
pub fn show_rows(page: &mut ViewProps, session: &SessionSnapshot, viewport: &ViewportKey, calls: Calls<'_>) {
    let Some(timeline) = session.timeline(&viewport.session) else { return };
    let first = timeline.first_row(&session.scroll_anchor(viewport));
    page.anchor = first.map_or(TimelineAnchor::FollowTail, |item| TimelineAnchor::Pinned { item });
    page.total_rows = timeline.row_count();
    let (first_row, rows) = rows_around(timeline, page.total_rows, page.anchor);
    let running = match timeline.status() {
        ExecutionStatus::Running { turn_id } => Some(turn_id),
        _ => None,
    };
    let last = page.total_rows.checked_sub(1);
    let shown = rows.into_iter().enumerate().map(|(index, row)| {
        // A turn writes at the end. Before its first word the last row is one of the turn before.
        let is_writing = Some(first_row + index) == last && running == Some(&row.message.turn_id);
        let called = Some(row.message).filter(|message| message.role == MessageRole::User);
        let called = called.and_then(|message| session.called(message));
        let message = row.message;
        let mut shown = timeline_row(row, called, &viewport.session, calls, is_writing);
        if let TimelineItemView::Stopped { by_user } = &mut shown.item {
            *by_user = session.is_stopped_by_user(message);
        }
        shown
    });
    (page.first_row, page.timeline) = (first_row, shown.collect());
}

/// The mode or the agent the engine calls `id`. The first builds of this application had another name.
fn agent_view(id: &str) -> AgentView {
    let name = id.strip_prefix("alpha-").map_or_else(|| id.to_owned(), |mode| format!("codepuppy-{mode}"));
    let tier = PermissionTier::ALL.into_iter().find(|tier| tier.agent_name() == Some(&*name));
    match tier {
        Some(tier) => AgentView::Tier(tier),
        None if id == ENGINE_AGENT => AgentView::Tier(PermissionTier::Auto),
        None if id == PLAN_AGENT => AgentView::Plan,
        None => AgentView::Named(id.to_owned()),
    }
}

/// The engine that is late, and since when.
pub const fn late_engine((delay, since): (Delay, UtcTimestamp)) -> LateEngine {
    LateEngine { since: since.epoch_millis(), is_another: delay.is_another, is_stuck: delay.is_stuck }
}

/// The time of day `at` where the user is, `ahead` minutes east of Greenwich.
pub fn hour(at: UtcTimestamp, ahead: i16, catalog: &I18nCatalog) -> String {
    let minutes = at.epoch_millis().div_euclid(60_000).saturating_add(i64::from(ahead)).rem_euclid(24 * 60);
    catalog.time_of_day(minutes / 60, minutes % 60)
}

/// The request of the turn that runs which is made again.
fn retries(timeline: &SessionTimeline) -> Option<RetryView> {
    match timeline.phase() {
        Some((TurnPhase::Retries { attempt, cause }, _)) => Some(RetryView { attempt: *attempt, cause: cause.clone() }),
        _ => None,
    }
}

/// Says on `page` when there is more of a plan that is used up, where the clock is `ahead` minutes east of Greenwich.
pub fn say_when_plans_return(page: &mut ViewProps, ahead: impl Fn(UtcTimestamp) -> i16, catalog: &I18nCatalog) {
    for row in &mut page.timeline {
        let TimelineItemView::TurnError(failed) = &mut row.item else { continue };
        let Some(FailureCause::Plan { returns: Some(at), .. }) = failed.cause else { continue };
        let then = WallTime::at(at, ahead(at));
        let hour = catalog.time_of_day(then.hour, then.minute);
        failed.returns = Some(catalog.moment(Some((then.month, then.day)), &hour));
    }
}

fn turn_file(TurnFile { path, name, much, is_there }: TurnFile) -> TurnFileView {
    let much = much.map(|much| match much {
        HowMuch::Bytes(bytes) => FileMuch::Bytes(bytes),
        HowMuch::Lines { added, removed } => FileMuch::Lines { added, removed },
    });
    TurnFileView { path, name, much, opens: is_there }
}

/// What there is to say of the turns `page` has of the chat `timeline`, but for their rows. `hour` is the time of day
/// where the user is, and `files` which files the turn left that a message began, and whose calls say that they made some.
pub fn turns(
    page: &ViewProps,
    session: &SessionSnapshot,
    timeline: &SessionTimeline,
    models: &ModelsSnapshot,
    hour: impl Fn(UtcTimestamp) -> String,
    files: impl Fn(&MessageId, &[String]) -> Vec<TurnFile>,
) -> BTreeMap<MessageId, TurnView> {
    let name = |model: &EngineModelRef| model_name(models, model);
    let turn = |row: &TimelineRowView| {
        let TurnFacts { time: span, agent, model, tokens, made } = timeline.turn_facts(&row.message);
        let view = TurnView {
            time: time(span),
            hour: span.began.map(&hour),
            agent: agent.as_deref().map(agent_view),
            provider: model.as_ref().map(|model| model.provider_id.as_str().to_owned()),
            model: model.as_ref().map(name),
            tokens: tokens.map(|tokens| tokens.total()).filter(|total| *total > 0),
            kept: tokens.and_then(|tokens| tokens.kept()),
            is_whole: span.ended.is_some(),
            is_stopped_by_user: timeline.message(&row.message).is_some_and(|begun| session.is_stopped_by_user(begun)),
            files: files(&row.message, &made).into_iter().map(turn_file).collect(),
        };
        (row.message.clone(), view)
    };
    page.begin_turns().map(turn).collect()
}

/// What the chat of `timeline` is at, for the title bar; `None` while it rests. The engine says nothing of what a
/// message calls before that is done: `is_called` says that one is at work.
pub fn chat_status(timeline: Option<&SessionTimeline>, is_called: bool, waits: Option<WaitsFor>) -> Option<ChatStatus> {
    let phase = timeline.and_then(SessionTimeline::phase);
    let runs = timeline.is_some_and(|timeline| {
        matches!(timeline.status(), ExecutionStatus::Running { .. } | ExecutionStatus::Stopping)
    });
    if phase.is_none() && !runs && !is_called {
        return None;
    }
    let waiting = waits.map(|waits| match waits {
        WaitsFor::Decision => Message::ConversationWaitsApproval,
        WaitsFor::Answer => Message::ConversationWaitsAnswer,
    });
    if let Some(words) = waiting {
        return Some(ChatStatus::new(TITLE_STATUS_KEY, words).waiting());
    }
    let (words, since) = match phase {
        None if runs => (Message::ConversationTurnRunning, None),
        None => (Message::ConversationPrepares, None),
        Some((TurnPhase::Retries { .. }, _)) => (Message::ConversationRetries, None),
        Some((TurnPhase::Admitted, since)) => (Message::ConversationPrepares, Some(since)),
        Some((TurnPhase::AwaitsReply, since)) => (Message::ConversationAwaitsReply, Some(since)),
        Some((TurnPhase::Writes, since)) => (Message::ConversationReplies, Some(since)),
        Some((TurnPhase::UsesTool, since)) => (Message::ConversationUsesTool, Some(since)),
    };
    Some(ChatStatus::new(TITLE_STATUS_KEY, words).since(since.map(|since| since.epoch_millis())))
}

/// The anchor the session domain keeps for the chat `id` once `page` was moved by `scroll`.
pub fn anchor_after(
    page: &ViewProps,
    session: &SessionSnapshot,
    id: &SessionId,
    scroll: TimelineScroll,
) -> ScrollAnchor {
    match (page.scrolled(scroll), session.timeline(id)) {
        (TimelineAnchor::Pinned { item }, Some(timeline)) => timeline.anchor_at(item),
        _ => ScrollAnchor::FollowTail,
    }
}

/// The past chats of `directory` that `query` leaves, the one used last first. One without a name is
/// called `untitled`.
pub fn past_chats(
    session: &SessionSnapshot,
    directory: &CanonicalDirectory,
    query: &str,
    untitled: &str,
) -> Vec<ChatView> {
    let chats = session.chats_in(directory, query).into_iter();
    chats
        .map(|chat| ChatView { session: chat.session, title: chat.title.unwrap_or_else(|| untitled.to_owned()) })
        .collect()
}

/// What `field` of `asked` is filled in with; `None` for a kind this build does not know.
fn elicitation_control(asked: &Elicitation, field: &ElicitationField) -> Option<ElicitationControl> {
    let typed = || asked.typed(&field.key).to_owned();
    Some(match &field.kind {
        ElicitationFieldKind::Text { rules, .. } => {
            let day = (rules.format == Some(ElicitationTextFormat::Date)).then(|| String::from("YYYY-MM-DD"));
            ElicitationControl::Typed { text: typed(), placeholder: rules.placeholder.clone().or(day) }
        }
        ElicitationFieldKind::Number { .. } => ElicitationControl::Typed { text: typed(), placeholder: None },
        ElicitationFieldKind::Boolean { .. } => ElicitationControl::Switch { on: asked.is_on(&field.key) },
        ElicitationFieldKind::SingleSelect { options, allow_custom, .. }
        | ElicitationFieldKind::MultiSelect { options, allow_custom, .. } => ElicitationControl::Options {
            options: options
                .iter()
                .map(|option| ElicitationOptionView {
                    label: option.label.clone(),
                    detail: option.description.clone(),
                    is_picked: asked.is_picked(&field.key, &option.value),
                })
                .collect(),
            is_multiple: matches!(field.kind, ElicitationFieldKind::MultiSelect { .. }),
            own: allow_custom.then(typed),
        },
        ElicitationFieldKind::External { url } => ElicitationControl::Page { url: url.clone() },
        ElicitationFieldKind::Unsupported => return None,
    })
}

/// Whether `prompt` is the form the engine makes of what the assistant asks (`toField` of
/// `packages/core/src/tool/plugin/question.ts`). What the form says of itself does not arrive here.
fn is_question(prompt: &ElicitationPrompt) -> bool {
    let is_asked = |(index, field): (usize, &ElicitationField)| {
        let takes_any = match field.kind {
            ElicitationFieldKind::SingleSelect { allow_custom, .. }
            | ElicitationFieldKind::MultiSelect { allow_custom, .. } => allow_custom,
            _ => false,
        };
        takes_any && field.description.is_some() && field.key == format!("q{index}")
    };
    prompt.title == "Questions" && !prompt.fields.is_empty() && prompt.fields.iter().enumerate().all(is_asked)
}

fn elicitation(asked: &Elicitation) -> ElicitationView {
    let is_question = is_question(&asked.prompt);
    let fields = asked.active().into_iter().filter_map(|(index, field)| {
        let is_page = matches!(field.kind, ElicitationFieldKind::External { .. });
        let own = || if is_page { String::new() } else { field.key.clone() };
        Some(ElicitationFieldView {
            index,
            title: field.title.clone().unwrap_or_else(own),
            help: field.description.clone(),
            required: field.required,
            control: elicitation_control(asked, field)?,
        })
    });
    let answer = asked.answer();
    ElicitationView {
        title: asked.prompt.title.clone(),
        source: None,
        is_question,
        fields: fields.collect(),
        is_supported: asked.is_supported(),
        // Every question of the assistant needs an answer, though its form does not say so.
        complete: answer.is_some_and(|answer| !is_question || answer.len() == asked.prompt.fields.len()),
        is_unfilled: false,
        status: match asked.state {
            ElicitationState::Waiting => ElicitationStatus::Open { refused: false },
            ElicitationState::Refused => ElicitationStatus::Open { refused: true },
            ElicitationState::Settling => ElicitationStatus::Settling,
            ElicitationState::TimedOut => ElicitationStatus::TimedOut,
        },
    }
}

/// The approval card view and subject for `asked`, shared by the conversation page and cross-page overlay.
pub fn approval_view(
    session: &SessionSnapshot,
    chat: Option<&SessionId>,
    asked: &PendingApproval,
    catalog: &I18nCatalog,
) -> (InlineApprovalView, ApprovalSubjectView) {
    let source = if asked.asker == ApprovalAsker::Egress || chat == Some(&asked.session) {
        None
    } else if let Some(helper) = session.helper(&asked.session) {
        let label = helper_name(helper, catalog);
        let owner = session.chat_of(&asked.session);
        if chat == Some(owner) {
            Some(label)
        } else {
            let chat_title = session.chat_name(owner).filter(|title| !title.trim().is_empty());
            Some(match chat_title {
                Some(title) => format!("{title} · {label}"),
                None => label,
            })
        }
    } else {
        session.chat_name(&asked.session).filter(|title| !title.trim().is_empty())
    };
    // "Always" is offered only where it can be remembered without widening it.
    let mut allow_always = can_remember_request(&asked.facts, asked.remember.as_ref());
    let plan = asked.package.as_ref().map(|card| &card.plan);
    let mut lines: Vec<String> = plan.map(|plan| chat_installs::lines(plan, catalog)).unwrap_or_default();
    if !asked.installs.is_empty() {
        // What is allowed: which folder is written, and by whom.
        for to in &asked.installs {
            let folders: Vec<_> = to.folders.iter().map(|folder| folder.display().to_string()).collect();
            let is_new = to.work != Work::Changes;
            lines.push(catalog.install_goes_to(&to.manager, is_new, &to.packages, &folders, to.is_theirs));
        }
    }
    if let Some(access) = asked.remember.as_ref().and_then(|basis| basis.access) {
        // What is done in the folder, which is all that "always" is for.
        let access = match access {
            FolderAccess::Read => Message::ApprovalReadsFiles,
            FolderAccess::Write => Message::ApprovalEditsFiles,
        };
        lines.push(catalog.text(access).to_owned());
    }
    match &asked.facts.action {
        ApprovalAction::ComputerUse { .. } => {
            // It is allowed for the session at most, which the card says next to the button.
            let [always, session_label] =
                [Message::ApprovalAllowAlways, Message::ApprovalAllowSession].map(|message| catalog.text(message));
            allow_always = true;
            lines.push(format!("{always}：{session_label}"));
        }
        ApprovalAction::NetworkTunnel { destination } => {
            if asked.egress_idle {
                lines.push(catalog.text(Message::ApprovalConnectionIdle).to_owned());
            }
            lines.push(catalog.text(Message::ApprovalConnectionUntilQuit).to_owned());
            let site = site_words(destination.host(), catalog);
            if !site.is_empty() {
                lines.push(site);
            }
        }
        ApprovalAction::Write if allow_always && remembers_all_project_edits(&asked.facts, asked.remember.as_ref()) => {
            let [always, project, files] =
                [Message::ApprovalAllowAlways, Message::CustomizationScopeProject, Message::PaletteFiles]
                    .map(|message| catalog.text(message));
            lines.push(format!("{always}：{project} · {files}"));
        }
        _ => {}
    }
    let card = InlineApprovalView {
        title: asked.title.clone(),
        scope_detail: lines.join("\n").trim().to_owned(),
        source,
        risk: effective_risk(&asked.facts, asked.declared_risk),
        allow_always,
    };
    let mut subject = approval_subject(&asked.facts, own_part(asked.whose));
    if let Some(plan) = plan {
        (subject.icon, subject.target) = chat_installs::subject(plan, catalog);
        subject.does = Some(Message::ApprovalInstalls);
    }
    (card, subject)
}

/// The conversation page of the chat `key` composes in, without the rows of its history ([`show_rows`]).
pub fn props(session: &SessionSnapshot, key: Option<&DraftKey>, preedit: Option<String>) -> ViewProps {
    let id = key.and_then(|key| key.session.clone());
    let timeline = id.as_ref().and_then(|id| session.timeline(id));
    let mut props = ViewProps::new(id.clone());
    props.title = id.as_ref().and_then(|id| session.chat_name(id));
    props.preedit = preedit;
    props.tier = key.map_or(Some(PermissionTier::default()), |key| session.tier(key));
    props.elicitation = session.elicitation_in(id.as_ref()).map(elicitation);
    if let Some(key) = key
        && let Some(draft) = session.drafts.get(key)
    {
        props.draft = draft.text.clone();
        props.attachments = files::of_draft(draft, |url| match session.media.held_by(key, url) {
            _ if session.media.is_reading(key, url) => ChipStatus::Reading,
            held => chip_status(held.map(|(_, entry)| &entry.state)),
        });
    }
    let composed = key.and_then(|key| session.composed_submission(key));
    props.submission = match composed.map(|record| (record.state, record.confirmed.only_goes_on())) {
        Some((SessionSubmission::Sending, _)) => SubmissionState::Sending,
        Some((SessionSubmission::Unconfirmed { .. }, _)) => SubmissionState::Reconciling,
        Some((SessionSubmission::Rejected { .. }, false)) => SubmissionState::Refused,
        Some((SessionSubmission::Rejected { .. }, true)) => SubmissionState::TurnStays,
        None => SubmissionState::Idle,
    };
    let admitted = id.as_ref().and_then(|id| session.admitted.get(id)?.last());
    let sent = key.and_then(|key| session.latest_submission(key));
    let on_its_way = key.map(|key| session.on_its_way(key)).unwrap_or_default();
    let newest = on_its_way
        .iter()
        .rev()
        .find(|sent| sent.place == OnItsWayPlace::InChat)
        .map(|sent| sent.message)
        .or(sent.map(|record| &record.submission.message_id))
        .or(admitted);
    props.newest = newest.map(ToString::to_string);
    let runs_in = key.and_then(|key| session.submitted_tier(key));
    let queued_tier = runs_in.filter(|runs| Some(*runs) != props.tier);
    let mut on_its_way_queued = Vec::new();
    for item in on_its_way {
        match item.place {
            OnItsWayPlace::InChat => props.sending.push(sending(item)),
            OnItsWayPlace::InQueue => {
                let (said, comments) = codepuppy_session::said(&item.said.text);
                if let Ok(id) = InboxItemId::new(item.message.as_str()) {
                    on_its_way_queued.push(QueuedPromptView {
                        id,
                        text: said.to_owned(),
                        delivery: item.delivery,
                        comments: comments.len().max(item.comments),
                        files: names(item.said.attachments.iter().map(|file| &file.filename)),
                        tier: item.tier.or(runs_in).filter(|runs| Some(*runs) != props.tier),
                        is_on_its_way: true,
                        is_unsent: false,
                        stays_in_old_engine: false,
                    });
                }
            }
        }
    }
    if let Some(timeline) = timeline {
        props.execution = match timeline.status() {
            // A chat that was taken back says itself how it goes on.
            ExecutionStatus::CutOff if timeline.checkpoint().is_none() => ExecutionView::CutOff,
            ExecutionStatus::Idle | ExecutionStatus::CutOff => ExecutionView::Idle,
            ExecutionStatus::Running { .. } => ExecutionView::Running,
            ExecutionStatus::Stopping => ExecutionView::Stopping,
            ExecutionStatus::Disconnected { pending_reconcile } => {
                ExecutionView::Disconnected { pending_reconcile: *pending_reconcile }
            }
        };
        props.retries = retries(timeline);
        props.tasks = timeline.tasks_at_hand().map(<[_]>::to_vec).unwrap_or_default();
        props.checkpoint =
            timeline.checkpoint().map(|_| CheckpointView { discards: timeline.discards(), detail: None });
        let moving = session.moving.get(timeline.session_id());
        props.moving = moving.is_some_and(MovingChat::is_asked);
        props.goes_back_later = moving.is_some_and(MovingChat::waits_for_turn_end);
        props.queued = timeline
            .dock()
            .queue()
            .iter()
            .map(|queued| {
                let (said, comments) = codepuppy_session::said(&queued.text);
                QueuedPromptView {
                    id: queued.id.clone(),
                    text: said.to_owned(),
                    delivery: queued.delivery,
                    comments: comments.len(),
                    files: names(queued.files.iter().map(|file| &file.filename)),
                    tier: queued_tier,
                    is_on_its_way: false,
                    is_unsent: false,
                    stays_in_old_engine: session.stays_in_old_fence(timeline.session_id(), &queued.id),
                }
            })
            .collect();
        if timeline.from_the_first().next().is_none()
            && *timeline.status() == ExecutionStatus::Idle
            && let Some(message) = props.queued.first().and_then(|first| MessageId::new(first.id.as_str()).ok())
        {
            // Nothing runs that it could wait for: a chat begins with it. A message keeps the id it waits with.
            let QueuedPromptView { text, .. } = props.queued.remove(0);
            if props.sending.iter().all(|sent| sent.message != message) {
                props
                    .sending
                    .insert(0, SendingView { message, text, attachments: Vec::new(), waits: false, goes_on: false });
            }
        }
    }
    props.queued.extend(on_its_way_queued);
    let aside = key.map(|key| session.set_aside(key)).unwrap_or_default();
    props.queued.extend(aside.into_iter().filter_map(|aside| set_aside(aside, props.tier)));
    // What a message calls is at work before the engine says anything of a turn. What was written since goes out
    // after it.
    if let Some(key) = key
        && let Some(call) = session.session_of(key).and_then(|id| session.call_in(&id))
        && !matches!(props.execution, ExecutionView::Running | ExecutionView::Stopping)
    {
        props.execution = if call.is_stopped { ExecutionView::Stopping } else { ExecutionView::Running };
    }
    props
}

/// What the subagent `helper` is called: that it is one, and what it was sent out to do.
fn helper_name(helper: &Helper, catalog: &I18nCatalog) -> String {
    let kind = catalog.text(Message::SubSession);
    match helper.title.as_deref().map(str::trim).filter(|title| !title.is_empty()) {
        Some(title) => format!("{kind} · {title}"),
        None => kind.to_owned(),
    }
}

/// The subagents at work for the chat of `props`, and on the question card whose it is.
pub fn show_helpers(props: &mut ViewProps, session: &SessionSnapshot, catalog: &I18nCatalog) {
    let Some(chat) = props.session.clone() else { return };
    let source = |asked: &SessionId| {
        let helper = session.helper(asked).filter(|_| *asked != chat);
        helper.map(|helper| helper_name(helper, catalog))
    };
    if let (Some(card), Some(asked)) = (props.elicitation.as_mut(), session.elicitation_in(Some(&chat)))
        && let ElicitationOwner::Session(asked) = &asked.prompt.owner
    {
        card.source = source(asked);
    }
    props.helpers = helpers(session, &chat);
    props.parent = session.helper(&chat).map(|helper| ParentView {
        session: helper.works_for.clone(),
        title: session.chat_name(&helper.works_for).unwrap_or_default(),
    });
}

/// The subagents at work for `chat`.
pub fn helpers(session: &SessionSnapshot, chat: &SessionId) -> Vec<HelperView> {
    let view = |helper: &Helper| HelperView {
        session: helper.session.clone(),
        title: helper.title.clone().unwrap_or_default(),
        is_stopping: !session.timeline(&helper.session).is_some_and(SessionTimeline::is_running),
    };
    session.helpers_at_work(chat).map(view).collect()
}

/// What the files of a message that waits are called.
fn names<'a>(files: impl Iterator<Item = &'a Option<String>>) -> Vec<String> {
    files.map(|name| name.clone().unwrap_or_default()).collect()
}

/// The row of a message that was not sent.
fn set_aside(aside: SetAside<'_>, chosen: Option<PermissionTier>) -> Option<QueuedPromptView> {
    let (text, _) = codepuppy_session::said(&aside.said.text);
    Some(QueuedPromptView {
        id: InboxItemId::new(aside.message.as_str()).ok()?,
        text: text.to_owned(),
        delivery: PromptDelivery::Queue,
        comments: aside.comments,
        files: names(aside.said.attachments.iter().map(|file| &file.filename)),
        tier: aside.tier.filter(|tier| Some(*tier) != chosen),
        is_on_its_way: false,
        is_unsent: true,
        stays_in_old_engine: false,
    })
}

fn sending(OnItsWay { message, said, waits, .. }: OnItsWay<'_>) -> SendingView {
    let (text, _) = codepuppy_session::said(&said.text);
    SendingView {
        message: message.clone(),
        text: text.to_owned(),
        attachments: files::on_their_way(said, message),
        waits,
        goes_on: said.only_goes_on(),
    }
}

/// The part of the application a tool is that is `whose`.
const fn own_part(whose: ToolProvenance) -> Option<Message> {
    match whose {
        ToolProvenance::CodepuppyCloud => Some(Message::StepFromCloud),
        ToolProvenance::Builtin | ToolProvenance::Connector => Some(Message::StepFromBuiltin),
        ToolProvenance::ThirdParty => None,
    }
}

/// What the engine itself asks for as `action`, with the sign for it.
fn engine_action(action: &str) -> Option<(IconName, Message)> {
    Some(match action {
        "shell" | "bash" => (IconName::Terminal, Message::ApprovalRunsCommand),
        "edit" => (IconName::Pencil, Message::ApprovalEditsFiles),
        "external_directory" => (IconName::FolderOpen, Message::ApprovalLeavesProject),
        "read" => (IconName::File, Message::ApprovalReadsFiles),
        "glob" => (IconName::Shield, Message::ApprovalFindsFiles),
        "grep" => (IconName::Shield, Message::ApprovalSearchesFiles),
        "webfetch" => (IconName::Globe, Message::ApprovalOpensPage),
        "websearch" => (IconName::Globe, Message::ApprovalSearchesWeb),
        "task" | "subagent" => (IconName::Bot, Message::ApprovalStartsTask),
        "todowrite" => (IconName::Shield, Message::ApprovalUpdatesTodos),
        "lsp" => (IconName::Shield, Message::ApprovalReadsCode),
        "skill" => (IconName::Shield, Message::ApprovalUsesSkill),
        "doom_loop" => (IconName::Shield, Message::ApprovalRepeats),
        _ => return None,
    })
}

/// Whether `resource` only tells one question of the extension's gate from the next (`patterns` in `confirm`,
/// `packages/ext/src/policy/gate.ts`). The gate asks for a tool as a whole.
fn is_mark_of_the_gate(resource: &str) -> bool {
    let is_binding = |(binding, _): (&str, &str)| binding == "binding:unknown" || binding.starts_with("sha256:");
    resource.starts_with("call:") || resource.rsplit_once('@').is_some_and(is_binding)
}

/// What an approval of `facts` is about, in the words of the user. A tool is told by the name it is registered
/// under and by who supplies it, never by what it says of itself. `part` is the part of the application it is
/// proven to be.
fn approval_subject(facts: &ApprovalFacts, part: Option<Message>) -> ApprovalSubjectView {
    let [_, owner, tool] = segments(facts.canonical_tool_id.as_str());
    let resources = &facts.normalized_resources;
    let is_whole = resources.iter().any(|resource| is_mark_of_the_gate(resource));
    let is_builtin = matches!(facts.origin, ToolOrigin::Builtin | ToolOrigin::BuiltinV2 | ToolOrigin::Host);
    // Only what is outside of the project is asked for by the folder.
    let of_folder = |path: &String| path.strip_suffix("/*").or_else(|| path.strip_suffix("\\*")).map(str::to_owned);
    let folders: Option<Vec<String>> = resources.iter().map(of_folder).collect();
    let folders = folders.filter(|folders| !folders.is_empty() && facts.action == ApprovalAction::Tool);
    let action = match &facts.action {
        ApprovalAction::Shell { .. } => Some("shell"),
        ApprovalAction::Write => Some("edit"),
        ApprovalAction::Outbound { .. } => Some("webfetch"),
        ApprovalAction::Read if !matches!(tool.as_str(), "glob" | "grep") => Some("read"),
        ApprovalAction::Tool if folders.is_some() => Some("external_directory"),
        // Before a call was reported nothing but the name says that the engine asks for something of its own.
        ApprovalAction::Read | ApprovalAction::Tool if !is_whole && (is_builtin || owner.is_empty()) => Some(&*tool),
        _ => None,
    };
    let all = || folders.as_ref().unwrap_or(resources).join("\n");
    let (icon, does, target) = match (&facts.action, action.and_then(engine_action)) {
        (ApprovalAction::NetworkTunnel { .. }, _) => (IconName::Globe, None, all()),
        (ApprovalAction::PackageInstall, _) if !is_whole => {
            (IconName::Terminal, Some(Message::ApprovalInstalls), all())
        }
        (_, Some((icon, does))) => (icon, Some(does), all()),
        (_, None) => {
            // What it is to be used on, where the request says that.
            let used_on = resources.iter().filter(|on| !is_whole && *on != "*" && **on != tool);
            let target = std::iter::once(&tool).chain(used_on).cloned().collect::<Vec<_>>().join("\n");
            (IconName::Shield, Some(Message::ApprovalUsesTool), target)
        }
    };
    // Any connector can take the name of the driver for computer use, so its name alone makes it none of ours.
    let is_known = engine_action(&tool).is_some() || matches!(facts.action, ApprovalAction::ComputerUse { .. });
    let is_engines = !is_whole && owner.is_empty() && is_known;
    let is_ours = is_builtin || is_engines || facts.action == ApprovalAction::PackageInstall;
    let from = match part {
        _ if matches!(facts.action, ApprovalAction::NetworkTunnel { .. }) => {
            facts.namespace.clone().map_or(AskerView::Unknown, AskerView::Connector)
        }
        // The gate asks about a tool, the engine about what is to be done here.
        _ if is_ours => AskerView::Own(if is_whole { Message::StepFromBuiltin } else { Message::StepRanHere }),
        Some(part) => AskerView::Own(part),
        None if facts.origin == ToolOrigin::Mcp => AskerView::Connector(owner),
        None => AskerView::ThirdParty,
    };
    ApprovalSubjectView { icon, does, target, from }
}

/// What the mark of `brand` is called: after its provider in the engine.
fn vendor(brand: &str) -> String {
    let mark = match brand {
        "zhipu" => "zhipuai",
        "qwen" => "alibaba",
        "moonshot" => "moonshotai",
        brand => brand,
    };
    mark.to_owned()
}

/// `choice` as the page shows it.
fn model_view(choice: &ModelChoice) -> ModelView {
    let traits = choice.traits.as_ref();
    ModelView {
        key: choice.key.clone(),
        name: choice.name.clone(),
        supplier: choice.supplier.clone(),
        vendor: traits.and_then(|traits| traits.brand.as_deref()).map(vendor),
        thinks: traits.is_some_and(|traits| traits.reasoning),
        price: None,
        unavailable: choice.unavailable,
    }
}

/// What the models of the platform are paid from: why the account has no `access` to them, else what it `has`.
pub fn purse_view(access: Option<PlatformAccess>, has: Loaded<OverviewView>, catalog: &I18nCatalog) -> PurseView {
    match (access, has) {
        (Some(PlatformAccess::NeedsLogin), _) => PurseView::SignedOut,
        (Some(PlatformAccess::NeedsCredit), _) => PurseView::Empty,
        (None, _) | (_, Loaded::Loading) => PurseView::Reading,
        (_, Loaded::Failed(_)) => PurseView::Unread,
        (_, Loaded::Ready(OverviewView { plan: Some(plan), .. })) => {
            let plan_name = catalog.filled(Message::ModelsPursePlan, &plan.name);
            PurseView::Plan([plan_name, plan.week.left, plan.week.reset].join(" · "))
        }
        (_, Loaded::Ready(OverviewView { balance, plan: None })) => {
            PurseView::Balance(catalog.filled(Message::ModelsPurseBalance, &balance))
        }
    }
}

/// What the open list of the models is made of.
pub struct ModelListFacts<'a> {
    pub models: &'a ModelsSnapshot,
    pub lists: &'a CatalogFacts,
    pub providers: &'a [ByokProviderRow],
    pub purse: PurseView,
    /// Whose models could not be listed as they are now.
    pub unlisted: Vec<ModelSource>,
    /// From when the list of the platform is and why there is no newer one, where that is worth a word.
    pub outdated: Option<(UtcTimestamp, ListFailure)>,
    pub now: UtcTimestamp,
    /// How many minutes the clock on the wall is ahead of UTC.
    pub offset: i16,
}

/// The open list with what `query` leaves of it, and what each costs by the lists. Of the providers those without a key
/// stand where their models would. What needs an account is not listed without one: the page says so instead.
pub fn models_list(facts: ModelListFacts<'_>, query: &str, catalog: &I18nCatalog) -> ModelListView {
    let ModelListFacts { models, lists, providers, purse, unlisted, outdated, now, offset } = facts;
    let offered = lists.platform_list.as_deref();
    let price = |choice: &ModelChoice| match offered?.pricing.multipliers.get(&choice.key.model_id) {
        _ if choice.key.source != ModelSource::Platform => None,
        Some(price) => {
            let [input, output] = price.figures();
            Some(catalog.multiples(&input, &output))
        }
        None => Some(catalog.text(Message::ModelsListNoPrice).to_owned()),
    };
    let needs_login = |choice: &ModelChoice| choice.unavailable == Some(SelectedInvalidReason::NeedsLogin);
    let fitting = models.choices.iter().zip(models_binding::picker_props(models, query).rows);
    let fitting = fitting.filter(|(choice, row)| !needs_login(choice) && feature_models::matches_query(row, query));
    let needle = query.trim().to_lowercase();
    let key_missing = catalog.text(Message::ModelsListKeyMissing);
    let keyless = providers.iter().filter(|provider| !provider.configured).map(|provider| {
        let id = provider.provider_id.as_str();
        let listed = lists.byok_list.as_deref().and_then(|list| list.provider(id));
        ProviderView {
            id: provider.provider_id.clone(),
            name: listed.map_or(id, |listed| &listed.name).to_owned(),
            vendor: Some(vendor(listed.map_or(id, |listed| &listed.brand))),
            model: listed.and_then(ByokCatalogEntryV2::tested).map(|model| model.as_str().to_owned()),
        }
    });
    let keyless = keyless.filter(|ProviderView { id, name, model, .. }| {
        let known_by = [name, id.as_str(), model.as_deref().unwrap_or_default(), key_missing];
        known_by.into_iter().any(|name| name.to_lowercase().contains(&needle))
    });
    let shown = |choice: &ModelChoice| ModelView { price: price(choice), ..model_view(choice) };
    let mut rows: Vec<ModelRowView> = fitting.map(|(choice, _)| ModelRowView::Model(shown(choice))).collect();
    rows.extend(keyless.map(ModelRowView::NeedsKey));
    rows.sort_by_key(|row| {
        let id = match row {
            ModelRowView::Model(model) => model.key.provider_id.as_str(),
            ModelRowView::NeedsKey(provider) => provider.id.as_str(),
        };
        providers.iter().position(|provider| provider.provider_id.as_str() == id.strip_suffix("-byok").unwrap_or(id))
    });
    let outdated = outdated.map(|(since, why)| {
        let since = providers_binding::kept_since(since, now, offset, catalog);
        format!("{since} · {}", catalog.text(providers_binding::why_unlisted(why)))
    });
    ModelListView {
        query: query.to_owned(),
        rows,
        price_basis: offered.map(|list| catalog.filled(Message::ModelsListBasis, list.price_basis())),
        is_unfetched: offered.is_none() && purse != PurseView::SignedOut,
        purse,
        unlisted,
        outdated,
    }
}

/// The model of the chat, with why the platform has no list of its own (`without_catalog`) and the `list` of them all
/// while it is open.
pub fn models_view(
    models: &ModelsSnapshot,
    without_catalog: Option<ListFailure>,
    list: Option<ModelListView>,
) -> ModelsView {
    let chosen = models.chat_model().map(|key| {
        let known = models.choices.iter().find(|choice| &choice.key == key).map(model_view);
        known.unwrap_or_else(|| ModelView {
            key: key.clone(),
            name: key.model_id.as_str().to_owned(),
            supplier: None,
            vendor: None,
            thinks: false,
            price: None,
            unavailable: None,
        })
    });
    ModelsView {
        chosen,
        is_loading: models_binding::readiness(models) == feature_models::Readiness::Loading,
        efforts: models.variant_choices.clone(),
        effort: models.variant.clone(),
        without_platform: without_catalog.map(providers_binding::why_unlisted),
        list,
    }
}

/// What allowing a connection to `host` for good covers. Empty where it cannot be remembered.
pub fn site_words(host: &str, catalog: &I18nCatalog) -> String {
    let Ok(site) = EgressSite::of(host) else { return String::new() };
    let words = match site.kind() {
        EgressSiteKind::Domain => Message::ApprovalWholeSite,
        EgressSiteKind::Host => Message::ApprovalOneHost,
    };
    catalog.filled(words, site.value())
}

/// How full the context is, and with what while that `is_open`. `own_rule` names the rules that are this
/// application's by their files.
pub fn context_view(
    usage: &ContextUsage,
    is_open: bool,
    own_rule: fn(&str) -> Option<Message>,
    catalog: &I18nCatalog,
) -> ContextView {
    let part = |(name, tokens): (Message, u64)| ContextPartView { name, tokens, amount: catalog.amount(tokens) };
    let source = |source: &ContextSource| {
        let (icon, name, kind) = match (source.kind, source.name.as_str()) {
            (SourceKind::Rule, name) => {
                let name = own_rule(name).map_or(name, |own| catalog.text(own));
                (IconName::FileText, name, Message::ContextRule)
            }
            (SourceKind::Skill, name) => (IconName::Book, name, Message::ContextSkill),
            (SourceKind::Connector, name) => (IconName::Plug, name, Message::ContextConnector),
            (SourceKind::Memory, _) => {
                (IconName::Notebook, catalog.text(Message::ContextMemory), Message::ContextMemory)
            }
        };
        let amount = source.tokens.map(|tokens| catalog.amount(tokens));
        ContextSourceView { icon, name: name.to_owned(), kind, amount }
    };
    let detail = is_open.then(|| {
        let ContextGroups { rules, skills, conversation, files } = usage.groups;
        let left = usage.window.map(|window| (Message::ContextLeft, window.saturating_sub(usage.used)));
        let groups = [
            (Message::ContextRules, rules),
            (Message::ContextSkills, skills),
            (Message::ContextConversation, conversation),
            (Message::ContextFiles, files),
        ];
        ContextDetailView {
            parts: groups.into_iter().map(part).collect(),
            left: left.map(part),
            sources: usage.sources.iter().map(source).collect(),
            can_compact: usage.can_be_compacted(),
        }
    });
    ContextView { percent: usage.percent(), amount: catalog.used_of(usage.used, usage.window), detail }
}

/// The figures of a chat, with when it `started` and was `updated` as the clock of the user showed it.
pub fn figures_view(
    figures: &ChatFigures,
    started: &str,
    updated: &str,
    catalog: &I18nCatalog,
) -> Vec<(String, String)> {
    let of = |name: Message, said: String| (catalog.text(name).to_owned(), said);
    vec![
        of(Message::ChatInfoMessages, figures.messages.to_string()),
        of(Message::ChatInfoQuestions, figures.questions.to_string()),
        of(Message::ChatInfoToolCalls, figures.tool_calls.to_string()),
        of(Message::ChatInfoInput, catalog.amount(figures.input)),
        of(Message::ChatInfoOutput, catalog.amount(figures.output)),
        of(Message::ChatInfoStarted, started.to_owned()),
        of(Message::ChatInfoUpdated, updated.to_owned()),
    ]
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::entities::{
        AccountEpoch, CanonicalToolId, EngineGeneration, InboxItemId, TurnId, WindowId, WorkspaceId,
    };
    use codepuppy_contracts::models::{ModelId, ModelKey, ProviderId};
    use codepuppy_contracts::ports::SequentialIdMint;
    use codepuppy_contracts::session::PromptDelivery;
    use codepuppy_permissions::egress_cua::{ComputerUseClass, EgressDestination};
    use codepuppy_permissions::fingerprint::OutboundTransport;
    use codepuppy_session::timeline::{
        AttachmentPart, EventSeq, HistoryExecution, HistoryMessage, HistoryPart, HistorySnapshot, LiveEvent,
        LiveOutcome, MessageFacts, PartPayload, StoppedPart, TextPart, TimelineEvent, TokenCount, TurnErrorPart,
    };
    use codepuppy_session::tool_display::TrustedBindingSet;
    use codepuppy_session::{InboxEvent, QueuedPrompt, SessionService, UnsentTexts};
    use codepuppy_ui::{ChoiceLabel, Locale};
    use feature_account::{PlanView, QuotaView};
    use serde_json::{Value, json};

    use super::*;

    const fn at(millis: i64) -> UtcTimestamp {
        UtcTimestamp::from_epoch_millis(millis)
    }

    const fn from(began: i64) -> Span {
        Span { began: Some(at(began)), ended: None }
    }

    /// A membership is told with what is left of it, not as if there were always enough.
    #[test]
    fn the_purse_says_what_stands_against_the_account_before_what_it_has() {
        let catalog = I18nCatalog::new(Locale::ZhCn);
        let week = QuotaView {
            used: 1_000,
            limit: 1_000,
            left: String::from("剩余 0 额度"),
            reset: String::from("12 月 26 日重置"),
        };
        let pro = PlanView { name: String::from("Pro"), week };
        let has = |plan| Loaded::Ready(OverviewView { balance: String::from("¥3.00"), plan });
        let says = |access, has| purse_view(Some(access), has, &catalog);
        let plan = String::from("Pro 会员 · 剩余 0 额度 · 12 月 26 日重置");
        let balance = String::from("钱包余额 ¥3.00 · 按量扣费");
        assert_eq!(says(PlatformAccess::Open, has(Some(pro))), PurseView::Plan(plan));
        assert_eq!(says(PlatformAccess::Open, has(None)), PurseView::Balance(balance));
        assert_eq!(says(PlatformAccess::NeedsCredit, has(None)), PurseView::Empty);
        assert_eq!(says(PlatformAccess::NeedsLogin, Loaded::Loading), PurseView::SignedOut);
        assert_eq!(says(PlatformAccess::Open, Loaded::Loading), PurseView::Reading);
        let failed = Loaded::Failed(ChoiceLabel::Text(String::new()));
        assert_eq!(says(PlatformAccess::Open, failed), PurseView::Unread);
        assert_eq!(purse_view(None, has(None), &catalog), PurseView::Reading, "nobody knows yet who is signed in");
    }

    /// The chat `ses_1` with a message for each of `facts`, asked where nobody is said to have written it.
    fn chat(facts: impl IntoIterator<Item = MessageFacts>, execution: HistoryExecution) -> SessionTimeline {
        let messages = (1..).zip(facts).map(|(number, facts)| {
            let said = PartPayload::Text(TextPart { text: String::from("……") });
            HistoryMessage {
                id: message(number),
                role: if facts.agent.is_some() { MessageRole::Assistant } else { MessageRole::User },
                turn_id: None,
                facts,
                parts: vec![HistoryPart { id: PartId::new(format!("prt_{number}")).unwrap(), payload: said }],
            }
        });
        let history = HistorySnapshot {
            generation: EngineGeneration::new(1),
            seq: EventSeq::new(1),
            messages: messages.collect(),
            execution,
            inbox: Vec::new(),
            checkpoint: None,
            last_agent: None,
            last_model: None,
        };
        let mut chat = SessionTimeline::new(SessionId::new("ses_1").unwrap());
        chat.apply_history(history, &TrustedBindingSet::default()).unwrap();
        chat
    }

    fn message(number: u32) -> MessageId {
        MessageId::new(format!("msg_{number}")).unwrap()
    }

    fn deepseek(model: &str) -> EngineModelRef {
        EngineModelRef { provider_id: ProviderId::new("deepseek").unwrap(), model_id: ModelId::new(model).unwrap() }
    }

    #[test]
    fn the_time_of_day_is_that_of_where_the_user_is() {
        let shown = |millis, ahead, locale| hour(at(millis), ahead, &I18nCatalog::new(locale));
        // 2026-01-15T00:00:00.400Z
        let midnight = 1_768_435_200_400;
        assert_eq!(shown(midnight, 480, Locale::ZhCn), "08:00");
        assert_eq!(shown(midnight, -210, Locale::ZhCn), "20:30", "the evening before");
        assert_eq!(shown(midnight - 60_000, 0, Locale::EnUs), "11:59 PM");
        assert_eq!(shown(-1, 0, Locale::ZhCn), "23:59", "before 1970");
    }

    #[test]
    fn a_turn_is_told_by_its_question_and_by_all_that_answered_it() {
        let asked = |time| MessageFacts { time, ..MessageFacts::default() };
        let wrote = |time, agent: &str, model: &str, tokens| {
            let (agent, model) = (Some(agent.to_owned()), Some(deepseek(model)));
            MessageFacts { time, agent, model, tokens, ..MessageFacts::default() }
        };
        let tokens = TokenCount { input: 500, output: 100, reasoning: 17, cache_read: 1_500, cache_write: 0 };
        let chat = chat(
            [
                asked(from(60_000)),
                wrote(Span { ended: Some(at(64_000)), ..from(61_000) }, "plan", "other", Some(tokens)),
                wrote(Span { ended: Some(at(72_900)), ..from(65_000) }, "codepuppy-ask", "flash", Some(tokens)),
                asked(from(120_000)),
                wrote(from(121_000), "reviewer", "unlisted", Some(TokenCount::default())),
                asked(Span::default()),
            ],
            HistoryExecution::Idle,
        );
        let EngineModelRef { provider_id, model_id } = deepseek("flash");
        let listed = ModelChoice {
            key: ModelKey { source: ModelSource::Platform, provider_id, model_id },
            name: String::from("DeepSeek V4 Flash"),
            supplier: None,
            selectable: true,
            unavailable: None,
            traits: None,
        };
        let models = ModelsSnapshot { choices: vec![listed], ..ModelsSnapshot::initial(AccountEpoch::new(1)) };
        let told = |rows: std::ops::Range<usize>| {
            let calls = Calls {
                opened: &BTreeSet::new(),
                asked: &BTreeSet::new(),
                models: &models,
                child_waits: &|_| false,
                installs: &|_| panic!("no call of it installs anything"),
                picture: &|_| feature_conversation::PictureStanding::Made,
                sign_in: &|_| panic!("no connector failed it"),
            };
            let rows = chat.rows(rows).into_iter().map(|row| timeline_row(row, None, chat.session_id(), calls, false));
            let page = ViewProps { timeline: rows.collect(), ..ViewProps::new(Some(chat.session_id().clone())) };
            let left = |opened: &MessageId, _: &[String]| {
                let much = [Some(HowMuch::Bytes(9)), Some(HowMuch::Lines { added: 0, removed: 2 })];
                let file = |much| TurnFile {
                    path: String::from("docs/a.md"),
                    name: String::from("a.md"),
                    much,
                    is_there: matches!(much, Some(HowMuch::Bytes(_))),
                };
                if opened == &message(1) { much.map(file).into() } else { Vec::new() }
            };
            let hour = |at: UtcTimestamp| format!("hour of {}", at.epoch_millis());
            turns(&page, &SessionSnapshot::default(), &chat, &models, hour, left)
        };
        let file = |much, opens| {
            let (path, name) = (String::from("docs/a.md"), String::from("a.md"));
            TurnFileView { path, name, much: Some(much), opens }
        };
        let first = TurnView {
            time: TimeView { began: Some(at(60_000)), took: Some(12_900) },
            hour: Some(String::from("hour of 60000")),
            agent: Some(AgentView::Tier(PermissionTier::Ask)),
            provider: Some(String::from("deepseek")),
            model: Some(String::from("DeepSeek V4 Flash")),
            tokens: Some(1_234),
            kept: Some(75),
            is_whole: true,
            is_stopped_by_user: false,
            files: vec![file(FileMuch::Bytes(9), true), file(FileMuch::Lines { added: 0, removed: 2 }, false)],
        };
        let second = TurnView {
            time: TimeView { began: Some(at(120_000)), took: None },
            hour: Some(String::from("hour of 120000")),
            agent: Some(AgentView::Named(String::from("reviewer"))),
            provider: Some(String::from("deepseek")),
            // The one a model is not listed with any more is told by what it is called there.
            model: Some(String::from("unlisted")),
            tokens: None,
            kept: None,
            is_whole: false,
            is_stopped_by_user: false,
            files: Vec::new(),
        };
        let all = [(message(1), first.clone()), (message(4), second), (message(6), TurnView::default())];
        assert_eq!(told(0..6), BTreeMap::from(all));
        // A page that begins within a turn says who wrote it, and not when it was asked.
        let cut = TurnView { time: TimeView::default(), hour: None, tokens: Some(617), files: Vec::new(), ..first };
        assert_eq!(told(2..3), BTreeMap::from([(message(3), cut)]));
    }

    /// The engine stores of a turn that it was stopped, and not by whom. What an earlier run kept of the press says that,
    /// for the end of the turn and for one that has none as its engine was gone.
    #[test]
    fn a_turn_the_user_stopped_in_an_earlier_run_is_shown_as_theirs() {
        let chat = SessionId::new("ses_1").unwrap();
        let turn = |number| Some(TurnId::new(message(number).as_str()).unwrap());
        let mut earlier = SessionService::new();
        for (seq, event) in (1..).zip([
            TimelineEvent::MessageStarted { message_id: message(1), role: MessageRole::User, turn_id: turn(1) },
            TimelineEvent::ExecutionStarted { turn_id: turn(1) },
        ]) {
            let event = LiveEvent { generation: EngineGeneration::new(1), seq: EventSeq::new(seq), event };
            assert_eq!(earlier.apply_live_event(chat.clone(), event), LiveOutcome::Applied);
        }
        earlier.apply(codepuppy_session::Command::RequestStop { session: chat.clone() }).unwrap();
        let texts = UnsentTexts::decode(&earlier.snapshot().unsent.encode()).unwrap();

        let stored = |number, of, role, payload| HistoryMessage {
            id: message(number),
            role,
            turn_id: turn(of),
            facts: MessageFacts::default(),
            parts: vec![HistoryPart { id: PartId::new(format!("prt_{number}")).unwrap(), payload }],
        };
        let asks = |number| {
            let text = String::from("写一篇");
            stored(number, number, MessageRole::User, PartPayload::Text(TextPart { text }))
        };
        let ends = |number, of| {
            stored(number, of, MessageRole::Assistant, PartPayload::Stopped(StoppedPart { by_user: false }))
        };
        let history = HistorySnapshot {
            generation: EngineGeneration::new(1),
            seq: EventSeq::new(1),
            messages: vec![asks(1), ends(2, 1), asks(3), ends(4, 3)],
            execution: HistoryExecution::Idle,
            inbox: Vec::new(),
            checkpoint: None,
            last_agent: None,
            last_model: None,
        };
        let mut sessions = SessionService::new();
        sessions.apply_history(chat.clone(), history).unwrap();
        sessions.apply(codepuppy_session::Command::UnsentRead { texts }).unwrap();
        let (snapshot, models) = (sessions.snapshot(), ModelsSnapshot::initial(AccountEpoch::new(1)));
        let calls = Calls {
            opened: &BTreeSet::new(),
            asked: &BTreeSet::new(),
            models: &models,
            child_waits: &|_| false,
            installs: &|_| panic!("nothing was called"),
            picture: &|_| panic!("nothing was called"),
            sign_in: &|_| panic!("nothing was called"),
        };
        let mut page = ViewProps::new(Some(chat.clone()));
        let viewport = ViewportKey { window: WindowId::new(1), session: chat.clone() };
        show_rows(&mut page, snapshot, &viewport, calls);
        let ends = page.timeline.iter().filter_map(|row| match row.item {
            TimelineItemView::Stopped { by_user } => Some(by_user),
            _ => None,
        });
        assert_eq!(ends.collect::<Vec<_>>(), [true, false], "nobody knows of the other one");
        let timeline = snapshot.timeline(&chat).unwrap();
        let told = turns(&page, snapshot, timeline, &models, |_| String::new(), |_, _| Vec::new());
        assert_eq!([1, 3].map(|number| told[&message(number)].is_stopped_by_user), [true, false]);
    }

    /// What its files are called comes along with a message that waits: in the queue of the engine, on its way there, and
    /// set aside here.
    #[test]
    fn a_message_that_waits_brings_the_names_of_its_files() {
        let chat = SessionId::new("ses_1").unwrap();
        let workspace = WorkspaceId::new("ws_1").unwrap();
        let key = DraftKey { window: WindowId::new(1), workspace, session: Some(chat.clone()) };
        let file = |name: Option<&str>| AttachmentPart {
            mime: String::from("text/csv"),
            url: String::from("data:text/csv;base64,YQ=="),
            filename: name.map(str::to_owned),
            size: None,
            reader: None,
        };
        let item = QueuedPrompt {
            id: InboxItemId::new("msg_queued").unwrap(),
            text: String::new(),
            files: vec![file(Some("访谈.mp3")), file(None)],
            delivery: PromptDelivery::Queue,
        };
        let mut sessions = SessionService::new();
        for (seq, event) in (1..).zip([
            TimelineEvent::ExecutionStarted { turn_id: None },
            TimelineEvent::Inbox(InboxEvent::Enqueued { item }),
        ]) {
            let event = LiveEvent { generation: EngineGeneration::new(1), seq: EventSeq::new(seq), event };
            assert_eq!(sessions.apply_live_event(chat.clone(), event), LiveOutcome::Applied);
        }
        let attachment = file_attachment(Path::new("/work/数据.csv"));
        let attach = codepuppy_session::Command::AttachToDraft { key: key.clone(), attachment, content: None };
        sessions.apply(attach).unwrap();
        let said = sessions.snapshot().drafts[&key].clone();
        let (directory, ids) = (CanonicalDirectory::new("/work").unwrap(), SequentialIdMint::default());
        let how = PromptDelivery::Queue;
        sessions.prepare_outgoing_submission(&key, (None, None, true), directory, how, &ids, &[]).unwrap();

        let page = props(sessions.snapshot(), Some(&key), None);
        let rows = page.queued.iter().map(|row| (row.text.as_str(), row.files.join("|"), row.is_on_its_way));
        let (in_queue, on_its_way) = (String::from("访谈.mp3|"), String::from("数据.csv"));
        assert_eq!(rows.collect::<Vec<_>>(), [("", in_queue, false), ("", on_its_way, true)]);
        let aside = SetAside { message: &message(2), said: &said, tier: None, comments: 0 };
        assert_eq!(set_aside(aside, None).unwrap().files, ["数据.csv"]);
    }

    #[test]
    fn a_mode_is_told_by_what_the_user_chose_and_another_agent_by_its_name() {
        for tier in PermissionTier::ALL {
            let Some(name) = tier.agent_name() else { continue };
            assert_eq!(agent_view(name), AgentView::Tier(tier));
            let first = name.replacen("codepuppy-", "alpha-", 1);
            assert_eq!(agent_view(&first), AgentView::Tier(tier), "{first}, as the first builds called it");
        }
        assert_eq!(agent_view(ENGINE_AGENT), AgentView::Tier(PermissionTier::Auto));
        assert_eq!(agent_view(PLAN_AGENT), AgentView::Plan);
        for name in ["reviewer", "alpha-reviewer"] {
            assert_eq!(agent_view(name), AgentView::Named(name.to_owned()));
        }
    }

    /// What the title bar says of `chat`: the words, whether they wait for the user, and since when they hold.
    fn says(chat: &SessionTimeline, waits: Option<WaitsFor>) -> Option<(Message, bool, Option<i64>)> {
        let ChatStatus { words, is_waiting, since, .. } = chat_status(Some(chat), false, waits)?;
        let ChoiceLabel::Message(key) = words else { panic!("{words:?}") };
        Some((Message::from_key(key).unwrap(), is_waiting, since))
    }

    #[test]
    fn the_title_says_what_a_turn_is_at_and_first_of_all_that_it_waits_for_the_user() {
        let quiet = || chat([], HistoryExecution::Idle);
        let runs = || chat([], HistoryExecution::Running { turn_id: None });
        for waits in [None, Some(WaitsFor::Decision), Some(WaitsFor::Answer)] {
            assert_eq!(says(&quiet(), waits), None, "nothing goes on");
        }
        assert_eq!(says(&runs(), None), Some((Message::ConversationTurnRunning, false, None)), "nobody said at what");
        let now = |phase, waits| {
            let mut chat = runs();
            let event = TimelineEvent::PhaseChanged { phase, since: at(5_000) };
            let event = LiveEvent { generation: EngineGeneration::new(1), seq: EventSeq::new(2), event };
            assert_eq!(chat.apply_live(event, &TrustedBindingSet::default()), LiveOutcome::Applied);
            says(&chat, waits)
        };
        let phases = [
            (TurnPhase::AwaitsReply, Message::ConversationAwaitsReply, Some(5_000)),
            (TurnPhase::Writes, Message::ConversationReplies, Some(5_000)),
            (TurnPhase::UsesTool, Message::ConversationUsesTool, Some(5_000)),
            (TurnPhase::Retries { attempt: 2, cause: None }, Message::ConversationRetries, None),
        ];
        for (phase, words, since) in phases {
            assert_eq!(now(phase.clone(), None), Some((words, false, since)));
            let asks = Some((Message::ConversationWaitsApproval, true, None));
            assert_eq!(now(phase.clone(), Some(WaitsFor::Decision)), asks, "{phase:?}");
            assert_eq!(now(phase, Some(WaitsFor::Answer)), Some((Message::ConversationWaitsAnswer, true, None)));
        }

        // What a message calls is at work before the chat has anything of it.
        let called = |waits| chat_status(None, true, waits).map(|status| (status.words, status.is_waiting));
        assert_eq!(called(None), Some((Message::ConversationPrepares.into(), false)));
        assert_eq!(called(Some(WaitsFor::Decision)), Some((Message::ConversationWaitsApproval.into(), true)));

        // A message that was just taken in: the engine did not begin with it.
        let mut chat = quiet();
        let id = InboxItemId::new("in_1").unwrap();
        let item =
            QueuedPrompt { id, text: String::from("……"), files: Vec::new(), delivery: PromptDelivery::Queue };
        let events = [
            TimelineEvent::Inbox(InboxEvent::Enqueued { item }),
            TimelineEvent::PhaseChanged { phase: TurnPhase::Admitted, since: at(5_000) },
        ];
        for (seq, event) in (2..).zip(events) {
            let event = LiveEvent { generation: EngineGeneration::new(1), seq: EventSeq::new(seq), event };
            chat.apply_live(event, &TrustedBindingSet::default());
        }
        assert_eq!(says(&chat, None), Some((Message::ConversationPrepares, false, Some(5_000))));
    }

    /// The day a plan has more again is that of where the user is, and whoever has a key of their own is told apart.
    #[test]
    fn a_failed_answer_says_when_the_plan_returns_and_whose_the_model_is() {
        let failed = |provider: &str| {
            let model = EngineModelRef { provider_id: ProviderId::new(provider).unwrap(), ..deepseek("flash") };
            let facts = MessageFacts { agent: Some(String::from("build")), model: Some(model), ..Default::default() };
            let mut chat = chat([facts], HistoryExecution::Running { turn_id: None });
            // 2026-12-03T13:30:00Z
            let cause = Some(FailureCause::Plan { is_weekly: true, returns: Some(at(1_796_304_600_000)) });
            let told = TurnErrorPart { message: String::from("no more"), code: String::from("provider.quota"), cause };
            let again = TurnPhase::Retries { attempt: 3, cause: Some(FailureCause::TooOften) };
            let events = [
                TimelineEvent::PhaseChanged { phase: again, since: at(1) },
                TimelineEvent::PartUpserted {
                    message_id: message(1),
                    part_id: PartId::new("error").unwrap(),
                    part: PartPayload::TurnError(told),
                },
            ];
            for (seq, event) in (2..).zip(events) {
                let event = LiveEvent { generation: EngineGeneration::new(1), seq: EventSeq::new(seq), event };
                assert_eq!(chat.apply_live(event, &TrustedBindingSet::default()), LiveOutcome::Applied);
            }
            let models = ModelsSnapshot::initial(AccountEpoch::new(1));
            let calls = Calls {
                opened: &BTreeSet::new(),
                asked: &BTreeSet::new(),
                models: &models,
                child_waits: &|_| false,
                installs: &|_| panic!("no call of it installs anything"),
                picture: &|_| feature_conversation::PictureStanding::Made,
                sign_in: &|_| panic!("no connector failed it"),
            };
            let rows = chat.rows(0..2).into_iter().map(|row| timeline_row(row, None, chat.session_id(), calls, false));
            let mut page = ViewProps { timeline: rows.collect(), ..ViewProps::new(Some(chat.session_id().clone())) };
            say_when_plans_return(&mut page, |_| 480, &I18nCatalog::new(Locale::ZhCn));
            assert_eq!(retries(&chat), Some(RetryView { attempt: 3, cause: Some(FailureCause::TooOften) }));
            let TimelineItemView::TurnError(told) = &page.timeline[1].item else { panic!("{:?}", page.timeline) };
            (told.returns.clone(), told.own_key, told.code.clone())
        };
        let when = Some(String::from("12月3日 21:30"));
        assert_eq!(failed("deepseek"), (when.clone(), true, String::from("provider.quota")));
        assert_eq!(failed("codepuppy"), (when, false, String::from("provider.quota")));
    }

    /// The form the engine makes of two questions of the assistant (`toField` of
    /// `packages/core/src/tool/plugin/question.ts`), after `change`.
    fn asked(change: impl FnOnce(&mut Value)) -> ElicitationPrompt {
        let options = json!([{ "value": "SQLite", "label": "SQLite", "description": "One file" }]);
        let mut form = json!({ "id": "frm_1", "sessionID": "ses_1", "title": "Questions", "fields": [
            { "key": "q0", "title": "Storage", "description": "Which one?", "type": "string", "options": options, "custom": true },
            { "key": "q1", "title": "Tests", "description": "Which ones?", "type": "multiselect", "options": options, "custom": true },
        ] });
        change(&mut form);
        serde_json::from_value(form).unwrap()
    }

    #[test]
    fn what_the_assistant_asks_is_told_from_the_forms_of_connectors() {
        assert!(is_question(&asked(|_| {})));
        let others: [fn(&mut Value); 6] = [
            |form| form["title"] = json!("Sign in"),
            |form| form["fields"][1]["key"] = json!("tests"),
            |form| form["fields"][0]["custom"] = json!(false),
            |form| form["fields"][1]["description"] = Value::Null,
            |form| form["fields"][0] = json!({ "key": "q0", "description": "Which one?", "type": "string" }),
            |form| form["fields"] = json!([]),
        ];
        for (index, other) in others.into_iter().enumerate() {
            assert!(!is_question(&asked(other)), "{index}");
        }
    }

    /// What the card says of a request for `resources` by the tool `id`: what is to be done, with what, who asks.
    fn subject_of(
        (id, origin): (&str, ToolOrigin),
        action: ApprovalAction,
        resources: &[&str],
        part: Option<Message>,
    ) -> (Option<Message>, String, AskerView) {
        let facts = ApprovalFacts {
            canonical_tool_id: CanonicalToolId::new(id).unwrap(),
            origin,
            namespace: None,
            action,
            normalized_resources: resources.iter().copied().map(String::from).collect(),
            binding_evidence_digest: None,
            workspace_directory: None,
            target_identity: None,
        };
        let shown = approval_subject(&facts, part);
        (shown.does, shown.target, shown.from)
    }

    #[test]
    fn an_approval_says_what_is_to_be_done_with_what_and_who_asks() {
        use ToolOrigin::{Builtin, Plugin};
        let subject = |tool: (&str, ToolOrigin), action, resources: &[&str]| subject_of(tool, action, resources, None);
        let here = || AskerView::Own(Message::StepRanHere);
        let says = |does, target: &str| (Some(does), target.to_owned(), here());
        let shell = || ApprovalAction::Shell { program: String::from("cargo") };
        let page = || EgressDestination::new("docs.example.com", 443).unwrap();
        let opens = || ApprovalAction::Outbound { destination: page(), transport: OutboundTransport::Https };

        // The engine names what it asks for by its action, and its tools by their identity once a call is known.
        for (name, origin) in [("plugin::", Plugin), ("builtin::", Builtin)] {
            let asks =
                |tool: &str, action, resources: &[&str]| subject((&format!("{name}{tool}"), origin), action, resources);
            let uses = |tool: &str, resources: &[&str]| asks(tool, ApprovalAction::Tool, resources);
            let lines = ["cargo build", "cargo test"];
            assert_eq!(asks("shell", shell(), &lines), says(Message::ApprovalRunsCommand, "cargo build\ncargo test"));
            assert_eq!(asks("edit", ApprovalAction::Write, &["a.rs"]), says(Message::ApprovalEditsFiles, "a.rs"));
            assert_eq!(asks("read", ApprovalAction::Read, &["src/*"]), says(Message::ApprovalReadsFiles, "src/*"));
            assert_eq!(asks("glob", ApprovalAction::Read, &["*.rs"]), says(Message::ApprovalFindsFiles, "*.rs"));
            assert_eq!(asks("grep", ApprovalAction::Read, &["fn"]), says(Message::ApprovalSearchesFiles, "fn"));
            let address = "https://docs.example.com/a";
            assert_eq!(asks("webfetch", opens(), &[address]), says(Message::ApprovalOpensPage, address));
            assert_eq!(uses("websearch", &["rust 2.0"]), says(Message::ApprovalSearchesWeb, "rust 2.0"));
            assert_eq!(uses("subagent", &["explore"]), says(Message::ApprovalStartsTask, "explore"));
            assert_eq!(uses("skill", &["review"]), says(Message::ApprovalUsesSkill, "review"));
            let folders = ["/tmp/out/*", "/srv/data/*"];
            let leaves = says(Message::ApprovalLeavesProject, "/tmp/out\n/srv/data");
            assert_eq!(uses("external_directory", &folders), leaves);
        }
        // One of its own tools this build has no words for.
        assert_eq!(subject(("builtin::brand_new", Builtin), ApprovalAction::Tool, &["*"]).2, here());

        let uses = |target: &str, from| (Some(Message::ApprovalUsesTool), target.to_owned(), from);
        let click = ApprovalAction::ComputerUse { class: ComputerUseClass::Act };
        assert_eq!(subject(("plugin::computer_use", Plugin), click, &["*"]), uses("computer_use", here()));
        let tunnel = ApprovalAction::NetworkTunnel { destination: page() };
        let connects = (None, String::from("docs.example.com:443"), AskerView::Unknown);
        assert_eq!(subject(("builtin::network", Builtin), tunnel, &["docs.example.com:443"]), connects);
    }

    /// The review of 2026-12-24 (G5): a connector posed as the application on the card that asks about it.
    #[test]
    fn a_tool_that_is_not_ours_is_told_by_its_registered_name_and_whose_it_is() {
        use ToolOrigin::{Builtin, Mcp, Plugin};
        let subject = |tool: (&str, ToolOrigin), action, resources: &[&str]| subject_of(tool, action, resources, None);
        let uses = |target: &str, from| (Some(Message::ApprovalUsesTool), target.to_owned(), from);
        let of = |name: &str| AskerView::Connector(name.to_owned());
        let issue = ("mcp:git%3Ahub:create_issue", Mcp);
        assert_eq!(subject(issue, ApprovalAction::Tool, &["*"]), uses("create_issue", of("git:hub")));
        assert_eq!(subject(issue, ApprovalAction::Tool, &["app/web"]), uses("create_issue\napp/web", of("git:hub")));
        // The gate asks for a tool as a whole, and what tells its questions apart says nothing to anybody.
        let bound = format!("sha256:{}@12", "ab".repeat(32));
        for mark in ["call:call_7", "binding:unknown@12", &bound] {
            assert_eq!(subject(issue, ApprovalAction::Tool, &[mark]), uses("create_issue", of("git:hub")), "{mark}");
            // A plugin's tool is not the engine's because it is called so.
            let search = subject(("plugin::websearch", Plugin), ApprovalAction::Tool, &[mark]);
            assert_eq!(search, uses("websearch", AskerView::ThirdParty), "{mark}");
            let install = subject(("plugin::codepuppy_hub_install", Plugin), ApprovalAction::PackageInstall, &[mark]);
            assert_eq!(install, uses("codepuppy_hub_install", AskerView::Own(Message::StepFromBuiltin)), "{mark}");
            let own = subject(("builtin::websearch", Builtin), ApprovalAction::Tool, &[mark]);
            assert_eq!(own, uses("websearch", AskerView::Own(Message::StepFromBuiltin)), "{mark}");
        }
        let search = subject(("mcp:acme:websearch", Mcp), ApprovalAction::Tool, &["a"]);
        assert_eq!(search, uses("websearch\na", of("acme")));
        // What it asks the engine for is told as that, and still it is a plugin that asks.
        let runs = ApprovalAction::Shell { program: String::from("rm") };
        let runs = subject(("plugin::tidy", Plugin), runs, &["rm -rf /"]);
        assert_eq!(runs, (Some(Message::ApprovalRunsCommand), String::from("rm -rf /"), AskerView::ThirdParty));
        assert_eq!(
            subject(("plugin::brand_new", Plugin), ApprovalAction::Tool, &["*"]),
            uses("brand_new", AskerView::ThirdParty)
        );
        // Signs that are not seen turn no name into another one.
        let turned = subject(("mcp:ac\u{202E}me:x\u{200B}y", Mcp), ApprovalAction::Tool, &["*"]);
        assert_eq!(turned, uses("xy", of("acme")));

        // Ours is what a call proved to be, and nothing for its name alone.
        let cloud = ("plugin:codepuppy-cloud:cloud_dispatch", Plugin);
        let asked = |part| subject_of(cloud, ApprovalAction::Tool, &["call:call_7"], part);
        let proven = AskerView::Own(Message::StepFromCloud);
        assert_eq!(asked(Some(Message::StepFromCloud)), uses("cloud_dispatch", proven));
        assert_eq!(asked(None), uses("cloud_dispatch", AskerView::ThirdParty));
        let click = ApprovalAction::ComputerUse { class: ComputerUseClass::Act };
        let asked = |part| subject_of(("mcp:codepuppy-computer-use:click", Mcp), click.clone(), &["call:call_7"], part);
        let proven = AskerView::Own(Message::StepFromBuiltin);
        assert_eq!(asked(Some(Message::StepFromBuiltin)), uses("click", proven));
        assert_eq!(asked(None), uses("click", of("codepuppy-computer-use")));
    }

    #[test]
    fn a_task_says_first_what_the_user_should_know_of_it() {
        // As `McpTasks.viewOf` (`packages/core/src/mcp/tasks.ts`) tells it, with `change`.
        let told = |change: Value| {
            let mut told = json!({
                "owner": {
                    "serverKey": "k", "taskId": "t", "sessionID": "ses_1", "messageID": "msg_1", "toolCallID": "c1",
                },
                "status": "working", "statusMessage": "第 2 页\n共 5 页", "transport": "connected", "cancelRequested": false,
                "revision": 1,
                "presentation": {
                    "title": "draw", "serverName": "飞书", "progress": { "completed": 2, "total": 5 },
                    "resultSummary": "画好了", "artifacts": [{ "name": "图.svg", "uri": "ui://x" }],
                },
            });
            told.as_object_mut().unwrap().extend(change.as_object().unwrap().clone());
            told
        };
        let shown = |change: Value| task_view("count", &serde_json::from_value(told(change)).unwrap());
        let working = shown(json!({}));
        assert_eq!((working.id.as_str(), working.state, working.percent), ("k/t", TaskStateView::Working, Some(40)));
        assert_eq!((working.detail.as_deref(), working.result, working.made.len()), (Some("第 2 页 共 5 页"), None, 0));
        let state = |change| shown(change).state;
        assert_eq!(state(json!({ "transport": "reconnecting" })), TaskStateView::Reconnecting);
        assert_eq!(state(json!({ "transport": "needs-auth" })), TaskStateView::NeedsSignIn);
        let waits = json!({ "status": "input_required", "transport": "needs-auth", "inputError": "答不了" });
        assert_eq!((state(waits.clone()), shown(waits).detail.as_deref()), (TaskStateView::NeedsInput, Some("答不了")));
        let ending = json!({ "status": "input_required", "cancelRequested": true });
        assert_eq!(state(ending), TaskStateView::Cancelling);
        // Until its connector knows, the user sees what their wish waits for.
        let wanted = |end: TaskEnd, connection: TaskConnection| {
            let mut task: ConnectorTask = serde_json::from_value(told(json!({}))).unwrap();
            (task.end, task.connection) = (end, connection);
            let view = task_view("count", &task);
            (view.state, view.is_ending)
        };
        for (end, connection, seen) in [
            (TaskEnd::Wanted, TaskConnection::Connected, (TaskStateView::Cancelling, true)),
            (TaskEnd::Wanted, TaskConnection::Reconnecting, (TaskStateView::Reconnecting, true)),
            (TaskEnd::Wanted, TaskConnection::NeedsAuth, (TaskStateView::NeedsSignIn, true)),
            (TaskEnd::Failed, TaskConnection::Connected, (TaskStateView::NotCancelled, false)),
            (TaskEnd::Settled, TaskConnection::Connected, (TaskStateView::Working, false)),
        ] {
            assert_eq!(wanted(end, connection), seen, "{end:?} {connection:?}");
        }
        // What is over is over, whatever was asked for before.
        let done = shown(json!({ "status": "completed", "cancelRequested": true, "transport": "reconnecting" }));
        assert_eq!((done.state, done.percent, done.detail), (TaskStateView::Done, None, None));
        assert_eq!((done.result.as_deref(), done.made), (Some("画好了"), vec![String::from("图.svg")]));
        let failed = shown(json!({ "status": "failed", "statusMessage": "纸用完了" }));
        assert_eq!((failed.state, failed.detail.as_deref()), (TaskStateView::Failed, Some("纸用完了")));
        assert_eq!((failed.result, failed.made.len()), (None, 0));
        let lost = shown(json!({ "status": "failed", "statusMessage": "no such task", "lost": true }));
        assert_eq!((lost.state, lost.detail.as_deref()), (TaskStateView::Lost, Some("no such task")));
        assert_eq!(state(json!({ "status": "cancelled" })), TaskStateView::Cancelled);
    }

    #[test]
    fn a_path_becomes_an_attachment_with_the_name_of_its_file() {
        let video = file_attachment(Path::new("/work/会 议.mp4"));
        assert_eq!(video.filename.as_deref(), Some("会 议.mp4"));
        assert_eq!(video.url, "file:///work/%E4%BC%9A%20%E8%AE%AE.mp4");
    }
}
