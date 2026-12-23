//! CodePuppy desktop theme (`DesktopTheme`, E4): the brand palette for both colour modes, the
//! semantic colour tokens every control reads, and a type scale derived from the user's body
//! font size. Values follow the desktop design tokens (`design-system/tokens.css`) one for one,
//! so the native window and the existing desktop show the same colours.

use codepuppy_contracts::entities::RiskClassification;
use codepuppy_contracts::settings::AppearanceSettings;
use rune::{Color, Env, Family};

/// The colour scheme the user picked; `System` follows the operating system.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ThemeChoice {
    #[default]
    System,
    Light,
    Dark,
}

/// The colour mode in effect after resolving a [`ThemeChoice`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ColorMode {
    Light,
    Dark,
}

impl ThemeChoice {
    pub const ALL: [ThemeChoice; 3] = [ThemeChoice::System, ThemeChoice::Light, ThemeChoice::Dark];

    /// The mode in effect: `System` follows `system_dark`, the others ignore it.
    pub const fn resolve(self, system_dark: bool) -> ColorMode {
        match self {
            Self::System if system_dark => ColorMode::Dark,
            Self::System | Self::Light => ColorMode::Light,
            Self::Dark => ColorMode::Dark,
        }
    }

    /// The explicit mode opposite to the one in effect, as a "toggle theme" command picks it.
    pub const fn toggled(self, system_dark: bool) -> ThemeChoice {
        match self.resolve(system_dark) {
            ColorMode::Light => ThemeChoice::Dark,
            ColorMode::Dark => ThemeChoice::Light,
        }
    }
}

/// One colour token: packed sRGB `0xRRGGBBAA` with straight alpha.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Swatch(u32);

impl Swatch {
    /// An opaque colour from packed `0xRRGGBB`.
    pub const fn opaque(rgb: u32) -> Self {
        Self((rgb << 8) | 0xff)
    }

    /// A colour from packed `0xRRGGBBAA`.
    pub const fn rgba(rgba: u32) -> Self {
        Self(rgba)
    }

    /// Packed `0xRRGGBBAA`.
    pub const fn packed(self) -> u32 {
        self.0
    }

    /// Straight alpha, `0..=255`.
    pub const fn alpha(self) -> u8 {
        self.0.to_be_bytes()[3]
    }

    /// The colour in Rune's linear space.
    pub fn color(self) -> Color {
        Color::srgba(self.0)
    }
}

/// Foreground, tinted surface and text-on-surface colours of one status tone.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ToneColors {
    /// Icon, stroke and solid indicator colour.
    pub foreground: Swatch,
    /// Translucent tint behind a banner or badge of this tone.
    pub surface: Swatch,
    /// Text drawn on [`Self::surface`].
    pub on_surface: Swatch,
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

/// The tone a risk badge (#1314) is drawn in: low is neutral, mid warns, high is dangerous.
pub const fn risk_tone(risk: RiskClassification) -> Tone {
    match risk {
        RiskClassification::Low => Tone::Neutral,
        RiskClassification::Mid => Tone::Warning,
        RiskClassification::High => Tone::Danger,
    }
}

/// Semantic colour tokens of one colour mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Palette {
    /// Window chrome behind every panel (title bar, navigation rail).
    pub window_background: Swatch,
    /// Main work surface.
    pub canvas: Swatch,
    /// Cards and panels raised above the canvas.
    pub panel_background: Swatch,
    /// Hover fills, input wells and unselected pills.
    pub muted_background: Swatch,
    pub border: Swatch,
    pub border_strong: Swatch,
    pub text_primary: Swatch,
    pub text_secondary: Swatch,
    pub text_muted: Swatch,
    pub text_disabled: Swatch,
    /// CodePuppy brand accent for links, selection and focus of brand elements.
    pub accent: Swatch,
    /// Solid fill behind white text (primary buttons, switched-on tracks).
    pub accent_solid: Swatch,
    pub accent_subtle: Swatch,
    pub text_on_accent: Swatch,
    pub focus_ring: Swatch,
    pub info: ToneColors,
    pub success: ToneColors,
    pub warning: ToneColors,
    pub danger: ToneColors,
}

impl Palette {
    /// CodePuppy light palette.
    pub const LIGHT: Palette = Palette {
        window_background: Swatch::opaque(0xefeff1),
        canvas: Swatch::opaque(0xffffff),
        panel_background: Swatch::opaque(0xffffff),
        muted_background: Swatch::opaque(0xf2f2f4),
        border: Swatch::opaque(0xe4e4e7),
        border_strong: Swatch::opaque(0xd4d4d8),
        text_primary: Swatch::opaque(0x18181b),
        text_secondary: Swatch::opaque(0x52525b),
        text_muted: Swatch::opaque(0x63636b),
        text_disabled: Swatch::opaque(0xa1a1aa),
        accent: Swatch::opaque(0x4f46e5),
        accent_solid: Swatch::opaque(0x4f46e5),
        accent_subtle: Swatch::rgba(0x4f46_e51a),
        text_on_accent: Swatch::opaque(0xffffff),
        focus_ring: Swatch::opaque(0x71717a),
        info: ToneColors {
            foreground: Swatch::opaque(0x2563eb),
            surface: Swatch::rgba(0x2563_eb14),
            on_surface: Swatch::opaque(0x1d4ed8),
        },
        success: ToneColors {
            foreground: Swatch::opaque(0x16a34a),
            surface: Swatch::rgba(0x16a3_4a1a),
            on_surface: Swatch::opaque(0x166534),
        },
        warning: ToneColors {
            foreground: Swatch::opaque(0xd97706),
            surface: Swatch::rgba(0xd977_061c),
            on_surface: Swatch::opaque(0x92400e),
        },
        danger: ToneColors {
            foreground: Swatch::opaque(0xdc2626),
            surface: Swatch::rgba(0xdc26_2614),
            on_surface: Swatch::opaque(0xb91c1c),
        },
    };

    /// CodePuppy dark palette: layers get lighter as they rise.
    pub const DARK: Palette = Palette {
        window_background: Swatch::opaque(0x0b0b0d),
        canvas: Swatch::opaque(0x18181b),
        panel_background: Swatch::opaque(0x1f1f23),
        muted_background: Swatch::opaque(0x232327),
        border: Swatch::opaque(0x303036),
        border_strong: Swatch::opaque(0x42424a),
        text_primary: Swatch::opaque(0xf4f4f5),
        text_secondary: Swatch::opaque(0xb4b4bc),
        text_muted: Swatch::opaque(0xa0a0a9),
        text_disabled: Swatch::opaque(0x55555e),
        accent: Swatch::opaque(0x818cf8),
        accent_solid: Swatch::opaque(0x4f46e5),
        accent_subtle: Swatch::rgba(0x818c_f824),
        text_on_accent: Swatch::opaque(0xffffff),
        focus_ring: Swatch::opaque(0xa1a1aa),
        info: ToneColors {
            foreground: Swatch::opaque(0x60a5fa),
            surface: Swatch::rgba(0x60a5_fa21),
            on_surface: Swatch::opaque(0x93c5fd),
        },
        success: ToneColors {
            foreground: Swatch::opaque(0x4ade80),
            surface: Swatch::rgba(0x4ade_8021),
            on_surface: Swatch::opaque(0x4ade80),
        },
        warning: ToneColors {
            foreground: Swatch::opaque(0xfbbf24),
            surface: Swatch::rgba(0xfbbf_2421),
            on_surface: Swatch::opaque(0xfbbf24),
        },
        danger: ToneColors {
            foreground: Swatch::opaque(0xf87171),
            surface: Swatch::rgba(0xf871_7121),
            on_surface: Swatch::opaque(0xfca5a5),
        },
    };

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

/// Smallest and largest accepted body font size, in points.
pub const FONT_SIZE_RANGE: std::ops::RangeInclusive<u32> = 8..=72;
/// Body font size of the default settings.
pub const DEFAULT_FONT_SIZE: u32 = 14;

/// Type scale in points, every step proportional to the body size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Typography {
    /// The body size the scale was built for, clamped to [`FONT_SIZE_RANGE`].
    pub body_font_size: u32,
    pub caption: f32,
    pub label: f32,
    pub body: f32,
    pub title: f32,
    pub heading: f32,
    pub display: f32,
    pub regular_weight: f32,
    pub strong_weight: f32,
    /// The interface font.
    pub sans: Family,
    /// The font of code and diffs.
    pub mono: Family,
    /// The font of terminal output.
    pub terminal: Family,
}

/// The fixed-width font the user named, before the system's own for what it lacks or when it is not
/// installed: code in the interface font would lose its columns. No name is the system's own.
fn fixed_width(name: &str) -> Family {
    let name = name.trim();
    if name.is_empty() {
        Family::Mono
    } else {
        Family::try_intern(&format!("{name}, ui-monospace")).unwrap_or(Family::Mono)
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
            caption: step(12.0),
            label: step(13.0),
            body: step(14.0),
            title: step(16.0),
            heading: step(20.0),
            display: step(24.0),
            regular_weight: 400.0,
            strong_weight: 600.0,
            sans: Family::Sans,
            mono: Family::Mono,
            terminal: Family::Mono,
        }
    }

    pub const fn regular(&self, size: f32) -> rune::TextStyle {
        rune::TextStyle::new(size, self.regular_weight).family(self.sans)
    }

    pub const fn strong(&self, size: f32) -> rune::TextStyle {
        rune::TextStyle::new(size, self.strong_weight).family(self.sans)
    }

    /// Code and diffs.
    pub const fn code(&self, size: f32) -> rune::TextStyle {
        rune::TextStyle::new(size, self.regular_weight).family(self.mono)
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
    pub typography: Typography,
    pub tokens: crate::DesignTokens,
}

impl DesktopTheme {
    /// Resolves the user's choice against the system appearance and body font size.
    pub fn resolve(choice: ThemeChoice, system_dark: bool, font_size: u32) -> DesktopTheme {
        let mode = choice.resolve(system_dark);
        let typography = Typography::for_font_size(font_size);
        DesktopTheme {
            choice,
            mode,
            palette: Palette::for_mode(mode),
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
        self.typography.sans = Family::try_intern(&fonts.sans).unwrap_or_default();
        self.typography.mono = fixed_width(&fonts.mono);
        self.typography.terminal = fixed_width(&fonts.terminal);
        self
    }

    /// Spacing in points for `steps` of the base spacing unit.
    pub fn space(&self, steps: u32) -> f32 {
        (self.tokens.spacing_unit.saturating_mul(steps)) as f32
    }

    pub fn radius(&self) -> f32 {
        self.tokens.corner_radius as f32
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn system_choice_follows_the_system_and_explicit_choices_do_not() {
        assert_eq!(ThemeChoice::System.resolve(true), ColorMode::Dark);
        assert_eq!(ThemeChoice::System.resolve(false), ColorMode::Light);
        assert_eq!(ThemeChoice::Light.resolve(true), ColorMode::Light);
        assert_eq!(ThemeChoice::Dark.resolve(false), ColorMode::Dark);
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

    #[test]
    fn the_fonts_of_the_settings_are_the_fonts_of_every_text_style() {
        let fonts = |sans: &str, mono: &str, terminal: &str| {
            let [sans, mono, terminal] = [sans, mono, terminal].map(str::to_owned);
            AppearanceSettings { font_size: 18, sans, mono, terminal }
        };
        let families = |theme: DesktopTheme| {
            let scale = theme.typography;
            [scale.regular(scale.body), scale.strong(scale.title), scale.code(scale.body), scale.terminal(scale.label)]
                .map(|style| style.family)
        };
        let plain = DesktopTheme::resolve(ThemeChoice::Dark, false, 18);
        let defaults = [Family::Sans, Family::Sans, Family::Mono, Family::Mono];
        assert_eq!(families(plain), defaults);
        assert_eq!(plain.with_fonts(&fonts("", "  ", "")), plain, "no name is the default font");

        let chosen = plain.with_fonts(&fonts("苹方-简", " Iosevka ", "Menlo"));
        let named = Family::Named;
        assert_eq!(
            families(chosen),
            [named("苹方-简"), named("苹方-简"), named("Iosevka, ui-monospace"), named("Menlo, ui-monospace")]
        );
        let size = chosen.typography.code(chosen.typography.body).size;
        assert_eq!((size, chosen.palette), (18.0, plain.palette), "only the fonts change");
        assert_eq!(families(chosen.with_fonts(&fonts("", "", ""))), defaults, "and they go back");
        // More text than any font name has is refused by Rune and leaves the default.
        assert_eq!(families(plain.with_fonts(&fonts(&"x".repeat(1 << 20), "", ""))), defaults);
    }
}
