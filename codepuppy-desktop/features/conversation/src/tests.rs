//! Conversation page states rendered headlessly, and their intents.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use codepuppy_contracts::entities::{
    ArtifactId, CloudJobId, InboxItemId, PartId, PreviewResourceRef, RiskClassification,
};
use codepuppy_contracts::session::PromptDelivery;
use codepuppy_ui::components::fold_key;
use codepuppy_ui::host::{Cx, El, ElementInfo, Env, Runtime};
use codepuppy_ui::{
    DesktopTheme, I18nCatalog, Locale, Node, RenderContext, ThemeChoice, UiIntent, action_list_key, approval_part_key,
    list_item_key, render_node,
};

use super::*;

fn artifact() -> PreviewResourceRef {
    PreviewResourceRef::RunArtifact {
        job_id: CloudJobId::new("job_1").unwrap(),
        artifact_id: ArtifactId::new("art_1").unwrap(),
    }
}

/// The page of a conversation that has the rows `items` and is scrolled to `anchor`: the host hands over
/// those in view.
fn page(items: Vec<TimelineItemView>, anchor: TimelineAnchor) -> ViewProps {
    let total_rows = items.len();
    let timeline = items[viewport(total_rows, anchor)].to_vec();
    ViewProps { total_rows, anchor, timeline, ..ViewProps::new(None) }
}

fn downgraded_card() -> ToolCardView {
    ToolCardView {
        part: PartId::new("call_2").unwrap(),
        title: String::from("云端搜索"),
        summary: None,
        provenance: ProvenanceView::ThirdParty,
        risk: RiskClassification::Mid,
        status: ToolStatusView::Error,
        expanded: None,
    }
}

fn command_card(call: &str, expanded: Option<bool>) -> TimelineItemView {
    TimelineItemView::ToolCard(ToolCardView {
        part: PartId::new(call).unwrap(),
        title: String::from("运行命令"),
        summary: Some(String::from("bun test --watch")),
        provenance: ProvenanceView::Builtin,
        risk: RiskClassification::Mid,
        status: ToolStatusView::Done,
        expanded,
    })
}

fn said(message: &str, text: &str) -> TimelineItemView {
    TimelineItemView::UserText { message: MessageId::new(message).unwrap(), text: text.to_owned() }
}

/// The rows of a short conversation; the host leaves its reasoning out unless it is shown.
fn timeline(reasoning: bool) -> Vec<TimelineItemView> {
    let mut rows = vec![
        said("msg_user", "帮我总结这段会议录像"),
        TimelineItemView::Attachment(AttachmentChipView {
            name: String::from("会议.mp4"),
            status: ChipStatus::TranscriptReady,
        }),
        TimelineItemView::Reasoning { summary: String::from("先读文字稿，再按议题归纳") },
        TimelineItemView::ToolCard(ToolCardView {
            part: PartId::new("call_1").unwrap(),
            title: String::from("读取文件 notes.md"),
            summary: Some(String::from("共 120 行")),
            provenance: ProvenanceView::Builtin,
            risk: RiskClassification::Low,
            status: ToolStatusView::Done,
            expanded: None,
        }),
        TimelineItemView::ToolCard(downgraded_card()),
        TimelineItemView::AssistantText { text: String::from("会议有三个结论。"), is_streaming: false },
        TimelineItemView::Artifact { label: String::from("会议纪要.docx"), preview: artifact() },
        TimelineItemView::TurnError { message: String::from("工具服务暂时不可用") },
    ];
    rows.retain(|row| reasoning || !matches!(row, TimelineItemView::Reasoning { .. }));
    rows
}

fn busy_with_approval() -> ViewProps {
    ViewProps {
        execution: ExecutionView::Running,
        queued: vec![
            QueuedPromptView {
                id: InboxItemId::new("in_1").unwrap(),
                text: String::from("顺便列出待办"),
                delivery: PromptDelivery::Queue,
            },
            QueuedPromptView {
                id: InboxItemId::new("in_2").unwrap(),
                text: String::from("已插入的一条"),
                delivery: PromptDelivery::Steer,
            },
        ],
        approval: Some(InlineApprovalView {
            title: String::from("运行 rm -rf build/"),
            source: None,
            scope_detail: String::from("在 /Users/a/project 中"),
            risk: RiskClassification::High,
            allow_always: true,
        }),
        draft: String::from("再加一张图表"),
        preedit: Some(String::from("tu")),
        attachments: vec![
            AttachmentChipView { name: String::from("访谈.mp3"), status: ChipStatus::Transcribing },
            AttachmentChipView { name: String::from("数据.csv"), status: ChipStatus::Plain },
        ],
        ..page(timeline(false), TimelineAnchor::FollowTail)
    }
}

struct Window {
    node: Node,
    locale: Locale,
    intents: Vec<UiIntent>,
}

fn window_view(window: &Window, cx: &mut Cx<Window>) -> El {
    let theme = DesktopTheme::for_env(ThemeChoice::Light, cx.env(), 14);
    let catalog = I18nCatalog::new(window.locale);
    render_node(&window.node, RenderContext { catalog: &catalog, theme: &theme }, |w: &mut Window, intent| {
        w.intents.push(intent);
    })
}

fn runtime(props: &ViewProps, locale: Locale) -> Runtime<Window> {
    let window = Window { node: view(props), locale, intents: Vec::new() };
    let mut rt = Runtime::new(window, window_view, (900.0, 4000.0), Env::new(false, 2.0));
    rt.frame(0.0);
    rt
}

fn element(rt: &Runtime<Window>, key: &str) -> ElementInfo {
    rt.elements()
        .into_iter()
        .find(|info| info.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("no element {key}"))
}

fn press(rt: &mut Runtime<Window>, key: &str) -> Option<UiIntent> {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} not drawn"));
    let before = rt.state.intents.len();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
    (rt.state.intents.len() > before).then(|| rt.state.intents.last().copied()).flatten()
}

#[test]
fn every_state_validates_and_resolves_in_both_locales() {
    let states = [
        ViewProps::new(None),
        busy_with_approval(),
        ViewProps { submission: SubmissionState::Reconciling, draft: String::from("hi"), ..ViewProps::new(None) },
        ViewProps {
            execution: ExecutionView::Disconnected { pending_reconcile: true },
            ..page(timeline(true), TimelineAnchor::FollowTail)
        },
        ViewProps { execution: ExecutionView::Stopping, ..busy_with_approval() },
        ViewProps { submission: SubmissionState::Refused, draft: String::from("hi"), ..ViewProps::new(None) },
        ViewProps { submission: SubmissionState::Held, draft: String::from("hi"), ..ViewProps::new(None) },
        ViewProps { choosing_tier: true, os_sandbox: false, ..ViewProps::new(None) },
        page(vec![command_card("call_1", Some(true)), command_card("call_2", Some(false))], TimelineAnchor::FollowTail),
    ];
    for props in states {
        let tree = view(&props);
        assert_eq!(tree.validate(), Ok(()), "{props:?}");
        for locale in Locale::ALL {
            assert_eq!(I18nCatalog::new(locale).missing_keys(&tree), Vec::<&str>::new(), "{locale:?}");
        }
    }
}

#[test]
fn send_is_disabled_while_an_outcome_is_reconciled() {
    let props =
        ViewProps { submission: SubmissionState::Reconciling, draft: String::from("hi"), ..ViewProps::new(None) };
    let tree = view(&props);
    assert!(matches!(tree.find("conversation/send"), Some(Node::Button { enabled: false, .. })));
    assert!(tree.find("conversation/reconciling").is_some());
    assert!(matches!(tree.find("conversation/reconcile"), Some(Node::Button { enabled: true, .. })));
    assert_eq!(intent_action(&props, UiIntent::Command("conversation.send")), None);
    assert_eq!(intent_action(&props, UiIntent::Command("conversation.reconcile")), Some(FeatureAction::ReconcileNow));
}

#[test]
fn a_message_that_waits_for_the_engine_says_so_and_can_be_taken_back() {
    let idle = ViewProps { draft: String::from("hi"), ..ViewProps::new(None) };
    let (send, stop) = (UiIntent::Command("conversation.send"), UiIntent::Command("conversation.stop"));
    assert!(view(&idle).find(HELD).is_none() && view(&idle).find(STOP).is_none());
    assert_eq!(intent_action(&idle, stop), None);

    let held = ViewProps { submission: SubmissionState::Held, ..idle };
    let mut rt = runtime(&held, Locale::ZhCn);
    assert_eq!(element(&rt, HELD).label.as_deref(), Some("引擎正在启动，就绪后自动发送"));
    assert_eq!(press(&mut rt, STOP), Some(stop));
    assert_eq!(intent_action(&held, stop), Some(FeatureAction::Stop));
    // What was typed since is sent like any other message.
    assert_eq!(press(&mut rt, "conversation/send"), Some(send));
    assert_eq!(intent_action(&held, send), Some(FeatureAction::Send));
    let emptied = ViewProps { draft: String::new(), ..held };
    assert_eq!(intent_action(&emptied, send), None);
    assert_eq!(intent_action(&emptied, stop), Some(FeatureAction::Stop), "also with nothing left in the composer");
}

#[test]
fn the_timeline_is_a_virtual_list_with_provenance_and_risk_badges() {
    let props = busy_with_approval();
    let rt = runtime(&props, Locale::ZhCn);
    let list = element(&rt, "conversation/timeline");
    assert_eq!((list.role, list.label.as_deref()), ("list", Some("对话记录")));
    let Node::VirtualList { total_count, items, .. } = view(&props).find("conversation/timeline").cloned().unwrap()
    else {
        panic!("timeline is a virtual list")
    };
    assert_eq!((total_count, items.len()), (7, 7));
    assert_eq!(element(&rt, &list_item_key("conversation/timeline", 0)).role, "listitem");
    // The built-in card shows its content; the downgraded one is a third-party card without it.
    assert_eq!(element(&rt, "conversation/item-02:provenance").label.as_deref(), Some("内置工具"));
    assert_eq!(element(&rt, "conversation/item-02:risk").label.as_deref(), Some("低风险"));
    assert_eq!(element(&rt, "conversation/item-02:detail").text.as_deref(), Some("共 120 行"));
    let third = element(&rt, "conversation/item-03:provenance");
    assert_eq!((third.role, third.label.as_deref()), ("status", Some("第三方扩展")));
    assert!(rt.find("conversation/item-03:detail").is_none(), "metadata-only: no summary");
    // The media attachment says its transcript is ready (#233).
    assert_eq!(element(&rt, "conversation/item-01:detail").label.as_deref(), Some("文字稿已就绪"));

    let shown = page(timeline(true), TimelineAnchor::FollowTail);
    let rt = runtime(&shown, Locale::EnUs);
    assert_eq!(element(&rt, "conversation/item-02:body").text.as_deref(), Some("先读文字稿，再按议题归纳"));
    assert_eq!(element(&rt, "conversation/item-04:provenance").label.as_deref(), Some("Third-party extension"));
}

#[test]
fn approval_bar_is_non_modal_so_timeline_composer_and_dock_stay_usable() {
    let props = busy_with_approval();
    let mut rt = runtime(&props, Locale::ZhCn);
    let bar = element(&rt, "conversation/approval");
    assert_eq!((bar.role, bar.label.as_deref()), ("group", Some("等待你批准的工具请求")));
    assert_eq!(element(&rt, &approval_part_key("conversation/approval", "risk")).label.as_deref(), Some("高风险"));
    // Nothing around the bar is inert or disabled.
    for key in ["conversation/timeline", "conversation/composer", "conversation/send", "conversation/stop"] {
        let info = element(&rt, key);
        assert!(!info.inert && !info.disabled, "{key} must stay usable while an approval is pending");
    }
    let composer = element(&rt, "conversation/composer");
    assert_eq!(composer.role, "textbox");

    // The composer's send, the timeline's preview button and the dock all still act.
    let send = press(&mut rt, "conversation/send").unwrap();
    assert_eq!(intent_action(&props, send), Some(FeatureAction::Send));
    let open = press(&mut rt, &action_list_key("conversation/item-05:actions", 0, "open")).unwrap();
    assert_eq!(intent_action(&props, open), Some(FeatureAction::OpenPreview(artifact())));
    let stop = press(&mut rt, "conversation/stop").unwrap();
    assert_eq!(intent_action(&props, stop), Some(FeatureAction::Stop));
    let allow = press(&mut rt, &approval_part_key("conversation/approval", "allow-once")).unwrap();
    assert_eq!(intent_action(&props, allow), Some(FeatureAction::AnswerApproval(ApprovalAnswer::AllowOnce)));
    let deny = press(&mut rt, &approval_part_key("conversation/approval", "deny")).unwrap();
    assert_eq!(intent_action(&props, deny), Some(FeatureAction::AnswerApproval(ApprovalAnswer::Deny)));
}

#[test]
fn the_dock_queues_steers_and_stops_while_a_turn_runs() {
    let props = busy_with_approval();
    let mut rt = runtime(&props, Locale::ZhCn);
    for (key, delivery) in
        [("conversation/send-queue", PromptDelivery::Queue), ("conversation/send-steer", PromptDelivery::Steer)]
    {
        let intent = press(&mut rt, key).unwrap();
        assert_eq!(intent_action(&props, intent), Some(FeatureAction::SendWith(delivery)));
    }
    // A queued follow-up can steer the running turn; one already steering asks for nothing.
    assert_eq!(element(&rt, "conversation/queue").label.as_deref(), Some("已排队，当前回答结束后发送"));
    let steer = press(&mut rt, &action_list_key("conversation/queue", 0, "steer")).unwrap();
    assert_eq!(intent_action(&props, steer), Some(FeatureAction::SteerQueued(InboxItemId::new("in_1").unwrap())));
    let steered = press(&mut rt, &action_list_key("conversation/queue", 1, "steer")).unwrap();
    assert_eq!(intent_action(&props, steered), None);
    // Any queued follow-up can be withdrawn, steering or not.
    for (entry, id) in [(0, "in_1"), (1, "in_2")] {
        let cancel = press(&mut rt, &action_list_key("conversation/queue", entry, "cancel")).unwrap();
        assert_eq!(intent_action(&props, cancel), Some(FeatureAction::CancelQueued(InboxItemId::new(id).unwrap())));
    }
    // The composer shows the open composition apart from the draft.
    assert!(matches!(
        view(&props).find("conversation/composer"),
        Some(Node::Textbox { value, preedit: Some(preedit), .. }) if value == "再加一张图表" && preedit == "tu"
    ));
    // The composer chips show the transcript in progress.
    assert_eq!(element(&rt, "conversation/chip-0:status").label.as_deref(), Some("正在生成文字稿…"));
    assert!(rt.find("conversation/chip-1:status").is_none());

    // While stopping, stop is disabled and asks for nothing; idle shows no turn controls.
    let stopping = ViewProps { execution: ExecutionView::Stopping, ..props.clone() };
    assert!(matches!(view(&stopping).find("conversation/stop"), Some(Node::Button { enabled: false, .. })));
    assert_eq!(intent_action(&stopping, UiIntent::Command("conversation.stop")), None);
    let idle = ViewProps { execution: ExecutionView::Idle, ..props };
    let tree = view(&idle);
    assert!(tree.find("conversation/stop").is_none() && tree.find("conversation/send-steer").is_none());
    assert_eq!(intent_action(&idle, UiIntent::Choose { listbox: "conversation/queue", index: 0 }), None);
    assert_eq!(
        intent_action(&idle, UiIntent::Choose { listbox: "conversation/queue", index: 1 }),
        Some(FeatureAction::CancelQueued(InboxItemId::new("in_1").unwrap())),
        "an idle session can still withdraw what it queued"
    );
}

#[test]
fn tool_cards_transcripts_and_turn_errors_name_their_state() {
    let tree = view(&page(timeline(false), TimelineAnchor::FollowTail));
    let badge = |key: &str| match tree.find(key) {
        Some(Node::Badge { tone, label: ChoiceLabel::Message(message), .. }) => (*tone, *message),
        other => panic!("{key}: {other:?}"),
    };
    // The read tool finished, the downgraded third-party call failed.
    assert_eq!(badge("conversation/item-02:status"), (Tone::Success, "conversation.tool.done"));
    assert_eq!(badge("conversation/item-03:status"), (Tone::Danger, "conversation.tool.error"));
    // A failed turn says so in the catalog's words before the engine's detail.
    assert_eq!(badge("conversation/item-06:header"), (Tone::Danger, "conversation.turn-error"));
    assert!(
        matches!(tree.find("conversation/item-06:detail"), Some(Node::Text { text, .. }) if text == "工具服务暂时不可用")
    );
    let running = ViewProps {
        attachments: vec![AttachmentChipView {
            name: String::from("录音.m4a"), status: ChipStatus::TranscriptFailed
        }],
        ..page(
            vec![TimelineItemView::ToolCard(ToolCardView { status: ToolStatusView::Running, ..downgraded_card() })],
            TimelineAnchor::FollowTail,
        )
    };
    let tree = view(&running);
    assert!(matches!(
        tree.find("conversation/item-00:status"),
        Some(Node::Badge { tone: Tone::Info, label: ChoiceLabel::Message("conversation.tool.running"), .. })
    ));
    assert!(matches!(
        tree.find("conversation/chip-0:status"),
        Some(Node::Badge { tone: Tone::Warning, label: ChoiceLabel::Message("conversation.transcript.failed"), .. })
    ));
    for locale in Locale::ALL {
        assert_eq!(I18nCatalog::new(locale).missing_keys(&tree), Vec::<&str>::new(), "{locale:?}");
    }
}

#[test]
fn the_window_follows_the_tail_or_starts_at_the_pinned_row() {
    let said = |index| TimelineItemView::AssistantText { text: format!("第 {index} 段"), is_streaming: false };
    let many: Vec<TimelineItemView> = (0..40).map(said).collect();
    let start_of = |props: &ViewProps| match view(props).find("conversation/timeline") {
        Some(Node::VirtualList { viewport_start, items, total_count, .. }) => {
            (*viewport_start, items.len(), *total_count)
        }
        other => panic!("{other:?}"),
    };
    let at = |anchor| page(many.clone(), anchor);
    assert_eq!(start_of(&at(TimelineAnchor::FollowTail)), (16, VIEWPORT_ROWS, 40));
    assert_eq!(start_of(&at(TimelineAnchor::Pinned { item: 5 })), (5, VIEWPORT_ROWS, 40));
    // Pinned near the end keeps the window full.
    let near_the_end = at(TimelineAnchor::Pinned { item: 39 });
    assert_eq!(start_of(&near_the_end), (16, VIEWPORT_ROWS, 40));
    assert_eq!(view(&near_the_end).validate(), Ok(()));

    // A row keeps its slot keys while it stays in view.
    for item in [5, 6] {
        let rt = runtime(&at(TimelineAnchor::Pinned { item }), Locale::ZhCn);
        assert_eq!(element(&rt, "conversation/item-10:body:block0").text.as_deref(), Some("第 10 段"));
    }
}

#[test]
fn many_attachments_are_counted_after_the_chips() {
    let attachments: Vec<AttachmentChipView> = (0..11)
        .map(|index| AttachmentChipView { name: format!("文件{index}.txt"), status: ChipStatus::Plain })
        .collect();
    let props = ViewProps { attachments, ..ViewProps::new(None) };
    let tree = view(&props);
    assert_eq!(tree.validate(), Ok(()));
    assert!(matches!(tree.find("conversation/attachments-more"), Some(Node::Text { text, .. }) if text == "+3"));
    assert!(tree.find("conversation/chip-7").is_some());
}

#[test]
fn a_named_file_can_be_attached_and_every_attached_file_can_be_removed() {
    let empty = ViewProps::new(None);
    assert!(matches!(view(&empty).find(ATTACH), Some(Node::Button { enabled: false, .. })));
    assert_eq!(intent_action(&empty, UiIntent::Command(ATTACH_COMMAND)), None, "no file is named");
    assert!(view(&empty).find(ATTACHED_FILES).is_none());
    let blank = ViewProps { attachment_input: String::from("  "), ..ViewProps::new(None) };
    assert_eq!(intent_action(&blank, UiIntent::Command(ATTACH_COMMAND)), None);

    // More files than there are chips: the ones that are only counted can be removed as well.
    let attachments = (0..11)
        .map(|index| AttachmentChipView { name: format!("录音{index}.mp3"), status: ChipStatus::Reading })
        .collect();
    let input = String::from("/Users/a/会议.mp4");
    let props = ViewProps { attachments, attachment_input: input.clone(), ..ViewProps::new(None) };
    assert_eq!(view(&props).validate(), Ok(()));
    let mut rt = runtime(&props, Locale::ZhCn);
    assert!(rt.find(ATTACHMENT_INPUT).is_some() && shown(&rt, &input), "the field shows what was typed");
    let attach = press(&mut rt, ATTACH).unwrap();
    assert_eq!(intent_action(&props, attach), Some(FeatureAction::Attach));
    let last = UiIntent::Choose { listbox: ATTACHED_FILES, index: 10 };
    assert_eq!(intent_action(&props, last), Some(FeatureAction::RemoveAttachment(10)));
    let remove = press(&mut rt, &action_list_key(ATTACHED_FILES, 0, "remove")).unwrap();
    assert_eq!(intent_action(&props, remove), Some(FeatureAction::RemoveAttachment(0)));
    assert_eq!(intent_action(&props, UiIntent::Choose { listbox: ATTACHED_FILES, index: 11 }), None);
}

/// The text of the mounted row that shows `text`, if one does.
fn shown(rt: &Runtime<Window>, text: &str) -> bool {
    rt.elements().into_iter().any(|info| info.text.as_deref() == Some(text))
}

#[test]
fn a_definite_refusal_says_so_and_lets_the_draft_be_edited_and_sent_again() {
    let refused =
        ViewProps { submission: SubmissionState::Refused, draft: String::from("再试一次"), ..ViewProps::new(None) };
    let mut rt = runtime(&refused, Locale::ZhCn);
    let alert = element(&rt, "conversation/rejected");
    assert_eq!(
        (alert.role, alert.label.as_deref()),
        ("alert", Some("这条消息没有发送，草稿已保留，可以修改后重新发送"))
    );
    for key in ["conversation/composer", "conversation/send"] {
        let info = element(&rt, key);
        assert!(!info.inert && !info.disabled, "{key} stays usable after a definite refusal");
    }
    // Sending the same draft again asks for a send.
    let send = press(&mut rt, "conversation/send").unwrap();
    assert_eq!(intent_action(&refused, send), Some(FeatureAction::Send));
    // So does sending an edited draft, while a turn runs too.
    let edited =
        ViewProps { draft: String::from("改过的问题"), execution: ExecutionView::Running, ..refused.clone() };
    assert_eq!(intent_action(&edited, UiIntent::Command("conversation.send")), Some(FeatureAction::Send));
    assert_eq!(
        intent_action(&edited, UiIntent::Command("conversation.send-queue")),
        Some(FeatureAction::SendWith(PromptDelivery::Queue))
    );
    // An empty draft has nothing to send.
    let empty = ViewProps { draft: String::from("  "), ..refused };
    assert!(matches!(view(&empty).find("conversation/send"), Some(Node::Button { enabled: false, .. })));
    assert_eq!(intent_action(&empty, UiIntent::Command("conversation.send")), None);
    assert_eq!(view(&empty).validate(), Ok(()));
}

#[test]
fn an_unconfirmed_send_is_only_reconciled_while_the_draft_stays_editable() {
    let props =
        ViewProps { submission: SubmissionState::Reconciling, draft: String::from("hi"), ..ViewProps::new(None) };
    let rt = runtime(&props, Locale::EnUs);
    let composer = element(&rt, "conversation/composer");
    assert!(!composer.inert && !composer.disabled, "the draft stays editable");
    assert!(element(&rt, "conversation/send").disabled, "nothing is resent automatically");
    assert!(rt.find("conversation/rejected").is_none(), "an unconfirmed send is not called refused");
    assert_eq!(intent_action(&props, UiIntent::Command("conversation.send")), None);
    assert_eq!(intent_action(&props, UiIntent::Command("conversation.reconcile")), Some(FeatureAction::ReconcileNow));
}

#[test]
fn history_controls_reach_the_first_message_and_return_to_the_latest() {
    let many: Vec<TimelineItemView> =
        (1..=40).map(|number| said(&format!("msg_{number}"), &format!("消息 {number}"))).collect();
    let mut props = page(many.clone(), TimelineAnchor::FollowTail);
    assert_eq!((props.viewport_start(), props.following_tail()), (16, true));
    let mut rt = runtime(&props, Locale::ZhCn);
    let history = element(&rt, "conversation/history");
    assert_eq!((history.role, history.label.as_deref()), ("listbox", Some("浏览对话记录")));
    assert!(shown(&rt, "消息 40") && !shown(&rt, "消息 1"));
    // At the tail only "earlier" moves the window.
    assert!(!element(&rt, "conversation/history-older").disabled);
    assert!(
        element(&rt, "conversation/history-newer").disabled && element(&rt, "conversation/history-latest").disabled
    );

    // Two presses of "earlier" reach the first message.
    for expected_start in [4, 0] {
        let intent = press(&mut rt, "conversation/history-older").unwrap();
        assert_eq!(intent_action(&props, intent), None, "moving the window is not a page action");
        let scroll = scroll_intent(&props, intent).unwrap();
        assert_eq!(scroll, TimelineScroll::Older);
        props = page(many.clone(), props.scrolled(scroll));
        assert_eq!((props.viewport_start(), props.following_tail()), (expected_start, false));
        rt = runtime(&props, Locale::ZhCn);
    }
    assert!(shown(&rt, "消息 1") && !shown(&rt, "消息 40"));
    assert!(element(&rt, "conversation/history-older").disabled, "nothing is earlier than the first message");
    assert_eq!(scroll_intent(&props, UiIntent::Choose { listbox: "conversation/history", index: 0 }), None);

    // "Later" moves back half a window; "latest" follows the newest message again.
    let intent = press(&mut rt, "conversation/history-newer").unwrap();
    props = page(many.clone(), props.scrolled(scroll_intent(&props, intent).unwrap()));
    assert_eq!(props.viewport_start(), 12);
    rt = runtime(&props, Locale::ZhCn);
    let intent = press(&mut rt, "conversation/history-latest").unwrap();
    assert_eq!(scroll_intent(&props, intent), Some(TimelineScroll::Latest));
    props = page(many, props.scrolled(TimelineScroll::Latest));
    assert_eq!((props.anchor, props.viewport_start()), (TimelineAnchor::FollowTail, 16));
    let rt = runtime(&props, Locale::ZhCn);
    assert!(shown(&rt, "消息 40"));
    assert!(element(&rt, "conversation/history-latest").disabled);
}

#[test]
fn history_controls_show_only_when_there_is_somewhere_to_go() {
    let short = page(timeline(false), TimelineAnchor::FollowTail);
    assert!(view(&short).find("conversation/history").is_none(), "one window holds the whole conversation");
    assert_eq!(scroll_intent(&short, UiIntent::Choose { listbox: "conversation/history", index: 2 }), None);
    // A window pinned away from the tail can always return to it.
    let pinned = ViewProps { anchor: TimelineAnchor::Pinned { item: 0 }, ..short };
    assert!(view(&pinned).find("conversation/history").is_some());
    assert_eq!(
        scroll_intent(&pinned, UiIntent::Choose { listbox: "conversation/history", index: 2 }),
        Some(TimelineScroll::Latest)
    );
    for locale in Locale::ALL {
        assert_eq!(I18nCatalog::new(locale).missing_keys(&view(&pinned)), Vec::<&str>::new(), "{locale:?}");
    }
}

#[test]
fn the_tier_of_the_chat_shows_by_the_composer_and_another_can_be_picked() {
    let closed = ViewProps::new(None);
    let mut rt = runtime(&closed, Locale::ZhCn);
    assert_eq!(element(&rt, TIER_BADGE).label.as_deref(), Some("自动"), "a new chat is automatic");
    assert!(rt.find(TIERS).is_none());
    let pressed = press(&mut rt, TIER_BUTTON).unwrap();
    assert_eq!(intent_action(&closed, pressed), Some(FeatureAction::ToggleTiers));

    let open = ViewProps { choosing_tier: true, tier: Some(PermissionTier::Ask), ..closed.clone() };
    let Some(Node::Listbox { choices, .. }) = view(&open).find(TIERS).cloned() else { panic!("no tiers") };
    let selected: Vec<bool> = choices.iter().map(|choice| choice.selected).collect();
    assert_eq!(selected, [false, true, false, false]);
    let rt = runtime(&open, Locale::ZhCn);
    for text in ["只读", "请求审批", "自动", "全部批准（无沙盒）"] {
        assert!(shown(&rt, text), "{text}");
    }
    assert!(shown(&rt, "只看文件，不改文件、不运行命令。"), "each tier says what it does");
    assert!(shown(&rt, "命令和文件修改直接执行、可能联网，不再询问。"));
    for (index, tier) in PermissionTier::ALL.into_iter().enumerate() {
        let pick = UiIntent::Choose { listbox: TIERS, index };
        assert_eq!(intent_action(&open, pick), Some(FeatureAction::SelectTier(tier)));
        assert_eq!(intent_action(&closed, pick), None, "nothing to pick from while it is closed");
    }
    assert_eq!(intent_action(&open, UiIntent::Choose { listbox: TIERS, index: 4 }), None);

    let unknown = view(&ViewProps { tier: None, choosing_tier: true, ..closed });
    assert!(unknown.find(TIER_BADGE).is_none(), "a tier nobody knows is not made up");
    let Some(Node::Listbox { choices, .. }) = unknown.find(TIERS) else { panic!("no tiers") };
    assert!(choices.iter().all(|choice| !choice.selected && choice.enabled));
}

#[test]
fn a_system_without_a_sandbox_is_said_to_have_none_and_every_tier_stays_to_be_picked() {
    let confined = ViewProps { choosing_tier: true, ..ViewProps::new(None) };
    assert!(view(&confined).find(NO_OS_SANDBOX).is_none());
    let open = ViewProps { os_sandbox: false, ..confined };
    let tree = view(&open);
    let said = Some(&Node::Notice { key: NO_OS_SANDBOX, message: Message::PermissionNoOsSandbox.key() });
    assert_eq!(tree.find(NO_OS_SANDBOX), said);
    let Some(Node::Listbox { choices, .. }) = tree.find(TIERS) else { panic!("no tiers") };
    assert_eq!(choices.iter().filter(|choice| choice.enabled).count(), 4);
    assert_eq!(view(&ViewProps { choosing_tier: false, ..open }).find(NO_OS_SANDBOX), said);
}

#[test]
fn a_card_that_folds_opens_and_closes_and_the_others_always_say_what_they_did() {
    let calls = ["call_1", "call_2", "call_3"];
    let cards = calls.into_iter().zip([Some(false), Some(true), None]);
    let props = page(cards.map(|(call, expanded)| command_card(call, expanded)).collect(), TimelineAnchor::FollowTail);
    let tree = view(&props);
    let details: Vec<bool> = (0..3).map(|row| tree.find(slot(row).detail).is_some()).collect();
    assert_eq!(details, [false, true, true]);
    let mut rt = runtime(&props, Locale::ZhCn);
    assert!(shown(&rt, "运行命令") && shown(&rt, "打开") && shown(&rt, "收起"));
    for (row, call) in calls.into_iter().enumerate().take(2) {
        let pressed = press(&mut rt, &action_list_key(slot(row).actions, 0, "fold")).unwrap();
        let card = PartId::new(call).unwrap();
        assert_eq!(intent_action(&props, pressed), Some(FeatureAction::ToggleToolCard(card)));
    }
    let pick = UiIntent::Choose { listbox: slot(2).actions, index: 0 };
    assert_eq!(intent_action(&props, pick), None);
}

// ── past chats ──────────────────────────────────────────────────────────────────────────────

#[test]
fn a_new_chat_and_every_past_one_is_a_press_away() {
    let id = |id: &str| SessionId::new(id).unwrap();
    let closed = ViewProps::new(Some(id("ses_1")));
    let mut rt = runtime(&closed, Locale::ZhCn);
    assert!(shown(&rt, "新建对话") && shown(&rt, "历史对话") && rt.find(CHAT_SEARCH).is_none());
    let new = press(&mut rt, NEW_CHAT).unwrap();
    assert_eq!(intent_action(&closed, new), Some(FeatureAction::NewChat));
    let toggle = press(&mut rt, CHATS_BUTTON).unwrap();
    assert_eq!(intent_action(&closed, toggle), Some(FeatureAction::ToggleChats));

    let chats = vec![
        ChatView { session: id("ses_2"), title: String::from("把定价表改成从配置读取") },
        ChatView { session: id("ses_1"), title: String::from("整理会议纪要") },
    ];
    let open = ViewProps { chats: Some(chats), chat_query: String::from("表"), ..closed.clone() };
    let mut rt = runtime(&open, Locale::ZhCn);
    assert!(shown(&rt, "把定价表改成从配置读取") && shown(&rt, "整理会议纪要"));
    let first = press(&mut rt, &action_list_key(CHATS, 0, "open")).unwrap();
    assert_eq!(intent_action(&open, first), Some(FeatureAction::OpenChat(id("ses_2"))));
    let pick = |index| UiIntent::Choose { listbox: CHATS, index };
    assert_eq!(intent_action(&open, pick(1)), Some(FeatureAction::OpenChat(id("ses_1"))));
    assert_eq!((intent_action(&open, pick(2)), intent_action(&closed, pick(0))), (None, None));
    let Some(Node::TextInput { value, editable: true, .. }) = view(&open).find(CHAT_SEARCH).cloned() else {
        panic!("nothing to search with")
    };
    assert_eq!(value, "表");

    // In a new chat there is nothing to leave for another new one.
    let fresh = ViewProps::new(None);
    assert_eq!(intent_action(&fresh, new), None);
    assert!(matches!(view(&fresh).find(NEW_CHAT), Some(Node::Button { enabled: false, .. })));
}

// ── questions of connectors and hooks ───────────────────────────────────────────────────────

fn question() -> ElicitationView {
    let field = |index, title: &str, required, control| ElicitationFieldView {
        index,
        title: title.to_owned(),
        help: None,
        required,
        control,
    };
    let options = vec![(String::from("预发"), false), (String::from("正式"), true)];
    let page = ElicitationControl::Page { url: String::from("https://example.com/authorize") };
    let mut fields = vec![
        field(0, "环境", true, ElicitationControl::Options { options, own: Some(String::from("自己的")) }),
        field(2, "版本号", false, ElicitationControl::Typed { text: String::from("1.2") }),
        field(3, "通知同事", false, ElicitationControl::Switch { on: true }),
        field(5, "登录", false, page),
    ];
    fields[1].help = Some(String::from("留空用最新版"));
    ElicitationView {
        title: String::from("部署到哪里？"),
        source: None,
        fields,
        complete: true,
        status: ElicitationStatus::Open { refused: false },
    }
}

#[test]
fn a_question_is_filled_in_and_answered_while_the_chat_stays_usable() {
    let props = ViewProps { elicitation: Some(question()), draft: String::from("在打字"), ..busy_with_approval() };
    let tree = view(&props);
    tree.validate().unwrap();
    let mut rt = runtime(&props, Locale::ZhCn);
    for text in ["部署到哪里？", "环境 *", "预发", "版本号", "留空用最新版", "https://example.com/authorize"]
    {
        assert!(shown(&rt, text), "{text}");
    }
    for key in [COMPOSER, "conversation/send", "conversation/approval", TIER_BUTTON] {
        assert!(tree.find(key).is_some(), "{key} goes with the question");
    }
    let texts: Vec<_> = [0, 1, 2, 3]
        .into_iter()
        .map(|field| match tree.find(elicitation_input(field)) {
            Some(Node::TextInput { value, editable: true, .. }) => Some(value.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(texts, [Some("自己的"), None, Some("1.2"), None]);
    assert_eq!(elicitation_field(elicitation_input(2)), Some(2));
    assert_eq!(elicitation_field(COMPOSER), None);

    let pick = |field, index| intent_action(&props, UiIntent::Choose { listbox: elicitation_options(field), index });
    assert_eq!(pick(0, 1), Some(FeatureAction::PickElicitation { field: 0, option: 1 }));
    assert_eq!(pick(3, 0), Some(FeatureAction::PickElicitation { field: 3, option: 0 }));
    assert_eq!(
        (pick(0, 2), pick(1, 0), pick(2, 0), pick(5, 0)),
        (None, None, None, None),
        "nothing like it is offered"
    );
    let opens = press(&mut rt, elicitation_page(5)).unwrap();
    assert_eq!(intent_action(&props, opens), Some(FeatureAction::OpenElicitationPage { field: 5 }));
    let submit = press(&mut rt, ELICITATION_SUBMIT).unwrap();
    let cancel = press(&mut rt, ELICITATION_CANCEL).unwrap();
    assert_eq!(intent_action(&props, submit), Some(FeatureAction::SubmitElicitation));
    assert_eq!(intent_action(&props, cancel), Some(FeatureAction::CancelElicitation));

    // What each state leaves to do.
    let with = |change: fn(&mut ElicitationView)| {
        let mut asked = question();
        change(&mut asked);
        ViewProps { elicitation: Some(asked), ..ViewProps::new(None) }
    };
    let can = |props: &ViewProps| (intent_action(props, submit).is_some(), intent_action(props, cancel).is_some());
    let incomplete = with(|asked| asked.complete = false);
    // One field more than the card holds: nothing is sent that nobody saw.
    let too_long = with(|asked| asked.fields[3].index = 24);
    let refused = with(|asked| asked.status = ElicitationStatus::Open { refused: true });
    let settling = with(|asked| asked.status = ElicitationStatus::Settling);
    let late = with(|asked| asked.status = ElicitationStatus::TimedOut);
    assert_eq!(
        [&incomplete, &too_long, &refused, &settling, &late].map(can),
        [(false, true), (false, true), (true, true), (false, false), (false, false)]
    );
    assert!(view(&refused).find(ELICITATION_REFUSED).is_some() && view(&settling).find(ELICITATION_REFUSED).is_none());
    assert!(matches!(view(&settling).find(elicitation_input(2)), Some(Node::TextInput { editable: false, .. })));
    let rt = runtime(&late, Locale::ZhCn);
    assert!(shown(&rt, "提问已超时") && rt.find(ELICITATION_SUBMIT).is_none());
}

/// The turn is over and two subagents go on. The page says so and a stop ends them, once; each can be opened, and
/// what one of them asks says whose it is.
#[test]
fn subagents_at_work_are_named_opened_and_stopped() {
    let session = |id: &str| SessionId::new(id).unwrap();
    let helper =
        |id: &str, title: &str, is_stopping| HelperView { session: session(id), title: title.to_owned(), is_stopping };
    let mut asked = busy_with_approval();
    asked.approval.as_mut().unwrap().source = Some(String::from("子会话 · 核对数字"));
    let props = ViewProps {
        execution: ExecutionView::Idle,
        elicitation: Some(ElicitationView { source: Some(String::from("子会话")), ..question() }),
        helpers: vec![helper("ses_a", "核对数字", false), helper("ses_b", "", true)],
        ..asked
    };
    let tree = view(&props);
    assert_eq!(tree.validate(), Ok(()));
    let mut rt = runtime(&props, Locale::ZhCn);
    let line = |rt: &Runtime<Window>, id| element(rt, &fold_key(&helper_key(&session(id)))).label.unwrap();
    assert_eq!((line(&rt, "ses_a").as_str(), line(&rt, "ses_b").trim()), ("子会话 核对数字", "子会话"));
    assert_eq!(element(&rt, "conversation/approval:source").label.as_deref(), Some("子会话 · 核对数字"));
    assert!(matches!(tree.find(ELICITATION_SOURCE), Some(Node::Text { text, .. }) if text == "子会话"));
    assert!(tree.find("conversation/streaming").is_none(), "nobody answers now");

    assert_eq!(press(&mut rt, &fold_key(&helper_key(&session("ses_b")))), None);
    let opens = press(&mut rt, &format!("{}:open", helper_key(&session("ses_b")))).unwrap();
    assert_eq!(intent_action(&props, opens), Some(FeatureAction::OpenChat(session("ses_b"))));

    let stop = UiIntent::Command("conversation.stop");
    let enabled = |props: &ViewProps| match view(props).find(STOP) {
        Some(Node::Button { enabled, .. }) => Some(*enabled),
        _ => None,
    };
    assert_eq!((enabled(&props), intent_action(&props, stop)), (Some(true), Some(FeatureAction::Stop)));
    let stopped = ViewProps { helpers: vec![helper("ses_b", "", true)], ..props };
    assert_eq!((enabled(&stopped), intent_action(&stopped, stop)), (Some(false), None));
    let alone = ViewProps { helpers: Vec::new(), ..stopped };
    assert_eq!((enabled(&alone), view(&alone).find(TO_PARENT)), (None, None));

    // In the chat of a subagent there is a way back.
    let parent = Some(ParentView { session: session("ses_1"), title: String::from("月度核对") });
    let of_a_helper = ViewProps { parent, ..alone };
    let mut rt = runtime(&of_a_helper, Locale::ZhCn);
    assert!(shown(&rt, "月度核对"));
    let back = press(&mut rt, TO_PARENT).unwrap();
    assert_eq!(intent_action(&of_a_helper, back), Some(FeatureAction::OpenChat(session("ses_1"))));
}

/// The lines of the open list count through its groups, and one that cannot be picked is not.
#[test]
fn the_open_list_is_picked_from_by_its_position() {
    let line = |name: &str, enabled| OfferLineView { name: name.to_owned(), detail: String::from("说明"), enabled };
    let group = |title, lines| OfferGroupView { title: Some(title), hint: None, lines };
    let offers = OffersView {
        groups: vec![
            group(Message::ComposerGroupAdd, vec![line("添加附件", true), line("计划模式", false)]),
            OfferGroupView {
                hint: Some(Message::ComposerSearchFiles),
                ..group(Message::ComposerGroupFiles, Vec::new())
            },
            group(Message::ComposerGroupExtensions, vec![line("扩展市场…", true)]),
        ],
        marked: 2,
    };
    let props = ViewProps { offers: Some(offers), ..ViewProps::new(None) };
    let tree = view(&props);
    assert!(matches!(tree.find(OFFERS_MARKED), Some(Node::Text { text, .. }) if text == "↵ 扩展市场…"));
    assert!(matches!(tree.find("conversation/offers-1:hint"), Some(Node::Notice { .. })));
    let picks =
        |group: usize, index| intent_action(&props, UiIntent::Choose { listbox: offer_lines(group).unwrap(), index });
    assert_eq!(picks(0, 0), Some(FeatureAction::PickOffer(0)));
    assert_eq!(picks(0, 1), None);
    assert_eq!(picks(2, 0), Some(FeatureAction::PickOffer(2)));
    assert_eq!((picks(1, 0), picks(2, 1)), (None, None));

    let nothing = ViewProps { offers: Some(OffersView { groups: Vec::new(), marked: 0 }), ..ViewProps::new(None) };
    assert!(view(&nothing).find(OFFERS_NONE).is_some());
    assert!(view(&ViewProps::new(None)).find(OFFERS).is_none());
    assert_eq!(
        intent_action(&nothing, UiIntent::Command("conversation.attachment.choose")),
        Some(FeatureAction::ChooseFiles)
    );
}

/// The figures of a chat are offered once there is one, and what is open decides what can be pressed.
#[test]
fn what_a_chat_is_as_a_whole_is_shown_where_it_can_be_used() {
    let pair = |name: &str, detail: &str| (name.to_owned(), detail.to_owned());
    let press = |props: &ViewProps, command| intent_action(props, UiIntent::Command(command));
    let nothing = ViewProps::new(None);
    assert!(view(&nothing).find(INFO_BUTTON).is_none() && view(&nothing).find(CONTEXT_BUTTON).is_none());
    assert_eq!((press(&nothing, "conversation.info"), press(&nothing, "conversation.context")), (None, None));

    let detail = ContextDetailView {
        groups: vec![pair("规则与记忆", "1,500"), pair("对话", "3.2 万")],
        sources: vec![pair("AGENTS.md", "规则  500")],
        can_compact: false,
    };
    let context =
        ContextView { percent: Some(17), amount: "已用 3.4 万 / 共 20.0 万".into(), detail: Some(detail) };
    let info = ChatInfoView { figures: Some(Err(Message::ChatInfoGone)), exporting: true, exported: None };
    let session = Some(SessionId::new("ses_1").unwrap());
    let mut props = ViewProps { context: Some(context), info: Some(info), ..ViewProps::new(session) };
    let said = |props: &ViewProps, key| match view(props).find(key) {
        Some(Node::Text { text, .. }) => Some(text.clone()),
        _ => None,
    };
    assert_eq!(said(&props, CONTEXT_AMOUNT).as_deref(), Some("17%  已用 3.4 万 / 共 20.0 万"));
    assert_eq!(said(&props, CONTEXT_GROUPS).as_deref(), Some("规则与记忆  1,500\n对话  3.2 万"));
    assert_eq!(said(&props, CONTEXT_SOURCES).as_deref(), Some("AGENTS.md  规则  500"));
    assert!(matches!(view(&props).find(COMPACT), Some(Node::Button { enabled: false, .. })));
    assert!(matches!(view(&props).find(INFO_FIGURES), Some(Node::Notice { .. })));
    let actions = ["conversation.context", "conversation.context.compact", "conversation.info"];
    let pressed = |props: &ViewProps| actions.map(|command| press(props, command));
    assert_eq!(pressed(&props), [Some(FeatureAction::ToggleContext), None, Some(FeatureAction::ToggleInfo)]);
    assert_eq!(press(&props, "conversation.export.json"), None, "one is on its way");

    props.context.as_mut().unwrap().detail.as_mut().unwrap().can_compact = true;
    let figures = Some(Ok(vec![pair("消息", "4")]));
    props.info = Some(ChatInfoView { figures, exporting: false, exported: Some("已导出 /tmp/a.md".into()) });
    assert_eq!(pressed(&props)[1], Some(FeatureAction::Compact));
    assert_eq!(press(&props, "conversation.export.json"), Some(FeatureAction::ExportJson));
    assert_eq!(press(&props, "conversation.export.markdown"), Some(FeatureAction::ExportMarkdown));
    assert_eq!(said(&props, INFO_FIGURES).as_deref(), Some("消息  4"));
    assert_eq!(said(&props, EXPORTED).as_deref(), Some("已导出 /tmp/a.md"));
}
