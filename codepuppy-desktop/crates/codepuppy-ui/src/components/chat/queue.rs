//! The messages that wait until the answer that is being written is done.

use rune::{El, col, row};

use super::super::draw::Draw;
use super::super::layout::{TextSize, Weight};
use super::super::menu::{Menu, MenuItem};
use super::super::status::{Status, StatusMark};
use super::super::{ChoiceLabel, Fact, IconButton, Node, NodeKey, Part, Role};
use crate::i18n::Message;
use crate::icons::IconName;
use crate::tokens::radius;

/// One message that waits.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct QueuedInput {
    pub text: String,
    pub is_steering: bool,
    pub items: Vec<MenuItem>,
    pub last: Option<MenuItem>,
}

impl QueuedInput {
    pub fn new(text: impl Into<String>) -> QueuedInput {
        QueuedInput { text: text.into(), is_steering: false, items: Vec::new(), last: None }
    }

    with! {
        /// It goes into the answer that is being written, and does not wait for its end.
        fn steering(is_steering: bool) => is_steering = is_steering;
        /// What can be done with it.
        fn items(items: Vec<MenuItem>) => items = items;
        /// What takes it away, after a line.
        fn removes(item: MenuItem) => last = Some(item);
    }
}

/// The key of the button with what can be done with the message at `index` of the bar `key`.
pub fn queued_menu_key(key: &str, index: usize) -> String {
    format!("{key}#{index}:menu")
}

/// The messages that wait, on the upper edge of the composer, each with a menu of what can be done with it. From
/// two on it says how many there are.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct QueuedInputsBar {
    pub key: NodeKey,
    pub label: ChoiceLabel,
    pub rows: Vec<QueuedInput>,
    /// The menu of each row, so that a walk over the page finds them.
    menus: Vec<Node>,
}

impl QueuedInputsBar {
    /// `label` is what it is called, for a reader.
    pub fn new(key: impl Into<NodeKey>, label: impl Into<ChoiceLabel>, rows: Vec<QueuedInput>) -> QueuedInputsBar {
        let key = key.into();
        let menus = rows.iter().enumerate().map(|(index, row)| {
            let trigger =
                IconButton::new(queued_menu_key(&key, index), IconName::More, Message::ConversationQueuedMenu);
            let menu = Menu::new(trigger.sm()).items(row.items.iter().cloned());
            match &row.last {
                Some(last) if row.items.is_empty() => menu.item(last.clone()),
                Some(last) => menu.separator().item(last.clone()),
                None => menu,
            }
            .into()
        });
        let menus = menus.collect();
        QueuedInputsBar { key, label: label.into(), rows, menus }
    }
}

impl Part for QueuedInputsBar {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Group
    }

    fn nodes(&self) -> &[Node] {
        &self.menus
    }

    fn nodes_mut(&mut self) -> &mut [Node] {
        &mut self.menus
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.label)));
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let count = (self.rows.len() > 1).then(|| {
            let count = draw.line(self.rows.len().to_string(), TextSize::Micro, Weight::Medium, palette.text_secondary);
            let badge = row().min_w(18.0).px(5.0).py(1.0).justify_center().radius(radius::FULL);
            let badge = badge.fill(palette.inset_background.color()).child(count.font_features([(*b"tnum", 1)]));
            row().w_full().items_center().min_h(24.0).pl(6.0).pr(2.0).a11y_hidden().child(badge)
        });
        let rows = self.rows.iter().zip(&self.menus).enumerate().map(|(index, (waits, menu))| {
            let (ground, ink) = if waits.is_steering {
                (palette.info.surface, palette.info.on_surface)
            } else {
                (palette.inset_background, palette.text_secondary)
            };
            let number = rune::text((index + 1).to_string()).font(draw.theme.typography.strong(10.0));
            let number = row()
                .size(16.0, 16.0)
                .shrink_by(0.0)
                .center()
                .radius(radius::FULL)
                .child(number.color(ink.color()).font_features([(*b"tnum", 1)]));
            // Its lines are one: what there is of it stands in the chat when it is sent.
            let words = waits.text.split_whitespace().collect::<Vec<_>>().join(" ");
            let words = draw.line(words, TextSize::Small, Weight::Regular, palette.text_primary);
            let steers = waits.is_steering.then(|| {
                let key = format!("{}#{index}:steers", self.key);
                let status = StatusMark::new(key, Status::Running).label(Message::ConversationQueuedSteering);
                status.pill().draw(draw).shrink_by(0.0)
            });
            row()
                .key(format!("{}#{index}", self.key))
                .role(Role::ListItem.aria())
                .label(waits.text.clone())
                .w_full()
                .items_center()
                .gap(8.0)
                .min_h(30.0)
                .pl(8.0)
                .pr(2.0)
                .radius(radius::SM)
                .hover_fill(palette.overlay_hover.color())
                .child(number.fill(ground.color()).a11y_hidden())
                .child(words.grow(1.0))
                .children(steers)
                .child(draw.host.node(menu).shrink_by(0.0))
        });
        // Its lower edge is the upper edge of the composer.
        col()
            .key(&*self.key)
            .role(Role::List.aria())
            .label(draw.say(&self.label))
            .mx(12.0)
            .mb(-1.0)
            .padding(4.0)
            .corners([12.0, 12.0, 0.0, 0.0])
            .fill(palette.subtle_background.color())
            .border(1.0, palette.border.color())
            .children(count)
            .children(rows)
    }
}
