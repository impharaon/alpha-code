//! The messages that wait until the answer that is being written is done.

use rune::{El, col, row};

use super::super::draw::Draw;
use super::super::layout::{TextSize, Weight};
use super::super::menu::{Menu, MenuItem};
use super::super::status::{Status, StatusMark};
use super::super::{Button, ChoiceLabel, Fact, IconButton, Node, NodeKey, OptionalLabel, Part, Role, UiIntent};
use crate::i18n::Message;
use crate::icons::IconName;
use crate::tokens::radius;

/// One message that waits.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct QueuedInput {
    pub text: String,
    pub note: Option<ChoiceLabel>,
    pub is_steering: bool,
    pub items: Vec<MenuItem>,
    pub last: Option<MenuItem>,
}

impl QueuedInput {
    pub fn new(text: impl Into<String>) -> QueuedInput {
        QueuedInput { text: text.into(), note: None, is_steering: false, items: Vec::new(), last: None }
    }

    with! {
        /// Short note shown beside the text (e.g. run tier or attached review comments).
        fn note(words: impl Into<OptionalLabel>) => note = words.into().0;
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

/// The messages that wait, over the composer, each with a menu of what can be done with it. From two on it says
/// how many there are.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct QueuedInputsBar {
    pub key: NodeKey,
    pub label: ChoiceLabel,
    pub rows: Vec<QueuedInput>,
    /// The menu of each actionable row and then 「清空」, so that a walk over the page finds them.
    controls: Vec<Node>,
    /// Whether the last control in `controls` is 「清空」.
    has_clear: bool,
}

impl QueuedInputsBar {
    /// `label` is what it is called, for a reader.
    pub fn new(key: impl Into<NodeKey>, label: impl Into<ChoiceLabel>, rows: Vec<QueuedInput>) -> QueuedInputsBar {
        let key = key.into();
        let menus = rows.iter().enumerate().filter_map(|(index, row)| {
            if row.items.is_empty() && row.last.is_none() {
                return None;
            }
            let trigger =
                IconButton::new(queued_menu_key(&key, index), IconName::More, Message::ConversationQueuedMenu);
            let menu = Menu::new(trigger.sm()).items(row.items.iter().cloned());
            Some(
                match &row.last {
                    Some(last) if row.items.is_empty() => menu.item(last.clone()),
                    Some(last) => menu.separator().item(last.clone()),
                    None => menu,
                }
                .into(),
            )
        });
        let controls = menus.collect();
        QueuedInputsBar { key, label: label.into(), rows, controls, has_clear: false }
    }

    /// 「清空」 beside the count sends this: none of them is sent then.
    #[must_use]
    pub fn clear(mut self, intent: impl Into<UiIntent>) -> QueuedInputsBar {
        let actionable = self.rows.iter().filter(|row| !row.items.is_empty() || row.last.is_some()).count();
        if actionable > 1 {
            let clear = Button::ghost(format!("{}:clear", self.key), Message::ConversationQueuedClear);
            self.controls.push(clear.xs().press(intent).into());
            self.has_clear = true;
        }
        self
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
        &self.controls
    }

    fn nodes_mut(&mut self) -> &mut [Node] {
        &mut self.controls
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.label)));
        for row in &self.rows {
            tell(Fact::Words(row.note.as_ref()));
        }
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let count = (self.rows.len() > 1).then(|| {
            let ink = palette.text_secondary;
            let count = draw.label(self.rows.len().to_string(), TextSize::Caption, Weight::Medium, ink);
            let badge = row().min_w(18.0).px(5.0).py(draw.inset(18.0, TextSize::Caption)).justify_center();
            let badge = badge.radius(radius::FULL).fill(palette.muted_background.color());
            let badge = badge.child(count.font_features([(*b"tnum", 1)])).a11y_hidden();
            let clear = self
                .has_clear
                .then(|| self.controls.last())
                .flatten()
                .map(|clear| draw.host.node(clear).shrink_by(0.0));
            let line = row().w_full().items_center().justify_between().min_h(24.0).pl(6.0).pr(2.0);
            line.child(badge).children(clear)
        });
        let menu_count = self.controls.len().saturating_sub(usize::from(self.has_clear));
        let mut menus = self.controls[..menu_count].iter();
        let rows: Vec<_> = self
            .rows
            .iter()
            .enumerate()
            .map(|(index, waits)| {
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
                let note_text = waits.note.as_ref().map(|note| draw.say(note));
                let note = note_text.as_ref().map(|note| {
                    draw.line(note.clone(), TextSize::Caption, Weight::Regular, palette.text_muted).shrink_by(0.0)
                });
                let row_label = match &note_text {
                    Some(note) => format!("{} · {note}", waits.text),
                    None => waits.text.clone(),
                };
                let steers = waits.is_steering.then(|| {
                    let key = format!("{}#{index}:steers", self.key);
                    let status = StatusMark::new(key, Status::Running).label(Message::ConversationQueuedSteering);
                    status.pill().draw(draw).shrink_by(0.0)
                });
                let menu = (!waits.items.is_empty() || waits.last.is_some())
                    .then(|| menus.next())
                    .flatten()
                    .map(|menu| draw.host.node(menu).shrink_by(0.0));
                row()
                    .key(format!("{}#{index}", self.key))
                    .role(Role::ListItem.aria())
                    .label(row_label)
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
                    .children(note)
                    .children(steers)
                    .children(menu)
            })
            .collect();
        // It is open below, towards the composer.
        col()
            .key(&*self.key)
            .role(Role::List.aria())
            .label(draw.say(&self.label))
            .mx(12.0)
            .pt(4.0)
            .px(4.0)
            .pb(3.0)
            .corners([12.0, 12.0, 0.0, 0.0])
            .fill(palette.subtle_background.color())
            .border_sides([1.0, 1.0, 0.0, 1.0], palette.border.color())
            .children(count)
            .children(rows)
    }
}
