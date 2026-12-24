//! What the components of one window remember between frames and no page has to know: which popup is
//! open, which group is folded, how far a knob was dragged.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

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
    /// The bar of a chart the pointer is over.
    pointed: BTreeMap<String, usize>,
    /// What is typed into a number and not yet given to the page.
    typed: BTreeMap<String, String>,
    /// How wide things were laid out: a control whose list is as wide as it is, the cells of a table.
    widths: BTreeMap<String, f32>,
    /// The column a table is sorted by, and whether from the last to the first.
    sorted: BTreeMap<String, (usize, bool)>,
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

    pub fn is_open(&self, key: &str) -> bool {
        self.0.borrow().open.contains_key(key)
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
