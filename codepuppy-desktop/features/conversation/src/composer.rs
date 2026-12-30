//! The composer: what is typed, what goes with it, who answers it with which permissions, where, and the button
//! that sends it. The first page and a chat have the same one; on the first page what it opens goes under it.

use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_contracts::session::PromptDelivery;
use codepuppy_ui::components::{
    AlertDialog, ChoiceEntry, ChoiceMark, ChoiceMenu, ChoiceRow, ComposerChip, ComposerFold, ComposerIcon,
    ComposerNotice, ComposerPanel, ComposerSurface, ComposerTray, Menu, MenuItem, NoticeLook, OfferGroup, OfferIcon,
    OfferList, OfferRow, PanelSide, Place, QueuedInput, QueuedInputsBar, SendButton, SendState, Stack, Text, TextSize,
    TierLook, offer_row_key,
};
use codepuppy_ui::{ChoiceLabel, Command, I18nCatalog, IconName, Message, Node, nodes};

use crate::{
    ADD, ADD_ROWS, CHOOSE_FILES_COMMAND, CHOOSE_FOLDER_COMMAND, CLEAR_QUEUE_COMMAND, COMPOSER, ExecutionView, FOLDER,
    FOLDERS, HELD, HELD_SIGN_IN, HistoryView, NAME_FILES, NAME_FILES_COMMAND, NO_OS_SANDBOX, OFFERS, OUT_OF_REACH,
    OffersView, PLAN, PLAN_COMMAND, PLUGINS, PLUGINS_COMMAND, QUEUE, QueuedPromptView, READ_AGAIN, READ_AGAIN_COMMAND,
    RECONCILING, REJECTED, RESTART_ENGINE, RESTART_ENGINE_COMMAND, SEND, STOP, SubmissionState, TIER_ASK, TIER_BUTTON,
    TIER_COMMAND, TIERS, ViewProps, attachments, comments, models, record,
};

/// Says that the chat goes on by itself as soon as the engine answers.
const SYNCING: &str = "conversation/syncing";
/// Says that there is no list of the platform, with what asks for it again.
const NO_PLATFORM: &str = "conversation/no-platform";
const NO_PLATFORM_AGAIN: &str = "conversation/no-platform-again";
/// The place of the tier that asks nothing any more in [`PermissionTier::ALL`].
const ALL_ALLOWED: usize = PermissionTier::ALL.len() - 1;

pub(crate) const fn look(tier: PermissionTier) -> TierLook {
    match tier {
        PermissionTier::ReadOnly => TierLook::ReadOnly,
        PermissionTier::Ask => TierLook::Ask,
        PermissionTier::Auto => TierLook::Auto,
        PermissionTier::FullUnsandboxed => TierLook::Unsandboxed,
    }
}

/// What a tier is called on its control.
pub(crate) const fn name(tier: PermissionTier) -> Message {
    match tier {
        PermissionTier::FullUnsandboxed => Message::ComposerTierUnsandboxed,
        tier => Message::permission_tier(tier),
    }
}

/// What it is called where it is chosen, which says more where something confines it.
const fn choice_name(tier: PermissionTier, is_confined: bool) -> Message {
    match tier {
        PermissionTier::Auto if is_confined => Message::ComposerTierAuto,
        tier => name(tier),
    }
}

/// The tiers as entries of a menu, in the order of [`PermissionTier::ALL`]. The one that asks nothing any more
/// asks itself first, unless it holds.
fn tiers(props: &ViewProps) -> impl Iterator<Item = (PermissionTier, Message, bool)> + '_ {
    PermissionTier::ALL.into_iter().map(|tier| {
        let asks = tier == PermissionTier::FullUnsandboxed && props.tier != Some(tier);
        (tier, choice_name(tier, props.os_sandbox), asks)
    })
}

fn tier(props: &ViewProps, is_first: bool) -> Option<Node> {
    let chosen = props.tier?;
    let chip = ComposerChip::tier(TIER_BUTTON, look(chosen), name(chosen)).arrow();
    let panel = ComposerPanel::new(chip.tip(Message::PermissionTierLabel), COMPOSER).wide(300).under(is_first);
    let panel = panel.open(props.choosing_tier, TIER_COMMAND);
    let title = ChoiceEntry::Title(Message::PermissionTierLabel.into(), None);
    let rows = tiers(props).map(|(tier, words, asks)| {
        let row = ChoiceRow::new(words).mark(look(tier)).detail(Message::permission_tier_hint(tier));
        // The panel is the page's: the press closes it, and the question behind it sends the tier.
        if asks { row.asks(TIER_ASK).press(TIER_COMMAND) } else { row }.into()
    });
    let held = PermissionTier::ALL.iter().position(|tier| *tier == chosen);
    let menu = ChoiceMenu::new(TIERS, Message::PermissionTierLabel, std::iter::once(title).chain(rows), held);
    let warning = Text::new(NO_OS_SANDBOX, Message::PermissionNoOsSandbox).size(TextSize::Caption).muted();
    let warning = Stack::column(format!("{NO_OS_SANDBOX}-place")).padding([4, 10, 8, 10]).child(warning).into();
    let foot = (!props.os_sandbox).then_some(warning).into_iter().collect();
    Some(panel.children(nodes![menu.in_panel(TIER_BUTTON)]).foot(foot).into())
}

/// The question before everything is allowed.
fn tier_ask() -> Node {
    AlertDialog::new(TIER_ASK, Message::ComposerTierAsk, Message::ComposerTierAskBody)
        .confirm(Message::ComposerTierUnsandboxed, (TIERS, ALL_ALLOWED))
        .danger()
        .asked()
        .into()
}

/// The mode that is on. While the tier does not let it, it stands back and says so.
fn plan(props: &ViewProps, catalog: &I18nCatalog) -> Option<Node> {
    let on = catalog.text(Message::ComposerPlanOn);
    let tip = match &props.plan.locked {
        Some(why) => format!("{why} · {on}"),
        None => on.to_owned(),
    };
    let chip = ComposerChip::new(PLAN, Message::ComposerPlanChip).mode().tip(tip).press(PLAN_COMMAND);
    props.plan.is_on.then(|| chip.muted(props.plan.locked.is_some()).into())
}

/// What the plus offers.
fn add(props: &ViewProps, is_first: bool) -> Node {
    let files = ChoiceRow::action(Message::ConversationAttach, CHOOSE_FILES_COMMAND).mark(OfferIcon::Attach);
    let (does, note) = if props.plan.is_on {
        (Message::ComposerPlanOff, Message::ComposerPlanOffDetail)
    } else {
        (Message::ComposerPlan, Message::ComposerPlanDetail)
    };
    let plans = ChoiceRow::action(does, PLAN_COMMAND).mark(OfferIcon::Mode);
    let plans = match &props.plan.locked {
        Some(why) if !props.plan.is_on => plans.note(why.clone()).enabled(false),
        _ => plans.note(note),
    };
    let rows = [files.note(Message::ComposerAttachDetail), plans];
    let chip = ComposerChip::icon_only(ADD, ComposerIcon::Add, Message::ComposerAssemble);
    let panel = ComposerPanel::new(chip, COMPOSER).side(PanelSide::First).wide(340).under(is_first).marks_first();
    panel.children(nodes![ChoiceMenu::new(ADD_ROWS, Message::ComposerGroupAdd, rows, None)]).into()
}

/// What there is no room for in a narrow composer: the tier, the mode and how much the model thinks.
fn more(props: &ViewProps, catalog: &I18nCatalog) -> Node {
    let item = |words: MenuItem, is_on: bool| words.icon(if is_on { IconName::CircleCheck } else { IconName::Circle });
    let effort = match models::effort_words(&props.models) {
        ChoiceLabel::Text(words) => words,
        ChoiceLabel::Message(key) => catalog.text_or_key(key).to_owned(),
    };
    let plan = &props.plan;
    let plan_words = if plan.is_on { Message::ComposerPlanChip } else { Message::ComposerPlanNone };
    let now = catalog.filled(Message::ComposerMoreNow, props.tier.map_or("—", |tier| catalog.text(name(tier))));
    let now = now.replacen("{}", catalog.text(plan_words), 1);
    let now = now.replacen("{}", &effort, 1);
    let chip = ComposerChip::new("conversation/more", Message::ComposerMore).icon(ComposerIcon::More).name(now);
    let mut menu = Menu::new(chip).place(Place::BottomStart);
    if let Some(chosen) = props.tier {
        menu = menu.label(Message::PermissionTierLabel);
        for (index, (tier, words, asks)) in tiers(props).enumerate() {
            let entry = item(MenuItem::new(words), tier == chosen);
            menu = menu.item(if asks { entry.asks(TIER_ASK) } else { entry.press((TIERS, index)) });
        }
        menu = menu.separator();
    }
    let off = item(MenuItem::new(Message::ComposerPlanNone), !plan.is_on);
    let on = item(MenuItem::new(Message::ComposerPlanChip), plan.is_on).blocked(plan.locked.clone());
    menu = menu
        .label(Message::ComposerPlan)
        .item(if plan.is_on { off.press(PLAN_COMMAND) } else { off })
        .item(if plan.is_on { on } else { on.press(PLAN_COMMAND) })
        .separator()
        .label(Message::ComposerEffort);
    let missing = models::no_effort(&props.models);
    let default = MenuItem::new(Message::ComposerDefault);
    let levels = props.models.efforts.iter().map(|level| MenuItem::new(level.as_str().to_owned()));
    let held = props.models.effort.as_ref();
    let held = held.and_then(|held| props.models.efforts.iter().position(|level| level == held)).map_or(0, |at| at + 1);
    for (index, entry) in std::iter::once(default).chain(levels).enumerate() {
        menu = menu.item(item(entry, index == held).blocked(missing).press((models::EFFORTS, index)));
    }
    menu.into()
}

/// Where the message goes, and files and extensions for it.
fn tray(props: &ViewProps, is_first: bool) -> ComposerTray {
    let name = match (&props.folder, props.folder_name.is_empty()) {
        (_, false) => props.folder_name.clone().into(),
        (_, true) => ChoiceLabel::from(Message::ComposerFolderChoose),
    };
    let chip = ComposerChip::new(FOLDER, name).icon(ComposerIcon::Folder).in_tray();
    // A chat stays in its folder.
    let folder: Node = if is_first {
        let title = ChoiceEntry::Title(Message::ComposerFolderTitle.into(), None);
        let rows = props.folders.iter().map(|entry| {
            let row = ChoiceRow::new(entry.name.clone()).mark(ChoiceMark::Letter(entry.name.clone()));
            row.aside(entry.is_default.then_some(Message::ComposerFolderDefault)).into()
        });
        let open = ChoiceRow::action(Message::ComposerFolderOpen, CHOOSE_FOLDER_COMMAND).mark(ComposerIcon::Add);
        let entries = std::iter::once(title).chain(rows).chain([ChoiceEntry::Separator, open.into()]);
        let chosen = props.folders.iter().position(|entry| Some(&entry.folder) == props.folder.as_ref());
        let menu = ChoiceMenu::new(FOLDERS, Message::ComposerFolderTitle, entries, chosen);
        ComposerPanel::new(chip.arrow(), COMPOSER).beside_trigger().under(true).children(nodes![menu]).into()
    } else {
        chip.into()
    };
    let files = ComposerChip::new(NAME_FILES, Message::ComposerGroupFiles).icon(ComposerIcon::File);
    let plugins = ComposerChip::new(PLUGINS, Message::ComposerPlugins).icon(ComposerIcon::Plugins);
    let children = nodes![folder, files.in_tray().press(NAME_FILES_COMMAND), plugins.in_tray().press(PLUGINS_COMMAND),];
    ComposerTray::new("conversation/tray", children)
}

/// The line while something waits for the engine: `words`. One that is late is named, with how long it has been waited
/// for and what comes `then`, and at last with the way to another one. There is nothing to try again: the page goes on by
/// itself as soon as one answers.
fn waits_for_engine(props: &ViewProps, key: &'static str, words: Message, then: Option<Message>) -> ComposerNotice {
    let Some(late) = props.late else { return ComposerNotice::new(key, words).busy() };
    let what = if late.is_another { Message::ComposerEngineRestarting } else { Message::ComposerEngineSilent };
    let notice = ComposerNotice::new(key, what).busy().since(Some(late.since)).detail(then);
    if late.is_stuck {
        notice.action(RESTART_ENGINE, Message::ComposerEngineRestart, RESTART_ENGINE_COMMAND)
    } else {
        notice
    }
}

/// What became of the last message, when that is not simply that it was sent.
fn notice(props: &ViewProps) -> Option<ComposerNotice> {
    Some(match props.submission {
        // Nothing goes on with it by itself.
        SubmissionState::Reconciling => ComposerNotice::new(RECONCILING, Message::ConversationReconciling).action(
            "conversation/reconcile",
            Message::ConversationReconcileNow,
            Command::ConversationReconcile,
        ),
        SubmissionState::Refused => {
            ComposerNotice::new(REJECTED, Message::ConversationRejected).look(NoticeLook::Failed)
        }
        SubmissionState::TurnStays => {
            ComposerNotice::new(REJECTED, Message::ConversationTurnStays).look(NoticeLook::Failed)
        }
        SubmissionState::Held => {
            waits_for_engine(props, HELD, Message::ConversationHeld, Some(Message::ConversationHeldUntilReady))
        }
        SubmissionState::Follows => {
            waits_for_engine(props, HELD, Message::ConversationFollows, Some(Message::ConversationFollows))
        }
        SubmissionState::FollowsExtensions => {
            let words = Message::ConversationFollowsExtensions;
            waits_for_engine(props, HELD, words, Some(words))
        }
        SubmissionState::AwaitsAccount => ComposerNotice::new(HELD, Message::ModelsPurseUnread)
            .detail(Message::ConversationHeldUntilReady)
            .action(HELD_SIGN_IN, Message::AccountSignInShort, Command::AccountSignIn),
        SubmissionState::AwaitsDisk => {
            ComposerNotice::new(HELD, Message::CommonSaveFailed).detail(Message::ConversationHeldUntilReady)
        }
        // Of one that rests the message itself says that it waits.
        SubmissionState::Idle | SubmissionState::Sending | SubmissionState::Rests => match props.execution {
            ExecutionView::Disconnected { pending_reconcile: true } => {
                waits_for_engine(props, SYNCING, Message::CommonLoading, None)
            }
            ExecutionView::Disconnected { pending_reconcile: false } => {
                let gone = ComposerNotice::new(OUT_OF_REACH, Message::ConversationOutOfReach).look(NoticeLook::Failed);
                gone.action(READ_AGAIN, Message::ShellRetry, READ_AGAIN_COMMAND)
            }
            // The page says itself that it reads the chat.
            _ if props.history == HistoryView::Reading && props.late.is_some() => {
                waits_for_engine(props, SYNCING, Message::ConversationReading, None)
            }
            ExecutionView::CutOff | ExecutionView::Idle | ExecutionView::Running | ExecutionView::Stopping => {
                return props.models.without_platform.map(without_platform);
            }
        },
    })
}

/// The line under all the others: there is no list of the platform, because of `why`. Whatever is written goes out all
/// the same, with the models there are.
fn without_platform(why: Message) -> ComposerNotice {
    let notice = ComposerNotice::new(NO_PLATFORM, Message::ProvidersPlatformFailed).detail(why);
    notice.action(NO_PLATFORM_AGAIN, Message::CommonRetry, models::READ_LISTS_COMMAND)
}

/// The round button: it sends, and while an answer is written it ends that. While only subagents work it ends them, and
/// while a message rests it takes that back, unless there is something to send.
fn send(props: &ViewProps) -> SendButton {
    let stops = |state, words| SendButton::new(STOP, words, state).press(Command::ConversationStop);
    match (props.execution, props.submission) {
        (ExecutionView::Stopping, _) => stops(SendState::Stopping, Message::ComposerStopping),
        _ if props.can_stop() && (props.running() || props.waits() || !props.can_send()) => {
            stops(SendState::Running, Message::ComposerStop)
        }
        _ => {
            let state = if props.can_send() { SendState::Ready } else { SendState::Empty };
            let send = SendButton::new(SEND, Command::ConversationSend.label(), state);
            send.press(Command::ConversationSend)
        }
    }
}

/// What the row of a message that waits says: its words, and of one without any what it takes along.
fn queued_words(queued: &QueuedPromptView, catalog: &I18nCatalog) -> String {
    let name = |name: &String| match name.trim() {
        "" => catalog.text(Message::ConversationAttachment).to_owned(),
        name => name.to_owned(),
    };
    match (queued.text.trim(), queued.comments) {
        ("", 0) => queued.files.iter().map(name).collect::<Vec<_>>().join(catalog.text(Message::CommonListSeparator)),
        ("", comments) => catalog.filled(Message::ConversationComments, &comments.to_string()),
        _ => queued.text.clone(),
    }
}

/// The messages that wait. A row sends its place three times over: to go out at once, whatever the chat does now and
/// again after a press that failed, one more to go on writing it, and two more to be taken away.
fn queue(props: &ViewProps, catalog: &I18nCatalog) -> Option<Node> {
    let rows = props.queued.iter().enumerate().map(|(index, queued)| {
        let mut notes = Vec::new();
        if queued.is_on_its_way {
            notes.push(catalog.text(Message::ConversationWaitsToGo).to_owned());
        }
        if queued.is_unsent {
            notes.push(catalog.text(Message::ConversationNotSent).to_owned());
        }
        if queued.comments > 0 && !queued.text.trim().is_empty() {
            notes.push(catalog.filled(Message::ConversationComments, &queued.comments.to_string()));
        }
        if let Some(tier) = queued.tier {
            notes.push(catalog.filled(Message::ConversationQueuedTier, catalog.text(name(tier))));
        }
        if queued.stays_in_old_engine {
            notes.push(catalog.text(Message::ConversationQueuedStays).to_owned());
        }
        let mut row =
            QueuedInput::new(queued_words(queued, catalog)).steering(queued.delivery == PromptDelivery::Steer);
        if !notes.is_empty() {
            row = row.note(notes.join(" · "));
        }
        if queued.is_on_its_way {
            row
        } else {
            let now = MenuItem::new(Message::ConversationQueuedNow).icon(IconName::Send).press((QUEUE, index * 3));
            let edit = MenuItem::new(Message::ConversationQueuedEdit).icon(IconName::CornerUpLeft);
            let remove = MenuItem::new(Message::ConversationQueuedRemove).icon(IconName::Trash).danger();
            let items = vec![now, edit.press((QUEUE, index * 3 + 1))];
            row.items(items).removes(remove.press((QUEUE, index * 3 + 2)))
        }
    });
    let rows: Vec<QueuedInput> = rows.collect();
    let bar = |rows| QueuedInputsBar::new(QUEUE, Message::ConversationQueuedLabel, rows).clear(CLEAR_QUEUE_COMMAND);
    (!rows.is_empty()).then(|| bar(rows).into())
}

/// The list a `/` or an `@` opened.
fn offers(offers: &OffersView, is_first: bool) -> OfferList {
    let groups = offers.groups.iter().map(|group| {
        let rows = group.lines.iter().map(|line| {
            let row = OfferRow::new(line.icon, line.name.clone(), line.look).enabled(line.enabled);
            let row = row.detail(line.detail.clone()).tag(line.tag);
            match line.icon {
                // Return takes it, and it is the first of the list.
                OfferIcon::Attach => row.tag(String::from("↵")),
                _ if line.is_own => row.own(),
                _ => row,
            }
        });
        // What a search left has no name of its own.
        OfferGroup::new(group.title.unwrap_or(Message::ComposerOffers), rows.collect()).hint(group.hint)
    });
    // Each of the two lists says how to get the other.
    let hint = if offers.are_mentions { Message::ComposerCommandHint } else { Message::ComposerMentionHint };
    OfferList::new(OFFERS, Message::ComposerOffers, COMPOSER, groups.collect(), offers.marked)
        .hint(hint)
        .under(is_first)
}

pub(crate) fn node(props: &ViewProps, catalog: &I18nCatalog) -> Node {
    let is_first = props.is_first();
    let placeholder = match props.execution {
        _ if props.approval.is_some() => Message::ComposerPlaceholderDecision,
        ExecutionView::Running | ExecutionView::Stopping => Message::ComposerPlaceholderContinue,
        _ if props.plan.is_on => Message::ComposerPlaceholderPlan,
        _ => Message::ConversationComposerPlaceholder,
    };
    let wide = tier(props, is_first).into_iter().chain(plan(props, catalog)).collect();
    let tools = nodes![
        add(props, is_first),
        ComposerFold::wide("conversation/wide", COMPOSER, wide),
        ComposerFold::narrow("conversation/narrow", COMPOSER, nodes![more(props, catalog)]),
    ];
    let effort = nodes![models::effort(&props.models, is_first, catalog)];
    let end = record::context(props, catalog).into_iter().chain(nodes![
        models::chosen(&props.models, is_first, catalog),
        ComposerFold::wide("conversation/wide-end", COMPOSER, effort),
        send(props),
    ]);
    let list = props.offers.as_ref().map(|shown| offers(shown, is_first));
    let marked = props.offers.as_ref().map(|shown| offer_row_key(OFFERS, shown.marked));
    let composer = ComposerSurface::new(COMPOSER, placeholder, props.draft.clone())
        .preedit(props.preedit.clone())
        .placeholder(placeholder)
        .active(marked)
        .queue(queue(props, catalog).into_iter().collect())
        .notice(notice(props).into_iter().map(Node::from).collect())
        .tools(tools)
        .tools_end(end.collect())
        .tray(nodes![tray(props, is_first)])
        .list(list.into_iter().map(Node::from).chain([tier_ask()]).chain(attachments::large(props)).collect());
    let composer = match props.attachments.len() {
        0 => composer,
        count => {
            let label = catalog.filled(Message::ConversationAttachments, &count.to_string());
            composer.attachments(label, attachments::attached(props, catalog))
        }
    };
    let composer = match attachments::route(props, catalog) {
        Some((route, words)) => composer.route(route, words),
        None => composer,
    };
    let composer = match props.comments.len() {
        0 => composer,
        count => {
            let label = catalog.filled(Message::ConversationComments, &count.to_string());
            composer.comments(label, comments::chips(&props.comments))
        }
    };
    if is_first { composer.first().into() } else { composer.into() }
}
