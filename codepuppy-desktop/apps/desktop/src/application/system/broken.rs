//! A page that fails to be drawn. The rest of the window goes on beside it, as in the released client, and the
//! page is not drawn again until the user says so or comes back to it.

use std::panic::{AssertUnwindSafe, catch_unwind};

use super::*;
use crate::bindings::broken;

/// The places a page is drawn in. What fails in another one is the window's.
pub(crate) const fn holds_a_page(place: Place) -> bool {
    matches!(place, Place::Page | Place::Rail)
}

/// On which way a page can fail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    /// What it is drawn from.
    Facts,
    Page,
    /// Its way to the screen.
    Screen,
}

/// What stands in `place` instead of the page that failed there.
pub(crate) fn instead_of(place: Place) -> Node {
    if place == Place::Rail { broken::rail() } else { broken::page() }
}

/// What `makes` gives of `step` of the page in `place`; `None` when that failed. Drawing reads the host and changes
/// nothing, so nothing is left half done.
pub(crate) fn unless_it_fails<T>(place: Place, step: Step, makes: impl FnOnce() -> T) -> Option<T> {
    let drawn = catch_unwind(AssertUnwindSafe(|| {
        #[cfg(test)]
        probe::reached(place, step);
        makes()
    }));
    if drawn.is_err() {
        eprintln!("a page failed: {place:?}, {step:?}");
    }
    drawn.ok()
}

impl SystemWindow {
    /// The places whose page failed while the window showed `surface`.
    pub(crate) fn broken_on(&self, surface: Surface) -> Vec<Place> {
        self.broken.iter().filter(|(_, on)| *on == surface).map(|(place, _)| *place).collect()
    }
}

impl HostCore {
    /// `places` of what `window` shows now failed. Those of a page it left are drawn again when it comes back.
    pub(in crate::application) fn found_broken(&mut self, window: WindowId, places: &[Place]) {
        let Some(state) = self.windows.get(&window) else { return };
        let surface = state.summary.surface;
        let broken = places.iter().map(|place| (*place, surface)).collect::<Vec<_>>();
        if state.parts.system().broken == broken {
            return;
        }
        if let Some(own) = self.own::<SystemScope>().window(window) {
            own.broken = broken;
        }
    }
}

impl DesktopHost {
    /// The page in `place` of `window` failed as it was put on the screen.
    pub(crate) fn page_failed(&self, window: WindowId, place: Place, surface: Surface) {
        if let Some(own) = self.core.borrow_mut().own::<SystemScope>().window(window) {
            own.broken.push((place, surface));
        }
    }

    /// Takes a press on what stands in `place` instead of its page.
    pub(in crate::application) fn broken_intent(
        &self,
        window: WindowId,
        place: Place,
        intent: UiIntent,
    ) -> Result<(), HostError> {
        {
            let mut core = self.core.borrow_mut();
            if let Some(own) = core.own::<SystemScope>().window(window) {
                own.broken.retain(|(broken, _)| *broken != place);
            }
            core.kernel.redraw();
        }
        if matches!(intent, UiIntent::Command(broken::HOME)) { self.go_home(window) } else { Ok(()) }
    }
}

/// Lets a test break a page: the released client has a probe of its own for that.
#[cfg(test)]
pub(crate) mod probe {
    use std::cell::Cell;

    use super::{Place, Step};

    thread_local! {
        static BREAKS: Cell<Option<(Place, Step)>> = const { Cell::new(None) };
    }

    /// What is drawn in this place fails at this step, whenever it gets there.
    pub(crate) fn break_at(broken: Option<(Place, Step)>) {
        BREAKS.set(broken);
    }

    pub(super) fn reached(place: Place, step: Step) {
        assert!(BREAKS.get() != Some((place, step)), "the page of the test fails");
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
