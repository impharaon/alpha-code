//! Formulas, diagrams and the pictures of an answer. The page says which it shows and how near they are to being
//! seen; somebody outside of it draws the first two and loads the third, and says when one is there. Meanwhile the
//! source of a drawing stands in its place, and nothing in that of a picture.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

use rune::{El, IntersectionSpec};

use super::Memory;
use super::draw::Picture;

/// How many of the blocks of a text with something to draw are drawn ahead of those that are seen, on either side.
const AHEAD: usize = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DrawingKind {
    /// A formula between the words of a line.
    Line,
    /// A formula on lines of its own.
    Apart,
    /// A diagram in the language of Mermaid.
    Diagram,
    /// A picture between the words, whose source is its address. It is as large as it has pixels.
    Picture,
}

/// What is to be drawn, and all that its picture depends on.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Drawing {
    pub kind: DrawingKind,
    pub source: Arc<str>,
    /// The size of the letters around a formula, in hundredths of a point.
    pub size: u16,
    /// The colour of a formula.
    pub ink: [u8; 3],
    /// Whether a diagram is in the colours for a dark window.
    pub is_dark: bool,
    /// How wide its place is, in points: a formula goes on in the next line there, and of a diagram that is wider
    /// no more pixels are asked for than the place has.
    pub width: Option<u16>,
    /// How many pixels a point has, in hundredths.
    pub scale: u16,
}

/// A drawing that is there. The sizes are in points.
#[derive(Clone, Debug, PartialEq)]
pub struct Drawn {
    pub width: f32,
    pub height: f32,
    /// How much of the height is above the line the letters stand on.
    pub ascent: f32,
    /// The picture is so much larger on every side.
    pub margin: f32,
    /// `None` while its pixels are away: it keeps its place. Of one that moves it is the picture that stands still.
    pub picture: Option<Picture>,
    /// What is played in its place where it moves.
    pub film: Option<Film>,
}

/// A picture that moves.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Film {
    /// Its file: a GIF, a WebP or a PNG.
    pub file: Arc<[u8]>,
    /// How many bytes of pixels there may be of it at a time. Where all of its pictures take more, only those are made
    /// that are next.
    pub held: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub enum DrawingState {
    Awaited,
    Drawn(Drawn),
    /// What is wrong with the source, in the words of the library that draws it. The file of a picture is none.
    Refused(Arc<str>),
    /// It could not be drawn, and is not tried again.
    Lost,
    /// What draws it could not be started, or the file of a picture did not come.
    Unloaded,
}

/// How near somebody is to seeing a drawing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Sight {
    #[default]
    Away,
    Near,
    OnScreen,
}

/// Who draws for a window.
pub trait Drawings {
    /// What there is of `drawing` now. It is drawn once somebody who [sees](Self::see) it is near.
    fn find(&self, drawing: &Drawing) -> DrawingState;
    /// `viewer` shows `drawings` and nothing else, and is so near to being seen.
    fn see(&self, viewer: &str, drawings: &[Drawing], sight: Sight);
    /// `viewer` is gone.
    fn leave(&self, viewer: &str);
    /// A number that is larger after something changed for a viewer whose name begins with `viewers`.
    fn news(&self, viewers: &str) -> u64;
}

/// What the texts of a window have to be drawn.
#[derive(Default)]
pub(crate) struct Board {
    drawings: Option<Rc<dyn Drawings>>,
    /// How many pixels a point has in the window, in hundredths.
    density: u16,
    /// The blocks with something to draw, by their text and their place in it.
    texts: BTreeMap<String, BTreeMap<usize, Shown>>,
    /// The news of the window when it was drawn last.
    told: u64,
}

struct Shown {
    drawings: Rc<[Drawing]>,
    is_on_screen: bool,
    sight: Option<Sight>,
}

/// The name a block goes by.
pub(super) fn block_key(text: &str, index: usize) -> String {
    format!("{text}:block{index}")
}

impl Board {
    pub fn draw_with(&mut self, drawings: Rc<dyn Drawings>) {
        self.drawings = Some(drawings);
    }

    pub fn set_density(&mut self, pixels: f32) {
        self.density = (pixels * 100.0).round().clamp(100.0, 800.0) as u16;
    }

    pub fn density(&self) -> u16 {
        self.density.max(100)
    }

    /// What there is of `drawing`; `None` where nobody draws.
    pub fn find(&self, drawing: &Drawing) -> Option<DrawingState> {
        self.drawings.as_ref().map(|drawings| drawings.find(drawing))
    }

    pub fn news(&self, viewers: &str) -> u64 {
        self.drawings.as_ref().map_or(0, |drawings| drawings.news(viewers))
    }

    pub fn redrawn(&mut self) {
        self.told = self.news("");
    }

    /// Whether something was drawn since the window was.
    pub fn is_stale(&self) -> bool {
        self.news("") > self.told
    }

    /// The block `index` of `text` shows `drawings`, and is on the screen, or as before if nobody says so.
    fn show(&mut self, text: &str, index: usize, drawings: &Rc<[Drawing]>, is_on_screen: Option<bool>) {
        if drawings.is_empty() && !self.texts.contains_key(text) {
            return;
        }
        let blocks = self.texts.entry(text.to_owned()).or_default();
        if drawings.is_empty() {
            if blocks.remove(&index).is_some()
                && let Some(board) = &self.drawings
            {
                board.leave(&block_key(text, index));
            }
        } else {
            let new = || Shown { drawings: Rc::clone(drawings), is_on_screen: false, sight: None };
            let shown = blocks.entry(index).or_insert_with(new);
            if shown.drawings != *drawings {
                (shown.drawings, shown.sight) = (Rc::clone(drawings), None);
            }
            shown.is_on_screen = is_on_screen.unwrap_or(shown.is_on_screen);
        }
        self.look_again(text);
    }

    /// The block is gone from the page.
    fn leave(&mut self, text: &str, index: usize) {
        self.show(text, index, &Rc::from([]), None);
    }

    /// Says of every block of `text` how near it is now, where that is news.
    fn look_again(&mut self, text: &str) {
        let Some(blocks) = self.texts.get_mut(text) else { return };
        let seen: Vec<bool> = blocks.values().map(|shown| shown.is_on_screen).collect();
        for (at, (index, shown)) in blocks.iter_mut().enumerate() {
            let around = &seen[at.saturating_sub(AHEAD)..(at + AHEAD + 1).min(seen.len())];
            let sight = match shown.is_on_screen {
                true => Sight::OnScreen,
                false if around.contains(&true) => Sight::Near,
                false => Sight::Away,
            };
            if shown.sight.replace(sight) != Some(sight)
                && let Some(drawings) = &self.drawings
            {
                drawings.see(&block_key(text, *index), &shown.drawings, sight);
            }
        }
        if blocks.is_empty() {
            self.texts.remove(text);
        }
    }
}

/// `block`, the block `index` of `text`, which shows `drawings`. They are asked for as it comes into view.
pub(super) fn watched(memory: &Memory, text: &str, index: usize, drawings: Vec<Drawing>, block: El) -> El {
    let board: Rc<RefCell<Board>> = memory.board();
    let drawings: Rc<[Drawing]> = drawings.into();
    board.borrow_mut().show(text, index, &drawings, None);
    if drawings.is_empty() {
        return block;
    }
    let (left, text) = ((Rc::clone(&board), text.to_owned()), text.to_owned());
    let seen = move |entry: rune::IntersectionEntry, tx: &mut rune::Tx| {
        board.borrow_mut().show(&text, index, &drawings, Some(entry.is_intersecting));
        tx.live_only();
    };
    block.on_intersection_any(IntersectionSpec::new(), seen).on_unmount_any(move |tx| {
        let (board, text) = &left;
        board.borrow_mut().leave(text, index);
        tx.live_only();
    })
}
