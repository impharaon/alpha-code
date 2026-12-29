//! What the components are drawn with: the words and colours of the page, the shared looks of the design
//! system (outline, shadow, ring, pointer) and the way a press leaves the page.

use std::rc::Rc;
use std::sync::Arc;

use rune::{
    Curve, El, Icon, LoopSpec, OverlayTarget, Span, StateAccess, TextSelection, TextStyle, Transition, TxHandler, col,
    el, rich, row, spacer, text,
};

use super::layout::{TextSize, Weight};
use super::markdown::LINE_END;
use super::memory::Send;
use super::{Gate, Memory};
use crate::i18n::{I18nCatalog, Message};
use crate::icons::{BrandName, IconName, brand_icon, icon, provider_mark};
use crate::render::{TEXT_BOX_EMS, UiIntent, in_column, in_row};
use crate::theme::{DesktopTheme, Palette, Swatch};
use crate::tokens::{ShadowLayer, focus, leading, motion, radius, tracking};
use crate::widgets::TextBox;
use crate::{ChoiceLabel, Node, Role};

/// The layer over the window that popups, dialogs and toasts are drawn in, each over those opened before it.
pub(crate) const OVERLAYS: OverlayTarget = OverlayTarget::new("app/overlays");

/// The layer popups, dialogs and toasts are drawn in: the last child of the root of every window.
pub fn overlay_layer() -> El {
    let layer = el().key("app/overlays").pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0));
    layer.overlay_target(OVERLAYS)
}

/// `laid`, with how wide it was laid out remembered for `key`. The page is made again when that is news.
pub(crate) fn measured(memory: Memory, key: String, laid: El) -> El {
    laid.on_layout_any(move |[_, _, width, _], tx| {
        if !memory.measure(&key, width) {
            tx.live_only();
        }
    })
}

/// An element that takes no room in the page and draws `layers` over the window.
pub(crate) fn over_window(key: &str, layers: impl IntoIterator<Item = El>) -> El {
    let place = el().key(format!("{key}:place")).absolute(0.0, 0.0).size(0.0, 0.0);
    layers.into_iter().fold(place, |place, layer| place.portal(OVERLAYS, layer))
}

/// What a component asks of the page it is on.
pub(crate) trait Host {
    /// Another node of the page.
    fn node(&self, node: &Node) -> El;

    /// [`Self::node`] in the popup of the control `popup`, which a press on it closes.
    fn node_in_popup(&self, node: &Node, popup: &str) -> El;

    /// A box the application types in. Rune asks it for the type of the window's state, which only the
    /// page knows.
    fn text_box(&self, text_box: &TextBox<'_>) -> El;

    /// This page, for what is made of it when it is not drawn any more.
    fn later(&self) -> Rc<dyn Host>;
}

/// A picture in the page: straight-alpha sRGB RGBA8 pixels, rows top first. Pass the same `Arc` while it
/// stays the same.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub rgba: Arc<[u8]>,
}

/// The small picture before a name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mark {
    /// A line icon, in the colour of its place.
    Icon(IconName),
    /// The mark of another product, in its own colours.
    Brand(BrandName),
    /// The mark of the vendor with this id; one without a mark of its own gets the general one.
    Provider(String),
    /// The first letter of a name that has no picture.
    Letters(String),
    Picture(Picture),
}

/// What stands for `name` where it has no picture.
pub(crate) fn first_letter(name: &str) -> String {
    name.trim().chars().next().into_iter().flat_map(char::to_uppercase).collect()
}

impl From<IconName> for Mark {
    fn from(name: IconName) -> Mark {
        Mark::Icon(name)
    }
}

impl From<BrandName> for Mark {
    fn from(name: BrandName) -> Mark {
        Mark::Brand(name)
    }
}

impl From<Picture> for Mark {
    fn from(picture: Picture) -> Mark {
        Mark::Picture(picture)
    }
}

/// The half of a ring that turns on a busy button.
static HALF_RING: Icon = Icon {
    name: "half-ring",
    view: 14.0,
    body: r#"<path d="M2.757 2.757A6 6 0 0 1 11.243 11.243" fill="none" stroke="currentColor" stroke-width="2"/>"#,
};

/// The quarter of a ring that is seen to turn, for one with a line of 16 parts of 100 of its size, and for one
/// with 12.5.
static QUARTER: Icon = Icon {
    name: "ring-quarter",
    view: 10.0,
    body: r#"<path d="M2.03 2.03A4.2 4.2 0 0 1 7.97 2.03" fill="none" stroke="currentColor" stroke-width="1.6"/>"#,
};
static FINE_QUARTER: Icon = Icon {
    name: "ring-fine-quarter",
    view: 12.0,
    body: r#"<path d="M2.288 2.288A5.25 5.25 0 0 1 9.712 2.288" fill="none" stroke="currentColor" stroke-width="1.5"/>"#,
};

/// Stands before the space of an [`empty_cell`] when it is copied as text.
const EMPTY: &str = "\u{2063}";

/// What stands in an empty cell of a table whose words can be selected. Copying skips a text without words, and
/// the cells after it would move up. So it is a space: bold, for only then it counts in HTML, and marked in
/// plain text, where [`copied_words`] takes it out.
pub(crate) fn empty_cell(style: TextStyle) -> El {
    let space = rich(" ", vec![Span::new(0, 1).weight(700.0)]).font(style);
    space.selectable(true).copy_prefix(EMPTY)
}

/// The plain text to copy for a selection, if it is not what stands there.
pub(crate) fn copied_words(selection: &TextSelection) -> Option<String> {
    let text = selection.text();
    let is_marked = text.contains(EMPTY) || text.contains(LINE_END);
    is_marked.then(|| text.replace(&format!("{EMPTY} "), "").replace(&format!("{LINE_END} "), "\n"))
}

/// The page a component is drawn on.
pub(crate) struct Draw<'a> {
    pub catalog: &'a I18nCatalog,
    pub theme: &'a DesktopTheme,
    /// The key of the text field whose text is selected.
    pub selected: Option<&'a str>,
    pub memory: Memory,
    pub send: Send,
    pub host: &'a dyn Host,
}

/// What rows are drawn with that are made as they come into view: the page as it was when their list was
/// drawn.
#[derive(Clone)]
pub(crate) struct Later {
    catalog: I18nCatalog,
    theme: DesktopTheme,
    selected: Option<Rc<str>>,
    memory: Memory,
    send: Send,
    host: Rc<dyn Host>,
}

impl Later {
    pub fn draw(&self, drawn: impl FnOnce(&Draw<'_>) -> El) -> El {
        drawn(&Draw {
            catalog: &self.catalog,
            theme: &self.theme,
            selected: self.selected.as_deref(),
            memory: self.memory.clone(),
            send: Rc::clone(&self.send),
            host: &*self.host,
        })
    }
}

/// The page of [`Draw::lasting`]: the components on it send as it does.
struct Lasting(Later);

impl Host for Lasting {
    fn node(&self, node: &Node) -> El {
        match node {
            Node::Component(component) => {
                let page = Later { host: self.later(), ..self.0.clone() };
                page.draw(|draw| component.part().draw(draw))
            }
            _ => self.0.host.node(node),
        }
    }

    fn node_in_popup(&self, node: &Node, popup: &str) -> El {
        self.0.host.node_in_popup(node, popup)
    }

    fn text_box(&self, text_box: &TextBox<'_>) -> El {
        self.0.host.text_box(text_box)
    }

    fn later(&self) -> Rc<dyn Host> {
        Rc::new(Lasting(self.0.clone()))
    }
}

impl Draw<'_> {
    pub fn later(&self) -> Later {
        let (memory, send) = (self.memory.clone(), Rc::clone(&self.send));
        let selected = self.selected.map(Rc::from);
        Later { catalog: *self.catalog, theme: *self.theme, selected, memory, send, host: self.host.later() }
    }

    /// For what stays in the component `key` while the page is made again: a press on it leaves as the page
    /// sends one then.
    pub fn lasting(&self, key: &str) -> Later {
        let page = Later { send: self.memory.sender(key, &self.send), ..self.later() };
        Later { host: Rc::new(Lasting(page.clone())), ..page }
    }

    pub fn palette(&self) -> &'static Palette {
        self.theme.palette
    }

    /// The words of `label` in the language of the window.
    pub fn say(&self, label: &ChoiceLabel) -> String {
        match label {
            ChoiceLabel::Message(message) => self.catalog.text_or_key(message).to_owned(),
            ChoiceLabel::Text(text) => text.clone(),
        }
    }

    pub fn word(&self, message: Message) -> &'static str {
        self.catalog.text(message)
    }

    /// What a press on a control that sends `intent` does.
    pub fn press(&self, intent: UiIntent) -> TxHandler {
        let send = Rc::clone(&self.send);
        TxHandler::from_erased(move |state, _| send(state, intent))
    }

    /// As this one, but a press closes what is open under `key` before it leaves the page.
    pub fn closing(&self, key: &str) -> Draw<'_> {
        let (memory, key, send) = (self.memory.clone(), key.to_owned(), Rc::clone(&self.send));
        let send = Rc::new(move |state: StateAccess<'_>, intent| {
            memory.close(&key);
            send(state, intent);
        });
        Draw { send, memory: self.memory.clone(), ..*self }
    }

    pub fn nodes(&self, nodes: &[Node]) -> Vec<El> {
        nodes.iter().map(|node| self.host.node(node)).collect()
    }

    /// The nodes of a column: each as wide as the column, but a button or a badge.
    pub fn in_column(&self, nodes: &[Node]) -> Vec<El> {
        in_column(nodes, |node| self.host.node(node)).collect()
    }

    /// The nodes of a row: one that takes text is as wide as the others leave it.
    pub fn in_row(&self, nodes: &[Node]) -> Vec<El> {
        in_row(nodes, self.theme.typography.body, |node| self.host.node(node)).collect()
    }

    // ── room ────────────────────────────────────────────────────────────────────────────

    /// Words that take the room the buttons beside them leave in a [`wrapping_row`]. When that is less than
    /// a few letters the buttons go under them.
    pub fn beside_buttons(&self, words: El) -> El {
        words.grow(1.0).shrink().flex_basis(self.theme.typography.body * TEXT_BOX_EMS)
    }

    /// Whether two columns side by side have room for words of the size the user chose.
    pub fn has_room_for_columns(&self) -> bool {
        self.theme.typography.body < 24.0
    }

    /// `laid`, with how wide it was laid out remembered for `key`. The page is made again when that is news.
    pub fn measured(&self, key: &str, laid: El) -> El {
        measured(self.memory.clone(), key.to_owned(), laid)
    }

    // ── text ────────────────────────────────────────────────────────────────────────────

    pub fn style(&self, size: TextSize, weight: Weight) -> TextStyle {
        let scale = &self.theme.typography;
        let points = size.points(scale);
        match weight {
            Weight::Regular => scale.regular(points),
            Weight::Medium => scale.medium(points),
            Weight::Strong => scale.strong(points),
        }
    }

    /// Words of the page itself: they wrap, and are read.
    pub fn words(&self, words: impl Into<String>, size: TextSize, weight: Weight, ink: Swatch) -> El {
        let style = self.style(size, weight);
        text(words.into()).font(style.lh(style.size * leading::NORMAL)).color(ink.color()).shrink().wrap_anywhere()
    }

    /// Words of a control. Its name already says them, so they are not read again; what is wider than the
    /// control wraps in it.
    pub fn label(&self, words: impl Into<String>, size: TextSize, weight: Weight, ink: Swatch) -> El {
        let style = self.style(size, weight);
        let style = style.lh(style.size * leading::SNUG);
        text(words.into()).font(style).color(ink.color()).shrink().wrap().a11y_hidden()
    }

    /// [`Self::label`] on one line that ends in "…" where the room does.
    pub fn line(&self, words: impl Into<String>, size: TextSize, weight: Weight, ink: Swatch) -> El {
        let style = self.style(size, weight);
        let style = style.lh(style.size * leading::SNUG);
        text(words.into()).font(style).color(ink.color()).shrink().truncate().a11y_hidden()
    }

    /// How long something goes on since `since`, on one line, as `says` puts the milliseconds. The words go on by
    /// themselves while the window is seen, without the page being made again. A reader does not hear them.
    pub fn clock(
        &self,
        key: String,
        since: i64,
        says: impl Fn(i64) -> String + 'static,
        size: TextSize,
        weight: Weight,
        ink: Swatch,
    ) -> El {
        let shown = self.memory.clock(&key, since, Rc::new(says));
        let memory = self.memory.clone();
        let style = self.style(size, weight);
        let words = text(shown.get().to_string()).key(key).font(style.lh(style.size * leading::SNUG));
        let words = words.font_features([(*b"tnum", 1)]).color(ink.color()).shrink_by(0.0).a11y_hidden();
        // The first words of a window set its clock.
        words.live_text_reflow(&shown).on_mount_any(move |tx| {
            memory.go_on(tx);
            tx.live_only();
        })
    }

    /// Room above and under one line of `size` in a control `height` points high. The control is that high
    /// at the usual size of text and grows with it.
    pub fn inset(&self, height: f32, size: TextSize) -> f32 {
        ((height - size.design() * leading::SNUG) / 2.0).max(0.0)
    }

    /// What went wrong, read out as it appears.
    pub fn failure(&self, words: &ChoiceLabel) -> El {
        let ink = self.palette().danger.on_surface;
        let words = self.say(words);
        let line = row().role(Role::Alert.aria()).label(words.clone()).w_full().items_center().gap(4.0);
        let words = self.label(words, TextSize::Caption, Weight::Regular, ink);
        line.child(icon(IconName::CircleAlert, 12.0, ink)).child(words)
    }

    /// A heading of `level`, 1 for the page.
    pub fn heading(&self, words: &ChoiceLabel, size: TextSize, level: u32) -> El {
        let style = self.style(size, Weight::Strong);
        let style = if size.is_large() {
            style.lh(style.size * leading::TIGHT).tracking(style.size * tracking::TIGHT)
        } else if size == TextSize::Title {
            style.lh(style.size * leading::SNUG)
        } else {
            style.lh(style.size * leading::NORMAL)
        };
        let words = text(self.say(words)).font(style).color(self.palette().text_primary.color()).shrink().wrap();
        words.role(Role::Heading.aria()).level(level)
    }

    // ── marks ───────────────────────────────────────────────────────────────────────────

    /// `mark` in a square of `size` points.
    pub fn mark(&self, mark: &Mark, size: f32, ink: Swatch) -> El {
        match mark {
            Mark::Icon(name) => icon(*name, size, ink),
            Mark::Brand(name) => brand_icon(*name, size, ink),
            Mark::Provider(id) => provider_mark(id, size, ink),
            Mark::Letters(name) => {
                let palette = self.palette();
                let letter = text(first_letter(name)).font(self.theme.typography.strong(size * 0.55));
                row()
                    .size(size, size)
                    .items_center()
                    .justify_center()
                    .radius(radius::XS)
                    .fill(palette.inset_background.color())
                    .a11y_hidden()
                    .child(letter.color(palette.text_secondary.color()))
            }
            Mark::Picture(Picture { width, height, rgba }) => {
                el().size(size, size).a11y_hidden().pixels(&crate::render::raster_pixels(*width, *height, rgba))
            }
        }
    }

    /// The turning icon of something that is going on.
    pub fn loader(&self, size: f32, ink: Swatch) -> El {
        icon(IconName::Loader, size, ink).looping(LoopSpec::rotation(0.9).essential(true))
    }

    /// The half ring that turns over the words of a busy button.
    pub fn half_ring(&self, ink: Swatch) -> El {
        let ring = rune::icon(&HALF_RING, 14.0).color(ink.color()).a11y_hidden();
        ring.looping(LoopSpec::rotation(0.8).essential(true))
    }

    /// The ring with a turning quarter in the accent, in a chat: 10 points at the end of a step that goes on, 12
    /// where a chat is read.
    pub fn ring(&self, is_of_step: bool) -> El {
        let palette = self.palette();
        let (size, line, quarter, turn) =
            if is_of_step { (10.0, 1.6, &QUARTER, 0.9) } else { (12.0, 1.5, &FINE_QUARTER, 0.7) };
        let quarter = rune::icon(quarter, size).color(palette.accent.color()).pin(Some(0.0), Some(0.0), None, None);
        let ring =
            el().size(size, size).shrink_by(0.0).radius(radius::FULL).border(line, palette.border_strong.color());
        ring.child(quarter).looping(LoopSpec::rotation(turn).essential(true)).a11y_hidden()
    }

    // ── what controls share ─────────────────────────────────────────────────────────────

    /// `control`, which `gate` allows or not: with the lock before it and the reason as its tooltip.
    pub fn gated(&self, key: &str, gate: &Gate, control: El) -> El {
        let Some(reason) = &gate.reason else { return control };
        let lock = icon(IconName::Lock, 12.0, self.palette().text_muted);
        let held = row().key(format!("{key}:held")).role("none").items_center().gap(6.0).max_w_full();
        held.child(lock).child(control.shrink().help(self.say(reason)))
    }
}

/// What a component draws around the element of `key`. It has a key of its own: when something before it in the
/// page comes or goes, a press on the component, the keyboard in it and the menu it opened stay with it.
pub(crate) fn around(key: &str, drawn: El) -> El {
    drawn.key(format!("{key}:around")).role("none")
}

/// The line around a control, inside its edge.
pub(crate) fn outlined(control: El, line: Swatch) -> El {
    control.border(1.0, line.color())
}

/// `control` over the shadow made of `layers`.
pub(crate) fn raised(control: El, layers: &[ShadowLayer]) -> El {
    layers.iter().rev().fold(control, |control, layer| control.box_shadow(layer.shadow()))
}

/// A card over the shadow made of `layers`, with `inside` in it. Its line has a place of its own around what is in
/// it, and what cuts that off at the corners would cut the shadow off as well.
pub(crate) fn raised_clipped(inside: El, palette: &Palette, layers: &[ShadowLayer]) -> El {
    let inside = inside.radius(radius::LG - 1.0).clip_rounded(radius::LG - 1.0);
    let card = col().padding(1.0).radius(radius::LG).fill(palette.panel_background.color()).child(inside);
    outlined(raised(card, layers), palette.border)
}

/// The ring around `control` while the keyboard is on it.
pub(crate) fn ringed(control: El, palette: &Palette) -> El {
    control.focus_ring(focus::WIDTH, focus::GAP, palette.focus_ring.color())
}

/// The look of a field while the text goes to it: a line inside the edge and a soft one around it. Rune
/// draws one ring per element, so the soft one is on a frame around `field` with the same edge.
pub(crate) fn field_ringed(field: El, corner: f32, theme: &DesktopTheme) -> El {
    let [line, soft] = [theme.palette.focus_ring, theme.palette.overlay_active].map(|swatch| theme.of_keyboard(swatch));
    let field = field.focus_within_ring(1.0, -1.0, line);
    row().radius(corner).focus_within_ring(3.0, 0.0, soft).child(field.grow(1.0).shrink())
}

/// `control` changes softly under the pointer.
pub(crate) fn soft(control: El) -> El {
    let turn = Curve::tween(motion::FAST, motion::EASE);
    control.hover_motion(turn, turn)
}

/// The surface of a popup: rounded, with the deep shadow and a line around it. It is there at once.
pub(crate) fn popup_surface(surface: El, theme: &DesktopTheme) -> El {
    popup_ground(surface, theme, theme.shadows.overlay, theme.palette.border)
}

/// [`popup_surface`] over the shadow made of `layers` and with `line` around it.
pub(crate) fn popup_ground(surface: El, theme: &DesktopTheme, layers: &[ShadowLayer], line: Swatch) -> El {
    let surface = surface.radius(radius::LG).fill(theme.palette.raised_background.color());
    outlined(raised(surface, layers), line).transition(Transition::none()).instant_changes()
}

/// The dot that says something goes on, `size` points wide.
pub(crate) fn pulse(palette: &Palette, size: f32) -> El {
    let beat = LoopSpec::opacity(1.4, 0.0, 0.35, 1.0);
    let dot = el().size(size, size).shrink_by(0.0).radius(radius::FULL).a11y_hidden();
    dot.fill(palette.accent.color()).looping(beat)
}

/// The small dot between two things that are said on one line.
pub(crate) fn dot(palette: &Palette) -> El {
    let dot = el().size(3.0, 3.0).shrink_by(0.0).radius(radius::FULL);
    dot.fill(palette.text_disabled.color()).a11y_hidden()
}

/// The room a row leaves between two of its parts, which are `gap` points apart at least.
pub(crate) fn rest(gap: f32) -> El {
    spacer().mr(-gap)
}

/// Parts side by side, centred on one line. What has no room there goes on the next.
pub(crate) fn wrapping_row() -> El {
    row().flex_wrap().items_center()
}
