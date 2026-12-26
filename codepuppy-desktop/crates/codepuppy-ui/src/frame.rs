//! The frame of a window, as the released client has it (`design-system/spatial/app-shell.tsx`): the title
//! bar with the buttons of the operating system in it, the narrow bar with the modes at the left, and one
//! raised surface with the sidebar, the page and the right rail; notices above everything.
//!
//! The frame decides nothing. The application gives it a tree for every named place that has one, and hears
//! of a press on the frame itself as a [`FrameIntent`]. How wide the columns are and which of them fit is
//! [`Columns`](crate::Columns).

use std::rc::Rc;

use rune::{
    Color, Cursor, Drag, El, Key, KeyEvent, Mods, Phase, ScrollSpec, Shadow, Side, TextStyle, Tx, col, el, icon, row,
    text,
};

use crate::Role;
use crate::columns::{Column, MODE_BAR_WIDTH, RAIL_MIN_WIDTH, SIDEBAR_MIN_WIDTH};
use crate::components::{keys::caps, overlay_layer};
use crate::icons::IconName;
use crate::theme::{ColorMode, DesktopTheme, Swatch};
use crate::widgets::control_label;

/// Key of the whole frame.
pub const FRAME_KEY: &str = "app/frame";
/// Key of the title bar, and of the title in it.
pub const TITLE_BAR_KEY: &str = "app/title-bar";
pub const TITLE_KEY: &str = "app/title";
/// Key of what the title is in, before it, and of what it is at, behind it.
pub const TITLE_WITHIN_KEY: &str = "app/title-within";
pub const TITLE_STATUS_KEY: &str = "app/title-status";
/// Key of the bar with the modes.
pub const NAV_KEY: &str = "app/nav";
/// Key of the picture of the account at the end of that bar, which opens its menu.
pub const ACCOUNT_KEY: &str = "app/account";
/// Key of the raised surface the sidebar, the page and the rail stand on.
pub const SURFACE_KEY: &str = "app/surface";
/// Key of the sidebar.
pub const SIDEBAR_KEY: &str = "app/sidebar";
/// Key of the page.
pub const BODY_KEY: &str = "app/body";
/// Key of the right rail.
pub const RAIL_KEY: &str = "app/rail";
/// Key of the place for notices, in the lower right corner.
pub const NOTICES_KEY: &str = "app/notices";
/// Key of the button that closes the notice there.
pub const NOTICE_CLOSE_KEY: &str = "app/notice-close";
/// Key of the line that sizes the sidebar, and of the one that sizes the rail.
pub const SIDEBAR_EDGE_KEY: &str = "app/sidebar-edge";
pub const RAIL_EDGE_KEY: &str = "app/rail-edge";

/// Height of the title bar, and where macOS has the first of its buttons in it.
pub const TITLE_BAR_HEIGHT: f32 = 44.0;
pub const TRAFFIC_LIGHTS: (f32, f32) = (18.0, 16.0);

/// The width up to which a window has little room in its title bar.
pub const NARROW_WINDOW: f32 = 860.0;

/// The room at the right and the lower edge of the surface.
const GAP: f32 = 4.0;
const SURFACE_RADIUS: f32 = 12.0;
const CONTROL_RADIUS: f32 = 8.0;
/// The widest a page gets; it stands in the middle of a wider window.
const PAGE_WIDTH: f32 = 1040.0;
/// What a key press moves the edge of a column by.
const RESIZE_STEP: f32 = 16.0;

/// The colours of the frame the palette does not have yet: tokens of the released client's design system.
pub(crate) struct Colours {
    subtle: Swatch,
    raised: Swatch,
    pub(crate) divider: Swatch,
    pub(crate) hover: Swatch,
    pub(crate) selected: Swatch,
    pub(crate) active: Swatch,
    count: Swatch,
}

const LIGHT: Colours = Colours {
    subtle: Swatch::opaque(0xf9f9fb),
    raised: Swatch::opaque(0xffffff),
    divider: Swatch::rgba(0x0909_0b0f),
    hover: Swatch::rgba(0x0909_0b0a),
    selected: Swatch::rgba(0x0909_0b0f),
    active: Swatch::rgba(0x0909_0b12),
    count: Swatch::opaque(0xdc2626),
};

const DARK: Colours = Colours {
    subtle: Swatch::opaque(0x131316),
    raised: Swatch::opaque(0x26262b),
    divider: Swatch::rgba(0xffff_ff12),
    hover: Swatch::rgba(0xffff_ff0d),
    selected: Swatch::rgba(0xffff_ff14),
    active: Swatch::rgba(0xffff_ff17),
    count: Swatch::opaque(0xdc2626),
};

pub(crate) const fn colours(theme: &DesktopTheme) -> &'static Colours {
    match theme.mode {
        ColorMode::Light => &LIGHT,
        ColorMode::Dark => &DARK,
    }
}

/// One button of the narrow bar: a mode the window can be in.
#[derive(Clone, Debug, PartialEq)]
pub struct ModeButton<'a> {
    pub key: &'static str,
    pub icon: IconName,
    pub label: &'a str,
    /// Its shortcut, as the user sees it.
    pub shortcut: Option<String>,
    /// How many things of the mode want a look, and what is said of them.
    pub attention: Option<(usize, String)>,
    pub is_selected: bool,
    /// It stands at the lower end of the bar.
    pub is_last: bool,
}

/// The button that opens and closes the right rail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RailToggle<'a> {
    pub key: &'static str,
    pub label: &'a str,
    pub is_open: bool,
}

/// What the user did to the frame itself.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FrameIntent {
    /// Pressed the button with this key: a mode or the toggle of the rail.
    Pressed(&'static str),
    /// Dragged the edge of a column, which is that wide now.
    Resized(Column, f32),
    /// Closed the notice.
    NoticeClosed,
}

/// The page of a window. Pages with different keys keep their own place while they are away.
pub struct PageSlot<'a> {
    pub key: &'a str,
    pub body: El,
    /// It is drawn on the grey of the settings.
    pub is_subtle: bool,
    pub room: PageRoom,
}

/// How the body of a page stands in its place.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PageRoom {
    /// In a column with margins, which scrolls.
    #[default]
    Column,
    /// As wide as the place, which scrolls. The body sets its margins itself.
    Width,
    /// As the whole place. The body sets its margins itself and scrolls by itself.
    Whole,
}

/// A column beside the page.
pub struct ColumnSlot<'a> {
    pub body: El,
    pub width: f32,
    /// The most the window has room for.
    pub most: f32,
    /// How the column is read, and how the line that sizes it.
    pub label: &'a str,
    pub edge_label: &'a str,
    /// Key of what has the focus once the column is gone with it.
    pub focus_return: Option<&'a str>,
}

/// What became of something, above the page until it is closed.
pub struct NoticeSlot<'a> {
    pub body: El,
    /// How the button that closes it is read.
    pub close_label: &'a str,
    /// Key of what has the focus once the notice is gone with it.
    pub focus_return: Option<&'a str>,
}

/// What a window draws, by its places. A place without anything takes no room.
pub struct WindowFrame<'a> {
    /// Names the list of modes.
    pub modes_label: &'a str,
    pub modes: &'a [ModeButton<'a>],
    /// The foot of the narrow bar: the picture of the account with its menu.
    pub account: Option<El>,
    /// Where the buttons of the operating system end.
    pub controls_end: f32,
    /// What the title is in, before it.
    pub title_within: Option<&'a str>,
    pub title: &'a str,
    /// What it is at, behind it.
    pub title_status: Option<El>,
    /// The window is no wider than [`NARROW_WINDOW`].
    pub is_narrow: bool,
    /// The right end of the title bar, before the toggle of the rail.
    pub tools: Option<El>,
    pub rail_toggle: Option<RailToggle<'a>>,
    pub sidebar: Option<ColumnSlot<'a>>,
    pub page: PageSlot<'a>,
    /// It fills the height it has, and scrolls by itself.
    pub rail: Option<ColumnSlot<'a>>,
    pub notice: Option<NoticeSlot<'a>>,
    /// What stands over all of it and takes no room: dialogs and toasts.
    pub over: Vec<El>,
}

/// A window for one page and nothing beside it. It has the frame of the system.
pub fn page_window(page: El, theme: &DesktopTheme) -> El {
    col().w_full().h_full().fill(colours(theme).raised.color()).child(page)
}

/// A non-modal card pinned at the bottom center of the window (e.g. a waiting approval on another page).
pub fn floating_bottom(key: &'static str, card: El) -> El {
    row()
        .key(key)
        .pin(Some(24.0), None, Some(24.0), Some(16.0))
        .justify_center()
        .child(col().w_full().max_w(640.0).child(card))
}

/// Draws the frame. `on_intent` hears what the user did to the frame itself; the trees in the places have
/// handlers of their own.
pub fn window_frame<S, F>(frame: WindowFrame<'_>, theme: &DesktopTheme, on_intent: F) -> El
where
    S: 'static,
    F: Fn(&mut S, FrameIntent) + 'static,
{
    let colours = colours(theme);
    let on_intent = Rc::new(on_intent);
    let WindowFrame { modes_label, modes, account, controls_end, tools, rail_toggle, .. } = frame;
    let sidebar_width = frame.sidebar.as_ref().map_or(0.0, |sidebar| sidebar.width);
    let title_from = (MODE_BAR_WIDTH + sidebar_width + 16.0).max(controls_end + 8.0);
    let title = title(frame.title_within, frame.title, frame.title_status, frame.is_narrow, theme);
    let bar = title_bar(title, title_from, tools, rail_toggle, theme, &on_intent);

    let mut surface = row()
        .key(SURFACE_KEY)
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .items_stretch()
        .radius(SURFACE_RADIUS)
        .fill(theme.palette.canvas.color())
        .border(1.0, colours.divider.color())
        .clip_rounded(SURFACE_RADIUS);
    if let Some(sidebar) = frame.sidebar {
        let edge = edge(SIDEBAR_EDGE_KEY, Column::Sidebar, &sidebar, &on_intent);
        let column = col()
            .key(SIDEBAR_KEY)
            .role(Role::Group.aria())
            .label(sidebar.label)
            .w(sidebar.width)
            .h_full()
            .border_sides([0.0, 1.0, 0.0, 0.0], colours.divider.color())
            .child(col().w_full().grow(1.0).min_h(0.0).child(sidebar.body))
            .child(edge);
        surface = surface.child(handing_on(column, sidebar.focus_return));
    }
    surface = surface.child(page(frame.page, theme));
    if let Some(rail) = frame.rail {
        let edge = edge(RAIL_EDGE_KEY, Column::Rail, &rail, &on_intent);
        let column = col()
            .key(RAIL_KEY)
            .role(Role::Group.aria())
            .label(rail.label)
            .w(rail.width)
            .h_full()
            .border_sides([0.0, 0.0, 0.0, 1.0], colours.divider.color())
            .child(col().w_full().grow(1.0).min_h(0.0).child(rail.body))
            .child(edge);
        surface = surface.child(handing_on(column, rail.focus_return));
    }

    let below = row()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .items_stretch()
        .child(mode_bar(modes_label, modes, account, theme, &on_intent))
        .child(row().grow(1.0).min_w(0.0).h_full().pr(GAP).pb(GAP).child(surface));
    let mut window =
        col().key(FRAME_KEY).w_full().h_full().fill(theme.palette.window_background.color()).child(bar).child(below);
    if let Some(notice) = frame.notice {
        let closed = Rc::clone(&on_intent);
        let close = icon_button(NOTICE_CLOSE_KEY, IconName::X, notice.close_label, theme, move |state: &mut S| {
            closed(state, FrameIntent::NoticeClosed);
        });
        let corner = row()
            .key(NOTICES_KEY)
            .pin(None, None, Some(24.0), Some(24.0))
            .w(340.0)
            .items_center()
            .gap(theme.space(1))
            .padding(theme.space(1))
            .radius(SURFACE_RADIUS)
            .fill(colours.raised.color())
            .border(1.0, colours.divider.color())
            .box_shadow(shadow())
            .child(col().grow(1.0).min_w(0.0).child(notice.body))
            .child(close);
        window = window.child(handing_on(corner, notice.focus_return));
    }
    // The menus, dialogs and toasts of the components are drawn over all of it.
    window.children(frame.over).child(overlay_layer())
}

/// `place`, which leaves the focus it has to the control keyed `key` when it goes away.
fn handing_on(place: El, key: Option<&str>) -> El {
    match key {
        Some(key) => place.focus_return(key),
        None => place,
    }
}

fn shadow() -> Shadow {
    Shadow { x: 0.0, y: 12.0, blur: 32.0, spread: 0.0, color: Color::srgba(0x0909_0b24), inset: false }
}

/// Key of what scrolls in the place keyed `place` while it shows `content`.
pub(crate) fn viewport_key(place: &str, content: &str) -> String {
    if content.is_empty() { format!("{place}/viewport") } else { format!("{place}/{content}") }
}

/// The title `name` with what it is `within` before it and its `status` behind it. What has no room is cut off.
fn title(within: Option<&str>, name: &str, status: Option<El>, is_narrow: bool, theme: &DesktopTheme) -> El {
    let (scale, palette) = (&theme.typography, theme.palette);
    let words = |words: &str, style: TextStyle, ink: Swatch| text(words.to_owned()).font(style).color(ink.color());
    let within = within.map(|within| {
        let most = if is_narrow { 110.0 } else { 180.0 };
        let within = words(within, scale.regular(scale.label), palette.text_muted).key(TITLE_WITHIN_KEY);
        let line = words("/", medium(theme, scale.label), palette.text_disabled).mx(6.0).shrink_by(0.0);
        [within.max_w(most).shrink().min_w(0.0).single_line().truncate(), line.a11y_hidden()]
    });
    let name = words(name, medium(theme, scale.label), palette.text_primary).key(TITLE_KEY).role(Role::Heading.aria());
    row()
        .grow(1.0)
        .min_w(0.0)
        .items_center()
        .children(within.into_iter().flatten())
        .child(name.shrink().min_w(0.0).single_line().truncate())
        .children(status.map(|status| row().ml(4.0).shrink_by(0.0).child(status)))
}

fn title_bar<S, F>(
    title: El,
    title_from: f32,
    tools: Option<El>,
    rail_toggle: Option<RailToggle<'_>>,
    theme: &DesktopTheme,
    on_intent: &Rc<F>,
) -> El
where
    S: 'static,
    F: Fn(&mut S, FrameIntent) + 'static,
{
    let toggle = rail_toggle.map(|toggle| {
        let on_intent = Rc::clone(on_intent);
        let key = toggle.key;
        icon_button(key, IconName::PanelRight, toggle.label, theme, move |state: &mut S| {
            on_intent(state, FrameIntent::Pressed(key));
        })
        .expanded(toggle.is_open)
    });
    row()
        .key(TITLE_BAR_KEY)
        .w_full()
        .h(TITLE_BAR_HEIGHT)
        .items_center()
        .gap(2.0)
        .pl(title_from)
        .pr(6.0)
        .window_drag()
        .child(title)
        .children(tools)
        .children(toggle)
}

/// The text style of what stands out a little: titles in a bar, the entry that is shown.
pub(crate) fn medium(theme: &DesktopTheme, size: f32) -> TextStyle {
    TextStyle::new(size, 500.0).family(theme.typography.sans)
}

fn mode_bar<S, F>(
    label: &str,
    modes: &[ModeButton<'_>],
    account: Option<El>,
    theme: &DesktopTheme,
    on_intent: &Rc<F>,
) -> El
where
    S: 'static,
    F: Fn(&mut S, FrameIntent) + 'static,
{
    let list = col().key(NAV_KEY).role("navigation").label(label).grow(1.0).min_h(0.0).items_center().gap(4.0);
    let buttons = |is_last: bool| modes.iter().filter(move |mode| mode.is_last == is_last);
    let list = list
        .children(buttons(false).map(|mode| mode_button(mode, theme, on_intent)))
        .child(el().grow(1.0))
        .children(buttons(true).map(|mode| mode_button(mode, theme, on_intent)));
    // As big as a mode, whatever it is wrapped in.
    let account = account.map(|account| col().size(34.0, 34.0).child(account));
    col().w(MODE_BAR_WIDTH).h_full().items_center().gap(4.0).pt(4.0).pb(10.0).child(list).children(account)
}

fn mode_button<S, F>(mode: &ModeButton<'_>, theme: &DesktopTheme, on_intent: &Rc<F>) -> El
where
    S: 'static,
    F: Fn(&mut S, FrameIntent) + 'static,
{
    let (colours, palette) = (colours(theme), theme.palette);
    let (on_intent, key) = (Rc::clone(on_intent), mode.key);
    let ink = if mode.is_selected { palette.text_primary } else { palette.text_secondary };
    let name = match &mode.attention {
        Some((_, words)) => format!("{} · {words}", mode.label),
        None => mode.label.to_owned(),
    };
    let button = el()
        .key(key)
        .role(Role::Button.aria())
        .label(name.clone())
        .help(name)
        .help_side(Side::Right)
        .focusable(true)
        .press_on_return()
        .a11y_selected(mode.is_selected)
        .size(34.0, 34.0)
        .radius(CONTROL_RADIUS)
        .center()
        .child(icon(mode.icon.drawing(18.0), 18.0).color(ink.color()))
        .on_press(move |state: &mut S| on_intent(state, FrameIntent::Pressed(key)));
    let button = match &mode.shortcut {
        Some(shortcut) => button.help_keys(caps(shortcut)),
        None => button,
    };
    let button = if mode.is_selected {
        button.fill(palette.canvas.color()).border(1.0, colours.divider.color())
    } else {
        button.hover_fill(colours.hover.color())
    };
    let Some((count, _)) = &mode.attention else { return button };
    let count = control_label(&count.to_string(), theme.typography.strong(9.5), Swatch::opaque(0xffffff));
    let badge = el().pin(None, Some(1.0), Some(0.0), None).h(14.0).min_w(14.0).px(3.0).radius(7.0).center();
    button.child(badge.fill(colours.count.color()).child(count))
}

fn page(page: PageSlot<'_>, theme: &DesktopTheme) -> El {
    let place = col().key(BODY_KEY).role("main").grow(1.0).min_w(0.0).h_full();
    let place = if page.is_subtle { place.fill(colours(theme).subtle.color()) } else { place };
    let viewport = col().key(viewport_key(BODY_KEY, page.key)).w_full().grow(1.0).min_h(0.0);
    let scrolled = |viewport: El, body: El| viewport.items_center().scroll(ScrollSpec::default()).child(body);
    let body = col().w_full();
    place.child(match page.room {
        PageRoom::Column => scrolled(viewport, body.max_w(PAGE_WIDTH).px(40.0).pt(32.0).pb(48.0).child(page.body)),
        PageRoom::Width => scrolled(viewport, body.child(page.body)),
        PageRoom::Whole => viewport.child(page.body),
    })
}

/// The line between a column and the page. Dragging it, or an arrow key on it, sizes the column.
fn edge<S, F>(key: &'static str, column: Column, slot: &ColumnSlot<'_>, on_intent: &Rc<F>) -> El
where
    S: 'static,
    F: Fn(&mut S, FrameIntent) + 'static,
{
    let (from_drag, from_key, width) = (Rc::clone(on_intent), Rc::clone(on_intent), slot.width);
    // The sidebar grows to the right, the rail to the left.
    let grows = if column == Column::Sidebar { 1.0 } else { -1.0 };
    let line = el().key(key).role("separator").label(slot.edge_label).focusable(true).w(6.0);
    let line = line.cursor(Cursor::ResizeColumn);
    let line = match column {
        Column::Sidebar => line.pin(None, Some(0.0), Some(-3.0), Some(0.0)),
        Column::Rail => line.pin(Some(-3.0), Some(0.0), None, Some(0.0)),
    };
    let least = if column == Column::Sidebar { SIDEBAR_MIN_WIDTH } else { RAIL_MIN_WIDTH };
    line.range_value(f64::from(width), f64::from(least), f64::from(slot.most))
        .on_drag(move |state: &mut S, drag: &mut Drag, _: &mut Tx| match drag.phase {
            Phase::Down => drag.data = width,
            Phase::Move | Phase::Up if drag.dx != 0.0 => {
                from_drag(state, FrameIntent::Resized(column, drag.data + grows * drag.dx));
            }
            Phase::Move | Phase::Up => {}
        })
        .on_key(move |state: &mut S, event: &KeyEvent, _: &mut Tx| {
            let step = match event.key {
                Key::Right if event.mods == Mods::NONE => RESIZE_STEP,
                Key::Left if event.mods == Mods::NONE => -RESIZE_STEP,
                _ => return false,
            };
            from_key(state, FrameIntent::Resized(column, width + grows * step));
            true
        })
}

/// A button that is only an icon, read as `label`.
pub(crate) fn icon_button<S: 'static>(
    key: &str,
    drawing: IconName,
    label: &str,
    theme: &DesktopTheme,
    on_press: impl Fn(&mut S) + 'static,
) -> El {
    el().key(key)
        .role(Role::Button.aria())
        .label(label)
        .help(label)
        .focusable(true)
        .press_on_return()
        .size(28.0, 28.0)
        .radius(6.0)
        .center()
        .hover_fill(colours(theme).hover.color())
        .child(icon(drawing.drawing(16.0), 16.0).color(theme.palette.text_secondary.color()))
        .on_press(on_press)
}

#[cfg(test)]
mod tests;
