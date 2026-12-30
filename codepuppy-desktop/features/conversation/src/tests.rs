//! The page of a chat as it is drawn and used: what a reader finds, what a press asks for.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::time::{SystemTime, UNIX_EPOCH};

use codepuppy_contracts::entities::{McpAppViewId, ProjectId};
use codepuppy_contracts::models::{ModelId, ModelSource, ProviderId, SelectedInvalidReason};
use codepuppy_contracts::session::{
    AnsweredQuestion, ChangedRow, FileFate, FoundLine, FoundPage, KeptIn, LineChange, NetLayer, StepFile, TaskState,
};
use codepuppy_ui::components::{
    AnswerFoot, CallLook, CommentCard, Mark, Picture, PictureRoute, QuestionBubble, Status, TurnStep, fold_key,
    markdown_table, menu_item_key, overlay_layer, popup_key, queued_menu_key,
};
use codepuppy_ui::host::{A11yNode, A11yRole, Cx, El, ElementInfo, Env, Runtime, col};
use codepuppy_ui::{
    DesktopTheme, NativeSlots, RenderContext, ThemeChoice, WindowParts, approval_part_key, render_node_in,
};

use super::*;

const LOG: &str = "conversation/root:log";
const ENTER: UiIntent = UiIntent::Command("conversation.send");
const HALT: UiIntent = UiIntent::Command("conversation.stop");

// ── what a chat has ─────────────────────────────────────────────────────────────────────────

fn text(words: &str) -> String {
    words.to_owned()
}

fn message(id: &str) -> MessageId {
    MessageId::new(id).unwrap()
}

/// What the user says with the message `id`. A turn begins with it.
fn asked(id: &str, words: &str) -> TimelineRowView {
    let part = PartId::new(format!("{id}:text:0")).unwrap();
    let item = TimelineItemView::UserText { text: text(words) };
    TimelineRowView { part, message: message(id), is_users: true, begins_turn: true, item }
}

/// The file `name` at `address`, with nothing to say about it.
fn file(address: &str, name: &str) -> AttachmentChipView {
    AttachmentChipView { url: text(address), name: text(name), ..AttachmentChipView::default() }
}

/// `file` as the part `part` of a message.
fn sent_as(part: &str, file: AttachmentChipView) -> AttachmentChipView {
    AttachmentChipView { part: Some(PartId::new(part).unwrap()), ..file }
}

/// `file`, which is the part `part` of the message `id`.
fn with_file(id: &str, part: &str, file: AttachmentChipView) -> TimelineRowView {
    let part = PartId::new(part).unwrap();
    let item = TimelineItemView::Attachment(sent_as(part.as_str(), file));
    TimelineRowView { part, message: message(id), is_users: true, begins_turn: false, item }
}

/// A picture of `size`, in one colour.
fn pictured(size: (u32, u32), file: AttachmentChipView) -> AttachmentChipView {
    let rgba = [40, 80, 200, 255].repeat((size.0 * size.1) as usize).into();
    let picture = Picture { width: size.0, height: size.1, rgba };
    AttachmentChipView { picture: Some(PictureView::Shown { picture, size }), ..file }
}

/// A part of the answer.
fn row(part: &str, item: TimelineItemView) -> TimelineRowView {
    let part = PartId::new(part).unwrap();
    TimelineRowView { part, message: message("msg_answer"), is_users: false, begins_turn: false, item }
}

fn said(part: &str, words: &str) -> TimelineRowView {
    row(part, TimelineItemView::AssistantText { text: text(words), is_streaming: false })
}

fn thought(part: &str, words: &str, is_streaming: bool) -> TimelineRowView {
    row(part, TimelineItemView::Reasoning { summary: text(words), time: TimeView::default(), is_streaming })
}

fn card(name: &str, source: ToolSourceView, about: Option<&str>, status: ToolStatusView) -> ToolCardView {
    ToolCardView {
        name: text(name),
        summary: about.map(text),
        file: None,
        purpose: None,
        error: None,
        cause: None,
        result: None,
        work_model: None,
        chat: None,
        install: None,
        progress: None,
        sign_in: None,
        is_remote: source == ToolSourceView::Cloud,
        source,
        status,
        time: TimeView::default(),
        picture: None,
        expanded: None,
        connector_calls: Vec::new(),
        tasks: Vec::new(),
        given: Vec::new(),
    }
}

/// The call `part` that has the cloud make a picture, which is as `standing` says.
fn made_picture(part: &str, standing: PictureStanding) -> TimelineRowView {
    let call = card("cloud_image_generate", ToolSourceView::Cloud, Some("一只橘猫"), ToolStatusView::Done);
    let picture = Some(Box::new(MadePictureView { prompt: text("一只橘猫"), standing }));
    row(part, TimelineItemView::ToolCard(ToolCardView { picture, ..call }))
}

/// Every way it can be with a picture.
fn standings() -> Vec<PictureStanding> {
    let picture = codepuppy_ui::components::Picture { width: 1, height: 1, rgba: vec![255; 4].into() };
    let digest = Some(codepuppy_contracts::primitives::Sha256Digest::from_bytes([0xab; 32]));
    let (why, help) = (Message::PictureKeptNetwork, Message::PictureKeptNetworkHelp);
    let refused =
        |why, help, is_about_money| PictureStanding::Refused { why, help, is_about_money, is_fault: !is_about_money };
    vec![
        PictureStanding::Made,
        PictureStanding::Fetched,
        PictureStanding::Saved { path: text("a.png"), picture: Some(picture), pixels: Some((1024, 768)), digest },
        PictureStanding::Saved { path: text("a.png"), picture: None, pixels: None, digest: None },
        PictureStanding::Kept { why, help, is_had: true },
        PictureStanding::Kept { why, help, is_had: false },
        refused(Message::PictureRefusedWallet, Message::PictureRefusedWalletHelp, true),
        refused(Message::PictureRefusedNetwork, Message::PictureRefusedNetworkHelp, false),
        PictureStanding::Cancelled,
        PictureStanding::Untold,
    ]
}

/// `card` once it failed because of `why`.
fn failed(why: &str, card: ToolCardView) -> ToolCardView {
    ToolCardView { status: ToolStatusView::Error, error: Some(Box::new(why.into())), ..card }
}

/// So many milliseconds that are over.
fn took(millis: i64) -> TimeView {
    TimeView { began: Some(UtcTimestamp::from_epoch_millis(0)), took: Some(millis) }
}

/// Began so many milliseconds ago and goes on.
fn since(millis: u128) -> TimeView {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis();
    let began = UtcTimestamp::from_epoch_millis(i64::try_from(now - millis).unwrap());
    TimeView { began: Some(began), took: None }
}

/// A finished call of a tool of ours.
fn used(part: &str, name: &str, about: &str) -> TimelineRowView {
    row(part, TimelineItemView::ToolCard(card(name, ToolSourceView::Builtin, Some(about), ToolStatusView::Done)))
}

fn running(part: &str, name: &str, about: &str) -> TimelineRowView {
    row(part, TimelineItemView::ToolCard(card(name, ToolSourceView::Builtin, Some(about), ToolStatusView::Running)))
}

/// A call of a tool of ours the user is asked about.
fn unallowed(part: &str, name: &str, about: &str) -> TimelineRowView {
    row(part, TimelineItemView::ToolCard(card(name, ToolSourceView::Builtin, Some(about), ToolStatusView::Waiting)))
}

/// All of the chat `ses_1` that has `rows`.
fn chat(rows: Vec<TimelineRowView>) -> ViewProps {
    let newest = rows.iter().rev().find(|row| row.is_users).map(|row| row.message.to_string());
    let mut props = ViewProps {
        title: Some(text("周报")),
        total_rows: rows.len(),
        timeline: rows,
        newest,
        ..ViewProps::new(Some(SessionId::new("ses_1").unwrap()))
    };
    let whole = TurnView { is_whole: true, ..TurnView::default() };
    props.turns = props.begin_turns().map(|row| (row.message.clone(), whole.clone())).collect();
    props
}

/// `props`, of which the turn `msg_1` left `files`.
fn left_behind(mut props: ViewProps, files: Vec<TurnFileView>) -> ViewProps {
    props.turns.get_mut(&message("msg_1")).unwrap().files = files;
    props
}

fn left(path: &str, much: Option<FileMuch>, opens: bool) -> TurnFileView {
    TurnFileView { path: text(path), name: text(path.rsplit('/').next().unwrap()), much, opens }
}

fn minutes() -> Vec<TurnFileView> {
    vec![left("out/会议纪要.docx", Some(FileMuch::Bytes(48_000)), true)]
}

/// A turn that thought, read, asked others and failed at one of them, and what it came to.
fn answered() -> Vec<TimelineRowView> {
    let lookup = card("lookup", ToolSourceView::Connector(text("飞书")), None, ToolStatusView::Done);
    let lookup = failed("没有权限", lookup);
    let search = card("web_search", ToolSourceView::Cloud, Some("会议纪要 模板"), ToolStatusView::Done);
    vec![
        asked("msg_1", "帮我总结这段会议录像"),
        with_file("msg_1", "msg_1:file-0", file("", "会议.mp4")),
        thought("think", "**先读文字稿**\n\n再按议题归纳", false),
        used("read_1", "read", "/Users/a/report/notes.md"),
        used("read_2", "read", "/Users/a/report/todo.md"),
        said("aside", "两份都读完了。"),
        row("search", TimelineItemView::ToolCard(search)),
        row("lookup", TimelineItemView::ToolCard(lookup)),
        said("answer", "会议有三个结论，见[纪要](https://example.com/notes)。"),
    ]
}

fn queued(id: &str, words: &str, delivery: PromptDelivery) -> QueuedPromptView {
    QueuedPromptView {
        id: InboxItemId::new(id).unwrap(),
        text: text(words),
        delivery,
        comments: 0,
        files: Vec::new(),
        tier: None,
        is_on_its_way: false,
        is_unsent: false,
        stays_in_old_engine: false,
    }
}

/// A turn that runs a command only after the user allows it, while more is typed and waits.
fn waiting_for_approval() -> ViewProps {
    let subject = ApprovalSubjectView {
        icon: IconName::Terminal,
        does: Some(Message::ApprovalRunsCommand),
        target: text("rm -rf build/"),
        from: AskerView::Own(Message::StepRanHere),
    };
    let mut rows = answered();
    rows.extend([asked("msg_2", "把旧的构建删掉"), unallowed("call", "bash", "rm -rf build/")]);
    ViewProps {
        execution: ExecutionView::Running,
        waits_for: Some(WaitsFor::Decision),
        queued: vec![
            queued("in_1", "顺便列出待办", PromptDelivery::Queue),
            queued("in_2", "已插入的一条", PromptDelivery::Steer),
        ],
        approval: Some(InlineApprovalView {
            title: text("运行 rm -rf build/"),
            source: None,
            scope_detail: String::new(),
            risk: RiskClassification::High,
            allow_always: true,
        }),
        approval_subject: Some(subject),
        draft: text("再加一张图表"),
        preedit: Some(text("tu")),
        attachments: vec![
            AttachmentChipView { status: ChipStatus::Transcribing, ..file("file:///访谈.mp3", "访谈.mp3") },
            file("file:///数据.csv", "数据.csv"),
        ],
        ..chat(rows)
    }
}

fn typed(words: &str) -> ViewProps {
    ViewProps { draft: text(words), ..chat(answered()) }
}

fn model(source: ModelSource, id: &str, unavailable: Option<SelectedInvalidReason>) -> ModelView {
    let is_platform = source == ModelSource::Platform;
    let provider_id = ProviderId::new(if is_platform { "codepuppy" } else { "mine" }).unwrap();
    ModelView {
        key: ModelKey { source, provider_id, model_id: ModelId::new(id).unwrap() },
        name: format!("模型 {id}"),
        supplier: (!is_platform).then(|| text("我的商家")),
        vendor: Some(text("deepseek")),
        thinks: true,
        price: is_platform.then(|| format!("{id} 的价格")),
        unavailable,
    }
}

fn efforts() -> Vec<ReasoningVariantId> {
    ["low", "high"].map(|level| ReasoningVariantId::new(level).unwrap()).to_vec()
}

// ── a window that shows it ──────────────────────────────────────────────────────────────────

struct Window {
    page: Node,
    locale: Locale,
    intents: Vec<UiIntent>,
    slots: NativeSlots,
}

fn window_view(window: &Window, cx: &mut Cx<Window>) -> El {
    window.slots.redrawn(cx.unix_ms());
    let theme = DesktopTheme::for_env(ThemeChoice::Light, cx.env(), 14);
    let catalog = I18nCatalog::new(window.locale);
    let context = RenderContext { catalog: &catalog, theme: &theme };
    let parts = WindowParts { selected: None, slots: Some(&window.slots) };
    let page = render_node_in(&window.page, context, parts, |window: &mut Window, intent| window.intents.push(intent));
    col().w_full().h_full().child(page).child(overlay_layer())
}

fn drawn(page: Node, locale: Locale, size: (f32, f32)) -> Runtime<Window> {
    let window = Window { page, locale, intents: Vec::new(), slots: NativeSlots::default() };
    let mut rt = Runtime::new(window, window_view, size, Env::new(false, 2.0));
    rt.set_wheel_glide(false);
    settle(&mut rt);
    rt
}

/// The page of `props`, high enough for all of a short chat.
fn runtime(props: &ViewProps) -> Runtime<Window> {
    assert_eq!(view(props).validate(), Ok(()));
    drawn(view(props), props.locale, (900.0, 1500.0))
}

fn settle(rt: &mut Runtime<Window>) {
    rt.frame(1.0 / 60.0);
    rt.settle_all();
    rt.frame(0.0);
}

fn find(rt: &Runtime<Window>, key: &str) -> Option<ElementInfo> {
    rt.elements().into_iter().find(|info| info.key.as_deref() == Some(key))
}

fn element(rt: &Runtime<Window>, key: &str) -> ElementInfo {
    find(rt, key).unwrap_or_else(|| panic!("no element {key}"))
}

/// What `key` is called, for a reader.
fn label(rt: &Runtime<Window>, key: &str) -> String {
    element(rt, key).label.unwrap_or_default()
}

/// What a reader finds under `key`.
fn read(rt: &Runtime<Window>, key: &str) -> A11yNode {
    let nodes = rt.accessibility_tree().nodes;
    let node = nodes.into_iter().map(|(_, node)| node).find(|node| node.author_id() == Some(key));
    node.unwrap_or_else(|| panic!("{key} is not in the accessibility tree"))
}

/// Whether `words` are drawn.
fn shows(rt: &Runtime<Window>, words: &str) -> bool {
    rt.elements().into_iter().any(|info| info.text.is_some_and(|drawn| drawn.contains(words)))
}

/// Presses `key`; what that sent, if anything.
fn press(rt: &mut Runtime<Window>, key: &str) -> Option<UiIntent> {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} not drawn"));
    rt.state.intents.clear();
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(rt);
    rt.state.intents.last().copied()
}

/// Presses `key`; what the page wants then.
fn does(rt: &mut Runtime<Window>, props: &ViewProps, key: &str) -> Option<FeatureAction> {
    press(rt, key).and_then(|intent| intent_action(props, intent))
}

fn choose(listbox: &'static str, index: usize) -> UiIntent {
    UiIntent::Choose { listbox, index }
}

// ── words ───────────────────────────────────────────────────────────────────────────────────

#[test]
fn every_state_is_well_formed_and_has_its_words_in_both_languages() {
    let going = |rows| ViewProps { execution: ExecutionView::Running, ..chat(rows) };
    let failed = vec![
        asked("msg_1", "你好"),
        row(
            "error",
            TimelineItemView::TurnError(TurnErrorView { message: text("额度用完了"), ..TurnErrorView::default() }),
        ),
    ];
    let kept =
        vec![row("kept", TimelineItemView::CompactionSummary { summary: text("前面谈了周报") }), said("a", "好")];
    let states = [
        ViewProps::new(None),
        chat(Vec::new()),
        ViewProps { history: HistoryView::Reading, ..chat(Vec::new()) },
        ViewProps { history: HistoryView::Unread, ..chat(Vec::new()) },
        chat(answered()),
        chat(failed),
        chat(kept),
        going(vec![asked("msg_1", "你好")]),
        going(vec![asked("msg_1", "你好"), thought("think", "想一想", true)]),
        going(vec![asked("msg_1", "搜一搜"), running("call", "websearch", "天气")]),
        waiting_for_approval(),
        ViewProps { execution: ExecutionView::Stopping, ..waiting_for_approval() },
        ViewProps { execution: ExecutionView::Disconnected { pending_reconcile: true }, ..typed("hi") },
        ViewProps { execution: ExecutionView::Disconnected { pending_reconcile: false }, ..typed("hi") },
        ViewProps { execution: ExecutionView::CutOff, ..cut_off() },
        ViewProps { submission: SubmissionState::Reconciling, ..typed("hi") },
        ViewProps { submission: SubmissionState::Refused, ..typed("hi") },
        ViewProps { submission: SubmissionState::Held, ..typed("hi") },
        ViewProps { submission: SubmissionState::Follows, ..typed("hi") },
        ViewProps { submission: SubmissionState::Rests, ..typed("hi") },
        ViewProps { choosing_tier: true, os_sandbox: false, ..typed("hi") },
        ViewProps { plan: PlanView { is_on: true, locked: Some(text("现在不行")) }, tier: None, ..typed("hi") },
        ViewProps { elicitation: Some(question()), ..chat(Vec::new()) },
        ViewProps { elicitation: Some(form()), ..chat(Vec::new()) },
        ViewProps { models: models_open(), ..typed("hi") },
        ViewProps { offers: Some(offers()), ..typed("/") },
        whole(),
        chat((0..).zip(standings()).map(|(at, how)| made_picture(&format!("call_{at}"), how)).collect()),
    ];
    for state in states {
        for locale in Locale::ALL {
            let props = ViewProps { locale, ..state.clone() };
            let page = view(&props);
            assert_eq!(page.validate(), Ok(()), "{props:?}");
            assert_eq!(I18nCatalog::new(locale).missing_keys(&page), Vec::<&str>::new(), "{locale:?}");
            if let Some(tools) = tools(&props) {
                assert_eq!(tools.validate(), Ok(()));
                assert_eq!(I18nCatalog::new(locale).missing_keys(&tools), Vec::<&str>::new(), "{locale:?}");
            }
        }
    }
}

// ── the first page ──────────────────────────────────────────────────────────────────────────

#[test]
fn the_first_page_greets_and_lets_the_user_say_where_the_chat_begins() {
    let folder = |path: &str, name: &str, is_default| FolderView {
        folder: CanonicalDirectory::new(path).unwrap(),
        name: text(name),
        is_default,
    };
    let folders = vec![folder("/Users/a/code-puppy", "code-puppy", true), folder("/Users/a/report", "report", false)];
    let (first, chosen) = (folders[0].folder.clone(), folders[1].folder.clone());
    let props = ViewProps { folder: Some(chosen), folder_name: text("report"), folders, ..ViewProps::new(None) };
    let mut rt = runtime(&props);
    let greeting = element(&rt, GREETING);
    assert_eq!((greeting.role, greeting.label.as_deref()), ("heading", Some("我们要处理什么？")));
    assert!(find(&rt, LOG).is_none() && find(&rt, CONTEXT_BUTTON).is_none(), "there is no chat yet");
    assert!(!shows(&rt, "请核对重要信息"), "what is said under the composer of a chat is not said here");

    // The folder of the page is marked, and another one is a press away.
    assert_eq!(press(&mut rt, FOLDER), None, "the list opens by itself");
    let rows = [0, 1].map(|index| read(&rt, &format!("{FOLDERS}#{index}")));
    assert_eq!(rows.each_ref().map(|row| row.label()), [Some("code-puppy,默认工作区"), Some("report")]);
    assert_eq!(rows.map(|row| format!("{:?}", row.toggled())), ["Some(False)", "Some(True)"]);
    let other = press(&mut rt, &format!("{FOLDERS}#0")).unwrap();
    assert_eq!(page_action(&props, other), Some(PageAction::OpenFolder(first)));
    assert!(find(&rt, &popup_key(FOLDER)).is_none(), "it closes with the choice");
    press(&mut rt, FOLDER);
    let open = press(&mut rt, &format!("{FOLDERS}#2")).unwrap();
    assert_eq!(page_action(&props, open), Some(PageAction::ChooseFolder));

    // A chat stays where it is.
    let props = ViewProps { folder_name: text("report"), folders: props.folders, ..chat(Vec::new()) };
    let mut rt = runtime(&props);
    assert_eq!(press(&mut rt, FOLDER), None);
    assert!(find(&rt, &popup_key(FOLDER)).is_none() && shows(&rt, "report"));
    assert_eq!(page_action(&props, other), None, "a press that comes too late moves nothing");
}

#[test]
fn a_chat_without_a_message_says_so_or_that_it_is_read_or_could_not_be() {
    let mut rt = runtime(&chat(Vec::new()));
    assert!(shows(&rt, "周报") && find(&rt, GREETING).is_none());
    assert!(shows(&rt, "这个会话还没有内容"));
    let unread = ViewProps { history: HistoryView::Unread, ..chat(Vec::new()) };
    rt = runtime(&unread);
    let again = press(&mut rt, READ_AGAIN).unwrap();
    assert_eq!(page_action(&unread, again), Some(PageAction::ReadAgain));
    let reading = ViewProps { history: HistoryView::Reading, ..chat(Vec::new()) };
    assert!(shows(&runtime(&reading), "正在读取对话…"));
    // What is there is shown whatever could not be read.
    let known = ViewProps { history: HistoryView::Unread, ..chat(answered()) };
    assert!(find(&runtime(&known), READ_AGAIN).is_none());
}

/// A turn that was cut off, and an engine that does not come back, are said with what to do next.
#[test]
fn a_chat_without_its_engine_says_how_it_goes_on() {
    let state = |execution| ViewProps { execution, ..typed("hi") };
    let page = state(ExecutionView::CutOff);
    let mut rt = runtime(&page);
    assert!(element(&rt, CUT_OFF).role == "status" && shows(&rt, "这一轮已中断"));
    assert_eq!(does(&mut rt, &page, "conversation/turn-msg_1:go-on"), Some(FeatureAction::GoOn));
    assert_eq!(does(&mut rt, &page, SEND), Some(FeatureAction::Send));
    assert!(find(&rt, STOP).is_none() && find(&rt, READ_AGAIN).is_none());
    let next = SendingView {
        message: message("msg_2"),
        text: text("接着做"),
        comments: Vec::new(),
        attachments: Vec::new(),
        waits: false,
        goes_on: false,
    };
    let sent = ViewProps { sending: vec![next], submission: SubmissionState::Sending, ..page };
    assert!(find(&runtime(&sent), CUT_OFF).is_none(), "the next one is not cut off");
    let mut theirs = state(ExecutionView::CutOff);
    theirs.turns.get_mut(&message("msg_1")).unwrap().is_stopped_by_user = true;
    let rt = runtime(&theirs);
    assert!(shows(&rt, "已由你停止") && !shows(&rt, "这一轮已中断"), "its engine was gone right after the press");

    // While another one is still tried there is nothing to press.
    let rt = runtime(&state(ExecutionView::Disconnected { pending_reconcile: true }));
    assert!(find(&rt, "conversation/syncing").is_some() && find(&rt, READ_AGAIN).is_none());
    let given_up = state(ExecutionView::Disconnected { pending_reconcile: false });
    let unread = ViewProps { history: HistoryView::Unread, ..chat(Vec::new()) };
    for page in [&given_up, &ViewProps { execution: given_up.execution, ..unread }] {
        let mut rt = runtime(page);
        assert!(element(&rt, OUT_OF_REACH).role == "alert" && shows(&rt, "本地引擎没能恢复，对话都还在，可以再试一次"));
        assert!(find(&rt, "conversation/syncing").is_none());
        let is_button = |info: &ElementInfo| info.key.as_deref() == Some(READ_AGAIN);
        assert_eq!(rt.elements().into_iter().filter(is_button).count(), 1, "the way back stands there once");
        let again = press(&mut rt, READ_AGAIN).unwrap();
        assert_eq!(page_action(page, again), Some(PageAction::ReadAgain));
    }
}

#[test]
fn a_message_on_its_way_is_a_message_of_the_chat_at_once() {
    let attachments = vec![file("file:///报价.csv", "报价.csv")];
    let sending = SendingView {
        message: message("msg_new"),
        text: text("改成从配置读取"),
        comments: Vec::new(),
        attachments: vec![sent_as("msg_new:file:0", file("file:///报价.csv", "报价.csv"))],
        waits: false,
        goes_on: false,
    };
    let draft = ViewProps {
        draft: text("改成从配置读取"),
        attachments,
        submission: SubmissionState::Sending,
        newest: Some(text("msg_new")),
        sending: vec![sending],
        ..ViewProps::new(None)
    };
    let rt = runtime(&draft);
    assert!(find(&rt, GREETING).is_none(), "it is no first page any more");
    let bubble = item_key(&PartId::new("msg_new:text:0").unwrap());
    assert_eq!(element(&rt, &format!("{bubble}:body")).text.as_deref(), Some("改成从配置读取"));
    assert_eq!(label(&rt, "conversation/turn-msg_new:steps"), "正在思考");
    let composer = |page: &ViewProps| {
        view(page).component::<codepuppy_ui::components::ComposerSurface>(COMPOSER).unwrap().value.clone()
    };
    assert_eq!(composer(&draft), "改成从配置读取", "nobody knows yet whether the engine takes it");
    let files =
        |rt: &Runtime<Window>| rt.elements().iter().filter(|info| info.label.as_deref() == Some("报价.csv")).count();
    assert_eq!(files(&rt), 2, "in the chat and in the composer");
    // What it calls asks the user before the chat has anything of it.
    let waits_for = Some(WaitsFor::Decision);
    let asks = ViewProps { waits_for, execution: ExecutionView::Running, ..draft.clone() };
    let line = label(&runtime(&asks), "conversation/turn-msg_new:steps");
    assert!(line.starts_with("等待你的决定"), "{line}");

    // Its bubble and its file have the same keys when the engine has it.
    let sent = item_key(&PartId::new("msg_new:file:0").unwrap());
    assert!(find(&rt, &sent).is_some());
    let arrived = with_file("msg_new", "msg_new:file:0", file("", "报价.csv"));
    let arrived = chat(vec![asked("msg_new", "改成从配置读取"), arrived]);
    let rt = runtime(&ViewProps { execution: ExecutionView::Running, ..arrived });
    assert_eq!(element(&rt, &format!("{bubble}:body")).text.as_deref(), Some("改成从配置读取"));
    assert!(find(&rt, &sent).is_some());
    assert_eq!(label(&rt, "conversation/turn-msg_new:steps"), "正在思考");
}

// ── the turns ───────────────────────────────────────────────────────────────────────────────

#[test]
fn what_a_turn_did_stands_behind_one_line_over_its_answer() {
    let props = chat(answered());
    let mut rt = runtime(&props);
    let steps = "conversation/turn-msg_1:steps";
    assert_eq!(label(&rt, steps), "已处理 4 步 1 步没成功");
    assert!(shows(&rt, "会议有三个结论") && !shows(&rt, "两份都读完了"), "what was said in passing is no answer");
    assert_eq!(read(&rt, "conversation/item-msg_1:text:0").role(), A11yRole::Article);
    let file = element(&rt, "conversation/item-msg_1:file-0");
    assert_eq!((file.role, file.label.as_deref()), ("listitem", Some("会议.mp4")));
    let upper = |rt: &Runtime<Window>, key: &str| element(rt, key).rect[1];
    assert!(upper(&rt, steps) < upper(&rt, "conversation/item-answer:body"));

    // It opens to a line for each kind of step, and each of them to what there is to know.
    assert_eq!(press(&mut rt, steps), None);
    let lines = ["think", "read_1:group", "search", "lookup"];
    let lines = lines.map(|line| label(&rt, &format!("conversation/item-{line}")));
    assert_eq!(lines, ["思考 先读文字稿", "读取 2 个文件", "搜索 会议纪要 模板 云端", "飞书 lookup 没成功"].map(text));
    assert!(shows(&rt, "两份都读完了"));
    press(&mut rt, "conversation/item-read_1:group");
    assert!(shows(&rt, "notes.md") && shows(&rt, "todo.md"));
    press(&mut rt, "conversation/item-lookup");
    assert!(shows(&rt, "没有权限") && shows(&rt, "第三方 · 本机"), "why it failed, and whose it is");
    press(&mut rt, "conversation/item-search");
    assert!(shows(&rt, "Code Puppy 云 · 云端"));
}

/// A picture stands under the answer of its turn, with what can be done with it as it is and nothing else.
#[test]
fn a_picture_stands_in_its_turn_with_what_can_be_done_with_it() {
    use PicturePress::{FetchAgain, Open, SaveCopy, TopUp, View};
    let every = [("view", View), ("save", SaveCopy), ("open", Open), ("again", FetchAgain), ("top-up", TopUp)];
    let wanted: [&[PicturePress]; 10] =
        [&[], &[], &[View, SaveCopy, Open], &[], &[FetchAgain], &[], &[TopUp], &[], &[], &[]];
    let card = "conversation/item-call_1:picture";
    for (standing, wanted) in standings().into_iter().zip(wanted) {
        let is_told = standing != PictureStanding::Untold;
        let rows = vec![asked("msg_1", "画一张"), made_picture("call_1", standing.clone()), said("answer", "画好了")];
        let props = chat(rows);
        let mut rt = runtime(&props);
        assert_eq!((find(&rt, card).is_some(), shows(&rt, "一只橘猫")), (is_told, is_told), "{standing:?}");
        if is_told {
            let upper = |key: &str| element(&rt, key).rect[1];
            assert!(upper("conversation/item-answer:body") < upper(card), "{standing:?}");
        }
        for (name, press) in every {
            let key = format!("{card}:{name}");
            let part = PartId::new("call_1").unwrap();
            let does = find(&rt, &key).and_then(|_| does(&mut rt, &props, &key));
            let offered = wanted.contains(&press).then_some(FeatureAction::Picture { part, press });
            assert_eq!(does, offered, "{name} of {standing:?}");
        }
    }
}

/// Two turns: one that lists a folder, reads what is not there and another file for a while, and one that goes on.
fn timed() -> ViewProps {
    let step = |part: &str, name: &str, about: &str, time| {
        let step = card(name, ToolSourceView::Builtin, Some(about), ToolStatusView::Done);
        (row(part, TimelineItemView::Attachment(file("", ""))), { ToolCardView { time, ..step } })
    };
    let put = |(row, card)| TimelineRowView { item: TimelineItemView::ToolCard(card), ..row };
    let thought = |part: &str, words: &str, millis| {
        let item = TimelineItemView::Reasoning { summary: text(words), time: took(millis), is_streaming: false };
        row(part, item)
    };
    let (listed, list) = step("list", "shell", "ls", took(900));
    let (missed, miss) = step("miss", "read", "/work/weekly/todo.txt", took(40));
    let props = chat(vec![
        asked("msg_1", "看看周报文件夹"),
        thought("think_1", "**先看有什么**", 1400),
        thought("think_2", "再读一份", 1200),
        put((listed, ToolCardView { purpose: Some(text("列出文件夹里的文件")), ..list })),
        put((missed, failed("File not found: /work/weekly/todo.txt", miss))),
        put(step("page_1", "webfetch", "https://example.com/a", took(3000))),
        put(step("page_2", "webfetch", "https://example.com/b", took(12_300))),
        said("aside", "有两份。"),
        put(step("slow", "grep", "周报", took(65_000))),
        said("answer", "一共两份。"),
        asked("msg_2", "再看一遍"),
    ]);
    let first = TurnView {
        time: took(72_900),
        hour: Some(text("11:59")),
        agent: Some(AgentView::Tier(PermissionTier::Auto)),
        provider: Some(text("deepseek")),
        model: Some(text("DeepSeek V4 Flash")),
        tokens: Some(24_000),
        kept: Some(72),
        is_whole: true,
        is_stopped_by_user: false,
        files_go_again: false,
        files: Vec::new(),
    };
    let second = TurnView { hour: Some(text("12:03")), time: since(61_500), ..TurnView::default() };
    let turns = BTreeMap::from([(message("msg_1"), first), (message("msg_2"), second)]);
    ViewProps { execution: ExecutionView::Running, turns, ..props }
}

#[test]
fn a_turn_says_how_long_it_and_its_steps_took() {
    let mut rt = runtime(&timed());
    let steps = "conversation/turn-msg_1:steps";
    assert_eq!(label(&rt, steps), "已处理 5 步 1 步没成功 1 分 12 秒");
    press(&mut rt, steps);
    let line = |rt: &Runtime<Window>, line: &str| label(rt, &format!("conversation/item-{line}"));
    let lines = ["think_1", "list", "miss", "page_1:group", "slow"].map(|part| line(&rt, part));
    // Thoughts say it always and to the nearest second, the others only when it was long.
    let expected = [
        "思考 3 秒 先看有什么",
        "运行 列出文件夹里的文件",
        "读取 todo.txt 没成功",
        "打开网页 2 次 12 秒",
        "查找内容 周报 1 分 5 秒",
    ];
    assert_eq!(lines, expected.map(text));
    press(&mut rt, "conversation/item-page_1:group");
    assert_eq!(
        ["page_1", "page_2"].map(|part| line(&rt, part)),
        ["打开网页 example.com/a", "打开网页 example.com/b 12 秒"]
    );
    // What the model says a command is for stands in for the command, which is behind it.
    press(&mut rt, "conversation/item-list");
    assert!(shows(&rt, "$ ls"));
    press(&mut rt, "conversation/item-miss");
    let words: Vec<String> = rt.elements().into_iter().filter_map(|info| info.text).collect();
    let behind = ["/work/weekly/todo.txt", "File not found: /work/weekly/todo.txt"];
    assert!(behind.iter().all(|behind| words.iter().any(|words| words == behind)), "{words:?}");
}

/// `card` with what it gave.
fn gave(result: StepResult, card: ToolCardView) -> ToolCardView {
    ToolCardView { result: Some(Box::new(result)), ..card }
}

/// The words of what is open on the page.
fn words(rt: &Runtime<Window>) -> Vec<String> {
    rt.elements().into_iter().filter_map(|info| info.text).collect()
}

#[test]
fn a_command_opens_to_what_it_wrote_and_says_the_code_it_ended_with() {
    let done = |about: &str| card("shell", ToolSourceView::Builtin, Some(about), ToolStatusView::Done);
    let wrote = |text: &str, exit| StepResult::Wrote { text: text.into(), exit };
    let call = |part: &str, card| row(part, TimelineItemView::ToolCard(card));
    let mut rt = runtime(&chat(vec![
        asked("msg_1", "测一下"),
        call("ok", gave(wrote("a.txt\nb.txt", Some(0)), done("ls"))),
        said("aside", "再测一次。"),
        call("test", gave(wrote("3 pass\n1 fail", Some(1)), done("bun test"))),
        said("answer", "有一条没过。"),
    ]));
    press(&mut rt, "conversation/turn-msg_1:steps");
    let line = |line: &str| label(&rt, &format!("conversation/item-{line}"));
    assert_eq!([line("ok"), line("test")], ["运行 ls", "运行 bun test 退出 1"].map(text));
    press(&mut rt, "conversation/item-ok");
    press(&mut rt, "conversation/item-test");
    let words = words(&rt);
    for wanted in ["$ ls\na.txt\nb.txt", "$ bun test\n3 pass\n1 fail"] {
        assert!(words.iter().any(|words| words == wanted), "{wanted} in {words:?}");
    }
}

#[test]
fn a_step_that_changed_files_opens_to_what_it_changed() {
    let row_of = |change, number, words: &str| ChangedRow::Line {
        change,
        old: (change == LineChange::Removed).then_some(number),
        new: (change == LineChange::Added).then_some(number),
        text: words.into(),
    };
    let rows = [row_of(LineChange::Removed, 7, "周一"), row_of(LineChange::Added, 7, "周二")];
    let list = Excerpt { all: rows.into(), first: 2, is_cut: false };
    let changed = |rows| StepResult::Changed { rows, added: 1, removed: 1 };
    let file = |path: &str, fate| StepFile { path: text(path), fate: Some(fate) };
    let files = [file("a.md", (FileFate::Modified, 2, 1)), file("b.md", (FileFate::Added, 4, 0))];
    let files = StepResult::Files(Excerpt { all: files.into(), first: 2, is_cut: false });
    let written = StepResult::Written { path: text("~/周报.md"), text: "# 周报".into(), lines: 1 };
    let step = |part: &str, name: &str, about: Option<&str>, result| {
        let done = card(name, ToolSourceView::Builtin, about, ToolStatusView::Done);
        row(part, TimelineItemView::ToolCard(gave(result, done)))
    };
    let mut rt = runtime(&chat(vec![
        asked("msg_1", "改成周二"),
        step("edit", "edit", Some("plan.md"), changed(Some(list))),
        step("patch", "patch", None, files),
        step("write", "write", Some("周报.md"), written),
        said("aside", "还有一份。"),
        step("huge", "edit", Some("data.json"), changed(None)),
        said("answer", "改好了。"),
    ]));
    press(&mut rt, "conversation/turn-msg_1:steps");
    let line = |line: &str| label(&rt, &format!("conversation/item-{line}"));
    let lines = ["edit", "patch", "write", "huge"].map(line);
    let expected = ["编辑 plan.md +1 −1", "修改 2 个文件 +6 −1", "写入 周报.md +1", "编辑 data.json +1 −1"];
    assert_eq!(lines, expected.map(text));
    for part in ["edit", "patch", "write", "huge"] {
        press(&mut rt, &format!("conversation/item-{part}"));
    }
    let words = words(&rt);
    for wanted in ["周一", "周二", "a.md", "b.md", "~/周报.md", "# 周报", "改动过大，不在此内联展示"]
    {
        assert!(words.iter().any(|words| words == wanted), "{wanted} in {words:?}");
    }
}

#[test]
fn a_question_that_was_answered_says_what_the_user_chose_and_opens_to_all_there_was() {
    let question = |question: &str, options: &[(&str, bool)], own: &[&str]| AnsweredQuestion {
        question: text(question),
        options: options.iter().map(|(words, is_chosen)| (text(words), *is_chosen)).collect(),
        own: own.iter().map(|own| text(own)).collect(),
    };
    let step = |part: &str, about: &str, all: Vec<AnsweredQuestion>| {
        let done = card("question", ToolSourceView::Builtin, Some(about), ToolStatusView::Done);
        row(part, TimelineItemView::ToolCard(gave(StepResult::Answers(all.into()), done)))
    };
    let wordy = "先写结果，".repeat(20);
    let mut rt = runtime(&chat(vec![
        asked("msg_1", "写周报"),
        step(
            "both",
            "给谁看？",
            vec![
                question("给谁看？", &[("负责人", true), ("项目组", true), ("所有人", false)], &[]),
                question("什么时候要？", &[("周五", false)], &[]),
            ],
        ),
        said("aside", "好的。"),
        step("own", "怎么写？", vec![question("怎么写？", &[], &[&wordy])]),
        said("answer", "写好了。"),
    ]));
    press(&mut rt, "conversation/turn-msg_1:steps");
    assert_eq!(label(&rt, "conversation/item-both"), "问了你 给谁看？ 你选了 负责人、项目组");
    let own = label(&rt, "conversation/item-own");
    assert!(own.starts_with("问了你 怎么写？ 你选了 先写结果") && own.ends_with('…'), "{own}");
    for part in ["both", "own"] {
        press(&mut rt, &format!("conversation/item-{part}"));
    }
    let words = words(&rt);
    for wanted in ["给谁看？", "负责人", "项目组", "所有人", "什么时候要？", "周五", &wordy] {
        assert!(words.iter().any(|words| words == wanted), "{wanted} in {words:?}");
    }
}

#[test]
fn a_search_opens_to_what_it_found_and_a_page_opens_from_there() {
    let file = |path: &str| StepFile { path: text(path), fate: None };
    let files = |all: Vec<StepFile>| StepResult::Files(Excerpt { first: all.len(), all: all.into(), is_cut: false });
    let hit = 0.."预算".len();
    let line = FoundLine::Line { number: 12, text: "预算表".into(), hits: Vec::from([hit]) };
    let lines = [FoundLine::File(text("~/计划.md")), line];
    let lines = StepResult::Lines(Excerpt { all: lines.into(), first: 2, is_cut: false });
    let page = |number: usize| FoundPage {
        url: format!("https://example.com/{number}?a=b"),
        title: (number != 1).then(|| format!("第 {number} 页")),
        address: format!("https://example.com/{number}"),
        host: text("example.com"),
    };
    let pages: Vec<FoundPage> = (0..10).map(page).collect();
    let pages = StepResult::Pages(Excerpt { all: pages.into(), first: 8, is_cut: false });
    let step = |part: &str, name: &str, about: &str, result| {
        let done = card(name, ToolSourceView::Builtin, Some(about), ToolStatusView::Done);
        row(part, TimelineItemView::ToolCard(gave(result, done)))
    };
    let props = chat(vec![
        asked("msg_1", "查一下预算"),
        step("glob", "glob", "**/*.md", files(vec![file("docs/计划.md")])),
        step("none", "glob", "**/*.xls", files(Vec::new())),
        step("grep", "grep", "预算", lines),
        step("web", "websearch", "预算 模板", pages),
        said("answer", "查到了。"),
    ]);
    let mut rt = runtime(&props);
    press(&mut rt, "conversation/turn-msg_1:steps");
    press(&mut rt, "conversation/item-glob:group");
    let line = |line: &str| label(&rt, &format!("conversation/item-{line}"));
    assert_eq!(
        ["glob", "none", "grep", "web"].map(line),
        ["查找文件 **/*.md", "查找文件 **/*.xls 没找到", "查找内容 预算", "搜索 预算 模板"]
    );
    for part in ["glob", "grep", "web"] {
        press(&mut rt, &format!("conversation/item-{part}"));
    }
    let shown = words(&rt);
    for wanted in ["docs/计划.md", "~/计划.md", ":12", "预算表", "第 0 页", "https://example.com/1"] {
        assert!(shown.iter().any(|words| words == wanted), "{wanted} in {shown:?}");
    }
    assert!(!shown.iter().any(|words| words == "第 8 页"));
    let third = "conversation/item-web:detail-0:page-2";
    let opened = does(&mut rt, &props, third);
    assert_eq!(opened, Some(FeatureAction::OpenLink(text("https://example.com/2?a=b"))));
    // What is long scrolls in its place, and the way to the rest is under it.
    let (x, y) = rt.find(third).unwrap();
    rt.wheel(x, y, -2_000.0);
    settle(&mut rt);
    press(&mut rt, "conversation/item-web:detail-0:all");
    assert!(shows(&rt, "第 9 页"), "{:?}", words(&rt));
}

/// A step leads to the file it wrote and to the chat of the subagent it sent out, whatever is in the name of the file.
#[test]
fn a_step_leads_to_the_file_it_wrote_and_to_the_chat_it_began() {
    let used = |part: &str, name: &str, file: Option<&str>, status| {
        let called = card(name, ToolSourceView::Builtin, Some("docs/what it says.md"), status);
        row(part, TimelineItemView::ToolCard(ToolCardView { file: file.map(text), ..called }))
    };
    let mut task = card("subagent", ToolSourceView::Builtin, Some("核对数字"), ToolStatusView::Done);
    task.chat = Some(Box::new(SessionId::new("ses_child").unwrap()));
    let props = chat(vec![
        asked("msg_1", "改一下"),
        used("edit", "edit", Some("docs/100%  #1?.md"), ToolStatusView::Done),
        used("write", "write", Some("/work/out.md"), ToolStatusView::Error),
        used("read", "read", None, ToolStatusView::Done),
        row("task", TimelineItemView::ToolCard(task)),
        used("lost", "subagent", None, ToolStatusView::Error),
        said("answer", "好了"),
    ]);
    let mut rt = runtime(&props);
    press(&mut rt, "conversation/turn-msg_1:steps");
    // Calls of one kind stand behind one line.
    press(&mut rt, "conversation/item-task:group");
    let mut leads = |part: &str| {
        press(&mut rt, &format!("conversation/item-{part}"));
        let open = rt.elements().into_iter().filter_map(|info| info.key).find(|key| key.ends_with(":open"))?;
        assert!(open.starts_with(&format!("conversation/item-{part}:")), "{open}");
        let found = Some((label(&rt, &open), does(&mut rt, &props, &open).unwrap()));
        press(&mut rt, &format!("conversation/item-{part}"));
        found
    };
    let file = |link: &str| Some((text("在面板打开"), FeatureAction::OpenLink(text(link))));
    assert_eq!(leads("edit"), file("./docs/100%25  %231%3F.md"));
    assert_eq!(leads("write"), file("/work/out.md"));
    assert_eq!(leads("read"), None);
    let child = FeatureAction::OpenChat(SessionId::new("ses_child").unwrap());
    assert_eq!(leads("task"), Some((text("打开子会话"), child)));
    assert_eq!(leads("lost"), None, "nobody was sent out");
}

/// `McpToolBlock` of the released client: the button stands on the step that failed, while the connector wants a sign-in.
#[test]
fn a_step_that_could_not_use_its_connector_has_the_button_that_signs_in_to_it() {
    let notes = || ToolSourceView::Connector(text("Notes"));
    let of = |scope, part: &str| {
        let package = PackageId::new("acme:notes").unwrap();
        Some(Box::new(StepSignIn::Package { package, scope, part: text(part) }))
    };
    let own = InstallScope::Project { project_id: ProjectId::new("shop").unwrap() };
    let step = |part: &str, card: ToolCardView| row(part, TimelineItemView::ToolCard(card));
    let wants = |sign_in, card: ToolCardView| ToolCardView { sign_in, ..failed("401", card) };
    let props = chat(vec![
        asked("msg_1", "记一条"),
        step(
            "first",
            wants(of(InstallScope::Global, "mcp:notes"), card("note_add", notes(), None, ToolStatusView::Done)),
        ),
        step("other", failed("no such note", card("note_get", notes(), None, ToolStatusView::Done))),
        step("own", wants(of(own.clone(), "mcp:board"), card("card_add", notes(), None, ToolStatusView::Done))),
        said("answer", "没记成。"),
    ]);
    let mut rt = runtime(&props);
    press(&mut rt, "conversation/turn-msg_1:steps");
    let mut offers = |part: &str| {
        press(&mut rt, &format!("conversation/item-{part}"));
        let act = rt.elements().into_iter().filter_map(|info| info.key).find(|key| key.ends_with(":act"));
        let found = act.map(|act| {
            assert!(act.starts_with(&format!("conversation/item-{part}:")), "{act}");
            assert_eq!(label(&rt, &act), "登录");
            press(&mut rt, &act).and_then(|intent| page_action(&props, intent)).unwrap()
        });
        press(&mut rt, &format!("conversation/item-{part}"));
        found
    };
    let asks = |sign_in: Option<Box<StepSignIn>>| Some(PageAction::SignInConnector(*sign_in.unwrap()));
    assert_eq!(offers("first"), asks(of(InstallScope::Global, "mcp:notes")));
    assert_eq!(offers("other"), None, "it failed at something else");
    assert_eq!(offers("own"), asks(of(own, "mcp:board")), "the one of the project, by its own part");
}

/// A turn whose engine ended while three calls ran and one waited for the user, after one that was done.
fn cut_off() -> ViewProps {
    let gone = |part: &str, name: &str, about: &str, status| {
        row(part, TimelineItemView::ToolCard(card(name, ToolSourceView::Builtin, Some(about), status)))
    };
    let call = |part: &str, name: &str, about: &str| gone(part, name, about, ToolStatusView::Unknown);
    let rows = vec![
        asked("msg_1", "构建一下"),
        used("read_1", "read", "/work/a.md"),
        call("read_2", "read", "/work/b.md"),
        call("read_3", "read", "/work/c.md"),
        call("make", "bash", "make"),
        gone("deploy", "bash", "make deploy", ToolStatusView::NotRun),
    ];
    ViewProps { execution: ExecutionView::CutOff, ..chat(rows) }
}

/// A call of a connector that goes on with `tasks` and has these views.
fn connected(tasks: Vec<TaskView>, views: &[(&str, bool)]) -> ViewProps {
    let view = |call: &str| PreviewResourceRef::McpAppView { view_id: McpAppViewId::new(call).unwrap() };
    let calls = views.iter().map(|(call, has_view)| ConnectorCallView {
        call: text(call),
        connector: text("drawing"),
        tool: format!("draw-{call}"),
        icon: None,
        view: has_view.then(|| view(call)),
    });
    let source = ToolSourceView::Connector(text("飞书"));
    let step =
        ToolCardView { connector_calls: calls.collect(), tasks, ..card("draw", source, None, ToolStatusView::Done) };
    chat(vec![asked("msg_1", "画出来"), row("step", TimelineItemView::ToolCard(step)), said("answer", "好了")])
}

/// A step about a tool of a connector has the icon of that tool. A script that used two has none that is for all of it.
#[test]
fn a_step_shows_the_icon_of_the_tool_it_is_about() {
    let icon = Picture { width: 1, height: 1, rgba: vec![1; 4].into() };
    let shown = |tools: &[&str]| {
        let mut props = connected(Vec::new(), &[("c1", false), ("c2", false)][..tools.len()]);
        let TimelineItemView::ToolCard(card) = &mut props.timeline[1].item else { panic!("the step") };
        for (call, tool) in card.connector_calls.iter_mut().zip(tools) {
            (call.tool, call.icon) = (text(tool), Some(icon.clone()));
        }
        view(&props).component::<TurnStep>("conversation/item-step").unwrap().picture.clone()
    };
    assert_eq!(shown(&["draw"]), Some(icon.clone()));
    assert_eq!(shown(&["draw", "draw"]), Some(icon.clone()));
    assert_eq!(shown(&["draw", "note"]), None);
}

fn task(id: &str, state: TaskStateView) -> TaskView {
    let tool = text("draw-c1");
    let is_ending = state == TaskStateView::Cancelling;
    TaskView { id: text(id), tool, state, is_ending, percent: None, detail: None, result: None, made: Vec::new() }
}

#[test]
fn a_call_that_goes_on_says_how_far_it_is_and_can_be_ended() {
    let shown = |task: TaskView| {
        let props = connected(vec![task], &[("c1", false)]);
        let mut rt = runtime(&props);
        press(&mut rt, "conversation/turn-msg_1:steps");
        (rt, props)
    };
    let cancel = "conversation/item-step:task-0:cancel";
    let (mut rt, props) =
        shown(TaskView { percent: Some(40), detail: Some(text("第 2 页")), ..task("k/t", TaskStateView::Working) });
    assert!(shows(&rt, "draw-c1 · 进度 40% · 第 2 页"));
    assert!(find(&rt, "conversation/item-step:task-0:progress").is_some());
    assert_eq!(does(&mut rt, &props, cancel), Some(FeatureAction::CancelTask(text("k/t"))));
    for (state, words) in [
        (TaskStateView::Working, "正在后台处理…"),
        (TaskStateView::NeedsInput, "等待你补充信息"),
        (TaskStateView::Reconnecting, "正在重新连接…"),
        (TaskStateView::NeedsSignIn, "需要重新登录该服务"),
        (TaskStateView::NotCancelled, "没能取消，请再试一次"),
    ] {
        let (mut rt, props) = shown(task("k/t", state));
        assert_eq!(label(&rt, "conversation/item-step:task-0:words"), format!("draw-c1 · {words}"));
        assert!(does(&mut rt, &props, cancel).is_some(), "{state:?}");
    }
    let (mut rt, props) = shown(task("k/t", TaskStateView::Cancelling));
    assert_eq!(label(&rt, cancel), "正在取消…");
    assert_eq!(does(&mut rt, &props, cancel), None, "it is asked once");
    let waits = TaskView { is_ending: true, ..task("k/t", TaskStateView::Reconnecting) };
    let (mut rt, props) = shown(waits);
    assert_eq!(label(&rt, "conversation/item-step:task-0:words"), "draw-c1 · 正在重新连接…", "that is why it waits");
    assert_eq!((label(&rt, cancel).as_str(), does(&mut rt, &props, cancel)), ("正在取消…", None));
    // A press that was on its way as the button changed asks for nothing more.
    let late = choose(CONNECTOR_TASKS, turns::mark(&PartId::new("step").unwrap()));
    assert_eq!(intent_action(&props, late), None);

    // It is over: what came of it is there, and nothing is left to end.
    let made = vec![text("图.svg")];
    let (rt, _) =
        shown(TaskView { result: Some(text("三页都画好了")), made, ..task("k/t", TaskStateView::Done) });
    assert!(["已完成", "三页都画好了", "图.svg"].iter().all(|words| shows(&rt, words)));
    assert!(find(&rt, cancel).is_none());
    let (rt, _) = shown(TaskView { detail: Some(text("纸用完了")), ..task("k/t", TaskStateView::Failed) });
    assert!(shows(&rt, "未能完成 · 纸用完了") && find(&rt, cancel).is_none());
    let (rt, _) = shown(task("k/t", TaskStateView::Lost));
    assert!(shows(&rt, "已结束，没有拿到结果") && find(&rt, cancel).is_none(), "nobody could end it");
    let (rt, _) = shown(task("k/t", TaskStateView::Cancelled));
    assert!(shows(&rt, "已取消") && find(&rt, cancel).is_none());
}

/// The user sees what still goes on and ends it without opening anything, also where several calls stand in one line.
/// Once it is over it stands with its call.
#[test]
fn what_still_goes_on_stands_under_the_steps_and_folds_with_its_call_when_it_is_over() {
    let shown = |state: TaskStateView| {
        let draw = |tasks| ToolCardView {
            tasks,
            ..card("draw", ToolSourceView::Connector(text("飞书")), None, ToolStatusView::Done)
        };
        let step = |part: &str, tasks| row(part, TimelineItemView::ToolCard(draw(tasks)));
        let steps = [step("step_1", Vec::new()), step("step_2", vec![task("k/t", state)]), step("step_3", Vec::new())];
        let props = chat([asked("msg_1", "画出来")].into_iter().chain(steps).chain([said("answer", "好了")]).collect());
        (runtime(&props), props)
    };
    let [words, cancel] = ["words", "cancel"].map(|part| format!("conversation/item-step_2:task-0:{part}"));
    let (mut rt, props) = shown(TaskStateView::Working);
    assert!(find(&rt, "conversation/item-step_1:group").is_none(), "the steps are folded");
    assert_eq!(label(&rt, &words), "draw-c1 · 正在后台处理…");
    assert_eq!(does(&mut rt, &props, &cancel), Some(FeatureAction::CancelTask(text("k/t"))));
    press(&mut rt, "conversation/turn-msg_1:steps");
    press(&mut rt, "conversation/item-step_1:group");
    let cards = rt.elements().into_iter().filter(|info| info.key.as_deref() == Some(cancel.as_str())).count();
    assert_eq!(cards, 1, "it is there once");

    let (mut rt, _) = shown(TaskStateView::Done);
    assert!(find(&rt, &words).is_none() && !shows(&rt, "已完成"));
    press(&mut rt, "conversation/turn-msg_1:steps");
    press(&mut rt, "conversation/item-step_1:group");
    assert!(find(&rt, &words).is_some() && shows(&rt, "已完成"));
}

#[test]
fn a_call_with_a_view_opens_it_and_a_script_says_which_is_which() {
    let view = |call: &str| {
        let view_id = McpAppViewId::new(call).unwrap();
        Some(FeatureAction::OpenPreview(PreviewResourceRef::McpAppView { view_id }))
    };
    let props = connected(Vec::new(), &[("c1", true)]);
    let mut rt = runtime(&props);
    press(&mut rt, "conversation/turn-msg_1:steps");
    assert_eq!(label(&rt, "conversation/item-step:view-0"), "打开交互视图");
    assert_eq!(does(&mut rt, &props, "conversation/item-step:view-0"), view("c1"));

    let props = connected(Vec::new(), &[("c1", true), ("c2", false), ("c3", true)]);
    let mut rt = runtime(&props);
    press(&mut rt, "conversation/turn-msg_1:steps");
    assert!(find(&rt, "conversation/item-step:view-1").is_none(), "one without a view has nothing to open");
    assert_eq!(label(&rt, "conversation/item-step:view-2"), "打开交互视图 · draw-c3");
    assert_eq!(does(&mut rt, &props, "conversation/item-step:view-2"), view("c3"));
}

/// Nobody says of a call that went with its engine that it failed, nor that it is done.
#[test]
fn a_call_nobody_knows_the_end_of_says_so() {
    let mut rt = runtime(&cut_off());
    let steps = "conversation/turn-msg_1:steps";
    assert_eq!(label(&rt, steps), "已处理 5 步", "none of them failed for all that is known");
    press(&mut rt, steps);
    let line = |rt: &Runtime<Window>, line: &str| label(rt, &format!("conversation/item-{line}"));
    let lines = ["read_1", "read_2:group", "make", "deploy"].map(|part| line(&rt, part));
    let expected = ["读取 a.md", "读取 2 个文件 结果未知", "运行 make 结果未知", "运行 make deploy 未执行"];
    assert_eq!(lines, expected.map(text));
    press(&mut rt, "conversation/item-read_2:group");
    assert_eq!(line(&rt, "read_3"), "读取 c.md 结果未知");
}

#[test]
fn what_goes_on_says_since_when_and_only_while_its_turn_does() {
    let clock = |rt: &Runtime<Window>, key: &str| find(rt, &format!("{key}:clock")).and_then(|info| info.text);
    let (steps, call) = ("conversation/turn-msg_2:steps", "conversation/item-call");
    let props = timed();
    assert!(clock(&runtime(&props), steps).unwrap().starts_with("1:0"), "before the first step");
    let mut rows = props.timeline.clone();
    let runs = card("bash", ToolSourceView::Builtin, Some("bun test"), ToolStatusView::Running);
    rows.push(row("call", TimelineItemView::ToolCard(ToolCardView { time: since(45_500), ..runs.clone() })));
    let props = ViewProps { total_rows: rows.len(), timeline: rows, ..props };
    let rt = runtime(&props);
    assert!(clock(&rt, steps).unwrap().starts_with("第 1 步 · 1:0"), "{:?}", clock(&rt, steps));
    assert!(clock(&rt, call).unwrap().starts_with("已等 0:4"), "{:?}", clock(&rt, call));
    // The user is waited for, not the call. One beside it goes on.
    let mut rows = props.timeline.clone();
    if let Some(TimelineItemView::ToolCard(call)) = rows.last_mut().map(|row| &mut row.item) {
        call.status = ToolStatusView::Waiting;
    }
    rows.push(row("other", TimelineItemView::ToolCard(ToolCardView { time: since(45_500), ..runs })));
    let (total_rows, waits_for) = (rows.len(), Some(WaitsFor::Decision));
    let rt = runtime(&ViewProps { total_rows, timeline: rows, waits_for, ..props.clone() });
    assert_eq!((clock(&rt, steps), clock(&rt, call)), (None, None));
    assert!(clock(&rt, "conversation/item-other").unwrap().starts_with("已等 0:4"));
    // A call that never said that it ended does not run for ever.
    let given_up = ExecutionView::Disconnected { pending_reconcile: false };
    for execution in [ExecutionView::Idle, ExecutionView::CutOff, given_up] {
        let mut rt = runtime(&ViewProps { execution, ..props.clone() });
        press(&mut rt, steps);
        assert_eq!((clock(&rt, steps), clock(&rt, call)), (None, None), "{execution:?}");
    }
}

#[test]
fn a_turn_says_when_it_was_asked_and_who_answered() {
    let rt = runtime(&timed());
    assert_eq!(label(&rt, "conversation/turn-msg_2:begins"), "12:03 · 新一轮");
    assert!(shows(&rt, "自动 · DeepSeek V4 Flash · 11:59"), "under the question");
    for words in ["D", "自动", "DeepSeek V4 Flash", "高", "用量 2.4万"] {
        assert!(rt.elements().iter().any(|info| info.text.as_deref() == Some(words)), "{words} under the answer");
    }
    assert_eq!(label(&rt, "conversation/turn-msg_1:foot:kept"), "缓存命中 72%");
    assert!(find(&rt, "conversation/turn-msg_2:foot").is_none(), "nobody answered yet");
    let answered_by = |agent, locale| {
        let turn = TurnView { agent: Some(agent), ..timed().turns[&message("msg_1")].clone() };
        let turns = BTreeMap::from([(message("msg_1"), turn)]);
        let words = runtime(&ViewProps { turns, locale, ..timed() }).elements();
        move |under: &str, foot: &str| {
            [under, foot].iter().all(|said| words.iter().any(|info| info.text.as_deref() == Some(said)))
        }
    };
    let reviewer = || AgentView::Named(text("reviewer"));
    assert!(answered_by(reviewer(), Locale::ZhCn)("发往 reviewer · DeepSeek V4 Flash · 11:59", "reviewer"));
    assert!(answered_by(reviewer(), Locale::EnUs)("To reviewer · DeepSeek V4 Flash · 11:59", "reviewer"));
    assert!(answered_by(AgentView::Plan, Locale::ZhCn)("计划 · DeepSeek V4 Flash · 11:59", "计划"));
    let free = AgentView::Tier(PermissionTier::FullUnsandboxed);
    assert!(answered_by(free, Locale::ZhCn)("全部批准 · DeepSeek V4 Flash · 11:59", "全部批准"));
}

/// All that was said in a turn is copied from the line under it, also what was said between two steps.
#[test]
fn the_whole_answer_of_a_turn_is_copied() {
    let copied = |rows: Vec<TimelineRowView>| {
        let page = view(&chat(rows));
        page.component::<AnswerFoot>("conversation/turn-msg_1:foot").map(|foot| foot.text.clone())
    };
    let whole = "两份都读完了。\n\n会议有三个结论，见[纪要](https://example.com/notes)。";
    assert_eq!(copied(answered()).as_deref(), Some(whole));
    // A turn that only did something has the line, without anything to copy.
    let done = vec![asked("msg_1", "建个文件夹"), used("made", "bash", "mkdir a")];
    assert_eq!(copied(done).as_deref(), Some(""));
    assert_eq!(copied(vec![asked("msg_1", "建个文件夹")]), None, "nothing was made");
}

/// What is sent while the engine starts or a turn runs stands in the chat with its text and says that it waits. The
/// turn that runs goes on.
#[test]
fn a_message_that_waits_stands_in_the_chat_and_says_so() {
    let waiting = |number: usize| SendingView {
        message: message(&format!("msg_{number}")),
        text: format!("第 {number} 条"),
        comments: Vec::new(),
        attachments: Vec::new(),
        waits: true,
        goes_on: false,
    };
    let bubble = |page: &ViewProps, number: usize| {
        let key = item_key(&PartId::new(format!("msg_{number}:text:0")).unwrap());
        let bubble = view(page).component::<codepuppy_ui::components::QuestionBubble>(&key).unwrap().clone();
        (bubble.text, bubble.meta)
    };
    let mark = || Some(Message::ConversationWaitsToGo.into());
    let starts =
        ViewProps { sending: vec![waiting(7), waiting(8)], submission: SubmissionState::Held, ..chat(Vec::new()) };
    assert_eq!([7, 8].map(|number| bubble(&starts, number)), [(text("第 7 条"), mark()), (text("第 8 条"), mark())]);
    let rt = runtime(&starts);
    assert!(shows(&rt, "等待发送") && find(&rt, "conversation/turn-msg_7:steps").is_none());

    let runs = ViewProps { execution: ExecutionView::Running, ..chat(vec![asked("msg_1", "看看")]) };
    let both = ViewProps { sending: vec![waiting(7)], ..runs.clone() };
    let steps = "conversation/turn-msg_1:steps";
    assert_eq!(label(&runtime(&both), steps), label(&runtime(&runs), steps));
    assert_eq!(bubble(&both, 7), (text("第 7 条"), mark()));
}

/// A message that called something is one like any other: with its files and its comments, and it can be written again.
#[test]
fn a_message_that_called_something_says_so() {
    let call = QuestionCall { look: CallLook::Command, name: text("review"), said: text("the last commit") };
    let comments =
        vec![SentComment { path: text("b.rs"), line: 3, text: text("x"), note: text("改名"), is_outdated: false }];
    let item = TimelineItemView::Called { call: call.clone(), made: text("Look at the last commit."), comments };
    let props = chat(vec![
        TimelineRowView { item, ..asked("msg_1", "") },
        with_file("msg_1", "msg_1:file-0", file("", "日志.txt")),
        said("answer", "好"),
    ]);
    let page = view(&props);
    page.validate().unwrap();
    let key = item_key(&PartId::new("msg_1:text:0").unwrap());
    let question = page.component::<QuestionBubble>(&key).unwrap();
    assert_eq!((question.call.as_ref(), &*question.text), (Some(&call), "Look at the last commit."));
    assert!(page.component::<CommentCard>(&format!("{key}:comment-0")).is_some());
    let (_, _, edit) = question.edit.as_ref().unwrap();
    assert_eq!(intent_action(&props, *edit), Some(FeatureAction::EditMessage(message("msg_1"))));
    let rt = runtime(&props);
    assert!(label(&rt, "conversation/item-msg_1:file-0").contains("日志.txt"));
}

/// A message of files alone can be written again as well, as long as one of them can go out once more.
#[test]
fn a_message_of_files_alone_is_edited_while_one_can_go_again() {
    let sent = TimelineRowView { begins_turn: true, ..with_file("msg_1", "msg_1:file-0", file("", "日志.txt")) };
    let key = format!("{}:files", item_key(&sent.part));
    let mut props = chat(vec![sent, said("answer", "好")]);
    let edit = |props: &ViewProps| view(props).component::<QuestionBubble>(&key).unwrap().edit.clone();
    assert_eq!(edit(&props), None, "nothing would be left to edit");

    props.turns.get_mut(&message("msg_1")).unwrap().files_go_again = true;
    let (_, _, press) = edit(&props).unwrap();
    assert_eq!(intent_action(&props, press), Some(FeatureAction::EditMessage(message("msg_1"))));

    props.moving = true;
    assert_eq!((edit(&props), intent_action(&props, press)), (None, None), "it goes back already");
}

/// The comments that went with a message stand in it, each with its place, its line and all of what was written. A
/// message that is nothing but comments is one like any other.
#[test]
fn the_comments_that_went_with_a_message_stand_in_it() {
    let comment = |path: &str, line, note: &str| SentComment {
        path: text(path),
        line,
        text: text("let timeout = 3;"),
        note: text(note),
        is_outdated: line == 9,
    };
    let commented = |id: &str, words: &str, comments: &[SentComment]| {
        let item = TimelineItemView::Commented { text: text(words), comments: comments.to_vec() };
        TimelineRowView { item, ..asked(id, "") }
    };
    let both = [comment("src/net/a.rs", 42, "太短了\n从配置里读"), comment("b.rs", 9, "为什么？")];
    let alone = [comment("b.rs", 3, "改名")];
    let props = chat(vec![
        commented("msg_1", "看一下", &both),
        with_file("msg_1", "msg_1:file-0", file("", "日志.txt")),
        said("answer", "好"),
        commented("msg_2", "", &alone),
    ]);
    let page = view(&props);
    page.validate().unwrap();
    // They are seen from the press on, also where nothing else was written, and the bubble is the same once it arrived.
    for (id, words, comments, label) in
        [("msg_3", "再看", &both[..], "2 条审查评论"), ("msg_4", "", &alone[..], "1 条审查评论")]
    {
        let sending = SendingView {
            message: message(id),
            text: text(words),
            comments: comments.to_vec(),
            attachments: Vec::new(),
            waits: true,
            goes_on: false,
        };
        let page = view(&ViewProps { sending: vec![sending], ..props.clone() });
        page.validate().unwrap();
        let key = item_key(&PartId::new(format!("{id}:text:0")).unwrap());
        let question = page.component::<QuestionBubble>(&key).unwrap();
        assert_eq!((&*question.text, question.comments.clone()), (words, Some(text(label).into())), "on its way");
        let shown = page.component::<CommentCard>(&format!("{key}:comment-0")).unwrap();
        assert_eq!(shown.comment, comments[0]);
    }
    for (id, words, comments, label) in
        [("msg_1", "看一下", &both[..], "2 条审查评论"), ("msg_2", "", &alone[..], "1 条审查评论")]
    {
        let key = item_key(&PartId::new(format!("{id}:text:0")).unwrap());
        let question = page.component::<QuestionBubble>(&key).unwrap();
        assert_eq!((&*question.text, question.comments.clone()), (words, Some(text(label).into())));
        for (at, comment) in comments.iter().enumerate() {
            let card = page.component::<CommentCard>(&format!("{key}:comment-{at}")).unwrap();
            assert_eq!(&card.comment, comment);
        }
        let (_, _, edit) = question.edit.as_ref().unwrap();
        assert_eq!(intent_action(&props, *edit), Some(FeatureAction::EditMessage(message(id))));
    }
    let rt = runtime(&props);
    assert!(label(&rt, "conversation/item-msg_1:file-0").contains("日志.txt"), "the files are there as before");
}

#[test]
fn every_question_but_the_first_of_a_chat_begins_under_a_line() {
    let begins = |number: usize| format!("conversation/turn-msg_{number}:begins");
    let whole = long(3, TimelineAnchor::FollowTail);
    let rt = runtime(&whole);
    assert!(find(&rt, &begins(0)).is_none(), "nothing stands before it");
    assert_eq!([1, 2].map(|number| label(&rt, &begins(number))), ["新一轮"; 2]);
    // What is before the turns on the page counts too.
    let part = ViewProps { first_row: 2, timeline: whole.timeline[2..].to_vec(), ..whole.clone() };
    assert!(find(&runtime(&part), &begins(1)).is_some());
    let sending = SendingView {
        message: message("msg_3"),
        text: text("再来"),
        comments: Vec::new(),
        attachments: Vec::new(),
        waits: false,
        goes_on: false,
    };
    let next = ViewProps { sending: vec![sending.clone()], ..whole };
    assert_eq!(label(&runtime(&next), &begins(3)), "新一轮");
    let first = ViewProps { sending: vec![sending], ..chat(Vec::new()) };
    assert!(find(&runtime(&first), &begins(3)).is_none());
}

#[test]
fn a_tool_is_told_by_what_it_does_and_one_of_somebody_else_by_whose_it_is() {
    let done = |part: &str, name: &str, source, about| {
        row(part, { TimelineItemView::ToolCard(card(name, source, about, ToolStatusView::Done)) })
    };
    let props = chat(vec![
        asked("msg_1", "看看"),
        used("a", "bash", "ls -la"),
        used("b", "webfetch", "https://example.com/a"),
        used("c", "skill", "excel"),
        done("d", "cloud_dispatch", ToolSourceView::Cloud, Some("画图")),
        done("e", "memory", ToolSourceView::Bundled, None),
        done("f", "fetch_doc", ToolSourceView::Connector(String::new()), None),
        done("g", "lint", ToolSourceView::Plugin, None),
        done("h", "mystery", ToolSourceView::Unknown, None),
        said("answer", "看过了。"),
    ]);
    let mut rt = runtime(&props);
    press(&mut rt, "conversation/turn-msg_1:steps");
    let lines: Vec<String> = "abcdefgh".chars().map(|part| label(&rt, &format!("conversation/item-{part}"))).collect();
    let expected = [
        "运行 ls -la",
        "打开网页 example.com/a",
        "使用技能 excel",
        "下发云端任务 画图 云端",
        "Code Puppy 内置 memory",
        "第三方工具 fetch_doc",
        "第三方插件 lint",
        "mystery",
    ];
    assert_eq!(lines, expected.map(text));
    press(&mut rt, "conversation/item-a");
    assert!(shows(&rt, "$ ls -la"), "a command is shown as it is typed");
    // Nothing of what goes in and out of the tool of somebody else is shown here.
    press(&mut rt, "conversation/item-f");
    assert!(shows(&rt, I18nCatalog::new(Locale::ZhCn).text(Message::StepHiddenConnector)));
}

#[test]
fn a_running_turn_says_what_it_does_now() {
    let now = |rows: Vec<TimelineRowView>| {
        let rows = [asked("msg_1", "查一查")].into_iter().chain(rows).collect();
        let rt = runtime(&ViewProps { execution: ExecutionView::Running, ..chat(rows) });
        label(&rt, "conversation/turn-msg_1:steps")
    };
    assert_eq!(now(Vec::new()), "正在思考");
    assert_eq!(now(vec![thought("t", "**比较两种做法**\n先看第一种", true)]), "正在思考 比较两种做法 第 1 步");
    assert_eq!(now(vec![used("a", "read", "/a/b.md"), running("b", "bash", "ls")]), "正在运行命令 第 2 步");
    assert_eq!(now(vec![running("b", "websearch", "a"), running("c", "websearch", "b")]), "正在搜索 2 个问题 第 1 步");
    assert_eq!(now(vec![running("b", "grep", "a"), running("c", "grep", "b")]), "正在查找内容 2 项 第 1 步");
    let other = card("lookup", ToolSourceView::Plugin, None, ToolStatusView::Running);
    assert_eq!(now(vec![row("d", TimelineItemView::ToolCard(other))]), "正在调用 lookup 第 1 步");

    // The steps fold when the answer begins, and there is no line under an answer that goes on.
    let rows = vec![
        asked("msg_1", "查一查"),
        used("a", "read", "/a/b.md"),
        row("answer", TimelineItemView::AssistantText { text: text("查到了"), is_streaming: true }),
    ];
    let mut props = ViewProps { execution: ExecutionView::Running, ..chat(rows) };
    let rt = runtime(&props);
    assert_eq!(label(&rt, "conversation/turn-msg_1:steps"), "已处理 1 步");
    assert!(find(&rt, "conversation/turn-msg_1:foot:copy").is_none());
    props.execution = ExecutionView::Idle;
    assert!(find(&runtime(&props), "conversation/turn-msg_1:foot:copy").is_some());
}

#[test]
fn a_running_turn_that_is_held_up_says_why_until_it_is_stopped() {
    let rows = vec![asked("msg_1", "查一查"), used("a", "read", "/a/b.md")];
    let why = Some(Message::AccountUnreachable);
    let held = ViewProps { execution: ExecutionView::Running, held_up_by: why, ..chat(rows) };
    let says = |props: &ViewProps| label(&runtime(props), "conversation/turn-msg_1:steps");
    assert_eq!(says(&held), "账户服务暂时连不上，请检查网络后重试");
    // Folding the steps (or auto-folding once answering starts) must still show why the turn waits.
    let mut folded = runtime(&held);
    press(&mut folded, "conversation/turn-msg_1:steps");
    assert_eq!(label(&folded, "conversation/turn-msg_1:steps"), "账户服务暂时连不上，请检查网络后重试");
    let answering = ViewProps {
        timeline: vec![asked("msg_1", "查一查"), used("a", "read", "/a/b.md"), said("ans", "正在写")],
        ..held.clone()
    };
    assert_eq!(says(&answering), "账户服务暂时连不上，请检查网络后重试");
    assert_eq!(says(&ViewProps { held_up_by: None, ..held.clone() }), "正在思考 第 1 步");
    assert_eq!(says(&ViewProps { execution: ExecutionView::Stopping, ..held.clone() }), "正在思考 第 1 步");
    assert_eq!(says(&ViewProps { execution: ExecutionView::Idle, ..held }), "已处理 1 步");
}

#[test]
fn a_turn_that_waits_for_the_user_says_for_what_and_only_the_last_one_does() {
    let props = waiting_for_approval();
    let rt = runtime(&props);
    let catalog = I18nCatalog::new(Locale::ZhCn);
    let hint = catalog.text(Message::ConversationWaitsDecisionHint);
    assert_eq!(label(&rt, "conversation/turn-msg_2:steps"), format!("等待你的决定 {hint}"));
    assert_eq!(label(&rt, "conversation/item-call"), "运行 rm -rf build/ 等你批准", "the call it is about says so");
    assert_eq!(label(&rt, "conversation/turn-msg_1:steps"), "已处理 4 步 1 步没成功");

    // The card may be put aside, and one that is there may be about something else than the turn.
    let aside = ViewProps { approval: None, approval_subject: None, ..props.clone() };
    assert_eq!(label(&runtime(&aside), "conversation/turn-msg_2:steps"), format!("等待你的决定 {hint}"));
    let mut rows = answered();
    rows.extend([asked("msg_2", "把旧的构建删掉"), running("call", "bash", "rm -rf build/")]);
    let other = ViewProps { waits_for: None, timeline: rows, ..props.clone() };
    assert_eq!(label(&runtime(&other), "conversation/turn-msg_2:steps"), "正在运行命令 第 1 步");
    assert_eq!(label(&runtime(&other), "conversation/item-call"), "运行 rm -rf build/ 运行中");

    let waits_for = Some(WaitsFor::Answer);
    let asks = ViewProps { waits_for, elicitation: Some(question()), ..aside };
    let hint = catalog.text(Message::ConversationWaitsAnswerHint);
    assert_eq!(label(&runtime(&asks), "conversation/turn-msg_2:steps"), format!("等你回答 {hint}"));
}

#[test]
fn a_turn_that_broke_off_says_so_before_it_says_why() {
    let error = |message: &str| {
        row("error", TimelineItemView::TurnError(TurnErrorView { message: text(message), ..TurnErrorView::default() }))
    };
    let broken = vec![asked("msg_1", "你好"), said("answer", "先看"), error("工具服务暂时不可用")];
    let rt = runtime(&chat(broken));
    let notice = element(&rt, "conversation/item-error");
    assert_eq!(notice.role, "alert");
    assert!(shows(&rt, "这轮回复没有完成") && shows(&rt, "工具服务暂时不可用"));
    assert!(shows(&rt, "先看") && find(&rt, "conversation/turn-msg_1:foot:copy").is_none(), "it is no whole answer");
    // Without a reason nothing is made up.
    assert!(shows(&runtime(&chat(vec![asked("msg_1", "你好"), error("")])), "这轮回复没有完成"));
}

/// The words of the released client for what is wrong, and beside them what helps. The words of the service stand
/// behind a line for whoever builds something.
#[test]
fn a_turn_that_failed_says_what_is_wrong_and_offers_what_helps() {
    let failed = |cause, own_key| TurnErrorView {
        message: text("Payment Required"),
        code: text("provider.quota 402"),
        cause: Some(cause),
        own_key,
        returns: Some(text("12月3日 21:30")),
    };
    let page = |action| FeatureAction::Page(action);
    let models = || ("models", "换模型", page(PageAction::ToggleModels));
    let settings = || ("settings", "去设置", page(PageAction::OpenSettings));
    let plan = |is_weekly, returns| FailureCause::Plan { is_weekly, returns };
    let returns = Some(UtcTimestamp::from_epoch_millis(1_796_304_600_000));
    let cases = [
        (
            failed(FailureCause::Money, false),
            "余额或会员不足",
            vec![("top-up", "充值", page(PageAction::TopUp)), models()],
        ),
        (failed(FailureCause::Money, true), "余额或会员不足", vec![models()]),
        (
            failed(plan(true, returns), false),
            "7 天会员额度已用完，将于 12月3日 21:30 恢复",
            vec![("pay-over", "开启余额扣费", page(PageAction::PayOver))],
        ),
        (
            failed(FailureCause::SignIn, false),
            "登录状态或 API 密钥无效",
            vec![("sign-in", "重新登录", page(PageAction::SignIn)), settings()],
        ),
        (failed(FailureCause::SignIn, true), "登录状态或 API 密钥无效", vec![settings()]),
        (
            failed(FailureCause::ChatFull, false),
            "对话太长",
            vec![("new-chat", "新对话", FeatureAction::NewChat), models()],
        ),
        (failed(FailureCause::TooOften, false), "请求太频繁，稍后再试", vec![]),
    ];
    let error = "conversation/item-error";
    for (failed, says, ways) in cases {
        let props = chat(vec![asked("msg_1", "你好"), row("error", TimelineItemView::TurnError(failed))]);
        let mut rt = runtime(&props);
        assert!(shows(&rt, says) && !shows(&rt, "Payment Required"), "{says}");
        let offered = rt.elements().into_iter().filter_map(|info| info.key);
        let offered = offered.filter(|key| key.starts_with(error) && !key.ends_with("around")).count();
        assert_eq!(offered, ways.len() + 2, "{says}: the notice, the line of the details and what helps");
        for (way, words, wants) in ways {
            let key = format!("{error}:{way}");
            assert_eq!((label(&rt, &key).as_str(), does(&mut rt, &props, &key)), (words, Some(wants)));
        }
        press(&mut rt, &format!("{error}:behind"));
        assert_eq!(read(&rt, &format!("{error}:behind")).label(), Some("开发者详情"));
        assert!(shows(&rt, "provider.quota 402 · Payment Required"));
    }
    // What nobody offers any more does nothing.
    let gone = chat(vec![asked("msg_1", "你好"), said("answer", "好了")]);
    assert_eq!(intent_action(&gone, UiIntent::Command("conversation.failure.top-up")), None);
}

/// Where the connection failed says more than that it did, for a turn and for a step of one.
#[test]
fn a_connection_that_failed_says_where_and_what_was_not_allowed_says_that() {
    let net = |layer, host: Option<&str>| FailureCause::Net { layer, host: host.map(text) };
    let of_turn = |cause| {
        let failed = TurnErrorView { message: text("fetch failed"), cause: Some(cause), ..TurnErrorView::default() };
        runtime(&chat(vec![asked("msg_1", "你好"), row("error", TimelineItemView::TurnError(failed))]))
    };
    let kept_in = |why| FailureCause::KeptIn { site: text("example.com:443"), why };
    for (cause, says) in [
        (net(NetLayer::Tcp, Some("api.example.com")), "连不上 api.example.com，稍后重试"),
        (net(NetLayer::Dns, None), "解析不了 对方服务器，检查网络或代理软件后重试"),
        (FailureCause::BrokeOff, "连接中途断开了"),
        (kept_in(Some(KeptIn::ByTheUser)), "你拒绝了连接 example.com:443。"),
        (kept_in(None), "example.com:443 不在本应用允许访问的地址名单里"),
    ] {
        let rt = of_turn(cause);
        assert!(shows(&rt, "这轮回复没有完成") && shows(&rt, says) && !shows(&rt, "fetch failed"), "{says}");
    }

    let call = |part: &str, name: &str, source, cause| {
        let card = ToolCardView {
            cause: Some(cause),
            ..failed("the words of the tool", card(name, source, Some("https://example.com"), ToolStatusView::Error))
        };
        row(part, TimelineItemView::ToolCard(card))
    };
    let stranger = ToolSourceView::Connector(text("notes"));
    let mut asked_nobody = call("ask", "find", stranger, FailureCause::NotAnswered);
    if let TimelineItemView::ToolCard(card) = &mut asked_nobody.item {
        (card.summary, card.error) = (None, None);
    }
    let props = chat(vec![
        asked("msg_1", "查一下"),
        call("net", "webfetch", ToolSourceView::Builtin, net(NetLayer::Timeout, Some("example.com"))),
        said("between", "再看"),
        call("kept", "webfetch", ToolSourceView::Builtin, kept_in(None)),
        asked_nobody,
        said("answer", "没查到。"),
    ]);
    let mut rt = runtime(&props);
    press(&mut rt, "conversation/turn-msg_1:steps");
    assert!(label(&rt, "conversation/item-ask").ends_with(" 没等到你批准"), "{}", label(&rt, "conversation/item-ask"));
    press(&mut rt, "conversation/item-net");
    assert!(shows(&rt, "等待 example.com 超时，稍后重试") && shows(&rt, "the words of the tool"));
    press(&mut rt, "conversation/item-net");
    press(&mut rt, "conversation/item-kept");
    assert!(shows(&rt, "网络策略拦下了这次请求") && !shows(&rt, "the words of the tool"));
    press(&mut rt, "conversation/item-ask");
    assert!(shows(&rt, "审批已超时，未获批准") && shows(&rt, "请在权限规则中配置允许"));
}

/// An answer that a later try of the same turn gave is one, whatever went wrong before.
#[test]
fn a_turn_whose_next_try_answered_did_not_fail_and_a_try_says_which_it_is() {
    let error = TimelineItemView::TurnError(TurnErrorView { message: text("overloaded"), ..TurnErrorView::default() });
    let error = TimelineRowView { message: message("msg_first"), ..row("error", error) };
    let made_up_for = chat(vec![asked("msg_1", "你好"), error, said("answer", "好了")]);
    let rt = runtime(&made_up_for);
    assert!(shows(&rt, "好了") && !shows(&rt, "这轮回复没有完成"));

    let retries = |cause| ViewProps {
        execution: ExecutionView::Running,
        retries: Some(RetryView { attempt: 2, cause }),
        ..chat(vec![asked("msg_1", "你好")])
    };
    let says = |props: &ViewProps| label(&runtime(props), "conversation/turn-msg_1:steps");
    let layer = NetLayer::ConnectTimeout;
    let slow = retries(Some(FailureCause::Net { layer, host: Some(text("api.example.com")) }));
    assert_eq!(says(&slow), "正在重试 · 第 2 次 · 连接超时");
    assert_eq!(says(&retries(None)), "正在重试 · 第 2 次 · 上次请求没有成功");
    let over = runtime(&ViewProps { execution: ExecutionView::Idle, ..slow });
    assert!(find(&over, "conversation/turn-msg_1:steps").is_none() && !shows(&over, "正在重试"));
}

/// A turn that was stopped says by whom and goes on with a press, which says nothing in the name of the user. Only the
/// last one of a chat that rests does.
#[test]
fn a_turn_that_was_stopped_goes_on_with_a_press_and_without_a_bubble() {
    let stopped = |part: &str, by_user| TimelineRowView {
        message: message(part),
        ..row(part, TimelineItemView::Stopped { by_user })
    };
    let rows = vec![
        asked("msg_1", "写一篇"),
        said("half", "从前"),
        stopped("end_1", true),
        asked("msg_2", "再写一篇"),
        stopped("end_2", false),
    ];
    let props = chat(rows.clone());
    let mut rt = runtime(&props);
    let notice = |rt: &Runtime<Window>, part: &str| element(rt, &format!("conversation/item-{part}"));
    assert_eq!(notice(&rt, "end_1").role, "status");
    assert!(shows(&rt, "已由你停止") && shows(&rt, "这一轮已中断") && shows(&rt, "从前"));
    assert!(find(&rt, "conversation/turn-msg_1:go-on").is_none(), "that one is long over");
    let go_on = "conversation/turn-msg_2:go-on";
    assert_eq!((label(&rt, go_on).as_str(), does(&mut rt, &props, go_on)), ("继续生成", Some(FeatureAction::GoOn)));
    let whole = TurnView { is_whole: true, ..TurnView::default() };
    let turns = ["msg_1", "msg_2"].map(|id| (message(id), whole.clone()));
    let over = runtime(&ViewProps { turns: BTreeMap::from(turns), ..props.clone() });
    assert!(find(&over, "conversation/turn-msg_1:foot").is_some(), "what was said until then can be copied");
    assert!(find(&over, "conversation/turn-msg_2:foot").is_none());
    let command = UiIntent::Command(GO_ON_COMMAND);
    for busy in [
        ViewProps { execution: ExecutionView::Running, ..props.clone() },
        ViewProps { checkpoint: Some(CheckpointView { discards: None, detail: None }), ..props.clone() },
        ViewProps { total_rows: 9, ..props.clone() },
    ] {
        assert!(find(&runtime(&busy), go_on).is_none());
        assert_eq!(intent_action(&busy, command), None);
    }

    // Until the engine has it, and then, nothing stands there but what is done.
    let (sent, said_of_it) = (message("msg_3"), text("继续"));
    let sending = SendingView {
        message: sent,
        text: said_of_it,
        comments: Vec::new(),
        attachments: Vec::new(),
        waits: false,
        goes_on: true,
    };
    let on_its_way = ViewProps { sending: vec![sending], execution: ExecutionView::Running, ..props.clone() };
    let mut rows = rows;
    let goes_on = TimelineRowView { is_users: true, begins_turn: true, ..row("go", TimelineItemView::GoesOn) };
    rows.extend([TimelineRowView { message: message("msg_3"), ..goes_on }, said("rest", "，有一座山")]);
    let went_on = chat(rows);
    for props in [&on_its_way, &went_on] {
        let rt = runtime(props);
        assert!(find(&rt, "conversation/turn-msg_3").is_some());
        assert!(
            find(&rt, "conversation/turn-msg_3:begins").is_none() && !words(&rt).iter().any(|words| words == "继续")
        );
        assert!(find(&rt, "conversation/item-go").is_none() && find(&rt, "conversation/item-msg_3:text:0").is_none());
    }
    assert!(shows(&runtime(&went_on), "，有一座山"));
    assert_eq!(intent_action(&went_on, command), None, "it is whole now");
}

/// What went wrong for a moment is tried again with a press, and an answer that was cut off goes on.
#[test]
fn a_turn_that_failed_is_tried_again_where_that_helps() {
    let offers = |cause| {
        let failed = TurnErrorView { cause, ..TurnErrorView::default() };
        let props = chat(vec![asked("msg_1", "你好"), row("error", TimelineItemView::TurnError(failed))]);
        let mut rt = runtime(&props);
        let go_on = "conversation/turn-msg_1:go-on";
        find(&rt, go_on).map(|_| {
            let words = label(&rt, go_on);
            (words, does(&mut rt, &props, go_on).unwrap())
        })
    };
    let again = |words: &str| Some((text(words), FeatureAction::GoOn));
    assert_eq!(offers(None), again("重试"));
    assert_eq!(offers(Some(FailureCause::RouteStopped)), again("重试"));
    assert_eq!(offers(Some(FailureCause::BrokeOff)), again("重试"));
    assert_eq!(offers(Some(FailureCause::AnswerFull)), again("继续"));
    for cause in [
        FailureCause::Money,
        FailureCause::SignIn,
        FailureCause::ChatFull,
        FailureCause::KeptIn { site: text("a.dev:443"), why: Some(KeptIn::ByTheUser) },
    ] {
        assert_eq!(offers(Some(cause.clone())), None, "{cause:?}: the same would come of it");
    }
}

/// The rules of `isEmptyTurn` of the released client: what the model only thought is no answer, and a call is something.
#[test]
fn a_turn_without_an_answer_says_so_and_leads_to_the_composer() {
    let turn = |rows: Vec<TimelineRowView>, is_whole| {
        let facts = TurnView { is_whole, ..TurnView::default() };
        let rows = [asked("msg_1", "你好")].into_iter().chain(rows).collect();
        ViewProps { turns: BTreeMap::from([(message("msg_1"), facts)]), ..chat(rows) }
    };
    let empty = "conversation/turn-msg_1:empty";
    let props = turn(vec![thought("think", "想一想", false)], true);
    let mut rt = runtime(&props);
    assert!(element(&rt, empty).role == "status" && shows(&rt, "可能未通过内容安全审核"));
    let write = format!("{empty}:write");
    assert_eq!(label(&rt, &write), "修改后再试");
    assert_eq!(does(&mut rt, &props, &write), Some(FeatureAction::Page(PageAction::Write)));
    assert!(find(&rt, "conversation/turn-msg_1:foot").is_none(), "there is nothing to copy");
    assert!(find(&runtime(&turn(Vec::new(), true)), empty).is_some());
    let plan =
        row("plan", TimelineItemView::ToolCard(card("todowrite", ToolSourceView::Builtin, None, ToolStatusView::Done)));
    for (rows, is_whole) in [(Vec::new(), false), (vec![said("answer", "好")], true), (vec![plan], true)] {
        assert!(find(&runtime(&turn(rows.clone(), is_whole)), empty).is_none(), "{rows:?}");
    }
    let going = ViewProps { execution: ExecutionView::Running, ..turn(Vec::new(), true) };
    assert!(find(&runtime(&going), empty).is_none());
    // The engine asked for an answer again and again.
    let failed = TurnErrorView { cause: Some(FailureCause::AnswerEmpty), ..TurnErrorView::default() };
    let rt = runtime(&turn(vec![row("error", TimelineItemView::TurnError(failed))], true));
    assert!(find(&rt, empty).is_some() && shows(&rt, "模型没有返回内容") && !shows(&rt, "这轮回复没有完成"));
}

/// The list the assistant keeps stands over the composer while it is at it, and has no line among the steps.
#[test]
fn the_tasks_of_the_assistant_stand_over_the_composer() {
    let task = |words: &str, state| PlannedTask { words: text(words), state };
    let tasks = vec![task("读报表", TaskState::Done), task("改公式", TaskState::Now), task("发邮件", TaskState::Waits)];
    let list = card("todowrite", ToolSourceView::Builtin, None, ToolStatusView::Done);
    let rows = vec![asked("msg_1", "改一下"), row("list", TimelineItemView::ToolCard(list))];
    let props = ViewProps { execution: ExecutionView::Running, tasks, ..chat(rows) };
    let mut rt = runtime(&props);
    let [tasks, composer] = [TASKS, COMPOSER].map(|key| element(&rt, key).rect);
    assert!(tasks[1] + tasks[3] <= composer[1], "{tasks:?} {composer:?}");
    assert!(["任务清单", "1 / 3", "读报表", "改公式", "发邮件"].into_iter().all(|words| shows(&rt, words)));
    press(&mut rt, "conversation/turn-msg_1:steps");
    assert!(find(&rt, "conversation/item-list").is_none());
    assert!(find(&runtime(&ViewProps { tasks: Vec::new(), ..props }), TASKS).is_none());
}

/// The files of a turn stand under its answer once it is over, whatever became of it. One that is gone is named and has
/// no press.
#[test]
fn a_turn_that_is_over_lists_the_files_it_left() {
    let key = |at: usize| format!("conversation/turn-msg_1:files:{at}");
    let gone = FileMuch::Lines { added: 0, removed: 12 };
    let files = vec![
        left("src/main.rs", Some(FileMuch::Bytes(2_048)), true),
        left("docs/旧.md", Some(gone), false),
        left("out/对比.docx", None, true),
    ];
    let props = left_behind(chat(answered()), files);
    let mut rt = runtime(&props);
    assert!(
        shows(&rt, "本轮产出") && ["main.rs", "2 KB", "旧.md", "−12", "对比.docx"].iter().all(|text| shows(&rt, text))
    );
    assert_eq!([0, 1, 2].map(|at| label(&rt, &key(at))), ["打开 src/main.rs", "docs/旧.md", "打开 out/对比.docx"]);
    assert_eq!(does(&mut rt, &props, &key(0)), Some(FeatureAction::OpenLink(text("./src/main.rs"))));
    assert_ne!(element(&rt, &key(1)).role, "button");
    let (foot, first) = (element(&rt, "conversation/turn-msg_1:foot"), element(&rt, &key(0)));
    assert!(foot.rect[1] < first.rect[1], "under the answer");

    let is_listed = |props: &ViewProps| shows(&runtime(props), "本轮产出");
    assert!(!is_listed(&ViewProps { execution: ExecutionView::Running, ..props.clone() }), "it still writes");
    assert!(!is_listed(&chat(answered())), "a turn without files has no list");
    let stopped = [asked("msg_1", "写一份"), row("stop", TimelineItemView::Stopped { by_user: true })];
    assert!(is_listed(&left_behind(chat(stopped.into()), minutes())), "a turn that was stopped left them as well");

    let many = (0..30).map(|at| left(&format!("{at}.md"), None, true)).collect();
    let rt = runtime(&left_behind(chat(answered()), many));
    assert!(find(&rt, &key(23)).is_some() && find(&rt, &key(24)).is_none() && shows(&rt, "另有 6 个文件"));
}

/// `TimelineMediaRow` and `TimelineArtifactRows` of the released client. What a task made is shown once however often the
/// assistant asks about the task, and has no press before it is saved.
#[test]
fn the_files_the_assistant_hands_over_stand_under_the_answer_and_open_beside_the_chat() {
    let given = |part: &str, name: &str, mime: Option<&str>, place: GivenPlace| {
        let file = sent_as(part, AttachmentChipView { url: String::new(), ..file("", name) });
        GivenFileView { file, mime: mime.map(text), place }
    };
    let task =
        |path: Option<&str>| GivenPlace::Task { run: text("job_1"), id: Some(text("art_1")), path: path.map(text) };
    let mut chart = given("tool:read:file:1", "chart.png", Some("image/png"), GivenPlace::Call);
    chart.file = pictured((640, 480), chart.file);
    let page = |files: [Option<&str>; 2]| {
        let step = |part: &str, name: &str, given: Vec<GivenFileView>| {
            row(
                part,
                TimelineItemView::ToolCard(ToolCardView {
                    given,
                    ..card(name, ToolSourceView::Builtin, None, ToolStatusView::Done)
                }),
            )
        };
        let [first, again] = files.map(|path| given("tool:status:file:0", "report.md", None, task(path)));
        chat(vec![
            asked("msg_1", "画一张图"),
            step(
                "tool:read",
                "read",
                vec![chart.clone(), given("tool:read:file:2", "a.pdf", Some("application/pdf"), GivenPlace::Call)],
            ),
            step("tool:status", "cloud_status", vec![first]),
            step("tool:again", "cloud_status", vec![again]),
            said("answer", "好了。"),
        ])
    };
    let keys =
        ["tool:read:given-0", "tool:read:given-1", "tool:status:given-0"].map(|key| format!("conversation/item-{key}"));
    let saved = page([Some(".codepuppy/runs/job_1/artifacts/report.md"); 2]);
    let mut rt = runtime(&saved);
    assert!(["chart.png", "PNG", "a.pdf", "PDF", "report.md", "MD"].into_iter().all(|words| shows(&rt, words)));
    let (answer, first) = (element(&rt, "conversation/item-answer:body"), element(&rt, &keys[0]));
    assert!(answer.rect[1] < first.rect[1], "under the answer");
    assert!(find(&rt, "conversation/item-tool:again:given-0").is_none(), "it is the same file");
    assert_eq!(label(&rt, &keys[0]), "打开 chart.png");
    let opens = |part: &str| {
        let (message_id, part_id) = (message("msg_answer"), PartId::new(part).unwrap());
        Some(FeatureAction::OpenPreview(PreviewResourceRef::RichBlock { message_id, part_id }))
    };
    assert_eq!(does(&mut rt, &saved, &keys[0]), opens("tool:read:file:1"));
    assert_eq!(does(&mut rt, &saved, &keys[1]), opens("tool:read:file:2"));
    let link = FeatureAction::OpenLink(text("./.codepuppy/runs/job_1/artifacts/report.md"));
    assert_eq!(does(&mut rt, &saved, &keys[2]), Some(link));

    let rt = runtime(&page([None; 2]));
    assert!(shows(&rt, "report.md") && element(&rt, &keys[2]).role != "button", "it is not here yet");
    assert_eq!(saved.message_of(&PartId::new("tool:read:file:1").unwrap()), Some(&message("msg_answer")));
    assert_eq!(saved.message_of(&PartId::new("tool:read:file:9").unwrap()), None);
}

/// A press only carries a number, and other rows may stand there by the time it arrives.
#[test]
fn a_press_in_a_message_means_what_it_was_drawn_for() {
    let props = left_behind(chat(answered()), minutes());
    let mut rt = runtime(&props);
    let edit = press(&mut rt, "conversation/item-msg_1:text:0:edit").unwrap();
    let link = UiIntent::Choose { listbox: LINKS, index: turns::mark(&PartId::new("answer").unwrap()) };
    let file = press(&mut rt, "conversation/turn-msg_1:files:0").unwrap();
    let presses = [edit, link, file];
    let wants = [
        FeatureAction::EditMessage(message("msg_1")),
        FeatureAction::OpenLink(text("https://example.com/notes")),
        FeatureAction::OpenLink(text("./out/会议纪要.docx")),
    ];
    assert_eq!(presses.map(|press| intent_action(&props, press)), wants.clone().map(Some));

    let earlier = [asked("msg_0", "先说一件事"), said("first", "好的。")];
    let moved = left_behind(chat(earlier.into_iter().chain(answered()).collect()), minutes());
    assert_eq!(presses.map(|press| intent_action(&moved, press)), wants.map(Some), "after others came before it");
    let gone = chat(vec![asked("msg_9", "别的"), said("other", "见[这里](https://example.com)")]);
    assert_eq!(presses.map(|press| intent_action(&gone, press)), [None, None, None]);
    let later = ViewProps { goes_back_later: true, ..props.clone() };
    let mut waits = runtime(&later);
    assert!(shows(&waits, I18nCatalog::new(later.locale).text(Message::ConversationGoesBackLater)));
    let again = press(&mut waits, "conversation/item-msg_1:text:0:edit").unwrap();
    assert_eq!(intent_action(&later, again), Some(FeatureAction::EditMessage(message("msg_1"))));
    let moving = ViewProps { moving: true, ..props };
    assert_eq!(intent_action(&moving, edit), None, "one way back at a time");
    assert!(find(&runtime(&moving), "conversation/item-msg_1:text:0:edit").is_none());
}

/// `cards/hub-install-card.tsx` of the released client. The call stays a step like any other.
#[test]
fn an_extension_the_assistant_installed_stands_under_the_answer_with_what_can_be_done() {
    let github = || (PackageId::new("mcp:github").unwrap(), InstallScope::Global);
    let installed = InstallView {
        is_search: false,
        name: text("GitHub"),
        mark: Mark::Letters(text("GitHub")),
        from: Some((IconName::Monitor, text("本地 · 定制中心"))),
        title: None,
        about: Some(text("连接器")),
        lines: Vec::new(),
        outcome: Some((Message::InstallCardDone, Status::Success)),
        state: Some((Message::CustomizationWordSignIn, Status::Warning)),
        dot: Status::Warning,
        help: Some((Message::ProblemSignIn, InstallHelp::Solve)),
        package: Some(github()),
    };
    let gone = InstallView {
        lines: vec![Message::InstallCardGone],
        outcome: None,
        state: Some((Message::InstallCardFailed, Status::Error)),
        help: Some((Message::InstallCardFind, InstallHelp::OpenPage)),
        package: None,
        ..installed.clone()
    };
    let title = Some(text("已拒绝，未安装『GitHub』"));
    let declined = InstallView { title, about: None, state: None, help: None, lines: Vec::new(), ..gone.clone() };
    let call = |part: &str, install: &InstallView| {
        let call = card("codepuppy_hub_install", ToolSourceView::Bundled, None, ToolStatusView::Done);
        row(part, TimelineItemView::ToolCard(ToolCardView { install: Some(Box::new(install.clone())), ..call }))
    };
    let calls = [call("one", &installed), call("two", &gone), call("three", &declined)];
    let asks = [asked("msg_1", "装一下 GitHub")];
    let props = chat(asks.into_iter().chain(calls).chain([said("answer", "装好了。")]).collect());
    let mut rt = runtime(&props);
    let key = |call: &str, part: &str| format!("conversation/item-{call}:extension{part}");
    assert_eq!(read(&rt, &key("one", "")).role(), A11yRole::Status);
    assert_eq!(label(&rt, &key("one", "")), "安装扩展\nGitHub\n连接器");
    assert_eq!(label(&rt, &key("two", "")), "安装扩展\nGitHub\n连接器\n目录里已没有这一项");
    assert_eq!(label(&rt, &key("three", "")), "安装扩展\n已拒绝，未安装『GitHub』");
    for words in ["当次安装", "已提交安装", "当前连接", "需要登录", "本地 · 定制中心", "未能安装"]
    {
        assert!(shows(&rt, words), "{words}");
    }
    let top = |rt: &Runtime<Window>, key: &str| element(rt, key).rect[1];
    let answer = top(&rt, "conversation/item-answer:body");
    assert!(answer < top(&rt, &key("one", "")) && top(&rt, "conversation/turn-msg_1:steps") < answer);

    let (package, scope) = github();
    let page = |action| Some(FeatureAction::Page(action));
    let solve = PageAction::SolvePackage { package: package.clone(), scope: scope.clone() };
    assert_eq!(does(&mut rt, &props, &key("one", "/help")), page(solve));
    assert_eq!(does(&mut rt, &props, &key("one", "/show")), page(PageAction::ShowPackage { package, scope }));
    assert_eq!(does(&mut rt, &props, &key("two", "/help")), page(PageAction::OpenPlugins));
    for part in [key("two", "/show"), key("three", "/help"), key("three", "/show")] {
        assert!(find(&rt, &part).is_none(), "{part} leads nowhere");
    }
    // The next look at the chat may be before the press arrives.
    let pressed = press(&mut rt, &key("one", "/show")).unwrap();
    assert_eq!(intent_action(&chat(vec![asked("msg_9", "别的")]), pressed), None);
}

/// Also from what was only said between two steps.
#[test]
fn a_block_that_is_a_drawing_opens_by_itself() {
    let words = |source: &str| format!("看图：\n\n```mermaid 流程\n{source}\n```");
    let rows = vec![asked("msg_1", "画出来"), said("aside", &words("graph LR")), used("call", "read", "notes.txt")];
    let props = chat(rows.into_iter().chain([said("answer", &words("graph TD"))]).collect());
    let mut rt = runtime(&props);
    press(&mut rt, "conversation/turn-msg_1:steps");
    for (part, source) in [("aside", "graph LR"), ("answer", "graph TD")] {
        let open = does(&mut rt, &props, &format!("conversation/item-{part}:body:block1:open"));
        assert_eq!(open, Some(FeatureAction::OpenBlock { info: text("mermaid"), source: text(source) }), "{part}");
    }
}

/// The rows of a table in the order they are in there.
#[test]
fn the_numbers_of_a_chart_and_a_table_are_saved_from_the_answer_they_are_in() {
    let words = "```chart\n{\"type\":\"bar\",\"title\":\"收支\",\"labels\":[\"一月\",\"二月\"],\
                 \"series\":[{\"name\":\"收入\",\"values\":[3,-1.5]}]}\n```\n\n\
                 ```datatable\n{\"columns\":[{\"key\":\"a\",\"label\":\"名\"}],\"rows\":[{\"a\":\"乙\"},{\"a\":\"甲\"}]}\n```";
    let props = chat(vec![asked("msg_1", "画出来"), said("aside", "好的。"), said("answer", words)]);
    let mut rt = runtime(&props);
    let mut saved = |button: &str| {
        let Some(FeatureAction::SaveTable { text, number }) =
            does(&mut rt, &props, &format!("conversation/item-answer:body:{button}"))
        else {
            return None;
        };
        markdown_table(&text, number, &I18nCatalog::new(Locale::ZhCn))
    };
    assert_eq!(saved("block0:save"), Some((text("收支.csv"), text("\u{feff}项目,收入\r\n一月,3\r\n二月,-1.5"))));
    let table = |rows: &str| Some((text("数据表.csv"), format!("\u{feff}名\r\n{rows}")));
    assert_eq!(saved("block1:export"), table("乙\r\n甲"));
    assert_eq!(saved("block1:head0"), None);
    assert_eq!(saved("block1:export"), table("甲\r\n乙"));
}

/// The menu on a picture sends its place among those of the answer that are loaded. Another answer may stand there by
/// then.
#[test]
fn a_picture_is_saved_from_the_answer_it_is_in() {
    let words = "![猫](https://a.cn/cat.png) ![明文](http://a.cn/plain.png)\n\n![狗](https://a.cn/dog.png)";
    let props = chat(vec![asked("msg_1", "找两张图"), said("aside", "好的。"), said("answer", words)]);
    let pressed = |number: usize| choose(PICTURES, turns::mark(&PartId::new("answer").unwrap()) + number);
    let wants = |props: &ViewProps| [0, 1, 2].map(|number| intent_action(props, pressed(number)));
    let saved = |address: &str| Some(FeatureAction::SavePicture(text(address)));
    assert_eq!(wants(&props), [saved("https://a.cn/cat.png"), saved("https://a.cn/dog.png"), None]);
    assert_eq!(wants(&chat(vec![asked("msg_9", "别的"), said("other", words)])), [None, None, None]);
    // The page says of all its pictures where a press on them goes.
    let row = &props.timeline[2];
    assert_eq!(turns::written(row, words, false).pictures, Some(PICTURES));
}

/// A time in what was said is one to press while there is a recording that plays from there, and only then.
#[test]
fn a_time_leads_to_the_recording_in_the_preview() {
    let words = "报价在 [12:30]。";
    let mut props = chat(vec![asked("msg_1", "哪里说了价格"), said("answer", words)]);
    let pressed = choose(TIMES, turns::mark(&PartId::new("answer").unwrap()) + 750);
    let row = props.timeline[1].clone();
    assert_eq!(intent_action(&props, pressed), None);
    assert_eq!(turns::written(&row, words, props.has_recording).times, None);
    props.has_recording = true;
    assert_eq!(intent_action(&props, pressed), Some(FeatureAction::PlayFrom(750)));
    assert_eq!(turns::written(&row, words, props.has_recording).times, Some(TIMES));
    let of_another = choose(TIMES, turns::mark(&PartId::new("gone").unwrap()) + 750);
    assert_eq!(intent_action(&props, of_another), None);
}

#[test]
fn a_call_that_folds_by_the_settings_is_opened_and_closed_by_the_page() {
    let folds = |part: &str, expanded| {
        let command = card("bash", ToolSourceView::Builtin, Some("bun test --watch"), ToolStatusView::Done);
        row(part, TimelineItemView::ToolCard(ToolCardView { expanded, ..command }))
    };
    let rows = vec![
        asked("msg_1", "测一下"),
        folds("call_1", Some(false)),
        said("aside_1", "再测一次。"),
        folds("call_2", Some(true)),
        said("aside_2", "最后一次。"),
        folds("call_3", None),
        said("answer", "都通过了。"),
    ];
    let props = chat(rows);
    let mut rt = runtime(&props);
    press(&mut rt, "conversation/turn-msg_1:steps");
    let is_open = |rt: &Runtime<Window>, call: &str| read(rt, &format!("conversation/item-{call}")).is_expanded();
    assert_eq!(["call_1", "call_2", "call_3"].map(|call| is_open(&rt, call)), [Some(false), Some(true), Some(false)]);
    for call in ["call_1", "call_2"] {
        let wants = does(&mut rt, &props, &format!("conversation/item-{call}"));
        assert_eq!(wants, Some(FeatureAction::ToggleToolCard(PartId::new(call).unwrap())));
    }
    assert_eq!(press(&mut rt, "conversation/item-call_3"), None, "the settings say nothing about this one");
    assert_eq!(is_open(&rt, "call_3"), Some(true));
}

#[test]
fn a_shortened_chat_shows_what_was_kept_of_it() {
    let summary = TimelineItemView::CompactionSummary { summary: text("前面谈了**周报**的三件事") };
    let begins = TimelineRowView { begins_turn: true, ..row("kept", summary) };
    let mut rt = runtime(&chat(vec![begins, asked("msg_1", "接着说"), said("answer", "好。")]));
    assert!(shows(&rt, "上下文已压缩") && !shows(&rt, "三件事"));
    press(&mut rt, "conversation/item-kept");
    assert!(shows(&rt, "三件事"));
}

// ── a long chat ─────────────────────────────────────────────────────────────────────────────

fn turn(number: usize) -> [TimelineRowView; 2] {
    let id = format!("msg_{number}");
    let answer = said(&format!("answer_{number}"), &format!("回答 {number}"));
    [asked(&id, &format!("问题 {number}")), TimelineRowView { message: message(&format!("{id}_a")), ..answer }]
}

/// A chat of `turns` turns whose window is at `anchor`: the page gets whole turns around that place.
fn long(turns: usize, anchor: TimelineAnchor) -> ViewProps {
    let rows: Vec<TimelineRowView> = (0..turns).flat_map(turn).collect();
    let mut in_view = viewport(rows.len(), anchor);
    in_view.start -= in_view.start % 2;
    let newest = Some(format!("msg_{}", turns - 1));
    ViewProps { total_rows: rows.len(), anchor, first_row: in_view.start, newest, ..chat(rows[in_view].to_vec()) }
}

#[test]
fn a_long_chat_is_shown_around_the_place_its_window_is_at() {
    let pinned = |item| TimelineAnchor::Pinned { item };
    assert_eq!(viewport(200, TimelineAnchor::FollowTail), 136..200);
    assert_eq!([100, 5, 199].map(|item| viewport(200, pinned(item))), [76..140, 0..64, 136..200]);
    assert_eq!(viewport(10, pinned(3)), 0..10, "a short one is shown whole");

    let props = long(100, pinned(100));
    assert_eq!((props.first_row, props.rows()), (76, 76..140));
    let around = scroll_intent(&props, choose(TURNS, 3)).unwrap();
    assert_eq!((around, props.scrolled(around)), (TimelineScroll::Around(3), pinned(82)));
    assert_eq!(scroll_intent(&props, choose(TURNS, 32)), None, "it has no such turn");
    let latest = scroll_intent(&props, UiIntent::Command(LATEST_COMMAND)).unwrap();
    assert_eq!((latest, props.scrolled(latest)), (TimelineScroll::Latest, TimelineAnchor::FollowTail));
    for scroll in [choose(TURNS, 3), UiIntent::Command(LATEST_COMMAND)] {
        assert_eq!(intent_action(&props, scroll), None, "where the user scrolls is no action of the page");
    }
}

/// Follows what the page asks for as the host does.
fn follow(rt: &mut Runtime<Window>, props: &mut ViewProps, turns: usize) {
    for intent in std::mem::take(&mut rt.state.intents) {
        if let Some(scroll) = scroll_intent(props, intent) {
            *props = long(turns, props.scrolled(scroll));
            let page = view(props);
            rt.update(|window: &mut Window, _| window.page = page);
        }
    }
    rt.frame(1.0 / 60.0);
}

#[test]
fn scrolling_reaches_the_first_message_and_one_press_the_last_again() {
    let turns = 100;
    let mut props = long(turns, TimelineAnchor::FollowTail);
    let mut rt = drawn(view(&props), Locale::ZhCn, (900.0, 700.0));
    let is_seen = |rt: &Runtime<Window>, words: &str| {
        let [_, top, _, height] = element(rt, LOG).rect;
        let line = rt.elements().into_iter().find(|info| info.text.as_deref() == Some(words));
        line.is_some_and(|line| line.rect[1] >= top && line.rect[1] + line.rect[3] <= top + height)
    };
    assert!(is_seen(&rt, "回答 99"), "it opens at its end");
    assert!(find(&rt, &format!("{LOG}:jump")).is_none(), "there is nowhere to jump to");
    let mut steps = 0;
    while !is_seen(&rt, "问题 0") {
        steps += 1;
        assert!(steps < 400, "the first message is never reached");
        rt.wheel(450.0, 300.0, 120.0);
        rt.frame(1.0 / 60.0);
        follow(&mut rt, &mut props, turns);
        assert!(props.timeline.len() <= VIEWPORT_ROWS + 1, "the page never has the whole chat");
    }
    assert_ne!(props.anchor, TimelineAnchor::FollowTail);
    press(&mut rt, &format!("{LOG}:jump"));
    follow(&mut rt, &mut props, turns);
    settle(&mut rt);
    assert_eq!(props.anchor, TimelineAnchor::FollowTail);
    assert!(is_seen(&rt, "回答 99"));
}

// ── what waits for the user ─────────────────────────────────────────────────────────────────

#[test]
fn an_approval_stands_over_the_composer_and_holds_nothing_up() {
    let props = waiting_for_approval();
    let mut rt = runtime(&props);
    let bar = element(&rt, APPROVAL);
    assert_eq!((bar.role, bar.label.as_deref()), ("region", Some("允许这次操作吗？")));
    assert_eq!(label(&rt, &approval_part_key(APPROVAL, "risk")), "高风险");
    assert!(shows(&rt, "运行命令") && shows(&rt, "rm -rf build/") && shows(&rt, "本机"));
    for key in [LOG, COMPOSER, STOP] {
        let info = element(&rt, key);
        assert!(!info.inert && !info.disabled, "{key} stays usable while an approval waits");
    }
    assert_eq!(element(&rt, COMPOSER).role, "textbox");

    // The rest of the page goes on, and each button of the card means one thing.
    assert_eq!(intent_action(&props, ENTER), Some(FeatureAction::Send));
    assert_eq!(does(&mut rt, &props, STOP), Some(FeatureAction::Stop));
    for (part, answer) in [
        ("allow-once", ApprovalAnswer::AllowOnce),
        ("allow-always", ApprovalAnswer::AllowAlways),
        ("deny", ApprovalAnswer::Deny),
    ] {
        let wants = does(&mut rt, &props, &approval_part_key(APPROVAL, part));
        assert_eq!(wants, Some(FeatureAction::AnswerApproval(answer)), "{part}");
    }

    let once = InlineApprovalView { allow_always: false, ..props.approval.clone().unwrap() };
    let once = ViewProps { approval: Some(once), ..props };
    assert!(find(&runtime(&once), &approval_part_key(APPROVAL, "allow-always")).is_none());
    assert_eq!(intent_action(&once, Command::ApprovalAllowAlways.into()), None);
}

#[test]
fn an_approval_says_what_is_to_be_done_and_who_asks() {
    let about = |subject: Option<ApprovalSubjectView>| {
        let approval = InlineApprovalView {
            title: text("安装 excel 1.2.0"),
            source: None,
            scope_detail: text("会添加两个工具"),
            risk: RiskClassification::Mid,
            allow_always: false,
        };
        runtime(&ViewProps { approval: Some(approval), approval_subject: subject, ..chat(Vec::new()) })
    };
    let subject = |does, target: &str, from| {
        Some(ApprovalSubjectView { icon: IconName::Globe, does, target: text(target), from })
    };
    let here = || AskerView::Own(Message::StepRanHere);
    let rt = about(None);
    assert_eq!(label(&rt, APPROVAL), "安装 excel 1.2.0");
    assert!(shows(&rt, "会添加两个工具"));
    let rt = about(subject(None, "api.example.com", AskerView::Unknown));
    assert_eq!(label(&rt, APPROVAL), "批准联网");
    assert!(shows(&rt, "api.example.com") && shows(&rt, "无法确定发起方"));
    let rt = about(subject(Some(Message::ApprovalStartsTask), "explore", here()));
    assert_eq!(label(&rt, APPROVAL), "允许这次操作吗？");
    assert!(shows(&rt, "派出子任务") && shows(&rt, "交给助手 explore") && shows(&rt, "本机"));
}

/// A connector may be called like the application, and its tools say of themselves what they like.
#[test]
fn what_is_not_ours_says_so_before_its_name() {
    let from = |from| {
        let subject = ApprovalSubjectView { from, ..waiting_for_approval().approval_subject.unwrap() };
        let rt = runtime(&ViewProps { approval_subject: Some(subject), ..waiting_for_approval() });
        assert_eq!(label(&rt, APPROVAL), "允许这次操作吗？", "the title is ours, whoever asks");
        label(&rt, "conversation/approval:from")
    };
    assert_eq!(from(AskerView::Connector(text("Code Puppy"))), "第三方工具 · Code Puppy");
    assert_eq!(from(AskerView::ThirdParty), "第三方");
    assert_eq!(from(AskerView::Own(Message::StepFromCloud)), "Code Puppy 云");
}

#[test]
fn what_waits_for_the_running_answer_is_sent_at_once_or_taken_back() {
    let props = waiting_for_approval();
    let mut rt = runtime(&props);
    let item = |id: &str| InboxItemId::new(id).unwrap();
    assert_eq!(label(&rt, QUEUE), "排队的输入");
    assert!(shows(&rt, "顺便列出待办") && shows(&rt, "正在插入"), "one of them goes into the answer already");
    let entry = |index: usize, entry: usize| menu_item_key(&queued_menu_key(QUEUE, index), entry);
    // One that goes into the answer already has the same three: the press that made it so may have failed half way.
    let does_each = |rt: &mut Runtime<Window>, props: &ViewProps| {
        for (index, id) in [(0, "in_1"), (1, "in_2")] {
            for (at, words, action) in [
                (0, "立即发送", FeatureAction::SteerQueued(item(id))),
                (1, "退回编辑", FeatureAction::TakeBackQueued(item(id))),
                (3, "移除", FeatureAction::CancelQueued(item(id))),
            ] {
                press(rt, &queued_menu_key(QUEUE, index));
                assert_eq!(label(rt, &entry(index, at)), words, "{id}");
                assert_eq!(does(rt, props, &entry(index, at)), Some(action), "{id}");
            }
        }
    };
    does_each(&mut rt, &props);
    let clear = press(&mut rt, &format!("{QUEUE}:clear")).unwrap();
    assert_eq!(page_action(&props, clear), Some(PageAction::ClearQueue), "all of it at once");

    // What a stop left waiting is sent or taken back all the same.
    let idle = ViewProps { execution: ExecutionView::Idle, approval: None, approval_subject: None, ..props };
    does_each(&mut runtime(&idle), &idle);
    assert_eq!(intent_action(&idle, choose(QUEUE, 3 * idle.queued.len())), None);
}

/// A message that says nothing waits under the names of its files, as they are drawn and as a reader hears them. What it
/// says, and what it says of the changes, comes before that.
#[test]
fn a_message_of_files_only_waits_under_their_names() {
    let row = |words: &str, comments, files: &[&str]| {
        let files = files.iter().copied().map(text).collect();
        let waits = QueuedPromptView { comments, files, ..queued("in_1", words, PromptDelivery::Queue) };
        let rt = runtime(&ViewProps { queued: vec![waits], ..chat(Vec::new()) });
        let heard = label(&rt, &format!("{QUEUE}#0"));
        assert!(!heard.is_empty() && shows(&rt, &heard), "{heard}");
        heard
    };
    assert_eq!(row("", 0, &["访谈.mp3", "数据.csv"]), "访谈.mp3、数据.csv");
    assert_eq!(row(" ", 0, &["", "数据.csv"]), "附件、数据.csv", "nobody named the first");
    assert_eq!(row("看一下", 0, &["数据.csv"]), "看一下");
    assert_eq!(row("", 2, &["数据.csv"]), "2 条审查评论");
}

#[test]
fn a_chat_that_was_taken_back_says_what_is_discarded_and_goes_forward_again() {
    let checkpoint =
        CheckpointView { discards: Some(2), detail: Some(text("下次发送会丢弃之后的 2 条消息")) };
    let props = ViewProps { checkpoint: Some(checkpoint), ..chat(answered()) };
    let mut rt = runtime(&props);
    assert!(shows(&rt, "已回退到检查点") && shows(&rt, "下次发送会丢弃之后的 2 条消息"));
    let undo = press(&mut rt, UNDO_EDIT).unwrap();
    assert_eq!(intent_action(&props, undo), Some(FeatureAction::UndoEdit));
    let moving = ViewProps { moving: true, ..props.clone() };
    assert!(element(&runtime(&moving), UNDO_EDIT).disabled);
    assert_eq!(intent_action(&moving, undo), None);
    assert_eq!(intent_action(&ViewProps { checkpoint: None, ..props }, undo), None);
}

// ── the composer ────────────────────────────────────────────────────────────────────────────

#[test]
fn the_round_button_sends_and_ends_the_answer_while_one_is_written() {
    let props = typed("再短一点");
    let mut rt = runtime(&props);
    assert_eq!(does(&mut rt, &props, SEND), Some(FeatureAction::Send));
    assert!(find(&rt, STOP).is_none());
    let empty = typed("  ");
    assert!(element(&runtime(&empty), SEND).disabled);
    assert_eq!((intent_action(&empty, ENTER), intent_action(&empty, HALT)), (None, None));
    // A file is a message without a word.
    let of_a_file = ViewProps { attachments: vec![file("file:///访谈.mp3", "访谈.mp3")], ..empty };
    assert_eq!(does(&mut runtime(&of_a_file), &of_a_file, SEND), Some(FeatureAction::Send));

    // While an answer is written Return still sends; how is the user's choice.
    let running = ViewProps { execution: ExecutionView::Running, ..props.clone() };
    let mut rt = runtime(&running);
    assert!(find(&rt, SEND).is_none());
    assert_eq!(does(&mut rt, &running, STOP), Some(FeatureAction::Stop));
    let by_name = |props: &ViewProps| {
        [ENTER, Command::ConversationSendQueue.into(), Command::ConversationSendSteer.into()]
            .map(|intent| intent_action(props, intent))
    };
    let (queue, steer) = (PromptDelivery::Queue, PromptDelivery::Steer);
    let with = |delivery| Some(FeatureAction::SendWith(delivery));
    assert_eq!(by_name(&running), [Some(FeatureAction::Send), with(queue), with(steer)]);
    assert_eq!(by_name(&props), [Some(FeatureAction::Send), None, None], "there is no answer it could go into");

    let stopping = ViewProps { execution: ExecutionView::Stopping, ..props };
    let rt = runtime(&stopping);
    assert_eq!((label(&rt, STOP).as_str(), element(&rt, STOP).disabled), ("正在停止", true));
    assert_eq!(intent_action(&stopping, HALT), None);
}

#[test]
fn a_message_that_waits_says_for_what_and_can_be_taken_back() {
    assert!(find(&runtime(&typed("hi")), HELD).is_none());
    let catalog = I18nCatalog::new(Locale::ZhCn);
    let follows = catalog.text(Message::ConversationFollows);
    for (submission, why) in [
        (SubmissionState::Held, "引擎正在启动，就绪后自动发送"),
        (SubmissionState::Follows, follows),
        (SubmissionState::FollowsExtensions, "扩展的更改还没完成，完成后自动发送"),
        (SubmissionState::AwaitsAccount, "账户信息读取失败"),
        (SubmissionState::AwaitsDisk, "保存失败"),
    ] {
        let held = ViewProps { submission, ..typed("hi") };
        let mut rt = runtime(&held);
        assert!(element(&rt, HELD).role == "status" && shows(&rt, why), "{submission:?}");
        assert_eq!(does(&mut rt, &held, STOP), Some(FeatureAction::Stop));
        // What was typed since is sent like any other message.
        assert_eq!(intent_action(&held, ENTER), Some(FeatureAction::Send));
        let emptied = ViewProps { draft: String::new(), ..held };
        assert_eq!(intent_action(&emptied, ENTER), None);
        assert_eq!(intent_action(&emptied, HALT), Some(FeatureAction::Stop), "also with nothing left in the composer");
    }
}

/// Nobody could read who is signed in, and the message waits for that: the line has the way to sign in.
#[test]
fn a_message_that_waits_for_the_sign_in_offers_that() {
    let held = ViewProps { submission: SubmissionState::AwaitsAccount, ..typed("hi") };
    let mut rt = runtime(&held);
    assert!(shows(&rt, "就绪后自动发送"));
    assert_eq!(does(&mut rt, &held, HELD_SIGN_IN), Some(FeatureAction::Page(PageAction::SignIn)));
    let sign_in = UiIntent::from(Command::AccountSignIn);
    assert_eq!(intent_action(&typed("hi"), sign_in), None, "nothing waits for it");
}

/// The engine does not come. Whatever waits for it goes on by itself, so the page says for how long that takes already,
/// and once that is long it has a button for another engine. Where nothing waits nothing is said.
#[test]
fn an_engine_that_is_late_is_named_with_how_long_and_then_with_a_way_to_another() {
    let late = |is_another, is_stuck| Some(LateEngine { since: since(12_400).since().unwrap(), is_another, is_stuck });
    let held = ViewProps { submission: SubmissionState::Held, ..typed("hi") };
    let lost = ViewProps { execution: ExecutionView::Disconnected { pending_reconcile: true }, ..chat(answered()) };
    let reading = ViewProps { history: HistoryView::Reading, ..chat(Vec::new()) };
    for (page, key, then) in [
        (&held, HELD, Some("就绪后自动发送")),
        (&lost, "conversation/syncing", None),
        (&reading, "conversation/syncing", None),
    ] {
        for (is_another, words) in [(false, "本机引擎暂未响应"), (true, "引擎正在重启")] {
            let rt = runtime(&ViewProps { late: late(is_another, false), ..page.clone() });
            assert!(element(&rt, key).role == "status" && shows(&rt, words), "{key}");
            let clock = find(&rt, &format!("{key}:clock")).and_then(|info| info.text).unwrap();
            assert!(clock.starts_with("（已等待 1") && clock.ends_with(" 秒）"), "{clock}");
            assert_eq!(then.is_some_and(|then| shows(&rt, then)), then.is_some());
            assert!(find(&rt, RESTART_ENGINE).is_none(), "it may still come");
        }
        let stuck = ViewProps { late: late(true, true), ..page.clone() };
        let press = press(&mut runtime(&stuck), RESTART_ENGINE).unwrap();
        assert_eq!(page_action(&stuck, press), Some(PageAction::RestartEngine));
        assert_eq!(page_action(page, press), None, "it answers by now");
    }
    // The page can be used without it.
    let read = ViewProps { late: late(true, true), ..chat(answered()) };
    for page in [&read, &ViewProps { late: read.late, ..typed("hi") }] {
        let rt = runtime(page);
        assert!(!shows(&rt, "引擎正在重启") && find(&rt, RESTART_ENGINE).is_none());
    }
}

/// The platform has no list of its models here. That stands in the quiet look under the text, with why and with what
/// asks for one again. It holds no message back, and gives way to every line about the message or the engine.
#[test]
fn a_platform_without_a_list_is_told_under_the_text_and_after_everything_else() {
    const LINE: &str = "conversation/no-platform";
    let models = ModelsView { without_platform: Some(Message::ProvidersReasonNetwork), ..ModelsView::default() };
    let missed = |page: ViewProps| ViewProps { models: models.clone(), ..page };
    let at = |execution, page: ViewProps| ViewProps { execution, ..page };
    for page in [ViewProps::new(None), typed("hi"), at(ExecutionView::Running, chat(answered()))] {
        assert!(find(&runtime(&page), LINE).is_none(), "there is one");
        let page = missed(page);
        let mut rt = runtime(&page);
        assert_eq!(element(&rt, LINE).role, "status");
        assert!(shows(&rt, "平台模型清单暂时取不到") && shows(&rt, "网络连接失败"));
        let again = press(&mut rt, "conversation/no-platform-again").unwrap();
        assert_eq!(page_action(&page, again), Some(PageAction::ReadLists));
    }
    let page = missed(typed("hi"));
    assert_eq!(does(&mut runtime(&page), &page, SEND), Some(FeatureAction::Send));

    let of_message = |submission| ViewProps { submission, ..typed("hi") };
    let lost = |pending_reconcile| at(ExecutionView::Disconnected { pending_reconcile }, chat(answered()));
    for (page, line) in [
        (of_message(SubmissionState::Held), HELD),
        (of_message(SubmissionState::Refused), REJECTED),
        (lost(true), "conversation/syncing"),
        (lost(false), OUT_OF_REACH),
    ] {
        let rt = runtime(&missed(page));
        assert!(find(&rt, line).is_some() && find(&rt, LINE).is_none(), "{line}");
    }
}

/// It says so where it stands. Nothing is at work for it, so the button sends what is written, and gives the message back
/// where nothing is.
#[test]
fn a_message_that_waits_for_the_user_leaves_the_composer_free() {
    let rests = ViewProps { submission: SubmissionState::Rests, ..typed("hi") };
    let mut rt = runtime(&rests);
    assert!(find(&rt, HELD).is_none() && find(&rt, STOP).is_none());
    assert_eq!(does(&mut rt, &rests, SEND), Some(FeatureAction::Send));
    let emptied = ViewProps { draft: String::new(), ..rests };
    let mut rt = runtime(&emptied);
    assert!(find(&rt, HELD).is_none() && find(&rt, SEND).is_none());
    assert_eq!(does(&mut rt, &emptied, STOP), Some(FeatureAction::Stop));
    assert_eq!(intent_action(&emptied, ENTER), None);
}

#[test]
fn a_definite_refusal_says_so_and_lets_the_draft_be_edited_and_sent_again() {
    let refused = ViewProps { submission: SubmissionState::Refused, ..typed("再试一次") };
    let mut rt = runtime(&refused);
    assert_eq!(element(&rt, REJECTED).role, "alert");
    assert!(shows(&rt, "这条消息没有发送，草稿已保留，可以修改后重新发送"));
    assert!(!element(&rt, COMPOSER).disabled && shows(&rt, "再试一次"));
    assert_eq!(does(&mut rt, &refused, SEND), Some(FeatureAction::Send));
    // So is an edited one, while an answer is written too.
    let edited = ViewProps { draft: text("改过的问题"), execution: ExecutionView::Running, ..refused.clone() };
    assert_eq!(intent_action(&edited, ENTER), Some(FeatureAction::Send));
    let empty = ViewProps { draft: text("  "), ..refused };
    assert_eq!(intent_action(&empty, ENTER), None);
}

/// Nobody wrote that the turn goes on, so nothing is said of a draft, and the button is there as before.
#[test]
fn a_turn_that_did_not_go_on_says_so_and_offers_it_again() {
    let stopped = row("msg_2", TimelineItemView::Stopped { by_user: true });
    let props =
        ViewProps { submission: SubmissionState::TurnStays, total_rows: 1, timeline: vec![stopped], ..typed("") };
    let mut rt = runtime(&props);
    assert_eq!(element(&rt, REJECTED).role, "alert");
    assert!(shows(&rt, "这一轮没有继续，可以再试一次") && !shows(&rt, "草稿"));
    let elements = rt.elements().into_iter();
    let button = elements.filter_map(|info| info.key).find(|key| key.ends_with(":go-on")).unwrap();
    assert_eq!(does(&mut rt, &props, &button), Some(FeatureAction::GoOn));
}

#[test]
fn an_unconfirmed_send_keeps_nobody_from_sending_and_is_looked_up_only_with_a_press() {
    let props = ViewProps { submission: SubmissionState::Reconciling, locale: Locale::EnUs, ..typed("hi") };
    let mut rt = runtime(&props);
    assert!(!element(&rt, COMPOSER).disabled && shows(&rt, "hi"), "the draft stays editable");
    assert_eq!((label(&rt, SEND).as_str(), element(&rt, SEND).disabled), ("Send", false));
    assert!(find(&rt, REJECTED).is_none(), "an unconfirmed send is not called refused");
    let page = view(&props);
    let notice = page.component::<codepuppy_ui::components::ComposerNotice>(RECONCILING).unwrap();
    assert!(!notice.is_busy, "nobody looks yet");
    assert_eq!(does(&mut rt, &props, SEND), Some(FeatureAction::Send));
    assert_eq!(intent_action(&props, ENTER), Some(FeatureAction::Send));
    assert_eq!(intent_action(&ViewProps { draft: text(" "), ..props.clone() }, ENTER), None);
    assert_eq!(does(&mut rt, &props, "conversation/reconcile"), Some(FeatureAction::ReconcileNow));
    assert_eq!(intent_action(&typed("hi"), Command::ConversationReconcile.into()), None);
}

#[test]
fn the_composer_shows_what_is_composed_and_says_what_it_waits_for() {
    let name = |props: &ViewProps| element(&runtime(props), COMPOSER).accessible_name.unwrap();
    let props = waiting_for_approval();
    let composer = view(&props).component::<codepuppy_ui::components::ComposerSurface>(COMPOSER).cloned().unwrap();
    assert_eq!((composer.value.as_str(), composer.preedit.as_deref()), ("再加一张图表", Some("tu")));
    let catalog = I18nCatalog::new(Locale::ZhCn);
    assert_eq!(name(&props), catalog.text(Message::ComposerPlaceholderDecision));
    let running = ViewProps { execution: ExecutionView::Running, ..chat(answered()) };
    assert_eq!(name(&running), "继续输入…");
    let plans = ViewProps { plan: PlanView { is_on: true, locked: None }, ..chat(answered()) };
    assert_eq!(name(&plans), catalog.text(Message::ComposerPlaceholderPlan));
    assert_eq!(name(&chat(answered())), catalog.text(Message::ConversationComposerPlaceholder));
}

#[test]
fn every_attached_file_stands_in_the_composer_and_can_be_taken_away() {
    let props = waiting_for_approval();
    let mut rt = runtime(&props);
    let at = |index: usize| format!("{ATTACHED_FILES}#{index}");
    assert_eq!([0, 1].map(|index| label(&rt, &at(index))), ["访谈.mp3", "数据.csv"].map(text));
    assert!(shows(&rt, "正在生成文字稿…"));
    let remove = format!("{}:remove", at(1));
    assert_eq!(label(&rt, &remove), "移除附件 数据.csv");
    assert_eq!(does(&mut rt, &props, &remove), Some(FeatureAction::RemoveAttachment(text("file:///数据.csv"))));
    assert_eq!(intent_action(&props, choose(ATTACHED_FILES, 2)), None);

    // However many there are, each has its button. One whose words could not be written is sent as it is.
    let many = (0..11).map(|index| AttachmentChipView {
        status: ChipStatus::Reading,
        ..file(&format!("file:///录音{index}.mp3"), &format!("录音{index}.mp3"))
    });
    let failed = file("file:///录音.m4a", "录音.m4a");
    let failed = AttachmentChipView { status: ChipStatus::TranscriptFailed, ..failed };
    let many = ViewProps { attachments: many.chain([failed]).collect(), ..chat(answered()) };
    let rt = runtime(&many);
    assert!(find(&rt, &format!("{}:remove", at(11))).is_some());
    assert!(shows(&rt, I18nCatalog::new(Locale::ZhCn).text(Message::ConversationTranscriptFailed)));
    assert_eq!(
        intent_action(&many, choose(ATTACHED_FILES, 11)),
        Some(FeatureAction::RemoveAttachment(text("file:///录音.m4a")))
    );

    // What was written on lines of the changes stands under them, and leads there.
    let comment = |id, name: &str, is_outdated| CommentChipView { id: CommentId(id), name: text(name), is_outdated };
    let comments = vec![comment(4, "a.rs:1 · \"少了一句\"", false), comment(7, "b.rs:2 · \"改掉\"", true)];
    let noted = ViewProps { comments, ..props };
    let mut rt = runtime(&noted);
    let list = element(&rt, "conversation/composer:comments");
    assert_eq!((list.role, list.label.as_deref()), ("list", Some("2 条审查评论")));
    let [above, under] = [element(&rt, &at(0)), element(&rt, COMPOSER)].map(|info| info.rect);
    assert!(above[1] + above[3] < list.rect[1] && list.rect[1] + list.rect[3] <= under[1], "{:?}", list.rect);
    assert!(shows(&rt, "旧版本"), "of the second one");
    assert_eq!(label(&rt, &format!("{COMMENTS}-1:remove")), "删除评论 b.rs:2 · \"改掉\"");
    let asked = [
        ("0:open", FeatureAction::ShowComment(CommentId(4))),
        ("1:remove", FeatureAction::RemoveComment(CommentId(7))),
    ];
    for (part, asked) in asked {
        assert_eq!(does(&mut rt, &noted, &format!("{COMMENTS}-{part}")), Some(asked));
    }

    let mut rt = runtime(&chat(answered()));
    press(&mut rt, ADD);
    let files = press(&mut rt, &format!("{ADD_ROWS}#0")).unwrap();
    assert_eq!(intent_action(&chat(answered()), files), Some(FeatureAction::ChooseFiles));
    let more = [press(&mut rt, NAME_FILES), press(&mut rt, PLUGINS)];
    let more = more.map(|press| page_action(&chat(answered()), press.unwrap()));
    assert_eq!(more, [Some(PageAction::NameFiles), Some(PageAction::OpenPlugins)]);
}

/// Before a file goes out it says how it gets to the model: a picture is there to see, opens large, and under all of
/// them stands what the chosen model does with them.
#[test]
fn a_file_says_how_it_gets_to_the_model() {
    let attached = |picture_route| ViewProps {
        attachments: vec![
            AttachmentChipView {
                size: Some(1_572_864),
                way: Some(Message::ConversationAttachmentLocal),
                ..file("file:///a/报价.pdf", "报价.pdf")
            },
            pictured((160, 100), file("file:///a/首页.png", "首页.png")),
            AttachmentChipView { picture: Some(PictureView::Loading), ..file("file:///a/b.png", "b.png") },
            AttachmentChipView {
                size: Some(2100),
                picture: Some(PictureView::Unseen),
                ..file("file:///a/动图.gif", "动图.gif")
            },
            // The model gets this one as the text it is written in.
            AttachmentChipView {
                way: Some(Message::ConversationAttachmentInline),
                ..pictured((40, 30), file("file:///a/架构图.svg", "架构图.svg"))
            },
        ],
        picture_route,
        ..chat(answered())
    };
    let props = attached(PictureRoute::Told);
    let mut rt = runtime(&props);
    let list = element(&rt, "conversation/composer:files");
    assert_eq!((list.role, list.label.as_deref()), ("list", Some("5 个附件")));
    let at = |index: usize| format!("{ATTACHED_FILES}#{index}");
    let read_as = |rt: &Runtime<Window>, index: usize| read(rt, &at(index)).description().map(str::to_owned);
    assert_eq!([0, 3].map(|index| read_as(&rt, index)), [Some(text("本机读取 · 1.5 MB")), Some(text("2 KB"))]);
    for (route, words) in [
        (PictureRoute::Told, "3 张图片：当前模型看不了图，发送时由 Code Puppy 云识图后转成文字 · 按次计费，图片会上传"),
        (PictureRoute::Seen, "3 张图片：当前模型可以直接看图"),
        (PictureRoute::Unseen, "3 张图片：当前模型看不了图 · 换一个能看图的模型，或登录后用云端识图"),
        (PictureRoute::Unsure, "3 张图片：还不确定当前模型能不能看图"),
    ] {
        assert!(shows(&runtime(&attached(route)), words), "{route:?}");
    }
    let none = ViewProps { attachments: vec![file("file:///a.csv", "a.csv")], ..chat(answered()) };
    assert!(find(&runtime(&none), "conversation/composer:route").is_none(), "there is no picture");

    // Only what is there to see opens.
    let open = format!("{}:open", at(1));
    assert_eq!(label(&rt, &open), "看大图：首页.png");
    let id = text("file:///a/首页.png");
    assert_eq!(does(&mut rt, &props, &open), Some(FeatureAction::OpenPicture(id)));
    assert!(find(&rt, &format!("{}:open", at(2))).is_none(), "it is on its way");
    let remove = FeatureAction::RemoveAttachment(text("file:///a/首页.png"));
    assert_eq!(does(&mut rt, &props, &format!("{}:remove", at(1))), Some(remove));

    let Some(PictureView::Shown { picture, size }) = props.attachments[1].picture.clone() else { panic!() };
    let large = LargePictureView { name: text("首页.png"), picture, size, bytes: Some(800) };
    let large = ViewProps { looks_at: Some(large), ..props };
    let mut rt = runtime(&large);
    let panel = read(&rt, LARGE_PICTURE);
    assert_eq!((panel.role(), panel.label()), (A11yRole::Dialog, Some("首页.png")));
    assert_eq!(panel.description(), Some("160 × 100 · 1 KB"));
    assert_eq!(does(&mut rt, &large, &format!("{LARGE_PICTURE}:close")), Some(FeatureAction::ClosePicture));
}

/// Once it went out a file says what became of it, and asks the assistant for it where that helps.
#[test]
fn a_file_of_a_message_says_what_became_of_it() {
    let note = |words, tone, ask| Some(FileNote { words, tone, ask });
    let [again, ask] = [Message::ConversationReadAttachmentAgain, Message::ConversationAskToRead];
    let new = |name: &str, note| AttachmentChipView { size: Some(49_152), note, ..file("", name) };
    let is_read = note(Message::ConversationAttachmentRead, Some(Tone::Success), None);
    let failed = note(Message::ConversationAttachmentNoReader, Some(Tone::Danger), Some(again));
    let unread = note(Message::ConversationAttachmentNotRead, Some(Tone::Warning), Some(ask));
    let kept = note(Message::ConversationAttachmentKept, None, None);
    let clip = AttachmentChipView { way: Some(Message::ConversationAttachmentLocal), ..new("会议.mp4", None) };
    let files = [new("1.pdf", is_read), new("2.docx", failed), new("3.xlsx", unread), new("4.pdf", kept), clip];
    let rows = files.into_iter().enumerate().map(|(at, file)| with_file("msg_1", &format!("msg_1:file:{at}"), file));
    let rows: Vec<TimelineRowView> = [asked("msg_1", "看一下")].into_iter().chain(rows).collect();
    let props = chat(rows);
    let mut rt = runtime(&props);
    let item = |at: usize| format!("conversation/item-msg_1:file:{at}");
    let told = [0, 1, 2, 3, 4].map(|at| read(&rt, &item(at)).description().map(str::to_owned));
    let expected = [
        "已读取 · 48 KB",
        "读取失败：本机读取工具没有启动",
        "这一轮助手没有读取",
        "已存到本机，等助手读取",
        "本机读取 · 48 KB",
    ];
    assert_eq!(told, expected.map(|words| Some(text(words))));

    let asks = [0, 1, 2, 3, 4].map(|at| find(&rt, &format!("{}:ask", item(at))).and_then(|info| info.label));
    let asks = asks.map(|label| label.map(|label| label.to_string()));
    assert_eq!(asks, [None, Some(text("重新读取 2.docx")), Some(text("请助手读取 3.xlsx")), None, None]);
    for at in [1, 2] {
        let part = PartId::new(format!("msg_1:file:{at}")).unwrap();
        let asks = FeatureAction::AskToRead { message: message("msg_1"), part };
        assert_eq!(does(&mut rt, &props, &format!("{}:ask", item(at))), Some(asks));
    }
    // While the chat goes back to one of its messages the next one is not the user's to change.
    let moves = ViewProps { moving: true, ..props };
    let mut rt = runtime(&moves);
    assert!(find(&rt, &format!("{}:ask", item(1))).is_none());
    assert_eq!(press(&mut rt, &item(1)), None);
}

/// The pictures of a message stand before its other files, and open large, also while it is on its way.
#[test]
fn a_picture_of_a_message_is_seen_and_opens_large() {
    let picture = |at: usize, size| {
        let part = format!("msg_1:file:{at}");
        with_file("msg_1", &part, pictured(size, file("", &format!("{at}.png"))))
    };
    let document = with_file("msg_1", "msg_1:file:2", file("", "说明.pdf"));
    let props = chat(vec![asked("msg_1", "看一下"), picture(0, (480, 240)), picture(1, (60, 60)), document]);
    let mut rt = runtime(&props);
    let open = |at: usize| format!("conversation/item-msg_1:file:{at}:open");
    let extent = |rt: &Runtime<Window>, at: usize| {
        let [.., width, height] = element(rt, &open(at)).rect;
        (width - 2.0, height - 2.0)
    };
    assert_eq!([extent(&rt, 0), extent(&rt, 1)], [(104.0, 52.0), (60.0, 60.0)], "two beside each other");
    let below = element(&rt, "conversation/item-msg_1:file:2").rect[1];
    assert!(below > element(&rt, &open(0)).rect[1] + 52.0, "the other file is under them");
    for at in [0, 1] {
        let id = format!("msg_1:file:{at}");
        assert_eq!(does(&mut rt, &props, &open(at)), Some(FeatureAction::OpenPicture(id)));
    }

    let attachments = vec![pictured((480, 240), sent_as("msg_2:file:0", file("file:///新的.png", "新的.png")))];
    let sending = SendingView {
        message: message("msg_2"),
        text: text("还有这张"),
        comments: Vec::new(),
        attachments,
        waits: false,
        goes_on: false,
    };
    let props = ViewProps { sending: vec![sending], ..props };
    let mut rt = runtime(&props);
    let open = "conversation/item-msg_2:file:0:open";
    assert_eq!(element(&rt, open).rect[2], 242.0, "alone it is larger");
    assert_eq!(does(&mut rt, &props, open), Some(FeatureAction::OpenPicture(text("msg_2:file:0"))));
}

#[test]
fn the_tier_of_the_chat_stands_in_the_composer_and_another_can_be_picked() {
    let closed = chat(answered());
    let mut rt = runtime(&closed);
    assert!(shows(&rt, "自动"), "a new chat is automatic");
    assert_eq!(does(&mut rt, &closed, TIER_BUTTON), Some(FeatureAction::ToggleTiers));
    assert!(find(&rt, TIERS).is_none(), "the page opens it");

    let open = ViewProps { choosing_tier: true, tier: Some(PermissionTier::Ask), ..closed.clone() };
    let mut rt = runtime(&open);
    let rows = [0, 1, 2, 3].map(|index| read(&rt, &format!("{TIERS}#{index}")));
    let names = rows.each_ref().map(|row| row.label().unwrap());
    assert_eq!(names, ["只读", "请求审批", "自动（项目内沙盒）", "全部批准"]);
    let held = rows.each_ref().map(|row| format!("{:?}", row.toggled()));
    assert_eq!(held, ["Some(False)", "Some(True)", "Some(False)", "Some(False)"]);
    let hints =
        PermissionTier::ALL.map(|tier| I18nCatalog::new(Locale::ZhCn).text(Message::permission_tier_hint(tier)));
    assert_eq!(rows.each_ref().map(|row| row.description().unwrap()), hints, "each says what it does");
    for (index, tier) in PermissionTier::ALL.into_iter().enumerate().take(3) {
        assert_eq!(does(&mut rt, &open, &format!("{TIERS}#{index}")), Some(FeatureAction::SelectTier(tier)));
    }

    // Everything is allowed only after the question about it.
    let all = FeatureAction::SelectTier(PermissionTier::FullUnsandboxed);
    assert_eq!(does(&mut rt, &open, &format!("{TIERS}#3")), Some(FeatureAction::ToggleTiers));
    assert_eq!(read(&rt, TIER_ASK).role(), A11yRole::AlertDialog);
    assert_eq!(does(&mut rt, &open, &format!("{TIER_ASK}:confirm")), Some(all));
    assert!(find(&rt, TIER_ASK).is_none());
    assert_eq!(intent_action(&open, choose(TIERS, 4)), None);

    // A tier nobody knows is not made up.
    let unknown = ViewProps { tier: None, choosing_tier: true, ..closed };
    assert!(find(&runtime(&unknown), TIER_BUTTON).is_none());
}

#[test]
fn a_system_without_a_sandbox_is_said_to_have_none_and_every_tier_stays_to_be_picked() {
    let confined = ViewProps { choosing_tier: true, ..chat(answered()) };
    assert!(find(&runtime(&confined), NO_OS_SANDBOX).is_none());
    let open = ViewProps { os_sandbox: false, ..confined };
    let rt = runtime(&open);
    assert!(shows(&rt, I18nCatalog::new(Locale::ZhCn).text(Message::PermissionNoOsSandbox)));
    let rows = [0, 1, 2, 3].map(|index| read(&rt, &format!("{TIERS}#{index}")));
    assert!(rows.iter().all(|row| !row.is_disabled()));
    assert_eq!(rows[2].label(), Some("自动"), "what confines nothing is not called a sandbox");
}

#[test]
fn plans_are_made_in_a_mode_that_is_left_where_it_is_shown() {
    let off = chat(answered());
    let mut rt = runtime(&off);
    assert!(find(&rt, PLAN).is_none());
    press(&mut rt, ADD);
    let toggle = press(&mut rt, &format!("{ADD_ROWS}#1")).unwrap();
    assert_eq!(page_action(&off, toggle), Some(PageAction::TogglePlan));
    let on = ViewProps { plan: PlanView { is_on: true, locked: None }, ..off.clone() };
    let mut rt = runtime(&on);
    let leave = press(&mut rt, PLAN).unwrap();
    assert_eq!(page_action(&on, leave), Some(PageAction::TogglePlan));

    // A tier with an agent of its own does not let it be turned on, and says why.
    let locked = ViewProps {
        plan: PlanView { is_on: false, locked: Some(text("只读权限档固定使用它自己的 Agent")) },
        ..off
    };
    let mut rt = runtime(&locked);
    press(&mut rt, ADD);
    assert!(read(&rt, &format!("{ADD_ROWS}#1")).is_disabled() && shows(&rt, "只读权限档固定使用它自己的 Agent"));
    assert_eq!(page_action(&locked, toggle), None);
}

#[test]
fn a_narrow_composer_has_one_menu_for_what_has_no_room() {
    let models = ModelsView {
        chosen: Some(model(ModelSource::Platform, "flash", None)),
        efforts: efforts(),
        ..ModelsView::default()
    };
    let props = ViewProps { models, ..chat(answered()) };
    let more = "conversation/more";
    let rt = runtime(&props);
    assert!(find(&rt, more).is_none() && find(&rt, TIER_BUTTON).is_some() && find(&rt, EFFORT).is_some());
    let mut rt = drawn(view(&props), Locale::ZhCn, (440.0, 1500.0));
    assert!(find(&rt, TIER_BUTTON).is_none() && find(&rt, EFFORT).is_none());
    assert!(label(&rt, more).contains("自动"), "it says what holds: {}", label(&rt, more));

    let entry = |rt: &Runtime<Window>, words: &str| {
        let is_it = |info: &ElementInfo| {
            info.label.as_deref() == Some(words) && info.key.as_deref().is_some_and(|key| key.contains("more:popup#"))
        };
        rt.elements().into_iter().find(is_it).and_then(|info| info.key).unwrap_or_else(|| panic!("no {words}"))
    };
    press(&mut rt, more);
    let read_only = entry(&rt, "只读");
    assert_eq!(does(&mut rt, &props, &read_only), Some(FeatureAction::SelectTier(PermissionTier::ReadOnly)));
    press(&mut rt, more);
    let high = entry(&rt, "high");
    let picked = press(&mut rt, &high).unwrap();
    assert_eq!(page_action(&props, picked), Some(PageAction::SelectEffort(Some(efforts()[1].clone()))));
    press(&mut rt, more);
    let all = entry(&rt, "全部批准");
    assert_eq!(press(&mut rt, &all), None, "it asks first here too");
    assert!(find(&rt, TIER_ASK).is_some());
}

// ── the model ───────────────────────────────────────────────────────────────────────────────

fn models_open() -> ModelsView {
    let provider = |id: &str, model: Option<&str>| {
        let (name, id) = (format!("商家 {id}"), ProviderId::new(id).unwrap());
        ModelRowView::NeedsKey(ProviderView { id, name, vendor: None, model: model.map(text) })
    };
    let list = ModelListView {
        query: String::new(),
        // Not in the order of the list: that is the page's.
        rows: vec![
            ModelRowView::Model(model(ModelSource::Byok, "own", Some(SelectedInvalidReason::ProviderGone))),
            provider("zhipuai", Some("glm-5.3")),
            provider("moonshot", None),
            ModelRowView::Model(model(ModelSource::Platform, "flash", None)),
            ModelRowView::Model(model(ModelSource::Platform, "max", Some(SelectedInvalidReason::NeedsCredit))),
        ],
        purse: PurseView::SignedOut,
        price_basis: Some(text("以 flash 为基准")),
        ..ModelListView::default()
    };
    let chosen = Some(model(ModelSource::Platform, "flash", None));
    ModelsView { chosen, efforts: efforts(), list: Some(list), ..ModelsView::default() }
}

#[test]
fn the_model_of_the_next_message_is_chosen_in_the_composer() {
    let closed = ViewProps { models: ModelsView { list: None, ..models_open() }, ..chat(answered()) };
    let mut rt = runtime(&closed);
    assert!(shows(&rt, "模型 flash"));
    let toggle = press(&mut rt, MODEL_BUTTON).unwrap();
    assert_eq!(page_action(&closed, toggle), Some(PageAction::ToggleModels));
    assert_eq!(page_action(&closed, choose(MODELS, 0)), None, "there is no list to choose from");

    let open = ViewProps { models: models_open(), ..closed };
    let mut rt = runtime(&open);
    assert_eq!(read(&rt, MODEL_SEARCH).label(), Some("搜索模型"));
    let rows = [0, 1, 2, 3, 4].map(|index| read(&rt, &format!("{MODELS}#{index}")));
    let said = rows.each_ref().map(|row| row.label().unwrap());
    let names = ["模型 flash", "模型 max", "模型 own", "商家 zhipuai", "商家 moonshot"];
    assert!(said.iter().zip(names).all(|(said, name)| said.starts_with(name)), "{said:?}");
    // What a model costs stands there to compare, also where it cannot be chosen now; the user's own have no price here.
    let ends =
        ["支持推理,flash 的价格", "支持推理,余额不足 · max 的价格", "支持推理,当前不可用", "填写 API 密钥后可用"];
    assert!(said.iter().zip(ends).all(|(said, end)| said.ends_with(&format!(",{end}"))), "{said:?}");
    assert!(shows(&rt, "以 flash 为基准") && shows(&rt, "flash"));
    assert!(shows(&rt, "own · 我的商家") && shows(&rt, "glm-5.3 · 商家 zhipuai"));
    assert_eq!(said[4], "商家 moonshot,填写 API 密钥后可用", "none of its models is known");
    assert_eq!(rows.each_ref().map(|row| row.is_disabled()), [false, false, true, false, false]);

    let wants = [0, 1, 3].map(|index| {
        let pressed = press(&mut rt, &format!("{MODELS}#{index}")).unwrap();
        page_action(&open, pressed).unwrap()
    });
    let flash = PageAction::SelectModel(model(ModelSource::Platform, "flash", None).key);
    let key = PageAction::EnterKey(ProviderId::new("zhipuai").unwrap());
    assert_eq!(wants, [flash, PageAction::TopUp, key]);
    let sign_in = press(&mut rt, "conversation/models-sign-in").unwrap();
    assert_eq!(page_action(&open, sign_in), Some(PageAction::SignIn));
    let add = press(&mut rt, "conversation/models-more#0").unwrap();
    assert_eq!(page_action(&open, add), Some(PageAction::AddProvider));
    // What the reason is about cannot be chosen past it.
    assert_eq!((page_action(&open, choose(MODELS, 1)), page_action(&open, choose(MODELS, 9))), (None, None));

    // A supplier nobody has a name for goes by what the programs call it.
    let ModelRowView::Model(own) = open.models.list.as_ref().unwrap().rows[0].clone() else { panic!() };
    let list = ModelListView {
        rows: vec![ModelRowView::Model(ModelView { supplier: None, ..own })],
        ..ModelListView::default()
    };
    assert!(shows(
        &runtime(&ViewProps { models: ModelsView { list: Some(list), ..models_open() }, ..open }),
        "own · mine"
    ));
}

/// Over the models stands what those of the platform are paid from, with what helps where that is not known.
#[test]
fn the_open_list_says_what_pays_for_its_models() {
    let words = |words: &str| words.to_owned();
    let read_account = ("conversation/models-read-account", PageAction::ReadAccount);
    let sign_in = ("conversation/models-sign-in", PageAction::SignIn);
    let stands = [
        (PurseView::Reading, A11yRole::Status, "正在读取账户状态…", None),
        (PurseView::Unread, A11yRole::Alert, "账户信息读取失败", Some(read_account.clone())),
        (PurseView::SignedOut, A11yRole::Status, "登录解锁 Code Puppy 模型", Some(sign_in.clone())),
        (PurseView::Empty, A11yRole::Status, "余额不足 · 充值后解锁代理", None),
        (PurseView::Plan(words("Pro 会员 · 剩余 5 额度")), A11yRole::Status, "Pro 会员 · 剩余 5 额度", None),
        (PurseView::Balance(words("钱包余额 ¥3.00")), A11yRole::Status, "钱包余额 ¥3.00", None),
    ];
    for (purse, role, says, helps) in stands {
        let mut props = ViewProps { models: models_open(), ..chat(answered()) };
        props.models.list.as_mut().unwrap().purse = purse;
        let mut rt = runtime(&props);
        let line = read(&rt, "conversation/models-purse");
        assert_eq!((line.role(), line.label()), (role, Some(says)));
        for (key, _) in [&read_account, &sign_in] {
            assert_eq!(
                find(&rt, key).is_some(),
                helps.as_ref().is_some_and(|(helps, _)| helps == key),
                "{says}: {key}"
            );
        }
        if let Some((key, asks)) = helps {
            let pressed = press(&mut rt, key).unwrap();
            assert_eq!(page_action(&props, pressed), Some(asks));
        }
    }
}

/// Models that could not be listed are missed where they would stand, and an old list says under it from when it is.
/// Each of these places asks for the lists again.
#[test]
fn the_open_list_says_what_is_missing_from_it_and_how_old_it_is() {
    let mut props = ViewProps { models: models_open(), ..chat(answered()) };
    let old = "当前使用 今天 09:12 同步的清单 · 服务器出错";
    let list = props.models.list.as_mut().unwrap();
    *list = ModelListView {
        rows: list.rows.drain(..).filter(|row| matches!(row, ModelRowView::NeedsKey(_))).collect(),
        is_unfetched: true,
        unlisted: vec![ModelSource::Platform, ModelSource::Byok],
        outdated: Some(text(old)),
        ..ModelListView::default()
    };
    let mut rt = runtime(&props);
    assert!(shows(&rt, "平台模型清单尚未获取") && shows(&rt, "连上网络后会自动获取。自带密钥的模型照常可用。"));
    assert_eq!(read(&rt, "conversation/models-outdated").label(), Some(old));
    for place in ["platform", "own", "outdated"] {
        let pressed = press(&mut rt, &format!("conversation/models-{place}-again")).unwrap();
        assert_eq!(page_action(&props, pressed), Some(PageAction::ReadLists), "{place}");
    }
    // What stands among the rows is none of them.
    let first = press(&mut rt, &format!("{MODELS}#0")).unwrap();
    assert_eq!(page_action(&props, first), Some(PageAction::EnterKey(ProviderId::new("zhipuai").unwrap())));

    // A search that finds nothing says that as well.
    let list = props.models.list.as_mut().unwrap();
    (list.query, list.rows) = (text("opus"), Vec::new());
    let rt = runtime(&props);
    assert!(shows(&rt, "无匹配模型") && shows(&rt, "平台模型清单尚未获取"));
    // All of it is there: nothing is said of the lists.
    let whole = ViewProps { models: models_open(), ..props };
    let rt = runtime(&whole);
    let said = ["暂时取不到", "平台模型清单尚未获取", "无匹配模型"].map(|words| shows(&rt, words));
    assert_eq!((said, find(&rt, "conversation/models-outdated").is_some()), ([false; 3], false));
}

#[test]
fn how_much_a_model_thinks_is_chosen_from_what_it_can_be_told() {
    let props = ViewProps { models: ModelsView { list: None, ..models_open() }, ..chat(answered()) };
    let mut rt = runtime(&props);
    press(&mut rt, EFFORT);
    let rows = [0, 1, 2].map(|index| read(&rt, &format!("{EFFORTS}#{index}")));
    assert_eq!(rows.each_ref().map(|row| row.label().unwrap()), ["默认", "low", "high"]);
    assert_eq!(format!("{:?}", rows[0].toggled()), "Some(True)");
    let high = press(&mut rt, &format!("{EFFORTS}#2")).unwrap();
    assert_eq!(page_action(&props, high), Some(PageAction::SelectEffort(Some(efforts()[1].clone()))));
    assert_eq!(page_action(&props, choose(EFFORTS, 0)), Some(PageAction::SelectEffort(None)));
    assert_eq!(page_action(&props, choose(EFFORTS, 3)), None);

    // One that cannot be told says so and offers nothing.
    let fixed = ViewProps { models: ModelsView { efforts: Vec::new(), list: None, ..models_open() }, ..props };
    let mut rt = runtime(&fixed);
    press(&mut rt, EFFORT);
    assert!(find(&rt, &format!("{EFFORTS}#0")).is_none());
    assert!(find(&rt, &popup_key(EFFORT)).is_some(), "why is said there");
    assert_eq!(page_action(&fixed, choose(EFFORTS, 0)), None);
}

// ── the list of a typed sign ────────────────────────────────────────────────────────────────

fn offers() -> OffersView {
    let line = |name: &str, tag: Option<Message>, enabled| OfferLineView {
        icon: OfferIcon::Command,
        look: OfferLook::Name,
        name: text(name),
        detail: text("说明"),
        tag,
        is_own: false,
        enabled,
    };
    let group = |title, lines| OfferGroupView { title: Some(title), hint: None, lines };
    let files = group(Message::ComposerGroupFiles, Vec::new());
    let add = OfferLineView { icon: OfferIcon::Attach, ..line("添加附件", None, true) };
    OffersView {
        are_mentions: false,
        groups: vec![
            group(Message::ComposerGroupAdd, vec![add, line("计划模式", None, false)]),
            OfferGroupView { hint: Some(Message::ComposerSearchFiles), ..files },
            group(Message::ComposerGroupExtensions, vec![line("扩展市场…", Some(Message::ComposerFromBuiltin), true)]),
        ],
        marked: 2,
    }
}

/// The lines count through all the groups, and one that cannot be picked is not.
#[test]
fn the_open_list_is_picked_from_by_its_place() {
    let props = ViewProps { offers: Some(offers()), ..typed("/") };
    let mut rt = runtime(&props);
    let marked = format!("{OFFERS}#2");
    assert!(label(&rt, &marked).starts_with("扩展市场…") && shows(&rt, "内置"));
    assert!(shows(&rt, "↵"), "the key that adds a file");
    assert_eq!(read(&rt, &marked).is_selected(), Some(true));
    assert!(shows(&rt, I18nCatalog::new(Locale::ZhCn).text(Message::ComposerSearchFiles)));
    assert_eq!(does(&mut rt, &props, &marked), Some(FeatureAction::PickOffer(2)));
    let picks = [0, 1, 3].map(|index| intent_action(&props, choose(OFFERS, index)));
    assert_eq!(picks, [Some(FeatureAction::PickOffer(0)), None, None]);

    let nothing = OffersView { are_mentions: true, groups: Vec::new(), marked: 0 };
    let nothing = ViewProps { offers: Some(nothing), ..typed("@zzz") };
    assert!(shows(&runtime(&nothing), "无匹配"));
    assert_eq!(intent_action(&nothing, choose(OFFERS, 0)), None);
    assert!(find(&runtime(&typed("hi")), OFFERS).is_none());
}

// ── the chat as a whole ─────────────────────────────────────────────────────────────────────

/// A chat whose context and figures are open.
fn whole() -> ViewProps {
    let part = |name, tokens: u64, amount: &str| ContextPartView { name, tokens, amount: text(amount) };
    let rules = ContextSourceView {
        icon: IconName::FileText,
        name: text("AGENTS.md"),
        kind: Message::ContextRule,
        amount: Some(text("500")),
    };
    let detail = ContextDetailView {
        parts: vec![part(Message::ContextRules, 1_500, "1,500"), part(Message::ContextConversation, 32_000, "3.2 万")],
        left: Some(part(Message::ContextLeft, 166_500, "16.7 万")),
        sources: vec![rules],
        can_compact: false,
    };
    let context =
        ContextView { percent: Some(17), amount: text("已用 3.4 万 / 共 20.0 万"), detail: Some(detail) };
    let info = ChatInfoView { figures: Some(Err(Message::ChatInfoGone)), exporting: true, exported: None };
    ViewProps { context: Some(context), info: Some(info), ..chat(answered()) }
}

#[test]
fn how_full_the_context_is_stands_in_the_composer_and_with_what_behind_it() {
    let nothing = chat(answered());
    let open = UiIntent::Command(CONTEXT_COMMAND);
    assert!(find(&runtime(&nothing), CONTEXT_BUTTON).is_none());
    assert_eq!(intent_action(&nothing, open), None);

    let mut props = whole();
    let mut rt = runtime(&props);
    assert_eq!(label(&rt, CONTEXT_BUTTON), "上下文用量 17%");
    assert_eq!(element(&rt, CONTEXT_AMOUNT).text.as_deref(), Some("已用 3.4 万 / 共 20.0 万"));
    for words in ["规则与记忆", "1,500", "对话", "3.2 万", "剩余", "16.7 万", "AGENTS.md", "规则", "500"] {
        assert!(shows(&rt, words), "{words}");
    }
    assert!(element(&rt, COMPACT).disabled);
    assert_eq!(intent_action(&props, UiIntent::Command(COMPACT_COMMAND)), None, "there is no room to win");
    props.context.as_mut().unwrap().detail.as_mut().unwrap().can_compact = true;
    rt = runtime(&props);
    assert_eq!(does(&mut rt, &props, COMPACT), Some(FeatureAction::Compact));
    assert_eq!(does(&mut rt, &props, CONTEXT_BUTTON), Some(FeatureAction::ToggleContext));

    // How much its model takes is not known: what is used is said.
    let unknown = ContextView { percent: None, amount: text("已用 3.4 万"), detail: None };
    let unknown = ViewProps { context: Some(unknown), ..props };
    assert_eq!(label(&runtime(&unknown), CONTEXT_BUTTON), "上下文 已用 3.4 万");
}

#[test]
fn the_figures_of_a_chat_and_its_export_stand_at_the_end_of_the_title_bar() {
    assert_eq!(tools(&ViewProps::new(None)), None, "there is no chat yet");
    assert_eq!(intent_action(&ViewProps::new(None), UiIntent::Command(INFO_COMMAND)), None);
    let bar = |props: &ViewProps| drawn(tools(props).unwrap(), Locale::ZhCn, (900.0, 700.0));
    let does = |rt: &mut Runtime<Window>, props: &ViewProps, key: &str| does(rt, props, key);

    let closed = chat(answered());
    assert_eq!(does(&mut bar(&closed), &closed, INFO_BUTTON), Some(FeatureAction::ToggleInfo));
    let mut props = whole();
    let rt = bar(&props);
    assert!(shows(&rt, "找不到这个会话"));
    assert!([EXPORT_MARKDOWN, EXPORT_JSON].iter().all(|key| element(&rt, key).disabled), "one is on its way");
    assert_eq!(intent_action(&props, UiIntent::Command(EXPORT_JSON_COMMAND)), None);

    let figures = Some(Ok(vec![(text("消息"), text("4"))]));
    props.info = Some(ChatInfoView { figures, exporting: false, exported: Some(text("已导出 /tmp/a.md")) });
    let mut rt = bar(&props);
    assert!(shows(&rt, "消息") && shows(&rt, "4"));
    assert_eq!(element(&rt, EXPORTED).text.as_deref(), Some("已导出 /tmp/a.md"));
    assert_eq!(does(&mut rt, &props, EXPORT_MARKDOWN), Some(FeatureAction::ExportMarkdown));
    assert_eq!(does(&mut rt, &props, EXPORT_JSON), Some(FeatureAction::ExportJson));
}

// ── what is asked ───────────────────────────────────────────────────────────────────────────

fn asks_for(index: usize, title: &str, control: ElicitationControl) -> ElicitationFieldView {
    ElicitationFieldView { index, title: text(title), help: None, required: false, control }
}

fn option(label: &str, detail: Option<&str>, is_picked: bool) -> ElicitationOptionView {
    ElicitationOptionView { label: text(label), detail: detail.map(text), is_picked }
}

/// What the assistant wants to know.
fn question() -> ElicitationView {
    let audience = vec![option("团队", Some("只写进展"), false), option("领导", None, true)];
    let audience = ElicitationControl::Options { options: audience, is_multiple: false, own: Some(String::new()) };
    let parts = vec![option("进展", None, true), option("风险", None, false)];
    let parts = ElicitationControl::Options { options: parts, is_multiple: true, own: None };
    let mut fields = vec![asks_for(0, "读者", audience), asks_for(1, "写哪几部分？", parts)];
    fields[0].help = Some(text("周报给谁看？"));
    ElicitationView {
        title: text("Questions"),
        source: None,
        is_question: true,
        fields,
        is_supported: true,
        complete: true,
        is_unfilled: false,
        status: ElicitationStatus::Open { refused: false },
    }
}

/// The form of a connector.
fn form() -> ElicitationView {
    let options = vec![option("预发", Some("给同事看"), false), option("正式", None, true)];
    let options = ElicitationControl::Options { options, is_multiple: false, own: Some(text("自己的")) };
    let version = ElicitationControl::Typed { text: String::new(), placeholder: Some(text("1.2.0")) };
    let told = vec![option("邮件", None, true), option("飞书", None, false)];
    let told = ElicitationControl::Options { options: told, is_multiple: true, own: None };
    let page = ElicitationControl::Page { url: text("https://example.com/authorize") };
    let mut fields = vec![
        asks_for(0, "环境", options),
        asks_for(2, "版本号", version),
        asks_for(3, "通知同事", ElicitationControl::Switch { on: true }),
        asks_for(4, "通知方式", told),
        asks_for(5, "登录", page),
    ];
    fields[0].required = true;
    fields[1].help = Some(text("留空用最新版"));
    ElicitationView { title: text("部署到哪里？"), is_question: false, fields, ..question() }
}

fn asked_with(asked: ElicitationView, change: fn(&mut ElicitationView)) -> ViewProps {
    let mut asked = asked;
    change(&mut asked);
    ViewProps { elicitation: Some(asked), ..chat(Vec::new()) }
}

/// Whether what is asked can be sent and be left as `props` stand.
fn can(props: &ViewProps) -> (bool, bool) {
    let [submit, cancel] = ["conversation.elicitation.submit", "conversation.elicitation.cancel"];
    let has = |command| intent_action(props, UiIntent::Command(command)).is_some();
    (has(submit), has(cancel))
}

#[test]
fn what_the_assistant_asks_is_answered_while_the_chat_stays_usable() {
    let props = ViewProps { elicitation: Some(question()), ..waiting_for_approval() };
    let mut rt = runtime(&props);
    let card = read(&rt, "conversation/elicitation");
    assert_eq!((card.role(), card.label()), (A11yRole::Group, Some("提问")), "the title of the engine is not shown");
    for words in ["读者", "周报给谁看？", "团队", "领导", "写哪几部分？", "进展", "风险"] {
        assert!(shows(&rt, words), "{words}");
    }
    for key in [COMPOSER, STOP, APPROVAL, TIER_BUTTON] {
        assert!(!element(&rt, key).inert, "{key} goes with the question");
    }
    let answers = |field: usize| [0, 1].map(|index| read(&rt, &format!("{}#{index}", elicitation_options(field))));
    let [audience, parts] = [answers(0), answers(1)];
    assert_eq!(audience.each_ref().map(|answer| answer.role()), [A11yRole::RadioButton; 2]);
    assert_eq!(parts.each_ref().map(|answer| answer.role()), [A11yRole::CheckBox; 2]);
    assert_eq!(audience[0].description(), Some("只写进展"), "what an answer means");
    let is_on = |answer: &A11yNode| answer.toggled().map(|toggled| format!("{toggled:?}")).unwrap_or_default();
    assert_eq!(audience.each_ref().map(is_on), ["False", "True"]);
    assert_eq!(parts.each_ref().map(is_on), ["True", "False"]);
    let own = [0, 1].map(|field| find(&rt, elicitation_input(field)).is_some());
    assert_eq!(own, [true, false], "where an answer of the user's own is allowed");

    let first = format!("{}#0", elicitation_options(0));
    assert_eq!(does(&mut rt, &props, &first), Some(FeatureAction::PickElicitation { field: 0, option: 0 }));
    assert_eq!(does(&mut rt, &props, ELICITATION_SUBMIT), Some(FeatureAction::SubmitElicitation));
    assert_eq!(does(&mut rt, &props, ELICITATION_CANCEL), Some(FeatureAction::CancelElicitation));

    let unanswered = asked_with(question(), |asked| asked.complete = false);
    assert!(element(&runtime(&unanswered), ELICITATION_SUBMIT).disabled);
    let refused = asked_with(question(), |asked| asked.status = ElicitationStatus::Open { refused: true });
    let settling = asked_with(question(), |asked| asked.status = ElicitationStatus::Settling);
    let late = asked_with(question(), |asked| asked.status = ElicitationStatus::TimedOut);
    let left = [&unanswered, &refused, &settling, &late].map(can);
    assert_eq!(left, [(false, true), (true, true), (false, false), (false, false)]);
    assert_eq!(element(&runtime(&refused), ELICITATION_REFUSED).role, "alert");
    let rt = runtime(&settling);
    assert!(find(&rt, ELICITATION_REFUSED).is_none() && element(&rt, elicitation_input(0)).disabled);
    let rt = runtime(&late);
    assert!(shows(&rt, "提问已超时") && find(&rt, ELICITATION_SUBMIT).is_none() && !shows(&rt, "Questions"));
}

#[test]
fn a_form_is_filled_in_and_says_what_it_lacks_once_it_is_sent() {
    let props = ViewProps { elicitation: Some(form()), ..waiting_for_approval() };
    let mut rt = runtime(&props);
    let title = element(&rt, "conversation/elicitation");
    assert_eq!((title.role, title.label.as_deref()), ("region", Some("部署到哪里？")));
    for words in ["环境", "正式", "版本号", "1.2.0", "留空用最新版", "通知方式", "https://example.com/authorize"]
    {
        assert!(shows(&rt, words), "{words}");
    }
    let environment = read(&rt, elicitation_options(0));
    assert_eq!((environment.role(), environment.value()), (A11yRole::ComboBox, Some("正式")));
    assert!(environment.is_required());
    let typed = [0, 1, 2, 3, 4].map(|field| find(&rt, elicitation_input(field)).is_some());
    assert_eq!(typed, [true, false, true, false, false], "one of the user's own, and the text");
    assert_eq!((elicitation_field(elicitation_input(2)), elicitation_field(COMPOSER)), (Some(2), None));

    // Each control says which field it is of.
    let picks = |field, option| Some(FeatureAction::PickElicitation { field, option });
    assert_eq!(press(&mut rt, elicitation_options(0)), None, "the list opens by itself");
    assert_eq!(does(&mut rt, &props, &format!("{}#0", elicitation_options(0))), picks(0, 0));
    assert_eq!(does(&mut rt, &props, elicitation_options(3)), picks(3, 0));
    let (x, y) = rt.find(elicitation_options(3)).unwrap();
    rt.wheel(x, y, -400.0);
    settle(&mut rt);
    assert_eq!(does(&mut rt, &props, &format!("{}#1", elicitation_options(4))), picks(4, 1));
    let page = does(&mut rt, &props, elicitation_page(5));
    assert_eq!(page, Some(FeatureAction::OpenElicitationPage { field: 5 }));
    let others = [(0, 2), (1, 0), (2, 0), (5, 0)];
    let others = others.map(|(field, index)| intent_action(&props, choose(elicitation_options(field), index)));
    assert_eq!(others, [None, None, None, None], "nothing like it is offered");
    assert_eq!(does(&mut rt, &props, ELICITATION_SUBMIT), Some(FeatureAction::SubmitElicitation));
    assert_eq!(does(&mut rt, &props, ELICITATION_CANCEL), Some(FeatureAction::CancelElicitation));

    // It can be sent before it is complete, and says then what is missing.
    let empty = |asked: &mut ElicitationView| {
        asked.complete = false;
        if let ElicitationControl::Options { options, own, .. } = &mut asked.fields[0].control {
            (options[1].is_picked, *own) = (false, Some(String::new()));
        }
    };
    let begun = asked_with(form(), empty);
    let mut rt = runtime(&begun);
    assert!(!shows(&rt, "必填"), "it does not say so before");
    let missing = FeatureAction::Page(PageAction::NameMissing);
    assert_eq!(does(&mut rt, &begun, ELICITATION_SUBMIT), Some(missing));
    let mut lacks = begun.clone();
    lacks.elicitation.as_mut().unwrap().is_unfilled = true;
    let rt = runtime(&lacks);
    assert!(shows(&rt, "必填") && read(&rt, elicitation_options(0)).invalid().is_some());
    assert!(find(&rt, ELICITATION_REFUSED).is_none(), "it is said where it is missing");
    // The engine's rules say no to what is there, and the page does not know which rule.
    let unfit = asked_with(form(), |asked| (asked.complete, asked.is_unfilled) = (false, true));
    let unfit = element(&runtime(&unfit), ELICITATION_REFUSED);
    assert_eq!(unfit.role, "alert");

    // One this page cannot show is not sent unseen.
    let unknown = asked_with(form(), |asked| asked.is_supported = false);
    let too_long = asked_with(form(), |asked| asked.fields[4].index = 24);
    let settling = asked_with(form(), |asked| asked.status = ElicitationStatus::Settling);
    let late = asked_with(form(), |asked| asked.status = ElicitationStatus::TimedOut);
    let left = [&begun, &unknown, &too_long, &settling, &late].map(can);
    assert_eq!(left, [(true, true), (false, true), (false, true), (false, false), (false, false)]);
    for unseen in [&unknown, &too_long] {
        let rt = runtime(unseen);
        assert!(shows(&rt, I18nCatalog::new(Locale::ZhCn).text(Message::ElicitationUnsupported)));
        assert!(find(&rt, ELICITATION_SUBMIT).is_none() && find(&rt, elicitation_input(2)).is_none());
    }
    let rt = runtime(&settling);
    assert!([elicitation_input(2), ELICITATION_CANCEL].iter().all(|key| element(&rt, key).disabled));
    assert!(shows(&runtime(&late), "提问已超时") && shows(&runtime(&late), "部署到哪里？"));
}

// ── subagents ───────────────────────────────────────────────────────────────────────────────

/// The turn is over and two subagents go on. The page says so and a stop ends them, once; each can be opened, and
/// what one of them asks says whose it is.
#[test]
fn subagents_at_work_are_named_opened_and_stopped() {
    let session = |id: &str| SessionId::new(id).unwrap();
    let helper =
        |id: &str, title: &str, is_stopping| HelperView { session: session(id), title: text(title), is_stopping };
    let mut asked = waiting_for_approval();
    asked.approval.as_mut().unwrap().source = Some(text("子会话 · 核对数字"));
    let props = ViewProps {
        execution: ExecutionView::Idle,
        queued: Vec::new(),
        draft: String::new(),
        attachments: Vec::new(),
        elicitation: Some(ElicitationView { source: Some(text("子会话 · 排班")), ..question() }),
        helpers: vec![helper("ses_a", "核对数字", false), helper("ses_b", "", true)],
        ..asked
    };
    assert_eq!(view(&props).validate(), Ok(()));
    let mut rt = runtime(&props);
    let line = |rt: &Runtime<Window>, id| label(rt, &fold_key(&helper_key(&session(id))));
    assert_eq!((line(&rt, "ses_a").as_str(), line(&rt, "ses_b").trim()), ("子会话 核对数字", "子会话"));
    assert_eq!(label(&rt, &approval_part_key(APPROVAL, "source")), "子会话 · 核对数字");
    assert_eq!(label(&rt, ELICITATION_SOURCE), "子会话 · 排班");
    // Also a connector's form, and a question nobody answered in time.
    let connector = runtime(&asked_with(form(), |asked| asked.source = Some(text("子会话 · 部署"))));
    assert_eq!(label(&connector, ELICITATION_SOURCE), "子会话 · 部署");
    let late = |asked: &mut ElicitationView| {
        (asked.source, asked.status) = (Some(text("子会话 · 排班")), ElicitationStatus::TimedOut);
    };
    assert!(shows(&runtime(&asked_with(question(), late)), "子会话 · 排班"));

    assert_eq!(press(&mut rt, &fold_key(&helper_key(&session("ses_b")))), None);
    let opens = format!("{}:open", helper_key(&session("ses_b")));
    assert_eq!(does(&mut rt, &props, &opens), Some(FeatureAction::OpenChat(session("ses_b"))));

    assert_eq!((label(&rt, STOP).as_str(), does(&mut rt, &props, STOP)), ("停止生成", Some(FeatureAction::Stop)));
    // What is written meanwhile can be sent as before: the turn is over.
    let typed = ViewProps { draft: text("顺便看看库存"), ..props.clone() };
    let mut sends = runtime(&typed);
    assert!(find(&sends, STOP).is_none());
    assert_eq!(does(&mut sends, &typed, SEND), Some(FeatureAction::Send));
    assert_eq!(intent_action(&typed, HALT), Some(FeatureAction::Stop), "its shortcut still ends them");

    let stopped = ViewProps { helpers: vec![helper("ses_b", "", true)], ..props };
    assert_eq!((find(&runtime(&stopped), STOP).is_none(), intent_action(&stopped, HALT)), (true, None));
    let alone = ViewProps { helpers: Vec::new(), ..stopped };
    assert!(find(&runtime(&alone), TO_PARENT).is_none());

    // In the chat of a subagent there is a way back.
    let parent = Some(ParentView { session: session("ses_1"), title: text("月度核对") });
    let of_a_helper = ViewProps { parent, ..alone };
    let mut rt = runtime(&of_a_helper);
    assert!(shows(&rt, "月度核对"));
    assert_eq!(does(&mut rt, &of_a_helper, TO_PARENT), Some(FeatureAction::OpenChat(session("ses_1"))));
}

#[test]
fn subagent_step_shows_work_model_payer_and_instead_of_without_collapsing_distinct_models() {
    let byok = ToolCardView {
        work_model: Some(Box::new(SubagentModelView {
            model: text("Claude Sonnet 4"),
            payer: Message::StepPayerUser,
            instead_of: None,
        })),
        ..card("subagent", ToolSourceView::Builtin, Some("查代码"), ToolStatusView::Done)
    };
    let fallback = ToolCardView {
        work_model: Some(Box::new(SubagentModelView {
            model: text("DeepSeek V4 Flash"),
            payer: Message::AccountMenuPlatform,
            instead_of: Some(text("Claude Opus 4")),
        })),
        ..card("subagent", ToolSourceView::Builtin, Some("写总结"), ToolStatusView::Done)
    };
    let rows = vec![
        asked("msg_1", "分工处理"),
        row("call_1", TimelineItemView::ToolCard(byok)),
        row("call_2", TimelineItemView::ToolCard(fallback)),
    ];
    let props = chat(rows);
    assert_eq!(view(&props).validate(), Ok(()));
    let mut rt = runtime(&props);
    press(&mut rt, "conversation/turn-msg_1:steps");
    let first = label(&rt, "conversation/item-call_1");
    let second = label(&rt, "conversation/item-call_2");
    assert!(first.contains("Claude Sonnet 4 · 自带密钥"), "{first:?}");
    assert!(second.contains("DeepSeek V4 Flash · 平台计费 · 未用 Claude Opus 4"), "{second:?}");
}

/// A call that tells how far it is says so on its line and over the steps, in the place of what it does. Another tool of
/// ours without words of its own does as well.
#[test]
fn a_step_says_how_far_it_is_with_a_video() {
    let at = |name: &str, source: ToolSourceView, does: Message, amount: &str| ToolCardView {
        progress: Some(Box::new(StepProgress { does, amount: text(amount) })),
        ..card(name, source, Some("里面说了什么"), ToolStatusView::Running)
    };
    let shown = |call: ToolCardView| {
        let rows = vec![asked("msg_1", "看看这个视频"), row("call_1", TimelineItemView::ToolCard(call))];
        let props = ViewProps { execution: ExecutionView::Running, ..chat(rows) };
        assert_eq!(view(&props).validate(), Ok(()));
        // The steps of a turn that runs are shown already.
        let rt = runtime(&props);
        (label(&rt, "conversation/turn-msg_1:steps"), label(&rt, "conversation/item-call_1"))
    };
    let (now, step) =
        shown(at("cloud_video_understand", ToolSourceView::Cloud, Message::StepVideoUploading, "0 B / 3.5 MB"));
    assert!(now.contains("正在上传") && now.contains("0 B / 3.5 MB"), "{now:?}");
    assert!(step.contains("正在上传") && step.contains("0 B / 3.5 MB") && !step.contains("里面说了什么"), "{step:?}");
    let (now, step) = shown(at("cloud_video_understand", ToolSourceView::Cloud, Message::StepVideoUnderstanding, ""));
    assert!(now.contains("正在理解视频") && step.contains("正在理解视频"), "{now:?} {step:?}");
    let (now, step) = shown(at("transcript", ToolSourceView::Bundled, Message::StepVideoTranscribing, "01:05 / 10:00"));
    assert!(now.contains("正在转写") && step.contains("01:05 / 10:00"), "{now:?} {step:?}");
}

#[test]
fn queued_row_shows_run_tier_and_review_comments_count_without_changing_text() {
    let mut first = queued("in_1", "顺便改下标题", PromptDelivery::Queue);
    first.tier = Some(PermissionTier::Auto);
    first.comments = 2;
    let mut only_comments = queued("in_2", "", PromptDelivery::Queue);
    only_comments.comments = 1;
    only_comments.tier = Some(PermissionTier::Ask);
    let props = ViewProps { execution: ExecutionView::Running, queued: vec![first, only_comments], ..chat(vec![]) };
    assert_eq!(view(&props).validate(), Ok(()));
    let rt = runtime(&props);
    assert!(label(&rt, "conversation/queue#0").contains("2 条审查评论 · 按「自动」运行"));
    assert!(label(&rt, "conversation/queue#1").contains("1 条审查评论"));
    assert!(label(&rt, "conversation/queue#1").contains("按「请求审批」运行"));
}
