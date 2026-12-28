//! What a turn changed, as the released client reviews it (`session-rail/review`): the head over the files,
//! and the rows of a [`Node::Diff`] with what is written under them. Of a long one only the rows in view are made.

use std::ops::Range;
use std::rc::Rc;
use std::sync::{Arc, LazyLock};

use codepuppy_contracts::session::ChangeSide;
use rune::text::advance;
use rune::{
    ColorSpan, El, GrowthSpec, Icon, LayoutHandler, LineCap, Pixels, Shape, TextStyle, TxHandler, col, el, row,
};

use super::code::{coloured_line, columns_of, pages};
use super::draw::{Draw, Later, raised, rest, ringed, wrapping_row};
use super::{ChoiceLabel, Fact, Item, ListKey, Node, NodeKey, Part, Role, Segmented, TextSize, Weight};
use crate::diff::{DiffFile, DiffLine, DiffLineTint, DiffPress, DiffRow, diff_count, diff_lines_keys, diff_part_key};
use crate::i18n::Message;
use crate::icons::stroked;
use crate::render::{UiIntent, list_item_key};
use crate::theme::Swatch;
use crate::tokens::radius;

/// How high a line is at the usual size of text, and a line that has two sides.
const LINE: f32 = 20.0;
const PAIR: f32 = 19.2;

/// How many columns a stop of the tabs is from the next.
const TAB: usize = 8;

static UNFOLD: Icon = stroked!("review-unfold", "1.8", r#"<path d="M7 13l5 5 5-5M7 7l5 5 5-5"/>"#);
static UNFOLD_ALL: Icon = stroked!("review-unfold-all", "2.4", r#"<path d="M7 13l5 5 5-5M7 7l5 5 5-5"/>"#);
static COMMENT: Icon = stroked!("review-comment", "2.4", r#"<path d="M5 12h14"/><path d="M12 5v14"/>"#);
static PREVIOUS: Icon = stroked!("review-previous", "1.8", r#"<path d="M18 15l-6-6-6 6"/>"#);
static NEXT: Icon = stroked!("review-next", "1.8", r#"<path d="M6 9l6 6 6-6"/>"#);
static WHOLE: Icon = stroked!(
    "review-whole",
    "1.8",
    r#"<path d="M14 3H6a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V9z"/><path d="M14 3v6h6"/>"#
);

/// The rows of a [`Node::Diff`](crate::Node::Diff) made ready to be drawn.
pub(crate) struct Changes {
    rows: Arc<[DiffRow]>,
    pieces: Vec<Piece>,
    /// What the lines of a file have in common, file by file.
    looks: Vec<FileLook>,
    /// Another one for other rows under the same key.
    version: u64,
}

/// The nodes that stand under lines, and the field whose text is selected. There are none where no line can be
/// commented on.
#[derive(Clone, Copy)]
pub(crate) struct Notes<'a> {
    nodes: Option<&'a [Node]>,
    selected: Option<&'a str>,
}

/// The same for the rows that are made as they come into view.
pub(crate) struct Written {
    nodes: Option<Vec<Node>>,
    selected: Option<String>,
    version: u64,
}

impl Written {
    pub fn new(Notes { nodes, selected }: Notes<'_>, version: u64) -> Written {
        Written { nodes: nodes.map(<[Node]>::to_vec), selected: selected.map(str::to_owned), version }
    }

    pub fn next(&self, notes: Notes<'_>) -> Written {
        Written::new(notes, self.version + 1)
    }

    pub fn is_of(&self, notes: Notes<'_>) -> bool {
        self.nodes.as_deref() == notes.nodes && self.selected.as_deref() == notes.selected
    }

    fn at(&self, note: usize) -> Option<&Node> {
        self.nodes.as_ref()?.get(note)
    }
}

/// What stands under each other in the list.
enum Piece {
    /// The row at this place: the head of a file, its blocks, a note.
    Row(usize),
    /// The lines of a file and the folds between them, as far as nothing is written under one. They scroll
    /// sideways together.
    Lines(Lines),
}

struct Lines {
    rows: Range<usize>,
    /// How thick the line above them is: right under the head of the file it is twice as thick.
    above: f32,
    /// The look of their file.
    look: usize,
}

#[derive(Clone, Copy, Default)]
struct FileLook {
    /// How many columns the widest line has, and how many digits the largest number.
    columns: usize,
    digits: usize,
    /// The two sides stand beside each other.
    is_split: bool,
}

impl Changes {
    pub fn new(rows: &Arc<[DiffRow]>, version: u64) -> Changes {
        let (mut pieces, mut looks) = (Vec::new(), vec![FileLook::default()]);
        for (index, row) in rows.iter().enumerate() {
            let (sides, is_pair) = match row {
                DiffRow::File(_)
                | DiffRow::Blocks { .. }
                | DiffRow::Note { .. }
                | DiffRow::Notes(_)
                | DiffRow::PairNotes(_) => {
                    if matches!(row, DiffRow::File(_)) {
                        looks.push(FileLook::default());
                    }
                    pieces.push(Piece::Row(index));
                    continue;
                }
                DiffRow::Fold { .. } => ([None, None], false),
                DiffRow::Line(line) => ([Some(line), None], false),
                DiffRow::Pair(old, new) => ([old.as_ref(), new.as_ref()], true),
            };
            if !matches!(pieces.last(), Some(Piece::Lines(_))) {
                let above = match index.checked_sub(1).map(|before| &rows[before]) {
                    Some(DiffRow::File(_)) => 2.0,
                    // The lines go on after what is written under one of them.
                    Some(DiffRow::Notes(_) | DiffRow::PairNotes(_)) => 0.0,
                    _ => 1.0,
                };
                pieces.push(Piece::Lines(Lines { rows: index..index, above, look: looks.len() - 1 }));
            }
            if let (Some(Piece::Lines(lines)), Some(look)) = (pieces.last_mut(), looks.last_mut()) {
                lines.rows.end = index + 1;
                look.is_split |= is_pair;
                for line in sides.into_iter().flatten() {
                    look.columns = look.columns.max(columns_of(&line.text, TAB));
                    look.digits = look.digits.max(line.number.map_or(0, |number| number.to_string().len()));
                }
            }
        }
        Changes { rows: Arc::clone(rows), pieces, looks, version }
    }

    pub fn next(&self, rows: &Arc<[DiffRow]>) -> Changes {
        Changes::new(rows, self.version + 1)
    }

    pub fn is_of(&self, rows: &Arc<[DiffRow]>) -> bool {
        self.rows == *rows
    }

    /// The head of the file the row at `index` belongs to.
    fn file_of(&self, index: usize) -> Option<&DiffFile> {
        self.rows[..index].iter().rev().find_map(|row| match row {
            DiffRow::File(file) => Some(file),
            _ => None,
        })
    }

    /// Whether a run of pairs begins or ends between the row before `index` and the one there: what changed
    /// and what is the same are runs of their own, each with a line around it. What is written under a pair is
    /// of its run.
    fn is_edge(&self, index: usize) -> bool {
        let run_at = |index: usize| {
            let line = self.rows.get(..=index)?.iter().rfind(|row| !matches!(row, DiffRow::PairNotes(_)));
            let Some(DiffRow::Pair(old, new)) = line else { return None };
            Some([old, new].iter().all(|side| side.as_ref().is_some_and(|line| line.kind == DiffLineTint::Same)))
        };
        index == 0 || run_at(index - 1) != run_at(index)
    }

    /// How high the row at `index` is among lines, `scale` times as high as at the usual size of text.
    fn height_of(&self, index: usize, scale: f32) -> f32 {
        match self.rows.get(index) {
            Some(DiffRow::Pair(_, _)) => {
                let edges = [index, index + 1].into_iter().filter(|index| self.is_edge(*index)).count();
                PAIR * scale + edges as f32
            }
            _ => LINE * scale,
        }
    }
}

/// What the drawn rows share.
struct Shown {
    key: &'static str,
    changes: Rc<Changes>,
    written: Rc<Written>,
}

/// The rows of a diff inside the scrolling page around it.
pub(crate) fn diff_rows(
    draw: &Draw<'_>,
    key: &'static str,
    label: &str,
    rows: &Arc<[DiffRow]>,
    notes: Option<&[Node]>,
) -> El {
    let (changes, written) = draw.memory.changes(key, rows, Notes { nodes: notes, selected: draw.selected });
    // Either may be another one; the lines themselves are only made again when they are.
    let (count, version) = (changes.pieces.len(), changes.version + written.version);
    let scale = line_scale(draw);
    let shown = Rc::new(Shown { key, changes, written });
    let list = col()
        .key(format!("{key}:rows"))
        .role(Role::List.aria())
        .label(label.to_owned())
        .w_full()
        .pb(14.0)
        .growth(GrowthSpec::default())
        .virtual_rows_erased_key_with(
            count,
            35.0,
            {
                let shown = Rc::clone(&shown);
                move |_, piece, emit| emit(&shown.key_of(piece))
            },
            {
                let (shown, later) = (Rc::clone(&shown), draw.later());
                move |_, piece| later.draw(|draw| shown.piece(draw, piece, &later))
            },
        )
        .virtual_rows_version(version)
        .virtual_row_estimates_erased(move |_, piece| shown.estimate(piece, scale))
        .virtual_row_estimates_version((version, scale.to_bits()));
    // Its width decides whether two sides have room.
    let placed = {
        let send = Rc::clone(&draw.send);
        LayoutHandler::from_erased(move |state, [x, y, width, height], _| {
            let [x, y, width, height] = [x, y, width, height].map(|length| length.round() as i32);
            let size = |length: i32| u32::try_from(length).unwrap_or_default();
            send(state, UiIntent::Placed { region: key, x, y, width: size(width), height: size(height) });
        })
    };
    let forget = {
        let memory = draw.memory.clone();
        TxHandler::any(move |_| memory.forget_changes(key))
    };
    col().key(key).w_full().child(list).on_layout_handler(placed).on_unmount_handler(forget)
}

/// The text of the lines, and how much higher than usual a line is at the size the user chose.
fn line_style(draw: &Draw<'_>) -> TextStyle {
    let scale = &draw.theme.typography;
    scale.code(scale.caption)
}

fn line_scale(draw: &Draw<'_>) -> f32 {
    line_style(draw).size / TextSize::Caption.design()
}

impl Shown {
    fn key_of(&self, piece: usize) -> String {
        match &self.changes.pieces[piece] {
            Piece::Row(index) => list_item_key(self.key, *index),
            Piece::Lines(lines) => {
                let [piece, _] = diff_lines_keys(self.key, lines.rows.start);
                piece
            }
        }
    }

    /// How high the piece will be, before it is made.
    fn estimate(&self, piece: usize, scale: f32) -> f32 {
        match &self.changes.pieces[piece] {
            Piece::Row(_) => 35.0 * scale,
            Piece::Lines(lines) => {
                lines.above + lines.rows.clone().map(|index| self.changes.height_of(index, scale)).sum::<f32>()
            }
        }
    }

    fn piece(self: &Rc<Self>, draw: &Draw<'_>, piece: usize, later: &Later) -> El {
        let made = match &self.changes.pieces[piece] {
            Piece::Row(index) => self.row(draw, *index),
            Piece::Lines(lines) => self.lines(draw, lines, later),
        };
        col().key(self.key_of(piece)).role(Role::ListItem.aria()).w_full().child(made)
    }

    /// A row over the whole width, under a line.
    fn row(&self, draw: &Draw<'_>, index: usize) -> El {
        let (made, under) = match &self.changes.rows[index] {
            DiffRow::File(file) => (self.file(draw, index, file), 0.0),
            DiffRow::Blocks { at, count } => (self.blocks(draw, index, *at, *count), 1.0),
            DiffRow::Note { message } => (self.note(draw, index, message), 0.0),
            DiffRow::Notes(notes) => return self.notes(draw, notes, 58.0).key(list_item_key(self.key, index)),
            DiffRow::PairNotes([old, new]) => {
                let faint = draw.palette().border_faint;
                let under = if self.changes.is_edge(index + 1) { 1.0 } else { 0.0 };
                let side = |notes: &[usize]| self.notes(draw, notes, 34.0).w_frac(0.5);
                return edged(row().w_full().items_stretch(), 0.0, under, faint)
                    .key(list_item_key(self.key, index))
                    .child(side(old).border_sides([0.0, 1.0, 0.0, 0.0], faint.color()))
                    .child(side(new));
            }
            DiffRow::Line(_) | DiffRow::Pair(_, _) | DiffRow::Fold { .. } => (el(), 0.0),
        };
        edged(col().w_full(), 1.0, under, draw.palette().hairline).child(made)
    }

    /// What is written about a line, under each other, `inset` points from the left.
    fn notes(&self, draw: &Draw<'_>, notes: &[usize], inset: f32) -> El {
        let nodes = notes.iter().filter_map(|note| self.written.at(*note));
        let places = nodes.map(|node| col().w_full().py(4.0).pr(10.0).pl(inset).child(draw.host.node(node)));
        col().w_full().children(places)
    }

    /// The way to a comment on `side` of the line at `index`, which the pointer over the line brings out.
    fn comment(&self, draw: &Draw<'_>, index: usize, side: ChangeSide) -> Option<El> {
        self.written.nodes.as_ref()?;
        let palette = draw.palette();
        let words = draw.word(Message::WorkspaceTurnComment);
        let place = row().size(17.0, 17.0).items_center().justify_center().radius(radius::XS);
        let place = raised(place.fill(palette.accent_solid.color()), draw.theme.shadows.sm)
            .child(rune::icon(&COMMENT, 10.0).color(palette.text_on_accent.color()).a11y_hidden());
        let button = self.button(draw, index, DiffPress::Comment(side), words.to_owned(), place).help(words);
        Some(el().absolute(-2.0, 1.0).group_opacity(0.0, 1.0).child(button))
    }

    /// `el`, the row at `index`, can have the keyboard, for a comment leads to its line, but no Tab stops there.
    fn reached(&self, draw: &Draw<'_>, index: usize, el: El) -> El {
        let (DiffRow::Line(line) | DiffRow::Pair(_, Some(line)) | DiffRow::Pair(Some(line), None)) =
            &self.changes.rows[index]
        else {
            return el;
        };
        if self.written.nodes.is_none() {
            return el;
        }
        let number = line.number.map(|number| number.to_string()).unwrap_or_default();
        let ring = draw.palette().focus_ring.color();
        el.label(format!("{number} {}", line.text)).focusable(true).tab_index(-1).focus_ring(2.0, -2.0, ring)
    }

    /// Something that is pressed on the row at `index`. `label` says what for.
    fn button(&self, draw: &Draw<'_>, index: usize, press: DiffPress, label: String, shown: El) -> El {
        let palette = draw.palette();
        let button = shown.key(diff_part_key(self.key, index, press)).role(Role::Button.aria()).label(label);
        button
            .focusable(true)
            // The next file begins at its edge, so the ring is drawn inside.
            .focus_ring(1.5, -1.5, palette.focus_ring.color())
            .hover_group_pointer()
            .press_on_return()
            .on_press(draw.press(UiIntent::Diff { diff: self.key, row: index, press }))
    }

    fn file(&self, draw: &Draw<'_>, index: usize, file: &DiffFile) -> El {
        let palette = draw.palette();
        let kind = file.kind.map(|kind| draw.catalog.text_or_key(kind));
        let path = format!("{}{}", file.folder, file.name);
        let label = [Some(path.as_str()), kind, Some(&counts_read(draw, file.additions, file.deletions))]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" ");
        // Two shapes: a turned one stands upright, as rune is built here.
        let ink = palette.text_muted.color();
        let points = if file.open { "M6 9.5l6 6 6-6" } else { "M9.5 18l6-6-6-6" };
        let arrow = Shape::new().stroke_svg(points, 1.2, LineCap::Round, ink).view_box(24.0, 24.0);
        let arrow =
            el().key(format!("{}:arrow", list_item_key(self.key, index))).size(12.0, 12.0).shape(arrow).a11y_hidden();
        let folder = ColorSpan::new(0, file.folder.len() as u32, palette.text_muted.color());
        let name = draw
            .line(path.clone(), TextSize::Small, Weight::Regular, palette.text_primary)
            .color_spans_shared(Rc::from([folder]))
            .help_when_truncated(path);
        let kind = kind.map(|kind| draw.label(kind, TextSize::Caption, Weight::Regular, palette.text_muted).nowrap());
        let head = row()
            .grow(1.0)
            .min_w(0.0)
            .items_center()
            .gap(8.0)
            .py(draw.inset(34.0, TextSize::Small))
            .pl(14.0)
            .pr(12.0)
            .hover_fill(palette.overlay_hover.color())
            .child(arrow)
            .child(name.grow(1.0).min_w(0.0))
            .children(kind)
            .child(counts(draw, TextSize::Caption, file.additions, file.deletions));
        let head = self.button(draw, index, DiffPress::Open, label, head).expanded(file.open);
        let whole = file.whole.then(|| {
            let words = draw.word(Message::WorkspaceTurnWholeFile);
            let glyph = rune::icon(&WHOLE, 15.0).color(palette.text_muted.color()).a11y_hidden();
            let place = row()
                .w(30.0)
                .items_center()
                .justify_center()
                .hover_fill(palette.muted_background.color())
                .child(glyph.group_color(palette.text_primary.color()));
            self.button(draw, index, DiffPress::Whole, words.to_owned(), place).help(words)
        });
        row().w_full().items_stretch().child(head).children(whole)
    }

    fn blocks(&self, draw: &Draw<'_>, index: usize, at: usize, count: usize) -> El {
        let palette = draw.palette();
        let words = |words: String| {
            let words = draw.words(words, TextSize::Micro, Weight::Regular, palette.text_muted);
            words.font_features([(*b"tnum", 1)])
        };
        // At an end the button brings the block into view again.
        let way = |press, message, glyph: &'static Icon| {
            let glyph = rune::icon(glyph, 11.0).color(palette.text_muted.color()).a11y_hidden();
            let place = row()
                .size(22.0, 22.0)
                .items_center()
                .justify_center()
                .radius(radius::SM)
                .hover_fill(palette.muted_background.color())
                .child(glyph.group_color(palette.text_primary.color()));
            self.button(draw, index, press, draw.word(message).to_owned(), place)
        };
        row()
            .w_full()
            .items_center()
            .gap(7.0)
            .py(6.0)
            .pl(14.0)
            .pr(11.0)
            .fill(palette.subtle_background.color())
            .child(words(draw.word(Message::WorkspaceTurnBlock).to_owned()))
            .child(words(format!("{} / {count}", at + 1)))
            .child(rest(7.0))
            .child(way(DiffPress::PreviousBlock, Message::WorkspaceTurnPreviousBlock, &PREVIOUS))
            .child(way(DiffPress::NextBlock, Message::WorkspaceTurnNextBlock, &NEXT))
    }

    fn note(&self, draw: &Draw<'_>, index: usize, message: &'static str) -> El {
        let palette = draw.palette();
        let said = draw.say(&ChoiceLabel::Message(message));
        let words = draw.words(said, TextSize::Caption, Weight::Regular, palette.text_muted);
        let line = wrapping_row().w_full().px(11.0).py(10.0).child(words);
        // How large it is that is too large.
        let is_large = message == Message::WorkspaceTurnTooLarge.key();
        let file = self.changes.file_of(index).filter(|_| is_large);
        line.children(file.map(|file| counts(draw, TextSize::Small, file.additions, file.deletions)))
    }

    /// The lines of a file. They stand on their tints, which are as wide as the widest of them.
    fn lines(self: &Rc<Self>, draw: &Draw<'_>, lines: &Lines, later: &Later) -> El {
        let palette = draw.palette();
        let (style, scale) = (line_style(draw), line_scale(draw));
        let column = advance("0", style);
        let FileLook { columns, digits, is_split } = self.changes.looks[lines.look];
        let digits = digits as f32 * column;
        let number = if is_split { (digits + 8.0).max(26.0) } else { (digits + 10.0).max(34.0) };
        let look = LineLook { style, scale, number };
        let (start, count, version) = (lines.rows.start, lines.rows.len(), self.changes.version);
        let list = col()
            .growth(GrowthSpec::default())
            .virtual_rows_erased_key_with(
                count,
                LINE * scale,
                {
                    let key = self.key;
                    move |_, at, emit| emit(&list_item_key(key, start + at))
                },
                {
                    let (shown, later) = (Rc::clone(self), later.clone());
                    move |_, at| later.draw(|draw| shown.line(draw, start + at, look))
                },
            )
            .virtual_rows_version(version)
            .virtual_row_heights_erased({
                let changes = Rc::clone(&self.changes);
                move |_, at| changes.height_of(start + at, scale)
            })
            .virtual_row_heights_version((version, scale.to_bits()))
            // A selection goes over the lines of a file, also those that are not made.
            .selection_group(true)
            .virtual_selection_skip_eager(true);
        let [_, key] = diff_lines_keys(self.key, start);
        let place = edged(col().w_full().key(key), lines.above, 0.0, palette.hairline).clip_fade_x_linear(0.0, 28.0);
        if is_split {
            return place.child(list.w_full());
        }
        let file = self.changes.file_of(start).map(|file| format!("{}{}", file.folder, file.name));
        place
            .role(Role::Region.aria())
            .label(file.unwrap_or_default())
            .scroll_x()
            .focusable(true)
            .focus_ring(1.5, -1.5, palette.focus_ring.color())
            .on_key_handler(pages(self.key.to_owned()))
            // The end of the widest line comes out from under the fade.
            .child(row().child(list.grow(1.0).min_w(10.0 + number + SIGN + columns as f32 * column + 28.0)))
    }

    /// A row among the lines of a file.
    fn line(&self, draw: &Draw<'_>, index: usize, look: LineLook) -> El {
        let made = match &self.changes.rows[index] {
            DiffRow::Line(line) => {
                let side = if line.kind == DiffLineTint::Removed { ChangeSide::Old } else { ChangeSide::New };
                unified(draw, line, look).hover_group().children(self.comment(draw, index, side))
            }
            DiffRow::Pair(old, new) => {
                let faint = draw.palette().border_faint;
                let half = |line: &Option<DiffLine>, of: ChangeSide| {
                    let way = line.as_ref().and_then(|_| self.comment(draw, index, of));
                    side(draw, line.as_ref(), look).hover_group().children(way)
                };
                let edge = |index: usize| if self.changes.is_edge(index) { 1.0 } else { 0.0 };
                edged(row().w_full().h_full(), edge(index), edge(index + 1), faint)
                    .child(half(old, ChangeSide::Old).border_sides([0.0, 1.0, 0.0, 0.0], faint.color()))
                    .child(half(new, ChangeSide::New))
            }
            DiffRow::Fold { count, opens } => self.fold(draw, index, *count, *opens),
            _ => el(),
        };
        let line = col().key(list_item_key(self.key, index)).w_full().h(self.changes.height_of(index, look.scale));
        self.reached(draw, index, line.child(made))
    }

    fn fold(&self, draw: &Draw<'_>, index: usize, count: usize, opens: bool) -> El {
        let palette = draw.palette();
        let said = draw.word(Message::WorkspaceTurnUnfold).replace("{count}", &count.to_string());
        let glyph = rune::icon(&UNFOLD, 11.0).color(palette.text_muted.color()).a11y_hidden();
        let words = draw.label(said.clone(), TextSize::Micro, Weight::Regular, palette.text_muted).nowrap();
        let words = words.font_features([(*b"tnum", 1)]);
        let lit = |part: El| if opens { part.group_color(palette.text_primary.color()) } else { part };
        let bar = row()
            .w_full()
            .h_full()
            .items_center()
            .gap(8.0)
            .px(14.0)
            .fill(palette.subtle_background.color())
            .child(lit(glyph))
            .child(lit(words));
        let bar = self.button(draw, index, DiffPress::Open, said, bar);
        if opens { bar } else { bar.disabled(true).opacity(0.6) }
    }
}

/// `place` with lines as thick as `above` and `under`, which its content stands between.
fn edged(place: El, above: f32, under: f32, line: Swatch) -> El {
    place.pt(above).pb(under).border_sides([above, 0.0, under, 0.0], line.color())
}

/// What the lines of one file have in common.
#[derive(Clone, Copy)]
struct LineLook {
    style: TextStyle,
    scale: f32,
    /// How wide the column of the numbers is.
    number: f32,
}

/// How wide the column of the signs is.
const SIGN: f32 = 14.0;

impl LineLook {
    /// The number of `line`, `gap` points before what follows it. It is not copied with the line.
    fn number(&self, draw: &Draw<'_>, line: &DiffLine, gap: f32) -> El {
        let number = line.number.map(|number| number.to_string()).unwrap_or_default();
        let number = rune::text(number).font(self.style).color(draw.palette().text_disabled.color());
        row().w(self.number).shrink_by(0.0).justify_end().pr(gap).a11y_hidden().child(number)
    }

    fn words(&self, draw: &Draw<'_>, line: &DiffLine) -> El {
        coloured_line(&line.text, std::iter::empty(), self.style, TAB, draw.palette()).selectable(true).grow(1.0)
    }
}

fn tint(draw: &Draw<'_>, kind: DiffLineTint) -> Option<Swatch> {
    match kind {
        DiffLineTint::Same => None,
        DiffLineTint::Added => Some(draw.palette().success.surface),
        DiffLineTint::Removed => Some(draw.palette().danger.surface),
    }
}

fn filled(place: El, fill: Option<Swatch>) -> El {
    match fill {
        Some(fill) => place.fill(fill.color()),
        None => place,
    }
}

/// A line where one side stands under the other: with its sign before it.
fn unified(draw: &Draw<'_>, line: &DiffLine, look: LineLook) -> El {
    let sign = match line.kind {
        DiffLineTint::Same => "",
        DiffLineTint::Added => "+",
        DiffLineTint::Removed => "\u{2212}",
    };
    let sign = rune::text(sign).font(look.style).color(draw.palette().text_primary.color());
    let place = filled(row().w_full().h_full().items_center().px(10.0), tint(draw, line.kind));
    place
        .child(look.number(draw, line, 10.0))
        .child(row().w(SIGN).shrink_by(0.0).child(sign))
        .child(look.words(draw, line))
}

/// One side of a pair. What has no room there is cut; a side without the line is striped.
fn side(draw: &Draw<'_>, line: Option<&DiffLine>, look: LineLook) -> El {
    let place = row().h_full().w_frac(0.5).items_center().clip_x();
    let Some(line) = line else {
        let stripes = draw.palette().muted_background.color();
        return place.pixels_tile(&STRIPES, [STRIPE_TILE, STRIPE_TILE]).pixels_tint(stripes);
    };
    let place = filled(place.px(8.0), tint(draw, line.kind));
    place.child(look.number(draw, line, 8.0)).child(look.words(draw, line))
}

/// The stripes of a side without the line: every five points one of a point, from the top left down to the
/// right.
static STRIPES: LazyLock<Pixels> = LazyLock::new(|| {
    const SIDE: usize = 64;
    // How much of the pixel the stripe covers, a quarter of its width at a time.
    let covered = |x: usize, y: usize| {
        let inside = |part: usize| {
            let across = (x as f32 + (part as f32 + 0.5) / 4.0 - y as f32) / SIDE as f32;
            across.rem_euclid(1.0) * 5.0 >= 4.0
        };
        (0..4).filter(|part| inside(*part)).count() as f32 / 4.0
    };
    let places = (0..SIDE).flat_map(|y| (0..SIDE).map(move |x| (x, y)));
    let rgba: Vec<u8> = places.flat_map(|(x, y)| [255, 255, 255, (covered(x, y) * 255.0) as u8]).collect();
    Pixels::from_rgba(SIDE as u32, SIDE as u32, rgba)
});

/// How wide and high the piece is that is repeated: five points across the stripes.
const STRIPE_TILE: f32 = 5.0 * std::f32::consts::SQRT_2;

/// How many lines came and went, each in its colour, a figure under a figure.
pub(super) fn counts(draw: &Draw<'_>, size: TextSize, additions: u32, deletions: u32) -> El {
    let palette = draw.palette();
    let count = |words: String, ink: Swatch| {
        draw.label(words, size, Weight::Regular, ink).nowrap().font_features([(*b"tnum", 1)])
    };
    let came = (additions > 0 || deletions == 0).then(|| count(diff_count(additions, 0), palette.success.on_surface));
    let went = (deletions > 0).then(|| count(diff_count(0, deletions), palette.danger.on_surface));
    let said = counts_read(draw, additions, deletions);
    row().role(Role::Text.aria()).label(said).shrink_by(0.0).items_center().gap(6.0).children(came).children(went)
}

/// How many lines came and went, as it is read out.
fn counts_read(draw: &Draw<'_>, additions: u32, deletions: u32) -> String {
    let words = draw.word(Message::WorkspaceTurnCounts);
    words.replace("{added}", &additions.to_string()).replace("{removed}", &deletions.to_string())
}

/// The head over the files a turn changed, which a [`Node::Diff`](crate::Node::Diff) shows: how many they
/// are, how many lines came and went, how the lines are shown, and the button for all files.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ChangesHead {
    pub key: NodeKey,
    pub files: usize,
    pub additions: u32,
    pub deletions: u32,
    pub(crate) sides: Option<Segmented>,
    pub all: Option<(UiIntent, bool)>,
}

impl ChangesHead {
    pub fn new(key: impl Into<NodeKey>, files: usize, additions: u32, deletions: u32) -> ChangesHead {
        ChangesHead { key: key.into(), files, additions, deletions, sides: None, all: None }
    }

    /// The choice between lines under each other (index 0) and side by side (1), which arrives with `key`.
    #[must_use]
    pub fn sides(mut self, key: impl Into<ListKey>, is_split: bool, has_room: bool) -> ChangesHead {
        let ways = [Item::new(Message::WorkspaceTurnUnified), Item::new(Message::WorkspaceTurnSplit).enabled(has_room)];
        let sides = Segmented::new(key, Message::WorkspaceTurnLayout, ways, usize::from(is_split));
        self.sides = Some(sides.quiet());
        self
    }

    with! {
        /// What the button for all files sends, and whether they are all open, so that it closes them.
        fn all(press: impl Into<UiIntent>, is_open: bool) => all = Some((press.into(), is_open));
    }
}

/// The key of the button for all files of the [`ChangesHead`] keyed `key`.
pub fn all_files_key(key: &str) -> String {
    format!("{key}:all")
}

impl Part for ChangesHead {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Group
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        self.sides.iter().for_each(|sides| sides.facts(tell));
        tell(Fact::Sends(self.all.map(|(press, _)| press)));
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let words =
            |words: String, weight: Weight, ink: Swatch| draw.words(words, TextSize::Small, weight, ink).nowrap();
        let title = draw.word(Message::WorkspaceTurnLabel);
        let files = draw.word(Message::WorkspaceTurnFiles).replace("{count}", &self.files.to_string());
        let all = self.all.map(|(press, is_open)| {
            let message = if is_open { Message::WorkspaceTurnCollapseAll } else { Message::WorkspaceTurnExpandAll };
            let said = draw.word(message);
            let glyph = rune::icon(&UNFOLD_ALL, 12.0).color(palette.text_muted.color()).a11y_hidden();
            let button = row()
                .key(all_files_key(&self.key))
                .role(Role::Button.aria())
                .label(said)
                .focusable(true)
                .size(24.0, 24.0)
                .items_center()
                .justify_center()
                .radius(radius::SM)
                .hover_group_pointer()
                .hover_fill(palette.muted_background.color())
                .child(glyph.group_color(palette.text_primary.color()));
            ringed(button, palette).help(said).press_on_return().on_press(draw.press(press))
        });
        wrapping_row()
            .key(&*self.key)
            .role(Role::Group.aria())
            .label(title)
            .w_full()
            .min_h(40.0)
            .gap(8.0)
            .pl(16.0)
            .pr(12.0)
            .child(words(title.to_owned(), Weight::Medium, palette.text_primary))
            .child(words(files, Weight::Regular, palette.text_muted))
            .child(counts(draw, TextSize::Small, self.additions, self.deletions))
            .child(rest(8.0))
            .children(self.sides.as_ref().map(|sides| sides.draw(draw)))
            .children(all)
    }
}
