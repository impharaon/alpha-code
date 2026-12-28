//! What is chosen for a message in the panels of the composer: how much it may do, which model answers, how
//! much that thinks, where it works.

use rune::{Align, El, FocusGroupAxis, HasPopup, Key, KeyHandler, Mods, TxHandler, col, el, row};

use super::super::button::Button;
use super::super::draw::{Draw, Mark, outlined, popup_ground, wrapping_row};
use super::super::item::{Chosen, ListKey, item_key};
use super::super::layout::{TextSize, Weight};
use super::super::popup::{Hung, Place, popup_body, popup_key};
use super::super::{ChoiceLabel, Fact, Gate, Node, NodeKey, OptionalLabel, Part, Places, Role, UiIntent, Width};
use super::composer::{Anchor, ComposerChip, ComposerIcon, TierLook, composer_anchor, words_button};
use super::offers::OfferIcon;
use crate::theme::Tone;
use crate::tokens::{leading, radius};

/// What stands before the words of a [`ChoiceRow`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChoiceMark {
    Icon(ComposerIcon),
    /// Of something that is added to the message.
    Offer(OfferIcon),
    /// A permission level, whose colour the words get too when it is chosen.
    Tier(TierLook),
    /// The mark of a vendor on a small ground.
    Vendor(Mark),
    /// The first letter of a name on the accent.
    Letter(String),
}

impl From<ComposerIcon> for ChoiceMark {
    fn from(icon: ComposerIcon) -> ChoiceMark {
        ChoiceMark::Icon(icon)
    }
}

impl From<OfferIcon> for ChoiceMark {
    fn from(icon: OfferIcon) -> ChoiceMark {
        ChoiceMark::Offer(icon)
    }
}

impl From<TierLook> for ChoiceMark {
    fn from(tier: TierLook) -> ChoiceMark {
        ChoiceMark::Tier(tier)
    }
}

/// One of several things to choose from in a panel of the composer.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ChoiceRow {
    pub label: ChoiceLabel,
    pub mark: Option<ChoiceMark>,
    pub detail: Option<ChoiceLabel>,
    pub note: Option<ChoiceLabel>,
    pub aside: Option<ChoiceLabel>,
    pub id: Option<String>,
    pub dot: Option<ChoiceLabel>,
    pub press: Option<UiIntent>,
    pub asks: Option<NodeKey>,
    pub is_action: bool,
    pub is_muted: bool,
    pub(crate) gate: Gate,
}

impl ChoiceRow {
    pub fn new(label: impl Into<ChoiceLabel>) -> ChoiceRow {
        ChoiceRow {
            label: label.into(),
            mark: None,
            detail: None,
            note: None,
            aside: None,
            id: None,
            dot: None,
            press: None,
            asks: None,
            is_action: false,
            is_muted: false,
            gate: Gate::default(),
        }
    }

    /// Something to do rather than one of the choices.
    pub fn action(label: impl Into<ChoiceLabel>, press: impl Into<UiIntent>) -> ChoiceRow {
        ChoiceRow { is_action: true, press: Some(press.into()), ..ChoiceRow::new(label) }
    }

    with! {
        fn mark(mark: impl Into<ChoiceMark>) => mark = Some(mark.into());
        /// What choosing it means, under its words.
        fn detail(words: impl Into<OptionalLabel>) => detail = words.into().0;
        /// What it does, after its words, in one column with those of the other rows.
        fn note(words: impl Into<OptionalLabel>) => note = words.into().0;
        /// A few words at its end: what it costs, why it cannot be used now.
        fn aside(words: impl Into<OptionalLabel>) => aside = words.into().0;
        /// The name programs give it, small under its words. It makes the row higher.
        fn id(id: impl Into<String>) => id = Some(id.into());
        /// A dot after its words, which a reader hears as these.
        fn dot(words: impl Into<OptionalLabel>) => dot = words.into().0;
        /// It stands back: a press does not choose it but helps to get it.
        fn muted(is_muted: bool) => is_muted = is_muted;
        /// What a press sends in place of the choice.
        fn press(intent: impl Into<UiIntent>) => press = Some(intent.into());
        /// What is asked before it is chosen: the key of an [`super::super::AlertDialog`] of the page that
        /// opens by itself, whose confirming button sends the choice.
        fn asks(dialog: impl Into<NodeKey>) => asks = Some(dialog.into());
    }

    /// Whether it can be chosen now.
    #[must_use]
    pub fn enabled(mut self, is_enabled: bool) -> ChoiceRow {
        self.gate.is_enabled = is_enabled;
        self
    }
}

/// One line of a [`ChoiceMenu`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChoiceEntry {
    Row(Box<ChoiceRow>),
    /// The name of the rows under it, and what is said about all of them.
    Title(ChoiceLabel, Option<ChoiceLabel>),
    /// The name of rows that are not all there, and at its end what is said of that and what helps.
    Lacking(ChoiceLabel, Box<PanelNotice>),
    /// A line between groups.
    Separator,
    /// What there is to know, in place of rows.
    Note(ChoiceLabel),
    /// The place of rows that are still to come: that there are none yet, and what brings them.
    Empty(ChoiceLabel, ChoiceLabel),
}

impl From<ChoiceRow> for ChoiceEntry {
    fn from(row: ChoiceRow) -> ChoiceEntry {
        ChoiceEntry::Row(Box::new(row))
    }
}

/// Rows of which one is chosen, one under another in a [`ComposerPanel`]. The row at an index of `count` rows
/// arrives as [`UiIntent::Choose`] with the key of the list, counted without titles and lines.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ChoiceMenu {
    pub key: ListKey,
    pub label: ChoiceLabel,
    pub entries: Vec<ChoiceEntry>,
    pub chosen: Option<usize>,
    pub in_panel: Option<NodeKey>,
}

impl ChoiceMenu {
    /// `label` is what the list is called, for a reader.
    pub fn new<T: Into<ChoiceEntry>>(
        key: impl Into<ListKey>,
        label: impl Into<ChoiceLabel>,
        entries: impl IntoIterator<Item = T>,
        chosen: impl Into<Chosen>,
    ) -> ChoiceMenu {
        ChoiceMenu {
            key: key.into(),
            label: label.into(),
            entries: entries.into_iter().map(Into::into).collect(),
            chosen: chosen.into().0,
            in_panel: None,
        }
    }

    with! {
        /// The key of the control whose panel it is in, for the rows that ask first: they close it.
        fn in_panel(key: impl Into<NodeKey>) => in_panel = Some(key.into());
    }

    fn rows(&self) -> impl Iterator<Item = &ChoiceRow> {
        self.entries.iter().filter_map(|entry| match entry {
            ChoiceEntry::Row(row) => Some(row.as_ref()),
            _ => None,
        })
    }

    fn press(&self, draw: &Draw<'_>, index: usize, row: &ChoiceRow) -> TxHandler {
        let sent = draw.press(row.press.unwrap_or_else(|| self.key.choice(index, self.rows().count())));
        let Some(dialog) = &row.asks else { return sent };
        let (memory, dialog) = (draw.memory.clone(), dialog.to_string());
        let panel = self.in_panel.as_ref().map(NodeKey::to_string);
        let tells = row.press.map(|intent| draw.press(intent));
        TxHandler::from_erased(move |state, tx| {
            if let Some(panel) = &panel {
                memory.close(panel);
                tx.focus(panel.clone(), false);
            }
            memory.open(&dialog, None);
            if let Some(tells) = &tells {
                tells.call(state, tx);
            }
        })
    }

    fn row(&self, draw: &Draw<'_>, index: usize, choice: &ChoiceRow) -> El {
        let palette = draw.palette();
        let is_chosen = self.chosen == Some(index);
        let is_usable = choice.gate.is_usable();
        let is_model = choice.id.is_some();
        let chosen_ink = match (&choice.mark, is_model) {
            (Some(ChoiceMark::Tier(tier)), _) => tier.ink(palette),
            (_, true) => palette.text_primary,
            _ => palette.accent,
        };
        let ink = if is_chosen { chosen_ink } else { palette.text_primary };
        let is_tier = matches!(choice.mark, Some(ChoiceMark::Tier(_)));
        let weight = if is_chosen && is_tier { Weight::Strong } else { Weight::Regular };
        let mark = choice.mark.as_ref().map(|mark| match mark {
            ChoiceMark::Icon(icon) => icon.drawn(if is_chosen { chosen_ink } else { palette.text_secondary }),
            ChoiceMark::Offer(icon) => icon.drawn(palette.text_secondary).group_color(palette.text_primary.color()),
            ChoiceMark::Tier(tier) => tier.icon().drawn(tier.ink(palette)),
            ChoiceMark::Vendor(mark) => {
                let ground = row().size(20.0, 20.0).center().radius(radius::SM).fill(palette.muted_background.color());
                outlined(ground, palette.border_faint).a11y_hidden().child(draw.mark(mark, 14.0, palette.text_primary))
            }
            ChoiceMark::Letter(name) => {
                let first: String = name.trim().chars().next().into_iter().flat_map(char::to_uppercase).collect();
                let letter = rune::text(first).font(draw.theme.typography.strong(10.0));
                let ground = row().size(18.0, 18.0).center().radius(5.0).fill(palette.accent.color()).a11y_hidden();
                ground.child(letter.color(palette.text_on_accent.color()))
            }
        });
        let name = draw.say(&choice.label);
        let style = draw.style(TextSize::Small, weight);
        // A level stands on a line as high as its letters are, over what it means.
        let lead = match (is_model, choice.detail.is_some()) {
            (true, _) => 1.2,
            (false, true) => 1.36,
            (false, false) => leading::NORMAL,
        };
        let lead = style.lh(style.size * lead);
        let words = rune::text(name.clone()).font(lead).color(ink.color()).shrink().a11y_hidden();
        let words = if is_model { words.truncate() } else { words.wrap() };
        let detail = choice.detail.as_ref().map(|words| {
            let style = draw.style(TextSize::Caption, Weight::Regular);
            let words = rune::text(draw.say(words)).font(style.lh(style.size * 1.5));
            words.color(palette.text_muted.color()).shrink().wrap().mt(2.0).a11y_hidden()
        });
        let id = choice.id.as_ref().map(|id| {
            let style = draw.theme.typography.as_code(draw.style(TextSize::Micro, Weight::Regular));
            let id = rune::text(id.clone()).font(style.lh(style.size * 1.2));
            id.color(palette.text_muted.color()).shrink().truncate().a11y_hidden()
        });
        let dot = choice.dot.as_ref().map(|_| {
            el().size(6.0, 6.0).shrink_by(0.0).radius(radius::FULL).fill(palette.accent.color()).a11y_hidden()
        });
        let quiet =
            |words: &ChoiceLabel| draw.line(draw.say(words), TextSize::Caption, Weight::Regular, palette.text_muted);
        let note = choice.note.as_ref().map(|words| quiet(words).grow(1.0));
        let aside = choice.aside.as_ref().map(|words| match is_model {
            // All of it is there to read: what it costs, and why it cannot be chosen.
            true => draw.label(draw.say(words), TextSize::Caption, Weight::Regular, palette.text_muted).max_w_full(),
            false => quiet(words).shrink_by(0.0),
        });
        let said = [Some(&choice.label), choice.dot.as_ref(), choice.aside.as_ref()].into_iter().flatten();
        let said: Vec<String> = said.map(|words| draw.say(words)).collect();
        // Short names are as wide as each other, so that what they do stands in one column.
        let name = col().shrink().min_w(if note.is_some() { 72.0 } else { 0.0 });
        let mut line = row()
            .key(item_key(self.key.as_str(), index))
            .role(if choice.is_action { "menuitem" } else { "menuitemradio" })
            .label(said.join(","))
            .focusable(true)
            .w_full()
            .gap(if is_model { 8.0 } else { 10.0 })
            .px(10.0)
            .radius(radius::SM)
            .no_focus_ring()
            .focus_highlight(palette.muted_background.color())
            .hover_group()
            .children(mark.map(|mark| mark.shrink_by(0.0)));
        let name = name.child(words).children(detail).children(id);
        line = if is_model {
            // Where both have no room on one line, what is at its end goes under the name.
            let name = draw.beside_buttons(row()).items_center().gap(8.0).child(name).children(dot);
            line.child(wrapping_row().grow(1.0).shrink().gaps(2.0, 8.0).child(name).children(note).children(aside))
        } else {
            let aside = aside.map(|aside| row().grow(1.0).justify_end().child(aside));
            line.child(name).children(note).children(dot).children(aside)
        };
        line = match (is_model, choice.detail.is_some()) {
            (true, _) => line.items_center().min_h(44.0).py(5.0),
            (false, true) => line.items_start().py(7.0),
            (false, false) => line.items_center().min_h(34.0),
        };
        if !choice.is_action {
            line = line.checked(is_chosen);
        }
        if let Some(detail) = choice.detail.as_ref().or(choice.note.as_ref()) {
            line = line.description(draw.say(detail));
        }
        if is_model && is_chosen {
            let bar = el().pin(Some(0.0), Some(7.0), None, Some(7.0)).w(2.0).radius(2.0).fill(palette.accent.color());
            line = line.fill(palette.accent_subtle.color()).child(bar);
        }
        if !is_usable {
            return line.opacity(0.55).disabled(true);
        }
        let line = if choice.is_muted { line.opacity(0.55) } else { line };
        line.press_on_return().on_press(self.press(draw, index, choice))
    }
}

impl Part for ChoiceMenu {
    fn key(&self) -> &str {
        self.key.as_str()
    }

    fn role(&self) -> Role {
        Role::Menu
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.label)));
        let count = self.rows().count();
        for (index, row) in self.rows().enumerate() {
            tell(Fact::Words(Some(&row.label)));
            [&row.detail, &row.note, &row.aside, &row.dot]
                .into_iter()
                .for_each(|words| tell(Fact::Words(words.as_ref())));
            tell(Fact::Sends(Some(row.press.unwrap_or_else(|| self.key.choice(index, count)))));
        }
        for entry in &self.entries {
            match entry {
                ChoiceEntry::Title(title, more) => {
                    tell(Fact::Words(Some(title)));
                    tell(Fact::Words(more.as_ref()));
                }
                ChoiceEntry::Lacking(title, notice) => {
                    tell(Fact::Words(Some(title)));
                    notice.facts(tell);
                }
                ChoiceEntry::Note(words) => tell(Fact::Words(Some(words))),
                ChoiceEntry::Empty(title, words) => {
                    tell(Fact::Words(Some(title)));
                    tell(Fact::Words(Some(words)));
                }
                ChoiceEntry::Row(_) | ChoiceEntry::Separator => {}
            }
        }
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let titled = |title| draw.words(draw.say(title), TextSize::Caption, Weight::Medium, palette.text_muted);
        let mut index = 0;
        let entries: Vec<El> = self
            .entries
            .iter()
            .map(|entry| match entry {
                ChoiceEntry::Row(choice) => {
                    index += 1;
                    self.row(draw, index - 1, choice)
                }
                ChoiceEntry::Title(title, more) => {
                    let more = more.as_ref().map(|words| {
                        let words = draw.words(draw.say(words), TextSize::Micro, Weight::Regular, palette.text_muted);
                        words.px(10.0).pb(6.0)
                    });
                    col().w_full().child(titled(title).pt(8.0).px(10.0).pb(4.0)).children(more)
                }
                ChoiceEntry::Lacking(title, notice) => {
                    let line = row().w_full().flex_wrap().items_center().gaps(2.0, 8.0).pt(8.0).px(10.0).pb(4.0);
                    line.child(titled(title).grow(1.0)).child(notice.at_the_end(draw))
                }
                ChoiceEntry::Separator => el().h(1.0).mx(4.0).my(6.0).fill(palette.hairline.color()),
                ChoiceEntry::Note(words) => {
                    let words = draw.words(draw.say(words), TextSize::Caption, Weight::Regular, palette.text_secondary);
                    words.max_w(340.0).pt(2.0).px(10.0).pb(8.0).align(Align::Start)
                }
                ChoiceEntry::Empty(title, words) => {
                    let title = draw.words(draw.say(title), TextSize::Small, Weight::Medium, palette.text_primary);
                    let words = draw.words(draw.say(words), TextSize::Caption, Weight::Regular, palette.text_secondary);
                    let place = col().mt(2.0).mx(6.0).mb(6.0).px(12.0).py(10.0).gap(2.0).radius(radius::MD);
                    outlined(place, palette.border).border_dash(4.0, 3.0).child(title).child(words)
                }
            })
            .collect();
        let menu = col().key(self.key.as_str()).role(Role::Menu.aria()).label(draw.say(&self.label)).w_full();
        menu.children(entries)
    }
}

/// One line about all of what a [`ComposerPanel`] offers: over its rows how things stand, on the ground of its tone, or
/// under them what there is to know of the list itself.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct PanelNotice {
    pub key: NodeKey,
    pub tone: Tone,
    pub words: ChoiceLabel,
    pub is_foot: bool,
    /// The button at its end: its key, its words and what it sends.
    pub action: Option<(NodeKey, ChoiceLabel, UiIntent)>,
}

impl PanelNotice {
    pub fn new(key: impl Into<NodeKey>, tone: Tone, words: impl Into<ChoiceLabel>) -> PanelNotice {
        PanelNotice { key: key.into(), tone, words: words.into(), is_foot: false, action: None }
    }

    with! {
        /// It stands under the rows.
        fn foot() => is_foot = true;
    }

    /// The button at its end.
    #[must_use]
    pub fn action(
        mut self,
        key: impl Into<NodeKey>,
        words: impl Into<ChoiceLabel>,
        press: impl Into<UiIntent>,
    ) -> PanelNotice {
        self.action = Some((key.into(), words.into(), press.into()));
        self
    }

    /// The words with the button as they stand at the end of the name of some rows.
    fn at_the_end(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let words = draw.words(draw.say(&self.words), TextSize::Caption, Weight::Regular, palette.text_muted);
        let link = self.action.as_ref().map(|action| words_button(draw, action, palette.accent));
        row().key(&*self.key).role("none").max_w_full().items_center().gap(6.0).child(words).children(link)
    }
}

impl Part for PanelNotice {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        if self.tone == Tone::Danger { Role::Alert } else { Role::Status }
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.words)));
        if let Some((_, words, press)) = &self.action {
            tell(Fact::Words(Some(words)));
            tell(Fact::Sends(Some(*press)));
        }
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let said = draw.say(&self.words);
        let line = row().key(&*self.key).role(self.role().aria()).label(said.clone()).w_full().items_center();
        let words = |ink| draw.words(said, TextSize::Caption, Weight::Regular, ink).a11y_hidden();
        if self.is_foot {
            let link = self.action.as_ref().map(|action| words_button(draw, action, palette.accent));
            let line = line.flex_wrap().gaps(2.0, 8.0).px(12.0).py(6.0).fill(palette.subtle_background.color());
            let line = line.border_sides([1.0, 0.0, 0.0, 0.0], palette.border_faint.color());
            return line.child(words(palette.text_secondary)).children(link);
        }
        let ground = match self.tone {
            Tone::Neutral => palette.muted_background,
            tone => palette.tone(tone).surface,
        };
        let action = self.action.as_ref();
        let button =
            action.map(|(key, words, press)| Button::new(key.clone(), words.clone()).xs().press(*press).draw(draw));
        let line = line.gap(8.0).px(10.0).py(8.0).radius(radius::MD).fill(ground.color());
        line.child(words(palette.text_primary).grow(1.0)).children(button.map(|button| button.shrink_by(0.0)))
    }
}

/// Where a [`ComposerPanel`] stands at the composer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PanelSide {
    /// From the left edge of the first control.
    First,
    /// From the left edge of the second one, the permission level.
    #[default]
    Start,
    /// Up to the right edge of the button that sends.
    End,
}

/// A panel over the composer, or on the first page under it, that one of its controls opens. The page goes on
/// around it.
///
/// It opens and closes by itself; a page that has to know gives it [`ComposerPanel::open`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ComposerPanel {
    pub trigger: ComposerChip,
    pub composer: NodeKey,
    pub is_under: bool,
    pub side: PanelSide,
    pub least: u16,
    pub is_fixed: bool,
    pub marks_first: bool,
    pub is_beside_trigger: bool,
    pub is_open: Option<bool>,
    pub toggle: Option<UiIntent>,
    pub on_open: Option<UiIntent>,
    pub places: Places<3>,
}

impl ComposerPanel {
    /// `composer` is the key of the text of the composer `trigger` is in.
    pub fn new(trigger: ComposerChip, composer: impl Into<NodeKey>) -> ComposerPanel {
        let places = Places::new(&trigger.key);
        ComposerPanel {
            trigger,
            composer: composer.into(),
            is_under: false,
            side: PanelSide::default(),
            least: 240,
            is_fixed: false,
            marks_first: false,
            is_beside_trigger: false,
            is_open: None,
            toggle: None,
            on_open: None,
            places,
        }
    }

    with! {
        /// It goes under the composer: that of the first page.
        fn under(is_under: bool) => is_under = is_under;
        fn side(side: PanelSide) => side = side;
        /// How wide it is at least: 240 points unless given.
        fn least(points: u16) => least = points;
        /// Its first row is marked as soon as it opens: Return takes it.
        fn marks_first() => marks_first = true;
        /// It stands at its control and not at the composer.
        fn beside_trigger() => is_beside_trigger = true;
        /// What opening it sends: the page gets what it shows.
        fn on_open(intent: impl Into<UiIntent>) => on_open = Some(intent.into());
    }

    /// How wide it is, whatever is in it: longer words go on in the next line.
    #[must_use]
    pub fn wide(self, points: u16) -> ComposerPanel {
        ComposerPanel { least: points, is_fixed: true, ..self }
    }

    /// The page says whether it is open; `toggle` is sent when it is to change.
    #[must_use]
    pub fn open(mut self, is_open: bool, toggle: impl Into<UiIntent>) -> ComposerPanel {
        self.is_open = Some(is_open);
        self.toggle = Some(toggle.into());
        self
    }

    places! {
        /// What stays over the rows: the field they are searched with, a [`PanelNotice`].
        fn head => 0;
        /// The rows, which scroll when there is not enough room for them.
        fn children => 1;
        /// What stays under them.
        fn foot => 2;
    }
}

impl Part for ComposerPanel {
    fn key(&self) -> &str {
        &self.trigger.key
    }

    fn role(&self) -> Role {
        Role::Button
    }

    fn nodes(&self) -> &[Node] {
        &self.places.0
    }

    fn nodes_mut(&mut self) -> &mut [Node] {
        &mut self.places.0
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        self.trigger.facts(tell);
        tell(Fact::Sends(self.toggle));
        tell(Fact::Sends(self.on_open));
    }

    fn width(&self) -> Width {
        Width::Own
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let key = &*self.trigger.key;
        let is_open = self.trigger.gate.is_usable() && self.is_open.unwrap_or_else(|| draw.memory.is_open(key));
        let (open, close) = match self.toggle {
            Some(toggle) => (draw.press(toggle), draw.press(toggle)),
            None => (draw.opener(key, self.on_open), draw.closer(key)),
        };
        let control = self.trigger.shown(draw, Some(open), is_open).has_popup(HasPopup::Dialog).expanded(is_open);
        if !is_open {
            return control;
        }
        let control = control.controls(popup_key(key));
        let nodes = |at: usize| -> Vec<El> {
            let nodes = self.places.at(at);
            match self.is_open {
                Some(_) => draw.in_column(nodes),
                None => crate::render::in_column(nodes, |node| draw.host.node_in_popup(node, key)).collect(),
            }
        };
        let palette = draw.palette();
        let rows = format!("{key}:rows");
        let (head, into) = (nodes(0), rows.clone());
        let head = (!head.is_empty()).then(|| {
            // From the field the arrow goes down to the rows.
            let down = KeyHandler::any(move |event, tx| {
                let goes = event.key == Key::Down && event.mods == Mods::NONE;
                if goes {
                    tx.focus_next_in(into.clone(), true);
                }
                goes
            });
            col().w_full().shrink_by(0.0).pt(4.0).px(4.0).pb(8.0).gap(8.0).children(head).on_key_handler(down)
        });
        let foot = nodes(2);
        let foot = (!foot.is_empty()).then(|| col().w_full().shrink_by(0.0).mt(4.0).children(foot));
        let rows = col()
            .key(rows)
            .role("none")
            .w_full()
            .min_h(0.0)
            .shrink()
            .focus_group()
            .focus_group_axis(FocusGroupAxis::Vertical)
            .focus_group_wrap(true)
            .child(popup_body().children(nodes(1)))
            .children(foot);
        let name = self.trigger.name.as_ref().or(self.trigger.tip.as_ref()).unwrap_or(&self.trigger.label);
        // How wide it is has to hold before it is asked how high it is: a row settles that first.
        let inside = col().grow(1.0).shrink().min_h(0.0).children(head).child(rows);
        let surface = popup_ground(row(), draw.theme, draw.theme.shadows.md, palette.hairline);
        let surface = surface
            .role(Role::Dialog.aria())
            .label(draw.say(name))
            .min_w(f32::from(self.least))
            .max_w_full()
            .max_h(576.0)
            .padding(7.0)
            .child(inside);
        let surface = if self.is_fixed { surface.w(f32::from(self.least)) } else { surface };
        // The keyboard is in it at once, also after a press: a search takes what is typed.
        let (inside, marks) = (popup_key(key), self.marks_first);
        let surface = surface.on_mount_any(move |tx| {
            let ring = marks || tx.focus_visible();
            tx.focus_next_in(inside.clone(), ring);
        });
        let place = match (self.is_under, self.side) {
            (true, PanelSide::End) => Place::BottomEnd,
            (true, _) => Place::BottomStart,
            (false, PanelSide::End) => Place::TopEnd,
            (false, _) => Place::TopStart,
        };
        let anchor = if self.side == PanelSide::First { Anchor::First } else { Anchor::Tools };
        let hung = if self.is_beside_trigger {
            Hung { is_modal: false, ..Hung::beside(place, 12.0) }
        } else {
            Hung::over(composer_anchor(&self.composer, anchor), place)
        };
        hung.hang(control, key, draw.forgets(key, surface), close)
    }
}
