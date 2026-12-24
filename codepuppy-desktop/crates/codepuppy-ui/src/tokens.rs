//! The design tokens of the released client, value for value. `packages/ui-mac/src/renderer/
//! design-system/tokens.css` is the authority: a test reads the copy of it in `tests/samples/look`
//! and fails when a value differs or a token is missing here.
//!
//! What differs between the two looks is in [`Palette`] and [`Shadows`]; a theme picks the right one.
//! Everything else is a constant. The sizes of text are those of [`crate::Typography`], which scales
//! them with the size the user chose.

use rune::{Color, Easing, Shadow};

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

impl ToneColors {
    const fn new(foreground: u32, surface: u32, on_surface: u32) -> Self {
        Self {
            foreground: Swatch::rgba(foreground),
            surface: Swatch::rgba(surface),
            on_surface: Swatch::rgba(on_surface),
        }
    }
}

/// One line per token: the field, its name in `tokens.css` without `--a-`, the light value and the
/// dark one.
macro_rules! palette {
    (
        colors { $( $(#[$doc:meta])* $field:ident = $css:literal: $light:literal, $dark:literal; )+ }
        tones { $( $(#[$tone_doc:meta])* $tone:ident = $tone_css:literal:
            [$light_fg:literal, $light_bg:literal, $light_on:literal],
            [$dark_fg:literal, $dark_bg:literal, $dark_on:literal]; )+ }
    ) => {
        /// The colours of one look.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub struct Palette {
            $( $(#[$doc])* #[doc = concat!("(`", $css, "`)")] pub $field: Swatch, )+
            $( $(#[$tone_doc])* #[doc = concat!("(`", $tone_css, "`, `-subtle`, `-on-subtle`)")] pub $tone: ToneColors, )+
        }

        impl Palette {
            /// The light look.
            pub const LIGHT: Palette = Palette {
                $( $field: Swatch::rgba($light), )+
                $( $tone: ToneColors::new($light_fg, $light_bg, $light_on), )+
            };

            /// The dark look: layers get lighter as they rise.
            pub const DARK: Palette = Palette {
                $( $field: Swatch::rgba($dark), )+
                $( $tone: ToneColors::new($dark_fg, $dark_bg, $dark_on), )+
            };

            /// Every colour with its name in `tokens.css`.
            #[cfg(test)]
            fn named(&self) -> Vec<(&'static str, Swatch)> {
                let mut named = vec![$( ($css, self.$field) ),+];
                $( named.extend([
                    ($tone_css, self.$tone.foreground),
                    (concat!($tone_css, "-subtle"), self.$tone.surface),
                    (concat!($tone_css, "-on-subtle"), self.$tone.on_surface),
                ]); )+
                named
            }
        }
    };
}

palette! {
    colors {
        /// Window chrome behind every panel: title bar, mode bar.
        window_background = "bg-chrome": 0xefef_f1ff, 0x0b0b_0dff;
        /// Main work surface.
        canvas = "bg-canvas": 0xffff_ffff, 0x1818_1bff;
        /// Canvas of the settings, trays, heads of tables, feet of dialogs.
        subtle_background = "bg-subtle": 0xf9f9_fbff, 0x1313_16ff;
        /// Hover fills, input wells and unselected pills.
        muted_background = "bg-muted": 0xf2f2_f4ff, 0x2323_27ff;
        /// Tracks and pressed wells.
        inset_background = "bg-inset": 0xe9e9_ecff, 0x2c2c_31ff;
        /// Cards and controls raised above the canvas.
        panel_background = "surface": 0xffff_ffff, 0x1f1f_23ff;
        /// Popups and dialogs.
        raised_background = "surface-raised": 0xffff_ffff, 0x2626_2bff;
        /// What lies between a dialog and the page.
        scrim = "scrim": 0x0909_0b66, 0x0000_0099;

        /// Thin line between rows.
        border_faint = "border-faint": 0xf0f0_f2ff, 0x2626_2aff;
        /// Outline of controls and cards.
        border = "border": 0xe4e4_e7ff, 0x3030_36ff;
        /// Emphasised outline, outline under the pointer.
        border_strong = "border-strong": 0xd4d4_d8ff, 0x4242_4aff;
        divider = "divider": 0x0909_0b0f, 0xffff_ff12;

        text_primary = "text": 0x1818_1bff, 0xf4f4_f5ff;
        text_secondary = "text-secondary": 0x5252_5bff, 0xb4b4_bcff;
        text_muted = "text-tertiary": 0x6363_6bff, 0xa0a0_a9ff;
        text_disabled = "text-disabled": 0xa1a1_aaff, 0x5555_5eff;

        /// The main action, a switch that is on, a chosen mark: ink, not a colour.
        primary = "primary": 0x1818_1bff, 0xf4f4_f5ff;
        primary_hover = "primary-hover": 0x2e2e_33ff, 0xdcdc_e0ff;
        /// Text and marks on [`Self::primary`].
        on_primary = "primary-fg": 0xfafa_faff, 0x1818_1bff;
        focus_ring = "ring": 0x7171_7aff, 0xa1a1_aaff;

        /// Laid over a row under the pointer.
        overlay_hover = "overlay-hover": 0x0909_0b0a, 0xffff_ff0d;
        /// Laid over a row that is pressed.
        overlay_active = "overlay-active": 0x0909_0b12, 0xffff_ff17;
        /// Laid over a row that is chosen.
        overlay_selected = "overlay-selected": 0x0909_0b0f, 0xffff_ff14;

        /// Ground of a dangerous button and of a count, under [`Self::on_solid`].
        danger_solid = "error-solid": 0xdc26_26ff, 0xdc26_26ff;

        /// The four levels of permission, from the safest up.
        permission_read_only = "perm-readonly": 0x1665_34ff, 0x4ade_80ff;
        permission_ask = "perm-ask": 0x5252_5bff, 0xb4b4_bcff;
        permission_allow = "perm-allow": 0x4f46_e5ff, 0x818c_f8ff;
        permission_unsandboxed = "perm-unsandboxed": 0xb91c_1cff, 0xfca5_a5ff;

        /// The six series of a chart.
        chart_1 = "chart-1": 0x3b6f_e0ff, 0x6d95_f5ff;
        chart_2 = "chart-2": 0x0f9f_8fff, 0x2fc2_b0ff;
        chart_3 = "chart-3": 0xe19a_2cff, 0xf2b7_5aff;
        chart_4 = "chart-4": 0xdc64_50ff, 0xf08a_78ff;
        chart_5 = "chart-5": 0x8590_a6ff, 0xa3ad_c2ff;
        chart_6 = "chart-6": 0x5aae_e6ff, 0x86c8_f2ff;
        chart_grid = "chart-grid": 0xeded_f0ff, 0x2a2a_2fff;

        /// What the user wrote in a chat.
        user_bubble = "user-bubble": 0xf2f2_f4ff, 0x2626_2bff;
        user_bubble_text = "user-bubble-text": 0x1818_1bff, 0xf4f4_f5ff;
        user_bubble_link = "user-bubble-link": 0x4f46_e5ff, 0xa5b4_fcff;
        code_background = "code-bg": 0xf9f9_fbff, 0x1414_17ff;
        diff_added = "diff-add": 0x16a3_4a1a, 0x4ade_801f;
        diff_removed = "diff-del": 0xdc26_2614, 0xf871_711f;
        /// Behind a passage that was found or marked.
        mark = "mark": 0xe19a_2c3d, 0xf2b7_5a38;

        syntax_keyword = "syntax-keyword": 0xa334_6cff, 0xf0a3_c8ff;
        syntax_string = "syntax-string": 0x2f7d_3bff, 0x8fd4_9aff;
        syntax_function = "syntax-function": 0x2d63_c8ff, 0x8ab4_f8ff;
        syntax_number = "syntax-number": 0xa360_0aff, 0xf2b7_5aff;

        terminal_background = "term-bg": 0x1111_13ff, 0x0d0d_0fff;
        terminal_text = "term-text": 0xe4e4_e7ff, 0xe4e4_e7ff;
        terminal_prompt = "term-prompt": 0x7dd3_a8ff, 0x7dd3_a8ff;
        terminal_dim = "term-dim": 0x8a8a_94ff, 0x8a8a_94ff;
        terminal_warning = "term-warn": 0xf2c6_6dff, 0xf2c6_6dff;
        terminal_error = "term-err": 0xf08a_78ff, 0xf08a_78ff;
        terminal_info = "term-info": 0x86c8_f2ff, 0x86c8_f2ff;
        terminal_cursor = "term-cursor": 0xe4e4_e7ff, 0xe4e4_e7ff;

        /// Laid over a picture under text or buttons.
        media_scrim = "media-scrim": 0x0f11_159e, 0x0f11_159e;
        text_on_media = "text-on-media": 0xffff_ffff, 0xffff_ffff;
        media_background = "media-bg": 0x0f0f_11ff, 0x0f0f_11ff;
        media_bar = "media-bar": 0x1818_1bff, 0x1818_1bff;
        media_foreground = "media-fg": 0xf4f4_f5ff, 0xf4f4_f5ff;
        media_track = "media-track": 0xffff_ff2e, 0xffff_ff2e;
        media_played = "media-played": 0xfafa_faff, 0xfafa_faff;
        media_thumb = "media-thumb": 0xffff_ffff, 0xffff_ffff;

        /// A document keeps its own look in both themes.
        paper = "paper-bg": 0xffff_ffff, 0xffff_ffff;
        paper_ink = "paper-ink": 0x1818_1bff, 0x1818_1bff;
        paper_ink_2 = "paper-ink-2": 0x5252_5bff, 0x5252_5bff;
        paper_ink_3 = "paper-ink-3": 0x7171_7aff, 0x7171_7aff;
        paper_ink_4 = "paper-ink-4": 0xa1a1_aaff, 0xa1a1_aaff;
        paper_line = "paper-line": 0xe4e4_e7ff, 0xe4e4_e7ff;
        paper_fill = "paper-fill": 0xf4f4_f5ff, 0xf4f4_f5ff;
        paper_fill_2 = "paper-fill-2": 0xd4d4_d8ff, 0xd4d4_d8ff;
        paper_accent = "paper-accent": 0x3b6f_e0ff, 0x3b6f_e0ff;
        paper_alert = "paper-alert": 0xb91c_1cff, 0xb91c_1cff;

        /// Text and marks on a solid tone.
        on_solid = "on-solid": 0xffff_ffff, 0xffff_ffff;
        switch_thumb = "switch-thumb": 0xffff_ffff, 0xa1a1_aaff;
        tooltip_background = "tooltip-bg": 0x1818_1bff, 0xe4e4_e7ff;
        tooltip_text = "tooltip-fg": 0xfafa_faff, 0x1818_1bff;
        tooltip_key = "tooltip-kbd-bg": 0xffff_ff24, 0x0000_001a;
        traffic_close = "traffic-close": 0xff5f_57ff, 0xff5f_57ff;
        traffic_minimise = "traffic-min": 0xfebc_2eff, 0xfebc_2eff;
        traffic_maximise = "traffic-max": 0x28c8_40ff, 0x28c8_40ff;
        traffic_edge = "traffic-edge": 0x0000_001f, 0x0000_001f;
        /// The two ends of the ground behind an avatar's initials.
        avatar_from = "avatar-from": 0x5b64_74ff, 0x5b64_74ff;
        avatar_to = "avatar-to": 0x2f35_40ff, 0x2f35_40ff;

        // The colours only the pages of the previous look still use.
        hairline = "hairline": 0xeded_f0ff, 0x2323_27ff;
        monogram_background = "monogram-bg": 0xefef_f1ff, 0x2626_2aff;
        accent = "accent": 0x4f46_e5ff, 0x818c_f8ff;
        accent_hover = "accent-hover": 0x4338_caff, 0x6366_f1ff;
        accent_active = "accent-active": 0x3730_a3ff, 0x4f46_e5ff;
        /// Solid fill behind [`Self::text_on_accent`].
        accent_solid = "accent-solid": 0x4f46_e5ff, 0x4f46_e5ff;
        accent_solid_hover = "accent-solid-hover": 0x4338_caff, 0x5b54_eaff;
        accent_solid_active = "accent-solid-active": 0x3730_a3ff, 0x4338_caff;
        text_on_accent = "text-on-accent": 0xffff_ffff, 0xffff_ffff;
        accent_subtle = "accent-subtle": 0x4f46_e51a, 0x818c_f824;
        accent_border = "accent-border": 0x4f46_e559, 0x818c_f861;
        accent_ring = "accent-ring": 0x4f46_e573, 0x818c_f873;
        send = "send": 0x6366_f1ff, 0x6366_f1ff;
        send_hover = "send-hover": 0x4f46_e5ff, 0x4f46_e5ff;
        purple = "purple": 0x7c3a_edff, 0xa78b_faff;
        purple_subtle = "purple-subtle": 0x7c3a_ed1f, 0xa78b_fa29;
        orange = "orange": 0xea73_17ff, 0xfb92_3cff;
        orange_subtle = "orange-subtle": 0xea73_1721, 0xfb92_3c29;
        tool_read = "tool-read": 0x0891_b2ff, 0x0891_b2ff;
        tool_list = "tool-list": 0x0891_b2ff, 0x0891_b2ff;
        tool_write = "tool-write": 0x2563_ebff, 0x2563_ebff;
        tool_task = "tool-task": 0xd977_06ff, 0xd977_06ff;
    }
    tones {
        info = "info":
            [0x2563_ebff, 0x2563_eb14, 0x1d4e_d8ff], [0x60a5_faff, 0x60a5_fa21, 0x93c5_fdff];
        success = "success":
            [0x16a3_4aff, 0x16a3_4a1a, 0x1665_34ff], [0x4ade_80ff, 0x4ade_8021, 0x4ade_80ff];
        warning = "warning":
            [0xd977_06ff, 0xd977_061c, 0x9240_0eff], [0xfbbf_24ff, 0xfbbf_2421, 0xfbbf_24ff];
        danger = "error":
            [0xdc26_26ff, 0xdc26_2614, 0xb91c_1cff], [0xf871_71ff, 0xf871_7121, 0xfca5_a5ff];
    }
}

impl Palette {
    /// The six series of a chart, in their order.
    pub const fn chart(&self) -> [Swatch; 6] {
        [self.chart_1, self.chart_2, self.chart_3, self.chart_4, self.chart_5, self.chart_6]
    }
}

/// One layer of a shadow, in points; `blur` is the blur radius of CSS.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShadowLayer {
    pub x: f32,
    pub y: f32,
    pub blur: f32,
    pub spread: f32,
    pub color: Swatch,
    pub inset: bool,
}

impl ShadowLayer {
    const fn new(x: f32, y: f32, blur: f32, spread: f32, color: u32) -> Self {
        Self { x, y, blur, spread, color: Swatch::rgba(color), inset: false }
    }

    const fn inside(self) -> Self {
        Self { inset: true, ..self }
    }

    /// The layer as Rune draws it.
    pub fn shadow(self) -> Shadow {
        let Self { x, y, blur, spread, color, inset } = self;
        Shadow { x, y, blur, spread, color: color.color(), inset }
    }
}

/// The shadows of one look: spread narrow, without a colour of their own. The first layer is the
/// uppermost, as in CSS.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shadows {
    /// Under a control: a button, a chosen segment.
    pub xs: &'static [ShadowLayer],
    pub sm: &'static [ShadowLayer],
    /// Under a card that floats: an approval, a tooltip.
    pub md: &'static [ShadowLayer],
    /// Under popups and dialogs.
    pub overlay: &'static [ShadowLayer],
    pub lg: &'static [ShadowLayer],
    /// The light along the upper edge of a raised surface.
    pub edge_light: &'static [ShadowLayer],
    /// Under the knob of a switch.
    pub thumb: &'static [ShadowLayer],
    /// Around a page of a document.
    pub paper: &'static [ShadowLayer],
}

const THUMB: &[ShadowLayer] = &[ShadowLayer::new(0.0, 1.0, 2.0, 0.0, 0x0000_0040)];
const PAPER: &[ShadowLayer] =
    &[ShadowLayer::new(0.0, 1.0, 3.0, 0.0, 0x0000_0024), ShadowLayer::new(0.0, 0.0, 0.0, 1.0, 0x0000_000a)];

impl Shadows {
    pub const LIGHT: Shadows = Shadows {
        xs: &[ShadowLayer::new(0.0, 1.0, 2.0, 0.0, 0x0909_0b0d)],
        sm: &[ShadowLayer::new(0.0, 1.0, 3.0, 0.0, 0x0909_0b12), ShadowLayer::new(0.0, 1.0, 2.0, 0.0, 0x0909_0b0a)],
        md: &[ShadowLayer::new(0.0, 6.0, 16.0, -4.0, 0x0909_0b1a), ShadowLayer::new(0.0, 2.0, 4.0, 0.0, 0x0909_0b0a)],
        overlay: &[
            ShadowLayer::new(0.0, 16.0, 48.0, -8.0, 0x0909_0b2e),
            ShadowLayer::new(0.0, 4.0, 12.0, 0.0, 0x0909_0b0f),
        ],
        lg: &[ShadowLayer::new(0.0, 12.0, 32.0, 0.0, 0x0f11_151f), ShadowLayer::new(0.0, 4.0, 8.0, 0.0, 0x0f11_150f)],
        edge_light: &[ShadowLayer::new(0.0, 1.0, 0.0, 0.0, 0xffff_ff99).inside()],
        thumb: THUMB,
        paper: PAPER,
    };

    pub const DARK: Shadows = Shadows {
        xs: &[ShadowLayer::new(0.0, 1.0, 2.0, 0.0, 0x0000_0080)],
        sm: &[ShadowLayer::new(0.0, 1.0, 3.0, 0.0, 0x0000_008c), ShadowLayer::new(0.0, 1.0, 2.0, 0.0, 0x0000_0066)],
        md: &[ShadowLayer::new(0.0, 8.0, 20.0, -4.0, 0x0000_0099), ShadowLayer::new(0.0, 2.0, 4.0, 0.0, 0x0000_0066)],
        overlay: &[
            ShadowLayer::new(0.0, 20.0, 56.0, -8.0, 0x0000_00bf),
            ShadowLayer::new(0.0, 0.0, 0.0, 1.0, 0xffff_ff0f),
        ],
        lg: &[ShadowLayer::new(0.0, 12.0, 32.0, 0.0, 0x0000_0099), ShadowLayer::new(0.0, 4.0, 8.0, 0.0, 0x0000_0066)],
        edge_light: &[ShadowLayer::new(0.0, 1.0, 0.0, 0.0, 0xffff_ff0d).inside()],
        thumb: THUMB,
        paper: PAPER,
    };
}

/// Distances, in points: only these.
pub mod space {
    pub const S1: f32 = 4.0;
    pub const S2: f32 = 8.0;
    pub const S3: f32 = 12.0;
    pub const S4: f32 = 16.0;
    pub const S5: f32 = 20.0;
    pub const S6: f32 = 24.0;
    pub const S8: f32 = 32.0;
    pub const S10: f32 = 40.0;
    pub const S12: f32 = 48.0;
    pub const S16: f32 = 64.0;
}

/// Radii of corners, in points: controls 6, cards, the work surface and popups 12.
pub mod radius {
    pub const XS: f32 = 4.0;
    pub const SM: f32 = 6.0;
    pub const MD: f32 = 8.0;
    pub const LG: f32 = 12.0;
    pub const XL: f32 = 16.0;
    pub const X2L: f32 = 18.0;
    pub const FULL: f32 = 9999.0;
}

/// Heights of a line, as a multiple of the size of its text.
pub mod leading {
    pub const TIGHT: f32 = 1.25;
    pub const SNUG: f32 = 1.4;
    pub const NORMAL: f32 = 1.55;
}

pub mod weight {
    pub const NORMAL: f32 = 400.0;
    pub const MEDIUM: f32 = 500.0;
    pub const SEMIBOLD: f32 = 600.0;
    /// Only the pages of the previous look use it.
    pub const BOLD: f32 = 680.0;
}

/// Space between letters, as a multiple of the size of the text.
pub mod tracking {
    pub const TIGHT: f32 = -0.014;
    pub const WIDE: f32 = 0.04;
}

/// The ring around what the keyboard is on: [`focus::WIDTH`] in the colour of the ring, apart from the
/// control by [`focus::GAP`] of the canvas.
pub mod focus {
    pub const WIDTH: f32 = 2.0;
    pub const GAP: f32 = 2.0;
    /// The ring the pages of the previous look draw in the accent, without a gap.
    pub const ACCENT_WIDTH: f32 = 1.5;
}

/// Durations in seconds, and curves. Reduced motion is Rune's to honour: it runs none of them then.
pub mod motion {
    use super::Easing;

    pub const FAST: f32 = 0.12;
    pub const BASE: f32 = 0.18;
    pub const SLOW: f32 = 0.28;
    pub const EASE: Easing = Easing::cubic(0.2, 0.8, 0.2, 1.0);
    pub const EASE_OUT: Easing = Easing::cubic(0.22, 1.0, 0.36, 1.0);
    pub const EASE_IN_OUT: Easing = Easing::cubic(0.65, 0.0, 0.35, 1.0);
    pub const EASE_SPRING: Easing = Easing::cubic(0.34, 1.56, 0.64, 1.0);
}

/// Measures of the window's frame, in points.
pub mod frame {
    /// The narrow bar with the modes.
    pub const MODE_BAR_WIDTH: f32 = 48.0;
    pub const MODE_BUTTON_SIZE: f32 = 44.0;
    pub const MODE_ICON_STROKE: f32 = 1.75;
    pub const TOP_BAR_HEIGHT: f32 = 44.0;
    /// Between the frame and the work surface.
    pub const GAP: f32 = 4.0;
    pub const SURFACE_RADIUS: f32 = 12.0;
    pub const WINDOW_RADIUS: f32 = 16.0;
    pub const SIDEBAR_WIDTH: f32 = 248.0;
    pub const RIGHT_RAIL_WIDTH: f32 = 440.0;
    /// Above the question of the first page.
    pub const HOME_TOP: f32 = 40.0;
}

/// Which layer lies above which.
pub mod layer {
    pub const STICKY: i32 = 100;
    pub const DROPDOWN: i32 = 400;
    pub const OVERLAY: i32 = 800;
    pub const MODAL: i32 = 900;
    pub const TOAST: i32 = 1000;
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
