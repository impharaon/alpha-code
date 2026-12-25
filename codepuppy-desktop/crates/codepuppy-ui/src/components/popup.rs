//! What hangs over the page beside a control: `Popover`, and the place, the trigger and the ground that
//! selects and menus share with it. A tooltip is Rune's own, in the look [`crate::DesktopTheme::dress`]
//! gives it.

use rune::{El, HasPopup, ScrollSpec, TxHandler, col, row};
use rune_headless::{Dismiss, FloatingPlacement, Placement};

use super::draw::{Draw, OVERLAYS, popup_surface};
use super::keys::caps;
use super::layout::{TextSize, Weight};
use super::{
    Button, ChoiceLabel, ComposerChip, Fact, FilterChip, Gate, IconButton, Node, NodeKey, OptionalLabel, Part,
    Pressable, Role, UiIntent, Width,
};
use crate::render::width_of;

/// Where a popup stands beside its control. One that has no room there goes to the other side.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Place {
    Top,
    Bottom,
    Left,
    Right,
    /// Under it, from its left edge.
    BottomStart,
    /// Under it, up to its right edge.
    BottomEnd,
    TopStart,
    TopEnd,
    /// To its right, up to its lower edge.
    RightEnd,
}

impl Place {
    const fn placement(self) -> Placement {
        match self {
            Self::Top => Placement::Top,
            Self::Bottom => Placement::Bottom,
            Self::Left => Placement::Left,
            Self::Right => Placement::Right,
            Self::BottomStart => Placement::BottomStart,
            Self::BottomEnd => Placement::BottomEnd,
            Self::TopStart => Placement::TopStart,
            Self::TopEnd => Placement::TopEnd,
            Self::RightEnd => Placement::RightEnd,
        }
    }
}

/// The key of the popup of the control `key`.
pub fn popup_key(key: &str) -> String {
    format!("{key}:popup")
}

/// A popup beside its control.
pub(crate) struct Hung {
    pub place: Place,
    /// Points between the control and the popup.
    pub gap: f32,
    /// Where in the window it was opened, if not beside the control.
    pub at: Option<[f32; 2]>,
    /// Nothing but the popup takes the pointer and the keyboard while it is open: a list, a menu.
    pub is_modal: bool,
    /// The key of what it stands at, if not the control. It never goes to the other side of that.
    pub anchor: Option<String>,
}

impl Hung {
    pub const fn beside(place: Place, gap: f32) -> Hung {
        Hung { place, gap, at: None, is_modal: true, anchor: None }
    }

    /// A panel or a list over what is keyed `anchor`, or under it. The page goes on around it.
    pub fn over(anchor: String, place: Place) -> Hung {
        Hung { is_modal: false, anchor: Some(anchor), ..Hung::beside(place, 6.0) }
    }

    /// `surface`, the popup of the control `key`, at its place in the window.
    pub fn placed(&self, surface: El, key: &str) -> El {
        let placement = FloatingPlacement::new(self.place.placement()).gap(self.gap);
        match (&self.anchor, self.at) {
            (Some(anchor), _) => placement.flip(false).apply(surface, anchor),
            (None, Some([x, y])) => placement.scope(key).apply_rect(surface, [x, y, 0.0, 0.0]),
            (None, None) => placement.apply(surface, key),
        }
    }

    /// `control`, keyed `key`, with the popup `surface` beside it. A press outside, the wheel outside and
    /// Escape do `close`; the keyboard then is on the control again.
    pub fn hang(self, control: El, key: &str, surface: El, close: TxHandler) -> El {
        let scrim = format!("{key}:scrim");
        let dismiss =
            if self.is_modal { Dismiss::modal_handler(scrim, close) } else { Dismiss::non_modal_handler(scrim, close) };
        let mut layer = Vec::new();
        let surface = surface.key(popup_key(key)).focus_return(key);
        let surface = dismiss.modal_wheel_outside(true).mount_anchored(surface, key, &mut layer);
        layer.push(self.placed(surface, key));
        layer.into_iter().fold(control, |control, el| control.portal(OVERLAYS, el))
    }
}

/// The part of a popup that scrolls when there is not enough room for it.
pub(crate) fn popup_body() -> El {
    col().w_full().min_h(0.0).shrink().scroll(ScrollSpec::default())
}

impl Draw<'_> {
    /// Closes the popup of the control `key`.
    pub fn closer(&self, key: &str) -> TxHandler {
        let (memory, key) = (self.memory.clone(), key.to_owned());
        TxHandler::any(move |_| memory.close(&key))
    }

    /// Opens the popup of the control `key` and tells the page, if it wants to know.
    pub fn opener(&self, key: &str, tells: Option<UiIntent>) -> TxHandler {
        let (memory, key) = (self.memory.clone(), key.to_owned());
        let send = std::rc::Rc::clone(&self.send);
        TxHandler::from_erased(move |state, _| {
            memory.open(&key, None);
            if let Some(intent) = tells {
                send(state, intent);
            }
        })
    }

    /// `surface` is the popup of `key`: one whose control leaves the page is not open any more.
    pub fn forgets(&self, key: &str, surface: El) -> El {
        let (memory, key) = (self.memory.clone(), key.to_owned());
        surface.on_unmount_any(move |_| memory.close(&key))
    }
}

macro_rules! triggers {
    ($($name:ident),+) => {
        /// The control that opens a menu or a popover: a [`Button`], an [`IconButton`], a [`Pressable`], a
        /// [`FilterChip`] or a [`ComposerChip`], made like any other but without a press.
        #[derive(Clone, Debug, PartialEq, Eq)]
        pub enum Trigger {
            $($name($name)),+
        }

        $(
            impl From<$name> for Trigger {
                fn from(control: $name) -> Trigger {
                    Trigger::$name(control)
                }
            }
        )+

        impl Trigger {
            fn part(&self) -> &dyn Part {
                match self {
                    $(Self::$name(control) => control),+
                }
            }

            pub(crate) fn label(&self) -> &ChoiceLabel {
                match self {
                    $(Self::$name(control) => &control.label),+
                }
            }

            pub(crate) fn gate(&self) -> &Gate {
                match self {
                    $(Self::$name(control) => &control.gate),+
                }
            }

            fn pressed(&self, draw: &Draw<'_>, press: TxHandler) -> El {
                match self {
                    $(Self::$name(control) => control.drawn(draw, Some(press))),+
                }
            }
        }
    };
}
triggers!(Button, IconButton, Pressable, FilterChip, ComposerChip);

impl Trigger {
    pub fn key(&self) -> &str {
        self.part().key()
    }

    pub(crate) fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        self.part().facts(tell);
    }

    pub(crate) fn width(&self) -> Width {
        self.part().width()
    }

    /// The control as it is drawn: a press does `press`, and it says that it opens a popup.
    pub(crate) fn drawn(&self, draw: &Draw<'_>, kind: HasPopup, is_open: bool, press: TxHandler) -> El {
        let control = self.pressed(draw, press).has_popup(kind).expanded(is_open);
        if is_open { control.controls(popup_key(self.key())) } else { control }
    }
}

/// A panel beside the control that opens it. The page goes on around it.
///
/// It opens and closes by itself; a page that has to know gives it [`Popover::open`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Popover {
    pub trigger: Trigger,
    pub title: Option<ChoiceLabel>,
    pub children: Vec<Node>,
    pub place: Place,
    pub width: u16,
    pub padding: u16,
    pub is_open: Option<bool>,
    pub toggle: Option<UiIntent>,
    pub on_open: Option<UiIntent>,
    pub closes_on_press: bool,
}

impl Popover {
    pub fn new(trigger: impl Into<Trigger>) -> Popover {
        Popover {
            trigger: trigger.into(),
            title: None,
            children: Vec::new(),
            place: Place::BottomStart,
            width: 300,
            padding: 12,
            is_open: None,
            toggle: None,
            on_open: None,
            closes_on_press: false,
        }
    }

    with! {
        /// Small quiet words over the panel, and its name. Without them it has the name of its control.
        fn title(words: impl Into<OptionalLabel>) => title = words.into().0;
        fn children(children: Vec<Node>) => children = children;
        fn place(place: Place) => place = place;
        /// How wide the panel is: 300 points unless given.
        fn width(points: u16) => width = points;
        /// The room inside it: 12 points unless given.
        fn padding(points: u16) => padding = points;
        /// What opening it sends: the page gets what it shows.
        fn on_open(intent: impl Into<UiIntent>) => on_open = Some(intent.into());
        /// A press on something in it closes it too.
        fn closes_on_press() => closes_on_press = true;
    }

    /// The page says whether it is open; `toggle` is sent when it is to change.
    #[must_use]
    pub fn open(mut self, is_open: bool, toggle: impl Into<UiIntent>) -> Popover {
        self.is_open = Some(is_open);
        self.toggle = Some(toggle.into());
        self
    }
}

impl Part for Popover {
    fn key(&self) -> &str {
        self.trigger.key()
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
        self.trigger.facts(tell);
        tell(Fact::Words(self.title.as_ref()));
        tell(Fact::Sends(self.toggle));
        tell(Fact::Sends(self.on_open));
    }

    fn width(&self) -> Width {
        self.trigger.width()
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let key = self.trigger.key();
        let gate = self.trigger.gate();
        let is_open = gate.is_usable() && self.is_open.unwrap_or_else(|| draw.memory.is_open(key));
        let (open, close) = match self.toggle {
            Some(toggle) => (draw.press(toggle), draw.press(toggle)),
            None => (draw.opener(key, self.on_open), draw.closer(key)),
        };
        let control = self.trigger.drawn(draw, HasPopup::Dialog, is_open, open);
        if !is_open {
            return draw.gated(key, gate, control);
        }
        let palette = draw.palette();
        let name = draw.say(self.title.as_ref().unwrap_or(self.trigger.label()));
        let title = self.title.as_ref().map(|title| {
            let words = draw.label(draw.say(title), TextSize::Caption, Weight::Medium, palette.text_muted);
            row().my(10.0).pt(6.0).pr(8.0).pb(4.0).pl(8.0).child(words)
        });
        let children = if self.closes_on_press && self.is_open.is_none() {
            crate::render::in_column(&self.children, |node| draw.host.node_in_popup(node, key)).collect()
        } else {
            draw.in_column(&self.children)
        };
        let body = popup_body().children(title).children(children);
        let surface = popup_surface(col(), draw.theme)
            .role(Role::Dialog.aria())
            .label(name)
            .w(f32::from(self.width))
            .max_w_full()
            .padding(f32::from(self.padding))
            .child(body);
        let hung = Hung { is_modal: false, ..Hung::beside(self.place, 6.0) };
        hung.hang(control, key, draw.forgets(key, surface), close)
    }
}

/// A few words about something that has no words of its own, while the pointer or the keyboard is on it.
/// An [`IconButton`] has its name as its tooltip already, and a control its reason.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Tooltip {
    pub key: NodeKey,
    pub child: [Node; 1],
    pub words: ChoiceLabel,
    pub keys: Option<String>,
}

impl Tooltip {
    /// Its key is that of `child` with `:tip` after it.
    pub fn new(child: impl Into<Node>, words: impl Into<ChoiceLabel>) -> Tooltip {
        let child = child.into();
        Tooltip { key: format!("{}:tip", child.key()).into(), child: [child], words: words.into(), keys: None }
    }

    with! {
        /// The shortcut that does the same (`"Mod+K"`).
        fn keys(combo: impl Into<String>) => keys = Some(combo.into());
    }
}

impl Part for Tooltip {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Presentation
    }

    fn nodes(&self) -> &[Node] {
        &self.child
    }

    fn nodes_mut(&mut self) -> &mut [Node] {
        &mut self.child
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.words)));
    }

    fn width(&self) -> Width {
        width_of(&self.child[0])
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let child = draw.host.node(&self.child[0]).help(draw.say(&self.words));
        match &self.keys {
            Some(keys) => child.help_keys(caps(keys)),
            None => child,
        }
    }
}
