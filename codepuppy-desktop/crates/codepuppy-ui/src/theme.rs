//! CodePuppy desktop theme (`DesktopTheme`, E4): which of the two looks a window has, the colours
//! and shadows of that look and a type scale derived from the user's body font size. The values are
//! the design tokens in [`crate::tokens`].

use codepuppy_contracts::entities::RiskClassification;
use codepuppy_contracts::settings::AppearanceSettings;
use rune::{Cursor, Cx, Env, Family, HelpLook, Side};

pub use crate::tokens::{Palette, Shadows, Swatch, ToneColors};
use crate::tokens::{focus, leading, motion, radius, weight};

/// The colour scheme of the settings, or of one window that was switched.
pub use codepuppy_contracts::settings::ColorScheme as ThemeChoice;

/// The colour mode in effect after resolving a [`ThemeChoice`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ColorMode {
    Light,
    Dark,
}

/// Status tone of a banner, badge or indicator.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tone {
    Neutral,
    Info,
    Success,
    Warning,
    Danger,
}

impl Tone {
    pub const ALL: [Tone; 5] = [Tone::Neutral, Tone::Info, Tone::Success, Tone::Warning, Tone::Danger];
}

/// The tone a risk badge (#1314) is drawn in: low is green, mid warns, high is dangerous.
pub const fn risk_tone(risk: RiskClassification) -> Tone {
    match risk {
        RiskClassification::Low => Tone::Success,
        RiskClassification::Mid => Tone::Warning,
        RiskClassification::High => Tone::Danger,
    }
}

impl Palette {
    /// The palette of `mode`.
    pub const fn for_mode(mode: ColorMode) -> &'static Palette {
        match mode {
            ColorMode::Light => &Self::LIGHT,
            ColorMode::Dark => &Self::DARK,
        }
    }

    /// Colours of `tone`. `Neutral` uses the panel surface and secondary text.
    pub const fn tone(&self, tone: Tone) -> ToneColors {
        match tone {
            Tone::Neutral => ToneColors {
                foreground: self.text_secondary,
                surface: self.muted_background,
                on_surface: self.text_primary,
            },
            Tone::Info => self.info,
            Tone::Success => self.success,
            Tone::Warning => self.warning,
            Tone::Danger => self.danger,
        }
    }
}

impl Shadows {
    /// The shadows of `mode`.
    pub const fn for_mode(mode: ColorMode) -> &'static Shadows {
        match mode {
            ColorMode::Light => &Self::LIGHT,
            ColorMode::Dark => &Self::DARK,
        }
    }
}

/// Smallest and largest accepted body font size, in points.
pub const FONT_SIZE_RANGE: std::ops::RangeInclusive<u32> = 8..=72;
/// Body font size of the default settings.
pub const DEFAULT_FONT_SIZE: u32 = 14;

/// Type scale in points, every step proportional to the body size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Typography {
    /// The body size the scale was built for, clamped to [`FONT_SIZE_RANGE`].
    pub body_font_size: u32,
    /// Key caps and small badges (`text-2xs`).
    pub micro: f32,
    /// Labels, heads of tables, what is said about a thing (`text-xs`).
    pub caption: f32,
    /// Text of the second rank (`text-sm`).
    pub small: f32,
    /// Names of rows and controls (`text-base`).
    pub label: f32,
    /// Text fields and the text of a chat (`text-md`).
    pub body: f32,
    /// Titles of cards and dialogs (`text-lg`).
    pub title: f32,
    /// Titles of sections (`text-xl`).
    pub heading: f32,
    /// Titles of pages (`text-2xl`).
    pub display: f32,
    /// The question of the first page (`text-3xl`).
    pub hero: f32,
    pub regular_weight: f32,
    pub medium_weight: f32,
    pub strong_weight: f32,
    /// The interface font (`font-sans`).
    pub sans: Family,
    /// The font of code and diffs (`font-mono`).
    pub mono: Family,
    /// The font of terminal output.
    pub terminal: Family,
}

/// The interface font of the design (`font-sans`) as it is found on macOS: the system's own, and PingFang
/// for Chinese. Unnamed, Chinese would be set in a narrower one the system falls back to.
const SANS: Family = Family::Named("System Font, PingFang SC");

/// The font of code of the design (`font-mono`). SF Mono by its name is only one the user installed, so on
/// most Macs this is Menlo. Under a name, and not as [`Family::Mono`], wide letters keep their own width
/// instead of that of two columns.
const MONO: Family = Family::Named("SF Mono, JetBrains Mono, Menlo, ui-monospace, PingFang SC");

/// PingFang brings a table of wider spacing. macOS leaves it alone, Rune would follow it.
pub(crate) const PINGFANG: [&str; 2] = ["PingFang SC", "'trak' 0"];

/// The font the user named, before `design` for what it lacks or when it is not installed. No name is
/// `design`.
fn chosen(name: &str, design: Family) -> Family {
    match (name.trim(), design) {
        ("", _) => design,
        (name, Family::Named(rest)) => Family::try_intern(&format!("{name}, {rest}")).unwrap_or(design),
        (name, _) => Family::try_intern(&format!("{name}, ui-monospace")).unwrap_or(design),
    }
}

impl Typography {
    /// The scale for a user-chosen body size, in the default fonts; out-of-range values are clamped.
    pub fn for_font_size(font_size: u32) -> Typography {
        let body_font_size = font_size.clamp(*FONT_SIZE_RANGE.start(), *FONT_SIZE_RANGE.end());
        let step = |design: f32| -> f32 {
            // Design sizes are authored for a 14 pt body; scale and round to a half point.
            let scaled = design * body_font_size as f32 / DEFAULT_FONT_SIZE as f32;
            (scaled * 2.0).round() / 2.0
        };
        Typography {
            body_font_size,
            micro: step(11.0),
            caption: step(12.0),
            small: step(12.5),
            label: step(13.0),
            body: step(14.0),
            title: step(16.0),
            heading: step(20.0),
            display: step(24.0),
            hero: step(30.0),
            regular_weight: weight::NORMAL,
            medium_weight: weight::MEDIUM,
            strong_weight: weight::SEMIBOLD,
            sans: SANS,
            mono: MONO,
            terminal: Family::Mono,
        }
    }

    pub const fn regular(&self, size: f32) -> rune::TextStyle {
        rune::TextStyle::new(size, self.regular_weight).family(self.sans)
    }

    pub const fn medium(&self, size: f32) -> rune::TextStyle {
        rune::TextStyle::new(size, self.medium_weight).family(self.sans)
    }

    pub const fn strong(&self, size: f32) -> rune::TextStyle {
        rune::TextStyle::new(size, self.strong_weight).family(self.sans)
    }

    /// Code and diffs.
    pub const fn code(&self, size: f32) -> rune::TextStyle {
        self.as_code(rune::TextStyle::new(size, self.regular_weight))
    }

    /// `style` in the font of code. Every letter is drawn by itself: Menlo has one for `fi`.
    pub const fn as_code(&self, style: rune::TextStyle) -> rune::TextStyle {
        style.family(self.mono).features("'liga' 0")
    }

    /// Terminal output.
    pub const fn terminal(&self, size: f32) -> rune::TextStyle {
        rune::TextStyle::new(size, self.regular_weight).family(self.terminal)
    }
}

/// The resolved theme a window renders with.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DesktopTheme {
    pub choice: ThemeChoice,
    pub mode: ColorMode,
    pub palette: &'static Palette,
    pub shadows: &'static Shadows,
    pub typography: Typography,
    pub tokens: crate::DesignTokens,
}

impl DesktopTheme {
    /// Resolves the user's choice against the system appearance and body font size.
    pub fn resolve(choice: ThemeChoice, system_dark: bool, font_size: u32) -> DesktopTheme {
        let mode = if choice.is_dark(system_dark) { ColorMode::Dark } else { ColorMode::Light };
        let typography = Typography::for_font_size(font_size);
        DesktopTheme {
            choice,
            mode,
            palette: Palette::for_mode(mode),
            shadows: Shadows::for_mode(mode),
            typography,
            tokens: crate::DesignTokens::for_font_size(typography.body_font_size),
        }
    }

    /// [`Self::resolve`] with the appearance Rune reports for the window.
    pub fn for_env(choice: ThemeChoice, env: Env, font_size: u32) -> DesktopTheme {
        Self::resolve(choice, env.system_dark, font_size)
    }

    /// This theme in the fonts the user chose. A font without a name is the default one, and so is one
    /// that is not installed.
    pub fn with_fonts(mut self, fonts: &AppearanceSettings) -> DesktopTheme {
        self.typography.sans = chosen(&fonts.sans, SANS);
        self.typography.mono = chosen(&fonts.mono, MONO);
        self.typography.terminal = chosen(&fonts.terminal, Family::Mono);
        self
    }

    /// Spacing in points for `steps` of the base spacing unit.
    pub fn space(&self, steps: u32) -> f32 {
        (self.tokens.spacing_unit.saturating_mul(steps)) as f32
    }

    pub fn radius(&self) -> f32 {
        self.tokens.corner_radius as f32
    }

    /// Gives the window what the components leave to it: the colour of words without one, the ring of the
    /// keyboard, the pointer over what can be pressed, and the look of tooltips. Every run of a window's
    /// view calls it.
    pub fn dress<S>(&self, cx: &mut Cx<S>) {
        let palette = self.palette;
        cx.foreground(palette.text_primary.color());
        cx.focus_ring(focus::WIDTH, focus::GAP, palette.focus_ring.color());
        cx.press_cursor(Cursor::Pointer);
        cx.press_on_return();
        cx.focus_into_popovers();
        let words = self.typography.regular(self.typography.caption);
        let key = self.typography.medium(self.typography.micro);
        let ink = palette.tooltip_text.color();
        let fade = f64::from(motion::FAST);
        cx.help_look(
            HelpLook::system(self.mode == ColorMode::Dark)
                .fill(palette.tooltip_background.color())
                .ink(ink)
                .ring(0.0, ink)
                .radius(radius::SM)
                .padding(8.0, 5.0)
                .font(words.lh(words.size * leading::SNUG))
                .max_width(Some(260.0))
                .gap(6.0)
                .delay(0.4)
                .skip_delay(0.3)
                .on_focus(true)
                .fade(fade, fade, 1.0)
                .shadows(self.shadows.md.iter().rev().map(|layer| layer.shadow()))
                .side(Side::Top)
                .keycaps(palette.tooltip_key.color(), ink, key, false)
                .keycap_shape(key.size * 20.0 / 11.0, 5.0, radius::XS, 3.0, 8.0),
        );
    }
}

/// What every window of the application is opened with: its letters are as thin as those of the released
/// client, which turns the font smoothing of macOS off, Chinese is as wide as macOS sets it, and Tab stops at
/// every control and not at text fields alone, whatever the system's keyboard navigation says.
pub fn dress_app<S: 'static>(app: rune::App<S>) -> rune::App<S> {
    let [family, features] = PINGFANG;
    app.font_smoothing(rune::FontSmoothing::Off).tab_visits_controls(true).family_features(family, features)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use rune::Color;

    use super::*;

    #[test]
    fn system_choice_follows_the_system_and_explicit_choices_do_not() {
        assert_eq!(DesktopTheme::resolve(ThemeChoice::System, true, 14).mode, ColorMode::Dark);
        assert_eq!(DesktopTheme::resolve(ThemeChoice::System, false, 14).mode, ColorMode::Light);
        assert_eq!(DesktopTheme::resolve(ThemeChoice::Light, true, 14).mode, ColorMode::Light);
        assert_eq!(DesktopTheme::resolve(ThemeChoice::Dark, false, 14).mode, ColorMode::Dark);
        assert_eq!(ThemeChoice::System.toggled(true), ThemeChoice::Light);
        assert_eq!(ThemeChoice::Light.toggled(true), ThemeChoice::Dark);
    }

    #[test]
    fn palettes_carry_the_brand_tokens_and_differ_by_mode() {
        let light = DesktopTheme::resolve(ThemeChoice::System, false, 14);
        let dark = DesktopTheme::resolve(ThemeChoice::System, true, 14);
        assert_eq!(light.palette.accent, Swatch::opaque(0x4f46e5));
        assert_eq!(dark.palette.accent, Swatch::opaque(0x818cf8));
        assert_ne!(light.palette.canvas, dark.palette.canvas);
        assert_eq!(light.palette.tone(Tone::Danger).foreground, Swatch::opaque(0xdc2626));
        assert_eq!(dark.palette.tone(Tone::Warning).surface.alpha(), 0x21);
        assert_eq!(Swatch::opaque(0xffffff).color(), Color::WHITE);
        // Every tone is legible: its text differs from its tint.
        for palette in [Palette::LIGHT, Palette::DARK] {
            for tone in Tone::ALL {
                let colors = palette.tone(tone);
                assert_ne!(colors.on_surface, colors.surface);
            }
        }
    }

    #[test]
    fn type_scale_follows_the_body_size_and_clamps_it() {
        let base = Typography::for_font_size(14);
        assert_eq!((base.caption, base.body, base.heading), (12.0, 14.0, 20.0));
        let large = Typography::for_font_size(28);
        assert_eq!((large.body, large.heading), (28.0, 40.0));
        assert_eq!(Typography::for_font_size(2).body_font_size, 8);
        assert_eq!(Typography::for_font_size(500).body_font_size, 72);
        let theme = DesktopTheme::resolve(ThemeChoice::Light, true, 18);
        assert_eq!(theme.tokens.body_font_size, 18);
        assert_eq!(theme.space(3), 12.0);
    }

    /// Words in the styles of a page, and how wide the released renderer sets them on a Mac.
    fn set_words() -> [(&'static str, rune::TextStyle, f32); 5] {
        let scale = Typography::for_font_size(14);
        [
            ("https://example.com/auto", scale.regular(scale.body), 164.0),
            // With one letter for `fi` it would be a column shorter.
            ("src/config/pricing.ts", scale.code(scale.small), 158.0),
            // A Chinese letter is as wide as the text is high.
            ("外观", scale.regular(scale.body), 28.0),
            ("外观", scale.strong(28.0), 56.0),
            ("外观", scale.code(12.0), 24.0),
        ]
    }

    #[test]
    fn letters_are_as_wide_as_in_the_released_client() {
        fn page(_: &(), _: &mut Cx<()>) -> rune::El {
            rune::col().items_start().children(set_words().map(|(words, style, _)| rune::text(words).font(style)))
        }
        let size = (400.0, 300.0);
        let app = dress_app(rune::App::new(rune::AppSpec::new("Letters", size, || (), page)));
        let mut rt = app.headless_runtime(size, Env::new(false, 2.0));
        rt.frame(0.0);
        let drawn: Vec<_> = rt.elements().into_iter().filter(|info| info.text.is_some()).collect();
        assert_eq!(drawn.len(), set_words().len());
        for (info, (words, style, wide)) in drawn.iter().zip(set_words()) {
            assert!((info.rect[2] - wide).abs() < 0.3, "{words} at {}: {}, not {wide}", style.size, info.rect[2]);
        }
    }

    #[test]
    fn the_fonts_of_the_settings_are_the_fonts_of_every_text_style() {
        let fonts = |sans: &str, mono: &str, terminal: &str| {
            let [sans, mono, terminal] = [sans, mono, terminal].map(str::to_owned);
            AppearanceSettings { font_size: 18, sans, mono, terminal, color_scheme: ThemeChoice::System }
        };
        let families = |theme: DesktopTheme| {
            let scale = theme.typography;
            [scale.regular(scale.body), scale.strong(scale.title), scale.code(scale.body), scale.terminal(scale.label)]
                .map(|style| style.family)
        };
        let plain = DesktopTheme::resolve(ThemeChoice::Dark, false, 18);
        let defaults = [SANS, SANS, MONO, Family::Mono];
        assert_eq!(families(plain), defaults);
        assert_eq!(plain.with_fonts(&fonts("", "  ", "")), plain, "no name is the default font");

        let chosen = plain.with_fonts(&fonts("苹方-简", " Iosevka ", "Menlo"));
        let named = Family::Named;
        assert_eq!(
            families(chosen),
            [
                named("苹方-简, System Font, PingFang SC"),
                named("苹方-简, System Font, PingFang SC"),
                named("Iosevka, SF Mono, JetBrains Mono, Menlo, ui-monospace, PingFang SC"),
                named("Menlo, ui-monospace")
            ]
        );
        let size = chosen.typography.code(chosen.typography.body).size;
        assert_eq!((size, chosen.palette), (18.0, plain.palette), "only the fonts change");
        assert_eq!(families(chosen.with_fonts(&fonts("", "", ""))), defaults, "and they go back");
        // More text than any font name has is refused by Rune and leaves the default.
        assert_eq!(families(plain.with_fonts(&fonts(&"x".repeat(1 << 20), "", ""))), defaults);
    }
}
