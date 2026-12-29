//! Every component of the design system in every state, a page for each group. The example draws the
//! pages; `tests/gallery.rs` walks through them.

use std::rc::Rc;

use codepuppy_ui::components::drawings::{Drawing, DrawingKind, DrawingState, Drawings, Drawn, Sight};
use codepuppy_ui::components::{
    AlertDialog, Badge, BadgeLook, Button, ButtonLook, Checkbox, Checked, CommandPalette, ConsentDialog, ConsentItem,
    ContextMenu, Dialog, Divider, Figure, Glyph, Guide, GuideStep, GuideStepState, IconButton, Ink, InlineEdit,
    InlineNotice, Item, KeyHints, Loader, LogoSize, Mark, Markdown, Menu, MenuItem, Meter, NumberStepper, PaletteGroup,
    PaletteItem, PaletteSends, Picture, Place, Popover, Pressable, RadioGroup, Risk, RiskTag, SearchField, Segmented,
    Select, Sheet, ShortcutField, Size, Skeleton, Slider, Spacer, Stack, StackedMeter, Status, StatusMark, Switch,
    Tabs, TerminalTabs, Text, TextArea, TextField, TextSize, Toast, ToastLook, Toasts, Tooltip, UploadRing,
};
use codepuppy_ui::{BrandName, IconName, NativeSlots, Node, Tone, UiIntent, nodes};

#[path = "chat.rs"]
mod chat;
#[path = "patterns.rs"]
mod patterns;
#[path = "rail.rs"]
mod rail;

/// The names of the pages.
pub const SCENES: [&str; 47] = [
    "buttons", "status", "choices", "fields", "popups", "ranges", "dialog", "alert", "consent", "sheet", "notices",
    "settings", "form", "catalog", "process", "approval", "page", "table", "answer", "edges", "written", "data",
    "charts", "pictures", "nodes", "changes", "split", "tree", "code", "excerpt", "cards", "picture", "empty",
    "palette", "composer", "large", "add", "tiers", "models", "offers", "first", "chat", "running", "waiting", "asked",
    "begins", "guide",
];

/// A picture of stripes in a frame.
fn striped(width: u32, height: u32) -> Picture {
    let pixel = |x: u32, y: u32| match (x + y) / 20 % 2 {
        _ if x < 4 || y < 4 || width - x <= 4 || height - y <= 4 => [200, 40, 40, 255],
        0 => [90, 120, 230, 255],
        _ => [225, 230, 250, 255],
    };
    let rgba = (0..height).flat_map(|y| (0..width).flat_map(move |x| pixel(x, y))).collect::<Vec<u8>>().into();
    Picture { width, height, rgba }
}

/// Loads the pictures of the page `pictures`; one of them never comes. Nobody draws here, so the source of a formula
/// stays.
struct Album;

impl Drawings for Album {
    fn find(&self, drawing: &Drawing) -> DrawingState {
        let picture = match drawing.source.strip_prefix("https://pictures.test/") {
            Some("small.png") if drawing.kind == DrawingKind::Picture => striped(240, 150),
            Some("wide.png") if drawing.kind == DrawingKind::Picture => striped(1600, 500),
            Some("late.png") => return DrawingState::Awaited,
            _ => return DrawingState::Unloaded,
        };
        let [width, height] = [picture.width, picture.height].map(|side| side as f32);
        DrawingState::Drawn(Drawn { width, height, ascent: height, margin: 0.0, picture: Some(picture), film: None })
    }

    fn see(&self, _: &str, _: &[Drawing], _: Sight) {}

    fn leave(&self, _: &str) {}

    fn news(&self, _: &str) -> u64 {
        0
    }
}

/// What a window of the gallery is drawn with.
pub fn slots() -> NativeSlots {
    let slots = NativeSlots::default();
    slots.draw_with(Rc::new(Album));
    slots
}

/// An answer that is being written.
const WRITTEN: &str = "先看目录里有什么：\n\n```sh\nls -la\n";

pub struct Gallery {
    pub scene: &'static str,
    pub chosen: usize,
    pub is_on: bool,
}

impl Gallery {
    pub fn new(scene: &'static str) -> Gallery {
        Gallery { scene, chosen: 1, is_on: true }
    }

    pub fn take(&mut self, intent: UiIntent) {
        match intent {
            UiIntent::Choose { index, .. } => self.chosen = index,
            UiIntent::Command(_) => self.is_on = !self.is_on,
            UiIntent::Terminal { .. } | UiIntent::Diff { .. } | UiIntent::Placed { .. } => {}
        }
    }

    /// The page named by `scene`.
    pub fn page(&self) -> Node {
        // What stands in the right rail goes to its edges.
        let rows = match self.scene {
            "composer" => return chat::states(self.chosen),
            "add" | "tiers" | "models" => return chat::panel(self.scene, self.chosen),
            "offers" => return chat::offers(self.chosen),
            "first" => return chat::first(self.chosen),
            "chat" => return chat::over(self.chosen),
            "running" | "waiting" => return chat::goes_on(self.scene == "waiting", self.chosen),
            "asked" => return chat::asked(self.chosen),
            "begins" => return chat::begins(self.chosen),
            "changes" => return rail::changes(false),
            "split" => return rail::changes(true),
            "tree" => return rail::tree(self.chosen),
            "code" => return rail::code(),
            "excerpt" => return rail::excerpt(),
            "cards" => return rail::cards(),
            "picture" => return rail::picture(),
            "empty" => return rail::empty(self.chosen),
            "buttons" => buttons(),
            "status" => status(),
            "choices" => self.choices(),
            "fields" => fields(),
            "popups" => self.popups(),
            "ranges" => self.ranges(),
            "dialog" => nodes![behind(), self.dialog()],
            "alert" => nodes![behind(), alert()],
            "consent" => nodes![behind(), consent()],
            "sheet" => nodes![behind(), sheet()],
            "guide" => nodes![behind(), guide(self.is_on)],
            "large" => nodes![behind(), chat::large(self.chosen)],
            "notices" => patterns::notices(self.is_on),
            "settings" => patterns::settings(self.chosen, self.is_on),
            "form" => patterns::form(self.chosen, self.is_on),
            "catalog" => patterns::catalog(self.is_on),
            "process" => patterns::process(),
            "approval" => patterns::approval(),
            "page" => patterns::page(self.is_on),
            "table" => patterns::table(),
            "answer" => nodes![Markdown::new("gallery/answer", include_str!("answer.txt"))],
            "edges" => nodes![Markdown::new("gallery/edges", include_str!("edges.txt"))],
            "written" => nodes![Markdown::new("gallery/written", WRITTEN).streaming(true)],
            "data" => nodes![Markdown::new("gallery/data", include_str!("data.txt")).export("gallery/tables")],
            "charts" => {
                let answer = Markdown::new("gallery/charts", include_str!("charts.txt"));
                nodes![answer.opens("gallery/figures").export("gallery/tables")]
            }
            "pictures" => {
                nodes![Markdown::new("gallery/pictures", include_str!("pictures.txt")).pictures("gallery/saved")]
            }
            "nodes" => patterns::plain(self.chosen, self.is_on),
            "palette" => nodes![behind(), palette(self.chosen)],
            _ => Vec::new(),
        };
        Stack::column("gallery/page").gap(16).padding([24, 24, 24, 24]).children(rows).into()
    }

    fn ranges(&self) -> Vec<Node> {
        let size = 10 + i32::try_from(self.chosen).unwrap_or_default();
        nodes![
            Slider::new("gallery/slider", "字号".to_owned(), size, 10..=20).unit("px".to_owned()),
            Slider::new("gallery/slider-least", "音量".to_owned(), 0, 0..=100).by(5).unit("%".to_owned()),
            Slider::new("gallery/slider-most", "音量".to_owned(), 100, 0..=100).unit("%".to_owned()),
            Slider::new("gallery/slider-off", "音量".to_owned(), 40, 0..=100).enabled(false),
            Stack::row("gallery/steppers").children(nodes![
                NumberStepper::new("gallery/stepper", "保留天数".to_owned(), size, 10..=20).unit("天".to_owned()),
                NumberStepper::new("gallery/stepper-least", "并行数".to_owned(), 1, 1..=8),
                NumberStepper::new("gallery/stepper-off", "并行数".to_owned(), 4, 1..=8).enabled(false),
            ]),
            NumberStepper::new("gallery/stepper-said", "并行数".to_owned(), 9, 1..=99)
                .label_shown()
                .error("最多 8 个".to_owned()),
            Toasts::new(
                "gallery/toasts",
                vec![
                    Toast::new("gallery/toast-busy", ToastLook::Busy, "正在导入 3 个扩展".to_owned()),
                    Toast::new("gallery/toast-done", ToastLook::Success, "已复制".to_owned()),
                    Toast::new("gallery/toast-failed", ToastLook::Error, "登录失败".to_owned())
                        .detail("连不上服务器，请检查网络后再试。".to_owned())
                        .action("重试".to_owned(), "gallery.press"),
                ]
            ),
        ]
    }

    fn dialog(&self) -> Dialog {
        let rules = ["允许", "每次询问", "拒绝"].map(str::to_owned);
        Dialog::new("gallery/dialog", "新建自动化".to_owned())
            .description("到点时在这台电脑上开一个新对话。".to_owned())
            .children(nodes![
                TextField::new("gallery/dialog-name", "名称".to_owned(), "每日摘要".to_owned()).required(),
                Select::new("gallery/dialog-rule", "工具".to_owned(), rules, self.chosen % 3),
            ])
            .footer_start(nodes![
                Checkbox::new("gallery/dialog-check", "不再提示".to_owned(), self.is_on).press("gallery.press")
            ])
            .footer(nodes![
                Button::ghost("gallery/dialog-cancel", "取消".to_owned()).press("gallery.press"),
                Button::primary("gallery/dialog-save", "保存".to_owned()).press("gallery.press"),
            ])
            .close("gallery.press")
    }

    fn popups(&self) -> Vec<Node> {
        let models = vec![
            Item::new("Claude Opus".to_owned()).mark(Mark::Provider("anthropic".to_owned())).detail("20 万".to_owned()),
            Item::new("GPT".to_owned()).mark(Mark::Provider("openai".to_owned())).detail("40 万".to_owned()),
            Item::new("深度求索".to_owned()).mark(Mark::Provider("deepseek".to_owned())).enabled(false),
            Item::new("一个名字很长很长很长很长的本地模型".to_owned()).icon(IconName::Cpu),
        ];
        let rules = ["允许", "每次询问", "拒绝"].map(str::to_owned);
        let menu = |menu: Menu| {
            menu.item(MenuItem::new("重命名".to_owned()).icon(IconName::Pencil).press("gallery.press"))
                .item(
                    MenuItem::new("复制对话内容".to_owned()).icon(IconName::Copy).keys("Mod+C").press("gallery.press"),
                )
                .item(MenuItem::new("移到项目".to_owned()).icon(IconName::Folder).blocked("还没有项目".to_owned()))
                .label("显示".to_owned())
                .item(MenuItem::new("紧凑".to_owned()).on(self.is_on).press("gallery.press"))
                .separator()
                .item(MenuItem::new("删除".to_owned()).icon(IconName::Trash).danger().press("gallery.press"))
        };
        let account = nodes![
            Glyph::new("gallery/account-mark", Mark::Letters("王".to_owned())).size(24),
            Text::new("gallery/account-name", "王小狗".to_owned()),
        ];
        nodes![
            Stack::row("gallery/selects").children(nodes![
                Select::new("gallery/select", "模型".to_owned(), models.clone(), self.chosen % 2).width(220),
                Select::new("gallery/select-none", "模型".to_owned(), models.clone(), None).label_hidden(),
                Select::new("gallery/select-sm", "规则".to_owned(), rules.clone(), 1).label_hidden().sm(),
                Select::new("gallery/select-off", "规则".to_owned(), rules.clone(), 1).label_hidden().enabled(false),
            ]),
            Select::new("gallery/select-wide", "默认模型".to_owned(), models, 3).hint("新对话用它".to_owned()),
            Select::new(("gallery/select-row", 2), "规则".to_owned(), rules, 2).error("这条规则已经有了".to_owned()),
            Stack::row("gallery/menus").children(nodes![
                menu(
                    Menu::new(IconButton::new("gallery/menu", IconName::More, "对话操作".to_owned()))
                        .place(Place::BottomStart)
                ),
                menu(
                    Menu::new(
                        Button::ghost("gallery/menu-button", "已归档 3 个项目".to_owned()).sm().icon(IconName::Archive)
                    )
                    .place(Place::BottomStart)
                ),
                Popover::new(Button::new("gallery/popover", "会话信息".to_owned()).trailing(IconName::ChevronDown))
                    .title("会话信息".to_owned())
                    .children(nodes![
                        Text::new("gallery/popover-text", "这个对话用了 12 次工具。".to_owned()),
                        Button::new("gallery/popover-go", "查看".to_owned()).sm().press("gallery.press"),
                    ]),
                Popover::new(Pressable::new("gallery/account", "账户与偏好".to_owned(), account))
                    .children(nodes![Text::new("gallery/account-text", "未开通会员".to_owned()).muted(),]),
                Tooltip::new(Badge::new("gallery/tip-badge", "7 天额度".to_owned()), "16:40 重置".to_owned()),
            ]),
            menu_area(menu),
        ]
    }

    fn choices(&self) -> Vec<Node> {
        let tabs = ["对话", "文件", "终端"].map(str::to_owned);
        let closable = vec![
            Item::new("build.rs".to_owned()).icon(IconName::FileCode).closes("gallery.close"),
            Item::new("一个很长很长的文件名字.docx".to_owned()).mark(BrandName::Word).closes("gallery.close"),
            Item::new("终端".to_owned()).icon(IconName::Terminal).running(true).count(3),
        ];
        let looks = vec![
            Item::new("跟随系统".to_owned()),
            Item::new("浅色".to_owned()).detail("总是浅色".to_owned()),
            Item::new("深色".to_owned()).blocked("这台电脑不支持".to_owned()),
            Item::new("高对比".to_owned()).enabled(false),
        ];
        let segments = vec![
            Item::new("全部".to_owned()).count(12),
            Item::new("已安装".to_owned()).icon(IconName::Check).count(3),
            Item::new("停用".to_owned()).enabled(false),
        ];
        nodes![
            Tabs::new("gallery/tabs", "视图".to_owned(), tabs, self.chosen % 3).actions(nodes![
                IconButton::new("gallery/tabs-add", IconName::Plus, "新建".to_owned()).press("gallery.press")
            ]),
            Stack::column("gallery/closable-box").max_width(360).child(Tabs::new(
                "gallery/closable",
                "文件".to_owned(),
                closable,
                self.chosen % 3
            )),
            TerminalTabs::new(
                "gallery/terminals",
                "终端".to_owned(),
                [1, 2].map(|number| Item::new(format!("终端 {number}")).running(number == 1).closes("gallery.press")),
                self.chosen % 2,
                IconButton::new("gallery/terminal-add", IconName::Plus, "新建".to_owned()).press("gallery.press"),
            ),
            Stack::row("gallery/segments").gap(12).children(nodes![
                Segmented::new("gallery/seg", "范围".to_owned(), segments.clone(), self.chosen % 2),
                Segmented::new("gallery/seg-sm", "范围".to_owned(), segments, self.chosen % 2).sm(),
            ]),
            Segmented::new("gallery/seg-wide", "范围".to_owned(), ["一", "二", "三"].map(str::to_owned), 0).wide(),
            Stack::row("gallery/switches").gap(16).children(nodes![
                Switch::new("gallery/switch-on", "开着".to_owned(), true).press("gallery.press"),
                Switch::new("gallery/switch-off", "关着".to_owned(), false).press("gallery.press"),
                Switch::new("gallery/switch-busy", "正在改".to_owned(), true).busy(true),
                Switch::new("gallery/switch-held", "不能改".to_owned(), false).enabled(false),
                Switch::new("gallery/switch-why", "由组织管理".to_owned(), true).blocked("由组织管理".to_owned()),
                Switch::bare("gallery/switch-bare", "没有字".to_owned(), true).press("gallery.press"),
            ]),
            Stack::row("gallery/checks").gap(16).children(nodes![
                Checkbox::new("gallery/check-on", "勾上".to_owned(), true).press("gallery.press"),
                Checkbox::new("gallery/check-off", "没勾".to_owned(), false).press("gallery.press"),
                Checkbox::new("gallery/check-mixed", "一部分".to_owned(), Checked::Mixed).press("gallery.press"),
                Checkbox::new("gallery/check-held", "不能勾".to_owned(), true).enabled(false),
            ]),
            RadioGroup::new("gallery/radio", "外观".to_owned(), looks.clone()).chosen(self.chosen % 2),
            RadioGroup::new("gallery/radio-row", "外观".to_owned(), looks.clone()).chosen(0).horizontal(),
            RadioGroup::new("gallery/radio-card", "外观".to_owned(), looks).chosen(self.chosen % 2).cards(),
        ]
    }
}

/// A page under a dialog.
fn behind() -> Node {
    Text::new("gallery/behind", "后面的页面。".to_owned()).into()
}

/// What somebody who is new here sees first; `is_first` while the first step is due.
fn guide(is_first: bool) -> Guide {
    let [first, second] = if is_first {
        [GuideStepState::Now, GuideStepState::Later]
    } else {
        [GuideStepState::Done, GuideStepState::Now]
    };
    let steps = vec![
        GuideStep::new("登录账号".to_owned(), first),
        GuideStep::new("选择模型".to_owned(), second),
        GuideStep::new("打开第一个项目".to_owned(), GuideStepState::Later),
    ];
    let go_on = if is_first { "登录" } else { "继续" };
    let failed = "没有打开浏览器，再试一次。".to_owned();
    let failed = is_first.then(|| InlineNotice::new("gallery/guide-failed", Tone::Danger, failed).into());
    Guide::new("gallery/guide", "欢迎来到 Code Puppy".to_owned(), steps)
        .description("三步开始你的第一个项目".to_owned())
        .children(failed.into_iter().collect())
        .footer(nodes![
            Button::primary("gallery/guide-go", go_on.to_owned()).size(Size::Lg).wide().press("gallery.press"),
            Button::ghost("gallery/guide-skip", "跳过，使用自己的 API 密钥".to_owned()).sm().press("gallery.press"),
        ])
        .close("gallery.press")
}

fn alert() -> AlertDialog {
    let gone = "这个项目里的 12 个对话会一起删除，不能恢复。".to_owned();
    AlertDialog::new("gallery/alert", "删除项目「小狗」？".to_owned(), gone)
        .confirm("删除".to_owned(), "gallery.press")
        .cancel("gallery.press")
        .danger()
        .error("项目正在使用中，先停止它的任务。".to_owned())
}

fn palette(active: usize) -> CommandPalette {
    let found = |group, icon, label: &str, place: &str, end: Option<&str>| {
        let item = PaletteItem::new(group, icon, label);
        PaletteItem { place: Some(place.to_owned()), end: end.map(str::to_owned), ..item }
    };
    let rows = vec![
        found(PaletteGroup::Settings, IconName::Settings, "自动保存", "设置 › 通用", None),
        found(PaletteGroup::Chats, IconName::Message, "把自动保存改成每五分钟一次", "小狗", Some("昨天")),
        found(PaletteGroup::Files, IconName::File, "autosave.md", "docs/guide", Some("在右栏预览")),
    ];
    let press = UiIntent::Command("gallery.press");
    let sends =
        PaletteSends { open: press, steps: [press; 2], over: "gallery/palette-over", retry: press, close: press };
    CommandPalette::new("gallery/palette", "自动保存", sends).rows(rows).active(active.min(2))
}

fn consent() -> ConsentDialog {
    let asked = vec![
        ConsentItem::new("读取下载文件夹".to_owned()).icon(IconName::Folder).risk(Risk::Mid),
        ConsentItem::new("运行命令".to_owned()).icon(IconName::Terminal).risk(Risk::High),
    ];
    ConsentDialog::new("gallery/consent", "允许「整理助手」？".to_owned(), asked)
        .description("它只在这个对话里有这些权限。".to_owned())
        .lead(nodes![Glyph::new("gallery/consent-mark", IconName::Plug).size(20)])
        .allow("gallery.press")
        .deny("gallery.press")
}

fn sheet() -> Sheet {
    Sheet::new("gallery/sheet", "每日摘要".to_owned())
        .children(nodes![
            Text::new("gallery/sheet-text", "昨天 08:00 运行成功，用时 2 分钟。".to_owned()).secondary(),
            StatusMark::new("gallery/sheet-status", Status::Success),
        ])
        .footer(nodes![Button::new("gallery/sheet-open", "打开对话".to_owned()).sm().press("gallery.press")])
        .close("gallery.press")
}

/// A place with a menu at the pointer.
fn menu_area(entries: impl Fn(Menu) -> Menu) -> Node {
    let shared = entries(Menu::new(IconButton::new("gallery/unused", IconName::More, "对话操作".to_owned()))).entries;
    let area = Text::new("gallery/area-text", "在这一行上点右键".to_owned()).secondary();
    ContextMenu::new("gallery/context", "对话操作".to_owned(), area).entries(shared).into()
}

fn buttons() -> Vec<Node> {
    let looks = [
        ("primary", ButtonLook::Primary, "主要"),
        ("secondary", ButtonLook::Secondary, "次要"),
        ("ghost", ButtonLook::Ghost, "幽灵"),
        ("danger", ButtonLook::Danger, "删除"),
        ("danger-ghost", ButtonLook::DangerGhost, "移除"),
    ];
    let line = |state: &str, with: &dyn Fn(Button) -> Button| {
        let shown = looks.iter().map(|(name, look, label)| {
            with(Button::new(format!("gallery/{state}-{name}"), (*label).to_owned()).look(*look).press("gallery.press"))
                .into()
        });
        Node::from(Stack::row(format!("gallery/{state}")).children(shown.collect()))
    };
    let mut rows = vec![
        line("rest", &|button| button),
        line("icon", &|button| button.icon(IconName::Plus).trailing(IconName::ChevronDown)),
        line("busy", &|button| button.busy(true)),
        line("off", &|button| button.enabled(false)),
        line("why", &|button| button.blocked("先登录".to_owned())),
        line("xs", &|button| button.xs().icon(IconName::Refresh)),
        line("sm", &|button| button.sm().icon(IconName::Refresh)),
        line("pill", &|button| button.pill()),
    ];
    let icons = |name: &str| IconButton::new(format!("gallery/ib-{name}"), IconName::Settings, "设置".to_owned());
    rows.push(
        Stack::row("gallery/icon-buttons")
            .children(nodes![
                icons("rest").press("gallery.press"),
                icons("on").on(true).press("gallery.press"),
                icons("off").enabled(false),
                icons("busy").busy(true),
                icons("bordered").bordered().press("gallery.press"),
                icons("sm").sm().keys("Mod+Shift+K").press("gallery.press"),
                icons("why").blocked("先登录".to_owned()),
            ])
            .into(),
    );
    rows
}

fn fields() -> Vec<Node> {
    let field = |name: &str, value: &str| {
        TextField::new(format!("gallery/field-{name}"), "名称".to_owned(), value.to_owned())
            .placeholder("给它起个名字".to_owned())
    };
    let search = |name: &str, value: &str| {
        SearchField::new(format!("gallery/search-{name}"), "搜索模型".to_owned(), value.to_owned())
            .keys("Mod+K")
            .clear("gallery.press")
    };
    nodes![
        field("empty", "").hint("只在这台电脑上显示".to_owned()),
        field("full", "每日汇总").required(),
        field("error", "每日汇总").error("已经有同名的任务".to_owned()),
        field("off", "每日汇总").enabled(false),
        field("read", "每日汇总").read_only(true).suffix("分钟".to_owned()),
        field("aside", "https://api.example.com/v1")
            .icon(IconName::Link)
            .code()
            .label_aside()
            .hint("可以不填".to_owned()),
        Stack::row("gallery/searches").children(nodes![
            search("empty", ""),
            search("full", "claude"),
            search("pill", "").pill(),
            Button::new("gallery/search-go", "筛选".to_owned()).press("gallery.press"),
        ]),
        TextArea::new("gallery/area", "说明".to_owned(), "第一行\n第二行".to_owned()).most(200),
        InlineEdit::new("gallery/inline", "对话名称".to_owned(), "整理发票".to_owned()).press("gallery.press"),
        InlineEdit::new("gallery/inline-open", "对话名称".to_owned(), "整理发票".to_owned())
            .editing(true)
            .commit("gallery.press")
            .cancel("gallery.press"),
        Node::Textbox {
            key: "gallery/composer",
            message: "conversation.composer.label",
            value: "正在写的一段话".to_owned(),
            preedit: Some("ni hao".to_owned()),
        },
        Node::TextInput {
            key: "gallery/plain",
            label_message: "conversation.composer.label",
            value: String::new(),
            placeholder_message: "conversation.composer.label",
            editable: false,
        },
    ]
}

fn status() -> Vec<Node> {
    let all = [
        ("idle", Status::Idle),
        ("pending", Status::Pending),
        ("running", Status::Running),
        ("success", Status::Success),
        ("warning", Status::Warning),
        ("error", Status::Error),
        ("cancelled", Status::Cancelled),
        ("unknown", Status::Unknown("paused".to_owned())),
    ];
    let marks = |look: &str, with: &dyn Fn(StatusMark) -> StatusMark| {
        let shown = all
            .iter()
            .map(|(name, status)| with(StatusMark::new(format!("gallery/{look}-{name}"), status.clone())).into());
        Node::from(Stack::row(format!("gallery/{look}")).gap(14).children(shown.collect()))
    };
    let tones = [
        ("neutral", BadgeLook::Tone(Tone::Neutral)),
        ("info", BadgeLook::Tone(Tone::Info)),
        ("success", BadgeLook::Tone(Tone::Success)),
        ("warning", BadgeLook::Tone(Tone::Warning)),
        ("danger", BadgeLook::Tone(Tone::Danger)),
        ("ink", BadgeLook::Ink),
        ("outline", BadgeLook::Outline),
        ("source", BadgeLook::Source),
    ];
    let badges = tones
        .iter()
        .map(|(name, look)| Badge::new(format!("gallery/badge-{name}"), "已连接".to_owned()).look(*look).into());
    let mut badges: Vec<Node> = badges.collect();
    badges.extend(nodes![
        Badge::count("gallery/badge-count", 7),
        Badge::count("gallery/badge-count-2", 128),
        Badge::new("gallery/badge-square", "测试".to_owned()).square(),
    ]);
    let risks = [("low", Risk::Low), ("mid", Risk::Mid), ("high", Risk::High), ("unknown", Risk::Unknown)];
    let risks = risks.map(|(name, risk)| Node::from(RiskTag::new(format!("gallery/risk-{name}"), risk)));
    let rings = [5_u8, 40, 85, 100]
        .map(|percent| Node::from(UploadRing::new(format!("gallery/up-{percent}"), "上传中".to_owned(), percent)));
    let meters = [10_u64, 85, 97]
        .map(|used| Node::from(Meter::new(format!("gallery/ring-{used}"), "上下文".to_owned(), used, 100).ring()));
    let logo = |name: &str, mark: Mark, size| Glyph::new(format!("gallery/logo-{name}"), mark).framed(size);
    nodes![
        marks("dot", &|mark| mark),
        marks("pill", &|mark| mark.pill()),
        marks("only", &|mark| mark.only()),
        Stack::row("gallery/badges").children(badges),
        Stack::row("gallery/risks").children(risks.to_vec()),
        Stack::row("gallery/rings").children(rings.into_iter().chain(meters).collect()),
        Stack::row("gallery/keys").children(nodes![
            KeyHints::new("gallery/keys-1", "Mod+Shift+K"),
            KeyHints::new("gallery/keys-2", "Enter"),
            KeyHints::new("gallery/keys-3", "Escape"),
            ShortcutField::new("gallery/short", "新对话".to_owned(), Some("Mod+N".to_owned())).press("gallery.press"),
            ShortcutField::new("gallery/short-none", "搜索".to_owned(), None).press("gallery.press"),
            ShortcutField::new("gallery/short-rec", "搜索".to_owned(), None).recording(true),
            ShortcutField::new("gallery/short-bad", "搜索".to_owned(), Some("Mod+N".to_owned()))
                .conflict("已被「新对话」使用".to_owned()),
        ]),
        Stack::row("gallery/logos").children(nodes![
            logo("small", IconName::Blocks.into(), LogoSize::Small),
            logo("medium", BrandName::Github.into(), LogoSize::Medium),
            logo("large", BrandName::Figma.into(), LogoSize::Large),
            logo("quiet", IconName::Folder.into(), LogoSize::Medium).quiet(),
            logo("letters", Mark::Letters("puppy".to_owned()), LogoSize::Medium),
            Glyph::new("gallery/letters-20", Mark::Letters("q".to_owned())).size(20),
            Glyph::new("gallery/provider", Mark::Provider("anthropic".to_owned())).size(20),
        ]),
        Meter::new("gallery/meter", "7 天额度".to_owned(), 12_840, 50_000),
        Meter::new("gallery/meter-percent", "7 天额度".to_owned(), 41, 50)
            .value("82%".to_owned())
            .note("· 16:40 重置".to_owned())
            .foot("还剩 9 点".to_owned())
            .foot_end("共 50 点".to_owned()),
        Meter::new("gallery/meter-track", "下载".to_owned(), 86, 212).track().plain(),
        StackedMeter::new("gallery/stacked", "上下文".to_owned(), 200)
            .part("规则".to_owned(), 20, "2 万".to_owned())
            .part("技能".to_owned(), 35, "3.5 万".to_owned())
            .part("对话".to_owned(), 60, "6 万".to_owned())
            .rest("剩余".to_owned(), "8.5 万".to_owned()),
        Divider::new("gallery/divider"),
        Stack::row("gallery/figures").gap(32).children(nodes![
            Figure::new("gallery/figure", "余额".to_owned(), "¥128.40".to_owned()),
            Figure::new("gallery/figure-up", "本周".to_owned(), "1,204".to_owned()).up("12".to_owned()),
            Figure::new("gallery/figure-down", "昨天".to_owned(), "88".to_owned()).down("7".to_owned()),
            Spacer::new("gallery/room"),
            Loader::new("gallery/loader", "正在整理…".to_owned()),
        ]),
        Skeleton::new("gallery/skeleton").at_once(),
        Text::new("gallery/text", "一段说明:它会换行,用的是页面的正文字号。".to_owned()).ink(Ink::Secondary),
        Text::new("gallery/heading", "页面标题".to_owned()).size(TextSize::Display).strong().heading(1),
    ]
}
