//! `BarChart` and `Sparkline`: amounts that are seen better than read. Every number in them is read out too.

use rune::{Color, El, Shape, TextStyle, col, el, row, text};

use super::draw::{Draw, rest, wrapping_row};
use super::layout::{TextSize, Weight};
use super::status::series;
use super::{ChoiceLabel, Fact, NodeKey, Part, Role, Width};
use crate::i18n::{grouped, yuan};
use crate::theme::Swatch;

/// The width the measures of a chart are made for. It is drawn as wide as its place, with all in proportion.
const DESIGN_WIDTH: f32 = 600.0;
const AXIS_TEXT: f32 = 10.5;
const LABEL_TEXT: f32 = 11.0;

/// What part of each bar of a [`BarChart`] is for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BarSeries {
    pub label: ChoiceLabel,
    /// An amount of money for each bar, in fen.
    pub fen: Vec<u64>,
}

/// What was spent by day: a bar for each, made of its parts. A bar under the pointer says what it comes to.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct BarChart {
    pub key: NodeKey,
    pub label: ChoiceLabel,
    pub bars: Vec<ChoiceLabel>,
    pub series: Vec<BarSeries>,
    pub height: u16,
    pub total: Option<ChoiceLabel>,
}

impl BarChart {
    /// `label` is read; `bars` stand under the bars.
    pub fn new<T: Into<ChoiceLabel>>(
        key: impl Into<NodeKey>,
        label: impl Into<ChoiceLabel>,
        bars: impl IntoIterator<Item = T>,
    ) -> BarChart {
        let bars = bars.into_iter().map(Into::into).collect();
        BarChart { key: key.into(), label: label.into(), bars, series: Vec::new(), height: 220, total: None }
    }

    with! {
        /// How high it is where it is 600 points wide: 220 unless given.
        fn height(points: u16) => height = points;
        /// What all bars come to stands after the legend, under this name.
        fn total(words: impl Into<ChoiceLabel>) => total = Some(words.into());
    }

    /// The next part of the bars, on top of those before it: `fen` for each bar.
    #[must_use]
    pub fn series(mut self, label: impl Into<ChoiceLabel>, fen: Vec<u64>) -> BarChart {
        self.series.push(BarSeries { label: label.into(), fen });
        self
    }

    /// What the bar at `index` comes to.
    fn sum(&self, index: usize) -> u64 {
        self.series.iter().filter_map(|series| series.fen.get(index)).fold(0, |sum, fen| sum.saturating_add(*fen))
    }

    /// The bar at `index` as it is read: 「12-18:¥3.20(对话 ¥3.00,联网搜索与读网页 ¥0.20)」.
    fn read(&self, draw: &Draw<'_>, index: usize) -> String {
        let whole = format!("{}:{}", draw.say(&self.bars[index]), yuan(self.sum(index)));
        if self.series.len() < 2 {
            return whole;
        }
        let parts = self.series.iter().map(|series| (draw.say(&series.label), series.fen.get(index).copied()));
        let parts = parts.filter_map(|(name, fen)| Some(format!("{name} {}", yuan(fen.filter(|fen| *fen > 0)?))));
        let parts = parts.collect::<Vec<_>>().join(",");
        if parts.is_empty() { whole } else { format!("{whole}({parts})") }
    }

    /// The names of the parts with their colours, and what all of it comes to.
    fn legend(&self, draw: &Draw<'_>) -> Option<El> {
        if self.series.len() < 2 && self.total.is_none() {
            return None;
        }
        let palette = draw.palette();
        let words = |words: String, weight, ink| draw.words(words, TextSize::Caption, weight, ink).a11y_hidden();
        let names = self.series.iter().enumerate().filter(|_| self.series.len() > 1).map(|(at, part)| {
            let swatch = el().size(8.0, 8.0).radius(2.0).fill(series(palette, at).color());
            let name = words(draw.say(&part.label), Weight::Regular, palette.text_secondary);
            row().items_center().gap(6.0).child(swatch).child(name)
        });
        let total = self.total.as_ref().map(|name| {
            let sum = (0..self.bars.len()).fold(0_u64, |sum, index| sum.saturating_add(self.sum(index)));
            let (name, sum) = (draw.say(name), yuan(sum));
            let read = row().role(Role::Text.aria()).label(format!("{name} {sum}")).items_center().gap(4.0);
            let sum = words(sum, Weight::Strong, palette.text_primary).font_features([(*b"tnum", 1)]);
            read.child(words(name, Weight::Regular, palette.text_secondary)).child(sum)
        });
        let legend = wrapping_row().w_full().gaps(6.0, 14.0).children(names);
        Some(match total {
            Some(total) => legend.child(rest(14.0)).child(total),
            None => legend,
        })
    }
}

/// The steps of the axis of a chart from nothing up to `most`: round numbers, four or so of them.
fn steps(most: f64) -> Vec<f64> {
    let most = if most > 0.0 { most } else { 1.0 };
    let rough = most / 4.0;
    let power = 10_f64.powi(rough.log10().floor() as i32);
    let step = [1.0, 2.0, 2.5, 5.0].map(|times| times * power).into_iter().find(|step| *step >= rough * (1.0 - 1e-9));
    let step = step.unwrap_or(10.0 * power);
    let count = (most / step - 1e-9).ceil().max(1.0) as u32;
    (0..=count).map(|at| f64::from(at) * step).collect()
}

/// `amount` for a place with little room: 「1.25 万」, 「0.05」.
fn compact(amount: f64) -> String {
    let (amount, unit) = match amount {
        amount if amount >= 1e8 => (amount / 1e8, " 亿"),
        amount if amount >= 1e4 => (amount / 1e4, " 万"),
        amount => (amount, ""),
    };
    // Below one the first three digits that say something, else two after the point.
    let places = if amount > 0.0 && amount < 1.0 { (2.0 - amount.log10().floor()) as usize } else { 2 };
    let shown = format!("{amount:.places$}");
    let shown = shown.trim_end_matches('0').trim_end_matches('.');
    let (whole, part) = shown.split_once('.').unwrap_or((shown, ""));
    let whole = whole.parse().map_or_else(|_| whole.to_owned(), grouped);
    let point = if part.is_empty() { "" } else { "." };
    format!("{whole}{point}{part}{unit}")
}

/// About how wide `words` are in ems: a Chinese character is one, any other letter 0.6.
pub(super) fn ems(words: &str) -> f32 {
    let is_wide = |letter: char| matches!(letter, '\u{2e80}'..='\u{9fff}' | '\u{ff00}'..='\u{ffef}');
    words.chars().map(|letter| if is_wide(letter) { 1.0 } else { 0.6 }).sum()
}

/// Which end of words a place of a chart gives.
enum Anchor {
    /// They end here.
    End(f32),
    /// Their middle is here.
    Middle(f32),
}

/// The words of a chart that stand on the line `baseline`.
fn placed(words: String, style: TextStyle, ink: Swatch, anchor: Anchor, baseline: f32) -> El {
    /// Wider than any words of a chart.
    const ROOM: f32 = 400.0;
    // The middle of a line is a little over a third of an em above the line its letters stand on.
    let (size, height) = (style.size, style.size * 1.4);
    let left = match anchor {
        Anchor::End(x) => x - ROOM,
        Anchor::Middle(x) => x - ROOM / 2.0,
    };
    let words = text(words).font(style.lh(height)).color(ink.color()).single_line().a11y_hidden();
    let place = row().absolute(left, baseline - 0.36 * size - height / 2.0).size(ROOM, height).inert();
    let place = match anchor {
        Anchor::End(_) => place.justify_end(),
        Anchor::Middle(_) => place.justify_center(),
    };
    place.child(words)
}

impl Part for BarChart {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Group
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.label)));
        self.bars.iter().for_each(|bar| tell(Fact::Words(Some(bar))));
        self.series.iter().for_each(|part| tell(Fact::Words(Some(&part.label))));
        tell(Fact::Words(self.total.as_ref()));
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let scale = match draw.memory.width_of(&self.key) {
            width if width > 0.0 => width / DESIGN_WIDTH,
            _ => 1.0,
        };
        let font = |size: f32| draw.theme.typography.regular(size * scale);
        let sums: Vec<u64> = (0..self.bars.len()).map(|index| self.sum(index)).collect();
        let steps = steps(sums.iter().max().map_or(0.0, |fen| *fen as f64 / 100.0));
        let top = steps.last().copied().unwrap_or(1.0);
        let ticks: Vec<String> = steps.iter().map(|step| format!("¥{}", compact(*step))).collect();
        let gutter = ticks.iter().map(|tick| ems(tick) * AXIS_TEXT).fold(0.0, f32::max).ceil() + 14.0;
        let (left, over, width, height) =
            (gutter, 18.0, DESIGN_WIDTH - gutter - 10.0, f32::from(self.height).max(60.0) - 42.0);
        let y = |amount: f64| over + height * (1.0 - (amount / top).clamp(0.0, 1.0) as f32);

        let grid = steps.iter().zip(ticks).flat_map(|(step, tick)| {
            let line = el().absolute(left * scale, y(*step) * scale - 0.5 * scale).size(width * scale, scale);
            let line = line.fill(palette.chart_grid.color());
            let tick = placed(
                tick,
                font(AXIS_TEXT),
                palette.text_muted,
                Anchor::End((left - 8.0) * scale),
                (y(*step) + 3.5) * scale,
            );
            [line, tick]
        });
        let band = width / self.bars.len().max(1) as f32;
        let middle = |index: usize| left + band * (index as f32 + 0.5);
        let names = self.bars.iter().enumerate().map(|(index, bar)| {
            let at = Anchor::Middle(middle(index) * scale);
            placed(draw.say(bar), font(LABEL_TEXT), palette.text_secondary, at, (f32::from(self.height) - 6.0) * scale)
        });

        let pointed = draw.memory.pointed(&self.key);
        let bars = (0..self.bars.len()).map(|index| {
            let mut under = 0_u64;
            let parts = self.series.iter().enumerate().filter_map(|(at, part)| {
                let fen = part.fen.get(index).copied().filter(|fen| *fen > 0)?;
                let bottom = y(under as f64 / 100.0);
                under = under.saturating_add(fen);
                let top = y(under as f64 / 100.0);
                let bar = el().absolute(band * 0.22 * scale, (top - over) * scale);
                let bar = bar.size(band * 0.56 * scale, (bottom - top) * scale).radius(2.0 * scale);
                Some(bar.fill(series(palette, at).color()))
            });
            let (memory, key) = (draw.memory.clone(), self.key.to_string());
            let column = el()
                .key(format!("{}:bar{index}", self.key))
                .role(Role::Img.aria())
                .label(self.read(draw, index))
                .absolute((left + band * index as f32) * scale, over * scale)
                .size(band * scale, height * scale)
                .on_hover_change_any(move |is_over, _| memory.point_at(&key, index, is_over))
                .children(parts);
            if pointed.is_some_and(|pointed| pointed != index) { column.opacity(0.45) } else { column }
        });
        let bars: Vec<El> = bars.collect();
        let sum = pointed.filter(|index| *index < sums.len()).map(|index| {
            let (sum, at) = (sums[index], Anchor::Middle(middle(index) * scale));
            let font = draw.theme.typography.strong(LABEL_TEXT * scale);
            placed(yuan(sum), font, palette.text_primary, at, (y(sum as f64 / 100.0) - 6.0) * scale)
        });

        let (memory, key) = (draw.memory.clone(), self.key.to_string());
        let plot = el().w_full().h(f32::from(self.height) * scale).children(grid).children(names).children(bars);
        let plot = plot.children(sum).on_layout_any(move |[_, _, width, _], tx| {
            if !memory.measure(&key, width) {
                tx.live_only();
            }
        });
        let figure = col().key(&*self.key).role(Role::Group.aria()).label(draw.say(&self.label)).w_full().gap(8.0);
        figure.child(plot).children(self.legend(draw))
    }
}

/// How a number went, as a small line beside it, with a dot where it is now.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Sparkline {
    pub key: NodeKey,
    pub label: ChoiceLabel,
    pub values: Vec<u64>,
}

impl Sparkline {
    /// `label` is read: a sentence with every value.
    pub fn new(key: impl Into<NodeKey>, label: impl Into<ChoiceLabel>, values: Vec<u64>) -> Sparkline {
        Sparkline { key: key.into(), label: label.into(), values }
    }

    /// Where each value stands in a place of `width` by `height`: from the lowest of them to the highest.
    fn points(&self, [width, height]: [f32; 2]) -> Vec<[f32; 2]> {
        let least = self.values.iter().min().copied().unwrap_or_default();
        let range = self.values.iter().max().map_or(0, |most| most - least).max(1);
        let last = self.values.len().saturating_sub(1);
        let points = self.values.iter().enumerate().map(|(at, value)| {
            let x = if last > 0 { 2.0 + (width - 4.0) * at as f32 / last as f32 } else { width / 2.0 };
            [x, height - 3.0 - (height - 6.0) * ((value - least) as f64 / range as f64) as f32]
        });
        points.collect()
    }
}

/// `points` joined by a line of `ink` with a dot on the last.
fn trend(points: Vec<[f32; 2]>, ink: Color) -> Shape {
    let last = points.last().copied();
    let shape = if points.len() > 1 { Shape::new().stroke(points, 1.6, ink) } else { Shape::new() };
    match last {
        Some([x, y]) => shape.rounded_rect([x - 2.2, y - 2.2, 4.4, 4.4], 2.2, ink),
        None => shape,
    }
}

impl Part for Sparkline {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Img
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.label)));
    }

    fn width(&self) -> Width {
        Width::Own
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        const SIZE: [f32; 2] = [96.0, 20.0];
        let line = rune::canvas(trend(self.points(SIZE), series(draw.palette(), 0).color()));
        line.key(&*self.key).role(Role::Img.aria()).label(draw.say(&self.label)).size(SIZE[0], SIZE[1])
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// The axis and its words as the released client has them (`chart-geometry.test.ts`).
    #[test]
    fn the_axis_goes_in_round_steps_over_the_highest_bar() {
        for (most, ticks) in [
            (0.0, "0 0.25 0.5 0.75 1"),
            (4.03, "0 2 4 6"),
            (3.0, "0 1 2 3"),
            (100.0, "0 25 50 75 100"),
            (0.01, "0 0.0025 0.005 0.0075 0.01"),
            (123_456.0, "0 5 万 10 万 15 万"),
            (1200.0, "0 500 1,000 1,500"),
        ] {
            assert_eq!(steps(most).into_iter().map(compact).collect::<Vec<_>>().join(" "), ticks, "{most}");
        }
        assert_eq!(compact(12_500.0), "1.25 万");
        assert_eq!(compact(250_000_000.0), "2.5 亿");
    }

    #[test]
    fn a_trend_reaches_from_its_lowest_value_to_its_highest() {
        let line = |values: &[u64]| Sparkline::new("trend", String::new(), values.to_vec()).points([96.0, 20.0]);
        assert_eq!(line(&[1, 3, 2]), [[2.0, 17.0], [48.0, 3.0], [94.0, 10.0]]);
        assert_eq!(line(&[5, 5]), [[2.0, 17.0], [94.0, 17.0]], "one that stays is a flat line");
        assert_eq!(line(&[5]), [[48.0, 17.0]]);
        assert!(line(&[]).is_empty());
    }
}
