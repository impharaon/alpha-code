//! The composer: the box a message is written in with its controls, and the tray under it.

use rune::{El, Icon, ScrollSpec, TxHandler, col, el, row};

use super::super::draw::{Draw, Mark, around, outlined, raised, rest, soft};
use super::super::layout::{TextSize, Weight};
use super::super::status::drawn_share;
use super::super::{ChoiceLabel, Fact, Gate, Node, NodeKey, OptionalLabel, Part, Places, Role, UiIntent, Width};
use super::attachments::PictureRoute;
use crate::Message;
use crate::icons::{IconName, stroked};
use crate::theme::{Palette, Swatch};
use crate::tokens::{focus, leading, radius};
use crate::widgets::TextBox;

/// How wide the box is at least for all of its controls. In a narrower one some fold into one.
const ROOM_FOR_ALL: f32 = 560.0;

/// How high the text grows before it scrolls, with the room around it.
const MOST_TEXT: f32 = 220.0;

/// The drawings the composer has beside the line icons of the design system. They have a line of their own
/// strength.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ComposerIcon {
    Add,
    /// Works by itself within the project.
    Shield,
    /// Asks before it changes something.
    ShieldCheck,
    /// Only reads.
    ShieldEye,
    /// Everything is allowed.
    ApproveAll,
    /// How much the model thinks.
    Effort,
    File,
    Plugins,
    Folder,
    /// What there is no room for.
    More,
}

static ADD: Icon = stroked!("composer-add", "1.8", r#"<path d="M12 5v14M5 12h14"/>"#);
static SHIELD: Icon =
    stroked!("composer-shield", "2.05", r#"<path d="M12 2l8 4v6c0 5-3.5 8-8 10-4.5-2-8-5-8-10V6z"/>"#);
static SHIELD_CHECK: Icon = stroked!(
    "composer-shield-check",
    "2.05",
    r#"<path d="M12 2l8 4v6c0 5-3.5 8-8 10-4.5-2-8-5-8-10V6z"/><path d="M9 12l2 2 4-4"/>"#
);
static SHIELD_EYE: Icon = stroked!(
    "composer-shield-eye",
    "2.05",
    r#"<path d="M12 3l8 4v5c0 5-3.5 8-8 9-4.5-1-8-4-8-9V7z"/><circle cx="12" cy="11" r="2.4"/>"#
);
static APPROVE_ALL: Icon =
    stroked!("composer-approve-all", "2.05", r#"<path d="M18 6 7 17l-5-5"/><path d="m22 10-7.5 7.5L13 16"/>"#);
static EFFORT: Icon = stroked!("composer-effort", "2.05", r#"<path d="M13 2L4.5 12.5h6L11 22l8.5-10.5h-6z"/>"#);
static FILE: Icon = stroked!(
    "composer-file",
    "2.05",
    r#"<path d="M14 3.5H7a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8.5Z"/><path d="M14 3.5v5h5"/>"#
);
static PLUGINS: Icon =
    stroked!("composer-plugins", "2.05", r#"<path d="M9 3.5V8M15 3.5V8M6.5 8h11v3.5a5.5 5.5 0 0 1-11 0ZM12 17v3.5"/>"#);
static FOLDER: Icon = stroked!(
    "composer-folder",
    "2.05",
    r#"<path d="M3.5 7.5a2 2 0 0 1 2-2h3.8l2 2h7.2a2 2 0 0 1 2 2v7a2 2 0 0 1-2 2h-13a2 2 0 0 1-2-2Z"/>"#
);
/// The arrow of a chip that opens something.
static CHEVRON: Icon = stroked!("composer-chevron", "2.4", r#"<path d="M6 9l6 6 6-6"/>"#);
static ARROW_UP: Icon = stroked!("composer-send", "1.8", r#"<path d="M12 19V5M5 12l7-7 7 7"/>"#);
/// The square on the button that stops an answer.
static STOP: Icon = Icon {
    name: "composer-stop",
    view: 24.0,
    body: r#"<rect x="7" y="7" width="10" height="10" rx="2" fill="currentColor"/>"#,
};

impl ComposerIcon {
    /// It as it stands before words.
    pub(crate) fn drawn(self, ink: Swatch) -> El {
        let (drawing, size) = match self {
            Self::More => return crate::icons::icon(IconName::More, 14.0, ink),
            Self::Add => (&ADD, 16.0),
            Self::Shield => (&SHIELD, 14.0),
            Self::ShieldCheck => (&SHIELD_CHECK, 14.0),
            Self::ShieldEye => (&SHIELD_EYE, 14.0),
            Self::ApproveAll => (&APPROVE_ALL, 14.0),
            Self::Effort => (&EFFORT, 14.0),
            Self::File => (&FILE, 14.0),
            Self::Plugins => (&PLUGINS, 14.0),
            Self::Folder => (&FOLDER, 14.0),
        };
        rune::icon(drawing, size).color(ink.color()).a11y_hidden()
    }
}

/// The colour of a permission level, wherever it is named.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TierLook {
    ReadOnly,
    Ask,
    /// Works by itself within the project.
    Auto,
    /// Nothing holds it.
    Unsandboxed,
}

impl TierLook {
    pub const fn icon(self) -> ComposerIcon {
        match self {
            Self::ReadOnly => ComposerIcon::ShieldEye,
            Self::Ask => ComposerIcon::ShieldCheck,
            Self::Auto => ComposerIcon::Shield,
            Self::Unsandboxed => ComposerIcon::ApproveAll,
        }
    }

    pub(crate) const fn ink(self, palette: &Palette) -> Swatch {
        match self {
            Self::ReadOnly => palette.permission_read_only,
            Self::Ask => palette.permission_ask,
            Self::Auto => palette.permission_allow,
            Self::Unsandboxed => palette.permission_unsandboxed,
        }
    }
}

/// The ring around a control of the composer while the keyboard is on it.
fn composer_ring(control: El, palette: &Palette) -> El {
    control.focus_ring(focus::ACCENT_WIDTH, 1.0, palette.accent.color())
}

/// A control in the lower edge of the composer or in the tray under it. It can open a menu or a popover.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ComposerChip {
    pub key: NodeKey,
    pub label: ChoiceLabel,
    pub name: Option<ChoiceLabel>,
    pub tip: Option<ChoiceLabel>,
    pub icon: Option<ComposerIcon>,
    pub vendor: Option<Mark>,
    pub ring: Option<u8>,
    pub tier: Option<TierLook>,
    pub is_icon: bool,
    pub is_mode: bool,
    pub is_quiet: bool,
    pub is_muted: bool,
    pub is_cut: bool,
    pub has_arrow: bool,
    pub is_in_tray: bool,
    pub press: Option<UiIntent>,
    pub(crate) gate: Gate,
}

impl ComposerChip {
    pub fn new(key: impl Into<NodeKey>, label: impl Into<ChoiceLabel>) -> ComposerChip {
        ComposerChip {
            key: key.into(),
            label: label.into(),
            name: None,
            tip: None,
            icon: None,
            vendor: None,
            ring: None,
            tier: None,
            is_icon: false,
            is_mode: false,
            is_quiet: false,
            is_muted: false,
            is_cut: false,
            has_arrow: false,
            is_in_tray: false,
            press: None,
            gate: Gate::default(),
        }
    }

    /// An icon without words. `label` is its name and its tooltip.
    pub fn icon_only(key: impl Into<NodeKey>, icon: ComposerIcon, label: impl Into<ChoiceLabel>) -> ComposerChip {
        let label = label.into();
        let chip = ComposerChip::new(key, label.clone()).icon(icon).tip(label);
        ComposerChip { is_icon: true, ..chip }
    }

    /// A ring that is `percent` full, without words. `label` is its name and its tooltip.
    pub fn ring(key: impl Into<NodeKey>, percent: u8, label: impl Into<ChoiceLabel>) -> ComposerChip {
        let label = label.into();
        ComposerChip { ring: Some(percent), is_icon: true, ..ComposerChip::new(key, label.clone()).tip(label) }
    }

    /// The permission level that holds: its words and its icon in its colour.
    pub fn tier(key: impl Into<NodeKey>, tier: TierLook, label: impl Into<ChoiceLabel>) -> ComposerChip {
        ComposerChip { tier: Some(tier), ..ComposerChip::new(key, label).icon(tier.icon()) }
    }

    with! {
        fn icon(icon: ComposerIcon) => icon = Some(icon);
        /// The mark of a vendor on a small ground.
        fn vendor(mark: impl Into<Mark>) => vendor = Some(mark.into());
        /// What a reader hears, if not the words.
        fn name(words: impl Into<OptionalLabel>) => name = words.into().0;
        fn tip(words: impl Into<OptionalLabel>) => tip = words.into().0;
        /// A mode that is on, which a press turns off.
        fn mode() => is_mode = true;
        /// Its words stand back.
        fn quiet() => is_quiet = true;
        /// It stands back as a whole: it does not hold now, or there is nothing to choose. It can be pressed.
        fn muted(is_muted: bool) => is_muted = is_muted;
        /// Its words end in "…" where the row has no room for them.
        fn cut() => is_cut = true;
        /// With the arrow of a control that opens something.
        fn arrow() => has_arrow = true;
        /// It stands in the tray under the composer.
        fn in_tray() => is_in_tray = true;
        /// What a press sends. Without one it only says something.
        fn press(intent: impl Into<UiIntent>) => press = Some(intent.into());
    }

    /// Whether it can be used now.
    #[must_use]
    pub fn enabled(mut self, is_enabled: bool) -> ComposerChip {
        self.gate.is_enabled = is_enabled;
        self
    }

    /// The chip as it is drawn, with what a press does.
    pub(crate) fn drawn(&self, draw: &Draw<'_>, press: Option<TxHandler>) -> El {
        self.shown(draw, press, false)
    }

    /// The chip, whose panel is open or not.
    pub(super) fn shown(&self, draw: &Draw<'_>, press: Option<TxHandler>, is_open: bool) -> El {
        let palette = draw.palette();
        let words = draw.say(&self.label);
        let ink = match (self.tier, self.is_mode) {
            (Some(tier), _) => tier.ink(palette),
            (None, true) => palette.accent,
            (None, false) if is_open => palette.text_primary,
            (None, false) => palette.text_secondary,
        };
        let is_pressed = press.is_some();
        // Under the pointer the words get the colour of the page's text, unless their colour says something.
        let turns = |part: El| match (self.tier, self.is_mode, is_pressed) {
            (None, false, true) => part.group_color(palette.text_primary.color()),
            _ => part,
        };
        let weight = if self.tier.is_some() { Weight::Medium } else { Weight::Regular };
        let quiet = if self.is_quiet { palette.text_muted } else { ink };
        let label = (!self.is_icon).then(|| {
            let line = draw.line(words.clone(), TextSize::Small, weight, quiet);
            let line = if self.is_quiet { line.font_features([(*b"tnum", 1)]) } else { turns(line) };
            if self.is_cut { line.min_w(84.0).max_w(132.0) } else { line.shrink_by(0.0) }
        });
        let vendor = self.vendor.as_ref().map(|mark| {
            let ground = row().size(18.0, 18.0).shrink_by(0.0).center().radius(radius::XS);
            let ground = ground.fill(palette.monogram_background.color()).a11y_hidden();
            ground.child(draw.mark(mark, 12.0, palette.text_secondary))
        });
        let closes = self.is_mode.then(|| {
            let sign = draw.style(TextSize::Small, Weight::Strong);
            rune::text("⊗").font(sign.lh(sign.size * leading::SNUG)).color(ink.color()).a11y_hidden()
        });
        let arrow = self.has_arrow.then(|| {
            let ink = self.tier.map_or(palette.text_muted, |tier| tier.ink(palette));
            rune::icon(&CHEVRON, 12.0).color(ink.color()).opacity(0.6).a11y_hidden()
        });
        let (height, side, corner) = if self.is_in_tray { (26.0, 8.0, radius::SM) } else { (30.0, 8.0, radius::MD) };
        let mut chip = row()
            .key(&*self.key)
            .items_center()
            .gap(6.0)
            .min_h(height)
            .py(draw.inset(height, TextSize::Small) - 0.5)
            .px(side)
            .radius(corner)
            .hover_group_pointer()
            .children(closes)
            .children(self.icon.map(|icon| turns(icon.drawn(ink)).shrink_by(0.0)))
            .children(self.ring.map(|percent| drawn_share(draw, percent).a11y_hidden()))
            .children(vendor)
            .children(label)
            .children(arrow);
        if self.ring.is_some() {
            chip = chip.padding(0.0).size(38.0, height).radius(radius::SM).justify_center();
        } else if self.is_icon {
            chip = chip.padding(0.0).size(height, height).justify_center();
        }
        chip = if self.is_cut { chip.shrink().min_w(0.0) } else { chip.shrink_by(0.0) };
        if self.is_mode {
            chip = outlined(chip.fill(palette.accent_subtle.color()), palette.accent_border);
        }
        if self.is_muted {
            chip = chip.opacity(0.55);
        }
        if let Some(tip) = &self.tip {
            chip = chip.help(draw.say(tip));
        }
        let name = self.name.as_ref().map_or(words, |name| draw.say(name));
        let Some(press) = press.filter(|_| self.gate.is_usable()) else {
            if self.press.is_none() && self.gate.is_usable() && !self.has_arrow {
                return chip.role("none").label(name);
            }
            return composer_ring(chip.role(Role::Button.aria()).label(name).focusable(true), palette)
                .opacity(0.55)
                .aria_disabled(true);
        };
        let chip = composer_ring(chip.role(Role::Button.aria()).label(name).focusable(true), palette);
        let chip = if self.is_mode { chip } else { soft(chip).hover_fill(palette.muted_background.color()) };
        let chip = if is_open { chip.fill(palette.muted_background.color()) } else { chip };
        chip.press_on_return().on_press(press)
    }
}

impl Part for ComposerChip {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        if self.press.is_some() || self.has_arrow { Role::Button } else { Role::Presentation }
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.label)));
        tell(Fact::Words(self.name.as_ref()));
        tell(Fact::Words(self.tip.as_ref()));
        tell(Fact::Sends(self.press));
    }

    fn width(&self) -> Width {
        Width::Own
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        self.drawn(draw, self.press.map(|intent| draw.press(intent)))
    }
}

/// What the round button at the end of the composer does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SendState {
    /// There is nothing to send.
    #[default]
    Empty,
    Ready,
    /// An answer is being written, and a press stops it.
    Running,
    /// It is being stopped.
    Stopping,
}

/// The one round button of the composer: it sends, and while an answer is written it stops that.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct SendButton {
    pub key: NodeKey,
    pub label: ChoiceLabel,
    pub state: SendState,
    pub press: Option<UiIntent>,
}

impl SendButton {
    /// `label` is its name and its tooltip.
    pub fn new(key: impl Into<NodeKey>, label: impl Into<ChoiceLabel>, state: SendState) -> SendButton {
        SendButton { key: key.into(), label: label.into(), state, press: None }
    }

    with! {
        /// What a press sends.
        fn press(intent: impl Into<UiIntent>) => press = Some(intent.into());
    }
}

impl Part for SendButton {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Button
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.label)));
        tell(Fact::Sends(self.press));
    }

    fn width(&self) -> Width {
        Width::Own
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let name = draw.say(&self.label);
        let sign = |drawing, ink: Swatch| rune::icon(drawing, 16.0).color(ink.color()).a11y_hidden();
        let (ground, inside) = match self.state {
            SendState::Empty => (palette.inset_background, sign(&ARROW_UP, palette.text_muted)),
            SendState::Ready => (palette.send, sign(&ARROW_UP, palette.text_on_accent)),
            SendState::Running => (palette.text_primary, sign(&STOP, palette.canvas)),
            SendState::Stopping => (palette.inset_background, draw.loader(14.0, palette.text_muted)),
        };
        let button = row()
            .key(&*self.key)
            .role(Role::Button.aria())
            .label(name.clone())
            .help(name)
            .focusable(true)
            .size(30.0, 30.0)
            .shrink_by(0.0)
            .ml(4.0)
            .center()
            .radius(radius::FULL)
            .fill(ground.color())
            .child(inside);
        let button = composer_ring(button, palette);
        let press = self.press.map(|intent| draw.press(intent));
        match (self.state, press) {
            (SendState::Ready, Some(press)) => {
                let button = soft(raised(button, draw.theme.shadows.xs)).hover_fill(palette.send_hover.color());
                button.press_scale(0.94).press_on_return().on_press(press)
            }
            (SendState::Running, Some(press)) => button.press_scale(0.94).press_on_return().on_press(press),
            (SendState::Stopping, _) => button.busy(true).aria_disabled(true),
            _ => button.aria_disabled(true),
        }
    }
}

/// Controls of the composer that stand in it only while it has room for all of them, or only while it has not.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ComposerFold {
    pub key: NodeKey,
    /// The key of the text of the composer they are in.
    pub composer: NodeKey,
    pub is_for_narrow: bool,
    pub children: Vec<Node>,
}

impl ComposerFold {
    /// `children` while the composer whose text is keyed `composer` has room for all of its controls.
    pub fn wide(key: impl Into<NodeKey>, composer: impl Into<NodeKey>, children: Vec<Node>) -> ComposerFold {
        ComposerFold { key: key.into(), composer: composer.into(), is_for_narrow: false, children }
    }

    /// `children` while it has not: what takes the place of the others.
    pub fn narrow(key: impl Into<NodeKey>, composer: impl Into<NodeKey>, children: Vec<Node>) -> ComposerFold {
        ComposerFold { is_for_narrow: true, ..ComposerFold::wide(key, composer, children) }
    }
}

impl Part for ComposerFold {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Presentation
    }

    fn nodes(&self) -> &[Node] {
        &self.children
    }

    fn nodes_mut(&mut self) -> &mut [Node] {
        &mut self.children
    }

    fn width(&self) -> Width {
        Width::Own
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        if is_narrow(draw, &self.composer) != self.is_for_narrow {
            return el().key(&*self.key).size(0.0, 0.0).ml(-4.0);
        }
        row().key(&*self.key).items_center().gap(4.0).shrink_by(0.0).children(draw.nodes(&self.children))
    }
}

/// How wide the composer whose text is keyed `text` was laid out; 0 before it was.
pub(super) fn composer_width(draw: &Draw<'_>, text: &str) -> f32 {
    draw.memory.width_of(&box_key(text))
}

/// Whether the composer whose text is keyed `text` has no room for all of its controls.
fn is_narrow(draw: &Draw<'_>, text: &str) -> bool {
    let width = composer_width(draw, text);
    let scale = draw.theme.typography.body / TextSize::Body.design();
    width > 0.0 && width - 2.0 < ROOM_FOR_ALL * scale
}

/// How something is said in the composer, under the text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum NoticeLook {
    /// Something is waited for, or stands differently than usual. Nothing is wrong.
    #[default]
    Quiet,
    /// Something did not work.
    Failed,
    /// The message was not sent, and it is the user who has to change something.
    Unsent,
}

/// A button that is only words, in a line of them: its key, what it says and what it sends.
pub(super) fn words_button(draw: &Draw<'_>, (key, words, press): &(NodeKey, ChoiceLabel, UiIntent), ink: Swatch) -> El {
    let words = draw.say(words);
    let button = row().key(&**key).role(Role::Button.aria()).label(words.clone()).focusable(true);
    let button = button.radius(3.0).child(draw.line(words, TextSize::Caption, Weight::Strong, ink));
    let button = button.focus_ring(focus::WIDTH, focus::GAP, draw.palette().focus_ring.color());
    button.press_on_return().on_press(draw.press(*press))
}

/// One line in the composer, between the text and the controls: what is waited for, or what is in the way of
/// sending. At most one stands there.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ComposerNotice {
    pub key: NodeKey,
    pub words: ChoiceLabel,
    pub detail: Option<ChoiceLabel>,
    pub since: Option<i64>,
    pub look: NoticeLook,
    pub is_busy: bool,
    /// The words of a button at its end, with its key and what it sends.
    pub action: Option<(NodeKey, ChoiceLabel, UiIntent)>,
}

impl ComposerNotice {
    pub fn new(key: impl Into<NodeKey>, words: impl Into<ChoiceLabel>) -> ComposerNotice {
        ComposerNotice {
            key: key.into(),
            words: words.into(),
            detail: None,
            since: None,
            look: NoticeLook::default(),
            is_busy: false,
            action: None,
        }
    }

    with! {
        /// Why, or what to do now.
        fn detail(words: impl Into<OptionalLabel>) => detail = words.into().0;
        /// Since when it is waited for, in milliseconds since the epoch: it says how long.
        fn since(began: Option<i64>) => since = began;
        fn look(look: NoticeLook) => look = look;
        /// Something is going on: a small ring turns before the words.
        fn busy() => is_busy = true;
    }

    /// The button at its end.
    #[must_use]
    pub fn action(
        mut self,
        key: impl Into<NodeKey>,
        words: impl Into<ChoiceLabel>,
        press: impl Into<UiIntent>,
    ) -> ComposerNotice {
        self.action = Some((key.into(), words.into(), press.into()));
        self
    }
}

impl Part for ComposerNotice {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        if self.look == NoticeLook::Quiet { Role::Status } else { Role::Alert }
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.words)));
        tell(Fact::Words(self.detail.as_ref()));
        if let Some((_, words, press)) = &self.action {
            tell(Fact::Words(Some(words)));
            tell(Fact::Sends(Some(*press)));
        }
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let (ground, ink, quiet, link) = match self.look {
            NoticeLook::Quiet => {
                (palette.muted_background, palette.text_primary, palette.text_secondary, palette.accent)
            }
            NoticeLook::Failed => {
                let ink = palette.danger.on_surface;
                (palette.danger.surface, ink, ink, ink)
            }
            NoticeLook::Unsent => {
                (palette.warning.surface, palette.text_primary, palette.text_secondary, palette.accent)
            }
        };
        let is_unsent = self.look == NoticeLook::Unsent;
        let says_more = self.detail.is_some() || self.since.is_some();
        let (size, weight) = match self.look {
            NoticeLook::Unsent => (TextSize::Small, Weight::Strong),
            NoticeLook::Quiet if says_more => (TextSize::Caption, Weight::Medium),
            _ => (TextSize::Caption, Weight::Regular),
        };
        let ink = if self.look == NoticeLook::Quiet && !says_more { quiet } else { ink };
        let line = |words: &ChoiceLabel, size, weight, ink| draw.words(draw.say(words), size, weight, ink);
        let detail = self.detail.as_ref().map(|words| line(words, TextSize::Caption, Weight::Regular, quiet));
        let action = self
            .action
            .as_ref()
            .map(|action| around(&action.0, row().grow(1.0).justify_end().child(words_button(draw, action, link))));
        let ring = self.is_busy.then(|| draw.loader(11.0, palette.text_secondary));
        let words = line(&self.words, size, weight, ink);
        let words = match self.since {
            Some(since) => {
                let catalog = *draw.catalog;
                let says =
                    move |millis: i64| catalog.filled(Message::ComposerWaited, &(millis.max(0) / 1_000).to_string());
                let key = format!("{}:clock", self.key);
                let clock = draw.clock(key, since, says, TextSize::Caption, Weight::Regular, quiet);
                row().items_center().shrink().child(words).child(clock)
            }
            None => words,
        };
        let mut notice = row()
            .key(&*self.key)
            .role(self.role().aria())
            .flex_wrap()
            .items_center()
            .gaps(3.0, 8.0)
            .mx(12.0)
            .mb(if is_unsent { 6.0 } else { 4.0 })
            .px(if is_unsent { 11.0 } else { 9.0 })
            .py(if is_unsent { 8.0 } else { 7.0 })
            .radius(radius::MD)
            .fill(ground.color())
            .children(ring)
            .child(words)
            .children(detail)
            .children(action);
        if is_unsent {
            let bar = el().pin(Some(0.0), Some(0.0), None, Some(0.0)).w(3.0).fill(palette.warning.foreground.color());
            notice = notice.pl(14.0).clip_rounded(radius::MD).child(bar);
        }
        notice
    }
}

/// The tray under the composer: the folder it works in, the files, the plug-ins. Its children are
/// [`ComposerChip`]s in the look of the tray.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ComposerTray {
    pub key: NodeKey,
    pub children: Vec<Node>,
}

impl ComposerTray {
    pub fn new(key: impl Into<NodeKey>, children: Vec<Node>) -> ComposerTray {
        ComposerTray { key: key.into(), children }
    }
}

impl Part for ComposerTray {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Group
    }

    fn nodes(&self) -> &[Node] {
        &self.children
    }

    fn nodes_mut(&mut self) -> &mut [Node] {
        &mut self.children
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        // Its upper edge is under the box of the composer.
        let ground = el()
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .corners([0.0, 0.0, radius::XL, radius::XL])
            .fill(palette.subtle_background.color())
            .border(1.0, palette.hairline.color());
        row()
            .key(&*self.key)
            .role("none")
            .mt(-14.0)
            .mx(10.0)
            .items_center()
            .gap(2.0)
            .pt(18.0)
            .pr(8.0)
            .pb(6.0)
            .pl(1.0)
            .child(ground)
            .children(draw.nodes(&self.children))
    }
}

/// The key of the box of the composer whose text is keyed `key`.
fn box_key(key: &str) -> String {
    format!("{key}:composer")
}

/// What the panels and lists of a composer stand over or under. All of it is as high as the composer with its
/// tray.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Anchor {
    /// The composer.
    Whole,
    /// From the left edge of its first control.
    First,
    /// From the left edge of its second control to the right edge of the button that sends.
    Tools,
}

/// The key of `anchor` of the composer whose text is keyed `key`.
pub(super) fn composer_anchor(key: &str, anchor: Anchor) -> String {
    match anchor {
        Anchor::Whole => format!("{key}:place"),
        Anchor::First => format!("{key}:first"),
        Anchor::Tools => format!("{key}:tools"),
    }
}

/// The box a message is written in, with all that belongs to it.
///
/// The text is typed by the application, as in a [`super::super::TextArea`]; it grows with the text until it
/// scrolls. What is over, in and under it are nodes of the page.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ComposerSurface {
    /// The key of the text.
    pub key: NodeKey,
    pub label: ChoiceLabel,
    pub value: String,
    /// The input method's open composition, after the text.
    pub preedit: Option<String>,
    pub placeholder: Option<ChoiceLabel>,
    pub is_first: bool,
    pub active: Option<String>,
    pub comments: Option<ChoiceLabel>,
    /// What the files are called together.
    pub files: Option<ChoiceLabel>,
    /// How the pictures among them get to the model, as a sign and in words.
    pub route: Option<(PictureRoute, ChoiceLabel)>,
    pub places: Places<8>,
}

impl ComposerSurface {
    /// `label` is what the text is called, for a reader.
    pub fn new(key: impl Into<NodeKey>, label: impl Into<ChoiceLabel>, value: impl Into<String>) -> ComposerSurface {
        let key = key.into();
        let places = Places::new(&key);
        ComposerSurface {
            key,
            label: label.into(),
            value: value.into(),
            preedit: None,
            placeholder: None,
            is_first: false,
            active: None,
            comments: None,
            files: None,
            route: None,
            places,
        }
    }

    /// The files that go with the message, over the text: [`super::AttachmentChip`]s and
    /// [`super::AttachedPicture`]s, which `label` names together.
    #[must_use]
    pub fn attachments(mut self, label: impl Into<ChoiceLabel>, files: Vec<Node>) -> ComposerSurface {
        self.files = Some(label.into());
        self.places.put(1, files);
        self
    }

    /// How the pictures among the files get to the model that is chosen, in a line under them.
    #[must_use]
    pub fn route(mut self, route: PictureRoute, words: impl Into<ChoiceLabel>) -> ComposerSurface {
        self.route = Some((route, words.into()));
        self
    }

    /// What was written on lines of the changes, over the text: small [`super::AttachmentChip`]s, which `label`
    /// names together.
    #[must_use]
    pub fn comments(mut self, label: impl Into<ChoiceLabel>, chips: Vec<Node>) -> ComposerSurface {
        self.comments = Some(label.into());
        self.places.put(7, chips);
        self
    }

    with! {
        fn preedit(text: Option<String>) => preedit = text;
        /// Shown while there is no text.
        fn placeholder(words: impl Into<OptionalLabel>) => placeholder = words.into().0;
        /// It is the one of the first page, which has more room for the text.
        fn first() => is_first = true;
        /// The key of the line of its list that Return picks. A reader hears it while the keyboard stays here.
        fn active(key: Option<String>) => active = key;
    }
    places! {
        /// What waits over it: a [`super::QueuedInputsBar`].
        fn queue => 0;
        /// One [`ComposerNotice`] under the text.
        fn notice => 2;
        /// The controls at the left.
        fn tools => 3;
        /// The controls at the right, the [`SendButton`] last.
        fn tools_end => 4;
        /// The [`ComposerTray`] under it.
        fn tray => 5;
        /// The open list of commands or of what can be mentioned.
        fn list => 6;
    }
}

impl Part for ComposerSurface {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Textbox
    }

    fn nodes(&self) -> &[Node] {
        &self.places.0
    }

    fn nodes_mut(&mut self) -> &mut [Node] {
        &mut self.places.0
    }

    fn compose(&mut self, text: &str) {
        self.preedit = Some(text.to_owned());
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.label)));
        tell(Fact::Words(self.placeholder.as_ref()));
        tell(Fact::Words(self.comments.as_ref()));
        tell(Fact::Words(self.files.as_ref()));
        tell(Fact::Words(self.route.as_ref().map(|(_, words)| words)));
    }

    fn width(&self) -> Width {
        Width::Rest
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let key = &*self.key;
        let style = draw.style(TextSize::Body, Weight::Regular);
        let (above, least) = if self.is_first { (16.0, 62.0) } else { (13.0, 48.0) };
        let text = draw.host.text_box(&TextBox {
            key,
            label: &draw.say(&self.label),
            content: &self.value,
            preedit: self.preedit.as_deref(),
            placeholder: &self.placeholder.as_ref().map(|words| draw.say(words)).unwrap_or_default(),
            described: None,
            active: self.active.as_deref(),
            is_selected: draw.selected == Some(key),
            is_editable: true,
            is_enabled: true,
            is_invalid: false,
            is_required: false,
            is_multiline: true,
            submit: None,
            commit: None,
            font: style.lh(style.size * leading::NORMAL),
            ink: palette.text_primary,
            padding: [above, 18.0, 6.0, 18.0],
            least,
        });
        let text = col().key(format!("{key}:room")).w_full().max_h(MOST_TEXT).child(text);
        // It has a key: the line over it comes and goes, and its controls must stay the same ones all the while.
        let bar = row()
            .key(format!("{key}:bar"))
            .w_full()
            .items_center()
            .gap(4.0)
            .min_h(44.0)
            .pt(6.0)
            .pr(8.0)
            .pb(8.0)
            .pl(10.0)
            .children(draw.nodes(self.places.at(3)))
            .child(rest(4.0))
            .children(draw.nodes(self.places.at(4)));

        // The files stand in one line, which scrolls sideways and fades where it goes on.
        let files = self.files.as_ref().filter(|_| !self.places.at(1).is_empty()).map(|label| {
            let line = row().gap(2.0).pt(6.0).pr(8.0).pb(2.0).pl(14.0).children(draw.nodes(self.places.at(1)));
            let files = row().key(format!("{key}:files")).role(Role::List.aria()).label(draw.say(label));
            files.w_full().scroll_x().clip_fade_x_edges(0.0, 40.0).child(line)
        });
        let route = self.route.as_ref().filter(|_| files.is_some()).map(|(route, words)| {
            let ink = palette.text_secondary;
            let words = draw.words(draw.say(words), TextSize::Caption, Weight::Regular, ink);
            let line = row().key(format!("{key}:route")).role(Role::Status.aria()).w_full().items_center().gap(6.0);
            line.pt(4.0).px(14.0).child(route.sign(13.0, ink)).child(words)
        });
        let comments = self.comments.as_ref().filter(|_| !self.places.at(7).is_empty()).map(|label| {
            let above = if files.is_some() { 8.0 } else { 12.0 };
            let line = row().key(format!("{key}:comments")).role(Role::List.aria()).label(draw.say(label));
            line.w_full().flex_wrap().gap(8.0).pt(above).px(14.0).pb(2.0).children(draw.nodes(self.places.at(7)))
        });

        let has_focus = format!("{key}:focus");
        let is_focused = draw.theme.has_keyboard && draw.memory.is_unfolded(&has_focus, false);
        let shadow = if is_focused { draw.theme.shadows.md } else { draw.theme.shadows.sm };
        let line = if is_focused { palette.border_strong } else { palette.border };
        let memory = draw.memory.clone();
        let surface = col()
            .key(box_key(key))
            .role("none")
            .w_full()
            .padding(1.0)
            .radius(radius::X2L)
            .fill(palette.panel_background.color())
            .children(files)
            .children(route)
            .children(comments)
            .child(text.scroll(ScrollSpec::stick_bottom()))
            .children(draw.nodes(self.places.at(2)))
            .child(bar)
            .paint_order(1)
            .on_focus_within_change_any(move |is_in, _| memory.unfold(&has_focus, is_in));
        let surface = draw.measured(&box_key(key), outlined(raised(surface, shadow), line));

        let anchor = |at, left, right| {
            let anchor = el().key(composer_anchor(key, at)).a11y_hidden();
            anchor.pin(Some(left), Some(0.0), Some(right), Some(0.0))
        };
        let composer = col()
            .key(composer_anchor(key, Anchor::Whole))
            .role("none")
            .w_full()
            .child(anchor(Anchor::First, 11.0, 9.0))
            .child(anchor(Anchor::Tools, 45.0, 9.0))
            .child(surface)
            .children(draw.nodes(self.places.at(5)))
            .children(draw.nodes(self.places.at(6)));
        around(key, col().w_full().gap(10.0).children(draw.nodes(self.places.at(0))).child(composer))
    }
}
