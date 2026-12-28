//! What takes the window until it is answered: `Dialog`, `PictureDialog`, `AlertDialog`, `ConsentDialog` and
//! `Sheet`.
//!
//! One that is in the tree of the page is open, wherever in it it stands. The keyboard stays in it, starting
//! at the first text field, else at the first button, and goes back to where it was when it closes.

use rune::{El, ScrollSpec, SurfaceFit, Transition, col, el, row};

use super::draw::{Draw, Picture, over_window, popup_surface, raised};
use super::layout::{TextSize, Weight};
use super::{
    Button, ButtonLook, ChoiceLabel, Fact, IconButton, Node, NodeKey, OptionalLabel, Part, Places, Risk, RiskTag, Role,
    UiIntent, Width,
};
use crate::i18n::Message;
use crate::icons::{IconName, icon};
use crate::render::raster_pixels;
use crate::theme::Swatch;
use crate::tokens::radius;

/// How wide a dialog is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DialogSize {
    /// 400 points.
    Small,
    /// 440 points.
    #[default]
    Medium,
    /// 640 points.
    Large,
}

impl DialogSize {
    const fn points(self) -> f32 {
        match self {
            Self::Small => 400.0,
            Self::Medium => 440.0,
            Self::Large => 640.0,
        }
    }
}

/// How a panel over the window stands there and goes away.
pub(super) struct Over<'a> {
    pub key: &'a str,
    pub role: Role,
    pub name: String,
    pub described: Option<String>,
    /// What Escape sends. Without it only its own buttons close it.
    pub close: Option<UiIntent>,
    /// A press outside sends that too.
    pub closes_outside: bool,
}

impl Over<'_> {
    /// `panel` in `room`, which fills the window, over everything else. The element itself takes no room in
    /// the page.
    pub(super) fn mount(self, draw: &Draw<'_>, panel: El, room: El) -> El {
        let scrim = el().fill(draw.palette().scrim.color()).transition(Transition::none());
        // The window hears of nothing that is pasted while a dialog is over it.
        let panel = match draw.memory.paste() {
            Some(handler) => panel.on_paste_content_handler(handler),
            None => panel,
        };
        let mut dialog = rune_headless::Dialog::new(self.key)
            .open(true)
            .content_key(self.key)
            .role(self.role.aria())
            .label(self.name)
            .click_outside(self.closes_outside)
            .scrim(scrim)
            .layer_box(room.transition(Transition::none()))
            .content(panel);
        if let Some(described) = self.described {
            dialog = dialog.description(described);
        }
        if let Some(close) = self.close {
            dialog = dialog.on_close_handler(draw.press(close));
        }
        let mut layer = Vec::new();
        dialog.build(&mut layer);
        over_window(self.key, layer)
    }
}

/// A line at one side of a part of a panel.
fn lined(part: El, sides: [f32; 4], line: Swatch) -> El {
    part.border_sides(sides, line.color())
}

/// Points between what is in a dialog.
const BODY_GAP: f32 = 12.0;

/// Points at both sides of what is in a dialog.
const BODY_SIDE: f32 = 20.0;

/// The body of a dialog, which scrolls where the window is not high enough.
fn scrolled(body: Vec<El>) -> El {
    let body = col().w_full().gap(BODY_GAP).pt(12.0).pb(20.0).px(BODY_SIDE).children(body);
    col().w_full().min_h(0.0).shrink().scroll(ScrollSpec::default()).child(body)
}

/// The panel of a dialog from its head, its body and its foot, in the middle of the window.
fn boxed(draw: &Draw<'_>, over: Over<'_>, size: DialogSize, head: El, body: El, foot: Option<El>) -> El {
    let palette = draw.palette();
    let head = head.items_start().gap(12.0).pt(20.0).px(BODY_SIDE);
    let foot = foot.map(|foot| {
        let foot = foot.items_center().justify_end().gap(8.0).px(20.0).py(12.0).flex_wrap();
        let foot = foot.fill(palette.subtle_background.color()).corners([0.0, 0.0, radius::LG, radius::LG]);
        lined(foot, [1.0, 0.0, 0.0, 0.0], palette.border_faint)
    });
    let panel = popup_surface(col(), draw.theme)
        .w(size.points())
        .max_w_full()
        .max_h_full()
        .child(rune_headless::dialog_focus_shield())
        .child(head)
        .child(body)
        .children(foot);
    over.mount(draw, panel, col().center().padding(24.0))
}

/// The paragraph under the title. As in the released client it keeps the height of its letters above and
/// under it, which what follows it stands in.
fn paragraph(draw: &Draw<'_>, words: String, is_last: bool) -> El {
    let around = draw.style(TextSize::Label, Weight::Regular).size;
    let words = draw.words(words, TextSize::Label, Weight::Regular, draw.palette().text_secondary);
    words.mt(around).mb(if is_last { around } else { around - BODY_GAP })
}

/// The button that closes a panel.
fn close_button(draw: &Draw<'_>, key: &str, close: Option<UiIntent>, is_small: bool) -> El {
    let button = IconButton::new(format!("{key}:close"), IconName::X, Message::CommonClose).enabled(close.is_some());
    let button = if is_small { button.sm() } else { button };
    button.drawn(draw, close.map(|close| draw.press(close)))
}

/// Something to fill in or to read over the page.
///
/// Its foot has the buttons at the right: `Button::ghost` to leave, `Button::primary` for the one action.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Dialog {
    pub key: NodeKey,
    pub title: ChoiceLabel,
    pub description: Option<ChoiceLabel>,
    pub size: DialogSize,
    pub close: Option<UiIntent>,
    pub places: Places<3>,
}

impl Dialog {
    pub fn new(key: impl Into<NodeKey>, title: impl Into<ChoiceLabel>) -> Dialog {
        let key = key.into();
        let places = Places::new(&key);
        Dialog { key, title: title.into(), description: None, size: DialogSize::default(), close: None, places }
    }

    with! {
        /// A paragraph under the title.
        fn description(words: impl Into<OptionalLabel>) => description = words.into().0;
        fn size(size: DialogSize) => size = size;
        /// What the cross, Escape and a press outside send. Without it they do nothing: something is going on
        /// that has to end first.
        fn close(intent: impl Into<UiIntent>) => close = Some(intent.into());
    }
    places! {
        /// What is in it, one under another.
        fn children => 0;
        /// The buttons of the foot, from left to right.
        fn footer => 1;
        /// What stands at the left of the foot.
        fn footer_start => 2;
    }
}

impl Part for Dialog {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Dialog
    }

    fn nodes(&self) -> &[Node] {
        &self.places.0
    }

    fn nodes_mut(&mut self) -> &mut [Node] {
        &mut self.places.0
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.title)));
        tell(Fact::Words(self.description.as_ref()));
        tell(Fact::Sends(self.close));
    }

    fn width(&self) -> Width {
        Width::Own
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let described = self.description.as_ref().map(|words| draw.say(words));
        let over = Over {
            key: &self.key,
            role: Role::Dialog,
            name: draw.say(&self.title),
            described: described.clone(),
            close: self.close,
            closes_outside: true,
        };
        let head = row()
            .child(draw.heading(&self.title, TextSize::Title, 3).grow(1.0))
            .child(close_button(draw, &self.key, self.close, true));
        let paragraph = described.map(|words| paragraph(draw, words, self.places.at(0).is_empty()));
        let mut body: Vec<El> = paragraph.into_iter().collect();
        body.extend(draw.in_column(self.places.at(0)));
        let (buttons, start) = (self.places.at(1), self.places.at(2));
        let foot = (!buttons.is_empty() || !start.is_empty()).then(|| {
            let start = row().items_center().gap(8.0).grow(1.0).shrink().children(draw.nodes(start));
            row().child(start).children(draw.nodes(buttons))
        });
        boxed(draw, over, self.size, head, scrolled(body), foot)
    }
}

/// A picture over the page: whole, as large as it is and the window lets it be, with a line about it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct PictureDialog {
    pub key: NodeKey,
    /// The name of its file.
    pub title: ChoiceLabel,
    /// Pixels for it. They may be fewer than it has, and more may come while it is open.
    pub picture: Picture,
    /// How wide and high it is: it is not shown larger.
    pub size: (u32, u32),
    pub caption: String,
    pub close: Option<UiIntent>,
}

impl PictureDialog {
    /// `size` is how wide and high the picture itself is.
    pub fn new(
        key: impl Into<NodeKey>,
        title: impl Into<ChoiceLabel>,
        picture: Picture,
        size: (u32, u32),
    ) -> PictureDialog {
        PictureDialog { key: key.into(), title: title.into(), picture, size, caption: String::new(), close: None }
    }

    with! {
        /// How large it is, under it.
        fn caption(words: impl Into<String>) => caption = words.into();
        /// What the cross, Escape and a press outside send.
        fn close(intent: impl Into<UiIntent>) => close = Some(intent.into());
    }
}

impl Part for PictureDialog {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Dialog
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.title)));
        tell(Fact::Sends(self.close));
    }

    fn width(&self) -> Width {
        Width::Own
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let title = draw.say(&self.title);
        let over = Over {
            key: &self.key,
            role: Role::Dialog,
            name: title.clone(),
            described: Some(self.caption.clone()).filter(|caption| !caption.is_empty()),
            close: self.close,
            closes_outside: true,
        };
        let head = row()
            .child(draw.heading(&self.title, TextSize::Title, 3).grow(1.0))
            .child(close_button(draw, &self.key, self.close, true));
        let (width, height) = (self.size.0.max(1) as f32, self.size.1.max(1) as f32);
        // The panel has a line of one point at each side.
        let widest = width.min(DialogSize::Large.points() - 2.0 * BODY_SIDE - 2.0);
        let pixels = raster_pixels(self.picture.width, self.picture.height, &self.picture.rgba);
        let picture = el().role(Role::Img.aria()).label(title).radius(radius::MD);
        let picture = picture.aspect_fit(width / height).max_w(widest).max_h(widest * height / width);
        let picture = picture.pixels_fit(&pixels, SurfaceFit::Fill);
        let caption = (!self.caption.is_empty()).then(|| {
            let words = draw.line(self.caption.clone(), TextSize::Caption, Weight::Regular, palette.text_muted);
            words.font_features([(*b"tnum", 1)]).shrink_by(0.0)
        });
        // It does not scroll: a picture that is seen whole is made smaller instead.
        let body = col().w_full().min_h(0.0).shrink().items_center().gap(8.0).pt(12.0).pb(20.0).px(BODY_SIDE);
        boxed(draw, over, DialogSize::Large, head, body.child(picture).children(caption), None)
    }
}

/// A question before something that cannot be undone.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct AlertDialog {
    pub key: NodeKey,
    pub title: ChoiceLabel,
    pub description: ChoiceLabel,
    /// The words of the button that does it, and what it sends.
    pub confirm: Option<(ChoiceLabel, UiIntent)>,
    pub cancel_label: ChoiceLabel,
    pub cancel: Option<UiIntent>,
    pub is_danger: bool,
    pub is_busy: bool,
    pub is_asked: bool,
    pub error: Option<ChoiceLabel>,
}

impl AlertDialog {
    /// `description` says what will be gone.
    pub fn new(
        key: impl Into<NodeKey>,
        title: impl Into<ChoiceLabel>,
        description: impl Into<ChoiceLabel>,
    ) -> AlertDialog {
        AlertDialog {
            key: key.into(),
            title: title.into(),
            description: description.into(),
            confirm: None,
            cancel_label: Message::CommonCancel.into(),
            cancel: None,
            is_danger: false,
            is_busy: false,
            is_asked: false,
            error: None,
        }
    }

    /// The button that does it, and what it sends.
    #[must_use]
    pub fn confirm(mut self, label: impl Into<ChoiceLabel>, intent: impl Into<UiIntent>) -> AlertDialog {
        self.confirm = Some((label.into(), intent.into()));
        self
    }

    with! {
        /// What the button to leave, Escape and a press outside send.
        fn cancel(intent: impl Into<UiIntent>) => cancel = Some(intent.into());
        /// The words of the button to leave, if not 「取消」.
        fn cancel_label(words: impl Into<ChoiceLabel>) => cancel_label = words.into();
        /// It destroys something: the button that does it is red.
        fn danger() => is_danger = true;
        /// It is being done: the button turns.
        fn busy(is_busy: bool) => is_busy = is_busy;
        /// It is in the page all the time. It opens when a [`super::ChoiceRow`] that asks for it is pressed,
        /// and closes with the answer.
        fn asked() => is_asked = true;
        /// Why it could not be done. The dialog stays open.
        fn error(words: impl Into<OptionalLabel>) => error = words.into().0;
    }
}

impl Part for AlertDialog {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::AlertDialog
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        let words = [&self.title, &self.description, &self.cancel_label];
        words.into_iter().for_each(|words| tell(Fact::Words(Some(words))));
        tell(Fact::Words(self.error.as_ref()));
        if let Some((label, intent)) = &self.confirm {
            tell(Fact::Words(Some(label)));
            tell(Fact::Sends(Some(*intent)));
        }
        tell(Fact::Sends(self.cancel));
    }

    fn width(&self) -> Width {
        Width::Own
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        match (self.is_asked, draw.memory.is_open(&self.key)) {
            (false, _) => self.drawn(draw),
            (true, false) => over_window(&self.key, []),
            (true, true) => draw.forgets(&self.key, self.drawn(&draw.closing(&self.key))),
        }
    }
}

impl AlertDialog {
    fn drawn(&self, draw: &Draw<'_>) -> El {
        let described = draw.say(&self.description);
        let over = Over {
            key: &self.key,
            role: Role::AlertDialog,
            name: draw.say(&self.title),
            described: Some(described.clone()),
            close: self.cancel,
            closes_outside: true,
        };
        let head = row().child(draw.heading(&self.title, TextSize::Title, 3).grow(1.0));
        let words = paragraph(draw, described, self.error.is_none());
        let body = std::iter::once(words).chain(self.error.as_ref().map(|error| draw.failure(error))).collect();
        let look = if self.is_danger { ButtonLook::Danger } else { ButtonLook::Primary };
        let cancel = Button::ghost(format!("{}:cancel", self.key), self.cancel_label.clone()).first();
        let cancel = cancel.drawn(draw, self.cancel.map(|intent| draw.press(intent)));
        let confirm = self.confirm.as_ref().map(|(label, intent)| {
            let button = Button::new(format!("{}:confirm", self.key), label.clone()).look(look).busy(self.is_busy);
            button.drawn(draw, Some(draw.press(*intent)))
        });
        boxed(draw, over, DialogSize::Medium, head, scrolled(body), Some(row().child(cancel).children(confirm)))
    }
}

/// One thing that is asked for, and how much is at stake.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ConsentItem {
    pub label: ChoiceLabel,
    pub icon: Option<IconName>,
    pub risk: Option<Risk>,
}

impl ConsentItem {
    pub fn new(label: impl Into<ChoiceLabel>) -> ConsentItem {
        ConsentItem { label: label.into(), icon: None, risk: None }
    }

    with! {
        fn icon(name: IconName) => icon = Some(name);
        fn risk(risk: impl Into<Risk>) => risk = Some(risk.into());
    }
}

/// What someone else wants to be allowed, thing by thing. It is answered with one of its two buttons: a press
/// outside does nothing, and Escape is 「不允许」.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ConsentDialog {
    pub key: NodeKey,
    pub title: ChoiceLabel,
    pub description: Option<ChoiceLabel>,
    pub items: Vec<ConsentItem>,
    pub allow_label: ChoiceLabel,
    pub deny_label: ChoiceLabel,
    pub allow: Option<UiIntent>,
    pub deny: Option<UiIntent>,
    pub is_busy: bool,
    pub error: Option<ChoiceLabel>,
    pub places: Places<1>,
}

impl ConsentDialog {
    pub fn new(key: impl Into<NodeKey>, title: impl Into<ChoiceLabel>, items: Vec<ConsentItem>) -> ConsentDialog {
        let key = key.into();
        let places = Places::new(&key);
        ConsentDialog {
            key,
            title: title.into(),
            description: None,
            items,
            allow_label: Message::CommonAllow.into(),
            deny_label: Message::CommonDecline.into(),
            allow: None,
            deny: None,
            is_busy: false,
            error: None,
            places,
        }
    }

    with! {
        fn description(words: impl Into<OptionalLabel>) => description = words.into().0;
        fn allow(intent: impl Into<UiIntent>) => allow = Some(intent.into());
        /// What 「不允许」 and Escape send.
        fn deny(intent: impl Into<UiIntent>) => deny = Some(intent.into());
        fn allow_label(words: impl Into<ChoiceLabel>) => allow_label = words.into();
        fn deny_label(words: impl Into<ChoiceLabel>) => deny_label = words.into();
        /// The answer is on its way: neither button nor Escape does anything.
        fn busy(is_busy: bool) => is_busy = is_busy;
        fn error(words: impl Into<OptionalLabel>) => error = words.into().0;
    }
    places! {
        /// The picture before the title, of the one who asks.
        fn lead => 0;
    }
}

impl Part for ConsentDialog {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::AlertDialog
    }

    fn nodes(&self) -> &[Node] {
        &self.places.0
    }

    fn nodes_mut(&mut self) -> &mut [Node] {
        &mut self.places.0
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        let words = [&self.title, &self.allow_label, &self.deny_label];
        words.into_iter().for_each(|words| tell(Fact::Words(Some(words))));
        self.items.iter().for_each(|item| tell(Fact::Words(Some(&item.label))));
        tell(Fact::Words(self.description.as_ref()));
        tell(Fact::Words(self.error.as_ref()));
        tell(Fact::Sends(self.allow));
        tell(Fact::Sends(self.deny));
    }

    fn width(&self) -> Width {
        Width::Own
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let described = self.description.as_ref().map(|words| draw.say(words));
        let over = Over {
            key: &self.key,
            role: Role::AlertDialog,
            name: draw.say(&self.title),
            described: described.clone(),
            close: self.deny.filter(|_| !self.is_busy),
            closes_outside: false,
        };
        let head = row()
            .children(draw.nodes(self.places.at(0)))
            .child(draw.heading(&self.title, TextSize::Title, 3).grow(1.0));
        let items = self.items.iter().enumerate().map(|(index, item)| {
            let words = draw.words(draw.say(&item.label), TextSize::Label, Weight::Regular, palette.text_primary);
            let risk = item.risk.map(|risk| RiskTag::new(format!("{}:risk{index}", self.key), risk).draw(draw));
            row()
                .role(Role::ListItem.aria())
                .items_center()
                .gap(8.0)
                .children(item.icon.map(|name| icon(name, 14.0, palette.text_muted)))
                .child(words.grow(1.0))
                .children(risk)
        });
        let list = col().role(Role::List.aria()).gap(8.0).children(items);
        let paragraph =
            described.map(|words| draw.words(words, TextSize::Label, Weight::Regular, palette.text_secondary));
        let mut body: Vec<El> = paragraph.into_iter().collect();
        body.push(list);
        body.extend(self.error.as_ref().map(|error| draw.failure(error)));
        let deny = Button::new(format!("{}:deny", self.key), self.deny_label.clone()).sm().enabled(!self.is_busy);
        let allow = Button::primary(format!("{}:allow", self.key), self.allow_label.clone()).sm().busy(self.is_busy);
        let deny = deny.first().drawn(draw, self.deny.map(|intent| draw.press(intent)));
        let allow = allow.drawn(draw, self.allow.map(|intent| draw.press(intent)));
        boxed(draw, over, DialogSize::Medium, head, scrolled(body), Some(row().child(deny).child(allow)))
    }
}

/// The details of something, from the right edge of the window. Escape and a press outside close it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Sheet {
    pub key: NodeKey,
    pub title: ChoiceLabel,
    pub close: Option<UiIntent>,
    pub is_at_left: bool,
    pub places: Places<2>,
}

impl Sheet {
    pub fn new(key: impl Into<NodeKey>, title: impl Into<ChoiceLabel>) -> Sheet {
        let key = key.into();
        let places = Places::new(&key);
        Sheet { key, title: title.into(), close: None, is_at_left: false, places }
    }

    with! {
        /// What the cross, Escape and a press outside send.
        fn close(intent: impl Into<UiIntent>) => close = Some(intent.into());
        /// It stands at the left edge.
        fn at_left() => is_at_left = true;
    }
    places! {
        /// What is in it, one under another; it scrolls.
        fn children => 0;
        /// The buttons under it, at the right.
        fn footer => 1;
    }
}

impl Part for Sheet {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Dialog
    }

    fn nodes(&self) -> &[Node] {
        &self.places.0
    }

    fn nodes_mut(&mut self) -> &mut [Node] {
        &mut self.places.0
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.title)));
        tell(Fact::Sends(self.close));
    }

    fn width(&self) -> Width {
        Width::Own
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let over = Over {
            key: &self.key,
            role: Role::Dialog,
            name: draw.say(&self.title),
            described: None,
            close: self.close,
            closes_outside: true,
        };
        let head = row()
            .items_center()
            .gap(8.0)
            .min_h(52.0)
            .pl(20.0)
            .pr(12.0)
            .child(draw.heading(&self.title, TextSize::Title, 3).grow(1.0))
            .child(close_button(draw, &self.key, self.close, false));
        let body = col().w_full().gap(12.0).px(20.0).py(16.0).children(draw.in_column(self.places.at(0)));
        let body = col().w_full().grow(1.0).min_h(0.0).shrink().scroll(ScrollSpec::default()).child(body);
        let buttons = self.places.at(1);
        let foot = (!buttons.is_empty()).then(|| {
            let foot = row().items_center().justify_end().gap(8.0).px(20.0).py(12.0).flex_wrap();
            lined(foot.children(draw.nodes(buttons)), [1.0, 0.0, 0.0, 0.0], palette.border_faint)
        });
        let line = if self.is_at_left { [0.0, 1.0, 0.0, 0.0] } else { [0.0, 0.0, 0.0, 1.0] };
        let panel = raised(col().fill(palette.raised_background.color()), draw.theme.shadows.overlay)
            .w(400.0)
            .max_w_full()
            .h_full()
            .instant_changes()
            .child(rune_headless::dialog_focus_shield())
            .child(lined(head, [0.0, 0.0, 1.0, 0.0], palette.border_faint))
            .child(body)
            .children(foot);
        let room = if self.is_at_left { row().justify_start() } else { row().justify_end() };
        over.mount(draw, lined(panel, line, palette.border), room.items_stretch())
    }
}
