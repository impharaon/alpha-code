//! The pages of the gallery that show a chat: its messages, the composer and what that opens.

use std::sync::LazyLock;
use std::time::{SystemTime, UNIX_EPOCH};

use codepuppy_contracts::session::{AnsweredQuestion, PlannedTask, SentComment, TaskState};
use codepuppy_ui::components::{
    AlertDialog, AnswerFoot, ApprovalDockCard, ApprovalProvenance, ApprovalTarget, AttachedPicture, AttachmentChip,
    AttachmentState, Button, CallLook, ChatNotice, ChatPage, ChoiceEntry, ChoiceMark, ChoiceMenu, ChoiceRow,
    CommentCard, CompactionNote, ComposerChip, ComposerFold, ComposerIcon, ComposerNotice, ComposerPanel,
    ComposerSurface, ComposerTray, DockLine, ExtensionCard, Glyph, Item, LogoSize, Mark, Markdown, MenuItem, ModeDot,
    NoticeLook, OfferGroup, OfferIcon, OfferList, OfferLook, OfferRow, OptionPills, PanelNotice, PanelSide, Picture,
    PictureCard, PictureDialog, PicturePlace, PictureRoute, PictureSign, PictureTray, ProducedFile, QuestionBubble,
    QuestionCall, QuestionCard, QuestionPart, QueuedInput, QueuedInputsBar, Risk, SearchField, SendButton, SendState,
    Stack, Status, StatusMark, StepDetail, StepIcon, StepsNow, TaskList, TextField, TierLook, TurnEnd, TurnNotice,
    TurnStep, TurnStepState, TurnSteps, offer_row_key,
};
use codepuppy_ui::{IconName, Message, Node, Tone, nodes};

use super::striped;

const TEXT: &str = "gallery/composer";
const OFFERS: &str = "gallery/offers";
const GO: &str = "gallery.press";

/// When what goes on in the gallery began: a minute before it was opened, in milliseconds since the epoch.
static BEGAN: LazyLock<Option<i64>> = LazyLock::new(|| {
    let opened = SystemTime::now().duration_since(UNIX_EPOCH).ok()?;
    i64::try_from(opened.as_millis()).ok().map(|opened| opened - 60_000)
});

fn say(words: &str) -> String {
    words.to_owned()
}

/// The panel with the permission levels.
fn tiers(chosen: usize, is_under: bool, is_open: bool) -> Node {
    let levels = [
        (TierLook::ReadOnly, "只读", "只能查看，不会改动任何文件"),
        (TierLook::Ask, "编辑前询问", "改动文件或运行命令前先问你"),
        (TierLook::Auto, "自动（项目内沙盒）", "在项目文件夹内自动进行，越界时询问"),
        (TierLook::Unsandboxed, "全部批准", "不再询问，也不限制能改动哪里"),
    ];
    let (tier, name, _) = levels[chosen];
    let chip = ComposerChip::tier("gallery/tier", tier, say(name)).name(say("会话权限")).tip(say("会话权限"));
    let rows = levels.map(|(tier, name, detail)| {
        let row = ChoiceRow::new(say(name)).mark(tier).detail(say(detail));
        if tier == TierLook::Unsandboxed { row.asks("gallery/ask-all") } else { row }
    });
    let title = ChoiceEntry::Title(say("会话权限").into(), None);
    let entries = std::iter::once(title).chain(rows.map(ChoiceEntry::from));
    let menu = ChoiceMenu::new("gallery/tiers", say("会话权限"), entries, chosen).in_panel("gallery/tier");
    let panel = ComposerPanel::new(chip, TEXT).least(300).under(is_under).children(nodes![menu]);
    if is_open { panel.open(true, GO).into() } else { panel.into() }
}

/// The panel with the models.
fn models(chosen: usize, is_under: bool, is_open: bool) -> Node {
    let rows = [
        ("DeepSeek V4 Flash", "deepseek-v4-flash", "deepseek", "输入 0.2× · 输出 0.2×"),
        ("Claude Opus 5", "claude-opus-5", "anthropic", "输入 5× · 输出 12.5×"),
        ("GPT-5.6", "gpt-5.6", "openai", "输入 3× · 输出 3×"),
        ("Qwen 4 Max", "qwen-4-max", "qwen", "输入 1× · 输出 1×"),
    ];
    let row = |(name, id, vendor, price): (&str, &str, &str, &str)| {
        let mark = ChoiceMark::Vendor(Mark::Provider(vendor.to_owned()));
        ChoiceEntry::from(ChoiceRow::new(say(name)).mark(mark).id(id).dot(say("推理")).aside(say(price)))
    };
    let title = ChoiceEntry::Title(say("Code Puppy 模型").into(), None);
    // The most a row has to say at its end.
    let locked = ChoiceRow::new(say("Gemini 3 Pro"))
        .id("gemini-3-pro")
        .muted(true)
        .aside(say("余额不足 · 输入 12.5× · 输出 12.5×"))
        .press(GO);
    let again = |key: &'static str, words: &str| {
        PanelNotice::new(key, Tone::Neutral, say(words)).action(format!("{key}-again"), say("重试"), GO)
    };
    let lacks = [
        ChoiceEntry::Empty(
            say("平台模型清单尚未获取").into(),
            say("连上网络后会自动获取。自带密钥的模型照常可用。").into(),
        ),
        ChoiceEntry::Lacking(say("自带密钥的模型").into(), again("gallery/own", "暂时取不到").into()),
    ];
    let entries = std::iter::once(title).chain(rows.map(row)).chain([locked.into()]).chain(lacks);
    let purse = if is_under {
        let purse = PanelNotice::new("gallery/purse", Tone::Danger, say("账户信息读取失败"));
        purse.action("gallery/purse-again", say("重试"), GO)
    } else {
        PanelNotice::new("gallery/purse", Tone::Success, say("专业版 会员 · 剩余 5,800 额度 · 明天 09:00 重置"))
    };
    let chip = ComposerChip::new("gallery/model", say(rows[chosen].0))
        .vendor(Mark::Provider(rows[chosen].2.to_owned()))
        .cut()
        .arrow()
        .tip(say("选择模型"));
    let panel = ComposerPanel::new(chip, TEXT)
        .under(is_under)
        .side(PanelSide::End)
        .least(374)
        .head(nodes![
            SearchField::new("gallery/model-search", say("搜索模型 / 供应商"), String::new()).in_panel(),
            purse,
        ])
        .children(nodes![ChoiceMenu::new("gallery/models", say("模型"), entries, chosen)])
        .foot(nodes![
            ChoiceMenu::new(
                "gallery/models-more",
                say("更多"),
                [ChoiceRow::action(say("＋ 添加供应商 / 接入其它服务"), GO)],
                None
            ),
            again("gallery/outdated", "当前使用 12月27日 09:12 同步的清单 · 网络连接失败").foot(),
        ]);
    if is_open { panel.open(true, GO).into() } else { panel.into() }
}

/// The panel that opens from the plus.
fn add(is_under: bool, is_open: bool) -> Node {
    let rows = [
        (OfferIcon::Attach, "添加附件", "图片、文档或代码文件"),
        (OfferIcon::Mode, "计划模式", "先说打算怎么做，不改动文件"),
        (OfferIcon::Agent, "@explore", "在项目里查找"),
    ];
    let rows = rows.map(|(mark, name, note)| ChoiceRow::action(say(name), GO).mark(mark).note(say(note)));
    let chip = ComposerChip::icon_only("gallery/add", ComposerIcon::Add, say("添加附件、计划模式或助手"));
    let menu = ChoiceMenu::new("gallery/add-rows", say("添加"), rows, None);
    let panel = ComposerPanel::new(chip, TEXT).side(PanelSide::First).least(340).under(is_under);
    let panel = panel.children(nodes![menu]);
    if is_open { panel.open(true, GO).into() } else { panel.into() }
}

fn effort(is_under: bool) -> Node {
    let levels = ["默认", "低", "中", "高"].map(|words| ChoiceEntry::from(ChoiceRow::new(say(words))));
    let title = ChoiceEntry::Title(say("推理强度 · DeepSeek V4 Flash").into(), None);
    let menu = ChoiceMenu::new("gallery/efforts", say("推理强度"), std::iter::once(title).chain(levels), 0);
    let chip = ComposerChip::new("gallery/effort", say("默认")).icon(ComposerIcon::Effort).tip(say("推理强度"));
    let panel = ComposerPanel::new(chip.arrow(), TEXT).side(PanelSide::End).least(170).under(is_under);
    panel.children(nodes![menu]).into()
}

/// A composer with all of its controls. `open` names the panel that is open.
fn composer(text: &str, chosen: usize, is_first: bool, open: &str) -> ComposerSurface {
    let send = if text.is_empty() { SendState::Empty } else { SendState::Ready };
    let tools = nodes![
        add(is_first, open == "add"),
        tiers(chosen % 4, is_first, open == "tiers"),
        ComposerFold::wide(
            "gallery/wide",
            TEXT,
            nodes![ComposerChip::new("gallery/plan", say("计划")).mode().tip(say("计划模式已开启")).press(GO)]
        ),
    ];
    let end = nodes![
        ComposerChip::ring("gallery/context", 42, say("上下文用量 42%")).press(GO),
        models(0, is_first, open == "models"),
        ComposerFold::wide("gallery/wide-end", TEXT, nodes![effort(is_first)]),
        SendButton::new("gallery/send", say("发送"), send).press(GO),
    ];
    let tray = nodes![
        ComposerChip::new("gallery/folder", say("codepuppy")).icon(ComposerIcon::Folder).arrow().in_tray().press(GO),
        ComposerChip::new("gallery/files", say("文件")).icon(ComposerIcon::File).in_tray().press(GO),
        ComposerChip::new("gallery/plugins", say("插件")).icon(ComposerIcon::Plugins).in_tray().press(GO),
    ];
    let composer = ComposerSurface::new(TEXT, say("输入消息"), text)
        .placeholder(say("问点什么，输入 / 调命令，@ 引用上下文…"))
        .tools(tools)
        .tools_end(end)
        .tray(nodes![ComposerTray::new("gallery/tray", tray)]);
    if is_first { composer.first() } else { composer }
}

fn ask_all() -> Node {
    AlertDialog::new("gallery/ask-all", say("开启全部批准？"), say("之后的操作都不再询问。"))
        .confirm(say("开启"), GO)
        .cancel(GO)
        .asked()
        .into()
}

fn stage(rows: Vec<Node>) -> Node {
    Stack::column("gallery/page").gap(24).padding([24, 40, 24, 40]).children(rows).into()
}

/// The composer in its states, one under the other.
pub fn states(chosen: usize) -> Node {
    let queued = vec![
        QueuedInput::new("再把测试也补上").steering(true).items(vec![MenuItem::new(say("立即发送")).press(GO)]),
        QueuedInput::new("然后更新一下说明文档，把新的用法写进去，注意保留原来的例子")
            .items(vec![MenuItem::new(say("立即发送")).press(GO)])
            .removes(MenuItem::new(say("移除")).icon(IconName::Trash).danger().press(GO)),
    ];
    let route = [PictureRoute::Told, PictureRoute::Seen, PictureRoute::Unseen, PictureRoute::Unsure][chosen % 4];
    let picture = AttachedPicture::new("gallery/picture-0", "首页.png")
        .picture(striped(160, 100), (1600, 1000))
        .route(Some(route))
        .open("gallery/picture-0-o", say("看大图：首页.png"), GO)
        .remove("gallery/picture-0-x", say("移除"), GO);
    let files = nodes![
        picture,
        AttachmentChip::new("gallery/file-0", "需求说明.docx").size(Some(say("48 KB"))).detail(say("本机读取")).remove(
            "gallery/file-0-x",
            say("移除"),
            GO
        ),
        AttachmentChip::new("gallery/file-1", "会议录音.m4a").state(AttachmentState::Busy).detail(say("正在转写…")),
        AttachmentChip::new("gallery/file-2", "旧版截图.heic")
            .state(AttachmentState::Failed)
            .detail(say("这种格式读不了"))
            .remove("gallery/file-2-x", say("移除"), GO),
    ];
    let notice = ComposerNotice::new("gallery/unsent", say("这条消息没有发出去"))
        .detail(say("当前模型的钥匙不可用，换一个模型再发。"))
        .look(NoticeLook::Unsent)
        .action("gallery/unsent-go", say("换模型"), GO);
    let full = composer("把 README 里过时的安装步骤更新一下\n顺便检查链接", chosen, false, "")
        .queue(nodes![QueuedInputsBar::new("gallery/queue", say("排队的消息"), queued)])
        .attachments(say("4 个附件"), files)
        .route(route, say("1 张图片：当前模型看不了图，发送时由 Code Puppy 云识图后转成文字 · 按次计费，图片会上传"))
        .notice(nodes![notice]);
    let running = ComposerSurface::new("gallery/running", say("输入消息"), "")
        .placeholder(say("继续补充，会排在这轮之后…"))
        .tools_end(nodes![SendButton::new("gallery/stop", say("停止生成"), SendState::Running).press(GO)]);
    let late =
        ComposerNotice::new("gallery/late", say("引擎正在重启")).busy().since(*BEGAN).detail(say("就绪后自动发送"));
    let running = running.notice(nodes![late.action("gallery/late-go", say("重启引擎"), GO)]);
    stage(nodes![full, running, ask_all()])
}

/// A picture of a message, large: a high one, a wide one and a small one.
pub fn large(chosen: usize) -> Node {
    let (width, height) = [(900, 2400), (1600, 1000), (120, 80)][chosen % 3];
    let (name, picture) = (say("首页改版前的样子.png"), striped(width, height));
    let large = PictureDialog::new("gallery/large", name, picture, (width, height));
    large.caption(format!("{width} × {height} · 1.2 MB")).close(GO).into()
}

/// The composer of the first page with an open panel.
pub fn panel(open: &str, chosen: usize) -> Node {
    stage(nodes![composer("", chosen, true, open), ask_all()])
}

/// The list that opens while a `/` or an `@` is typed.
pub fn offers(marked: usize) -> Node {
    let commands = vec![
        OfferRow::new(OfferIcon::Command, "/review", OfferLook::Typed).detail("检查改动").tag(say("命令")),
        OfferRow::new(OfferIcon::Command, "/init", OfferLook::Typed).detail("写一份 AGENTS.md").tag(say("命令")),
    ];
    let skills = vec![
        OfferRow::new(OfferIcon::Skill, "/pdf", OfferLook::Typed).detail("读取与填写 PDF").tag(say("我的")).own(),
        OfferRow::new(OfferIcon::File, "docs/readme.md", OfferLook::Path),
        OfferRow::new(OfferIcon::Agent, "@explore", OfferLook::Typed).detail("在项目里查找").enabled(false),
    ];
    let groups = vec![OfferGroup::new(Message::ComposerPlugins, commands), OfferGroup::new(say("技能"), skills)];
    let list = OfferList::new(OFFERS, say("命令"), TEXT, groups, marked).under(true).hint(say("输入 @ 引用上下文"));
    let composer = composer("/", 0, true, "").active(Some(offer_row_key(OFFERS, marked)));
    stage(nodes![composer.list(nodes![list])])
}

fn step(key: &'static str, icon: StepIcon, verb: &str, object: &str) -> TurnStep {
    TurnStep::new(key).icon(icon).verb(say(verb)).object(object)
}

/// The steps of a turn: several reads as one, words between, a command that failed, a tool of someone else that wants a
/// sign-in.
fn steps(is_open: bool) -> Vec<Node> {
    let read = |key, object| step(key, StepIcon::Read, "读取", object).code(true);
    let failed = step("gallery/step-2", StepIcon::Terminal, "运行", "bun test --filter plan-pill").code(true);
    let failed = failed.state(TurnStepState::Failed).end(vec![say("没成功").into()]).detail(vec![
        StepDetail::Command { line: "bun test --filter plan-pill".to_owned(), wrote: "1 pass\n1 fail".into() },
        StepDetail::Error("error: script \"test\" exited with code 1".into()),
        StepDetail::Origin(say("Code Puppy 内置 · 本机").into()),
    ]);
    let away = step("gallery/step-4", StepIcon::Connector, "第三方工具", "context7 resolve");
    let away = away.state(TurnStepState::Failed).end(vec![say("没成功").into()]).detail(vec![
        StepDetail::Note(say("这个工具来自第三方，我们不显示它收到和返回的内容。").into()),
        StepDetail::Act { words: say("登录").into(), press: GO.into() },
        StepDetail::Origin(say("连接器 context7 · 远程").into()),
    ]);
    let options = [("名称后面", true), ("最后一列", false)].map(|(words, is_chosen)| (words.to_owned(), is_chosen));
    let answered =
        AnsweredQuestion { question: "状态放在哪一列？".to_owned(), options: options.into(), own: Vec::new() };
    nodes![
        TurnStep::new("gallery/step-0")
            .icon(StepIcon::Thought)
            .verb(say("思考"))
            .detail(vec![StepDetail::Thought("先看看有哪些计划，再决定状态胶囊放在哪一列。".to_owned())]),
        step("gallery/step-1", StepIcon::Read, "读取 3 个文件", "").steps(nodes![
            read("gallery/step-1a", "src/billing/index.ts"),
            read("gallery/step-1b", "src/billing/plans.ts"),
            read("gallery/step-1c", "src/billing/entitlement.ts"),
        ]),
        Markdown::new("gallery/said", "表格已经有了，我把**状态**补上。").quiet(),
        if is_open { failed.open(true, GO) } else { failed },
        step("gallery/step-3", StepIcon::Edit, "编辑", "src/billing/PlanTable.tsx")
            .code(true)
            .detail(vec![StepDetail::Note(say("这一步的输入和结果不在这里显示。").into())]),
        if is_open { away.open(true, GO) } else { away },
        step("gallery/step-5", StepIcon::Question, "问了你", "状态放在哪一列？")
            .end(vec![say("你选了 名称后面").into()])
            .detail(vec![StepDetail::Answers([answered].into())]),
    ]
}

fn question(key: &'static str, text: &str) -> QuestionBubble {
    let question = QuestionBubble::new(key, text).meta(say("自动 · DeepSeek V4 Flash · 14:32"));
    question.dot(Some(ModeDot::Tier(TierLook::Auto))).edit("gallery/edit", say("编辑重发"), GO)
}

fn called(look: CallLook, name: &str, said: &str) -> Option<QuestionCall> {
    Some(QuestionCall { look, name: say(name), said: say(said) })
}

/// What was written on two lines of the changes, one of them an older version of its file.
fn comments() -> Vec<Node> {
    let card = |line: u32, text: &str, note: &str| {
        let path = "src/billing/PlanTable.tsx".to_owned();
        let (text, note) = (text.to_owned(), note.to_owned());
        let comment = SentComment { path, line, text, note, is_outdated: line == 7 };
        CommentCard::new(format!("gallery/comment-{line}"), comment)
    };
    nodes![
        card(42, "  <StatusPill tone=\"neutral\" />", "进行中的用绿色，\n和列表页一致"),
        card(7, "import { plans } from \"./plans\"", "这一行还需要吗？"),
    ]
}

fn turn(key: &'static str, nodes: Vec<Node>) -> Node {
    Stack::column(key).gap(16).children(nodes).into()
}

/// An extension the assistant installed.
fn extension(key: &'static str, name: &str, state: &str, status: Status) -> ExtensionCard {
    let picture = Glyph::new(format!("{key}-mark"), Mark::Letters(say(name))).framed(LogoSize::Small);
    let state = StatusMark::new(format!("{key}-state"), status).label(say(state)).pill();
    ExtensionCard::new(key, IconName::Package, say("安装扩展"), name).lead(nodes![picture]).state(nodes![state])
}

fn page(turns: Vec<Node>, composer: ComposerSurface) -> ChatPage {
    ChatPage::chat("gallery/chat", "sample", say("对话记录"))
        .turns(turns)
        .composer(nodes![composer])
        .foot(say("内容由AI生成,仅供参考"))
}

/// The first page.
pub fn first(chosen: usize) -> Node {
    ChatPage::first("gallery/chat", say("我们要处理什么？")).composer(nodes![composer("", chosen, true, "")]).into()
}

/// Pictures the assistant had made: one that is here, one that is made and one that did not get here.
fn made_pictures() -> Vec<Node> {
    let words =
        "一只在雨里奔跑的橘猫，背后是傍晚的霓虹灯街道，地面积水映出招牌的颜色，画面偏暖，留出右侧三分之一给标题文字";
    let rgba: Vec<u8> = (0..64).flat_map(|y| (0..96).flat_map(move |x| [40 + x, 90, 40 + y * 2, 255])).collect();
    let picture = Picture { width: 96, height: 64, rgba: rgba.into() };
    let place = PictureTray::Shown { picture, name: say("查看图片").into(), press: GO.into() };
    let press = |key: &'static str, words: &str| Button::new(key, say(words)).sm().press(GO);
    let card = |key: &'static str| PictureCard::new(key, say("生成图片"), words);
    let facts = vec![(say("文件").into(), say("assets/cat.png").into())];
    nodes![
        card("gallery/picture")
            .place(place)
            .measures(Some(say("1024 × 1024")))
            .details(facts.clone())
            .actions(nodes![press("gallery/picture-view", "查看大图"), press("gallery/picture-save", "另存为…"),]),
        card("gallery/picture-made")
            .state(PictureSign::Live, say("正在生成"))
            .since(*BEGAN)
            .place(PictureTray::Empty(None))
            .hint(say("可以先继续聊，图片好了会显示在这里")),
        card("gallery/picture-kept")
            .state(PictureSign::Failed, say("图片没有保存到本机"))
            .place(PictureTray::Empty(Some(say("图片还在云端").into())))
            .notice(Tone::Danger, say("网络中断，图片没有下载完"), say("重新获取不会再次扣费。"))
            .actions(nodes![press("gallery/picture-again", "重新获取")])
            .details(facts),
    ]
}

/// Turns that are over: one with everything, one that was stopped, one that failed, one without an answer.
pub fn over(chosen: usize) -> Node {
    let sent = |at: usize, mark: Option<Tone>, words: &str| {
        let name = ["需求说明.docx", "旧版说明.pdf", "预算.xlsx", "扫描件.pdf"][at];
        AttachmentChip::new(format!("gallery/sent-{at}"), name).mark(mark).detail(say(words)).sent()
    };
    let files = nodes![
        sent(0, Some(Tone::Success), "已读取").size(Some(say("48 KB"))),
        sent(1, Some(Tone::Warning), "这一轮助手没有读取").way("gallery/ask", say("请助手读取"), GO),
        sent(2, Some(Tone::Danger), "读取失败：本机读取工具没有启动").state(AttachmentState::Failed).way(
            "gallery/again",
            say("重新读取"),
            GO
        ),
        sent(3, None, "已存到本机，等助手读取"),
    ];
    let shown = |at: usize, (width, height)| {
        AttachedPicture::new(format!("gallery/shown-{at}"), "首页.png")
            .place(PicturePlace::Among)
            .picture(striped(width, height), (width, height))
            .open(format!("gallery/shown-{at}-o"), say("看大图：首页.png"), GO)
    };
    let pictures = nodes![shown(0, (320, 200)), shown(1, (120, 400)), shown(2, (40, 24))];
    let answer = "计划表现在有**状态胶囊**了：\n\n- `PlanTable.tsx` 新增一列\n- 进行中的计划标成绿色";
    let whole = nodes![
        question("gallery/question", "把计划表加上状态胶囊，进行中的标绿")
            .files(files)
            .pictures(pictures)
            .comments(say("2 条审查评论"), comments()),
        TurnSteps::new("gallery/steps", say("已处理 6 步"))
            .failed(say("1 步没成功"))
            .took(say("1 分 12 秒"))
            .steps(steps(false)),
        Markdown::new("gallery/answered", answer),
        ProducedFile::new("gallery/handed", "状态胶囊.png").handed("PNG", Some(striped(320, 200))).press(GO),
        ProducedFile::new("gallery/handed-file", "验收记录.pdf").handed("PDF", None).press(GO),
        ProducedFile::new("gallery/produced", "计划表对比.pdf").size("48 KB").press(GO),
        ProducedFile::new("gallery/produced-gone", "旧计划.md").lines((0, 12)),
        extension("gallery/installed", "GitHub", "需要登录", Status::Warning)
            .about(say("连接器"))
            .meta(nodes![
                ApprovalProvenance::new("gallery/installed-from", say("本地 · 定制中心")).mark(IconName::Monitor),
                StatusMark::new("gallery/installed-dot", Status::Warning).label(say("需要登录")).only(),
            ])
            .actions(nodes![
                Button::new("gallery/installed-help", say("登录")).xs().press(GO),
                Button::ghost("gallery/installed-show", say("在定制中心查看"))
                    .xs()
                    .trailing(IconName::ArrowUpRight)
                    .press(GO),
            ]),
        extension("gallery/gone", "Sentry", "未能安装", Status::Error)
            .lines(vec![say("目录里已没有这一项").into()])
            .actions(nodes![Button::new("gallery/gone-help", say("在定制中心查找")).xs().press(GO)]),
        AnswerFoot::new("gallery/foot", answer)
            .provider(Some(say("deepseek")))
            .agent(say("自动"))
            .model(say("DeepSeek V4 Flash"))
            .kept(Some((say("高").into(), say("缓存命中 72%").into())))
            .used(say("用量 2.4万")),
    ];
    let kept = Markdown::new("gallery/kept", "- 计划表在 `src/billing`\n- 用户要状态胶囊");
    let turns = nodes![
        turn("gallery/turn-0", whole),
        turn(
            "gallery/turn-1",
            nodes![
                CompactionNote::new("gallery/compacted", say("上下文已压缩"), say("保留要点"), Some(kept)),
                question("gallery/question-1", "请检查最近一次提交，列出风险。").call(called(
                    CallLook::Command,
                    "review",
                    "最近一次提交"
                )),
                TurnNotice::new("gallery/stopped", TurnEnd::Stopped, say("已由你停止")).way(
                    "gallery/go-on",
                    say("继续生成"),
                    GO
                ),
            ]
        ),
        turn(
            "gallery/turn-2",
            nodes![
                TurnNotice::new("gallery/failed", TurnEnd::Failed, say("这轮回复没有完成"))
                    .detail(say("连不上模型服务，请检查网络后再试。"))
                    .code("APIConnectionError")
                    .way("gallery/failed-go", say("换模型"), GO),
                TurnNotice::new("gallery/empty", TurnEnd::Empty, say("模型没有返回内容"))
                    .detail(say("可能未通过内容安全审核，也可能是模型或网络异常"))
                    .way("gallery/empty-go", say("修改后再试"), GO),
            ]
        ),
        turn("gallery/turn-3", made_pictures()),
    ];
    page(turns, composer("", chosen, false, "")).into()
}

/// A turn that goes on: `waits` for the user or not.
pub fn goes_on(waits: bool, chosen: usize) -> Node {
    let mut steps = steps(true);
    let last = step("gallery/step-6", StepIcon::Terminal, "运行", "bun run build").code(true);
    let state = if waits { TurnStepState::Waiting } else { TurnStepState::Running };
    let end = if waits { "等你批准" } else { "运行中" };
    steps.push(last.state(state).since(*BEGAN).end(vec![say(end).into()]).into());
    let now = if waits {
        StepsNow::Waiting {
            words: say("等待你的决定").into(),
            hint: say("生成已暂停，到输入框上方的审批卡选择").into(),
        }
    } else {
        StepsNow::Doing { words: say("正在运行命令").into(), object: None, step: Some(say("第 7 步").into()) }
    };
    let steps =
        TurnSteps::new("gallery/steps", say("已处理 6 步")).running(now, say("正在生成")).since(*BEGAN).steps(steps);
    let turns = nodes![turn("gallery/turn-0", nodes![question("gallery/question", "跑一遍构建"), steps])];
    let page = page(turns, composer("", chosen, false, ""));
    if !waits {
        return page.into();
    }
    let target = ApprovalTarget::new("gallery/target", say("bun run build")).what(say("运行命令"));
    let ask = ApprovalDockCard::new("gallery/ask", say("允许这次操作吗？"))
        .icon(IconName::Terminal)
        .risk(Risk::Unknown)
        .children(nodes![target])
        .deny(GO)
        .allow_once(GO)
        .allow_always(GO);
    page.cards(nodes![ask]).into()
}

/// A question of a connector over the composer, and a chat that was taken back.
pub fn asked(chosen: usize) -> Node {
    let picks = |is_one: bool| {
        let options = [Item::new(say("预发")).detail(say("给同事看")), Item::new(say("正式")), Item::new(say("都要"))];
        let picked = (0..3).map(|index| index == chosen % 3 || (!is_one && index == 2)).collect();
        let key = if is_one { "gallery/one-of" } else { "gallery/some-of" };
        OptionPills::new(key, say("部署到哪里？"), options, picked).multiple(!is_one)
    };
    let own = TextField::new("gallery/own", say("部署到哪里？"), "").label_hidden().small();
    let own = own.placeholder(say("自定义回答…"));
    let parts = nodes![
        QuestionPart::new("gallery/part-0", say("部署到哪里？"), nodes![picks(true), own]).kicker(say("发版")),
        QuestionPart::new("gallery/part-1", say("还要通知谁？"), nodes![picks(false)]).help(say("可以选几个")),
    ];
    let submit = Button::new("gallery/answer-it", say("提交回答")).press(GO);
    let dismiss = Button::new("gallery/leave", say("暂不回答")).press(GO);
    let card = QuestionCard::new("gallery/asks", say("发版"), parts).submit(submit).dismiss(dismiss);
    let card = card.error("gallery/unsent", say("回答提交失败，请重试"));
    let back = Button::ghost("gallery/back", say("撤销回退")).sm().press(GO);
    let task = |words, state| PlannedTask { words: say(words), state };
    let tasks = vec![
        task("跑一遍测试", TaskState::Done),
        task("写发版说明", TaskState::Now),
        task("通知大家", TaskState::Waits),
        task("改版本号", TaskState::Dropped),
    ];
    let tasks = TaskList::new("gallery/tasks", tasks);
    let line = DockLine::new("gallery/reverted", say("已回退到检查点"));
    let line = line.detail("gallery/reverted-detail", say("下次发送会丢弃之后的 2 条消息")).action(back);
    let turns = nodes![turn("gallery/turn-0", nodes![question("gallery/question", "发版")])];
    page(turns, composer("", chosen, false, "")).cards(nodes![card, tasks, line]).into()
}

/// A chat without messages.
pub fn begins(chosen: usize) -> Node {
    let notice = ChatNotice::new("gallery/begins", say("修一下计划表"));
    let notice = notice.hint(say("这个会话还没有内容 —— 在下方输入框说点什么，或用 / 调用命令开始。"));
    page(Vec::new(), composer("", chosen, false, "")).notice(nodes![notice]).into()
}
