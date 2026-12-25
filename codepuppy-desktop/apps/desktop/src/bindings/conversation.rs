//! Conversation page binding: the session projection as the conversation page shows it. Of the history it
//! takes the rows in view, which the page names and the row index of the session finds. It decides
//! nothing; the approval card it shows is the approval desk's.

use std::collections::BTreeSet;
use std::path::Path;

use codepuppy_contracts::entities::{CanonicalDirectory, PartId, SessionId, ToolOrigin};
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_contracts::session::{ElicitationField, ElicitationFieldKind, ElicitationOwner};
use codepuppy_permissions::can_remember;
use codepuppy_permissions::fingerprint::classify_risk;
use codepuppy_session::SubmissionState as SessionSubmission;
use codepuppy_session::composer::{AGENTS_COMMAND, Offer, OfferGroup, OfferSection};
use codepuppy_session::record::{ChatFigures, ContextGroups, ContextSource, ContextUsage, SourceKind};
use codepuppy_session::timeline::{ExecutionStatus, MessageRole, PartContent, SessionTimeline, TimelineRow};
use codepuppy_session::tool_display::{ToolCallStatus, ToolDisplaySnapshotV1, ToolProvenance};
use codepuppy_session::{
    AttachmentRef, DraftKey, Elicitation, ElicitationState, Helper, ScrollAnchor, Snapshot as SessionSnapshot,
    TranscriptPrefetchState, ViewportKey,
};
use codepuppy_ui::{I18nCatalog, Message};
use feature_conversation::{
    AttachmentChipView, ChatView, CheckpointView, ChipStatus, ContextDetailView, ContextView, ElicitationControl,
    ElicitationFieldView, ElicitationStatus, ElicitationView, ExecutionView, HelperView, InlineApprovalView,
    OfferGroupView, OfferLineView, OffersView, ParentView, ProvenanceView, QueuedPromptView, SubmissionState,
    TimelineAnchor, TimelineItemView, TimelineScroll, ToolCardView, ToolStatusView, ViewProps,
};

use crate::application::approval_desk::PendingApproval;

const fn provenance(provenance: ToolProvenance) -> ProvenanceView {
    match provenance {
        ToolProvenance::CodepuppyCloud => ProvenanceView::CodepuppyCloud,
        ToolProvenance::Builtin => ProvenanceView::Builtin,
        ToolProvenance::Connector => ProvenanceView::Connector,
        ToolProvenance::ThirdParty => ProvenanceView::ThirdParty,
    }
}

const fn tool_status(status: ToolCallStatus) -> ToolStatusView {
    match status {
        ToolCallStatus::Pending | ToolCallStatus::Running => ToolStatusView::Running,
        ToolCallStatus::Completed => ToolStatusView::Done,
        ToolCallStatus::Error => ToolStatusView::Error,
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

/// The `file://` address of an absolute path: `/work/图 1.png` is `file:///work/%E5%9B%BE%201.png`,
/// `C:\work\a.png` is `file:///C:/work/a.png` and `\\server\share\a.png` is
/// `file://server/share/a.png`.
fn file_url(path: &str) -> String {
    let plain = if path.starts_with('/') { path.to_owned() } else { path.replace('\\', "/") };
    let lead = match plain.as_str() {
        share if share.starts_with("//") => "file:",
        rooted if rooted.starts_with('/') => "file://",
        _ => "file:///",
    };
    let mut url = String::from(lead);
    for byte in plain.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~/:".contains(&byte) {
            url.push(char::from(byte));
        } else {
            url.push_str(&format!("%{byte:02X}"));
        }
    }
    url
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

/// The address of the file at `path` of `folder`.
pub fn address_in(folder: &CanonicalDirectory, path: &str) -> String {
    file_url(&Path::new(folder.as_str()).join(path).to_string_lossy())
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
            let known = match command.name.as_str() {
                "init" => Some(Message::ComposerInit),
                "review" => Some(Message::ComposerReview),
                "skill-creator" => Some(Message::ComposerSkillCreator),
                "agent-creator" => Some(Message::ComposerAgentCreator),
                "customize-codepuppy" => Some(Message::ComposerCustomize),
                "integrate-project" => Some(Message::ComposerIntegrate),
                "codepuppy-workspace" => Some(Message::ComposerWorkspace),
                _ => None,
            };
            let own = || command.description.clone().unwrap_or_default();
            (format!("/{}", command.name), known.map_or_else(own, |known| catalog.text(known).to_owned()))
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
        OfferLineView { name, detail, enabled: offer.is_enabled() }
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
    OffersView { groups: groups.iter().map(group).collect(), marked }
}

/// Whether a tool's cards fold: those of commands and of file edits do.
fn folds(tool: &ToolDisplaySnapshotV1) -> bool {
    let foldable = ["shell", "bash", "edit", "write", "patch", "apply_patch", "multiedit"];
    let name = tool.canonical_id.as_str().rsplit(':').next();
    tool.origin == ToolOrigin::Builtin && name.is_some_and(|name| foldable.contains(&name))
}

/// What a page shows of `row`, which the turn that runs still writes if `is_writing`. A card that folds is open
/// in a window that is among those that `opened` it.
fn timeline_item(row: TimelineRow<'_>, opened: &BTreeSet<PartId>, is_writing: bool) -> TimelineItemView {
    match &row.part.content {
        PartContent::Text(text) => match row.message.role {
            MessageRole::User => {
                TimelineItemView::UserText { message: row.message.id.clone(), text: text.text.clone() }
            }
            MessageRole::Assistant => {
                TimelineItemView::AssistantText { text: text.text.clone(), is_streaming: is_writing }
            }
        },
        PartContent::Reasoning(reasoning) => TimelineItemView::Reasoning { summary: reasoning.summary.clone() },
        PartContent::ToolCall(call) => TimelineItemView::ToolCard(ToolCardView {
            part: row.part.id.clone(),
            title: call.display.title.clone(),
            summary: (!call.display.is_metadata_only() && !call.display.summary.is_empty())
                .then(|| call.display.summary.clone()),
            provenance: provenance(call.display.provenance()),
            risk: call.display.risk,
            status: tool_status(call.display.status),
            expanded: folds(&call.display).then(|| opened.contains(&row.part.id)),
        }),
        PartContent::Attachment(attachment) => TimelineItemView::Attachment(AttachmentChipView {
            name: attachment.filename.clone().unwrap_or_else(|| attachment.url.clone()),
            status: ChipStatus::Plain,
        }),
        PartContent::ArtifactReceipt(receipt) => {
            TimelineItemView::Artifact { label: receipt.label.clone(), preview: receipt.preview.clone() }
        }
        PartContent::CompactionSummary(summary) => {
            TimelineItemView::CompactionSummary { summary: summary.summary.clone() }
        }
        PartContent::TurnError(error) => TimelineItemView::TurnError { message: error.message.clone() },
    }
}

/// Puts the rows `viewport` has in view on `page`, where its window scrolled to in the chat. `opened` are the
/// tool cards it opened.
pub fn show_rows(page: &mut ViewProps, session: &SessionSnapshot, viewport: &ViewportKey, opened: &BTreeSet<PartId>) {
    let Some(timeline) = session.timeline(&viewport.session) else { return };
    let first = timeline.first_row(&session.scroll_anchor(viewport));
    page.anchor = first.map_or(TimelineAnchor::FollowTail, |item| TimelineAnchor::Pinned { item });
    page.total_rows = timeline.row_count();
    let in_view = feature_conversation::viewport(page.total_rows, page.anchor);
    let rows = timeline.rows(in_view.clone());
    let running = match timeline.status() {
        ExecutionStatus::Running { turn_id } => Some(turn_id),
        _ => None,
    };
    let last = page.total_rows.checked_sub(1);
    let shown = in_view.zip(rows).map(|(place, row)| {
        // A turn writes at the end. Before its first word the last row is one of the turn before.
        let is_writing = Some(place) == last && running == Some(&row.message.turn_id);
        timeline_item(row, opened, is_writing)
    });
    page.timeline = shown.collect();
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
        ElicitationFieldKind::Text { .. } | ElicitationFieldKind::Number { .. } => {
            ElicitationControl::Typed { text: typed() }
        }
        ElicitationFieldKind::Boolean { .. } => ElicitationControl::Switch { on: asked.is_on(&field.key) },
        ElicitationFieldKind::SingleSelect { options, allow_custom, .. }
        | ElicitationFieldKind::MultiSelect { options, allow_custom, .. } => ElicitationControl::Options {
            options: options
                .iter()
                .map(|option| {
                    let label = match &option.description {
                        Some(description) => format!("{}：{description}", option.label),
                        None => option.label.clone(),
                    };
                    (label, asked.is_picked(&field.key, &option.value))
                })
                .collect(),
            own: allow_custom.then(typed),
        },
        ElicitationFieldKind::External { url } => ElicitationControl::Page { url: url.clone() },
        ElicitationFieldKind::Unsupported => return None,
    })
}

fn elicitation(asked: &Elicitation) -> ElicitationView {
    let fields = asked.active().into_iter().filter_map(|(index, field)| {
        Some(ElicitationFieldView {
            index,
            title: field.title.clone().unwrap_or_else(|| field.key.clone()),
            help: field.description.clone(),
            required: field.required,
            control: elicitation_control(asked, field)?,
        })
    });
    ElicitationView {
        title: asked.prompt.title.clone(),
        source: None,
        fields: fields.collect(),
        complete: asked.answer().is_some(),
        status: match asked.state {
            ElicitationState::Waiting => ElicitationStatus::Open { refused: false },
            ElicitationState::Refused => ElicitationStatus::Open { refused: true },
            ElicitationState::Settling => ElicitationStatus::Settling,
            ElicitationState::TimedOut => ElicitationStatus::TimedOut,
        },
    }
}

/// The conversation page of the chat `key` composes in, without the rows of its history ([`show_rows`]).
pub fn props(
    session: &SessionSnapshot,
    key: Option<&DraftKey>,
    approval: Option<&PendingApproval>,
    preedit: Option<String>,
) -> ViewProps {
    let id = key.and_then(|key| key.session.clone());
    let mut props = ViewProps::new(id.clone());
    props.preedit = preedit;
    props.tier = key.map_or(Some(PermissionTier::default()), |key| session.tier(key));
    props.elicitation = session.elicitation_in(id.as_ref()).map(elicitation);
    if let Some(key) = key
        && let Some(draft) = session.drafts.get(key)
    {
        props.draft = draft.text.clone();
        props.attachments = draft
            .attachments
            .iter()
            .map(|attachment| AttachmentChipView {
                name: attachment.filename.clone().unwrap_or_else(|| attachment.url.clone()),
                status: if session.media.is_reading(key, &attachment.url) {
                    ChipStatus::Reading
                } else {
                    chip_status(session.media.held_by(key, &attachment.url).map(|(_, entry)| &entry.state))
                },
            })
            .collect();
    }
    props.submission = match key.and_then(|key| session.latest_submission(key)).map(|record| record.state) {
        Some(SessionSubmission::Sending) => SubmissionState::Sending,
        Some(SessionSubmission::Unconfirmed { .. }) => SubmissionState::Reconciling,
        Some(SessionSubmission::Rejected { .. }) => SubmissionState::Refused,
        None => SubmissionState::Idle,
    };
    if let Some(timeline) = id.as_ref().and_then(|id| session.timeline(id)) {
        props.execution = match timeline.status() {
            ExecutionStatus::Idle => ExecutionView::Idle,
            ExecutionStatus::Running { .. } => ExecutionView::Running,
            ExecutionStatus::Stopping => ExecutionView::Stopping,
            ExecutionStatus::Disconnected { pending_reconcile } => {
                ExecutionView::Disconnected { pending_reconcile: *pending_reconcile }
            }
        };
        props.checkpoint =
            timeline.checkpoint().map(|_| CheckpointView { discards: timeline.discards(), detail: None });
        props.moving = session.moving.contains_key(timeline.session_id());
        props.queued = timeline
            .dock()
            .queue()
            .iter()
            .map(|queued| QueuedPromptView {
                id: queued.id.clone(),
                text: queued.text.clone(),
                delivery: queued.delivery,
            })
            .collect();
    }
    // What a message calls is at work before the engine says anything of a turn. What was written since goes out
    // after it.
    if let Some(key) = key
        && let Some(call) = session.session_of(key).and_then(|id| session.call_in(&id))
    {
        if !matches!(props.execution, ExecutionView::Running | ExecutionView::Stopping) {
            props.execution = if call.is_stopped { ExecutionView::Stopping } else { ExecutionView::Running };
        }
        let is_shown = session.drafts.get(key).is_none_or(|draft| *draft == call.confirmed);
        if props.submission == SubmissionState::Sending && !is_shown {
            props.submission = SubmissionState::Idle;
        }
    }
    props.approval = approval.map(|pending| InlineApprovalView {
        title: pending.title.clone(),
        scope_detail: pending
            .facts
            .workspace_directory
            .as_ref()
            .map_or_else(String::new, |directory| directory.as_str().to_owned()),
        source: None,
        risk: classify_risk(&pending.facts),
        // "Always" is offered only where it can be remembered without widening it.
        allow_always: can_remember(&pending.facts),
    });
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

/// The subagents at work for the chat of `props`, and on the card of what one of them asks for whose it is.
/// `approval` is the request the page shows.
pub fn show_helpers(
    props: &mut ViewProps,
    session: &SessionSnapshot,
    approval: Option<&PendingApproval>,
    catalog: &I18nCatalog,
) {
    let Some(chat) = props.session.clone() else { return };
    let source = |asked: &SessionId| {
        let helper = session.helper(asked).filter(|_| *asked != chat);
        helper.map(|helper| helper_name(helper, catalog))
    };
    if let (Some(card), Some(asked)) = (props.approval.as_mut(), approval) {
        card.source = source(&asked.session);
    }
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

/// How full the context is, and with what while that `is_open`. `own_rule` names the rules that are this
/// application's by their files.
pub fn context_view(
    usage: &ContextUsage,
    is_open: bool,
    own_rule: fn(&str) -> Option<Message>,
    catalog: &I18nCatalog,
) -> ContextView {
    let named = |(name, amount): (Message, u64)| (catalog.text(name).to_owned(), catalog.amount(amount));
    let source = |source: &ContextSource| {
        let (name, kind) = match (source.kind, source.name.as_str()) {
            (SourceKind::Rule, name) => (own_rule(name).map_or(name, |own| catalog.text(own)), Message::ContextRule),
            (SourceKind::Skill, name) => (name, Message::ContextSkill),
            (SourceKind::Connector, name) => (name, Message::ContextConnector),
            (SourceKind::Memory, _) => (catalog.text(Message::ContextMemory), Message::ContextMemory),
        };
        let kind = catalog.text(kind).to_owned();
        let amount = source.tokens.map(|tokens| catalog.amount(tokens));
        (name.to_owned(), amount.map_or(kind.clone(), |amount| format!("{kind}  {amount}")))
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
            groups: groups.into_iter().chain(left).map(named).collect(),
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
    use super::*;

    #[test]
    fn a_path_becomes_the_file_url_the_engine_reads() {
        for (path, url) in [
            ("/work/图 1.png", "file:///work/%E5%9B%BE%201.png"),
            ("/work/a%20b\\c?#.txt", "file:///work/a%2520b%5Cc%3F%23.txt"),
            (r"C:\work\a b.mp4", "file:///C:/work/a%20b.mp4"),
            (r"\\server\share\a.png", "file://server/share/a.png"),
        ] {
            assert_eq!(file_url(path), url, "{path}");
        }
        let video = file_attachment(Path::new("/work/会议.mp4"));
        assert_eq!(video.filename.as_deref(), Some("会议.mp4"));
    }
}
