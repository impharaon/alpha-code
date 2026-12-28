//! What a tool gave, behind the line of its step, as the released client draws it (`cards/tool-cards.tsx`,
//! `cards/cards.css`): the lines of a change, the files it names. What is long shows its beginning and has the rest
//! behind a button.

use std::rc::Rc;
use std::sync::Arc;

use codepuppy_contracts::session::{
    AnsweredQuestion, ChangedRow, Excerpt, FileFate, FoundLine, FoundPage, LineChange, StepFile,
};
use rune::text::SpanBox;
use rune::{ColorSpan, El, GrowthSpec, TextStyle, col, el, row};

use super::super::badge::{BadgeLook, drawn_badge};
use super::super::changes::counts;
use super::super::draw::{Draw, rest};
use super::super::layout::{TextSize, Weight};
use super::super::{Role, UiIntent};
use super::messages::way;
use super::steps::{StepIcon, fold};
use crate::i18n::Message;
use crate::theme::Tone;
use crate::tokens::{focus, radius};

/// From how many rows on only those in view are made.
const MANY: usize = 200;

/// What is not shown of something long, under what is: that there is more, and as long as the user did not ask for it
/// the way to it.
struct Rest {
    whole: String,
    has_more: bool,
    is_cut: bool,
}

impl Rest {
    /// Of `long` at the place `key`: whether all of it is to be shown, and the rest.
    fn of(draw: &Draw<'_>, key: &str, has_more: bool, is_cut: bool) -> Rest {
        let whole = format!("{key}:all");
        let has_more = has_more && !draw.memory.is_unfolded(&whole, false);
        Rest { whole, has_more, is_cut }
    }

    /// The line that says so; `note` says more than that it is too long.
    fn drawn(&self, draw: &Draw<'_>, note: Option<String>) -> Option<El> {
        let note = note.or_else(|| (self.has_more || self.is_cut).then(|| draw.word(Message::AnswerCut).to_owned()))?;
        let note = draw.words(note, TextSize::Caption, Weight::Regular, draw.palette().text_muted);
        let more = self.has_more.then(|| {
            let words = draw.word(Message::StepShowMore).to_owned();
            let press = fold(draw, &self.whole, true);
            way(draw, &self.whole, words, TextSize::Caption, press)
        });
        Some(row().items_center().gap(8.0).pt(6.0).child(note).children(more))
    }
}

/// What of the text `long` stands at the place `key`, and what is said under it.
pub(super) fn text_of<'a>(
    draw: &Draw<'_>,
    key: &str,
    long: &'a Excerpt<str>,
    note: Option<String>,
) -> (&'a str, Option<El>) {
    let rest = Rest::of(draw, key, long.first < long.all.len(), long.is_cut);
    (if rest.has_more { long.first() } else { &long.all }, rest.drawn(draw, note))
}

/// The rows of `long` that stand at the place `key`, each `height` points high or more, and what is said under them.
fn rows_of<T: 'static>(
    draw: &Draw<'_>,
    key: &str,
    long: &Excerpt<[T]>,
    height: f32,
    build: impl Fn(&Draw<'_>, usize, &T) -> El + 'static,
) -> [Option<El>; 2] {
    let rest = Rest::of(draw, key, long.first < long.all.len(), long.is_cut);
    let shown = if rest.has_more { long.first() } else { &*long.all };
    let list = col().w_full();
    let list = if shown.len() <= MANY {
        list.children(shown.iter().enumerate().map(|(index, item)| build(draw, index, item)))
    } else {
        let (all, later, key) = (Arc::clone(&long.all), draw.later(), key.to_owned());
        list.growth(GrowthSpec::default()).virtual_rows_erased_key_with(
            shown.len(),
            height,
            move |_, index, emit| emit(&format!("{key}:{index}")),
            move |_, index| later.draw(|draw| build(draw, index, &all[index])),
        )
    };
    [Some(list), rest.drawn(draw, None).map(|rest| rest.px(12.0))]
}

fn code_style(draw: &Draw<'_>, size: TextSize) -> TextStyle {
    draw.theme.typography.as_code(draw.style(size, Weight::Regular))
}

/// The lines of a file before and after it was changed, those that went over those that came.
pub(super) fn change(draw: &Draw<'_>, key: &str, rows: &Excerpt<[ChangedRow]>) -> El {
    let style = code_style(draw, TextSize::Small);
    let style = style.lh(style.size * 1.55);
    let list = rows_of(draw, key, rows, style.size * 1.55, move |draw, _, row| changed_row(draw, row, style));
    col().w_full().py(8.0).children(list.into_iter().flatten())
}

fn changed_row(draw: &Draw<'_>, line: &ChangedRow, style: TextStyle) -> El {
    let palette = draw.palette();
    let ChangedRow::Line { change, old, new, text } = line else {
        let gap = el().h(1.0).w_full().fill(palette.border.color());
        return col().w_full().px(12.0).py(6.0).a11y_hidden().child(gap);
    };
    let (sign, number, fill, ink, words) = match change {
        LineChange::Same => ("", new, None, palette.text_disabled, palette.text_secondary),
        LineChange::Added => {
            ("+", new, Some(palette.success.surface), palette.success.foreground, palette.text_primary)
        }
        LineChange::Removed => {
            ("\u{2212}", old, Some(palette.danger.surface), palette.danger.foreground, palette.text_primary)
        }
    };
    let number = number.map(|number| number.to_string()).unwrap_or_default();
    let number = rune::text(number).font(style).color(ink.color());
    let sign = rune::text(sign).font(style).color(ink.color());
    let words = rune::text(text.to_string()).font(style).color(words.color()).selectable(true).wrap();
    let line = row().w_full().px(12.0);
    let line = match fill {
        Some(fill) => line.fill(fill.color()),
        None => line,
    };
    line.child(row().w(34.0).shrink_by(0.0).justify_end().pr(12.0).a11y_hidden().child(number))
        .child(row().w(14.0).shrink_by(0.0).child(sign))
        .child(col().grow(1.0).min_w(0.0).child(words))
}

/// The files a tool names, each with what became of it.
pub(super) fn files(draw: &Draw<'_>, key: &str, files: &Excerpt<[StepFile]>) -> El {
    let list = rows_of(draw, key, files, 26.0, |draw, _, file| {
        let fate = file.fate.map(|(fate, added, removed)| {
            let (words, tone) = match fate {
                FileFate::Added => (Message::WorkspaceTurnAdded, Tone::Success),
                FileFate::Modified => (Message::WorkspaceTurnModified, Tone::Warning),
                FileFate::Deleted => (Message::WorkspaceTurnDeleted, Tone::Danger),
            };
            ((words, tone), counts(draw, TextSize::Micro, added, removed))
        });
        let (badge, changed) = fate.unzip();
        file_row(draw, badge, &file.path, changed)
    });
    col().w_full().px(8.0).py(6.0).children(list.into_iter().flatten())
}

/// What the user was asked, each question over its options and what the user wrote. What they answered stands out.
pub(super) fn answers(draw: &Draw<'_>, asked: &[AnsweredQuestion]) -> El {
    let palette = draw.palette();
    let option = |words: &str, is_chosen: bool| {
        let (ink, weight, edge) = match is_chosen {
            true => (palette.text_primary, Weight::Medium, palette.accent_border),
            false => (palette.text_secondary, Weight::Regular, palette.border),
        };
        let pill = row().max_w_full().px(8.0).py(2.0).radius(radius::SM).border(1.0, edge.color());
        let pill = pill.child(draw.words(words.to_owned(), TextSize::Caption, weight, ink));
        if !is_chosen {
            return pill;
        }
        // To who does not see it, too.
        let said = draw.catalog.filled(Message::StepYouChose, words);
        pill.fill(palette.accent_subtle.color()).role(Role::Group.aria()).label(said)
    };
    let question = |asked: &AnsweredQuestion| {
        let options = asked.options.iter().map(|(words, is_chosen)| option(words, *is_chosen));
        let options = options.chain(asked.own.iter().map(|words| option(words, true)));
        let words = draw.words(asked.question.clone(), TextSize::Small, Weight::Regular, palette.text_primary);
        let words = (!asked.question.is_empty()).then(|| words.selectable(true));
        col().w_full().gap(6.0).children(words).child(row().w_full().gap(6.0).flex_wrap().children(options))
    };
    col().w_full().gap(10.0).px(12.0).py(9.0).children(asked.iter().map(question))
}

/// The path of a file, with what happened to it before it and how much of it changed at the end.
fn file_row(draw: &Draw<'_>, badge: Option<(Message, Tone)>, path: &str, changed: Option<El>) -> El {
    let palette = draw.palette();
    let badge = badge.map(|(words, tone)| {
        drawn_badge(draw, draw.word(words), None, BadgeLook::Tone(tone), false, false).shrink_by(0.0)
    });
    let sign = badge.is_none().then(|| StepIcon::Write.drawn(palette.text_muted));
    // A folder ends with a stroke itself.
    let folder = path.trim_end_matches(['/', '\\']).rfind(['/', '\\']).map_or(0, |at| at + 1);
    let folder = ColorSpan::new(0, folder as u32, palette.text_muted.color());
    let name =
        rune::text(path.to_owned()).font(code_style(draw, TextSize::Caption)).color(palette.text_primary.color());
    let name = name.color_spans_shared(Rc::from([folder])).selectable(true).shrink().truncate();
    let line = row().w_full().items_center().gap(8.0).px(8.0).py(4.0).radius(radius::SM);
    let line = line.children(badge).children(sign).child(row().grow(1.0).min_w(0.0).child(name)).children(changed);
    line.hover_fill(palette.overlay_hover.color())
}

/// The file at `path` that was written: how it begins and how many lines it has.
pub(super) fn written(draw: &Draw<'_>, key: &str, path: &str, text: &Excerpt<str>, lines: usize) -> El {
    let style = code_style(draw, TextSize::Small);
    let style = style.lh(style.size * 1.6);
    // How long a file is that was not read to its end nobody knows.
    let note = (!text.is_cut).then(|| draw.catalog.filled(Message::StepWrittenLines, &lines.to_string()));
    let (words, rest) = text_of(draw, key, text, note);
    let words = rune::text(words.to_owned()).font(style).color(draw.palette().text_secondary.color());
    let words = words.selectable(true).wrap();
    let file = file_row(draw, Some((Message::StepWritten, Tone::Info)), path, None);
    let body = col().w_full().px(14.0).pt(5.0).pb(11.0).child(words).children(rest);
    col().w_full().child(col().w_full().pt(6.0).px(8.0).child(file)).child(body)
}

/// Lines that were found, each under its file, with what was looked for marked in them.
pub(super) fn found_lines(draw: &Draw<'_>, key: &str, lines: &Excerpt<[FoundLine]>) -> El {
    let style = code_style(draw, TextSize::Small);
    let list = rows_of(draw, key, lines, 24.0, move |draw, _, line| {
        let palette = draw.palette();
        let FoundLine::Line { number, text, hits } = line else {
            let FoundLine::File(path) = line else { return el() };
            let path = rune::text(path.clone()).font(style).color(palette.info.foreground.color());
            return row().w_full().py(3.0).child(path.selectable(true).shrink().truncate());
        };
        let number = rune::text(format!(":{number}")).font(style).color(palette.text_muted.color()).shrink_by(0.0);
        let words = rune::text(text.to_string()).font(style).color(palette.text_secondary.color());
        let mark = SpanBox::new().bg(palette.warning.surface.color()).pad(2.0).radius(3.0);
        let words = words.span_boxes(hits.iter().map(|hit| (hit.clone(), mark)));
        let words = words.selectable(true).shrink().truncate();
        row().w_full().gap(8.0).py(3.0).pl(14.0).child(number).child(words)
    });
    col().w_full().px(10.0).py(7.0).children(list.into_iter().flatten())
}

/// Pages that were found: the first letter of whose they are, the title and whose. A press opens one.
pub(super) fn found_pages(
    draw: &Draw<'_>,
    key: &str,
    pages: &Excerpt<[FoundPage]>,
    (list, from): (&'static str, usize),
) -> El {
    let place = key.to_owned();
    let rows = rows_of(draw, key, pages, 32.0, move |draw, index, page| {
        let palette = draw.palette();
        let letter = page.host.chars().find(char::is_ascii_alphanumeric).or_else(|| page.host.chars().next());
        let letter = letter.map(|letter| letter.to_uppercase().to_string()).unwrap_or_default();
        let letter = draw.line(letter, TextSize::Micro, Weight::Medium, palette.text_muted);
        let ground = palette.muted_background.color();
        let sign = row().size(16.0, 16.0).shrink_by(0.0).items_center().justify_center().radius(radius::XS);
        let sign = sign.fill(ground).a11y_hidden().child(letter);
        let title = match &page.title {
            Some(title) => draw.line(title.clone(), TextSize::Small, Weight::Regular, palette.text_primary),
            // An address is no title and does not look like one.
            None => {
                let address = rune::text(page.address.clone()).font(code_style(draw, TextSize::Caption));
                address.color(palette.text_secondary.color()).truncate()
            }
        };
        let host = draw.line(page.host.clone(), TextSize::Micro, Weight::Regular, palette.text_muted);
        let said = format!("{} {}", page.title.as_ref().unwrap_or(&page.address), page.host);
        let key = format!("{place}:page-{index}");
        let link = row().key(key).role("link").label(said).focusable(true);
        let link = link.w_full().items_center().gap(9.0).px(8.0).py(6.0).radius(radius::MD);
        let link = link.focus_ring(focus::WIDTH, 0.0, palette.focus_ring.color());
        let link = link.hover_fill(palette.overlay_hover.color()).child(sign).child(title.shrink());
        let link = link.child(rest(0.0)).child(host.shrink_by(0.0));
        let press = draw.press(UiIntent::Choose { listbox: list, index: from + index });
        link.press_on_return().on_press(press)
    });
    col().w_full().padding(7.0).gap(2.0).children(rows.into_iter().flatten())
}
