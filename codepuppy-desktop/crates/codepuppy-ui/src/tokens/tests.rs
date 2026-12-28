//! Holds the tokens to those of the released client, as its files were taken into `tests/samples/look`. Beside that
//! client a test holds the copies to its files of today (`native-architecture.test.ts`).

use std::collections::BTreeMap;

use super::{
    Palette, ShadowLayer, Shadows, Swatch, focus, frame, layer, leading, motion, radius, space, tracking, weight,
};
use crate::theme::{ColorMode, DEFAULT_FONT_SIZE, Typography};
use rune::{CubicBezier, Easing, Family};

/// The one file that declares tokens, and the one that hands them to the older pages.
const DECLARATIONS: &str = include_str!("../../../../tests/samples/look/design-system/tokens.css");
const FORWARDER: &str = include_str!("../../../../tests/samples/look/codepuppy-ui/tokens.css");

/// The value of a token, whichever way it is written.
#[derive(Clone, Debug, PartialEq)]
enum Value {
    Color(Swatch),
    /// A length in points, a duration in seconds, or a number.
    Number(f32),
    Shadow(Vec<ShadowLayer>),
    Curve([f32; 4]),
    /// Families of a font, as they are written.
    Text(String),
}

fn without_comments(css: &str) -> String {
    let mut rest = css;
    let mut out = String::new();
    while let Some((before, after)) = rest.split_once("/*") {
        out.push_str(before);
        rest = after.split_once("*/").expect("a comment ends").1;
    }
    out + rest
}

/// The declarations of the first rule whose selector `is_wanted`, in their order.
fn declarations(css: &str, is_wanted: impl Fn(&str) -> bool) -> Vec<(String, String)> {
    let mut rules = css.split('}').filter_map(|rule| rule.rsplit_once('{'));
    let (_, body) = rules.find(|(selector, _)| is_wanted(selector)).expect("the rule is in the file");
    body.split(';')
        .filter_map(|line| line.split_once(':'))
        .filter_map(|(name, value)| Some((name.trim().strip_prefix("--a-")?.to_owned(), value.trim().to_owned())))
        .collect()
}

/// The tokens of one look. The dark rule repeats only what differs from the light one.
fn authority(css: &str, mode: ColorMode) -> BTreeMap<String, Value> {
    let css = without_comments(css);
    let mut written: BTreeMap<String, String> =
        declarations(&css, |selector| selector.trim_start().starts_with(":root,")).into_iter().collect();
    if mode == ColorMode::Dark {
        written.extend(declarations(&css, |selector| {
            selector.trim_start().starts_with(":root[data-color-scheme=\"dark\"]")
        }));
    }
    written.iter().map(|(name, value)| (name.clone(), parsed(&resolved(value, &written)))).collect()
}

/// `value` with every `var(--a-…)` replaced by what it stands for.
fn resolved(value: &str, tokens: &BTreeMap<String, String>) -> String {
    let mut value = value.to_owned();
    while let Some(start) = value.find("var(--a-") {
        let end = start + value[start..].find(')').expect("a reference ends");
        let name = &value[start + "var(--a-".len()..end];
        value = format!("{}{}{}", &value[..start], tokens[name], &value[end + 1..]);
    }
    value
}

fn parsed(value: &str) -> Value {
    if let Some(color) = color(value) {
        return Value::Color(color);
    }
    if let Some(number) = number(value) {
        return Value::Number(number);
    }
    if let Some(points) = arguments(value, "cubic-bezier") {
        let points: Vec<f32> = points.split(',').map(|point| point.trim().parse().unwrap()).collect();
        return Value::Curve(points.try_into().unwrap());
    }
    if let Some((left, right)) = arguments(value, "calc").and_then(|sum| sum.split_once(" - ")) {
        return Value::Number(number(left.trim()).unwrap() - number(right.trim()).unwrap());
    }
    shadow(value).map_or_else(|| Value::Text(value.to_owned()), Value::Shadow)
}

/// What stands between the parentheses of `function(…)`.
fn arguments<'a>(value: &'a str, function: &str) -> Option<&'a str> {
    value.strip_prefix(function)?.strip_prefix('(')?.strip_suffix(')')
}

fn color(value: &str) -> Option<Swatch> {
    if let Some(hex) = value.strip_prefix('#') {
        let long = if hex.len() == 3 { hex.chars().flat_map(|digit| [digit, digit]).collect() } else { hex.to_owned() };
        return Some(Swatch::opaque(u32::from_str_radix(&long, 16).unwrap()));
    }
    let channels: Vec<&str> = arguments(value, "rgba")?.split(',').map(str::trim).collect();
    let [red, green, blue, alpha] = channels[..] else { panic!("{value} has not four channels") };
    let [red, green, blue] = [red, green, blue].map(|channel| channel.parse::<u8>().unwrap());
    let alpha = (alpha.parse::<f64>().unwrap() * 255.0).round() as u8;
    Some(Swatch::rgba(u32::from_be_bytes([red, green, blue, alpha])))
}

fn number(value: &str) -> Option<f32> {
    if let Some(milliseconds) = value.strip_suffix("ms") {
        return milliseconds.parse::<f32>().ok().map(|milliseconds| milliseconds / 1000.0);
    }
    value.strip_suffix("px").or_else(|| value.strip_suffix("em")).unwrap_or(value).parse().ok()
}

/// The layers of a shadow, split where a comma is outside parentheses.
fn shadow(value: &str) -> Option<Vec<ShadowLayer>> {
    let mut depth = 0;
    let layers = value.split(|character| {
        match character {
            '(' => depth += 1,
            ')' => depth -= 1,
            _ => {}
        }
        character == ',' && depth == 0
    });
    layers
        .map(|layer| {
            let layer = layer.trim();
            let (inset, layer) = layer.strip_prefix("inset ").map_or((false, layer), |layer| (true, layer));
            let tint = layer.find(['#', 'r'])?;
            let lengths: Vec<f32> = layer[..tint].split_whitespace().map(number).collect::<Option<_>>()?;
            let [x, y, blur, spread] = match lengths[..] {
                [x, y, blur] => [x, y, blur, 0.0],
                [x, y, blur, spread] => [x, y, blur, spread],
                _ => return None,
            };
            Some(ShadowLayer { x, y, blur, spread, color: color(&layer[tint..])?, inset })
        })
        .collect()
}

/// The tokens of this crate, by their names in the file.
fn native(mode: ColorMode) -> BTreeMap<String, Value> {
    let palette = Palette::for_mode(mode);
    let shadows = Shadows::for_mode(mode);
    let text = Typography::for_font_size(DEFAULT_FONT_SIZE);
    let ring = |spread: f32, color: Swatch| ShadowLayer { x: 0.0, y: 0.0, blur: 0.0, spread, color, inset: false };
    let number = |name: &'static str, value: f32| (name, Value::Number(value));
    let curve = |name: &'static str, easing: Easing| {
        let Easing::CubicBezier(CubicBezier { x1, y1, x2, y2 }) = easing else { panic!("{name} is no curve") };
        (name, Value::Curve([x1, y1, x2, y2]))
    };
    // The first three names of the list are one font, `System Font` in rune, and no Mac gets past PingFang.
    let font = |name: &'static str, font: Family, here: &'static str, design: &str| {
        assert_eq!(font, Family::Named(here), "{name}");
        (name, Value::Text(design.to_owned()))
    };
    let sans = "-apple-system, BlinkMacSystemFont, \"SF Pro Text\", \"PingFang SC\", \"Hiragino Sans GB\", \
                \"Segoe UI\", \"Microsoft YaHei UI\", system-ui, sans-serif";
    let mono = "\"SF Mono\", \"JetBrains Mono\", Menlo, ui-monospace, monospace";
    let rest = [
        font("font-sans", text.sans, "System Font, PingFang SC", sans),
        font("font-display", text.sans, "System Font, PingFang SC", sans),
        font("font-mono", text.mono, "SF Mono, JetBrains Mono, Menlo, ui-monospace, PingFang SC", mono),
        number("text-2xs", text.micro),
        number("text-xs", text.caption),
        number("text-sm", text.small),
        number("text-base", text.label),
        number("text-md", text.body),
        number("text-lg", text.title),
        number("text-xl", text.heading),
        number("text-2xl", text.display),
        number("text-3xl", text.hero),
        number("leading-tight", leading::TIGHT),
        number("leading-snug", leading::SNUG),
        number("leading-normal", leading::NORMAL),
        number("weight-normal", weight::NORMAL),
        number("weight-medium", weight::MEDIUM),
        number("weight-semibold", weight::SEMIBOLD),
        number("weight-bold", weight::BOLD),
        number("tracking-tight", tracking::TIGHT),
        number("tracking-wide", tracking::WIDE),
        number("space-1", space::S1),
        number("space-2", space::S2),
        number("space-3", space::S3),
        number("space-4", space::S4),
        number("space-5", space::S5),
        number("space-6", space::S6),
        number("space-8", space::S8),
        number("space-10", space::S10),
        number("space-12", space::S12),
        number("space-16", space::S16),
        number("radius-xs", radius::XS),
        number("radius-sm", radius::SM),
        number("radius-md", radius::MD),
        number("radius-lg", radius::LG),
        number("radius-xl", radius::XL),
        number("radius-2xl", radius::X2L),
        number("radius-full", radius::FULL),
        ("shadow-xs", Value::Shadow(shadows.xs.to_vec())),
        ("shadow-sm", Value::Shadow(shadows.sm.to_vec())),
        ("shadow-md", Value::Shadow(shadows.md.to_vec())),
        ("shadow-overlay", Value::Shadow(shadows.overlay.to_vec())),
        ("shadow-lg", Value::Shadow(shadows.lg.to_vec())),
        ("shadow-thumb", Value::Shadow(shadows.thumb.to_vec())),
        ("paper-shadow", Value::Shadow(shadows.paper.to_vec())),
        ("edge-light", Value::Shadow(shadows.edge_light.to_vec())),
        (
            "focus",
            Value::Shadow(vec![ring(focus::GAP, palette.canvas), ring(focus::GAP + focus::WIDTH, palette.focus_ring)]),
        ),
        ("ring-focus", Value::Shadow(vec![ring(focus::ACCENT_WIDTH, palette.accent)])),
        number("dur-fast", motion::FAST),
        number("dur-base", motion::BASE),
        number("dur-slow", motion::SLOW),
        curve("ease", motion::EASE),
        curve("ease-out", motion::EASE_OUT),
        curve("ease-in-out", motion::EASE_IN_OUT),
        curve("ease-spring", motion::EASE_SPRING),
        number("rail-w", frame::MODE_BAR_WIDTH),
        number("rail-button-size", frame::MODE_BUTTON_SIZE),
        number("rail-icon-stroke", frame::MODE_ICON_STROKE),
        number("topbar-h", frame::TOP_BAR_HEIGHT),
        number("frame-gap", frame::GAP),
        number("surface-r", frame::SURFACE_RADIUS),
        number("surface-radius", frame::WINDOW_RADIUS - frame::GAP),
        number("window-radius", frame::WINDOW_RADIUS),
        number("sidebar-w", frame::SIDEBAR_WIDTH),
        number("rightrail-w", frame::RIGHT_RAIL_WIDTH),
        number("home-top", frame::HOME_TOP),
        number("z-sticky", layer::STICKY as f32),
        number("z-dropdown", layer::DROPDOWN as f32),
        number("z-overlay", layer::OVERLAY as f32),
        number("z-modal", layer::MODAL as f32),
        number("z-toast", layer::TOAST as f32),
    ];
    let colors = palette.named().into_iter().map(|(name, swatch)| (name, Value::Color(swatch)));
    colors.chain(rest).map(|(name, value)| (name.to_owned(), value)).collect()
}

/// Every token `native` has otherwise than `authority`, or not at all, or on its own.
fn differences(authority: &BTreeMap<String, Value>, native: &BTreeMap<String, Value>) -> Vec<String> {
    let names: std::collections::BTreeSet<&String> = authority.keys().chain(native.keys()).collect();
    names
        .into_iter()
        .filter_map(|name| match (authority.get(name), native.get(name)) {
            (Some(theirs), None) => Some(format!("--a-{name} is missing here: {theirs:x?}")),
            (None, Some(_)) => Some(format!("--a-{name} is no longer in tokens.css")),
            (Some(theirs), Some(ours)) if theirs != ours => {
                Some(format!("--a-{name} is {theirs:x?} in tokens.css and {ours:x?} here"))
            }
            _ => None,
        })
        .collect()
}

#[test]
fn every_token_of_both_looks_is_the_one_of_the_released_client() {
    for mode in [ColorMode::Light, ColorMode::Dark] {
        let differences = differences(&authority(DECLARATIONS, mode), &native(mode));
        assert!(differences.is_empty(), "{mode:?}:\n{}", differences.join("\n"));
    }
    let forwarder = without_comments(FORWARDER);
    assert_eq!(forwarder.trim(), "@import \"../design-system/tokens.css\";", "tokens are declared in one file only");
}

#[test]
fn a_token_that_changed_or_came_or_went_is_told_by_name() {
    let told = |from: &str, to: &str, mode: ColorMode| {
        assert!(DECLARATIONS.contains(from), "{from}");
        differences(&authority(&DECLARATIONS.replacen(from, to, 1), mode), &native(mode)).join("\n")
    };
    let light = ColorMode::Light;
    assert_eq!(told("--a-border: #e4e4e7;", "--a-border: #e4e4e7;", light), "");
    assert!(told("--a-border: #e4e4e7;", "--a-border: #e4e4e8;", light).starts_with("--a-border is"));
    assert!(told("--a-border: #e4e4e7;", "", light).starts_with("--a-border is no longer"));
    assert!(
        told("--a-border: #e4e4e7;", "--a-border: #e4e4e7; --a-new: 3px;", light).starts_with("--a-new is missing")
    );
    assert!(
        told("0 1px 2px rgba(9, 9, 11, 0.05)", "0 1px 2px rgba(9, 9, 11, 0.06)", light).starts_with("--a-shadow-xs is")
    );
    assert!(told("--a-dur-fast: 120ms;", "--a-dur-fast: 130ms;", light).starts_with("--a-dur-fast is"));
    // The dark rule alone, and a reference that leads to the changed token.
    let dark = ColorMode::Dark;
    assert_eq!(told("--a-text-tertiary: #a0a0a9;", "--a-text-tertiary: #a0a0aa;", light), "");
    assert!(
        told("--a-text-tertiary: #a0a0a9;", "--a-text-tertiary: #a0a0aa;", dark).starts_with("--a-text-tertiary is")
    );
    let ring = told("--a-ring: #71717a;", "--a-ring: #71717b;", light);
    assert!(ring.contains("--a-focus is") && ring.contains("--a-ring is"), "{ring}");
}
