//! A chart a model wrote as data, in a fenced block: the form the released client gives it
//! (`shared/rich-block-manifest.ts`), how it draws one (`design-system/rich/chart.tsx`), and what is said when a
//! block does not have it.

use std::fmt::Write;

use rune::{El, Shape, canvas, col, el, row, text};

use super::json::Json;
use super::reason::Reason;
use crate::Role;
use crate::components::ChoiceLabel;
use crate::components::chart::{
    Anchor, Axes, DESIGN_HEIGHT, DESIGN_WIDTH, LABEL_TEXT, compact, placed, read_amount, steps,
};
use crate::components::draw::{Draw, wrapping_row};
use crate::components::layout::{TextSize, Weight};
use crate::components::status::series;
use crate::csv::{CsvField, csv_file};
use crate::i18n::Message;
use crate::icons::{IconName, icon};
use crate::theme::Swatch;
use crate::tokens::leading;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Bar,
    Line,
    Area,
    Donut,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Chart {
    kind: Kind,
    title: Option<String>,
    labels: Vec<String>,
    /// A number for each label in each of them.
    series: Vec<Series>,
    unit: String,
    /// Where the axis ends, if that is not at the highest number.
    most: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
struct Series {
    name: String,
    values: Vec<f64>,
}

const HEIGHT: f32 = DESIGN_HEIGHT as f32;

impl Chart {
    pub fn read(source: &str) -> Result<Chart, Reason> {
        const FIELDS: [&str; 6] = ["type", "title", "labels", "series", "unit", "max"];
        let value = Json::read(source)?;
        let Json::Map(entries) = &value else { return Err(Reason::new(Message::AnswerChartNotMap)) };
        if let Some(name) = entries.keys().find(|name| !FIELDS.contains(&name.as_str())) {
            return Err(Reason::at(Message::AnswerTableField, 0, name));
        }
        let kind = match value.get("type") {
            Some(Json::Words(kind)) if kind == "bar" => Kind::Bar,
            Some(Json::Words(kind)) if kind == "line" => Kind::Line,
            Some(Json::Words(kind)) if kind == "area" => Kind::Area,
            Some(Json::Words(kind)) if kind == "donut" => Kind::Donut,
            _ => return Err(Reason::new(Message::AnswerChartType)),
        };
        let words = |name, wrong| match value.get(name) {
            None => Ok(None),
            Some(Json::Words(words)) => Ok(Some(words.clone())),
            Some(_) => Err(Reason::new(wrong)),
        };
        let title = words("title", Message::AnswerChartTitle)?.filter(|title| !title.trim().is_empty());
        let unit = words("unit", Message::AnswerChartUnit)?.unwrap_or_default();
        let most = match value.get("max") {
            None => None,
            Some(Json::Number(most)) if most.is_finite() && *most > 0.0 => Some(*most),
            Some(_) => return Err(Reason::new(Message::AnswerChartMax)),
        };
        let labels = match value.get("labels") {
            Some(Json::List(labels)) if !labels.is_empty() => labels.iter().map(words_of).collect(),
            _ => None,
        };
        let labels: Vec<String> = labels.ok_or_else(|| Reason::new(Message::AnswerChartLabels))?;
        let Some(Json::List(rows)) = value.get("series").filter(|rows| **rows != Json::List(Vec::new())) else {
            return Err(Reason::new(Message::AnswerChartSeries));
        };
        let mut series = Vec::with_capacity(rows.len());
        for (index, row) in rows.iter().enumerate() {
            let (Some(Json::Words(name)), Some(Json::List(values))) = (row.get("name"), row.get("values")) else {
                return Err(Reason::at(Message::AnswerChartSeriesNeeds, index, ""));
            };
            if values.len() != labels.len() {
                let wanted = labels.len().to_string();
                return Err(Reason::at(Message::AnswerChartSeriesCount, index, &wanted).counting(values.len()));
            }
            let number = |value: &Json| match value {
                Json::Number(number) if number.is_finite() => Some(*number),
                _ => None,
            };
            let values: Option<Vec<f64>> = values.iter().map(number).collect();
            let values = values.ok_or_else(|| Reason::at(Message::AnswerChartValue, index, ""))?;
            if kind == Kind::Donut && values.iter().any(|value| *value < 0.0) {
                return Err(Reason::new(Message::AnswerChartDonut));
            }
            series.push(Series { name: name.clone(), values });
        }
        Ok(Chart { kind, title, labels, series, unit, most })
    }

    /// What the chart is called, also as a file.
    pub fn name(&self) -> ChoiceLabel {
        self.title.clone().map_or(Message::AnswerChart.into(), ChoiceLabel::Text)
    }

    /// The numbers behind the chart as a file, whose first column has the head `item`.
    pub fn file(&self, item: &str) -> String {
        let heads = std::iter::once(item.to_owned()).chain(self.series.iter().map(|series| series.name.clone()));
        let rows = self.labels.iter().enumerate().map(|(index, label)| {
            let values = self.series.iter().map(|series| CsvField::from(series.values[index]));
            std::iter::once(CsvField::Words(label.clone())).chain(values).collect()
        });
        csv_file(heads, rows)
    }

    fn said(&self, value: f64) -> String {
        format!("{}{}", read_amount(value), self.unit)
    }

    /// What stands over the label at `index`, as it is read: 「一月:3元」, 「一月:收入 3元,支出 2元」.
    fn read_out(&self, index: usize) -> String {
        let label = &self.labels[index];
        if let [only] = &self.series[..] {
            return format!("{label}:{}", self.said(only.values[index]));
        }
        let parts = self.series.iter().map(|series| format!("{} {}", series.name, self.said(series.values[index])));
        format!("{label}:{}", parts.collect::<Vec<_>>().join(","))
    }

    /// The chart in a place of this `width`, `zoom` times as large as it is there.
    pub fn drawn(&self, draw: &Draw<'_>, key: &str, width: f32, zoom: f32) -> El {
        let scale = width * zoom / DESIGN_WIDTH;
        let whole = col().w(width * zoom).shrink_by(0.0).gap(8.0 * zoom);
        if self.kind == Kind::Donut {
            whole.child(self.donut(draw, scale)).child(self.legend(draw, zoom))
        } else {
            whole.child(self.summary(draw, width, zoom)).child(self.plot(draw, key, scale))
        }
    }

    /// The last number of every row, and by how much it is more or less than the one before. Their colours are the
    /// legend.
    fn summary(&self, draw: &Draw<'_>, width: f32, zoom: f32) -> El {
        /// The least room for one, and the room between two.
        const LEAST: f32 = 96.0;
        const APART: f32 = 16.0;
        let palette = draw.palette();
        let across = ((width + APART) / (LEAST + APART)) as usize;
        let across = across.clamp(1, self.series.len());
        let figures: Vec<El> = self
            .series
            .iter()
            .enumerate()
            .map(|(at, row)| {
                let last = row.values.last().copied().unwrap_or_default();
                let before = row.values.iter().rev().nth(1).copied().unwrap_or(last);
                let number =
                    words(draw, self.said(last), TextSize::Heading, Weight::Strong, palette.text_primary, zoom);
                let figure = col().grow(1.0).flex_basis(0.0).min_w(0.0).gap(2.0 * zoom);
                let figure = figure.child(named(draw, &row.name, at, palette.text_muted, zoom)).child(number);
                figure.children(change(draw, last - before, zoom))
            })
            .collect();
        let mut figures = figures.into_iter().peekable();
        let mut rows = Vec::new();
        while figures.peek().is_some() {
            let mut line: Vec<El> = figures.by_ref().take(across).collect();
            line.resize_with(across, || el().grow(1.0).flex_basis(0.0));
            rows.push(row().w_full().items_start().gap(APART * zoom).children(line));
        }
        col().w_full().gap(APART * zoom).children(rows)
    }

    /// The bars, lines and areas over their axes.
    fn plot(&self, draw: &Draw<'_>, key: &str, scale: f32) -> El {
        let palette = draw.palette();
        let all = || self.series.iter().flat_map(|series| series.values.iter().copied());
        let steps = steps(all().fold(0.0, f64::min), self.most.unwrap_or_else(|| all().fold(0.0, f64::max)));
        let ticks = steps.iter().map(|step| compact(*step)).collect();
        let axes = Axes::new(steps, ticks, self.labels.len(), HEIGHT, scale);
        let nought = axes.y(0.0);
        let is_bars = self.kind == Kind::Bar;
        let pointed = draw.memory.pointed(key).filter(|index| is_bars && *index < self.labels.len());

        // The bars over one label stand side by side in the middle of their room.
        let group = axes.band() * 0.64;
        let wide = group / self.series.len() as f32;
        let bar = |at: usize| (axes.band() - group) / 2.0 + wide * at as f32;
        let stands = |value: f64| axes.y(value).min(nought);
        let columns = (0..self.labels.len()).map(|index| {
            let bars = self.series.iter().enumerate().filter(|_| is_bars).map(|(at, row)| {
                let value = row.values[index];
                let (over, high) = (stands(value), (axes.y(value) - nought).abs());
                let place = el().absolute(bar(at) * scale, (over - axes.over) * scale);
                let place = place.size((wide - 2.0).max(1.0) * scale, high * scale).radius(2.0 * scale);
                place.fill(series(palette, at).color())
            });
            let column = el()
                .key(format!("{key}:at{index}"))
                .role(Role::Img.aria())
                .label(self.read_out(index))
                .absolute((axes.left + axes.band() * index as f32) * scale, axes.over * scale)
                .size(axes.band() * scale, axes.height * scale)
                .children(bars);
            if !is_bars {
                return column;
            }
            let (memory, key) = (draw.memory.clone(), key.to_owned());
            let column = column.on_hover_change_any(move |is_over, _| memory.point_at(&key, index, is_over));
            if pointed.is_some_and(|pointed| pointed != index) { column.opacity(0.45) } else { column }
        });
        let columns: Vec<El> = columns.collect();
        let lines = (!is_bars).then(|| self.lines(draw, &axes, nought));
        let read = pointed.into_iter().flat_map(|index| {
            let (stands, axes) = (&stands, &axes);
            self.series.iter().enumerate().map(move |(at, row)| {
                let value = row.values[index];
                let middle = match self.series.len() {
                    1 => axes.middle(index),
                    _ => axes.left + axes.band() * index as f32 + bar(at) + (wide - 2.0).max(1.0) / 2.0,
                };
                let font = draw.theme.typography.strong(LABEL_TEXT * scale);
                let place = Anchor::Middle(middle * scale);
                placed(self.said(value), font, palette.text_primary, place, (stands(value) - 6.0) * scale)
            })
        });
        let read: Vec<El> = read.collect();
        let plot = el().w_full().h(HEIGHT * scale).children(axes.drawn(draw, self.labels.iter().cloned()));
        plot.children(lines).children(columns).children(read)
    }

    /// The lines with a dot for each number, and what is under them where that is filled.
    fn lines(&self, draw: &Draw<'_>, axes: &Axes, nought: f32) -> El {
        let scale = axes.scale;
        let points = |row: &Series| -> Vec<[f32; 2]> {
            let points = row.values.iter().enumerate();
            points.map(|(index, value)| [axes.middle(index), axes.y(*value)].map(|place| place * scale)).collect()
        };
        let ink = |at: usize| series(draw.palette(), at).color();
        let mut shape = Shape::new();
        for (at, row) in self.series.iter().enumerate().filter(|_| self.kind == Kind::Area) {
            shape = shape.fill_svg(&under(&points(row), nought * scale), ink(at).alpha(0.14));
        }
        for (at, row) in self.series.iter().enumerate() {
            let points = points(row);
            let radius = 2.5 * scale;
            shape = shape.stroke(points.clone(), 2.0 * scale, ink(at));
            for [x, y] in points {
                shape = shape.rounded_rect([x - radius, y - radius, 2.0 * radius, 2.0 * radius], radius, ink(at));
            }
        }
        canvas(shape).absolute(0.0, 0.0).size(DESIGN_WIDTH * scale, HEIGHT * scale).a11y_hidden().inert()
    }

    /// The first row as the parts of a ring, and what they come to in its middle.
    fn donut(&self, draw: &Draw<'_>, scale: f32) -> El {
        let values = self.series.first().map_or(&[][..], |row| &row.values);
        let whole: f64 = values.iter().sum();
        let (middle, radius) = ([DESIGN_WIDTH / 2.0, HEIGHT / 2.0], (HEIGHT / 2.0 - 8.0).min(90.0));
        let mut shape = Shape::new();
        let mut from = 0.0;
        for (at, value) in values.iter().enumerate().filter(|(_, value)| **value > 0.0) {
            let to = from + value / whole;
            let part = ring([from, to], middle.map(|place| place * scale), radius * scale);
            shape = shape.fill_svg(&part, series(draw.palette(), at).color());
            from = to;
        }
        let font = draw.theme.typography.strong(LABEL_TEXT * scale);
        let ink = draw.palette().text_primary;
        let sum = placed(self.said(whole), font, ink, Anchor::Middle(middle[0] * scale), (middle[1] + 4.0) * scale);
        let ring = canvas(shape).absolute(0.0, 0.0).size(DESIGN_WIDTH * scale, HEIGHT * scale).a11y_hidden().inert();
        el().w_full().h(HEIGHT * scale).child(ring).child(sum)
    }

    /// The names of the parts of a ring with their colours. A reader hears the number of each too.
    fn legend(&self, draw: &Draw<'_>, zoom: f32) -> El {
        let ink = draw.palette().text_secondary;
        let names = self.labels.iter().enumerate().map(|(index, label)| {
            named(draw, label, index, ink, zoom).role(Role::Text.aria()).label(self.read_out(index))
        });
        wrapping_row().w_full().gaps(6.0 * zoom, 14.0 * zoom).children(names)
    }
}

fn words_of(value: &Json) -> Option<String> {
    let Json::Words(words) = value else { return None };
    Some(words.clone())
}

fn words(draw: &Draw<'_>, words: String, size: TextSize, weight: Weight, ink: Swatch, zoom: f32) -> El {
    let style = draw.style(size, weight);
    let size = style.size * zoom;
    let height = if size > 16.0 * zoom { 1.2 } else { leading::NORMAL };
    let style = rune::TextStyle { size, tracking: style.tracking * zoom, ..style }.lh(size * height);
    text(words).font(style).color(ink.color()).shrink().wrap_anywhere().font_features([(*b"tnum", 1)])
}

/// `name` after the colour of the row or part at `index`.
fn named(draw: &Draw<'_>, name: &str, index: usize, ink: Swatch, zoom: f32) -> El {
    let swatch = el().size(8.0 * zoom, 8.0 * zoom).shrink_by(0.0).radius(2.0 * zoom);
    let name = words(draw, name.to_owned(), TextSize::Caption, Weight::Regular, ink, zoom);
    row()
        .min_w(0.0)
        .items_center()
        .gap(6.0 * zoom)
        .child(swatch.fill(series(draw.palette(), index).color()))
        .child(name)
}

/// By how much a number is more or less than the one before it.
fn change(draw: &Draw<'_>, by: f64, zoom: f32) -> Option<El> {
    let palette = draw.palette();
    let (arrow, ink, said) = match by {
        by if by > 0.0 => (IconName::ArrowUpRight, palette.success.foreground, Message::AnswerChartMore),
        by if by < 0.0 => (IconName::ArrowDownRight, palette.danger.foreground, Message::AnswerChartLess),
        _ => return None,
    };
    let size = read_amount(by.abs());
    let line = row().items_center().gap(2.0 * zoom).role(Role::Text.aria()).label(draw.catalog.filled(said, &size));
    let size = words(draw, size, TextSize::Caption, Weight::Regular, ink, zoom).a11y_hidden();
    Some(line.child(icon(arrow, 12.0 * zoom, ink)).child(size))
}

/// What lies between the line through `points` and `nought`, as a path of SVG.
fn under(points: &[[f32; 2]], nought: f32) -> String {
    let ([first, _], [last, _]) = points.first().copied().zip(points.last().copied()).unwrap_or_default();
    let mut path = String::new();
    for (at, [x, y]) in points.iter().enumerate() {
        let _ = write!(path, "{}{x} {y} ", if at == 0 { 'M' } else { 'L' });
    }
    path + &format!("L{last} {nought} L{first} {nought} Z")
}

/// The part of a ring of this `radius` between two shares of it, from the top and with the clock, as a path of
/// SVG.
fn ring([from, to]: [f64; 2], [x, y]: [f32; 2], radius: f32) -> String {
    let inner = radius * 0.62;
    if to - from > 1.0 - 1e-6 {
        // An arc that ends where it begins is none.
        let half = from + (to - from) / 2.0;
        return ring([from, half], [x, y], radius) + &ring([half, to], [x, y], radius);
    }
    let at = |radius: f32, share: f64| {
        let angle = ((share - 0.25) * std::f64::consts::TAU) as f32;
        format!("{} {}", x + radius * angle.cos(), y + radius * angle.sin())
    };
    let is_large = u8::from(to - from > 0.5);
    let (outside, inside) = (format!("A{radius} {radius} 0 {is_large} 1"), format!("A{inner} {inner} 0 {is_large} 0"));
    let [begin, end, back, close] = [at(radius, from), at(radius, to), at(inner, to), at(inner, from)];
    format!("M{begin} {outside} {end} L{back} {inside} {close} Z")
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::Locale;
    use crate::i18n::I18nCatalog;

    /// The file the released client saves for the same chart.
    #[test]
    fn the_file_is_the_one_the_released_client_saves() {
        let source = r#"{"type":"line","title":"收支","unit":"元","labels":["一月","二,月","=三月"],"series":[
            {"name":"收入","values":[1200,-3.5,0]},{"name":"支出","values":[0.25,1000000,7]}]}"#;
        let chart = Chart::read(source).unwrap();
        let wanted = "\u{feff}项目,收入,支出\r\n一月,1200,0.25\r\n\"二,月\",-3.5,1000000\r\n'=三月,0,7";
        assert_eq!(chart.file("项目"), wanted);
        assert_eq!(chart.read_out(1), "二,月:收入 -3.5元,支出 1,000,000元");
        assert_eq!(chart.name(), ChoiceLabel::Text(String::from("收支")));
        let donut = r#"{"type":"donut","labels":["甲","乙"],"series":[{"name":"份额","values":[1,2.5]}]}"#;
        let chart = Chart::read(donut).unwrap();
        assert_eq!([chart.read_out(0), chart.read_out(1)], ["甲:1", "乙:2.5"]);
        assert_eq!(chart.name(), Message::AnswerChart.into());
    }

    /// The reasons of the released client, word for word.
    #[test]
    fn a_block_that_is_no_chart_says_why() {
        let said = |source: &str| Chart::read(source).unwrap_err().said(&I18nCatalog::new(Locale::ZhCn));
        // A chart that is right but for what `wrong` says in place of its own.
        let with = |name: &str, wrong: &str| {
            let fields =
                [("type", "\"bar\""), ("labels", "[\"a\",\"b\"]"), ("series", "[{\"name\":\"x\",\"values\":[1,2]}]")];
            let own = fields.iter().filter(|(own, _)| *own != name).map(|(own, value)| format!("\"{own}\":{value}"));
            let fields: Vec<String> = own.chain([format!("\"{name}\":{wrong}")]).collect();
            said(&format!("{{{}}}", fields.join(",")))
        };
        assert_eq!(said("[]"), "图表定义必须是对象");
        assert_eq!(said("{"), "不是合法的 JSON:第 1 行第 2 个字读不下去");
        assert_eq!(with("colors", "1"), "未知字段「colors」");
        assert_eq!(with("type", "\"pie\""), "type 必须是 bar / line / area / donut 之一");
        assert_eq!(with("title", "1"), "title 必须是文字");
        assert_eq!(with("unit", "null"), "unit 必须是文字");
        for most in ["0", "1e999", "\"9\""] {
            assert_eq!(with("max", most), "max 必须是正数", "{most}");
        }
        for labels in ["[]", "[1,2]", "\"a\""] {
            assert_eq!(with("labels", labels), "labels 必须是非空的文字列表", "{labels}");
        }
        assert_eq!(with("series", "[]"), "series 至少要有一组数据");
        let needs = "series[0] 需要 name(文字)与 values(数字列表)";
        assert_eq!(with("series", "[{\"name\":\"x\"}]"), needs);
        assert_eq!(with("series", "[7]"), needs);
        let short = "[{\"name\":\"x\",\"values\":[1,2]},{\"name\":\"y\",\"values\":[1]}]";
        assert_eq!(with("series", short), "series[1] 有 1 个值,labels 有 2 个");
        let words = "[{\"name\":\"x\",\"values\":[1,\"2\"]}]";
        assert_eq!(with("series", words), "series[0].values 里有不是有限数字的值");
        let less = r#"{"type":"donut","labels":["a"],"series":[{"name":"x","values":[-1]}]}"#;
        assert_eq!(said(less), "donut 的值不能为负");
    }

    #[test]
    fn a_ring_begins_at_the_top_and_goes_with_the_clock() {
        let near = |path: &str, wanted: [f32; 2]| {
            let start: Vec<f32> = path[1..].split(' ').take(2).filter_map(|place| place.parse().ok()).collect();
            assert!((start[0] - wanted[0]).abs() < 0.01 && (start[1] - wanted[1]).abs() < 0.01, "{path}");
        };
        near(&ring([0.0, 0.25], [100.0, 100.0], 90.0), [100.0, 10.0]);
        near(&ring([0.25, 0.5], [100.0, 100.0], 90.0), [190.0, 100.0]);
        assert_eq!(ring([0.0, 1.0], [100.0, 100.0], 90.0).matches('M').count(), 2, "a whole one is two halves");
        assert!(ring([0.0, 0.6], [100.0, 100.0], 90.0).contains("0 1 1"), "the longer way round");
    }
}
