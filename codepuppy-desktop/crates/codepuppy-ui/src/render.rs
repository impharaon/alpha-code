//! Renders the declarative [`Node`] trees that feature pages build into real Rune elements.
//! Messages resolve through the [`I18nCatalog`]; presses become [`UiIntent`]s handed to the
//! caller's dispatcher, so pages stay free of Rune and of state mutation.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Weak};

use codepuppy_contracts::entities::RiskClassification;
use rune::{El, FocusGroupAxis, Pixels, col, el, row, text};

use crate::commands::Command;
use crate::diff::{DiffPress, diff_rows};
use crate::i18n::{I18nCatalog, Message};
use crate::links::pressable;
use crate::native_slot::NativeSlots;
use crate::terminal::{TerminalAct, TerminalParts, terminal_screen};
use crate::theme::{DesktopTheme, Tone, risk_tone};
use crate::widgets::{
    BannerRole, action_button, composer_box, control_label, info_banner, status_badge, switch_control, text_preview_box,
};
use crate::{Choice, ChoiceLabel, CodeFace, Node, Role};

/// Key of the heading inside a [`Node::Section`] keyed `key`.
pub fn section_title_key(key: &str) -> String {
    format!("{key}:title")
}

/// Key of a part of the [`Node::ApprovalBanner`] keyed `key`: `risk`, `title`, `detail`,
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

/// How high a [`Node::NativeRegion`] is, in logical pixels.
const NATIVE_REGION_HEIGHT: f32 = 480.0;

/// What a press on a rendered node asks the application to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UiIntent {
    /// Run the command a button or switch names.
    Command(&'static str),
    /// Pick the choice at `index` of the listbox keyed `listbox`.
    Choose { listbox: &'static str, index: usize },
    /// Open the link at `index` of the text keyed `text`.
    Link { text: &'static str, index: usize },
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
            Self::Choose { .. }
            | Self::Link { .. }
            | Self::Placed { .. }
            | Self::Terminal { .. }
            | Self::Diff { .. } => None,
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
    match &choice.label {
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
const TEXT_BOX_EMS: f32 = 8.0;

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
}

/// Lets go of the pictures nobody shows any more.
fn forget_unused_rasters() {
    RASTERS.with_borrow_mut(|rasters| rasters.retain(|raster| raster.bytes.strong_count() > 1));
}

/// The bytes of a picture, as Rune draws them. Bytes that are not its pixels are an empty picture.
fn raster_pixels(width: u32, height: u32, rgba: &Arc<[u8]>) -> Pixels {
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
    render_with(node, &context, parts, &Rc::new(dispatch))
}

fn render_with<S, F>(node: &Node, context: &RenderContext<'_>, parts: WindowParts<'_>, dispatch: &Rc<F>) -> El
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
            .children(children.iter().map(|child| render_with(child, context, parts, dispatch))),
        Node::Heading { key, message } => text(say(message))
            .key(*key)
            .role(Role::Heading.aria())
            .font(type_scale.strong(type_scale.heading))
            .color(palette.text_primary.color()),
        Node::Text { key, text: content } => text(content.clone())
            .key(*key)
            .font(type_scale.regular(type_scale.body))
            .color(palette.text_primary.color())
            .wrap(),
        Node::LinkedText { key, text: content, links } => {
            let shown = text(content.clone())
                .key(*key)
                .font(type_scale.regular(type_scale.body))
                .color(palette.text_primary.color())
                .wrap();
            let (key, dispatch) = (*key, Rc::clone(dispatch));
            pressable(shown, key, links, theme, move |state: &mut S, index| {
                dispatch(state, UiIntent::Link { text: key, index });
            })
        }
        Node::Code { key, face, text: content } => text(content.clone())
            .key(*key)
            .font(match face {
                CodeFace::Code => type_scale.code(type_scale.body),
                CodeFace::Terminal => type_scale.terminal(type_scale.body),
            })
            .color(palette.text_primary.color())
            .wrap(),
        Node::Diff { key, label_message, rows } => {
            diff_rows(key, say(label_message), rows, theme, context.catalog, dispatch)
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
            let foot: Vec<&str> = foot
                .iter()
                .map(|part| match part {
                    ChoiceLabel::Message(message) => say(message),
                    ChoiceLabel::Text(text) => text,
                })
                .collect();
            let shown =
                TerminalParts { label, preedit: preedit.as_deref(), has_focus: *has_focus, foot: foot.join(" · ") };
            terminal_screen(key, view, &shown, theme, dispatch)
        }
        Node::NativeRegion { key } => {
            let (dispatch, region, slots) = (Rc::clone(dispatch), *key, parts.slots.cloned());
            let place = el().key(region).role(Role::Group.aria()).w_full().h(NATIVE_REGION_HEIGHT);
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
        Node::Notice { key, message } => info_banner(key, BannerRole::Status, say(message), "", Tone::Info, theme),
        Node::Alert { key, message } => info_banner(key, BannerRole::Alert, say(message), "", Tone::Warning, theme),
        Node::Button { key, message, command, enabled } => {
            let dispatch = Rc::clone(dispatch);
            let command = *command;
            action_button(key, say(message), *enabled, true, theme, move |state: &mut S| {
                dispatch(state, UiIntent::Command(command));
            })
        }
        Node::Switch { key, message, on, command } => {
            let dispatch = Rc::clone(dispatch);
            let command = *command;
            switch_control(key, say(message), *on, theme, move |state: &mut S| {
                dispatch(state, UiIntent::Command(command));
            })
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
            list.children(choices.iter().enumerate().map(|(index, choice)| {
                let label = choice_text(choice, context.catalog);
                listbox_option(key, &option_key(choices, index), index, choice, label, theme, dispatch)
            }))
        }
        Node::Textbox { key, message, value, preedit } => {
            composer_box::<S>(key, say(message), value, preedit.as_deref(), "", parts.selected == Some(*key), theme)
        }
        Node::Row { key, children } => {
            // What does not fit beside its neighbours, at a large font size say, goes on the next line.
            let line = row().key(*key).w_full().flex_wrap().items_center().gap(theme.space(2));
            line.children(children.iter().map(|child| {
                let drawn = render_with(child, context, parts, dispatch);
                // A text box takes the width its neighbours leave, instead of pushing them out.
                if matches!(child, Node::TextInput { .. } | Node::Textbox { .. }) {
                    drawn.grow(1.0).flex_basis(type_scale.body * TEXT_BOX_EMS)
                } else {
                    drawn
                }
            }))
        }
        Node::Section { key, title_message, children } => col()
            .key(*key)
            .role(Role::Group.aria())
            .label(say(title_message))
            .w_full()
            .gap(theme.space(2))
            .child(
                text(say(title_message))
                    .key(section_title_key(key))
                    .role(Role::Heading.aria())
                    .level(2)
                    .font(type_scale.strong(type_scale.body))
                    .color(palette.text_primary.color()),
            )
            .children(children.iter().map(|child| render_with(child, context, parts, dispatch))),
        Node::Tabs { key, label_message, tabs } => {
            let list = row()
                .key(*key)
                .role(Role::TabList.aria())
                .label(say(label_message))
                .focus_group()
                .focus_group_axis(FocusGroupAxis::Horizontal)
                .focus_group_wrap(true)
                .flex_wrap()
                .gap(theme.space(1));
            let list = match entry_index(tabs) {
                Some(index) => list.focus_group_active(option_key(tabs, index)),
                None => list,
            };
            list.children(tabs.iter().enumerate().map(|(index, tab)| {
                let label = choice_text(tab, context.catalog);
                tab_item(key, &option_key(tabs, index), index, tab, label, theme, dispatch)
            }))
        }
        Node::Badge { key, tone, label } => {
            let shown = match label {
                ChoiceLabel::Message(message) => say(message).to_owned(),
                ChoiceLabel::Text(text) => text.clone(),
            };
            status_badge(key, &shown, *tone, theme)
        }
        Node::TextInput { key, label_message, value, placeholder_message, editable } => {
            if *editable {
                let selected = parts.selected == Some(*key);
                composer_box::<S>(key, say(label_message), value, None, say(placeholder_message), selected, theme)
            } else {
                text_preview_box(key, say(label_message), value, say(placeholder_message), theme)
            }
        }
        Node::ApprovalBanner { key, title, scope_detail, risk, allow_once_cmd, allow_always_cmd, deny_cmd } => {
            approval_banner(
                key,
                ApprovalFacts { title, scope_detail, risk: *risk },
                ApprovalCommands { allow_once: allow_once_cmd, allow_always: *allow_always_cmd, deny: deny_cmd },
                context,
                dispatch,
            )
        }
        Node::ActionList { key, label_message, buttons, entries, enabled } => {
            let count = entries.len();
            let width = buttons.len();
            col().key(*key).role(Role::List.aria()).label(say(label_message)).w_full().gap(theme.space(1)).children(
                entries.iter().enumerate().map(|(entry, shown)| {
                    let line = text(shown.clone())
                        .key(action_list_key(key, entry, "text"))
                        .font(type_scale.regular(type_scale.body))
                        .color(palette.text_primary.color())
                        .shrink()
                        .wrap()
                        .a11y_hidden();
                    row()
                        .key(list_item_key(key, entry))
                        .role(Role::ListItem.aria())
                        .label(shown.clone())
                        .position_in_set(entry.saturating_add(1), count)
                        .w_full()
                        .flex_wrap()
                        .items_center()
                        .gap(theme.space(2))
                        .child(line)
                        .children(buttons.iter().enumerate().map(|(index, button)| {
                            let dispatch = Rc::clone(dispatch);
                            let listbox = *key;
                            let choice = entry.saturating_mul(width).saturating_add(index);
                            action_button(
                                &action_list_key(key, entry, button.part),
                                say(button.message),
                                *enabled,
                                false,
                                theme,
                                move |state: &mut S| dispatch(state, UiIntent::Choose { listbox, index: choice }),
                            )
                        }))
                }),
            )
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
    }
}

/// What an approval request says.
struct ApprovalFacts<'a> {
    title: &'a str,
    scope_detail: &'a str,
    risk: RiskClassification,
}

/// The commands an approval bar's buttons run.
struct ApprovalCommands {
    allow_once: &'static str,
    allow_always: Option<&'static str>,
    deny: &'static str,
}

/// The approval bar: no backdrop, no focus trap and nothing made inert, so everything around it
/// stays usable. It reads as a group named for the request, with its risk badge, the request,
/// what it reaches and the answer buttons.
fn approval_banner<S, F>(
    key: &'static str,
    facts: ApprovalFacts<'_>,
    commands: ApprovalCommands,
    context: &RenderContext<'_>,
    dispatch: &Rc<F>,
) -> El
where
    S: 'static,
    F: Fn(&mut S, UiIntent) + 'static,
{
    let theme = context.theme;
    let type_scale = &theme.typography;
    let say = |message: Message| context.catalog.text(message);
    let tone = risk_tone(facts.risk);
    let colors = theme.palette.tone(tone);
    let button = |part: &str, message: Message, command: &'static str| {
        let dispatch = Rc::clone(dispatch);
        action_button(&approval_part_key(key, part), say(message), true, false, theme, move |state: &mut S| {
            dispatch(state, UiIntent::Command(command));
        })
    };
    let mut actions = row().key(approval_part_key(key, "actions")).flex_wrap().gap(theme.space(2)).child(button(
        "allow-once",
        Message::ApprovalAllowOnce,
        commands.allow_once,
    ));
    if let Some(always) = commands.allow_always {
        actions = actions.child(button("allow-always", Message::ApprovalAllowAlways, always));
    }
    actions = actions.child(button("deny", Message::ApprovalDeny, commands.deny));
    let mut banner = col()
        .key(key)
        .role(Role::Group.aria())
        .label(say(Message::ApprovalBarLabel))
        .w_full()
        .gap(theme.space(2))
        .padding(theme.space(3))
        .radius(theme.radius())
        .fill(theme.palette.panel_background.color())
        .border(1.0, colors.foreground.color())
        .child(status_badge(&approval_part_key(key, "risk"), say(Message::risk(facts.risk)), tone, theme))
        .child(
            text(facts.title.to_owned())
                .key(approval_part_key(key, "title"))
                .font(type_scale.strong(type_scale.body))
                .color(theme.palette.text_primary.color())
                .wrap(),
        );
    if !facts.scope_detail.is_empty() {
        banner = banner.child(
            text(facts.scope_detail.to_owned())
                .key(approval_part_key(key, "detail"))
                .font(type_scale.regular(type_scale.label))
                .color(theme.palette.text_secondary.color())
                .wrap(),
        );
    }
    banner.child(actions)
}

#[allow(clippy::too_many_arguments, reason = "one rendered tab is these facts together")]
fn tab_item<S, F>(
    tablist: &'static str,
    key: &str,
    index: usize,
    tab: &Choice,
    label: String,
    theme: &DesktopTheme,
    dispatch: &Rc<F>,
) -> El
where
    S: 'static,
    F: Fn(&mut S, UiIntent) + 'static,
{
    let palette = &theme.palette;
    let type_scale = &theme.typography;
    let (fill, ink, style) = match (tab.enabled, tab.selected) {
        (false, _) => (palette.window_background, palette.text_disabled, type_scale.regular(type_scale.label)),
        (true, true) => (palette.canvas, palette.text_primary, type_scale.strong(type_scale.label)),
        (true, false) => (palette.window_background, palette.text_secondary, type_scale.regular(type_scale.label)),
    };
    let item = el()
        .key(key)
        .role(Role::Tab.aria())
        .label(label.clone())
        .focusable(true)
        .a11y_selected(tab.selected)
        .disabled(!tab.enabled)
        .padding(theme.space(2))
        .radius(theme.radius())
        .fill(fill.color())
        .max_w_full()
        .child(control_label(&label, style, ink));
    if tab.enabled {
        let dispatch = Rc::clone(dispatch);
        item.on_press(move |state: &mut S| dispatch(state, UiIntent::Choose { listbox: tablist, index }))
    } else {
        item
    }
}

#[allow(clippy::too_many_arguments, reason = "one rendered option is these facts together")]
fn listbox_option<S, F>(
    listbox: &'static str,
    key: &str,
    index: usize,
    choice: &Choice,
    label: String,
    theme: &DesktopTheme,
    dispatch: &Rc<F>,
) -> El
where
    S: 'static,
    F: Fn(&mut S, UiIntent) + 'static,
{
    let palette = &theme.palette;
    let type_scale = &theme.typography;
    let (fill, ink) = match (choice.enabled, choice.selected) {
        (false, _) => (palette.panel_background, palette.text_disabled),
        (true, true) => (palette.accent_subtle, palette.accent),
        (true, false) => (palette.panel_background, palette.text_primary),
    };
    let option = row()
        .key(key)
        .role(Role::Option.aria())
        .label(label.clone())
        .focusable(true)
        .a11y_selected(choice.selected)
        .disabled(!choice.enabled)
        .w_full()
        .padding(theme.space(2))
        .radius(theme.radius())
        .fill(fill.color())
        .child(control_label(&label, type_scale.regular(type_scale.body), ink));
    if choice.enabled {
        let dispatch = Rc::clone(dispatch);
        option.on_press(move |state: &mut S| dispatch(state, UiIntent::Choose { listbox, index }))
    } else {
        option
    }
}

#[cfg(test)]
mod tests;
