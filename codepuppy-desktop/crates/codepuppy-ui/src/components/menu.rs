//! `DropdownMenu` and `ContextMenu`: the same entries behind a button or a right click.

use rune::{El, HasPopup, PointerHandler, TxHandler, col, el, row};

use super::draw::{Draw, popup_surface, rest};
use super::item::item_key;
use super::keys::drawn_caps;
use super::layout::{TextSize, Weight};
use super::popup::{Hung, Place, Trigger, popup_body, popup_key};
use super::select::popup_line;
use super::{ChoiceLabel, Fact, Gate, Node, NodeKey, Part, Role, UiIntent, Width};
use crate::icons::{IconName, icon};
use crate::render::width_of;

/// One thing a menu does.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct MenuItem {
    pub label: ChoiceLabel,
    pub icon: Option<IconName>,
    pub keys: Option<String>,
    pub is_danger: bool,
    pub is_on: Option<bool>,
    pub press: Option<UiIntent>,
    pub asks: Option<NodeKey>,
    pub(crate) gate: Gate,
}

impl MenuItem {
    pub fn new(label: impl Into<ChoiceLabel>) -> MenuItem {
        MenuItem {
            label: label.into(),
            icon: None,
            keys: None,
            is_danger: false,
            is_on: None,
            press: None,
            asks: None,
            gate: Gate::default(),
        }
    }

    with! {
        fn icon(name: IconName) => icon = Some(name);
        /// The shortcut that does the same (`"Mod+C"`), at the end.
        fn keys(combo: impl Into<String>) => keys = Some(combo.into());
        /// It destroys something.
        fn danger() => is_danger = true;
        /// It switches something: a check at the end while that is on.
        fn on(is_on: bool) => is_on = Some(is_on);
        /// What a press sends. It closes the menu.
        fn press(intent: impl Into<UiIntent>) => press = Some(intent.into());
        /// A press opens the [`super::AlertDialog`] `dialog` of the page, which asks first.
        fn asks(dialog: impl Into<NodeKey>) => asks = Some(dialog.into());
    }

    /// Whether it can be used now.
    #[must_use]
    pub fn enabled(mut self, is_enabled: bool) -> MenuItem {
        self.gate.is_enabled = is_enabled;
        self
    }

    /// Why it cannot be used now, under its words. Without a reason (`None`) it can.
    #[must_use]
    pub fn blocked(mut self, reason: impl Into<super::OptionalLabel>) -> MenuItem {
        self.gate.reason = reason.into().0;
        self
    }
}

/// One line of a menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuEntry {
    Item(MenuItem),
    /// A line between groups.
    Separator,
    /// The name of the group under it.
    Label(ChoiceLabel),
}

impl From<MenuItem> for MenuEntry {
    fn from(item: MenuItem) -> MenuEntry {
        MenuEntry::Item(item)
    }
}

/// The builder methods over `entries` both menus have.
macro_rules! menu_entries {
    () => {
        #[must_use]
        pub fn item(mut self, item: MenuItem) -> Self {
            self.entries.push(MenuEntry::Item(item));
            self
        }

        /// One item for each.
        #[must_use]
        pub fn items(mut self, items: impl IntoIterator<Item = MenuItem>) -> Self {
            self.entries.extend(items.into_iter().map(MenuEntry::Item));
            self
        }

        /// A line between groups.
        #[must_use]
        pub fn separator(mut self) -> Self {
            self.entries.push(MenuEntry::Separator);
            self
        }

        /// The name of the group that follows.
        #[must_use]
        pub fn label(mut self, words: impl Into<ChoiceLabel>) -> Self {
            self.entries.push(MenuEntry::Label(words.into()));
            self
        }

        /// All of the entries at once, as two menus with the same ones have them.
        #[must_use]
        pub fn entries(mut self, entries: Vec<MenuEntry>) -> Self {
            self.entries = entries;
            self
        }
    };
}

/// What can be done with something, behind a button. Return, Space and a press open it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Menu {
    pub trigger: Trigger,
    pub entries: Vec<MenuEntry>,
    pub place: Place,
    pub on_open: Option<UiIntent>,
}

impl Menu {
    pub fn new(trigger: impl Into<Trigger>) -> Menu {
        Menu { trigger: trigger.into(), entries: Vec::new(), place: Place::BottomEnd, on_open: None }
    }

    menu_entries!();
    with! {
        /// Under its button up to the right edge unless given.
        fn place(place: Place) => place = place;
        /// What opening it sends: the page gets what it shows.
        fn on_open(intent: impl Into<UiIntent>) => on_open = Some(intent.into());
    }
}

/// The key of the entry at `index` of the menu of the control `key`.
pub fn menu_item_key(key: &str, index: usize) -> String {
    item_key(&popup_key(key), index)
}

fn entry_facts(entries: &[MenuEntry], tell: &mut dyn FnMut(Fact<'_>)) {
    for entry in entries {
        match entry {
            MenuEntry::Item(item) => {
                tell(Fact::Words(Some(&item.label)));
                item.gate.facts(tell);
                tell(Fact::Sends(item.press));
            }
            MenuEntry::Label(words) => tell(Fact::Words(Some(words))),
            MenuEntry::Separator => {}
        }
    }
}

/// The open menu of the control `key`.
fn drawn_menu(draw: &Draw<'_>, key: &str, name: String, entries: &[MenuEntry]) -> El {
    let palette = draw.palette();
    let first = entries.iter().position(|entry| matches!(entry, MenuEntry::Item(item) if item.gate.is_usable()));
    let lines = entries.iter().enumerate().map(|(index, entry)| {
        let line_key = menu_item_key(key, index);
        let item = match entry {
            MenuEntry::Separator => {
                let line = el().key(line_key).role(Role::Separator.aria()).h(1.0).mx(-4.0).my(4.0);
                return line.fill(palette.border_faint.color());
            }
            MenuEntry::Label(words) => {
                let words = draw.label(draw.say(words), TextSize::Caption, Weight::Medium, palette.text_muted);
                return row().key(line_key).pt(6.0).pr(8.0).pb(4.0).pl(8.0).child(words);
            }
            MenuEntry::Item(item) => item,
        };
        let is_usable = item.gate.is_usable();
        let ink = match (is_usable, item.is_danger) {
            (_, true) => palette.danger.on_surface,
            (false, false) => palette.text_disabled,
            (true, false) => palette.text_primary,
        };

        let label = draw.say(&item.label);
        let reason = item.gate.reason.as_ref().map(|reason| draw.say(reason));
        let words = col().shrink().child(draw.line(label.clone(), TextSize::Label, Weight::Regular, ink)).children(
            reason.clone().map(|reason| draw.label(reason, TextSize::Caption, Weight::Regular, palette.text_muted)),
        );
        let mut line = popup_line(draw, line_key, Role::MenuItem, label)
            .children(item.icon.map(|name| icon(name, 14.0, palette.text_secondary)))
            .child(words)
            .child(rest(8.0))
            .children(item.keys.as_ref().map(|keys| drawn_caps(draw, keys)))
            .children((item.is_on == Some(true)).then(|| icon(IconName::Check, 14.0, palette.text_primary)));
        if let Some(is_on) = item.is_on {
            line = line.role("menuitemcheckbox").checked(is_on);
        }
        if let Some(reason) = reason {
            line = line.description(reason);
        }
        if let Some(keys) = &item.keys {
            line = line.shortcut_hint(super::keys::caps(keys).concat());
        }
        if first == Some(index) {
            line = line.autofocus();
        }
        if !is_usable {
            return line.disabled(true);
        }
        let (close, press) = (draw.closer(key), item.press.map(|intent| draw.press(intent)));
        let (memory, asks) = (draw.memory.clone(), item.asks.as_ref().map(NodeKey::to_string));
        line.press_on_return().on_press(TxHandler::from_erased(move |mut state, tx| {
            close.call(state.reborrow(), tx);
            if let Some(dialog) = &asks {
                memory.open(dialog, None);
            }
            if let Some(press) = &press {
                press.call(state, tx);
            }
        }))
    });
    popup_surface(col(), draw.theme)
        .role(Role::Menu.aria())
        .label(name)
        .focus_group()
        .min_w(180.0)
        .padding(4.0)
        .child(popup_body().children(lines))
}

impl Part for Menu {
    fn key(&self) -> &str {
        self.trigger.key()
    }

    fn role(&self) -> Role {
        Role::Button
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        self.trigger.facts(tell);
        entry_facts(&self.entries, tell);
        tell(Fact::Sends(self.on_open));
    }

    fn width(&self) -> Width {
        self.trigger.width()
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let key = self.trigger.key();
        let gate = self.trigger.gate();
        let is_open = gate.is_usable() && draw.memory.is_open(key);
        let control = self.trigger.drawn(draw, HasPopup::Menu, is_open, draw.opener(key, self.on_open));
        if !is_open {
            return draw.gated(key, gate, control);
        }
        let menu = drawn_menu(draw, key, draw.say(self.trigger.label()), &self.entries);
        Hung::beside(self.place, 4.0).hang(control, key, draw.forgets(key, menu), draw.closer(key))
    }
}

/// What can be done with something, at the pointer after a right click on it, or at it with the menu key.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ContextMenu {
    pub key: NodeKey,
    pub label: ChoiceLabel,
    pub child: [Node; 1],
    pub entries: Vec<MenuEntry>,
}

impl ContextMenu {
    /// `label` is the name of the menu, for a reader.
    pub fn new(key: impl Into<NodeKey>, label: impl Into<ChoiceLabel>, child: impl Into<Node>) -> ContextMenu {
        ContextMenu { key: key.into(), label: label.into(), child: [child.into()], entries: Vec::new() }
    }

    menu_entries!();
}

impl Part for ContextMenu {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Group
    }

    fn nodes(&self) -> &[Node] {
        &self.child
    }

    fn nodes_mut(&mut self) -> &mut [Node] {
        &mut self.child
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.label)));
        entry_facts(&self.entries, tell);
    }

    fn width(&self) -> Width {
        width_of(&self.child[0])
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let (memory, key) = (draw.memory.clone(), self.key.to_string());
        let place = col()
            .key(&*self.key)
            .role("none")
            .max_w_full()
            .child(draw.host.node(&self.child[0]))
            .on_secondary_press_local_handler(PointerHandler::any(move |event, _| {
                memory.open(&key, Some([event.window_x, event.window_y]));
            }));
        if !draw.memory.is_open(&self.key) {
            return place;
        }
        let menu = drawn_menu(draw, &self.key, draw.say(&self.label), &self.entries);
        let hung = Hung { at: draw.memory.opened_at(&self.key), ..Hung::beside(Place::BottomStart, 0.0) };
        hung.hang(place, &self.key, draw.forgets(&self.key, menu), draw.closer(&self.key))
    }
}
