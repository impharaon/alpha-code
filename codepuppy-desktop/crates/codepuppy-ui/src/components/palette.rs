//! `CommandPalette`: one field that finds chats, files, extensions, settings and commands, and opens them.

use rune::{El, PointerHandler, ScrollSpec, TextHighlight, col, el, row};

use super::draw::{Draw, popup_surface, rest};
use super::item::item_key;
use super::keys::drawn_cap;
use super::layout::{TextSize, Weight};
use super::{Button, EmptyState, Fact, NodeKey, Part, Role, UiIntent, Width};
use crate::i18n::Message;
use crate::icons::{IconName, icon};
use crate::tokens::{focus, leading, radius};
use crate::widgets::TextBox;

pub(super) mod rank;

use rank::{PaletteGroup, PaletteItem, marked};

/// What stands there while nothing is found. That a part could not be searched stands below the entries as well.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PaletteState {
    /// Nothing is searched for yet.
    #[default]
    Start,
    Searching,
    Nothing,
    /// The files could not be searched; they are asked for once more while it is busy.
    Failed {
        is_busy: bool,
    },
}

/// The search over everything, over the page: it is open while it is in the tree.
///
/// Typing, the arrow keys and Return work in the field; `rows` are the entries that fit, as
/// [`ranked`](super::ranked) orders them.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct CommandPalette {
    /// Key of the field.
    pub key: &'static str,
    pub query: String,
    pub preedit: Option<String>,
    pub rows: Vec<PaletteItem>,
    /// The entry Return opens.
    pub active: usize,
    pub state: PaletteState,
    pub sends: PaletteSends,
}

/// What the keys and presses in a [`CommandPalette`] send. A press on an entry is a
/// [`UiIntent::Choose`] with its key and index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PaletteSends {
    /// Return.
    pub open: UiIntent,
    /// The arrow up and the arrow down.
    pub steps: [UiIntent; 2],
    /// The list whose [`UiIntent::Choose`] says that the pointer moves over an entry.
    pub over: &'static str,
    pub retry: UiIntent,
    /// Escape and a press outside.
    pub close: UiIntent,
}

/// The key of the entry at `index` of the palette `key`.
pub fn palette_row_key(key: &str, index: usize) -> String {
    item_key(key, index)
}

impl CommandPalette {
    pub fn new(key: &'static str, query: impl Into<String>, sends: PaletteSends) -> CommandPalette {
        CommandPalette {
            key,
            query: query.into(),
            preedit: None,
            rows: Vec::new(),
            active: 0,
            state: PaletteState::default(),
            sends,
        }
    }

    with! {
        fn rows(rows: Vec<PaletteItem>) => rows = rows;
        /// The entry Return opens.
        fn active(index: usize) => active = index;
        /// What stands there while there is no entry.
        fn state(state: PaletteState) => state = state;
    }

    fn field(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let key = self.key;
        let style = draw.style(TextSize::Title, Weight::Regular);
        let active = (!self.rows.is_empty()).then(|| palette_row_key(key, self.active));
        let text = draw.host.text_box(&TextBox {
            key,
            label: draw.word(Message::PaletteHint),
            content: &self.query,
            preedit: self.preedit.as_deref(),
            placeholder: draw.word(Message::PaletteHint),
            described: None,
            active: active.as_deref(),
            is_selected: draw.selected == Some(key),
            is_editable: true,
            is_enabled: true,
            is_invalid: false,
            is_required: false,
            is_multiline: false,
            submit: Some(self.sends.open),
            commit: None,
            font: style.lh(style.size * leading::NORMAL),
            ink: palette.text_primary,
            padding: [1.0, 2.0, 1.0, 2.0],
            least: 0.0,
        });
        let text = col().grow(1.0).min_w(0.0).child(text);
        row()
            .w_full()
            .min_h(52.0)
            .items_center()
            .gap(10.0)
            .px(16.0)
            .border_sides([0.0, 0.0, 1.0, 0.0], palette.border_faint.color())
            .child(icon(IconName::Search, 18.0, palette.text_muted))
            .child(text.focus_within_ring(focus::WIDTH, focus::GAP, draw.theme.of_keyboard(palette.focus_ring)))
            .child(cap(draw, "esc"))
    }

    fn row(&self, draw: &Draw<'_>, index: usize, item: &PaletteItem) -> El {
        let palette = draw.palette();
        let key = self.key;
        let is_active = index == self.active;
        let faint = if is_active { palette.text_secondary } else { palette.text_muted };
        let label = draw.line(item.label.clone(), TextSize::Label, Weight::Regular, palette.text_primary);
        let label = match marked(&item.label, &self.query) {
            Some(part) => label.text_highlight(TextHighlight::new(part, palette.mark.color())),
            None => label,
        };
        let place =
            item.place.as_ref().map(|place| draw.line(place.clone(), TextSize::Caption, Weight::Regular, faint));
        let end = match &item.end {
            _ if is_active => Some(cap(draw, "⏎")),
            Some(end) => Some(draw.line(end.clone(), TextSize::Caption, Weight::Regular, faint)),
            None => None,
        };
        let name = [Some(&item.label), item.place.as_ref(), item.end.as_ref()];
        let name: Vec<&str> = name.into_iter().flatten().map(String::as_str).collect();
        let (over, send) = (UiIntent::Choose { listbox: self.sends.over, index }, std::rc::Rc::clone(&draw.send));
        let row = row()
            .key(palette_row_key(key, index))
            .role(Role::Option.aria())
            .label(name.join(", "))
            .a11y_selected(is_active)
            .w_full()
            .items_center()
            .gap(10.0)
            .px(10.0)
            .py(draw.inset(38.0, TextSize::Label))
            .radius(radius::MD)
            .child(icon(item.icon, 16.0, palette.text_secondary))
            .child(label)
            .children(place)
            .child(rest(10.0))
            .children(end);
        let row = if is_active { row.fill(palette.overlay_active.color()) } else { row };
        // Only a pointer that moves chooses: entries that come to stand under one that rests do not.
        let row = row.on_pointer_move_local_handler(PointerHandler::from_erased(move |state, _, _| {
            if !is_active {
                send(state, over);
            }
        }));
        row.on_press(draw.press(UiIntent::Choose { listbox: self.key, index }))
    }

    fn list(&self, draw: &Draw<'_>) -> Vec<El> {
        let palette = draw.palette();
        let mut lines = Vec::new();
        for (index, item) in self.rows.iter().enumerate() {
            if index == 0 || self.rows[index - 1].group != item.group {
                let words = draw.word(item.group.message());
                let words = draw.label(words, TextSize::Caption, Weight::Medium, palette.text_muted);
                lines.push(row().pt(8.0).px(10.0).pb(4.0).child(words));
            }
            lines.push(self.row(draw, index, item));
        }
        lines
    }

    fn again(&self, is_busy: bool) -> Button {
        let again = Button::new(format!("{}:retry", self.key), Message::CommonRetry).sm().busy(is_busy);
        again.press(self.sends.retry)
    }

    /// What stands below the entries while a part of the search is missing.
    fn missing(&self, draw: &Draw<'_>) -> Option<El> {
        let PaletteState::Failed { is_busy } = self.state else { return None };
        if self.rows.is_empty() {
            return None;
        }
        let words = draw.word(Message::PaletteFailed);
        let words = draw.words(words, TextSize::Label, Weight::Regular, draw.palette().text_secondary);
        let line = row()
            .w_full()
            .items_center()
            .gap(10.0)
            .px(16.0)
            .py(draw.inset(44.0, TextSize::Label))
            .border_sides([1.0, 0.0, 0.0, 0.0], draw.palette().border_faint.color())
            .child(words)
            .child(rest(10.0))
            .child(self.again(is_busy).draw(draw));
        Some(line)
    }

    fn nothing(&self, draw: &Draw<'_>) -> El {
        let key = self.key;
        let (words, again) = match self.state {
            PaletteState::Start => (Message::PaletteStart, None),
            PaletteState::Searching => (Message::PaletteSearching, None),
            PaletteState::Nothing => (Message::PaletteNothing, None),
            PaletteState::Failed { is_busy } => (Message::PaletteFailed, Some(self.again(is_busy))),
        };
        let state = EmptyState::new(format!("{key}:state"), words).icon(IconName::Search);
        state.actions(again.into_iter().map(Into::into).collect()).draw(draw)
    }
}

impl PaletteGroup {
    pub(crate) const fn message(self) -> Message {
        match self {
            Self::Settings => Message::PaletteSettings,
            Self::Chats => Message::PaletteChats,
            Self::Files => Message::PaletteFiles,
            Self::Extensions => Message::PaletteExtensions,
            Self::Commands => Message::PaletteCommands,
        }
    }
}

/// A key as it is written here, which a reader does not need.
fn cap(draw: &Draw<'_>, key: &str) -> El {
    drawn_cap(draw, key.to_owned()).a11y_hidden()
}

impl Part for CommandPalette {
    fn key(&self) -> &str {
        self.key
    }

    fn role(&self) -> Role {
        Role::Textbox
    }

    fn compose(&mut self, text: &str) {
        self.preedit = Some(text.to_owned());
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        let PaletteSends { open, steps, over, retry, close } = self.sends;
        [open, steps[0], steps[1], UiIntent::Choose { listbox: over, index: 0 }, retry, close]
            .into_iter()
            .for_each(|sent| tell(Fact::Sends(Some(sent))));
    }

    fn width(&self) -> Width {
        Width::Own
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let body = col().w_full().padding(6.0);
        let body = if self.rows.is_empty() {
            body.child(self.nothing(draw))
        } else {
            body.role(Role::Listbox.aria()).label(draw.word(Message::PaletteResults)).children(self.list(draw))
        };
        let body = col().w_full().min_h(0.0).max_h(520.0).shrink().scroll(ScrollSpec::default()).child(body);
        let hint = |keys: &[&str], words: Message| {
            let words = draw.label(draw.word(words), TextSize::Caption, Weight::Regular, palette.text_muted);
            row().items_center().gap(6.0).children(keys.iter().map(|key| cap(draw, key))).child(words)
        };
        let foot = row()
            .a11y_hidden()
            .w_full()
            .flex_wrap()
            .items_center()
            .gap(16.0)
            .px(14.0)
            .py(draw.inset(36.0, TextSize::Caption))
            .fill(palette.subtle_background.color())
            .corners([0.0, 0.0, radius::XL, radius::XL])
            .border_sides([1.0, 0.0, 0.0, 0.0], palette.border_faint.color())
            .child(hint(&["↑", "↓"], Message::PaletteChoose))
            .child(hint(&["⏎"], Message::PaletteOpen))
            .child(el().grow(1.0))
            .child(hint(&["esc"], Message::CommonClose));
        let (steps, send) = (self.sends.steps, std::rc::Rc::clone(&draw.send));
        let panel = popup_surface(col(), draw.theme)
            .radius(radius::XL)
            .w(640.0)
            .max_w_full()
            .max_h_full()
            .child(self.field(draw))
            .child(body)
            .children(self.missing(draw))
            .child(foot)
            .on_key_handler(rune::KeyHandler::from_erased(move |state, event, _| {
                let step = match event.key {
                    _ if event.mods != rune::Mods::NONE => None,
                    rune::Key::Up => Some(steps[0]),
                    rune::Key::Down => Some(steps[1]),
                    _ => None,
                };
                if let Some(step) = step {
                    send(state, step);
                }
                step.is_some()
            }));
        let key: NodeKey = format!("{}:panel", self.key).into();
        let over = super::dialog::Over {
            key: &key,
            role: Role::Dialog,
            name: draw.word(Message::PaletteTitle).to_owned(),
            described: None,
            close: Some(self.sends.close),
            closes_outside: true,
        };
        over.mount(draw, panel, col().center().pt(96.0).px(24.0))
    }
}
