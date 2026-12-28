//! The pages of the gallery that show the patterns: what a page is put together from.

use codepuppy_ui::components::{
    ApprovalDecision, ApprovalDockCard, ApprovalProvenance, ApprovalTarget, Badge, BadgeLook, Banner, Breadcrumb,
    Button, CatalogCard, Checkbox, CollapsibleGroup, DataCell, DataColumn, DataTable, DirectoryRow, EmptyState,
    EntityDetailHeader, Fieldset, FilterBar, FilterChip, Form, FormField, Glyph, IconButton, Ink, InlineNotice,
    Justify, KeyHints, KeyValueCard, KeyValueList, LogoSize, Mark, PageScaffold, Pending, Phase, Place, Popover,
    ProcessStep, Risk, SaveStatus, SearchField, Segmented, Select, SettingGroup, SettingRow, Stack, StackedMeter,
    Status, StatusMark, StepProcessRow, StepState, Switch, Text, TextArea, TextField, TextSize, async_boundary,
};
use codepuppy_ui::{ActionListButton, BrandName, Choice, ChoiceLabel, IconName, Message, Node, Tone, UiIntent, nodes};

const PRESS: &str = "gallery.press";

pub fn notices(is_on: bool) -> Vec<Node> {
    let retry =
        |key: &'static str| nodes![Button::new(key, "重试".to_owned()).xs().icon(IconName::Refresh).press(PRESS)];
    nodes![
        InlineNotice::new("gallery/note", Tone::Neutral, "分享只包含文字，不包含附件。".to_owned()),
        InlineNotice::new("gallery/note-info", Tone::Info, "改动从下一个对话开始生效。".to_owned()),
        InlineNotice::new("gallery/note-done", Tone::Success, "3 个扩展都已导入。".to_owned()),
        InlineNotice::new("gallery/note-warning", Tone::Warning, "余额不足 5 元，长任务可能中断。".to_owned())
            .actions(nodes![Button::new("gallery/note-pay", "充值".to_owned()).xs().press(PRESS)]),
        InlineNotice::new("gallery/note-error", Tone::Danger, "连不上服务器，请检查网络后再试。".to_owned())
            .title("模型列表没有加载出来".to_owned())
            .actions(retry("gallery/note-retry")),
        Banner::new("gallery/banner-error", Tone::Danger, "登录已过期，请重新登录。".to_owned())
            .actions(nodes![Button::ghost("gallery/banner-login", "登录".to_owned()).xs().press(PRESS)]),
        Banner::new("gallery/banner", Tone::Warning, "当前离线，云端模型不可用。".to_owned()),
        Banner::new("gallery/banner-detail", Tone::Warning, "全局配置未生效".to_owned())
            .detail("引擎忽略了部分配置项（agent → agents）".to_owned())
            .actions(nodes![Button::new("gallery/banner-open", "打开配置".to_owned()).sm()]),
        Banner::new("gallery/banner-info", Tone::Info, "新版本已下载，重新打开后生效。".to_owned())
            .icon(IconName::Download)
            .actions(retry("gallery/banner-restart")),
        FilterBar::new(
            "gallery/filters",
            "筛选".to_owned(),
            nodes![
                FilterChip::new("gallery/filter-all", "全部".to_owned(), is_on).press(PRESS),
                FilterChip::new("gallery/filter-local", "本机".to_owned(), false).icon(IconName::Cpu).press(PRESS),
                Popover::new(
                    FilterChip::new("gallery/filter-vendor", "厂商".to_owned(), false).value("全部".to_owned())
                )
                .place(Place::BottomStart)
                .children(nodes![Text::new("gallery/filter-vendor-text", "没有别的厂商。".to_owned())]),
                FilterChip::new("gallery/filter-add", "添加筛选".to_owned(), false)
                    .icon(IconName::Plus)
                    .dashed()
                    .press(PRESS),
                SearchField::new("gallery/filter-search", "搜索模型".to_owned(), String::new())
                    .placeholder("搜索模型".to_owned()),
            ]
        ),
        async_boundary("gallery/loading", Phase::Loading, Vec::new),
        async_boundary(
            "gallery/failed",
            Phase::Failed("读取失败，请再试一次。".to_owned().into(), Some(PRESS.into())),
            Vec::new
        ),
        EmptyState::new("gallery/empty", "还没有自动化".to_owned())
            .icon(IconName::Clock)
            .description("让 Code Puppy 按时间自己开始一个对话。".to_owned())
            .actions(nodes![Button::new("gallery/empty-new", "新建自动化".to_owned()).sm().press(PRESS)]),
    ]
}

pub fn settings(chosen: usize, is_on: bool) -> Vec<Node> {
    let themes = ["跟随系统", "浅色", "深色"].map(str::to_owned);
    nodes![
        SettingGroup::new("gallery/look", "外观".to_owned()).children(nodes![
            SettingRow::new("gallery/theme", "主题".to_owned())
                .control(nodes![Segmented::new("gallery/theme-choice", "主题".to_owned(), themes, chosen % 3).sm()]),
            SettingRow::switch("gallery/quiet", "减少动效".to_owned(), is_on, PRESS)
                .description("只保留必要的提示，不再有滑动和缩放。".to_owned())
                .status(SaveStatus::Saving),
            SettingRow::switch("gallery/sound", "完成时播放提示音".to_owned(), false, PRESS).status(SaveStatus::Saved),
            SettingRow::switch("gallery/sync", "云端同步".to_owned(), is_on, PRESS)
                .description("在另一台电脑上接着用同一份设置。".to_owned())
                .status(SaveStatus::Error)
                .retry(PRESS),
            SettingRow::switch("gallery/sync-chats", "同步对话".to_owned(), false, PRESS).nested(),
        ]),
        SettingGroup::new("gallery/account", "账户".to_owned())
            .actions(nodes![Button::ghost("gallery/account-refresh", "刷新".to_owned()).xs().press(PRESS)])
            .children(nodes![
                SettingRow::new("gallery/me", "王小狗".to_owned())
                    .description("138****0000".to_owned())
                    .lead(nodes![Glyph::new("gallery/me-mark", Mark::Letters("王".to_owned())).size(32)])
                    .badge(nodes![Badge::new("gallery/me-badge", "专业版".to_owned()).tone(Tone::Success)])
                    .control(nodes![Button::new("gallery/me-leave", "退出登录".to_owned()).sm().press(PRESS)]),
                SettingRow::new("gallery/balance", "余额".to_owned()).value("¥ 128.40".to_owned()),
                SettingRow::new("gallery/computer", "登录钥匙".to_owned())
                    .description("钥匙串没有打开，重新打开后再试。".to_owned())
                    .alert(true)
                    .icon(IconName::Key)
                    .control(nodes![Button::new("gallery/computer-open", "打开".to_owned()).sm().press(PRESS)]),
            ]),
        SettingGroup::new("gallery/storage", "本机存储".to_owned())
            .actions(nodes![Text::new("gallery/storage-total", "1.7 GB".to_owned()).secondary().digits()])
            .children(nodes![
                Stack::column("gallery/storage-kinds").padding([16, 16, 14, 16]).children(nodes![
                    StackedMeter::new("gallery/storage-usage", "本机存储占用".to_owned(), 1_740)
                        .in_columns()
                        .part("会话记录".to_owned(), 1_500, "1.5 GB".to_owned())
                        .part("扩展与组件".to_owned(), 212, "212 MB".to_owned())
                        .part("缓存".to_owned(), 24, "24 MB".to_owned())
                        .part("备份".to_owned(), 4, "4 MB".to_owned())
                ]),
                SettingRow::new("gallery/storage-unneeded", "可回收的缓存".to_owned())
                    .description("2 个可回收 · 共 14 个 · 已安装的扩展不受影响".to_owned())
                    .control(nodes![
                        Button::ghost("gallery/storage-check", "重新检查".to_owned())
                            .icon(IconName::Refresh)
                            .sm()
                            .press(PRESS),
                        Button::new("gallery/storage-free", "立即回收".to_owned()).sm().press(PRESS),
                    ]),
            ]),
        SettingGroup::new("gallery/shortcuts", None::<String>).children(nodes![
            SettingRow::new("gallery/shortcut-new", "新对话".to_owned())
                .compact()
                .icon(IconName::Pencil)
                .control(nodes![KeyHints::new("gallery/shortcut-new-keys", "Mod+N")]),
            SettingRow::new("gallery/shortcut-find", "搜索".to_owned())
                .compact()
                .icon(IconName::Search)
                .control(nodes![KeyHints::new("gallery/shortcut-find-keys", "Mod+K")]),
        ]),
        SettingGroup::new("gallery/limits", "用量提醒".to_owned()).padded().children(nodes![
            Checkbox::new("gallery/limit-mail", "到 80% 时提醒".to_owned(), is_on).press(PRESS),
            Text::new("gallery/limit-text", "提醒只在这台电脑上显示。".to_owned()).size(TextSize::Caption).muted(),
        ]),
    ]
}

pub fn form(chosen: usize, is_on: bool) -> Vec<Node> {
    let places = ["本机", "云端"].map(str::to_owned);
    nodes![
        Form::new(
            "gallery/form",
            nodes![
                TextField::new("gallery/form-name", "名称".to_owned(), "每日摘要".to_owned()).required(),
                Select::new("gallery/form-place", "运行位置".to_owned(), places.clone(), chosen % 2),
                FormField::new(
                    "gallery/form-repeat",
                    "重复".to_owned(),
                    Segmented::new(
                        "gallery/form-repeat-choice",
                        "重复".to_owned(),
                        ["每天", "工作日", "每周"].map(str::to_owned),
                        chosen % 3
                    )
                )
                .hint("按这台电脑的时间".to_owned()),
                FormField::new(
                    "gallery/form-notify",
                    "提醒".to_owned(),
                    Switch::new("gallery/form-notify-switch", "完成时提醒".to_owned(), is_on).press(PRESS)
                )
                .required()
                .error("先在系统设置里允许通知".to_owned()),
            ]
        )
        .two_columns()
        .submit(PRESS)
        .cancel(PRESS)
        .note("由 GitHub 连接器发起".to_owned())
        .error("名称已经有了，换一个再试。".to_owned()),
        Fieldset::new(
            "gallery/fieldset",
            "给谁看".to_owned(),
            nodes![
                TextField::new("gallery/aside-name", "名称".to_owned(), String::new())
                    .placeholder("例如：周报".to_owned())
                    .label_aside(),
                FormField::new(
                    "gallery/aside-public",
                    "公开".to_owned(),
                    Switch::bare("gallery/aside-public-switch", "公开".to_owned(), !is_on).press(PRESS)
                )
                .label_aside()
                .hint("任何拿到链接的人都能看".to_owned()),
            ]
        ),
        Form::new(
            "gallery/form-busy",
            nodes![TextArea::new("gallery/form-text", "说明".to_owned(), "把昨天的改动写成三句话。".to_owned())]
        )
        .submit(PRESS)
        .submit_label("保存".to_owned())
        .cancel(PRESS)
        .busy(true),
    ]
}

pub fn catalog(is_on: bool) -> Vec<Node> {
    let row = |key: &'static str, name: &str, about: &str, mark: Mark| {
        DirectoryRow::new(key, name.to_owned())
            .description(about.to_owned())
            .lead(nodes![Glyph::new(format!("{key}-mark"), mark).framed(LogoSize::Medium)])
            .open(PRESS)
    };
    nodes![
        EntityDetailHeader::new("gallery/entity", "GitHub".to_owned())
            .lead(nodes![Glyph::new("gallery/entity-mark", BrandName::Github).framed(LogoSize::Large)])
            .badge(nodes![StatusMark::new("gallery/entity-status", Status::Running).label("已连接".to_owned()).pill()])
            .meta(nodes![
                Text::new("gallery/entity-source", "官方连接器".to_owned()).size(TextSize::Small).muted(),
                Text::new("gallery/entity-tools", "12 个工具".to_owned()).size(TextSize::Small).muted(),
            ])
            .actions(nodes![
                Button::new("gallery/entity-again", "重新连接".to_owned()).sm().press(PRESS),
                IconButton::new("gallery/entity-more", IconName::More, "更多".to_owned()).press(PRESS),
            ]),
        KeyValueCard::new("gallery/numbers")
            .item("下次运行".to_owned(), "明天 09:00".to_owned())
            .item_with(
                "最近一次".to_owned(),
                "12 / 14".to_owned(),
                nodes![Badge::new("gallery/numbers-badge", "成功".to_owned()).tone(Tone::Success)]
            )
            .item("平均用时".to_owned(), "1 分 20 秒".to_owned()),
        CatalogCard::new(
            "gallery/catalog",
            "连接器".to_owned(),
            nodes![
                row("gallery/row-github", "GitHub", "读写仓库、议题和拉取请求", BrandName::Github.into())
                    .badge(nodes![Badge::new("gallery/row-github-badge", "官方".to_owned()).look(BadgeLook::Source)])
                    .actions(nodes![Switch::bare("gallery/row-github-on", "GitHub".to_owned(), is_on).press(PRESS)]),
                row(
                    "gallery/row-notion",
                    "Notion",
                    "查找和更新页面、数据库，把会议记录整理成任务清单",
                    { BrandName::Notion.into() }
                )
                .actions(nodes![
                    IconButton::new("gallery/row-notion-add", IconName::Plus, "添加 Notion".to_owned()).press(PRESS)
                ]),
                row("gallery/row-files", "本机文件", "只在你选的文件夹里", IconName::Folder.into())
                    .meta(nodes![StatusMark::new("gallery/row-files-status", Status::Error)]),
                DirectoryRow::new("gallery/row-plain", "没有说明的一行".to_owned())
                    .lead(nodes![Glyph::new("gallery/row-plain-mark", IconName::Terminal).framed(LogoSize::Medium)]),
            ]
        ),
        KeyValueList::new("gallery/facts")
            .item("Code Puppy".to_owned(), "0.4.0 · 正式版".to_owned())
            .item("构建".to_owned(), "2026-12-24 · macOS arm64".to_owned())
            .item_with(
                "内核".to_owned(),
                "2.6.7".to_owned(),
                nodes![Badge::new("gallery/facts-badge", "已是最新".to_owned())]
            ),
    ]
}

pub fn process() -> Vec<Node> {
    let steps = || {
        vec![
            ProcessStep::new("读取".to_owned(), StepState::Done)
                .code("src/main.rs")
                .icon(IconName::File)
                .time("0.2 秒".to_owned()),
            ProcessStep::new("运行".to_owned(), StepState::Running).code("cargo test").icon(IconName::Terminal),
            ProcessStep::new("整理结果".to_owned(), StepState::Pending),
        ]
    };
    nodes![
        StepProcessRow::new("gallery/steps", "3 步 · 12 秒".to_owned(), steps()).open_at_first(),
        StepProcessRow::new("gallery/steps-folded", "读取了 4 个文件".to_owned(), steps()),
        CollapsibleGroup::new("gallery/helper", "explore".to_owned())
            .icon(IconName::Bot)
            .detail("找出所有用到旧接口的地方".to_owned())
            .meta(nodes![StatusMark::new("gallery/helper-status", Status::Running).pill()])
            .open_at_first()
            .children(nodes![
                StepProcessRow::new("gallery/helper-steps", "2 步".to_owned(), steps()).open_at_first(),
                Button::ghost("gallery/helper-open", "打开子对话".to_owned())
                    .xs()
                    .icon(IconName::ArrowRight)
                    .press(PRESS),
            ]),
        CollapsibleGroup::new("gallery/diagnostics", "执行记录与脱敏诊断".to_owned())
            .note("本机运行".to_owned())
            .children(nodes![Text::new("gallery/diagnostics-text", "没有记录。".to_owned())]),
    ]
}

pub fn approval() -> Vec<Node> {
    let ask = |key: &'static str, title: &str| {
        ApprovalDockCard::new(key, title.to_owned())
            .icon(IconName::Terminal)
            .deny(PRESS)
            .allow_once(PRESS)
            .allow_always(PRESS)
    };
    let local = |key: &'static str| nodes![ApprovalProvenance::new(key, "本机".to_owned()).mark(IconName::Cpu)];
    let command = "cargo test -p codepuppy-ui --locked --offline -- --nocapture components::tests::overlays";
    nodes![
        ask("gallery/ask", "运行命令")
            .risk(Risk::Mid)
            .provenance(local("gallery/ask-from"))
            .children(nodes![ApprovalTarget::new("gallery/ask-target", command)])
            .note("在 alpha-code 里".to_owned()),
        ask("gallery/ask-high", "删除文件夹")
            .risk(Risk::High)
            .pending(Pending::One(ApprovalDecision::AllowOnce))
            .children(nodes![
                ApprovalTarget::new("gallery/ask-high-target", "~/Downloads/旧照片")
                    .what("移到废纸篓".to_owned())
                    .badge(nodes![Badge::new("gallery/ask-high-badge", "1,204 个文件".to_owned())])
            ]),
        ApprovalDockCard::new("gallery/ask-site", "访问网站".to_owned())
            .lead(nodes![Glyph::new("gallery/ask-site-mark", BrandName::Github)])
            .risk(Risk::Low)
            .deny(PRESS)
            .allow_once(PRESS)
            .hold(ApprovalDecision::AllowOnce, true)
            .status(nodes![StatusMark::new("gallery/ask-site-status", Status::Pending).label("正在核实".to_owned())])
            .provenance(nodes![
                ApprovalProvenance::new("gallery/ask-site-from", "GitHub".to_owned()).mark(BrandName::Github)
            ])
            .children(nodes![ApprovalTarget::new("gallery/ask-site-target", "https://api.github.com/repos")]),
        ApprovalDockCard::new("gallery/ask-form", "填写登录信息".to_owned())
            .icon(IconName::Key)
            .children(nodes![
                TextField::new("gallery/ask-form-name", "账号".to_owned(), "wang".to_owned()),
                ApprovalTarget::words("gallery/ask-form-words", "只用于这一次登录。".to_owned()),
            ])
            .footer(nodes![
                Stack::row("gallery/ask-form-foot").padding([0, 14, 12, 14]).justify(Justify::End).children(nodes![
                    Button::new("gallery/ask-form-cancel", Message::CommonCancel).sm().press(PRESS),
                    Button::primary("gallery/ask-form-send", Message::CommonSubmit).sm().press(PRESS),
                ])
            ]),
    ]
}

pub fn page(is_on: bool) -> Vec<Node> {
    nodes![
        PageScaffold::new("gallery/automation", "每日摘要".to_owned())
            .breadcrumb(nodes![
                Breadcrumb::new("gallery/crumbs")
                    .to("自动化".to_owned(), PRESS)
                    .to("本机".to_owned(), UiIntent::Choose { listbox: "gallery/crumb", index: 1 })
                    .here("每日摘要".to_owned())
            ])
            .actions(nodes![
                Button::new("gallery/automation-edit", "编辑".to_owned()).press(PRESS),
                Button::primary("gallery/automation-run", "立即运行".to_owned()).press(PRESS),
            ])
            .children(nodes![
                Text::new("gallery/automation-text", "每天早上九点，把昨天的改动写成三句话。".to_owned()),
                Switch::new("gallery/automation-on", "已开启".to_owned(), is_on).press(PRESS),
            ]),
        PageScaffold::new("gallery/general", "通用".to_owned()).centered().children(nodes![
            Text::new("gallery/general-text", "这一页在中间，720 点宽。".to_owned()).ink(Ink::Secondary),
        ]),
    ]
}

pub fn table() -> Vec<Node> {
    let runs = [
        DataColumn::new("时间".to_owned()).sortable(),
        DataColumn::new("结果".to_owned()),
        DataColumn::new("用时".to_owned()).end().sortable(),
        DataColumn::new(String::new()).end(),
    ];
    let again = |key: &'static str| {
        DataCell::nodes(nodes![IconButton::new(key, IconName::Refresh, "再运行一次".to_owned()).sm().press(PRESS)])
    };
    let state = |key: &'static str, status| DataCell::nodes(nodes![StatusMark::new(key, status)]);
    let bills = [
        DataColumn::new("时间".to_owned()).sortable().muted(),
        DataColumn::new("说明".to_owned()).sortable(),
        DataColumn::new("模型".to_owned()),
        DataColumn::new("金额".to_owned()).end().sortable(),
    ];
    let bill = |time: &str, what: &str, model: &str, amount: &str, cents: i64| {
        let words = [time, what, model].map(|words| DataCell::new(words.to_owned()));
        words.into_iter().chain([DataCell::new(amount.to_owned()).sort_by(cents)])
    };
    let mark = |key: &'static str, name: &str| {
        DataCell::new(name.to_owned()).then(nodes![Badge::new(key, "连接器".to_owned()).square()])
    };
    let tools = [DataColumn::new("工具".to_owned()), DataColumn::new("权限".to_owned()).end()];
    let rule = |key: &'static str| {
        DataCell::nodes(nodes![
            Select::new(key, "权限".to_owned(), ["每次询问".to_owned(), "始终允许".to_owned()], 0)
                .sm()
                .label_hidden()
                .width(120)
        ])
    };
    nodes![
        DataTable::new("gallery/runs", "运行记录".to_owned(), runs)
            .row([
                DataCell::new("今天 09:00".to_owned()),
                state("gallery/run-a", Status::Running),
                "".to_owned().into(),
                again("gallery/run-a-again")
            ])
            .row([
                DataCell::new("昨天 09:00".to_owned()),
                state("gallery/run-b", Status::Success),
                DataCell::new("1 分 20 秒".to_owned()).sort_by(80),
                again("gallery/run-b-again")
            ])
            .row([
                DataCell::new("12 月 22 日 09:00".to_owned()),
                state("gallery/run-c", Status::Error),
                DataCell::new("4 秒".to_owned()).sort_by(4),
                again("gallery/run-c-again")
            ])
            .footer("共 128 次，成功 126 次".to_owned())
            .footer_actions(nodes![Button::ghost("gallery/runs-all", "查看全部".to_owned()).xs().press(PRESS)]),
        DataTable::new("gallery/bills", "账单".to_owned(), bills)
            .dense()
            .title(nodes![Text::new("gallery/bills-title", "账单".to_owned()).medium()])
            .actions(nodes![
                IconButton::new("gallery/bills-save", IconName::Download, "导出".to_owned()).sm().press(PRESS)
            ])
            .row(bill("12-24 09:12", "对话", "GPT", "-¥ 0.42", -42))
            .row(bill("12-23 18:40", "微信支付充值", "", "¥ 100.00", 10_000))
            .row(bill("12-23 11:05", "自动化：每日摘要", "DeepSeek", "-¥ 0.03", -3)),
        DataTable::new("gallery/tools", "工具".to_owned(), tools)
            .dense()
            .title(nodes![SearchField::new("gallery/tools-search", "搜索工具".to_owned(), "".to_owned())])
            .group([mark("gallery/tools-group", "GitHub")])
            .row([DataCell::new("读取议题".to_owned()), rule("gallery/rule-a")])
            .row([DataCell::new("合并请求".to_owned()), rule("gallery/rule-b")])
            .footer("2 / 12 项".to_owned()),
    ]
}

/// The nodes of a page that says no more than what it is about: they look like the components.
pub fn plain(chosen: usize, is_on: bool) -> Vec<Node> {
    let choice = |key, words: &str, index: usize| Choice::text(key, words, index == chosen, index != 2);
    vec![
        Node::Heading { key: "gallery/plain-title", message: Message::NavSettings.key() },
        Node::Tabs {
            key: "gallery/plain-tabs",
            label_message: Message::NavSettings.key(),
            tabs: vec![
                choice("gallery/plain-tab-a", "常规", 0),
                choice("gallery/plain-tab-b", "模型", 1),
                choice("gallery/plain-tab-c", "账户", 2),
            ],
        },
        Node::Text {
            key: "gallery/plain-text", text: "一段普通的文字，一行放不下时换行。".to_owned()
        },
        Node::Notice { key: "gallery/plain-notice", message: Message::ConversationReconciling.key() },
        Node::Alert { key: "gallery/plain-alert", message: Message::ModelsPreflightNotReady.key() },
        Node::Section {
            key: "gallery/plain-section",
            title_message: Message::SettingsTabGeneral.key(),
            children: vec![
                Node::Switch {
                    key: "gallery/plain-switch",
                    message: Message::SettingsReleaseNotes.key(),
                    on: is_on,
                    command: PRESS,
                },
                Node::Row {
                    key: "gallery/plain-row",
                    children: vec![
                        Node::TextInput {
                            key: "gallery/plain-input",
                            label_message: Message::SettingsMemoryText.key(),
                            value: "偏好简洁的中文回答".to_owned(),
                            placeholder_message: Message::SettingsMemoryTextPlaceholder.key(),
                            editable: true,
                        },
                        Node::Button {
                            key: "gallery/plain-button",
                            message: Message::CommonRetry.key(),
                            command: PRESS,
                            enabled: true,
                        },
                        Node::Button {
                            key: "gallery/plain-button-off",
                            message: Message::CommonRetry.key(),
                            command: PRESS,
                            enabled: false,
                        },
                        Node::Badge {
                            key: "gallery/plain-badge",
                            tone: Tone::Success,
                            label: ChoiceLabel::Text("已连接".to_owned()),
                        },
                    ],
                },
                Node::Listbox {
                    key: "gallery/plain-list",
                    message: Message::ModelsListLabel.key(),
                    choices: vec![
                        choice("gallery/plain-option-a", "DeepSeek", 0),
                        choice("gallery/plain-option-b", "GPT", 1),
                        choice("gallery/plain-option-c", "一个还不能用的模型", 2),
                    ],
                },
                Node::ActionList {
                    key: "gallery/plain-actions",
                    label_message: Message::SettingsMemoryCandidates.key(),
                    buttons: vec![
                        ActionListButton { part: "confirm", message: Message::SettingsMemoryCandidateConfirm.key() },
                        ActionListButton { part: "dismiss", message: Message::SettingsMemoryCandidateDismiss.key() },
                    ],
                    entries: vec!["用两个空格缩进".to_owned(), "提交前先跑测试".to_owned()],
                    enabled: true,
                },
            ],
        },
    ]
}
