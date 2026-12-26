//! `Kbd`, `KbdCombo` and `ShortcutRecorder`: keys as they are written on the caps of the keyboard.

use rune::{El, KeyPlatform, LoopSpec, el, row};

use super::draw::{Draw, outlined, raised, ringed, soft};
use super::layout::{TextSize, Weight};
use super::{ChoiceLabel, Fact, NodeKey, OptionalLabel, Part, Role, UiIntent, Width};
use crate::i18n::Message;
use crate::theme::Swatch;
use crate::tokens::radius;

/// The modifiers in the order they are written: the names they are given in, their cap on macOS and
/// elsewhere.
const MODIFIERS: [(&[&str], &str, &str); 4] = [
    (&["mod", "cmd", "meta"], "⌘", "Ctrl"),
    (&["ctrl", "control"], "⌃", "Ctrl"),
    (&["alt", "option"], "⌥", "Alt"),
    (&["shift"], "⇧", "Shift"),
];

/// Keys whose cap is not their name.
const NAMED: [(&[&str], &str); 16] = [
    (&["enter", "return"], "↵"),
    (&["escape", "esc"], "Esc"),
    (&["backspace"], "⌫"),
    (&["delete"], "⌦"),
    (&["tab"], "⇥"),
    (&["arrowup", "up"], "↑"),
    (&["arrowdown", "down"], "↓"),
    (&["arrowleft", "left"], "←"),
    (&["arrowright", "right"], "→"),
    (&["space", " "], "Space"),
    (&["comma"], ","),
    (&["plus"], "+"),
    (&["period"], "."),
    (&["slash"], "/"),
    (&["minus"], "-"),
    (&["equal"], "="),
];

/// The caps of a shortcut on this computer: `"Mod+Shift+K"` as the design system writes it, `"cmd+shift+n"`
/// as the command set does, or the label of a menu (`"⌘N"`).
pub(crate) fn caps(combo: &str) -> Vec<String> {
    caps_on(combo, KeyPlatform::current() == KeyPlatform::Mac)
}

fn caps_on(combo: &str, is_mac: bool) -> Vec<String> {
    let symbols = MODIFIERS.map(|(_, symbol, _)| symbol);
    let mut parts: Vec<&str> = Vec::new();
    let mut rest = combo;
    while let Some(symbol) = symbols.iter().find(|symbol| rest.starts_with(**symbol)) {
        parts.push(symbol);
        rest = &rest[symbol.len()..];
    }
    // A plus at the end is the key itself.
    let (names, plus) = match rest.strip_suffix("++") {
        Some(names) => (names, Some("+")),
        None if rest == "+" => ("", Some("+")),
        None => (rest, None),
    };
    parts.extend(names.split('+').filter(|part| !part.is_empty()).chain(plus));

    let modifier = |part: &str| {
        let lower = part.to_ascii_lowercase();
        MODIFIERS.iter().position(|(names, symbol, _)| names.contains(&lower.as_str()) || *symbol == part)
    };
    let mut held: Vec<usize> = parts.iter().filter_map(|part| modifier(part)).collect();
    held.sort_unstable();
    held.dedup();
    let held = held.into_iter().map(|at| if is_mac { MODIFIERS[at].1 } else { MODIFIERS[at].2 }.to_owned());
    held.chain(parts.iter().filter(|part| modifier(part).is_none()).map(|part| cap(part))).collect()
}

fn cap(key: &str) -> String {
    let lower = key.to_ascii_lowercase();
    if let Some((_, cap)) = NAMED.iter().find(|(names, _)| names.contains(&lower.as_str())) {
        return (*cap).to_owned();
    }
    let mut letters = key.chars();
    match letters.next() {
        Some(first) => first.to_uppercase().chain(letters).collect(),
        None => String::new(),
    }
}

/// `combo` as one word, its keys in the order they stand in on their caps: `"⌘⇧S"`.
pub fn shortcut_word(combo: &str) -> String {
    let caps = caps(combo);
    caps.join(if KeyPlatform::current() == KeyPlatform::Mac { "" } else { "+" })
}

/// One cap.
pub(super) fn drawn_cap(draw: &Draw<'_>, cap: String) -> El {
    let palette = draw.palette();
    let ground = row()
        .min_w(20.0)
        .py(draw.inset(20.0, TextSize::Micro))
        .px(5.0)
        .items_center()
        .justify_center()
        .radius(radius::XS)
        .fill(palette.panel_background.color());
    let edge = rune::Shadow { x: 0.0, y: 1.0, blur: 0.0, spread: 0.0, color: palette.border.color(), inset: false };
    let words = draw.line(cap, TextSize::Micro, Weight::Medium, palette.text_secondary);
    outlined(ground.box_shadow(edge), palette.border).child(words)
}

/// The caps of `combo` side by side. A control that says its shortcut itself hides them from readers.
pub(crate) fn drawn_caps(draw: &Draw<'_>, combo: &str) -> El {
    row().items_center().gap(3.0).a11y_hidden().children(caps(combo).into_iter().map(|cap| drawn_cap(draw, cap)))
}

/// The keys of a shortcut, as they are written on the keyboard: `"Mod+Shift+K"`, where `Mod` is ⌘ on macOS
/// and Ctrl elsewhere.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct KeyHints {
    pub key: NodeKey,
    pub combo: String,
}

impl KeyHints {
    pub fn new(key: impl Into<NodeKey>, combo: impl Into<String>) -> KeyHints {
        KeyHints { key: key.into(), combo: combo.into() }
    }
}

impl Part for KeyHints {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Text
    }

    fn width(&self) -> Width {
        Width::Own
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let read = el().key(&*self.key).role(Role::Text.aria()).label(caps(&self.combo).concat());
        read.child(drawn_caps(draw, &self.combo))
    }
}

/// The field a shortcut is recorded in. The page says whether it records, what is held and what the new
/// keys clash with; the keys pressed while it has the keyboard go to the application.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ShortcutField {
    pub key: NodeKey,
    pub label: ChoiceLabel,
    pub combo: Option<String>,
    pub is_recording: bool,
    /// The modifiers that are held while it records.
    pub held: Option<String>,
    /// What stands in the way of the keys that were pressed.
    pub conflict: Option<ChoiceLabel>,
    pub press: Option<UiIntent>,
}

impl ShortcutField {
    /// `combo` is the shortcut now, if there is one.
    pub fn new(key: impl Into<NodeKey>, label: impl Into<ChoiceLabel>, combo: Option<String>) -> ShortcutField {
        let (key, label) = (key.into(), label.into());
        ShortcutField { key, label, combo, is_recording: false, held: None, conflict: None, press: None }
    }

    with! {
        fn recording(is_recording: bool) => is_recording = is_recording;
        /// The modifiers that are held while it records.
        fn held(combo: Option<String>) => held = combo;
        /// What stands in the way of the keys that were pressed.
        fn conflict(words: impl Into<OptionalLabel>) => conflict = words.into().0;
        /// What a press sends: it starts recording.
        fn press(intent: impl Into<UiIntent>) => press = Some(intent.into());
    }
}

impl Part for ShortcutField {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Button
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.label)));
        tell(Fact::Words(self.conflict.as_ref()));
        tell(Fact::Sends(self.press));
    }

    fn width(&self) -> Width {
        Width::Own
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let unset = || draw.word(Message::CommonNotSet).to_owned();
        let now = self.combo.as_deref().map_or_else(unset, |combo| caps(combo).concat());
        let quiet = |words: String| draw.label(words, TextSize::Small, Weight::Regular, palette.text_muted);
        let mut inside: Vec<El> = Vec::new();
        if self.is_recording {
            let dot = el().size(6.0, 6.0).radius(3.0).fill(palette.danger.foreground.color()).a11y_hidden();
            inside.push(dot.looping(LoopSpec::opacity(1.2, 0.0, 0.3, 1.0)));
            inside.push(match (&self.held, &self.conflict) {
                (Some(held), _) => drawn_caps(draw, &format!("{held}+…")),
                (None, Some(conflict)) => quiet(draw.say(conflict)),
                (None, None) => quiet(draw.word(Message::CommonPressKeys).to_owned()),
            });
        } else {
            inside.push(match &self.combo {
                Some(combo) => drawn_caps(draw, combo),
                None => quiet(unset()),
            });
            inside.extend(self.conflict.as_ref().map(|conflict| {
                draw.label(draw.say(conflict), TextSize::Caption, Weight::Regular, palette.warning.on_surface)
            }));
        }
        let field = row()
            .key(&*self.key)
            .role(Role::Button.aria())
            .label(format!("{}:{now}", draw.say(&self.label)))
            .focusable(true)
            .checked(self.is_recording)
            .min_w(132.0)
            .min_h(32.0)
            .pl(8.0)
            .pr(6.0)
            .py(4.0)
            .items_center()
            .gap(6.0)
            .radius(radius::SM)
            .fill(palette.panel_background.color())
            .children(inside);
        let field = match self.press {
            Some(intent) => soft(field).press_on_return().on_press(draw.press(intent)),
            None => field,
        };
        if self.conflict.is_some() {
            return lined(field, palette.warning.foreground, palette.warning.surface);
        }
        if self.is_recording {
            return lined(field, palette.focus_ring, palette.overlay_active);
        }
        let field = outlined(raised(field, draw.theme.shadows.xs), palette.border);
        ringed(field.hover_fill(palette.muted_background.color()), palette)
    }
}

/// `field` with the line and the soft line around it that a field has while it is used or refused.
fn lined(field: El, line: Swatch, around: Swatch) -> El {
    outlined(field.no_focus_ring(), line).outline(3.0, 0.0, around.color())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn the_caps_of_a_shortcut_are_those_of_the_keyboard_it_is_shown_on() {
        let mac = |combo| caps_on(combo, true);
        let other = |combo| caps_on(combo, false);
        assert_eq!(mac("Mod+Shift+K"), ["⌘", "⇧", "K"]);
        assert_eq!(other("Mod+Shift+K"), ["Ctrl", "Shift", "K"]);
        // The order is that of the design system, however it was written.
        assert_eq!(mac("shift+alt+ctrl+mod+k"), ["⌘", "⌃", "⌥", "⇧", "K"]);
        assert_eq!(mac("cmd+comma"), ["⌘", ","]);
        assert_eq!(mac("⌘⇧N"), ["⌘", "⇧", "N"]);
        assert_eq!(mac("Mod++"), ["⌘", "+"]);
        assert_eq!(mac("mod+plus"), ["⌘", "+"]);
        assert_eq!(mac("Mod+Enter"), ["⌘", "↵"]);
        assert_eq!(mac("Escape"), ["Esc"]);
        assert_eq!(mac("F2"), ["F2"]);
        assert_eq!(mac(""), Vec::<String>::new());
    }
}
