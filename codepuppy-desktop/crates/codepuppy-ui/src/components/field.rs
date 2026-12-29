//! `Input`, `Textarea`, `SearchInput` and `InlineEdit`. The application types into the field that has the
//! keyboard, by its key; a page gives the text back as `value`.

use rune::{El, col, el, row};

use super::draw::{Draw, around, field_ringed, outlined, ringed, soft};
use super::keys::drawn_caps;
use super::layout::{TextSize, Weight};
use super::{ChoiceLabel, Fact, IconButton, NodeKey, OptionalLabel, Part, Role, UiIntent, Width};
use crate::i18n::Message;
use crate::icons::{IconName, icon};
use crate::theme::{DesktopTheme, Palette, Swatch};
use crate::tokens::{leading, radius};
use crate::widgets::TextBox;

/// The key of the button that empties the search field `key`.
pub fn clear_key(key: &str) -> String {
    format!("{key}:clear")
}

/// What stands around the control of a field: its name above it, and under it what is wrong with it or
/// what is said about it.
#[derive(Clone, Copy, Default)]
pub(crate) struct Around<'a> {
    pub label: Option<&'a ChoiceLabel>,
    pub is_required: bool,
    pub hint: Option<&'a ChoiceLabel>,
    pub error: Option<&'a ChoiceLabel>,
    /// The name stands before the control instead of above it.
    pub is_aside: bool,
}

/// How wide a name before its control is.
const ASIDE: f32 = 88.0;

impl Around<'_> {
    /// What a reader hears of the control after its name.
    pub fn described(&self, draw: &Draw<'_>) -> Option<String> {
        self.error.or(self.hint).map(|words| draw.say(words))
    }

    /// `control`, that of the component `key`, with what stands around it.
    pub fn drawn(&self, draw: &Draw<'_>, key: &str, control: El) -> El {
        let palette = draw.palette();
        let quiet = |words: &ChoiceLabel, ink| draw.label(draw.say(words), TextSize::Caption, Weight::Regular, ink);
        let label = self.label.map(|label| {
            let words = draw.label(draw.say(label), TextSize::Small, Weight::Medium, palette.text_primary);
            let star = draw.label("*", TextSize::Small, Weight::Medium, palette.danger.foreground);
            row().gap(2.0).child(words).children(self.is_required.then_some(star))
        });
        let below = match (self.error, self.hint) {
            (Some(error), _) => Some(draw.failure(error)),
            (None, Some(hint)) => Some(quiet(hint, palette.text_muted)),
            (None, None) => None,
        };
        if label.is_none() && below.is_none() {
            return control;
        }
        if !self.is_aside {
            return around(key, col().gap(6.0).children(label).child(control).children(below));
        }
        let name = row().w(ASIDE).children(label);
        let line = row().items_center().gap(12.0).child(name).child(control.grow(1.0).shrink());
        let below = below.map(|below| row().pl(ASIDE + 12.0).child(below));
        around(key, col().gap(4.0).child(line).children(below))
    }
}

/// The look of the box a field is typed in.
#[derive(Clone, Copy)]
struct Frame {
    fill: Swatch,
    hover_fill: Option<Swatch>,
    line: Option<Swatch>,
    hover_line: Option<Swatch>,
    corner: f32,
    is_invalid: bool,
}

/// The frame of a plain field keyed `key` around `inside`.
pub(crate) fn field_frame(theme: &DesktopTheme, key: &str, inside: El) -> El {
    Frame::new(theme.palette, true, false).drawn(theme, key, vec![inside.grow(1.0).shrink()])
}

impl Frame {
    fn new(palette: &Palette, is_enabled: bool, is_invalid: bool) -> Frame {
        if !is_enabled {
            let fill = palette.muted_background;
            return Frame {
                fill,
                hover_fill: None,
                line: None,
                hover_line: None,
                corner: radius::SM,
                is_invalid: false,
            };
        }
        Frame {
            fill: palette.panel_background,
            hover_fill: None,
            line: Some(palette.border),
            hover_line: Some(palette.border_strong),
            corner: radius::SM,
            is_invalid,
        }
    }

    /// The frame keyed `{key}:frame` with `inside` side by side in it.
    fn drawn(self, theme: &DesktopTheme, key: &str, inside: Vec<El>) -> El {
        let palette = theme.palette;
        let mut field = row().w_full().items_center().radius(self.corner).fill(self.fill.color()).children(inside);
        if let Some(line) = self.line {
            field = outlined(field, line);
        }
        if let Some(line) = self.hover_line {
            field = field.hover_border(line.color());
        }
        if let Some(fill) = self.hover_fill {
            field = field.hover_fill(fill.color());
        }
        if self.is_invalid {
            let line = palette.danger;
            let field = outlined(field, line.foreground).outline(3.0, 0.0, line.surface.color());
            return row().key(format!("{key}:frame")).role("none").w_full().child(soft(field));
        }
        field_ringed(soft(field), self.corner, theme).key(format!("{key}:frame")).role("none").w_full()
    }
}

/// One line of text.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct TextField {
    pub key: NodeKey,
    pub label: ChoiceLabel,
    /// What is in it. A page gives the dots of a password, never the password.
    pub value: String,
    /// The input method's open composition, after the text.
    pub preedit: Option<String>,
    pub placeholder: Option<ChoiceLabel>,
    pub hint: Option<ChoiceLabel>,
    pub error: Option<ChoiceLabel>,
    pub icon: Option<IconName>,
    pub suffix: Option<ChoiceLabel>,
    pub is_label_hidden: bool,
    pub is_label_aside: bool,
    pub is_required: bool,
    pub is_pill: bool,
    pub is_small: bool,
    pub is_code: bool,
    pub is_read_only: bool,
    pub submit: Option<UiIntent>,
    pub commit: Option<UiIntent>,
    pub is_enabled: bool,
}

impl TextField {
    /// `label` stands above it and is its name.
    pub fn new(key: impl Into<NodeKey>, label: impl Into<ChoiceLabel>, value: impl Into<String>) -> TextField {
        TextField {
            key: key.into(),
            label: label.into(),
            value: value.into(),
            preedit: None,
            placeholder: None,
            hint: None,
            error: None,
            icon: None,
            suffix: None,
            is_label_hidden: false,
            is_label_aside: false,
            is_required: false,
            is_pill: false,
            is_small: false,
            is_code: false,
            is_read_only: false,
            submit: None,
            commit: None,
            is_enabled: true,
        }
    }

    with! {
        /// Shown while there is no text.
        fn placeholder(words: impl Into<OptionalLabel>) => placeholder = words.into().0;
        /// What is said about it, under it.
        fn hint(words: impl Into<OptionalLabel>) => hint = words.into().0;
        /// What is wrong with it, under it in place of the hint.
        fn error(words: impl Into<OptionalLabel>) => error = words.into().0;
        fn icon(name: IconName) => icon = Some(name);
        /// Words after the text: a unit.
        fn suffix(words: impl Into<OptionalLabel>) => suffix = words.into().0;
        /// The label is only read.
        fn label_hidden() => is_label_hidden = true;
        /// The label stands before it instead of above it.
        fn label_aside() => is_label_aside = true;
        /// It has to be filled in: a star after the label.
        fn required() => is_required = true;
        /// Round at both ends.
        fn pill() => is_pill = true;
        /// 30 points high, in small text: an answer of one's own under a question.
        fn small() => is_small = true;
        /// In the font of code: a key, an address, a command.
        fn code() => is_code = true;
        /// Its text can be read and not changed.
        fn read_only(is_read_only: bool) => is_read_only = is_read_only;
        fn enabled(is_enabled: bool) => is_enabled = is_enabled;
        /// What Return sends, unless the input method is composing.
        fn submit(intent: impl Into<UiIntent>) => submit = Some(intent.into());
        /// The value is settled: what Return sends, and leaving the field.
        fn commit(intent: impl Into<UiIntent>) => commit = Some(intent.into());
    }
}

impl Part for TextField {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Textbox
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.label)));
        let more = [&self.placeholder, &self.hint, &self.error, &self.suffix];
        more.into_iter().for_each(|words| tell(Fact::Words(words.as_ref())));
        tell(Fact::Sends(self.submit));
        tell(Fact::Sends(self.commit));
    }

    fn compose(&mut self, text: &str) {
        self.preedit = Some(text.to_owned());
    }

    fn width(&self) -> Width {
        Width::Rest
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let around = Around {
            label: (!self.is_label_hidden).then_some(&self.label),
            is_required: self.is_required,
            hint: self.hint.as_ref(),
            error: self.error.as_ref(),
            is_aside: self.is_label_aside,
        };
        let described = around.described(draw);
        let (size, height, side) =
            if self.is_small { (TextSize::Small, 30.0, 11.0) } else { (TextSize::Label, 32.0, 10.0) };
        let style = draw.style(size, Weight::Regular);
        let font = if self.is_code { draw.theme.typography.as_code(style) } else { style };
        let above = draw.inset(height, size);
        let before = if self.icon.is_some() { 8.0 } else { side };
        let text = draw.host.text_box(&TextBox {
            key: &self.key,
            label: &draw.say(&self.label),
            content: &self.value,
            preedit: self.preedit.as_deref(),
            placeholder: &self.placeholder.as_ref().map(|words| draw.say(words)).unwrap_or_default(),
            described: described.as_deref(),
            active: None,
            is_selected: draw.selected == Some(&*self.key),
            is_editable: self.is_enabled && !self.is_read_only,
            is_enabled: self.is_enabled,
            is_invalid: self.error.is_some(),
            is_required: self.is_required,
            is_multiline: false,
            submit: self.submit,
            commit: self.commit,
            font: font.lh(font.size * leading::SNUG),
            ink: if self.is_enabled { palette.text_primary } else { palette.text_disabled },
            padding: [above, if self.suffix.is_some() { 8.0 } else { side }, above, before],
            least: 0.0,
        });
        let lead = self.icon.map(|name| row().pl(10.0).child(icon(name, 14.0, palette.text_primary)));
        let suffix = self.suffix.as_ref().map(|words| {
            row().pr(10.0).child(draw.line(draw.say(words), TextSize::Label, Weight::Regular, palette.text_muted))
        });
        let mut frame = Frame::new(palette, self.is_enabled, self.error.is_some());
        if self.is_pill {
            frame.corner = radius::FULL;
        } else if self.is_small {
            frame.corner = radius::MD;
        }
        let inside = lead.into_iter().chain([text.grow(1.0).shrink()]).chain(suffix).collect();
        around.drawn(draw, &self.key, frame.drawn(draw.theme, &self.key, inside))
    }
}

/// Text of several lines. It grows with what is in it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct TextArea {
    pub key: NodeKey,
    pub label: ChoiceLabel,
    pub value: String,
    /// The input method's open composition, after the text.
    pub preedit: Option<String>,
    pub placeholder: Option<ChoiceLabel>,
    pub hint: Option<ChoiceLabel>,
    pub error: Option<ChoiceLabel>,
    pub is_label_hidden: bool,
    pub is_required: bool,
    pub is_code: bool,
    pub is_read_only: bool,
    pub rows: u8,
    pub most: Option<usize>,
    pub commit: Option<UiIntent>,
    pub is_enabled: bool,
}

impl TextArea {
    /// `label` stands above it and is its name.
    pub fn new(key: impl Into<NodeKey>, label: impl Into<ChoiceLabel>, value: impl Into<String>) -> TextArea {
        TextArea {
            key: key.into(),
            label: label.into(),
            value: value.into(),
            preedit: None,
            placeholder: None,
            hint: None,
            error: None,
            is_label_hidden: false,
            is_required: false,
            is_code: false,
            is_read_only: false,
            rows: 3,
            most: None,
            commit: None,
            is_enabled: true,
        }
    }

    with! {
        /// Shown while there is no text.
        fn placeholder(words: impl Into<OptionalLabel>) => placeholder = words.into().0;
        /// What is said about it, under it.
        fn hint(words: impl Into<OptionalLabel>) => hint = words.into().0;
        /// What is wrong with it, under it in place of the hint.
        fn error(words: impl Into<OptionalLabel>) => error = words.into().0;
        /// The label is only read.
        fn label_hidden() => is_label_hidden = true;
        /// It has to be filled in: a star after the label.
        fn required() => is_required = true;
        /// In the font of code.
        fn code() => is_code = true;
        /// Its text can be read and not changed.
        fn read_only(is_read_only: bool) => is_read_only = is_read_only;
        /// How many lines there are at least: three unless given.
        fn rows(count: u8) => rows = count;
        /// How many characters it should have at most: a counter under it.
        fn most(characters: usize) => most = Some(characters);
        fn enabled(is_enabled: bool) => is_enabled = is_enabled;
        /// The value is settled: what leaving the field sends.
        fn commit(intent: impl Into<UiIntent>) => commit = Some(intent.into());
    }
}

impl Part for TextArea {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Textbox
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.label)));
        let more = [&self.placeholder, &self.hint, &self.error];
        more.into_iter().for_each(|words| tell(Fact::Words(words.as_ref())));
        tell(Fact::Sends(self.commit));
    }

    fn compose(&mut self, text: &str) {
        self.preedit = Some(text.to_owned());
    }

    fn width(&self) -> Width {
        Width::Rest
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let around = Around {
            label: (!self.is_label_hidden).then_some(&self.label),
            is_required: self.is_required,
            hint: self.hint.as_ref(),
            error: self.error.as_ref(),
            is_aside: false,
        };
        let described = around.described(draw);
        let style = draw.style(TextSize::Label, Weight::Regular);
        let font = if self.is_code { draw.theme.typography.as_code(style) } else { style };
        let line = font.size * leading::NORMAL;
        let text = draw.host.text_box(&TextBox {
            key: &self.key,
            label: &draw.say(&self.label),
            content: &self.value,
            preedit: self.preedit.as_deref(),
            placeholder: &self.placeholder.as_ref().map(|words| draw.say(words)).unwrap_or_default(),
            described: described.as_deref(),
            active: None,
            is_selected: draw.selected == Some(&*self.key),
            is_editable: self.is_enabled && !self.is_read_only,
            is_enabled: self.is_enabled,
            is_invalid: self.error.is_some(),
            is_required: self.is_required,
            is_multiline: true,
            submit: None,
            commit: self.commit,
            font: font.lh(line),
            ink: if self.is_enabled { palette.text_primary } else { palette.text_disabled },
            padding: [8.0, 10.0, 8.0, 10.0],
            least: (line * f32::from(self.rows) + 16.0).max(72.0),
        });
        let frame = Frame::new(palette, self.is_enabled, self.error.is_some());
        let count = self.most.map(|most| {
            let count = format!("{} / {most}", self.value.chars().count());
            let count = draw.line(count, TextSize::Micro, Weight::Regular, palette.text_muted);
            row().w_full().justify_end().child(count.font_features([(*b"tnum", 1)]))
        });
        let field = frame.drawn(draw.theme, &self.key, vec![text.grow(1.0).shrink()]);
        let field = col().key(format!("{}:field", self.key)).role("none").w_full().gap(6.0).child(field);
        around.drawn(draw, &self.key, field.children(count))
    }
}

/// The field a list or a page is searched with.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct SearchField {
    pub key: NodeKey,
    pub label: ChoiceLabel,
    pub value: String,
    /// The input method's open composition, after the text.
    pub preedit: Option<String>,
    pub placeholder: Option<ChoiceLabel>,
    pub keys: Option<String>,
    pub width: Option<u16>,
    pub is_pill: bool,
    pub is_in_panel: bool,
    pub clear: Option<UiIntent>,
    pub submit: Option<UiIntent>,
    pub is_enabled: bool,
}

impl SearchField {
    /// `label` is read, and shown while there is no text unless there is a placeholder.
    pub fn new(key: impl Into<NodeKey>, label: impl Into<ChoiceLabel>, value: impl Into<String>) -> SearchField {
        SearchField {
            key: key.into(),
            label: label.into(),
            value: value.into(),
            preedit: None,
            placeholder: None,
            keys: None,
            width: None,
            is_pill: false,
            is_in_panel: false,
            clear: None,
            submit: None,
            is_enabled: true,
        }
    }

    with! {
        /// Shown while there is no text.
        fn placeholder(words: impl Into<OptionalLabel>) => placeholder = words.into().0;
        /// How wide it is; without it, what its neighbours leave.
        fn width(points: u16) => width = Some(points);
        /// The shortcut that brings the keyboard here (`"Mod+K"`), shown while there is no text.
        fn keys(combo: impl Into<String>) => keys = Some(combo.into());
        /// Round at both ends.
        fn pill() => is_pill = true;
        /// At the head of a panel, over the rows it searches: small, and white in an accent line while it is typed in.
        fn in_panel() => is_in_panel = true;
        /// What the button that empties it sends.
        fn clear(intent: impl Into<UiIntent>) => clear = Some(intent.into());
        /// What Return sends.
        fn submit(intent: impl Into<UiIntent>) => submit = Some(intent.into());
        fn enabled(is_enabled: bool) => is_enabled = is_enabled;
    }
}

impl Part for SearchField {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Textbox
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.label)));
        tell(Fact::Words(self.placeholder.as_ref()));
        tell(Fact::Sends(self.clear));
        tell(Fact::Sends(self.submit));
    }

    fn compose(&mut self, text: &str) {
        self.preedit = Some(text.to_owned());
    }

    fn width(&self) -> Width {
        if self.width.is_some() { Width::Own } else { Width::Rest }
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let (size, side) = if self.is_in_panel { (TextSize::Small, 11.0) } else { (TextSize::Label, 8.0) };
        let style = draw.style(size, Weight::Regular);
        let above = draw.inset(32.0, size);
        let text = draw.host.text_box(&TextBox {
            key: &self.key,
            label: &draw.say(&self.label),
            content: &self.value,
            preedit: self.preedit.as_deref(),
            placeholder: &draw.say(self.placeholder.as_ref().unwrap_or(&self.label)),
            described: None,
            active: None,
            is_selected: draw.selected == Some(&*self.key),
            is_editable: self.is_enabled,
            is_enabled: self.is_enabled,
            is_invalid: false,
            is_required: false,
            is_multiline: false,
            submit: self.submit,
            commit: None,
            font: style.lh(style.size * leading::SNUG),
            ink: if self.is_enabled { palette.text_primary } else { palette.text_disabled },
            padding: [above, side, above, side],
            least: 0.0,
        });
        let end = match (&self.clear, &self.keys) {
            (Some(clear), _) if !self.value.is_empty() && self.is_enabled => {
                let button =
                    IconButton::new(clear_key(&self.key), IconName::X, Message::CommonClear).sm().icon_size(12);
                Some(row().pr(4.0).child(button.press(*clear).draw(draw)))
            }
            (_, Some(keys)) if self.value.is_empty() => Some(row().pr(10.0).child(drawn_caps(draw, keys))),
            _ => None,
        };
        if self.is_in_panel {
            // A ring as thick as half of it is a ground of its own that comes and goes with the keyboard.
            let ground = |inset: f32, fill: Swatch| {
                let (at, thick) = (Some(inset), 16.0 - inset);
                let ground = el().pin(at, at, at, at).radius(radius::MD - inset).a11y_hidden();
                ground.focus_ring_for(&*self.key, thick, -thick, draw.theme.of_keyboard(fill)).focus_ring_always()
            };
            let field = row().key(format!("{}:frame", self.key)).role("none").w_full().items_center();
            let field = field.radius(radius::MD).fill(palette.muted_background.color());
            let field = field.child(ground(0.0, palette.panel_background)).child(ground(0.0, palette.accent_border));
            let field = field.child(ground(1.0, palette.panel_background)).child(text.grow(1.0).shrink()).children(end);
            let line = draw.theme.of_keyboard(palette.accent);
            return outlined(field, palette.border_faint).focus_within_ring(1.5, 0.0, line);
        }
        let frame = Frame {
            fill: palette.muted_background,
            hover_fill: self.is_enabled.then_some(palette.inset_background),
            line: None,
            hover_line: None,
            corner: if self.is_pill { radius::FULL } else { radius::MD },
            is_invalid: false,
        };
        let lead = row().pl(10.0).child(icon(IconName::Search, 14.0, palette.text_muted));
        let field =
            frame.drawn(draw.theme, &self.key, [lead, text.grow(1.0).shrink()].into_iter().chain(end).collect());
        match self.width {
            Some(width) => field.w(f32::from(width)),
            None => field,
        }
    }
}

/// A name that is changed where it stands. The page says whether it is being edited: a press (or F2)
/// starts it, Return or leaving it settles it, Escape gives it up.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct InlineEdit {
    pub key: NodeKey,
    pub label: ChoiceLabel,
    pub value: String,
    pub preedit: Option<String>,
    pub is_editing: bool,
    pub size: TextSize,
    pub press: Option<UiIntent>,
    pub commit: Option<UiIntent>,
    pub cancel: Option<UiIntent>,
    pub is_enabled: bool,
}

impl InlineEdit {
    /// `label` is what the name is of, for a reader; `value` is the name, or while it is edited the draft.
    pub fn new(key: impl Into<NodeKey>, label: impl Into<ChoiceLabel>, value: impl Into<String>) -> InlineEdit {
        InlineEdit {
            key: key.into(),
            label: label.into(),
            value: value.into(),
            preedit: None,
            is_editing: false,
            size: TextSize::Label,
            press: None,
            commit: None,
            cancel: None,
            is_enabled: true,
        }
    }

    with! {
        fn editing(is_editing: bool) => is_editing = is_editing;
        fn size(size: TextSize) => size = size;
        /// What a press sends: it is to be edited.
        fn press(intent: impl Into<UiIntent>) => press = Some(intent.into());
        /// What Return and leaving it send: the draft holds.
        fn commit(intent: impl Into<UiIntent>) => commit = Some(intent.into());
        /// What Escape sends: the draft is dropped.
        fn cancel(intent: impl Into<UiIntent>) => cancel = Some(intent.into());
        fn enabled(is_enabled: bool) => is_enabled = is_enabled;
    }
}

impl Part for InlineEdit {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        if self.is_editing { Role::Textbox } else { Role::Button }
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.label)));
        [self.press, self.commit, self.cancel].into_iter().for_each(|intent| tell(Fact::Sends(intent)));
    }

    fn compose(&mut self, text: &str) {
        self.preedit = Some(text.to_owned());
    }

    fn width(&self) -> Width {
        if self.is_editing { Width::Rest } else { Width::Own }
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let above = draw.inset(28.0, self.size);
        let label = draw.say(&self.label);
        if !self.is_editing {
            let name = draw.line(self.value.clone(), self.size, Weight::Regular, palette.text_primary);
            let button = row()
                .key(&*self.key)
                .role(Role::Button.aria())
                .label(format!("{label}:{}", self.value))
                .items_center()
                .mx(-6.0)
                .px(6.0)
                .py(above)
                .radius(radius::XS)
                .max_w_full()
                .shrink()
                .child(name);
            let Some(press) = self.press.filter(|_| self.is_enabled) else { return button };
            let (begin, by_key) = (draw.press(press), draw.press(press));
            return ringed(soft(button), palette)
                .focusable(true)
                .hover_fill(palette.overlay_hover.color())
                .press_on_return()
                .on_press(begin)
                .on_key_handler(rune::KeyHandler::from_erased(move |state, event, tx| {
                    let starts = event.key == rune::Key::Function(2) && event.mods == rune::Mods::NONE;
                    if starts {
                        by_key.call(state, tx);
                    }
                    starts
                }));
        }
        let style = draw.style(self.size, Weight::Regular);
        let text = draw.host.text_box(&TextBox {
            key: &self.key,
            label: &label,
            content: &self.value,
            preedit: self.preedit.as_deref(),
            placeholder: "",
            described: None,
            active: None,
            is_selected: draw.selected == Some(&*self.key),
            is_editable: true,
            is_enabled: true,
            is_invalid: false,
            is_required: false,
            is_multiline: false,
            submit: None,
            commit: self.commit,
            font: style.lh(style.size * leading::SNUG),
            ink: palette.text_primary,
            padding: [above, 6.0, above, 6.0],
            least: 0.0,
        });
        let frame = Frame { corner: radius::XS, ..Frame::new(palette, true, false) };
        let mut field = frame.drawn(draw.theme, &self.key, vec![text.grow(1.0).shrink()]);
        if let Some(cancel) = self.cancel {
            field = field.chain_on_escape_handler(draw.press(cancel));
        }
        let key = self.key.to_string();
        around(&self.key, col().mx(-6.0).child(field.on_mount_any(move |tx| tx.focus(key.clone(), false))))
    }
}
