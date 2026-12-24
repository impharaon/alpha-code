//! Changed files with their lines, as the published desktop reviews a turn (`session-rail/review`): a head
//! for every file, its changed blocks on their tints, and the unchanged runs between them folded. Long
//! ones cost no more than short ones, because only the rows in view are made.

use std::borrow::Cow;
use std::rc::Rc;
use std::sync::Arc;

use rune::{Cursor, El, GrowthSpec, col, el, row, text};

use crate::render::{UiIntent, list_item_key};
use crate::{DesktopTheme, I18nCatalog, Message, Role, Swatch};

/// One row of a [`Node::Diff`](crate::Node::Diff).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiffRow {
    File(DiffFile),
    /// Which of the changed blocks of the file above was gone to last, and the ways to the next ones.
    Blocks {
        at: usize,
        count: usize,
    },
    Line(DiffLine),
    /// The same place before and after, side by side.
    Pair(Option<DiffLine>, Option<DiffLine>),
    /// `count` unchanged lines that are not shown.
    Fold {
        count: usize,
        opens: bool,
    },
    /// Why the file above has no lines here.
    Note {
        message: &'static str,
    },
}

impl DiffRow {
    /// The message key the row shows, when it is one the row was given.
    pub(crate) const fn message_key(&self) -> Option<&'static str> {
        match self {
            Self::File(file) => file.kind,
            Self::Note { message } => Some(message),
            Self::Blocks { .. } | Self::Line(_) | Self::Pair(_, _) | Self::Fold { .. } => None,
        }
    }
}

/// The head of a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffFile {
    /// The folder with its last separator, or nothing.
    pub folder: Arc<str>,
    pub name: Arc<str>,
    /// What happened to the file, when that is not just a change of its lines.
    pub kind: Option<&'static str>,
    pub additions: u32,
    pub deletions: u32,
    pub open: bool,
    /// There is a file to be looked at as a whole.
    pub whole: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: DiffLineTint,
    /// Its number on its side.
    pub number: Option<u32>,
    pub text: Arc<str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DiffLineTint {
    Same,
    Added,
    Removed,
}

/// What was pressed on a row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DiffPress {
    /// The head of a file, or a fold.
    Open,
    /// The whole file.
    Whole,
    PreviousBlock,
    NextBlock,
}

impl DiffPress {
    /// The end of the key of what is pressed.
    pub const fn part(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Whole => "whole",
            Self::PreviousBlock => "previous",
            Self::NextBlock => "next",
        }
    }
}

/// Key of a part of the row at `index` of the [`Node::Diff`](crate::Node::Diff) keyed `key`.
pub fn diff_part_key(key: &str, index: usize, press: DiffPress) -> String {
    format!("{}:{}", list_item_key(key, index), press.part())
}

/// How many lines came and went, as the heads and the summary write it.
pub fn diff_count(additions: u32, deletions: u32) -> String {
    match (additions, deletions) {
        (0, 1..) => format!("−{deletions}"),
        (_, 0) => format!("+{additions}"),
        (_, _) => format!("+{additions} −{deletions}"),
    }
}

/// Room of a line number and of the sign before a line, in body font sizes.
const NUMBER_EMS: f32 = 2.6;
const SIGN_EMS: f32 = 1.0;

struct Parts<F> {
    key: &'static str,
    rows: Arc<[DiffRow]>,
    theme: DesktopTheme,
    catalog: I18nCatalog,
    dispatch: Rc<F>,
}

/// The rows of a diff inside the scrolling page around it.
pub(crate) fn diff_rows<S, F>(
    key: &'static str,
    label: &str,
    rows: &Arc<[DiffRow]>,
    theme: &DesktopTheme,
    catalog: &I18nCatalog,
    dispatch: &Rc<F>,
) -> El
where
    S: 'static,
    F: Fn(&mut S, UiIntent) + 'static,
{
    let parts = Parts { key, rows: Arc::clone(rows), theme: *theme, catalog: *catalog, dispatch: Rc::clone(dispatch) };
    let placed = Rc::clone(dispatch);
    let height = line_height(theme);
    let list = col()
        .key(format!("{key}:rows"))
        .role(Role::List.aria())
        .label(label.to_owned())
        .w_full()
        .growth(GrowthSpec::default())
        .virtual_rows(
            rows.len(),
            height,
            move |_: &S, index| Cow::Owned(list_item_key(key, index)),
            move |_: &S, index| parts.row(index),
        );
    // Its width decides whether two sides have room.
    col().key(key).w_full().child(list).on_layout(move |state: &mut S, [x, y, width, height]| {
        let [x, y, width, height] = [x, y, width, height].map(|length| length.round() as i32);
        let size = |length: i32| u32::try_from(length).unwrap_or_default();
        placed(state, UiIntent::Placed { region: key, x, y, width: size(width), height: size(height) });
    })
}

fn line_height(theme: &DesktopTheme) -> f32 {
    (theme.typography.label * 1.6).round()
}

impl<F> Parts<F> {
    fn row<S>(&self, index: usize) -> El
    where
        S: 'static,
        F: Fn(&mut S, UiIntent) + 'static,
    {
        let Some(shown) = self.rows.get(index) else { return el() };
        let made = match shown {
            DiffRow::File(file) => self.file(index, file),
            DiffRow::Blocks { at, count } => self.blocks(index, *at, *count),
            DiffRow::Line(line) => self.line(Some(line), true),
            DiffRow::Pair(old, new) => row().w_full().children([old, new].map(|side| {
                let edge = self.theme.palette.border.color();
                self.line(side.as_ref(), false).w(0.0).grow(1.0).min_w(0.0).border(0.5, edge)
            })),
            DiffRow::Fold { count, opens } => self.fold(index, *count, *opens),
            DiffRow::Note { message } => row()
                .w_full()
                .padding(self.theme.space(2))
                .child(self.said(self.catalog.text_or_key(message), self.theme.palette.text_muted)),
        };
        col().key(list_item_key(self.key, index)).role(Role::ListItem.aria()).w_full().child(made)
    }

    fn said(&self, words: &str, ink: Swatch) -> El {
        let type_scale = &self.theme.typography;
        text(words.to_owned()).font(type_scale.regular(type_scale.label)).color(ink.color())
    }

    /// Something that is pressed. `label` says what for.
    fn button<S>(&self, index: usize, press: DiffPress, label: String, enabled: bool, shown: El) -> El
    where
        S: 'static,
        F: Fn(&mut S, UiIntent) + 'static,
    {
        let button = shown
            .key(diff_part_key(self.key, index, press))
            .role(Role::Button.aria())
            .label(label)
            .focusable(true)
            .disabled(!enabled)
            .hover_fill(self.theme.palette.muted_background.color());
        if !enabled {
            return button;
        }
        let (diff, dispatch) = (self.key, Rc::clone(&self.dispatch));
        button.cursor(Cursor::Pointer).on_press(move |state: &mut S| {
            dispatch(state, UiIntent::Diff { diff, row: index, press });
        })
    }

    fn file<S>(&self, index: usize, file: &DiffFile) -> El
    where
        S: 'static,
        F: Fn(&mut S, UiIntent) + 'static,
    {
        let palette = &self.theme.palette;
        let kind = file.kind.map(|kind| self.catalog.text_or_key(kind).to_owned());
        let label = [Some(format!("{}{}", file.folder, file.name)), kind.clone()].into_iter().flatten();
        let label = label.chain([diff_count(file.additions, file.deletions)]).collect::<Vec<_>>().join(" ");
        let mut head = row()
            .w_full()
            .min_w(0.0)
            .items_center()
            .gap(self.theme.space(2))
            .py(self.theme.space(2))
            .px(self.theme.space(2))
            .child(self.said(if file.open { "▾" } else { "▸" }, palette.text_muted).a11y_hidden())
            .child(
                row()
                    .grow(1.0)
                    .min_w(0.0)
                    .child(self.said(&file.folder, palette.text_muted).shrink().wrap())
                    .child(self.said(&file.name, palette.text_primary).shrink().wrap())
                    .a11y_hidden(),
            );
        if let Some(kind) = kind {
            head = head.child(self.said(&kind, palette.text_muted).a11y_hidden());
        }
        if file.additions > 0 || file.deletions == 0 {
            head = head.child(self.said(&diff_count(file.additions, 0), palette.success.on_surface).a11y_hidden());
        }
        if file.deletions > 0 {
            head = head.child(self.said(&diff_count(0, file.deletions), palette.danger.on_surface).a11y_hidden());
        }
        let head = self.button(index, DiffPress::Open, label, true, head.grow(1.0)).expanded(file.open);
        let mut shown = row().w_full().items_center().border(0.5, palette.border.color()).child(head);
        if file.whole {
            let words = self.catalog.text(Message::WorkspaceTurnWholeFile);
            let whole = el().padding(self.theme.space(2)).child(self.said(words, palette.text_secondary).a11y_hidden());
            shown = shown.child(self.button(index, DiffPress::Whole, words.to_owned(), true, whole));
        }
        shown
    }

    fn blocks<S>(&self, index: usize, at: usize, count: usize) -> El
    where
        S: 'static,
        F: Fn(&mut S, UiIntent) + 'static,
    {
        let palette = &self.theme.palette;
        let place = format!("{} {} / {count}", self.catalog.text(Message::WorkspaceTurnBlock), at + 1);
        let way = |press, message, sign: &str, enabled| {
            let sign = self.said(sign, if enabled { palette.text_secondary } else { palette.text_disabled });
            let shown = el().padding(self.theme.space(1)).child(sign.a11y_hidden());
            self.button(index, press, self.catalog.text(message).to_owned(), enabled, shown)
        };
        row()
            .w_full()
            .items_center()
            .gap(self.theme.space(2))
            .px(self.theme.space(2))
            .fill(palette.muted_background.color())
            .child(self.said(&place, palette.text_muted).grow(1.0))
            .child(way(DiffPress::PreviousBlock, Message::WorkspaceTurnPreviousBlock, "↑", at > 0))
            .child(way(DiffPress::NextBlock, Message::WorkspaceTurnNextBlock, "↓", at + 1 < count))
    }

    fn fold<S>(&self, index: usize, count: usize, opens: bool) -> El
    where
        S: 'static,
        F: Fn(&mut S, UiIntent) + 'static,
    {
        let palette = &self.theme.palette;
        let words = self.catalog.text(Message::WorkspaceTurnUnfold).replace("{count}", &count.to_string());
        let shown = row()
            .w_full()
            .justify_center()
            .py(self.theme.space(1))
            .fill(palette.muted_background.color())
            .child(self.said(&words, palette.text_muted).a11y_hidden());
        self.button(index, DiffPress::Open, words, opens, shown)
    }

    /// A line on its tint. `signed` puts its sign before it, for where one side stands under the other.
    fn line(&self, line: Option<&DiffLine>, signed: bool) -> El {
        let (palette, type_scale) = (&self.theme.palette, &self.theme.typography);
        let shown = row().w_full().min_h(line_height(&self.theme)).items_start();
        let Some(line) = line else { return shown.fill(palette.muted_background.color()) };
        let written =
            |words: String, ink: Swatch| text(words).font(type_scale.code(type_scale.label)).color(ink.color());
        let ems = |count: f32| count * type_scale.label;
        let number = written(line.number.map(|at| at.to_string()).unwrap_or_default(), palette.text_disabled);
        let mut shown = shown.px(self.theme.space(2)).child(
            row().w(ems(NUMBER_EMS)).justify_end().pr(ems(0.8)).child(number.selection_enabled(false).a11y_hidden()),
        );
        let (fill, sign) = match line.kind {
            DiffLineTint::Same => (None, " "),
            DiffLineTint::Added => (Some(palette.success.surface), "+"),
            DiffLineTint::Removed => (Some(palette.danger.surface), "−"),
        };
        if signed {
            let sign = written(sign.to_owned(), palette.text_primary);
            shown = shown.child(el().w(ems(SIGN_EMS)).child(sign));
        }
        shown = shown.child(written(line.text.to_string(), palette.text_primary).grow(1.0).min_w(0.0).shrink().wrap());
        match fill {
            Some(fill) => shown.fill(fill.color()),
            None => shown,
        }
    }
}
