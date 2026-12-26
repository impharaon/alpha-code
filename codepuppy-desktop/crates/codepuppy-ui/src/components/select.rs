//! `Select`: one of many things, in a list that opens under the control.

use rune::{El, HasPopup, col, row};

use super::draw::{Draw, Mark, outlined, popup_surface, raised, rest, ringed, soft};
use super::field::Around;
use super::item::{Chosen, Item, ListKey, item_key};
use super::layout::{TextSize, Weight};
use super::popup::{Hung, Place, popup_body};
use super::{ChoiceLabel, Fact, Gate, OptionalLabel, Part, Role, UiIntent, Width};
use crate::i18n::Message;
use crate::icons::{IconName, icon};

use crate::tokens::radius;

/// One of many things, in a list that opens under the control.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Select {
    pub key: ListKey,
    pub label: ChoiceLabel,
    pub items: Vec<Item>,
    pub chosen: Option<usize>,
    pub placeholder: Option<ChoiceLabel>,
    pub display: Option<ChoiceLabel>,
    pub hint: Option<ChoiceLabel>,
    pub error: Option<ChoiceLabel>,
    pub width: Option<u16>,
    pub is_label_hidden: bool,
    pub is_label_aside: bool,
    pub is_required: bool,
    pub is_small: bool,
    pub(crate) gate: Gate,
}

impl Select {
    /// `label` stands above it and is its name. A choice arrives as
    /// [`UiIntent::Choose`](crate::UiIntent::Choose) with `key` and the index.
    pub fn new<T: Into<Item>>(
        key: impl Into<ListKey>,
        label: impl Into<ChoiceLabel>,
        items: impl IntoIterator<Item = T>,
        chosen: impl Into<Chosen>,
    ) -> Select {
        Select {
            key: key.into(),
            label: label.into(),
            items: super::item::items(items),
            chosen: chosen.into().0,
            placeholder: None,
            display: None,
            hint: None,
            error: None,
            width: None,
            is_label_hidden: false,
            is_label_aside: false,
            is_required: false,
            is_small: false,
            gate: Gate::default(),
        }
    }

    with! {
        /// Shown while nothing is chosen, instead of 「请选择」.
        fn placeholder(words: impl Into<OptionalLabel>) => placeholder = words.into().0;
        /// Shown on the control in place of the name of what is chosen.
        fn display(words: impl Into<OptionalLabel>) => display = words.into().0;
        /// What is said about it, under it.
        fn hint(words: impl Into<OptionalLabel>) => hint = words.into().0;
        /// What is wrong with it, under it in place of the hint.
        fn error(words: impl Into<OptionalLabel>) => error = words.into().0;
        /// How wide it is; its list is as wide.
        fn width(points: u16) => width = Some(points);
        /// The label is only read: something beside the control says it.
        fn label_hidden() => is_label_hidden = true;
        /// The label stands before it instead of above it.
        fn label_aside() => is_label_aside = true;
        /// It has to be chosen: a star after the label.
        fn required() => is_required = true;
        /// 28 points high instead of 32.
        fn sm() => is_small = true;
    }
    gated!();
}

/// One line of a popup that can be chosen, with the highlight the keys and the pointer share.
pub(crate) fn popup_line(draw: &Draw<'_>, key: String, role: Role, name: String) -> El {
    line(draw, key, role, name).no_focus_ring().focus_highlight(draw.palette().overlay_hover.color())
}

fn line(draw: &Draw<'_>, key: String, role: Role, name: String) -> El {
    row()
        .key(key)
        .role(role.aria())
        .label(name)
        .focusable(true)
        .w_full()
        .items_center()
        .gap(8.0)
        .px(8.0)
        .py(draw.inset(30.0, TextSize::Label))
        .radius(radius::SM)
}

/// One choice of a [`Node::Listbox`], which looks like the options of a select; a press sends `choose`.
pub(crate) fn listbox_option(draw: &Draw<'_>, key: String, choice: &crate::Choice, choose: UiIntent) -> El {
    let palette = draw.palette();
    let ink = if choice.enabled { palette.text_primary } else { palette.text_disabled };
    let label = draw.say(&choice.label);
    let option = ringed(line(draw, key, Role::Option, label.clone()), palette)
        .a11y_selected(choice.selected)
        .child(draw.label(label, TextSize::Label, Weight::Regular, ink))
        .child(rest(8.0))
        .children(choice.selected.then(|| icon(IconName::Check, 14.0, palette.text_primary)));
    if choice.enabled {
        soft(option).hover_fill(palette.overlay_hover.color()).press_on_return().on_press(draw.press(choose))
    } else {
        option.disabled(true)
    }
}

impl Part for Select {
    fn key(&self) -> &str {
        self.key.as_str()
    }

    fn role(&self) -> Role {
        Role::Combobox
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.label)));
        let more = [&self.placeholder, &self.display, &self.hint, &self.error];
        more.into_iter().for_each(|words| tell(Fact::Words(words.as_ref())));
        self.items.iter().for_each(|item| item.facts(tell));
        self.gate.facts(tell);
        tell(Fact::Sends(Some(self.key.choice(0, self.items.len()))));
    }

    fn width(&self) -> Width {
        if self.width.is_some() { Width::Own } else { Width::Full }
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let key = self.key.as_str();
        let name = draw.say(&self.label);
        let is_usable = self.gate.is_usable();
        let is_open = is_usable && draw.memory.is_open(key);
        let chosen = self.chosen.and_then(|index| self.items.get(index));
        let around = Around {
            label: (!self.is_label_hidden).then_some(&self.label),
            is_required: self.is_required,
            hint: self.hint.as_ref(),
            error: self.error.as_ref(),
            is_aside: self.is_label_aside,
        };

        let (words, ink) = match (&self.display, chosen) {
            (Some(display), _) => (draw.say(display), palette.text_primary),
            (None, Some(item)) => (draw.say(&item.label), palette.text_primary),
            (None, None) => {
                let words = self.placeholder.as_ref().map(|words| draw.say(words));
                (words.unwrap_or_else(|| draw.word(Message::CommonChoose).to_owned()), palette.text_muted)
            }
        };
        let ink = if is_usable { ink } else { palette.text_disabled };
        let (height, size) = if self.is_small { (28.0, TextSize::Small) } else { (32.0, TextSize::Label) };
        let marked = chosen.filter(|item| !matches!(item.mark, None | Some(Mark::Icon(_))));
        let mut control = row()
            .key(key)
            .role(Role::Combobox.aria())
            .label(name.clone())
            .a11y_value(words.clone())
            .has_popup(HasPopup::Listbox)
            .expanded(is_open)
            .focusable(true)
            .items_center()
            .gap(6.0)
            .pl(10.0)
            .pr(8.0)
            .py(draw.inset(height, size))
            .radius(radius::SM)
            .max_w_full()
            .shrink()
            .children(marked.and_then(|item| item.lead(draw, palette.text_secondary)))
            .child(draw.line(words, size, Weight::Regular, ink))
            .child(rest(4.0))
            .child(icon(IconName::ChevronsUpDown, 14.0, palette.text_muted));
        if let Some(width) = self.width {
            control = control.w(f32::from(width));
        }
        if let Some(described) = around.described(draw) {
            control = control.description(described);
        }
        if self.error.is_some() {
            control = control.invalid(true);
        }
        if self.is_required {
            control = control.required(true);
        }
        let control = if is_usable {
            let ground = raised(control.fill(palette.panel_background.color()), draw.theme.shadows.xs);
            let line = match (is_open, self.error.is_some()) {
                (true, _) => palette.focus_ring,
                (false, true) => palette.danger.foreground,
                (false, false) => palette.border,
            };
            let ground = outlined(ground, line);
            let ground = if is_open { ground.outline(3.0, 0.0, palette.overlay_active.color()) } else { ground };
            let control = soft(ringed(ground, palette)).hover_fill(palette.muted_background.color());
            // Rune opens a combobox with the arrows too.
            control.press_on_return().on_press(draw.opener(key, None))
        } else {
            let held = control.fill(palette.muted_background.color());
            if self.gate.reason.is_some() { held.aria_disabled(true) } else { held.disabled(true) }
        };
        let (memory, trigger) = (draw.memory.clone(), key.to_owned());
        let control = control.on_layout_any(move |[_, _, width, _], tx| {
            memory.measure(&trigger, width);
            tx.live_only();
        });
        let control = if is_open { self.with_list(draw, control, name) } else { control };
        around.drawn(draw, key, draw.gated(key, &self.gate, control))
    }
}

impl Select {
    /// The open list under `control`, as wide as it, but not narrower than 180 points.
    fn with_list(&self, draw: &Draw<'_>, control: El, name: String) -> El {
        let palette = draw.palette();
        let key = self.key.as_str();
        let count = self.items.len();
        let first = self.items.iter().position(|item| item.gate.is_usable());
        let at = self.chosen.filter(|index| self.items.get(*index).is_some_and(|item| item.gate.is_usable())).or(first);
        let options = self.items.iter().enumerate().map(|(index, item)| {
            let is_on = self.chosen == Some(index);
            let is_usable = item.gate.is_usable();
            let ink = if is_usable { palette.text_primary } else { palette.text_disabled };
            let label = draw.say(&item.label);
            let detail = item.detail.as_ref().map(|detail| draw.say(detail));
            let words = col().shrink().child(draw.line(label.clone(), TextSize::Label, Weight::Regular, ink)).children(
                item.gate
                    .reason
                    .as_ref()
                    .map(|reason| draw.label(draw.say(reason), TextSize::Caption, Weight::Regular, palette.text_muted)),
            );
            let mut option = popup_line(draw, item_key(key, index), Role::Option, label)
                .a11y_selected(is_on)
                .position_in_set(index + 1, count)
                .children(item.lead(draw, palette.text_secondary))
                .child(words)
                .child(rest(8.0))
                .children(
                    detail
                        .clone()
                        .map(|detail| draw.label(detail, TextSize::Caption, Weight::Regular, palette.text_muted)),
                )
                .children(is_on.then(|| icon(IconName::Check, 14.0, palette.text_primary)));
            let said = item.gate.reason.as_ref().map(|reason| draw.say(reason)).or(detail);
            if let Some(said) = said {
                option = option.description(said);
            }
            if at == Some(index) {
                option = option.autofocus();
            }
            if !is_usable {
                return option.disabled(true);
            }
            let (close, choose) = (draw.closer(key), draw.press(self.key.choice(index, count)));
            option.press_on_return().on_press(rune::TxHandler::from_erased(move |mut state, tx| {
                close.call(state.reborrow(), tx);
                choose.call(state, tx);
            }))
        });
        let shown = at.map(|index| item_key(key, index));
        let width = self.width.map_or_else(|| draw.memory.width_of(key).max(180.0), f32::from);
        let list = popup_surface(col(), draw.theme)
            .role(Role::Listbox.aria())
            .label(name)
            .focus_group()
            .w(width)
            .padding(4.0)
            .child(popup_body().children(options))
            .on_mount_any(move |tx| {
                if let Some(shown) = &shown {
                    tx.scroll_into_view(shown.clone());
                }
            });
        let list = draw.forgets(key, list);
        Hung::beside(Place::BottomStart, 4.0).hang(control.controls(super::popup_key(key)), key, list, draw.closer(key))
    }
}
