//! What the components of one window remember between frames and no page has to know: which popup is
//! open, which group is folded, how far a knob was dragged.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::{Rc, Weak};
use std::sync::Arc;

use rune::{LiveText, PasteContentHandler, StateAccess, Tx};

use super::ChatScroll;
use super::changes::{Changes, Notes, Written};
use super::clock::{Clock, Says};
use super::code::Document;
use super::drawings::{Board, Drawing, DrawingState};
use crate::DiffRow;
use crate::render::UiIntent;

/// The way a press leaves the page.
pub(crate) type Send = Rc<dyn Fn(StateAccess<'_>, UiIntent)>;

/// The memory of one window. Cloning shares it.
#[derive(Clone, Default)]
pub(crate) struct Memory(Rc<RefCell<Held>>);

#[derive(Default)]
struct Held {
    /// The open popups by the key of the control they belong to, with the place of one that opened at the
    /// pointer.
    open: BTreeMap<String, Option<[f32; 2]>>,
    /// Groups the user folded or unfolded, by their key.
    unfolded: BTreeMap<String, bool>,
    /// The number a knob is dragged to while the page still has the old one.
    dragged: BTreeMap<String, i32>,
    /// How large a drawing in an answer is drawn, in hundredths of its size.
    zoomed: BTreeMap<String, u16>,
    /// The bar of a chart the pointer is over.
    pointed: BTreeMap<String, usize>,
    /// What is typed into a number and not yet given to the page.
    typed: BTreeMap<String, String>,
    /// How wide things were laid out: a control whose list is as wide as it is, the cells of a table.
    widths: BTreeMap<String, f32>,
    /// The column a table is sorted by, and whether from the last to the first.
    sorted: BTreeMap<String, (usize, bool)>,
    /// The copy buttons that say so, with a digest of what they copied: another text may get the same key.
    copied: BTreeMap<String, u64>,
    /// The files that are shown, made ready line by line.
    documents: BTreeMap<String, Rc<Document>>,
    /// The changed files that are shown, made ready row by row.
    changes: BTreeMap<String, (Rc<Changes>, Rc<Written>)>,
    /// How the chats are scrolled, by the page they stand on.
    chats: BTreeMap<String, Rc<RefCell<ChatScroll>>>,
    clock: Clock,
    /// The way a press leaves the page, for what stays while the page is made again. What stays holds it: the
    /// way out of a popup holds this memory.
    senders: BTreeMap<String, Weak<RefCell<Send>>>,
    /// What the window does with what is pasted.
    paste: Option<PasteContentHandler>,
    /// The formulas and diagrams in its answers. What becomes of one is not up to the rest of the memory.
    board: Rc<RefCell<Board>>,
}

thread_local! {
    /// The memory of a page that is drawn without a window.
    static LOOSE: Memory = Memory::default();
}

impl Memory {
    /// The memory of a page drawn without a window: a test, a picture.
    pub fn loose() -> Memory {
        LOOSE.with(Memory::clone)
    }

    pub fn hear_paste(&self, handler: PasteContentHandler) {
        self.0.borrow_mut().paste = Some(handler);
    }

    /// What the window does with what is pasted.
    pub fn paste(&self) -> Option<PasteContentHandler> {
        self.0.borrow().paste.clone()
    }

    pub fn board(&self) -> Rc<RefCell<Board>> {
        Rc::clone(&self.0.borrow().board)
    }

    /// What there is of `drawing`; `None` where nobody draws.
    pub fn find(&self, drawing: &Drawing) -> Option<DrawingState> {
        self.board().borrow().find(drawing)
    }

    /// How many pixels a point has in the window, in hundredths.
    pub fn density(&self) -> u16 {
        self.board().borrow().density()
    }

    pub fn is_open(&self, key: &str) -> bool {
        self.0.borrow().open.contains_key(key)
    }

    /// Whether any popup is open.
    pub fn has_popup(&self) -> bool {
        !self.0.borrow().open.is_empty()
    }

    /// Where the pointer was when the popup of `key` opened, if it opened at the pointer.
    pub fn opened_at(&self, key: &str) -> Option<[f32; 2]> {
        self.0.borrow().open.get(key).copied().flatten()
    }

    pub fn open(&self, key: &str, at: Option<[f32; 2]>) {
        self.0.borrow_mut().open.insert(key.to_owned(), at);
    }

    pub fn close(&self, key: &str) {
        self.0.borrow_mut().open.remove(key);
    }

    /// `key` was laid out so wide. Whether that is news.
    pub fn measure(&self, key: &str, width: f32) -> bool {
        self.0.borrow_mut().widths.insert(key.to_owned(), width) != Some(width)
    }

    /// How wide `key` was laid out; 0 before it was.
    pub fn width_of(&self, key: &str) -> f32 {
        self.0.borrow().widths.get(key).copied().unwrap_or_default()
    }

    /// Whether the group `key` is unfolded: as the user left it, or `at_first`.
    pub fn is_unfolded(&self, key: &str, at_first: bool) -> bool {
        self.0.borrow().unfolded.get(key).copied().unwrap_or(at_first)
    }

    pub fn unfold(&self, key: &str, is_unfolded: bool) {
        self.0.borrow_mut().unfolded.insert(key.to_owned(), is_unfolded);
    }

    /// The column the table `key` is sorted by, and whether from the last to the first.
    pub fn sorted(&self, key: &str) -> Option<(usize, bool)> {
        self.0.borrow().sorted.get(key).copied()
    }

    pub fn sort(&self, key: &str, by: Option<(usize, bool)>) {
        let mut held = self.0.borrow_mut();
        match by {
            Some(by) => held.sorted.insert(key.to_owned(), by),
            None => held.sorted.remove(key),
        };
    }

    /// How large the drawing `key` is drawn, in hundredths of its size.
    pub fn zoom_of(&self, key: &str) -> u16 {
        self.0.borrow().zoomed.get(key).copied().unwrap_or(100)
    }

    pub fn zoom(&self, key: &str, hundredths: u16) {
        self.0.borrow_mut().zoomed.insert(key.to_owned(), hundredths);
    }

    /// Whether the button `key` copied the words with this digest a moment ago.
    pub fn is_copied(&self, key: &str, digest: u64) -> bool {
        self.0.borrow().copied.get(key) == Some(&digest)
    }

    pub fn copied(&self, key: &str, digest: Option<u64>) {
        let mut held = self.0.borrow_mut();
        match digest {
            Some(digest) => held.copied.insert(key.to_owned(), digest),
            None => held.copied.remove(key),
        };
    }

    /// A digest of what things in `key` are drawn by besides what the page gave: which button says that it
    /// copied, how a table is sorted and how wide its cells are, how large a drawing is and which of its bars is
    /// under the pointer, and what there is of its formulas and diagrams.
    pub fn digest_in(&self, key: &str) -> u64 {
        fn within<'a, T>(all: &'a BTreeMap<String, T>, key: &'a str) -> impl Iterator<Item = (&'a String, &'a T)> {
            all.range(key.to_owned()..).take_while(move |(name, _)| name.starts_with(key))
        }
        let held = self.0.borrow();
        let mut digest = DefaultHasher::new();
        within(&held.copied, key).for_each(|copied| copied.hash(&mut digest));
        within(&held.sorted, key).for_each(|sorted| sorted.hash(&mut digest));
        within(&held.zoomed, key).for_each(|zoomed| zoomed.hash(&mut digest));
        within(&held.pointed, key).for_each(|pointed| pointed.hash(&mut digest));
        within(&held.widths, key).for_each(|(name, width)| (name, width.to_bits()).hash(&mut digest));
        held.board.borrow().news(key).hash(&mut digest);
        digest.finish()
    }

    /// The file `key` shows, made ready once for as long as it is the same.
    pub fn document(&self, key: &str, source: &Arc<str>, language: Option<&str>) -> Rc<Document> {
        let mut held = self.0.borrow_mut();
        match held.documents.get(key) {
            Some(document) if document.is_of(source, language) => Rc::clone(document),
            _ => {
                let document = Rc::new(Document::new(source, language));
                held.documents.insert(key.to_owned(), Rc::clone(&document));
                document
            }
        }
    }

    pub fn forget_document(&self, key: &str) {
        self.0.borrow_mut().documents.remove(key);
    }

    /// The changes `key` shows and what is written in them, made ready once for as long as they are the same.
    pub fn changes(&self, key: &str, rows: &Arc<[DiffRow]>, notes: Notes<'_>) -> (Rc<Changes>, Rc<Written>) {
        let mut held = self.0.borrow_mut();
        let (changes, written) = match held.changes.remove(key) {
            Some((changes, written)) => {
                let changes = if changes.is_of(rows) { changes } else { Rc::new(changes.next(rows)) };
                let written = if written.is_of(notes) { written } else { Rc::new(written.next(notes)) };
                (changes, written)
            }
            None => (Rc::new(Changes::new(rows, 0)), Rc::new(Written::new(notes, 0))),
        };
        held.changes.insert(key.to_owned(), (Rc::clone(&changes), Rc::clone(&written)));
        (changes, written)
    }

    pub fn forget_changes(&self, key: &str) {
        self.0.borrow_mut().changes.remove(key);
    }

    /// The window is drawn again, at `now`.
    pub fn redrawn(&self, now: i64) {
        self.board().borrow_mut().redrawn();
        self.0.borrow_mut().clock.redrawn(now);
    }

    /// The words `key`, which say how long something goes on since `since`.
    pub fn clock(&self, key: &str, since: i64, says: Says) -> LiveText {
        self.0.borrow_mut().clock.words(key, since, says)
    }

    /// Lets the words that say how long something goes on go on.
    pub fn go_on(&self, tx: &mut Tx) {
        self.0.borrow_mut().clock.go_on(tx);
    }

    /// How the chat on the page `key` is scrolled.
    pub(in crate::components) fn chat(&self, key: &str) -> Rc<RefCell<ChatScroll>> {
        Rc::clone(self.0.borrow_mut().chats.entry(key.to_owned()).or_default())
    }

    /// Sends as `newest` does, also from what was made when the page sent another way.
    pub fn sender(&self, key: &str, newest: &Send) -> Send {
        let mut held = self.0.borrow_mut();
        let sender = held.senders.get(key).and_then(Weak::upgrade);
        let sender = sender.unwrap_or_else(|| Rc::new(RefCell::new(Rc::clone(newest))));
        sender.replace(Rc::clone(newest));
        held.senders.insert(key.to_owned(), Rc::downgrade(&sender));
        Rc::new(move |state, intent| {
            let send = Rc::clone(&sender.borrow());
            send(state, intent);
        })
    }

    pub fn dragged(&self, key: &str) -> Option<i32> {
        self.0.borrow().dragged.get(key).copied()
    }

    pub fn drag(&self, key: &str, number: Option<i32>) {
        let mut held = self.0.borrow_mut();
        match number {
            Some(number) => held.dragged.insert(key.to_owned(), number),
            None => held.dragged.remove(key),
        };
    }

    pub fn pointed(&self, key: &str) -> Option<usize> {
        self.0.borrow().pointed.get(key).copied()
    }

    /// The pointer comes over the bar at `index` of the chart `key`, or leaves it.
    pub fn point_at(&self, key: &str, index: usize, is_over: bool) {
        let mut held = self.0.borrow_mut();
        if is_over {
            held.pointed.insert(key.to_owned(), index);
        } else if held.pointed.get(key) == Some(&index) {
            held.pointed.remove(key);
        }
    }

    pub fn typed(&self, key: &str) -> Option<String> {
        self.0.borrow().typed.get(key).cloned()
    }

    pub fn type_in(&self, key: &str, text: Option<String>) {
        let mut held = self.0.borrow_mut();
        match text {
            Some(text) => held.typed.insert(key.to_owned(), text),
            None => held.typed.remove(key),
        };
    }
}
