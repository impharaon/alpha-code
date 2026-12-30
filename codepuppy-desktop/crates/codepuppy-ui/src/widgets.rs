//! Accessible Rune element builders (E4). Every interactive control carries a stable key, a
//! WAI-ARIA role, an accessible label and keyboard focus, so screen readers and headless
//! `rune::Runtime` tests address controls by meaning instead of pixel coordinates. Colours and
//! sizes come only from the [`DesktopTheme`].

use std::rc::Rc;

use rune::rune_a11y::Action;
use rune::{
    Color, Cursor, El, InlineAlign, InlineBox, Key, KeyEvent, LiveRegion, Mods, TextEdit, TextStyle, Tx, col, el, row,
    text, text_input,
};

use crate::components::{Badge, Button, FilterChip, InlineNotice, Switch, TextSize, field_frame};
use crate::i18n::{I18nCatalog, Locale};
use crate::render::{RenderContext, TEXT_BOX_EMS, UiIntent, render_node};
use crate::theme::{DesktopTheme, Palette, Swatch, Tone};
use crate::tokens::leading;
use crate::{Node, Role};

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

/// A control that is drawn outside a page: its words are given as they are, and a press on it runs
/// `on_press`. In a page the same control is a node.
fn drawn<S: 'static>(control: impl Into<Node>, theme: &DesktopTheme, on_press: impl Fn(&mut S) + 'static) -> El {
    let catalog = I18nCatalog::new(Locale::default());
    render_node(&control.into(), RenderContext { catalog: &catalog, theme }, move |state: &mut S, _| on_press(state))
}

/// What the only control of a [`drawn`] tree sends. Whoever drew it knows what the press means.
const PRESSED: UiIntent = UiIntent::Command("pressed");

/// An on/off switch (`role="switch"`): a [`Switch`].
pub fn switch_control<S: 'static>(
    key: &str,
    label: &str,
    checked: bool,
    theme: &DesktopTheme,
    on_press: impl Fn(&mut S) + 'static,
) -> El {
    drawn(Switch::new(key.to_owned(), label.to_owned(), checked).press(PRESSED), theme, on_press)
}

/// One choice of a single-selection group (`role="radio"`), drawn as a [`FilterChip`].
pub fn choice_pill<S: 'static>(
    key: &str,
    label: &str,
    selected: bool,
    theme: &DesktopTheme,
    on_press: impl Fn(&mut S) + 'static,
) -> El {
    let chip = FilterChip::new(key.to_owned(), label.to_owned(), selected).press(PRESSED);
    drawn(chip, theme, on_press).role(Role::Radio.aria())
}

/// A push button (`role="button"`): a [`Button`]. A disabled one stays reachable by keyboard and screen
/// reader, reads as dimmed, and never runs `on_press`.
pub fn action_button<S: 'static>(
    key: &str,
    label: &str,
    enabled: bool,
    primary: bool,
    theme: &DesktopTheme,
    on_press: impl Fn(&mut S) + 'static,
) -> El {
    let button = if primary {
        Button::primary(key.to_owned(), label.to_owned())
    } else {
        Button::new(key.to_owned(), label.to_owned())
    };
    drawn(button.enabled(enabled).press(PRESSED), theme, on_press)
}

/// A banner announcing state (`role="status"` or `role="alert"`) in a status tone: an [`InlineNotice`]. Its
/// accessible name is the title, so the drawn title is not read a second time; the detail is its content.
pub fn info_banner(key: &str, role: BannerRole, title: &str, detail: &str, tone: Tone, theme: &DesktopTheme) -> El {
    let notice = if detail.is_empty() {
        InlineNotice::new(key.to_owned(), tone, title.to_owned())
    } else {
        InlineNotice::new(key.to_owned(), tone, detail.to_owned()).title(title.to_owned())
    };
    drawn(notice, theme, |_: &mut ()| {}).role(role.role().aria()).live_region(role.live())
}

/// A short status label in a tone (`role="status"`), drawn as a [`Badge`]: risk, provenance or state.
pub fn status_badge(key: &str, label: &str, tone: Tone, theme: &DesktopTheme) -> El {
    drawn(Badge::new(key.to_owned(), label.to_owned()).tone(tone), theme, |_: &mut ()| {}).role(Role::Status.aria())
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
    /// The key of the entry of a list the text searches that Return picks; a reader hears it while the
    /// keyboard stays here.
    pub active: Option<&'a str>,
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
        .wrap_anywhere()
        .a11y_hidden()
}

/// `words`, the text of the box, with what the input method composes and `caret` behind its last letter: they
/// stand in its last line and move with it. The composition is no wider than `room` there; a wider one goes
/// under the text, and wraps inside the box.
fn with_caret(shown: &TextBox<'_>, words: El, composing: Option<&str>, caret: El, room: f32, ink: Swatch) -> El {
    let height = caret_height(shown.font);
    let place = |width| InlineBox::new(width, height).align(InlineAlign::TextCenter);
    // The caret takes no room of its own, so that no letter moves and no line breaks for it.
    let caret_at = |x| el().absolute(x, 0.0).size(CARET, height).child(caret);
    // While nothing is typed the text is the placeholder, and what is typed takes its place.
    let end = shown.content.len();
    let Some(composition) = composing else {
        return row().child(words.inline(end, place(0.0), el().child(caret_at(0.0))));
    };
    let composed =
        text(composition.to_owned()).key(preedit_text_key(shown.key)).font(shown.font).color(paint(ink)).a11y_hidden();
    let width = rune::text::measure(composition, &[], shown.font, None).0.ceil();
    if width <= room {
        let behind = row().items_center().child(composed.nowrap()).child(caret_at(width));
        return row().child(words.inline(end, place(width), behind));
    }
    let composed = composed.shrink().wrap_anywhere().inline(composition.len(), place(0.0), el().child(caret_at(0.0)));
    row().items_end().flex_wrap().child(words).child(composed)
}

/// An editable text box (`role="textbox"`) the application edits itself: it shows the committed
/// content (or the muted placeholder), then the input method's open composition, then, while it has the
/// focus, a caret that holds the window's input method, so typed text, dead keys and CJK composition
/// reach `App::on_ime`. Its accessible value is the committed content only. While selected, all of the
/// content is highlighted and reads as selected. One that is not editable can be read and reached.
/// `width` is how wide the box was laid out last, 0 before it was.
pub(crate) fn text_box<S: 'static>(
    shown: &TextBox<'_>,
    send: Option<&Dispatch<S>>,
    width: f32,
    theme: &DesktopTheme,
) -> El {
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
    let drawn = if is_selected { drawn.fill(paint(palette.accent_subtle)) } else { drawn };
    // The caret is the ring of an empty box: it shows as long as the field has the focus and the window the keyboard.
    let caret = el()
        .key(caret_key(key))
        .size(CARET, caret_height(shown.font))
        .focus_ring_for(key, CARET, -CARET, theme.of_keyboard(palette.text_primary))
        .focus_ring_always()
        .ime_cursor()
        .a11y_hidden();
    // Before the first layout, what every text box has room for.
    let room = if width > 0.0 { width - left - right } else { theme.typography.body * TEXT_BOX_EMS };
    let line = with_caret(shown, drawn, composing, caret, room, palette.accent);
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
        .label(shown.label)
        .focusable(true)
        .autofocus()
        .no_focus_ring()
        .active_descendant(shown.active.unwrap_or(key))
        .cursor(Cursor::Text)
        .w_full()
        .min_h(shown.least)
        .pt(top)
        .pr(right)
        .pb(bottom)
        .pl(left)
        .child(line);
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

/// How high the caret is among letters of `font`.
fn caret_height(font: TextStyle) -> f32 {
    font.size * 1.25
}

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
        active: None,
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
    field_frame(theme, key, text_box::<S>(&shown, None, 0.0, theme))
}

/// A read-only text box (`role="textbox"`, `aria-readonly`) showing `content` as typed, CJK
/// included, or the muted `placeholder` when empty. Its accessible value is the content.
pub fn text_preview_box(key: &str, label: &str, content: &str, placeholder: &str, theme: &DesktopTheme) -> El {
    let shown = TextBox { placeholder, is_editable: false, ..plain_box(key, label, content, theme) };
    field_frame(theme, key, text_box::<()>(&shown, None, 0.0, theme))
}

#[cfg(test)]
mod tests;
