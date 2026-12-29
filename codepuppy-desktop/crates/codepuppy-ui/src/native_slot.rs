//! The places of a window that a view of the operating system is drawn in: one for each
//! [`Node::NativeRegion`](crate::Node::NativeRegion) a page of the window has drawn. With them the window
//! keeps what its components remember between frames.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;

use rune::{NativeView, PasteContentHandler, Tx};

use crate::components::Memory;
use crate::components::drawings::Drawings;
use crate::render::UiIntent;

/// Where the views of the operating system go in one window. A place moves, clips and hides with the
/// region that has it; what is drawn in it is up to who puts a view there. Cloning shares the places.
#[derive(Clone, Default)]
pub struct NativeSlots {
    places: Rc<RefCell<BTreeMap<&'static str, Rc<Slot>>>>,
    /// Which popup is open, which group is folded.
    memory: Memory,
}

struct Slot {
    container: NativeView,
    /// Where the layout last had it.
    placed: Cell<Option<UiIntent>>,
}

/// The place of one region, as it is on the screen.
pub struct NativeSlot {
    pub container: NativeView,
    /// The [`UiIntent::Placed`] the layout last gave for it.
    pub placed: UiIntent,
}

impl NativeSlots {
    /// The place of `region`; `None` until a page laid it out.
    pub fn of(&self, region: &str) -> Option<NativeSlot> {
        let slots = self.places.borrow();
        let slot = slots.get(region)?;
        Some(NativeSlot { container: slot.container.clone(), placed: slot.placed.get()? })
    }

    /// The container of `region`, made when it is drawn first.
    pub(crate) fn container(&self, region: &'static str) -> NativeView {
        let mut slots = self.places.borrow_mut();
        let new = || Rc::new(Slot { container: NativeView::new(), placed: Cell::new(None) });
        slots.entry(region).or_insert_with(new).container.clone()
    }

    pub(crate) fn place(&self, region: &str, placed: UiIntent) {
        if let Some(slot) = self.places.borrow().get(region) {
            slot.placed.set(Some(placed));
        }
    }

    /// The window is drawn again at `now`, in milliseconds since the epoch.
    pub fn redrawn(&self, now: i64) {
        self.memory.redrawn(now);
    }

    /// Lets the words of the window that say how long something goes on go on, without the window being drawn
    /// again. It is for the poll of the window, which is woken for them once a second while there are any and the
    /// window is seen.
    pub fn go_on(&self, tx: &mut Tx) {
        self.memory.go_on(tx);
    }

    /// What is pasted while a dialog is open goes to `handler`: only the dialog hears of it then, not the window.
    pub fn hear_paste(&self, handler: PasteContentHandler) {
        self.memory.hear_paste(handler);
    }

    /// Has `drawings` draw the formulas and diagrams in the answers of the window. Without it their source is
    /// shown.
    pub fn draw_with(&self, drawings: Rc<dyn Drawings>) {
        self.memory.board().borrow_mut().draw_with(drawings);
    }

    /// A point of the window has so many `pixels`: what is drawn for it is as sharp as its letters.
    pub fn set_density(&self, pixels: f32) {
        self.memory.board().borrow_mut().set_density(pixels);
    }

    /// Whether a formula or a diagram the window shows was drawn since the window was.
    pub fn is_stale(&self) -> bool {
        self.memory.board().borrow().is_stale()
    }

    /// Whether a menu or another popup is open in the window. It is drawn under the views in the places, so
    /// they give way meanwhile.
    pub fn has_popup(&self) -> bool {
        self.memory.has_popup()
    }

    pub(crate) fn memory(&self) -> Memory {
        self.memory.clone()
    }
}
