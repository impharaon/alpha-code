//! The files that go with a message, and what was written on lines of the changes, as they stand over its text.

use rune::{El, Icon, col, el, row};

use super::super::draw::{Draw, ringed};
use super::super::layout::{TextSize, Weight};
use super::super::{ChoiceLabel, Fact, NodeKey, OptionalLabel, Part, Role, UiIntent, Width};
use crate::icons::{IconName, icon, stroked};
use crate::tokens::{focus, radius};

/// How far a file that goes with a message is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum AttachmentState {
    #[default]
    Ready,
    /// It is being read or changed into something the model understands.
    Busy,
    Failed,
}

/// The sheet with the kind of the file on it.
static SHEET: Icon = Icon {
    name: "attachment-sheet",
    view: 40.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="1.4"><path d="M11 5h13l7 7v21a2 2 0 0 1-2 2H11a2 2 0 0 1-2-2V7a2 2 0 0 1 2-2z"/><path d="M24 5v7h7"/></g>"#,
};
static CROSS: Icon = stroked!("attachment-remove", "2.4", r#"<path d="M7 7l10 10M17 7L7 17"/>"#);

/// A file that goes with a message, with the button that takes it away; or something small that goes along.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct AttachmentChip {
    pub key: NodeKey,
    pub name: String,
    pub state: AttachmentState,
    pub detail: Option<ChoiceLabel>,
    pub is_sent: bool,
    /// The icon of something small, which is no file.
    pub small: Option<IconName>,
    /// The key of the button it is, and what a press on it sends.
    pub press: Option<(NodeKey, UiIntent)>,
    /// The key of the button that takes it away, its name and what it sends.
    pub remove: Option<(NodeKey, ChoiceLabel, UiIntent)>,
}

impl AttachmentChip {
    pub fn new(key: impl Into<NodeKey>, name: impl Into<String>) -> AttachmentChip {
        AttachmentChip {
            key: key.into(),
            name: name.into(),
            state: AttachmentState::default(),
            detail: None,
            is_sent: false,
            small: None,
            press: None,
            remove: None,
        }
    }

    with! {
        fn state(state: AttachmentState) => state = state;
        /// What there is to know under its name: how large it is, what is done with it, why it failed.
        fn detail(words: impl Into<OptionalLabel>) => detail = words.into().0;
        /// It went with a message of the chat.
        fn sent() => is_sent = true;
        /// It is no file but something small on one line, with this icon.
        fn small(icon: IconName) => small = Some(icon);
    }

    /// A press on it sends this. The button has a key of its own.
    #[must_use]
    pub fn press(mut self, key: impl Into<NodeKey>, press: impl Into<UiIntent>) -> AttachmentChip {
        self.press = Some((key.into(), press.into()));
        self
    }

    /// The button that takes it away.
    #[must_use]
    pub fn remove(
        mut self,
        key: impl Into<NodeKey>,
        words: impl Into<ChoiceLabel>,
        press: impl Into<UiIntent>,
    ) -> AttachmentChip {
        self.remove = Some((key.into(), words.into(), press.into()));
        self
    }

    /// `body`, which is a button if a press on it sends something.
    fn pressed(&self, draw: &Draw<'_>, body: El) -> El {
        let Some((key, press)) = &self.press else { return body };
        let body = body.key(&**key).role(Role::Button.aria()).label(self.name.clone()).focusable(true);
        ringed(body, draw.palette()).press_on_return().on_press(draw.press(*press))
    }

    /// The small form, with `mark` before the name.
    fn line(&self, draw: &Draw<'_>, mark: IconName) -> El {
        let palette = draw.palette();
        let name = draw.line(self.name.clone(), TextSize::Small, Weight::Regular, palette.text_primary);
        let detail = self.detail.as_ref().map(|words| {
            draw.line(draw.say(words), TextSize::Caption, Weight::Regular, palette.text_muted).shrink_by(0.0)
        });
        let body = row().h_full().items_center().gap(6.0).shrink().min_w(0.0).radius(radius::XS);
        let body = body.child(icon(mark, 14.0, palette.text_primary)).child(name).children(detail);
        let remove = self.remove.as_ref().map(|(key, words, press)| {
            let button =
                row().key(&**key).role(Role::Button.aria()).label(format!("{} {}", draw.say(words), self.name));
            let button = button.help(draw.say(words)).focusable(true).padding(2.0).shrink_by(0.0).radius(radius::XS);
            let cross = icon(IconName::X, 12.0, palette.text_muted).group_color(palette.text_primary.color());
            let button = button.hover_group().hover_fill(palette.overlay_hover.color()).child(cross);
            ringed(button, palette).press_on_return().on_press(draw.press(*press))
        });
        let line = row().key(&*self.key).role(Role::ListItem.aria()).label(self.name.clone()).help(self.name.clone());
        let line = line.h(28.0).max_w(220.0).items_center().gap(6.0).pl(6.0).pr(4.0).radius(radius::MD);
        let line = line.fill(palette.muted_background.color()).child(self.pressed(draw, body)).children(remove);
        match self.detail.as_ref().map(|words| draw.say(words)) {
            Some(said) => line.description(said),
            None => line,
        }
    }
}

/// The letters on the sheet of the file `name`.
fn kind_of(name: &str) -> String {
    match name.rsplit_once('.') {
        Some((before, kind)) if !before.is_empty() && !kind.is_empty() => kind.chars().take(4).collect::<String>(),
        _ => String::from("file"),
    }
    .to_uppercase()
}

impl Part for AttachmentChip {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::ListItem
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(self.detail.as_ref()));
        tell(Fact::Sends(self.press.as_ref().map(|(_, press)| *press)));
        if let Some((_, words, press)) = &self.remove {
            tell(Fact::Words(Some(words)));
            tell(Fact::Sends(Some(*press)));
        }
    }

    fn width(&self) -> Width {
        Width::Own
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        if let Some(mark) = self.small {
            return self.line(draw, mark);
        }
        let palette = draw.palette();
        let is_failed = self.state == AttachmentState::Failed;
        let kind = draw.theme.typography.as_code(draw.theme.typography.strong(8.5));
        let kind = rune::text(kind_of(&self.name)).font(kind).color(palette.text_secondary.color()).mt(8.0);
        let sheet = rune::icon(&SHEET, 40.0).color(palette.text_secondary.color());
        let glyph = match self.state {
            AttachmentState::Busy => row().size(40.0, 40.0).center().child(draw.loader(16.0, palette.text_muted)),
            _ => row().size(40.0, 40.0).center().child(sheet.absolute(0.0, 0.0)).child(kind),
        };
        let name = draw.line(self.name.clone(), TextSize::Small, Weight::Medium, palette.text_primary);
        let detail = self.detail.as_ref().map(|words| {
            let ink = if is_failed { palette.danger.on_surface } else { palette.text_secondary };
            draw.line(draw.say(words), TextSize::Caption, Weight::Regular, ink)
        });
        let words = col().shrink().min_w(0.0).gap(2.0).child(name).children(detail);
        let (ground, line) = if is_failed {
            (palette.danger.surface, palette.danger.foreground.color().alpha(0.45))
        } else {
            let ground = if self.is_sent { palette.panel_background } else { palette.subtle_background };
            (ground, palette.border_faint.color())
        };
        let card = row()
            .w(if self.is_sent { 248.0 } else { 216.0 })
            .min_h(56.0)
            .items_center()
            .gap(8.0)
            .py(7.0)
            .pr(10.0)
            .pl(7.0)
            .radius(10.0);
        let card = card.fill(ground.color()).border(1.0, line);
        let card = card.child(glyph.shrink_by(0.0).a11y_hidden()).child(words);
        let remove = self.remove.as_ref().map(|(key, words, press)| {
            let ink = palette.canvas.color();
            row()
                .key(&**key)
                .role(Role::Button.aria())
                .label(format!("{} {}", draw.say(words), self.name))
                .help(draw.say(words))
                .focusable(true)
                .pin(None, Some(0.0), Some(0.0), None)
                .size(20.0, 20.0)
                .center()
                .radius(radius::FULL)
                .fill(palette.text_primary.color())
                .border(1.5, palette.panel_background.color())
                .focus_ring(focus::WIDTH, 0.0, palette.focus_ring.color())
                .press_on_return()
                .on_press(draw.press(*press))
                .child(rune::icon(&CROSS, 11.0).color(ink).a11y_hidden())
        });
        let said = self.detail.as_ref().map(|words| draw.say(words));
        let item = el().key(&*self.key).role(Role::ListItem.aria()).label(self.name.clone()).shrink_by(0.0);
        let item = if self.is_sent { item } else { item.pt(6.0).pr(6.0) };
        let item = item.help(self.name.clone()).child(self.pressed(draw, card)).children(remove);
        let item = if self.state == AttachmentState::Busy { item.busy(true) } else { item };
        match said {
            Some(said) => item.description(said),
            None => item,
        }
    }
}
