//! A page that fails to be drawn. The rest of the window goes on beside it, as in the released client, and the
//! page is not drawn again until the user says so or comes back to it. What was written down of it is what the user can
//! hand on: whether the disk has that is the log's to say, and it is saved again when the user asks for it.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::Duration;

use codepuppy_platform::system::log_files::Record;

use super::super::receipts::nothing;
use super::*;
use crate::bindings::broken;

/// How long a disk has to say whether it took what was written down.
const ANSWERS_WITHIN: Duration = Duration::from_secs(10);

/// The pages that failed, by what the window showed and their place, with what was written down of each. Without a log
/// there is nothing of that.
pub(crate) type BrokenPages = BTreeMap<(Surface, Place), Option<Arc<Record>>>;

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

/// What stands instead of the page `at` its place, one of `pages`.
pub(crate) fn instead_of(pages: &BrokenPages, at: (Surface, Place)) -> Node {
    let record = pages.get(&at).and_then(Option::as_ref).map(|record| record.standing()).unwrap_or_default();
    if at.1 == Place::Rail { broken::rail(record) } else { broken::page(record) }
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
    /// The pages that failed while the window showed `surface`.
    pub(crate) fn broken_on(&self, surface: Surface) -> BrokenPages {
        self.broken.iter().filter(|((on, _), _)| *on == surface).map(|(at, record)| (*at, record.clone())).collect()
    }
}

impl HostCore {
    /// What `makes` gives of `step` of the page `at` its place; `None` when that is one of `broken`, or is now.
    pub(in crate::application) fn unless_broken<T>(
        &self,
        broken: &mut BrokenPages,
        at: (Surface, Place),
        step: Step,
        makes: impl FnOnce() -> T,
    ) -> Option<T> {
        if broken.contains_key(&at) {
            return None;
        }
        let made = unless_it_fails(at.1, step, makes);
        if made.is_none() {
            broken.insert(at, self.kernel.diagnostics.take_failure());
        }
        made
    }

    /// `broken` are the pages that failed of what `window` shows now. Those it left are drawn again when it comes back.
    pub(in crate::application) fn found_broken(&mut self, window: WindowId, broken: &BrokenPages) {
        let Some(state) = self.windows.get(&window) else { return };
        let known = &state.parts.system().broken;
        if known.keys().eq(broken.keys()) {
            return;
        }
        let new = broken.iter().filter(|(at, _)| !known.contains_key(at)).filter_map(|(_, record)| record.clone());
        let new = new.collect::<Vec<_>>();
        if let Some(own) = self.own::<SystemScope>().window(window) {
            own.broken.clone_from(broken);
        }
        new.into_iter().for_each(|record| self.follow_record(record));
    }

    /// Has the windows drawn again once the disk said what became of `record`, or did not say so in time.
    fn follow_record(&mut self, record: Arc<Record>) {
        let (waits, lost) = (Arc::clone(&record), Arc::clone(&record));
        let wait = move || -> Settle<SystemScope> {
            waits.settle(ANSWERS_WITHIN);
            nothing()
        };
        let job = Job::on(LaneName::Folder, wait).within(&[]).lost_untold().in_a_kept_place();
        let job = job.if_lost(move |_, _, _| {
            lost.settle(Duration::ZERO);
        });
        if self.submit(job).is_err() {
            record.settle(Duration::ZERO);
        }
    }

    /// Has what was written down of the page that failed in `place` of `window` saved again.
    fn save_record_again(&mut self, window: WindowId, place: Place) {
        let Some(state) = self.windows.get(&window) else { return };
        let record = state.parts.system().broken.get(&(state.summary.surface, place)).cloned().flatten();
        let (Some(record), Some(log)) = (record, self.kernel.diagnostics.log()) else { return };
        log.keep_again(&record);
        self.follow_record(record);
        self.kernel.redraw();
    }
}

impl DesktopHost {
    /// The page in `place` of `window` failed as it was put on the screen. Returns what stands there instead.
    pub(crate) fn page_failed(&self, window: WindowId, place: Place, surface: Surface) -> Node {
        let mut core = self.core.borrow_mut();
        let known = core.windows.get(&window).map(|state| state.parts.system().broken_on(surface));
        let mut broken = known.unwrap_or_default();
        broken.insert((surface, place), core.kernel.diagnostics.take_failure());
        core.found_broken(window, &broken);
        instead_of(&broken, (surface, place))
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
            if matches!(intent, UiIntent::Command(broken::SAVE)) {
                core.save_record_again(window, place);
                return Ok(());
            }
            if let Some(own) = core.own::<SystemScope>().window(window) {
                own.broken.retain(|(_, broken), _| *broken != place);
            }
            core.kernel.redraw();
        }
        if matches!(intent, UiIntent::Command(broken::HOME)) { self.go_home(window) } else { Ok(()) }
    }
}

/// Lets a test break a page: the released client has a probe of its own for that.
#[cfg(test)]
pub(crate) mod probe {
    use std::cell::{Cell, RefCell};
    use std::collections::BTreeSet;
    use std::thread;

    use super::{Place, Step};

    thread_local! {
        static BREAKS: Cell<Option<(Place, Step)>> = const { Cell::new(None) };
        /// The pages on their way to the screen.
        static MADE: RefCell<BTreeSet<Place>> = const { RefCell::new(BTreeSet::new()) };
    }

    /// The page in this place fails at this step, whenever it gets there. What stands there instead does not.
    pub(crate) fn break_at(broken: Option<(Place, Step)>) {
        BREAKS.set(broken);
    }

    pub(super) fn reached(place: Place, step: Step) {
        let is_the_page = MADE.with_borrow_mut(|made| match step {
            Step::Facts => true,
            Step::Page => {
                made.insert(place);
                true
            }
            Step::Screen => made.remove(&place),
        });
        assert!(!is_the_page || BREAKS.get() != Some((place, step)), "{}", says());
    }

    /// What it fails with in the test of this thread. Every log of the process hears of all of them.
    pub(super) fn says() -> String {
        format!("the page of the test on {:?} fails", thread::current().id())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
