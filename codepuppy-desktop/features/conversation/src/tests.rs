//! Conversation page states rendered headlessly, and their intents.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use codepuppy_contracts::entities::{ArtifactId, CloudJobId, InboxItemId, PreviewResourceRef, RiskClassification};
use codepuppy_contracts::session::PromptDelivery;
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

fn downgraded_card() -> ToolCardView {
    ToolCardView {
        title: String::from("云端搜索"),
        summary: None,
        provenance: ProvenanceView::ThirdParty,
        risk: RiskClassification::Mid,
        status: ToolStatusView::Error,
    }
}

fn timeline() -> Vec<TimelineItemView> {
    vec![
        TimelineItemView::UserText { text: String::from("帮我总结这段会议录像") },
        TimelineItemView::Attachment(AttachmentChipView {
            name: String::from("会议.mp4"),
            status: ChipStatus::TranscriptReady,
        }),
        TimelineItemView::Reasoning { summary: String::from("先读文字稿，再按议题归纳") },
        TimelineItemView::ToolCard(ToolCardView {
            title: String::from("读取文件 notes.md"),
            summary: Some(String::from("共 120 行")),
            provenance: ProvenanceView::Builtin,
            risk: RiskClassification::Low,
            status: ToolStatusView::Done,
        }),
        TimelineItemView::ToolCard(downgraded_card()),
        TimelineItemView::AssistantText { text: String::from("会议有三个结论。") },
        TimelineItemView::Artifact { label: String::from("会议纪要.docx"), preview: artifact() },
        TimelineItemView::TurnError { message: String::from("工具服务暂时不可用") },
    ]
}

fn busy_with_approval() -> ViewProps {
    ViewProps {
        timeline: timeline(),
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
        ..ViewProps::new(None)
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
            show_reasoning_summaries: true,
            timeline: timeline(),
            ..ViewProps::new(None)
        },
        ViewProps { execution: ExecutionView::Stopping, ..busy_with_approval() },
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
fn the_timeline_is_a_virtual_list_with_provenance_and_risk_badges() {
    let props = busy_with_approval();
    let rt = runtime(&props, Locale::ZhCn);
    let list = element(&rt, "conversation/timeline");
    assert_eq!((list.role, list.label.as_deref()), ("list", Some("对话记录")));
    // Reasoning is hidden unless summaries are shown: 7 of 8 rows.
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

    let shown = ViewProps { show_reasoning_summaries: true, ..props };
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
    let props = ViewProps { timeline: timeline(), ..ViewProps::new(None) };
    let tree = view(&props);
    let badge = |key: &str| match tree.find(key) {
        Some(Node::Badge { tone, label: ChoiceLabel::Message(message), .. }) => (*tone, *message),
        other => panic!("{key}: {other:?}"),
    };
    // Reasoning summaries are hidden by default, so the cards mount one row earlier.
    // The read tool finished, the downgraded third-party call failed.
    assert_eq!(badge("conversation/item-02:status"), (Tone::Success, "conversation.tool.done"));
    assert_eq!(badge("conversation/item-03:status"), (Tone::Danger, "conversation.tool.error"));
    // A failed turn says so in the catalog's words before the engine's detail.
    assert_eq!(badge("conversation/item-06:header"), (Tone::Danger, "conversation.turn-error"));
    assert!(
        matches!(tree.find("conversation/item-06:detail"), Some(Node::Text { text, .. }) if text == "工具服务暂时不可用")
    );
    let running = ViewProps {
        timeline: vec![TimelineItemView::ToolCard(ToolCardView {
            status: ToolStatusView::Running,
            ..downgraded_card()
        })],
        attachments: vec![AttachmentChipView {
            name: String::from("录音.m4a"), status: ChipStatus::TranscriptFailed
        }],
        ..ViewProps::new(None)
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
    let many: Vec<TimelineItemView> =
        (0..40).map(|index| TimelineItemView::AssistantText { text: format!("第 {index} 段") }).collect();
    let mut props = ViewProps { timeline: many, ..ViewProps::new(None) };
    let start_of = |props: &ViewProps| match view(props).find("conversation/timeline") {
        Some(Node::VirtualList { viewport_start, items, total_count, .. }) => {
            (*viewport_start, items.len(), *total_count)
        }
        other => panic!("{other:?}"),
    };
    assert_eq!(start_of(&props), (16, VIEWPORT_ROWS, 40));
    props.anchor = TimelineAnchor::Pinned { item: 5 };
    assert_eq!(start_of(&props), (5, VIEWPORT_ROWS, 40));
    // Pinned near the end keeps the window full.
    props.anchor = TimelineAnchor::Pinned { item: 39 };
    assert_eq!(start_of(&props), (16, VIEWPORT_ROWS, 40));
    assert_eq!(view(&props).validate(), Ok(()));

    // A row keeps its slot keys while it stays in view.
    let rt = runtime(&ViewProps { anchor: TimelineAnchor::Pinned { item: 5 }, ..props.clone() }, Locale::ZhCn);
    assert_eq!(element(&rt, "conversation/item-10:body").text.as_deref(), Some("第 10 段"));
    let rt = runtime(&ViewProps { anchor: TimelineAnchor::Pinned { item: 6 }, ..props }, Locale::ZhCn);
    assert_eq!(element(&rt, "conversation/item-10:body").text.as_deref(), Some("第 10 段"));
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
