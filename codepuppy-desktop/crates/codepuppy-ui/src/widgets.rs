//! Accessible Rune element builders (E4). Every interactive control carries a stable key, a
//! WAI-ARIA role, an accessible label and keyboard focus, so screen readers and headless
//! `rune::Runtime` tests address controls by meaning instead of pixel coordinates. Colours and
//! sizes come only from the [`DesktopTheme`].

use std::rc::Rc;

use rune::rune_a11y::Action;
use rune::{
    Color, Cursor, El, Key, KeyEvent, LiveRegion, Mods, ScrollSpec, TextEdit, TextStyle, Tx, col, el, row, text,
    text_input,
};

use crate::components::{TextSize, field_frame, overlay_layer};
use crate::render::UiIntent;
use crate::theme::{DesktopTheme, Palette, Swatch, Tone};
use crate::tokens::leading;
use crate::{Choice, Role, TabsIntent, tabs_key};

/// Key of the outer window frame built by [`app_frame`].
pub const FRAME_KEY: &str = "app/frame";
/// Key of the navigation tab list.
pub const NAV_KEY: &str = "app/nav";
/// Key of the content panel.
pub const BODY_KEY: &str = "app/body";
/// Key of the status strip under the content.
pub const STATUS_KEY: &str = "app/status";

/// One navigation tab of the window frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NavTab<'a> {
    pub key: &'static str,
    pub label: &'a str,
    pub selected: bool,
}

/// How a banner is announced.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BannerRole {
    /// Announced when the user is idle (`role="status"`).
    Status,
    /// Announced at once (`role="alert"`): a refusal or failure the user must see.
    Alert,
}

impl BannerRole {
    pub const fn role(self) -> Role {
        match self {
            Self::Status => Role::Status,
            Self::Alert => Role::Alert,
        }
    }

    pub const fn live(self) -> LiveRegion {
        match self {
            Self::Status => LiveRegion::Polite,
            Self::Alert => LiveRegion::Assertive,
        }
    }
}

fn paint(swatch: Swatch) -> Color {
    swatch.color()
}

/// The words drawn on a control. The control's accessible name already says them, so they are not
/// read again; words wider than the control wrap in it instead of running out of its side.
pub(crate) fn control_label(label: &str, style: TextStyle, ink: Swatch) -> El {
    text(label.to_owned()).font(style).color(paint(ink)).shrink().wrap().a11y_hidden()
}

/// `body` inside a container keyed `scope`. Rune delivers a press to the control at the path of
/// keys the press was drawn under, after re-running the view, so a press on a frame drawn under
/// another scope (an account that has since been replaced) reaches nothing in a frame drawn under
/// this one instead of the control that took its place.
pub fn press_scope(scope: String, body: El) -> El {
    col().key(scope).w_full().grow(1.0).child(body)
}

/// The window frame: a navigation tab list, the content panel and an optional status strip.
/// Pressing a tab calls `on_select` with the tab's key. Every tab is a Tab stop, and the arrow keys,
/// Home and End move between the tabs without opening one. The tabs and the strip stay in the
/// window; a page taller than what is left between them scrolls there, each tab's page at its own
/// place. Tabs wider than the window, at a large font size, stay on one line that scrolls sideways
/// with the wheel and to the focused tab, so they never take the page's height.
pub fn app_frame<S, F>(
    nav_label: &str,
    tabs: &[NavTab<'_>],
    on_select: F,
    body: El,
    status: Option<El>,
    theme: &DesktopTheme,
) -> El
where
    S: 'static,
    F: Fn(&mut S, &'static str) + 'static,
{
    let palette = &theme.palette;
    let on_select = Rc::new(on_select);
    let shown = tabs.iter().find(|tab| tab.selected).map_or("", |tab| tab.key);
    let stops: Vec<Choice> = tabs.iter().map(|tab| Choice::text(tab.key, tab.label, tab.selected, true)).collect();
    let nav = row()
        .key(NAV_KEY)
        .role(Role::TabList.aria())
        .label(nav_label)
        .w_full()
        .scroll_x()
        .scroll_x_wheel(true)
        .gap(theme.space(1))
        .padding(theme.space(2))
        .fill(paint(palette.window_background))
        .on_key(move |_: &mut S, event: &KeyEvent, tx: &mut Tx| {
            let current = stops.iter().position(|stop| tx.focused() == Some(stop.key));
            match current.and_then(|current| tabs_key(event, Some(current), &stops)) {
                Some(TabsIntent::Move(index)) => {
                    tx.focus(stops[index].key, true);
                    tx.scroll_into_view(stops[index].key);
                    true
                }
                _ => false,
            }
        })
        .children(tabs.iter().map(|tab| nav_tab(tab, Rc::clone(&on_select), theme)));
    let panel = col()
        .key(BODY_KEY)
        .role(Role::TabPanel.aria())
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .fill(paint(palette.canvas))
        .child(
            col()
                .key(page_viewport_key(shown))
                .grow(1.0)
                .min_h(0.0)
                .w_full()
                .scroll(ScrollSpec::default())
                .child(col().w_full().padding(theme.space(4)).child(body)),
        );
    let frame = col().key(FRAME_KEY).w_full().h_full().fill(paint(palette.window_background)).child(nav).child(panel);
    let status = status.map(|status| row().key(STATUS_KEY).w_full().padding(theme.space(2)).child(status));
    frame.children(status).child(overlay_layer())
}

/// Key of the scroll viewport the page of the tab keyed `tab` is drawn in.
fn page_viewport_key(tab: &str) -> String {
    format!("{BODY_KEY}/{tab}")
}

fn nav_tab<S, F>(tab: &NavTab<'_>, on_select: Rc<F>, theme: &DesktopTheme) -> El
where
    S: 'static,
    F: Fn(&mut S, &'static str) + 'static,
{
    let palette = &theme.palette;
    let type_scale = &theme.typography;
    let key = tab.key;
    let (fill, ink, style) = if tab.selected {
        (palette.canvas, palette.text_primary, type_scale.strong(type_scale.label))
    } else {
        (palette.window_background, palette.text_secondary, type_scale.regular(type_scale.label))
    };
    el().key(key)
        .role(Role::Tab.aria())
        .label(tab.label)
        .focusable(true)
        .a11y_selected(tab.selected)
        .padding(theme.space(2))
        .radius(theme.radius())
        .fill(paint(fill))
        .max_w_full()
        .child(control_label(tab.label, style, ink))
        .on_press(move |state: &mut S| on_select(state, key))
}

/// An on/off switch (`role="switch"`): label text beside a track whose thumb sits right when on.
pub fn switch_control<S: 'static>(
    key: &str,
    label: &str,
    checked: bool,
    theme: &DesktopTheme,
    on_press: impl Fn(&mut S) + 'static,
) -> El {
    let palette = &theme.palette;
    let type_scale = &theme.typography;
    let track_fill = if checked { palette.accent_solid } else { palette.border_strong };
    let thumb = el().size(16.0, 16.0).radius(8.0).fill(paint(palette.text_on_accent));
    let gap = el().grow(1.0);
    let track = row().size(36.0, 20.0).radius(10.0).padding(2.0).items_center().fill(paint(track_fill));
    let track = if checked { track.child(gap).child(thumb) } else { track.child(thumb).child(gap) };
    row()
        .key(key)
        .role(Role::Switch.aria())
        .label(label)
        .focusable(true)
        .checked(checked)
        .items_center()
        .gap(theme.space(3))
        .padding(theme.space(1))
        .child(control_label(label, type_scale.regular(type_scale.body), palette.text_primary))
        .child(track)
        .on_press(on_press)
}

/// One choice of a single-selection group (`role="radio"`), drawn as a pill.
pub fn choice_pill<S: 'static>(
    key: &str,
    label: &str,
    selected: bool,
    theme: &DesktopTheme,
    on_press: impl Fn(&mut S) + 'static,
) -> El {
    let palette = &theme.palette;
    let type_scale = &theme.typography;
    let (fill, stroke, ink) = if selected {
        (palette.accent_subtle, palette.accent, palette.accent)
    } else {
        (palette.muted_background, palette.border, palette.text_secondary)
    };
    el().key(key)
        .role(Role::Radio.aria())
        .label(label)
        .focusable(true)
        .checked(selected)
        .px(theme.space(3))
        .py(theme.space(1) + 2.0)
        .radius(999.0)
        .fill(paint(fill))
        .border(1.0, paint(stroke))
        .max_w_full()
        .child(control_label(label, type_scale.regular(type_scale.label), ink))
        .on_press(on_press)
}

/// A push button (`role="button"`). A disabled button stays reachable by keyboard and screen
/// reader, reads as dimmed, and never runs `on_press`.
pub fn action_button<S: 'static>(
    key: &str,
    label: &str,
    enabled: bool,
    primary: bool,
    theme: &DesktopTheme,
    on_press: impl Fn(&mut S) + 'static,
) -> El {
    let palette = &theme.palette;
    let type_scale = &theme.typography;
    let (fill, stroke, ink) = match (enabled, primary) {
        (false, _) => (palette.muted_background, palette.border, palette.text_disabled),
        (true, true) => (palette.accent_solid, palette.accent_solid, palette.text_on_accent),
        (true, false) => (palette.panel_background, palette.border_strong, palette.text_primary),
    };
    let button = el()
        .key(key)
        .role(Role::Button.aria())
        .label(label)
        .focusable(true)
        .disabled(!enabled)
        .px(theme.space(4))
        .py(theme.space(2))
        .radius(theme.radius())
        .fill(paint(fill))
        .border(1.0, paint(stroke))
        .max_w_full()
        .child(control_label(label, type_scale.strong(type_scale.label), ink));
    if enabled { button.on_press(on_press) } else { button }
}

/// A banner announcing state (`role="status"` or `role="alert"`) in a status tone. Its accessible
/// name is the title, so the drawn title is not read a second time; the detail is its content.
pub fn info_banner(key: &str, role: BannerRole, title: &str, detail: &str, tone: Tone, theme: &DesktopTheme) -> El {
    let colors = theme.palette.tone(tone);
    let type_scale = &theme.typography;
    let banner = col()
        .key(key)
        .role(role.role().aria())
        .label(title)
        .live_region(role.live())
        .w_full()
        .gap(theme.space(1))
        .padding(theme.space(3))
        .radius(theme.radius())
        .fill(paint(colors.surface))
        .border(1.0, paint(colors.foreground))
        .child(
            text(title.to_owned())
                .font(type_scale.strong(type_scale.body))
                .color(paint(colors.on_surface))
                .wrap()
                .a11y_hidden(),
        );
    if detail.is_empty() {
        banner
    } else {
        banner.child(
            text(detail.to_owned()).font(type_scale.regular(type_scale.label)).color(paint(colors.on_surface)).wrap(),
        )
    }
}

/// A short status label in a tone (`role="status"`), drawn as a pill: risk, provenance or state.
pub fn status_badge(key: &str, label: &str, tone: Tone, theme: &DesktopTheme) -> El {
    let colors = theme.palette.tone(tone);
    let type_scale = &theme.typography;
    el().key(key)
        .role(Role::Status.aria())
        .label(label)
        .px(theme.space(2))
        .py(theme.space(1) / 2.0)
        .radius(999.0)
        .fill(paint(colors.surface))
        .border(1.0, paint(colors.foreground))
        .max_w_full()
        .child(control_label(label, type_scale.strong(type_scale.label), colors.on_surface))
}

/// Key of the text element inside a [`text_preview_box`] or [`composer_box`] keyed `key`.
pub fn preview_text_key(key: &str) -> String {
    format!("{key}:text")
}

/// Key of the open input-method composition inside a [`composer_box`] keyed `key`.
pub fn preedit_text_key(key: &str) -> String {
    format!("{key}:preedit")
}

/// Key of the caret inside a [`composer_box`] keyed `key`.
pub fn caret_key(key: &str) -> String {
    format!("{key}:caret")
}

/// Key of the part of a [`composer_box`] keyed `key` that the keyboard and the input method are in.
fn edit_scope_key(key: &str) -> String {
    format!("{key}:edit")
}

/// A box text is typed in, without the frame it is in.
pub(crate) struct TextBox<'a> {
    pub key: &'a str,
    pub label: &'a str,
    /// The committed text.
    pub content: &'a str,
    /// The input method's open composition, after the text.
    pub preedit: Option<&'a str>,
    /// Shown while there is no text.
    pub placeholder: &'a str,
    /// What a reader hears after the name: a hint, or what is wrong.
    pub described: Option<&'a str>,
    /// All of the text is selected.
    pub is_selected: bool,
    pub is_editable: bool,
    pub is_enabled: bool,
    pub is_invalid: bool,
    pub is_required: bool,
    pub is_multiline: bool,
    /// What Return sends unless the input method is composing.
    pub submit: Option<UiIntent>,
    /// What Return sends, and the keyboard leaving.
    pub commit: Option<UiIntent>,
    pub font: TextStyle,
    pub ink: Swatch,
    /// Points around the text: top, right, bottom, left.
    pub padding: [f32; 4],
    /// How high it is at least.
    pub least: f32,
}

/// Where what a press or a key sends goes.
pub(crate) type Dispatch<S> = Rc<dyn Fn(&mut S, UiIntent)>;

/// The text box as a screen reader finds it, over what the field draws. Rune publishes
/// `Role::TextInput` for its own text input only, and an ordinary element with `role="textbox"` as a
/// group; the field draws its text itself, so this one's is not seen.
fn published_text(shown: &TextBox<'_>) -> El {
    let mut edit = TextEdit::new(shown.content);
    if shown.is_selected {
        edit.set_selection(0, shown.content.len());
    }
    let mut input = text_input(&edit, shown.font)
        .key(shown.key)
        .label(shown.label)
        .color(Color::TRANSPARENT)
        .focusable(true)
        .invalid(shown.is_invalid)
        .required(shown.is_required)
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0));
    if !shown.is_multiline {
        input = input.single_line();
    }
    if let Some(described) = shown.described {
        input = input.description(described);
    }
    input
}

/// The text of the box as it is drawn: the content, or the quiet placeholder while there is none.
fn drawn_text(shown: &TextBox<'_>, is_composing: bool, palette: &Palette) -> El {
    let (words, ink) = if shown.content.is_empty() && !is_composing {
        (shown.placeholder, palette.text_muted)
    } else {
        (shown.content, shown.ink)
    };
    text(words.to_owned())
        .key(preview_text_key(shown.key))
        .font(shown.font)
        .color(paint(ink))
        .shrink()
        .wrap()
        .a11y_hidden()
}

/// An editable text box (`role="textbox"`) the application edits itself: it shows the committed
/// content (or the muted placeholder), then the input method's open composition, then, while it has the
/// focus, a caret that holds the window's input method, so typed text, dead keys and CJK composition
/// reach `App::on_ime`. Its accessible value is the committed content only. While selected, all of the
/// content is highlighted and reads as selected. One that is not editable can be read and reached.
pub(crate) fn text_box<S: 'static>(shown: &TextBox<'_>, send: Option<&Dispatch<S>>, theme: &DesktopTheme) -> El {
    let palette = theme.palette;
    let key = shown.key;
    let [top, right, bottom, left] = shown.padding;
    if !shown.is_editable {
        let drawn = drawn_text(shown, false, palette);
        let drawn = row().w_full().min_h(shown.least).items_start().pt(top).pr(right).pb(bottom).pl(left).child(drawn);
        let input = published_text(shown);
        let input = if shown.is_enabled { input.read_only(true) } else { input.disabled(true) };
        return col().w_full().child(input).child(drawn);
    }
    let composing = shown.preedit.filter(|text| !text.is_empty());
    let drawn = drawn_text(shown, composing.is_some(), palette);
    let is_selected = shown.is_selected && !shown.content.is_empty();
    // Text wider than the field wraps in it, with the caret on its last line.
    let mut line = row().items_end().child(if is_selected { drawn.fill(paint(palette.accent_subtle)) } else { drawn });
    if let Some(composition) = composing {
        // A composition too long to follow the text goes under it, and wraps inside the field.
        line = line.flex_wrap().child(
            text(composition.to_owned())
                .key(preedit_text_key(key))
                .font(shown.font)
                .color(paint(palette.accent))
                .shrink()
                .wrap()
                .a11y_hidden(),
        );
    }
    // The caret is the ring of an empty box: it shows as long as the field has the focus.
    let caret = el()
        .key(caret_key(key))
        .size(CARET, shown.font.size * 1.25)
        .focus_ring_for(key, CARET, -CARET, paint(palette.text_primary))
        .focus_ring_always()
        .ime_cursor()
        .a11y_hidden();
    // Rune keeps the input method from the application while a text input of its own has the focus, so
    // the keyboard is in the box around the drawn text. What a reader finds under the key is the text
    // input: focus asked for there goes on to the box, and the box names it as the place the reader is
    // at. An assistive edit is declined, for the application takes text only as it is typed.
    let scope = edit_scope_key(key);
    let (inside, field) = (scope.clone(), key.to_owned());
    let input = published_text(shown)
        .tab_index(-1)
        .a11y_text_actions(&[Action::ReplaceSelectedText])
        .on_a11y_text_action(|_: &mut S, _, _| false)
        .on_focus_change(move |_: &mut S, focused, tx: &mut Tx| {
            if focused {
                let ring = tx.focus_visible();
                tx.focus_in(inside.clone(), field.clone(), ring);
            }
        });
    // A dialog starts at its first field.
    let mut edited = col()
        .key(key)
        .focusable(true)
        .autofocus()
        .no_focus_ring()
        .active_descendant(key)
        .cursor(Cursor::Text)
        .w_full()
        .min_h(shown.least)
        .pt(top)
        .pr(right)
        .pb(bottom)
        .pl(left)
        .child(line.child(caret));
    let on_return: Vec<UiIntent> = [shown.commit, shown.submit].into_iter().flatten().collect();
    if let Some(send) = send.filter(|_| !on_return.is_empty() && composing.is_none() && !shown.is_multiline) {
        let send = Rc::clone(send);
        edited = edited.on_key(move |state: &mut S, event: &KeyEvent, _: &mut Tx| {
            let is_return = event.key == Key::Enter && event.mods == Mods::NONE;
            if is_return {
                on_return.iter().for_each(|intent| send(state, *intent));
            }
            is_return
        });
    }
    if let (Some(send), Some(commit)) = (send, shown.commit) {
        let send = Rc::clone(send);
        edited = edited.on_focus_change(move |state: &mut S, focused, _: &mut Tx| {
            if !focused {
                send(state, commit);
            }
        });
    }
    col().w_full().child(input).child(col().key(scope).role("none").w_full().child(edited))
}

/// How wide a caret is.
const CARET: f32 = 1.5;

/// The facts of the text box keyed `key` of a page that says no more than its text.
fn plain_box<'a>(key: &'a str, label: &'a str, content: &'a str, theme: &DesktopTheme) -> TextBox<'a> {
    let font = theme.typography.regular(theme.typography.body);
    let above = (32.0 - TextSize::Body.design() * leading::SNUG) / 2.0;
    TextBox {
        key,
        label,
        content,
        preedit: None,
        placeholder: "",
        described: None,
        is_selected: false,
        is_editable: true,
        is_enabled: true,
        is_invalid: false,
        is_required: false,
        is_multiline: false,
        submit: None,
        commit: None,
        font: font.lh(font.size * leading::SNUG),
        ink: theme.palette.text_primary,
        padding: [above, 10.0, above, 10.0],
        least: 0.0,
    }
}

/// An editable text box in its frame.
pub fn composer_box<S: 'static>(
    key: &str,
    label: &str,
    content: &str,
    preedit: Option<&str>,
    placeholder: &str,
    selected: bool,
    theme: &DesktopTheme,
) -> El {
    let shown = TextBox { preedit, placeholder, is_selected: selected, ..plain_box(key, label, content, theme) };
    field_frame(theme.palette, key, text_box::<S>(&shown, None, theme))
}

/// A read-only text box (`role="textbox"`, `aria-readonly`) showing `content` as typed, CJK
/// included, or the muted `placeholder` when empty. Its accessible value is the content.
pub fn text_preview_box(key: &str, label: &str, content: &str, placeholder: &str, theme: &DesktopTheme) -> El {
    let shown = TextBox { placeholder, is_editable: false, ..plain_box(key, label, content, theme) };
    field_frame(theme.palette, key, text_box::<()>(&shown, None, theme))
}

#[cfg(test)]
mod tests;
