//! Renders the declarative [`Node`] trees that feature pages build into real Rune elements.
//! Messages resolve through the [`I18nCatalog`]; presses become [`UiIntent`]s handed to the
//! caller's dispatcher, so pages stay free of Rune and of state mutation.

use std::cell::RefCell;
use std::marker::PhantomData;
use std::rc::Rc;
use std::sync::{Arc, Weak};

use rune::{El, FocusGroupAxis, Image, ImageCache, ImageLimits, Pixels, StateAccess, col, el, row, text};

use crate::commands::Command;
use crate::components::drawings::Film;
use crate::components::{
    Button, Draw, Host, Item, Memory, Part, Picture, Switch, Tabs, TextSize, Weight, Width, diff_rows, listbox_option,
    measured,
};
use crate::diff::DiffPress;
use crate::i18n::{I18nCatalog, Message};
use crate::native_slot::NativeSlots;
use crate::terminal::{FootWords, TerminalAct, TerminalParts, terminal_screen};
use crate::theme::{DesktopTheme, Tone};
use crate::widgets::{
    BannerRole, Dispatch, TextBox, composer_box, info_banner, status_badge, text_box, text_preview_box,
};
use crate::{Choice, ChoiceLabel, CodeFace, Node, Role};

/// Key of the heading inside a [`Node::Section`] keyed `key`.
pub fn section_title_key(key: &str) -> String {
    format!("{key}:title")
}

/// Key of a part of the [`ApprovalDockCard`](crate::components::ApprovalDockCard) keyed `key`: `risk`, `title`,
/// `actions`, `allow-once`, `allow-always` or `deny`.
pub fn approval_part_key(key: &str, part: &str) -> String {
    format!("{key}:{part}")
}

/// Key of the row at absolute `position` (0-based) of the [`Node::VirtualList`] keyed `key`.
pub fn list_item_key(key: &str, position: usize) -> String {
    format!("{key}#{position}")
}

/// Key of a part of entry `entry` of the [`Node::ActionList`] keyed `key`: `text`, or a
/// button's part.
pub fn action_list_key(key: &str, entry: usize, part: &str) -> String {
    format!("{}:{part}", list_item_key(key, entry))
}

/// How high a [`Node::NativeRegion`] is on a page that scrolls, in logical pixels.
const NATIVE_REGION_HEIGHT: f32 = 480.0;

/// What a press on a rendered node asks the application to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UiIntent {
    /// Run the command a button or switch names.
    Command(&'static str),
    /// Pick the choice at `index` of the listbox keyed `listbox`.
    Choose { listbox: &'static str, index: usize },
    /// What became of the terminal keyed `terminal`.
    Terminal { terminal: &'static str, act: TerminalAct },
    /// What was pressed on row `row` of the diff keyed `diff`.
    Diff { diff: &'static str, row: usize, press: DiffPress },
    /// No press: the layout has the native region or the diff keyed `region` here, in logical pixels of
    /// the window.
    Placed { region: &'static str, x: i32, y: i32, width: u32, height: u32 },
}

impl UiIntent {
    /// The closed command a `Command` intent names, if it is one of the desktop's commands.
    pub fn command(&self) -> Option<Command> {
        match self {
            Self::Command(id) => Command::from_id_str(id),
            Self::Choose { .. } | Self::Placed { .. } | Self::Terminal { .. } | Self::Diff { .. } => None,
        }
    }
}

/// Catalog and theme a tree renders with.
#[derive(Clone, Copy, Debug)]
pub struct RenderContext<'a> {
    pub catalog: &'a I18nCatalog,
    pub theme: &'a DesktopTheme,
}

/// The text a choice shows in `catalog`'s locale.
pub fn choice_text(choice: &Choice, catalog: &I18nCatalog) -> String {
    label_text(&choice.label, catalog)
}

pub(crate) fn label_text(label: &ChoiceLabel, catalog: &I18nCatalog) -> String {
    match label {
        ChoiceLabel::Message(message) => catalog.text_or_key(message).to_owned(),
        ChoiceLabel::Text(text) => text.clone(),
    }
}

/// Key of the option at `index` of a listbox. Choices that share a key get the index appended
/// so siblings stay unique.
pub fn option_key(choices: &[Choice], index: usize) -> String {
    let Some(choice) = choices.get(index) else { return String::new() };
    let shared = choices.iter().filter(|other| other.key == choice.key).count() > 1;
    if shared { format!("{}#{index}", choice.key) } else { choice.key.to_owned() }
}

/// Narrowest text box, in body font sizes, that still shares a [`Node::Row`] line.
pub(crate) const TEXT_BOX_EMS: f32 = 8.0;

/// The choice Tab enters a list at: the chosen one, when it can be picked.
fn entry_index(choices: &[Choice]) -> Option<usize> {
    choices.iter().position(|choice| choice.selected && choice.enabled)
}

/// A picture as Rune draws it, and the bytes it was made from.
struct Raster {
    size: (u32, u32),
    bytes: Weak<[u8]>,
    pixels: Pixels,
}

thread_local! {
    /// The pictures on the screen. Rune sends a new [`Pixels`] to the graphics card, so one is kept for
    /// as long as anybody but this list holds its bytes.
    static RASTERS: RefCell<Vec<Raster>> = const { RefCell::new(Vec::new()) };

    /// The pictures that move, each with the bytes of the one that stands still of it: it is played for as long as
    /// anybody has those.
    static FILMS: RefCell<Vec<(Weak<[u8]>, Image)>> = const { RefCell::new(Vec::new()) };
}

/// Lets go of the pictures nobody shows any more.
fn forget_unused_rasters() {
    RASTERS.with_borrow_mut(|rasters| rasters.retain(|raster| raster.bytes.strong_count() > 1));
    FILMS.with_borrow_mut(|films| films.retain(|(still, _)| still.strong_count() > 0));
}

/// `film` as Rune plays it wherever it is seen, and `still` where Rune cannot. There is nothing to see until the first
/// picture is ready, which is shown without the page being made again.
pub(crate) fn film_pixels(film: &Film, still: &Picture) -> Pixels {
    let bytes = Arc::downgrade(&still.rgba);
    let played = FILMS.with_borrow_mut(|films| {
        if let Some((_, known)) = films.iter().find(|(still, _)| still.ptr_eq(&bytes)) {
            return known.clone();
        }
        // Each has a cache of its own, in which it needs no name that tells it from others.
        let limits = ImageLimits::new().with_stream_animations_over(film.held as u64);
        let cache = ImageCache::new(Arc::new(|| {}));
        let played = cache.load_keyed_with_limits([0; 32], Arc::clone(&film.file), limits);
        films.push((bytes, played.clone()));
        played
    });
    match played.error() {
        Some(_) => raster_pixels(still.width, still.height, &still.rgba),
        None => played.pixels().clone(),
    }
}

/// Waits until every picture that moves can be played, and says whether it can.
#[cfg(test)]
pub(crate) fn films_are_ready() -> bool {
    FILMS.with_borrow(|films| films.iter().all(|(_, played)| played.wait().is_ok()))
}

/// The bytes of a picture, as Rune draws them. Bytes that are not its pixels are an empty picture.
pub(crate) fn raster_pixels(width: u32, height: u32, rgba: &Arc<[u8]>) -> Pixels {
    if crate::rgba_bytes(width, height) != Some(rgba.len()) {
        return Pixels::new();
    }
    let bytes = Arc::downgrade(rgba);
    RASTERS.with_borrow_mut(|rasters| {
        let known = rasters.iter().find(|raster| raster.size == (width, height) && raster.bytes.ptr_eq(&bytes));
        known.map(|raster| raster.pixels.clone()).unwrap_or_else(|| {
            let pixels = Pixels::from_shared(width, height, Arc::clone(rgba));
            // The bytes have one shape at a time, so they are held once and seen to be unused.
            rasters.retain(|raster| !raster.bytes.ptr_eq(&bytes));
            rasters.push(Raster { size: (width, height), bytes, pixels: pixels.clone() });
            pixels
        })
    })
}

/// Renders `node`; presses call `dispatch` with the intent.
pub fn render_node<S, F>(node: &Node, context: RenderContext<'_>, dispatch: F) -> El
where
    S: 'static,
    F: Fn(&mut S, UiIntent) + 'static,
{
    render_node_in(node, context, WindowParts::default(), dispatch)
}

/// What a page shows of the window it is in.
#[derive(Clone, Copy, Default)]
pub struct WindowParts<'a> {
    /// The key of the editable field whose text is shown as selected, all of it.
    pub selected: Option<&'a str>,
    /// Where the views of the operating system go. Without it their regions stay empty.
    pub slots: Option<&'a NativeSlots>,
}

/// [`render_node`] in a window that has `parts`.
pub fn render_node_in<S, F>(node: &Node, context: RenderContext<'_>, parts: WindowParts<'_>, dispatch: F) -> El
where
    S: 'static,
    F: Fn(&mut S, UiIntent) + 'static,
{
    forget_unused_rasters();
    // What changes on a page is there at once; what moves says so itself.
    render_with(node, &context, parts, &Rc::new(dispatch)).instant_changes()
}

/// How wide `node` is among others.
pub(crate) fn width_of(node: &Node) -> Width {
    match node {
        Node::Button { .. } | Node::Switch { .. } | Node::Badge { .. } => Width::Own,
        Node::TextInput { .. } | Node::Textbox { .. } => Width::Rest,
        Node::Component(component) => component.part().width(),
        _ => Width::Full,
    }
}

/// Whether `node` is as wide as what it says, and not as the column it is in.
pub(crate) fn is_narrow(node: &Node) -> bool {
    width_of(node) == Width::Own
}

/// What the components of the window remember.
fn memory_of(parts: WindowParts<'_>) -> Memory {
    parts.slots.map_or_else(Memory::loose, NativeSlots::memory)
}

/// What takes the intents of the nodes in a popup: one type for all of them, whatever takes those of the page.
type PopupDispatch<S> = Box<dyn Fn(&mut S, UiIntent)>;

/// The page a component is on.
struct Page<'a, S, F> {
    context: &'a RenderContext<'a>,
    parts: WindowParts<'a>,
    dispatch: &'a Rc<F>,
    state: PhantomData<fn(&mut S)>,
}

impl<S, F> Host for Page<'_, S, F>
where
    S: 'static,
    F: Fn(&mut S, UiIntent) + 'static,
{
    fn node(&self, node: &Node) -> El {
        render_with(node, self.context, self.parts, self.dispatch)
    }

    fn node_in_popup(&self, node: &Node, popup: &str) -> El {
        let (memory, popup, dispatch) = (memory_of(self.parts), popup.to_owned(), Rc::clone(self.dispatch));
        let dispatch: PopupDispatch<S> = Box::new(move |state, intent| {
            if !matches!(intent, UiIntent::Placed { .. }) {
                memory.close(&popup);
            }
            dispatch(state, intent);
        });
        render_with(node, self.context, self.parts, &Rc::new(dispatch))
    }

    fn text_box(&self, shown: &TextBox<'_>) -> El {
        let dispatch = Rc::clone(self.dispatch);
        let send: Dispatch<S> = Rc::new(move |state, intent| dispatch(state, intent));
        let (memory, key) = (memory_of(self.parts), format!("{}:box", shown.key));
        let drawn = text_box(shown, Some(&send), memory.width_of(&key), self.context.theme);
        // Its width is asked for while the input method composes in it.
        if shown.preedit.is_some() { measured(memory, key, drawn) } else { drawn }
    }

    fn later(&self) -> Rc<dyn Host> {
        Rc::new(LaterPage {
            catalog: *self.context.catalog,
            theme: *self.context.theme,
            selected: self.parts.selected.map(str::to_owned),
            slots: self.parts.slots.cloned(),
            dispatch: Rc::clone(self.dispatch),
            state: PhantomData,
        })
    }
}

/// A [`Page`] as it was, for what is made of it as it comes into view.
struct LaterPage<S, F> {
    catalog: I18nCatalog,
    theme: DesktopTheme,
    selected: Option<String>,
    slots: Option<NativeSlots>,
    dispatch: Rc<F>,
    state: PhantomData<fn(&mut S)>,
}

impl<S, F> LaterPage<S, F> {
    fn page<T>(&self, asked: impl FnOnce(&Page<'_, S, F>) -> T) -> T {
        let context = RenderContext { catalog: &self.catalog, theme: &self.theme };
        let parts = WindowParts { selected: self.selected.as_deref(), slots: self.slots.as_ref() };
        asked(&Page { context: &context, parts, dispatch: &self.dispatch, state: PhantomData })
    }
}

impl<S, F> Host for LaterPage<S, F>
where
    S: 'static,
    F: Fn(&mut S, UiIntent) + 'static,
{
    fn node(&self, node: &Node) -> El {
        self.page(|page| page.node(node))
    }

    fn node_in_popup(&self, node: &Node, popup: &str) -> El {
        self.page(|page| page.node_in_popup(node, popup))
    }

    fn text_box(&self, shown: &TextBox<'_>) -> El {
        self.page(|page| page.text_box(shown))
    }

    fn later(&self) -> Rc<dyn Host> {
        self.page(|page| page.later())
    }
}

/// What `drawn` makes of the page: its words, its colours, what a press sends.
fn on_page<S, F>(
    context: &RenderContext<'_>,
    parts: WindowParts<'_>,
    dispatch: &Rc<F>,
    drawn: impl FnOnce(&Draw<'_>) -> El,
) -> El
where
    S: 'static,
    F: Fn(&mut S, UiIntent) + 'static,
{
    let page = Page { context, parts, dispatch, state: PhantomData };
    let dispatch = Rc::clone(dispatch);
    let send = Rc::new(move |state: StateAccess<'_>, intent| {
        if let Some(state) = state.cast::<S>() {
            dispatch(state, intent);
        }
    });
    drawn(&Draw {
        catalog: context.catalog,
        theme: context.theme,
        selected: parts.selected,
        memory: memory_of(parts),
        send,
        host: &page,
    })
}

pub(crate) fn render_with<S, F>(
    node: &Node,
    context: &RenderContext<'_>,
    parts: WindowParts<'_>,
    dispatch: &Rc<F>,
) -> El
where
    S: 'static,
    F: Fn(&mut S, UiIntent) + 'static,
{
    let theme = context.theme;
    let palette = &theme.palette;
    let type_scale = &theme.typography;
    let say = |message: &'static str| context.catalog.text_or_key(message);
    match node {
        Node::Column { key, children } => col()
            .key(*key)
            .w_full()
            .gap(theme.space(3))
            .children(in_column(children, |child| render_with(child, context, parts, dispatch))),
        Node::Heading { key, message } => on_page(context, parts, dispatch, |draw| {
            draw.heading(&ChoiceLabel::Message(message), TextSize::Display, 1).key(*key)
        }),
        Node::Text { key, text: content } => on_page(context, parts, dispatch, |draw| {
            draw.words(content.clone(), TextSize::Label, Weight::Regular, palette.text_primary).key(*key)
        }),
        Node::Code { key, face, text: content } => text(content.clone())
            .key(*key)
            .font(match face {
                CodeFace::Code => type_scale.code(type_scale.body),
                CodeFace::Terminal => type_scale.terminal(type_scale.body),
            })
            .color(palette.text_primary.color())
            .wrap(),
        Node::Diff { key, label_message, rows, notes } => {
            on_page(context, parts, dispatch, |draw| diff_rows(draw, key, say(label_message), rows, notes.as_deref()))
        }
        Node::RasterImage { key, alt, width, height, rgba, open } => {
            let picture = el()
                .key(*key)
                .role(Role::Img.aria())
                .label(alt.clone())
                .w_full()
                .max_w(*width as f32)
                .pixels(&raster_pixels(*width, *height, rgba));
            let Some(command) = *open else { return picture };
            let dispatch = Rc::clone(dispatch);
            picture.on_double_press(move |state: &mut S| dispatch(state, UiIntent::Command(command)))
        }
        Node::Terminal { key, label, view, preedit, has_focus, foot } => {
            let word = |message: Message| say(message.key());
            let foot = FootWords {
                state: word(if foot.is_running {
                    Message::WorkspaceTerminalRunning
                } else {
                    Message::WorkspaceTerminalIdle
                }),
                is_running: foot.is_running,
                shell: foot.shell.as_deref(),
                fence: foot.is_fenced.then(|| {
                    [
                        Message::WorkspaceTerminalFenced,
                        Message::WorkspaceTerminalFencedShort,
                        Message::WorkspaceTerminalFencedDetail,
                    ]
                    .map(word)
                }),
            };
            let shown = TerminalParts { label, preedit: preedit.as_deref(), has_focus: *has_focus, foot };
            terminal_screen(key, view, &shown, theme, dispatch)
        }
        Node::NativeRegion { key } | Node::NativePage { key } => {
            let (dispatch, region, slots) = (Rc::clone(dispatch), *key, parts.slots.cloned());
            let place = el().key(region).role(Role::Group.aria()).w_full().grow(1.0).min_h(0.0);
            let place = match node {
                Node::NativePage { .. } => place,
                // It has the height its place leaves; where that has none to give, one of its own.
                _ => place.flex_basis(NATIVE_REGION_HEIGHT).shrink(),
            };
            let place = match &slots {
                Some(slots) => place.native_view(&slots.container(region)),
                None => place,
            };
            place.on_layout(move |state: &mut S, [x, y, width, height]| {
                let (x, y) = (x.round() as i32, y.round() as i32);
                let (width, height) = (width.round() as u32, height.round() as u32);
                let placed = UiIntent::Placed { region, x, y, width, height };
                if let Some(slots) = &slots {
                    slots.place(region, placed);
                }
                dispatch(state, placed);
            })
        }
        Node::Notice { key, message } => info_banner(key, BannerRole::Status, say(message), "", Tone::Neutral, theme),
        Node::Alert { key, message } => info_banner(key, BannerRole::Alert, say(message), "", Tone::Danger, theme),
        Node::Button { key, message, command, enabled } => {
            let button = Button::new(*key, ChoiceLabel::Message(message)).enabled(*enabled);
            on_page(context, parts, dispatch, |draw| button.press(UiIntent::Command(command)).draw(draw))
        }
        Node::Switch { key, message, on, command } => {
            let switch = Switch::new(*key, ChoiceLabel::Message(message), *on);
            on_page(context, parts, dispatch, |draw| switch.press(UiIntent::Command(command)).draw(draw))
        }
        Node::Listbox { key, message, choices } => {
            // One Tab stop, entered on the chosen option. Arrows, Home and End move between the
            // options that can be picked; Return or Space picks the focused one.
            let list = col()
                .key(*key)
                .role(Role::Listbox.aria())
                .label(say(message))
                .focus_group()
                .focus_group_axis(FocusGroupAxis::Vertical)
                .w_full()
                .gap(theme.space(1));
            let list = match entry_index(choices) {
                Some(index) => list.focus_group_active(option_key(choices, index)),
                None => list,
            };
            on_page(context, parts, dispatch, |draw| {
                let options = choices.iter().enumerate().map(|(index, choice)| {
                    listbox_option(draw, option_key(choices, index), choice, UiIntent::Choose { listbox: key, index })
                });
                list.children(options)
            })
        }
        Node::Textbox { key, message, value, preedit } => {
            composer_box::<S>(key, say(message), value, preedit.as_deref(), "", parts.selected == Some(*key), theme)
        }
        Node::Row { key, children } => {
            // What does not fit beside its neighbours, at a large font size say, goes on the next line.
            let line = row().key(*key).w_full().flex_wrap().items_center().gap(theme.space(2));
            line.children(in_row(children, type_scale.body, |child| render_with(child, context, parts, dispatch)))
        }
        Node::Section { key, title_message, children } => col()
            .key(*key)
            .role(Role::Group.aria())
            .label(say(title_message))
            .w_full()
            .gap(theme.space(2))
            .child(on_page(context, parts, dispatch, |draw| {
                draw.heading(&ChoiceLabel::Message(title_message), TextSize::Label, 2).key(section_title_key(key))
            }))
            .children(in_column(children, |child| render_with(child, context, parts, dispatch))),
        Node::Tabs { key, label_message, tabs } => {
            let items = tabs.iter().enumerate().map(|(index, tab)| Item {
                key: Some(option_key(tabs, index)),
                ..Item::new(tab.label.clone()).enabled(tab.enabled)
            });
            let chosen = tabs.iter().position(|tab| tab.selected);
            let tabs = Tabs::new(*key, ChoiceLabel::Message(label_message), items, chosen);
            on_page(context, parts, dispatch, |draw| tabs.draw(draw))
        }
        Node::Badge { key, tone, label } => status_badge(key, &label_text(label, context.catalog), *tone, theme),
        Node::Sidebar(sidebar) => crate::sidebar::draw(sidebar, context, parts, dispatch),
        Node::TextInput { key, label_message, value, placeholder_message, editable } => {
            if *editable {
                let selected = parts.selected == Some(*key);
                composer_box::<S>(key, say(label_message), value, None, say(placeholder_message), selected, theme)
            } else {
                text_preview_box(key, say(label_message), value, say(placeholder_message), theme)
            }
        }
        Node::ActionList { key, label_message, buttons, entries, enabled } => {
            let count = entries.len();
            let width = buttons.len();
            let list = col().key(*key).role(Role::List.aria()).label(say(label_message)).w_full().gap(theme.space(1));
            on_page(context, parts, dispatch, |draw| {
                list.children(entries.iter().enumerate().map(|(entry, shown)| {
                    let line = draw.label(shown.clone(), TextSize::Label, Weight::Regular, palette.text_primary);
                    let buttons = buttons.iter().enumerate().map(|(index, button)| {
                        let index = entry.saturating_mul(width).saturating_add(index);
                        let part = action_list_key(key, entry, button.part);
                        let button = Button::new(part, ChoiceLabel::Message(button.message)).sm().enabled(*enabled);
                        button.press(UiIntent::Choose { listbox: key, index }).draw(draw)
                    });
                    row()
                        .key(list_item_key(key, entry))
                        .role(Role::ListItem.aria())
                        .label(shown.clone())
                        .position_in_set(entry.saturating_add(1), count)
                        .w_full()
                        .flex_wrap()
                        .items_center()
                        .gap(theme.space(2))
                        .child(draw.beside_buttons(line.key(action_list_key(key, entry, "text"))))
                        .children(buttons)
                }))
            })
        }
        Node::VirtualList { key, label_message, total_count, viewport_start, items } => {
            col().key(*key).role(Role::List.aria()).label(say(label_message)).w_full().gap(theme.space(1)).children(
                items.iter().enumerate().map(|(offset, item)| {
                    let position = viewport_start.saturating_add(offset);
                    col()
                        .key(list_item_key(key, position))
                        .role(Role::ListItem.aria())
                        .position_in_set(position.saturating_add(1), *total_count)
                        .w_full()
                        .child(render_with(item, context, parts, dispatch))
                }),
            )
        }
        Node::Component(component) => on_page(context, parts, dispatch, |draw| component.part().draw(draw)),
    }
}

/// The children of a column, drawn by `draw`: each as wide as the column, but a button or a badge.
pub(crate) fn in_column<'n>(children: &'n [Node], draw: impl Fn(&'n Node) -> El) -> impl Iterator<Item = El> {
    children.iter().map(move |child| if is_narrow(child) { draw(child).self_start() } else { draw(child) })
}

/// The children of a row that wraps, drawn by `draw` for text of `body` points: one that takes text is as
/// wide as the others leave it.
pub(crate) fn in_row<'n>(children: &'n [Node], body: f32, draw: impl Fn(&'n Node) -> El) -> impl Iterator<Item = El> {
    children.iter().map(move |child| {
        let drawn = draw(child);
        if width_of(child) == Width::Rest { drawn.grow(1.0).flex_basis(body * TEXT_BOX_EMS) } else { drawn }
    })
}

#[cfg(test)]
mod tests;
