//! `SettingGroup` and `SettingRow`: the pages of the settings. Nothing there has a button to save: every
//! change goes out by itself, and its row says how that went.

use rune::{El, LiveRegion, col, row};

use super::draw::{Draw, outlined, raised, wrapping_row};
use super::layout::{TextSize, Weight};
use super::{
    Button, ChoiceLabel, Component, Fact, Node, NodeKey, OptionalLabel, Part, Places, Role, Switch, UiIntent, Width,
};
use crate::i18n::Message;
use crate::icons::{IconName, icon};
use crate::tokens::{leading, radius};

/// What a [`SettingGroup`] holds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SettingGroupBody {
    /// Rows on a card, with a line between two.
    #[default]
    Rows,
    /// A form or a chart, with room around it on a card.
    Padded,
    /// Something with a frame of its own: a table.
    Bare,
}

/// A few settings that belong together, under their title.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct SettingGroup {
    pub key: NodeKey,
    pub title: Option<ChoiceLabel>,
    pub body: SettingGroupBody,
    pub places: Places<2>,
}

impl SettingGroup {
    /// Without a title for `None`.
    pub fn new(key: impl Into<NodeKey>, title: impl Into<OptionalLabel>) -> SettingGroup {
        let key = key.into();
        let places = Places::new(&key);
        SettingGroup { key, title: title.into().0, body: SettingGroupBody::default(), places }
    }

    with! {
        fn body(body: SettingGroupBody) => body = body;
        /// A form or a chart instead of rows, with room around it.
        fn padded() => body = SettingGroupBody::Padded;
        /// Something with a frame of its own instead of rows.
        fn bare() => body = SettingGroupBody::Bare;
    }
    places! {
        /// The rows, mostly [`SettingRow`]s.
        fn children => 0;
        /// The buttons after the title.
        fn actions => 1;
    }
}

impl Part for SettingGroup {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        if self.title.is_some() { Role::Region } else { Role::Group }
    }

    fn nodes(&self) -> &[Node] {
        &self.places.0
    }

    fn nodes_mut(&mut self) -> &mut [Node] {
        &mut self.places.0
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(self.title.as_ref()));
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let children = self.places.at(0);
        let title = self.title.as_ref().map(|title| {
            let words = draw.beside_buttons(col()).child(draw.heading(title, TextSize::Label, 3));
            let actions =
                row().items_center().gap(8.0).flex_wrap().max_w_full().children(draw.nodes(self.places.at(1)));
            wrapping_row().gap(8.0).pl(4.0).pb(8.0).child(words).child(actions)
        });
        let card = |card: El| {
            // The line has a place of its own around what is in the card, and what cuts that off at the corners
            // would cut the shadow off as well.
            let inside = card.radius(radius::LG - 1.0).clip_rounded(radius::LG - 1.0);
            let card = col().px(1.0).py(1.0).radius(radius::LG).fill(palette.panel_background.color()).child(inside);
            outlined(raised(card, draw.theme.shadows.xs), palette.border)
        };
        let body = match self.body {
            SettingGroupBody::Rows => {
                let rows = draw.nodes(children).into_iter().enumerate().map(|(index, line)| {
                    if index == 0 {
                        line
                    } else {
                        line.border_sides([1.0, 0.0, 0.0, 0.0], palette.border_faint.color())
                    }
                });
                card(col().children(rows))
            }
            SettingGroupBody::Padded => {
                card(col().gap(12.0).pt(14.0).px(16.0).pb(16.0).children(draw.in_column(children)))
            }
            SettingGroupBody::Bare => col().gap(12.0).children(draw.in_column(children)),
        };
        let group = col().key(&*self.key).role(self.role().aria()).children(title).child(body);
        match &self.title {
            Some(title) => group.label(draw.say(title)),
            None => group,
        }
    }
}

/// How the last change of a row went.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SaveStatus {
    #[default]
    Idle,
    Saving,
    Saved,
    /// It was not saved: the row is marked, and says why.
    Error,
}

/// One setting: what it is at the left, its control at the right.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct SettingRow {
    pub key: NodeKey,
    pub title: ChoiceLabel,
    pub description: Option<ChoiceLabel>,
    pub is_code: bool,
    pub icon: Option<IconName>,
    pub value: Option<ChoiceLabel>,
    pub status: SaveStatus,
    pub error: Option<ChoiceLabel>,
    pub retry: Option<UiIntent>,
    pub is_alert: bool,
    pub is_nested: bool,
    pub is_compact: bool,
    pub places: Places<4>,
}

impl SettingRow {
    pub fn new(key: impl Into<NodeKey>, title: impl Into<ChoiceLabel>) -> SettingRow {
        let key = key.into();
        let places = Places::new(&key);
        SettingRow {
            key,
            title: title.into(),
            description: None,
            is_code: false,
            icon: None,
            value: None,
            status: SaveStatus::default(),
            error: None,
            retry: None,
            is_alert: false,
            is_nested: false,
            is_compact: false,
            places,
        }
    }

    /// The row of a switch: `key` is that of the switch, which has the title of the row as its name and its
    /// description. The key of the row is that with `:row` after it.
    pub fn switch(
        key: &'static str,
        title: impl Into<ChoiceLabel>,
        is_on: bool,
        press: impl Into<UiIntent>,
    ) -> SettingRow {
        let title = title.into();
        let switch = Switch::bare(key, title.clone(), is_on).press(press);
        SettingRow::new(format!("{key}:row"), title).control(vec![switch.into()])
    }

    with! {
        /// What it does, under the title.
        fn description(words: impl Into<OptionalLabel>) => description = words.into().0;
        /// The description is in the font of code: a key.
        fn code() => is_code = true;
        /// A small quiet icon before the title.
        fn icon(name: IconName) => icon = Some(name);
        /// What it is now, for a setting that is only read here.
        fn value(words: impl Into<OptionalLabel>) => value = words.into().0;
        /// How the last change went.
        fn status(status: SaveStatus) => status = status;
        /// Why the last change was not saved, instead of 「保存失败」.
        fn error(words: impl Into<OptionalLabel>) => error = words.into().0;
        /// What 「重试」 after a failure sends.
        fn retry(intent: impl Into<UiIntent>) => retry = Some(intent.into());
        /// Something is wrong with what the row is about: it is marked.
        fn alert(is_alert: bool) => is_alert = is_alert;
        /// It belongs to the row above it.
        fn nested() => is_nested = true;
        /// 40 points high, for a long list.
        fn compact() => is_compact = true;
    }
    places! {
        /// A picture of 32 points before the title.
        fn lead => 0;
        /// Badges after the title.
        fn badge => 1;
        /// The control at the right.
        fn control => 2;
        /// What stands under the description: a second line, how far something got.
        fn below => 3;
    }

    /// How the last change went, for the right side.
    fn save(&self, draw: &Draw<'_>) -> Option<El> {
        let palette = draw.palette();
        let (mark, words, ink) = match self.status {
            SaveStatus::Idle => return None,
            SaveStatus::Saving => {
                let mark = draw.loader(12.0, palette.text_muted);
                (mark, draw.word(Message::CommonSaving).to_owned(), palette.text_muted)
            }
            SaveStatus::Saved => {
                let ink = palette.success.on_surface;
                (icon(IconName::Check, 12.0, ink), draw.word(Message::CommonSaved).to_owned(), ink)
            }
            SaveStatus::Error => {
                let ink = palette.danger.on_surface;
                let words = self.error.as_ref().map(|error| draw.say(error));
                let words = words.unwrap_or_else(|| draw.word(Message::CommonSaveFailed).to_owned());
                (icon(IconName::CircleAlert, 12.0, ink), words, ink)
            }
        };
        let words = draw.words(words, TextSize::Caption, Weight::Regular, ink);
        Some(row().items_center().gap(4.0).shrink().child(mark).child(words))
    }

    /// The controls of the row. A switch without words of its own is described by the row.
    fn controls(&self, draw: &Draw<'_>) -> Vec<El> {
        let description = self.description.as_ref().map(|words| draw.say(words));
        let nodes = self.places.at(2).iter();
        nodes
            .map(|node| {
                let is_bare = matches!(node, Node::Component(Component::Switch(switch))
                    if switch.is_bare && switch.is_usable());
                match &description {
                    Some(description) if is_bare => draw.host.node(node).description(description.clone()),
                    _ => draw.host.node(node).shrink(),
                }
            })
            .collect()
    }
}

impl Part for SettingRow {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Group
    }

    fn nodes(&self) -> &[Node] {
        &self.places.0
    }

    fn nodes_mut(&mut self) -> &mut [Node] {
        &mut self.places.0
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.title)));
        [&self.description, &self.value, &self.error].into_iter().for_each(|words| tell(Fact::Words(words.as_ref())));
        tell(Fact::Sends(self.retry));
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let lead = self.places.at(0);
        let lead = (!lead.is_empty())
            .then(|| row().min_w(32.0).min_h(32.0).items_center().justify_center().children(draw.nodes(lead)));
        let mark = self.icon.map(|name| icon(name, 14.0, palette.text_muted).mr(-6.0));
        let title = draw.words(draw.say(&self.title), TextSize::Label, Weight::Medium, palette.text_primary);
        let title = row().items_center().gap(8.0).flex_wrap().child(title).children(draw.nodes(self.places.at(1)));
        let description = self.description.as_ref().map(|words| {
            let style = draw.style(TextSize::Caption, Weight::Regular);
            let style = if self.is_code { draw.theme.typography.as_code(style) } else { style };
            let words = draw.words(draw.say(words), TextSize::Caption, Weight::Regular, palette.text_muted);
            words.font(style.lh(style.size * leading::SNUG)).mt(2.0)
        });
        let below = self.places.at(3);
        let below = (!below.is_empty()).then(|| col().w_full().mt(4.0).children(draw.nodes(below)));
        let words = draw.beside_buttons(col()).child(title).children(description).children(below);
        let retry = self.retry.filter(|_| self.status == SaveStatus::Error).map(|retry| {
            let button = Button::new(format!("{}:retry", self.key), Message::CommonRetry).xs().icon(IconName::Refresh);
            button.drawn(draw, Some(draw.press(retry)))
        });
        let value = self.value.as_ref().map(|value| {
            let value = draw.words(draw.say(value), TextSize::Small, Weight::Regular, palette.text_secondary);
            value.font_features([(*b"tnum", 1)])
        });
        let right = row()
            .items_center()
            .justify_end()
            .gap(8.0)
            .flex_wrap()
            .max_w_full()
            .child(row().shrink().live_region(LiveRegion::Polite).children(self.save(draw)))
            .children(retry)
            .children(value)
            .children(self.controls(draw));
        let (height, padding) = if self.is_compact { (40.0, [6.0, 12.0]) } else { (52.0, [10.0, 16.0]) };
        let line = row()
            .key(&*self.key)
            .role(Role::Group.aria())
            .label(draw.say(&self.title))
            .items_center()
            .gap(16.0)
            .min_h(height)
            .py(padding[0])
            .pr(padding[1])
            .pl(if self.is_nested { 40.0 } else { 16.0 })
            .children(lead)
            .children(mark)
            .child(wrapping_row().grow(1.0).shrink().gap(16.0).child(words).child(right));
        if self.is_alert || self.status == SaveStatus::Error { line.fill(palette.danger.surface.color()) } else { line }
    }

    fn width(&self) -> Width {
        Width::Full
    }
}
