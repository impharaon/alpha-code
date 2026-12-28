//! `Button` and `IconButton`.

use rune::{El, TxHandler, row};

use super::draw::{Draw, Mark, outlined, raised, ringed, soft};
use super::keys::caps;
use super::layout::{TextSize, Weight};
use super::{ChoiceLabel, Fact, Gate, Node, NodeKey, Part, Role, UiIntent, Width};
use crate::icons::{IconName, icon};
use crate::theme::{Palette, Swatch};
use crate::tokens::radius;

/// How much weight a button has. A screen has at most one [`ButtonLook::Primary`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ButtonLook {
    /// The one main action, in ink.
    Primary,
    /// Any other action: a line and a light ground.
    #[default]
    Secondary,
    /// Words only, with a ground under the pointer.
    Ghost,
    /// The main action, and it destroys something.
    Danger,
    /// An action beside others that destroys something.
    DangerGhost,
}

/// The heights of controls.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Size {
    /// 24 points: in a compact row.
    Xs,
    /// 28 points: in rows, cards and the feet of dialogs.
    Sm,
    /// 32 points.
    #[default]
    Md,
    /// 36 points.
    Lg,
}

/// A button with words.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Button {
    pub key: NodeKey,
    pub label: ChoiceLabel,
    pub look: ButtonLook,
    pub size: Size,
    pub icon: Option<Mark>,
    pub trailing: Option<IconName>,
    pub is_pill: bool,
    pub is_wide: bool,
    pub is_busy: bool,
    pub press: Option<UiIntent>,
    pub(crate) gate: Gate,
    pub(crate) is_first: bool,
}

impl Button {
    pub fn new(key: impl Into<NodeKey>, label: impl Into<ChoiceLabel>) -> Button {
        Button {
            key: key.into(),
            label: label.into(),
            look: ButtonLook::default(),
            size: Size::default(),
            icon: None,
            trailing: None,
            is_pill: false,
            is_wide: false,
            is_busy: false,
            press: None,
            gate: Gate::default(),
            is_first: false,
        }
    }

    /// The one main action of a screen or a dialog.
    pub fn primary(key: impl Into<NodeKey>, label: impl Into<ChoiceLabel>) -> Button {
        Button::new(key, label).look(ButtonLook::Primary)
    }

    /// Words only, with a ground under the pointer.
    pub fn ghost(key: impl Into<NodeKey>, label: impl Into<ChoiceLabel>) -> Button {
        Button::new(key, label).look(ButtonLook::Ghost)
    }

    /// The main action, and it destroys something.
    pub fn danger(key: impl Into<NodeKey>, label: impl Into<ChoiceLabel>) -> Button {
        Button::new(key, label).look(ButtonLook::Danger)
    }

    with! {
        fn look(look: ButtonLook) => look = look;
        fn size(size: Size) => size = size;
        /// 28 points high: in rows, cards and the feet of dialogs.
        fn sm() => size = Size::Sm;
        /// 24 points high: in a compact row.
        fn xs() => size = Size::Xs;
        /// The icon before the words, or the mark of a product or a vendor.
        fn icon(mark: impl Into<Mark>) => icon = Some(mark.into());
        /// The icon after the words.
        fn trailing(name: IconName) => trailing = Some(name);
        /// Round at both ends.
        fn pill() => is_pill = true;
        /// As wide as the column; beside others it has an equal share of the row.
        fn wide() => is_wide = true;
        /// Its action is going on: a turning ring takes the place of the words, and it cannot be pressed.
        fn busy(is_busy: bool) => is_busy = is_busy;
        /// What a press sends.
        fn press(intent: impl Into<UiIntent>) => press = Some(intent.into());
        /// Has the keyboard when the dialog it is in opens.
        fn first() => is_first = true;
    }
    gated!();

    /// The button as it is drawn, with what a press does.
    pub(crate) fn drawn(&self, draw: &Draw<'_>, press: Option<TxHandler>) -> El {
        let palette = draw.palette();
        let look = self.look.paint(palette);
        let (height, side, gap, corner, size) = match self.size {
            Size::Xs => (24.0, 8.0, 4.0, radius::XS, TextSize::Caption),
            Size::Sm => (28.0, 10.0, 4.0, radius::SM, TextSize::Small),
            Size::Md => (32.0, 12.0, 6.0, radius::SM, TextSize::Label),
            Size::Lg => (36.0, 16.0, 6.0, radius::SM, TextSize::Label),
        };
        let icon_size = if matches!(self.size, Size::Xs | Size::Sm) { 14.0 } else { 16.0 };
        let is_usable = self.gate.is_usable() && !self.is_busy;
        let hovered = |el: El| match look.hover_ink {
            Some(ink) if is_usable => el.group_color(ink.color()),
            _ => el,
        };
        let seen = |el: El| if self.is_busy { el.opacity(0.0) } else { el };
        let part = |name: IconName, size: f32| seen(hovered(icon(name, size, look.ink)));
        let words = draw.say(&self.label);
        let mut button = row()
            .key(&*self.key)
            .role(Role::Button.aria())
            .label(words.clone())
            .focusable(true)
            .items_center()
            .justify_center()
            .gap(gap)
            .px(side)
            .py(draw.inset(height, size))
            .radius(if self.is_pill { radius::FULL } else { corner })
            .max_w_full()
            .hover_group_pointer()
            .children(self.icon.as_ref().map(|mark| match mark {
                Mark::Icon(name) => part(*name, icon_size),
                mark => seen(draw.mark(mark, 16.0, look.ink)),
            }))
            .child(seen(hovered(draw.label(words, size, Weight::Medium, look.ink))))
            .children(self.trailing.map(|name| part(name, 14.0)));
        if let Some(fill) = look.fill {
            button = button.fill(fill.color());
        }
        if self.look == ButtonLook::Secondary {
            button = outlined(raised(button, draw.theme.shadows.xs), palette.border);
        }
        if self.is_busy {
            let over = row().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).items_center().justify_center();
            button = button.busy(true).child(over.a11y_hidden().child(draw.half_ring(look.ink)));
        } else if !is_usable {
            button = button.opacity(0.45);
        }
        if self.is_first {
            button = button.autofocus();
        }
        if self.is_wide {
            button = button.w_full().shrink();
        }
        button = ringed(button, palette);
        match (is_usable, press) {
            (true, Some(press)) => {
                let button = soft(button).press_on_return().on_press(press);
                match look.hover {
                    Some(fill) => button.hover_fill(fill.color()),
                    None => button,
                }
            }
            (true, None) => button,
            (false, _) => button.aria_disabled(true),
        }
    }
}

/// The colours of a [`ButtonLook`].
struct Paint {
    fill: Option<Swatch>,
    ink: Swatch,
    /// Under the pointer.
    hover: Option<Swatch>,
    hover_ink: Option<Swatch>,
}

impl ButtonLook {
    fn paint(self, palette: &Palette) -> Paint {
        let paint = |fill, ink, hover| Paint { fill, ink, hover, hover_ink: None };
        match self {
            Self::Primary => paint(Some(palette.primary), palette.on_primary, Some(palette.primary_hover)),
            Self::Secondary => {
                paint(Some(palette.panel_background), palette.text_primary, Some(palette.muted_background))
            }
            Self::Ghost => Paint {
                hover_ink: Some(palette.text_primary),
                ..paint(None, palette.text_secondary, Some(palette.overlay_hover))
            },
            Self::Danger => paint(Some(palette.danger_solid), palette.on_solid, None),
            Self::DangerGhost => paint(None, palette.danger.on_surface, Some(palette.danger.surface)),
        }
    }
}

impl Part for Button {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Button
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.label)));
        self.gate.facts(tell);
        tell(Fact::Sends(self.press));
    }

    fn width(&self) -> Width {
        if self.is_wide { Width::Full } else { Width::Own }
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let press = self.press.map(|intent| draw.press(intent));
        draw.gated(&self.key, &self.gate, self.drawn(draw, press))
    }
}

/// A button that is an icon. Its name is its tooltip.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct IconButton {
    pub key: NodeKey,
    pub icon: IconName,
    pub label: ChoiceLabel,
    pub is_small: bool,
    pub icon_size: Option<u16>,
    pub is_bordered: bool,
    /// Whether what it switches is on; a button that switches nothing has none.
    pub is_on: Option<bool>,
    pub is_busy: bool,
    pub keys: Option<String>,
    pub press: Option<UiIntent>,
    /// The popup a press closes.
    pub closes: Option<NodeKey>,
    pub(crate) gate: Gate,
}

impl IconButton {
    pub fn new(key: impl Into<NodeKey>, icon: IconName, label: impl Into<ChoiceLabel>) -> IconButton {
        IconButton {
            key: key.into(),
            icon,
            label: label.into(),
            is_small: false,
            icon_size: None,
            is_bordered: false,
            is_on: None,
            is_busy: false,
            keys: None,
            press: None,
            closes: None,
            gate: Gate::default(),
        }
    }

    with! {
        /// 24 points square instead of 28.
        fn sm() => is_small = true;
        /// The icon in another size than 16 points, or 14 in a small button.
        fn icon_size(points: u16) => icon_size = Some(points);
        /// With a line around it.
        fn bordered() => is_bordered = true;
        /// It switches something: whether that is on now.
        fn on(is_on: bool) => is_on = Some(is_on);
        /// Its action is going on: the icon turns, and it cannot be pressed.
        fn busy(is_busy: bool) => is_busy = is_busy;
        /// The shortcut that does the same (`"Mod+Shift+K"`), in the tooltip.
        fn keys(combo: impl Into<String>) => keys = Some(combo.into());
        /// What a press sends.
        fn press(intent: impl Into<UiIntent>) => press = Some(intent.into());
        /// A press leads away from the popup of the control `key`, which it is in, and closes that.
        fn closes(key: impl Into<NodeKey>) => closes = Some(key.into());
    }
    gated!();

    /// The button as it is drawn, with what a press does.
    pub(crate) fn drawn(&self, draw: &Draw<'_>, press: Option<TxHandler>) -> El {
        let palette = draw.palette();
        let (side, size) = if self.is_small { (24.0, 14.0) } else { (28.0, 16.0) };
        let size = self.icon_size.map_or(size, f32::from);
        let is_usable = self.gate.is_usable() && !self.is_busy;
        let is_on = self.is_on == Some(true);
        let ink = if is_on { palette.text_primary } else { palette.text_secondary };
        let name = draw.say(&self.label);
        let shown = if self.is_busy {
            draw.loader(size, ink)
        } else if is_usable {
            icon(self.icon, size, ink).group_color(palette.text_primary.color())
        } else {
            icon(self.icon, size, ink)
        };
        let mut button = row()
            .key(&*self.key)
            .role(Role::Button.aria())
            .label(name.clone())
            .help(name)
            .focusable(true)
            .size(side, side)
            .items_center()
            .justify_center()
            .radius(radius::SM)
            .hover_group_pointer()
            .child(shown);
        if let Some(keys) = &self.keys {
            button = button.help_keys(caps(keys)).shortcut_hint(caps(keys).concat());
        }
        if let Some(is_on) = self.is_on {
            button = button.checked(is_on);
        }
        if is_on {
            button = button.fill(palette.overlay_active.color());
        }
        if self.is_bordered {
            button = outlined(button, palette.border);
        }
        if self.is_busy {
            button = button.busy(true);
        } else if !is_usable {
            button = button.opacity(0.4);
        }
        button = ringed(button, palette);
        match (is_usable, press) {
            (true, Some(press)) => {
                let hover = if is_on { palette.overlay_active } else { palette.overlay_hover };
                soft(button).press_on_return().hover_fill(hover.color()).on_press(press)
            }
            (true, None) => button,
            (false, _) => button.aria_disabled(true),
        }
    }
}

impl Part for IconButton {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Button
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.label)));
        self.gate.facts(tell);
        tell(Fact::Sends(self.press));
    }

    fn width(&self) -> Width {
        Width::Own
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let press = self.press.map(|intent| match &self.closes {
            Some(popup) => draw.closing(popup).press(intent),
            None => draw.press(intent),
        });
        draw.gated(&self.key, &self.gate, self.drawn(draw, press))
    }
}

/// Anything that is pressed as one: nodes of the page inside one button, such as the picture and the name
/// of an account. Nothing inside it is pressed by itself.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Pressable {
    pub key: NodeKey,
    pub label: ChoiceLabel,
    pub children: Vec<Node>,
    pub corner: u16,
    /// Points inside it: top, right, bottom, left.
    pub padding: [u16; 4],
    pub is_wide: bool,
    pub is_on: Option<bool>,
    pub press: Option<UiIntent>,
    pub(crate) gate: Gate,
}

impl Pressable {
    /// `label` is what it is called, for a reader.
    pub fn new(key: impl Into<NodeKey>, label: impl Into<ChoiceLabel>, children: Vec<Node>) -> Pressable {
        Pressable {
            key: key.into(),
            label: label.into(),
            children,
            corner: 6,
            padding: [4, 8, 4, 8],
            is_wide: false,
            is_on: None,
            press: None,
            gate: Gate::default(),
        }
    }

    with! {
        /// How round its corners are: 6 points unless given.
        fn corner(points: u16) => corner = points;
        /// Points inside it, top, right, bottom and left: `[4, 8, 4, 8]` unless given.
        fn padding(points: [u16; 4]) => padding = points;
        /// As wide as the column.
        fn wide() => is_wide = true;
        /// It switches something, or is one of several: whether it is on now.
        fn on(is_on: bool) => is_on = Some(is_on);
        /// What a press sends.
        fn press(intent: impl Into<UiIntent>) => press = Some(intent.into());
    }
    gated!();

    /// The control as it is drawn, with what a press does.
    pub(crate) fn drawn(&self, draw: &Draw<'_>, press: Option<TxHandler>) -> El {
        let palette = draw.palette();
        let [top, right, bottom, left] = self.padding.map(f32::from);
        let inside = row().items_center().gap(8.0).shrink().a11y_hidden();
        let inside = if self.is_wide { inside.grow(1.0) } else { inside };
        let mut control = row()
            .key(&*self.key)
            .role(Role::Button.aria())
            .label(draw.say(&self.label))
            .focusable(true)
            .items_center()
            .pt(top)
            .pr(right)
            .pb(bottom)
            .pl(left)
            .radius(f32::from(self.corner))
            .max_w_full()
            .child(inside.children(draw.nodes(&self.children)));
        if let Some(is_on) = self.is_on {
            control = control.checked(is_on);
        }
        if self.is_on == Some(true) {
            control = control.fill(palette.overlay_selected.color());
        }
        let control = ringed(control, palette);
        match (self.gate.is_usable(), press) {
            (true, Some(press)) => {
                soft(control).hover_fill(palette.overlay_hover.color()).press_on_return().on_press(press)
            }
            (true, None) => control,
            (false, _) => control.opacity(0.45).aria_disabled(true),
        }
    }
}

impl Part for Pressable {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Button
    }

    fn nodes(&self) -> &[Node] {
        &self.children
    }

    fn nodes_mut(&mut self) -> &mut [Node] {
        &mut self.children
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.label)));
        self.gate.facts(tell);
        tell(Fact::Sends(self.press));
    }

    fn width(&self) -> Width {
        if self.is_wide { Width::Full } else { Width::Own }
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let press = self.press.map(|intent| draw.press(intent));
        draw.gated(&self.key, &self.gate, self.drawn(draw, press))
    }
}
