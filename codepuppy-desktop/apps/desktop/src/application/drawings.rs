//! The formulas and diagrams in the answers of every window. One page of the application, off the screen, draws
//! them, one after the other on a thread of its own. It is opened for the first that is about to be seen, and
//! given back when none was for a while. What there is of each, and which one is next, is up to
//! [`DrawingShelf`]; the page only draws.

use std::rc::Rc;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

use codepuppy_platform::web_surface::{
    DRAWING_LIBRARIES, DrawingFailure, ManagedWebSurfaceCarrier, NativeWebViewBackend, WebSurfaceCarrier,
    WebSurfaceHandle,
};
use codepuppy_preview::{Drawing, DrawingKind, DrawingShelf, DrawingState, Drawn, Sight};
use codepuppy_ui::components::Picture;
use codepuppy_ui::components::drawings::{self as ui, Drawings};

use super::*;

/// The page that draws. Every call but [`close_page`](Self::close_page) waits for it, so never from a frame.
pub trait DrawingPagePort: Send + Sync {
    /// Opens one for the account that is there now, which it ends with.
    fn open_page(&self) -> Option<WebSurfaceHandle>;
    fn draw_in_page(
        &self,
        page: WebSurfaceHandle,
        drawing: &Drawing,
        within: Duration,
    ) -> Result<Drawn, DrawingFailure>;
    fn close_page(&self, page: WebSurfaceHandle);
}

impl<B: NativeWebViewBackend> DrawingPagePort for ManagedWebSurfaceCarrier<B> {
    fn open_page(&self) -> Option<WebSurfaceHandle> {
        self.open_drawing_page().ok()
    }

    fn draw_in_page(
        &self,
        page: WebSurfaceHandle,
        drawing: &Drawing,
        within: Duration,
    ) -> Result<Drawn, DrawingFailure> {
        self.draw(page, drawing, within)
    }

    fn close_page(&self, page: WebSurfaceHandle) {
        self.close(page).ok();
    }
}

/// How long a drawing and the page may take.
#[derive(Clone, Copy, Debug)]
struct Patience {
    /// One drawing. After that its source is shown, and the page that did not answer is closed.
    drawing: Duration,
    /// The page, while there is nothing to draw.
    page: Duration,
}

const PATIENCE: Patience = Patience { drawing: Duration::from_secs(10), page: Duration::from_secs(30) };

/// Has whoever shows a drawing look at it.
type Wake = Arc<dyn Fn() + Send + Sync>;

/// The drawings of all windows, and the thread that has them drawn.
pub(crate) struct DrawingDesk {
    page: Arc<dyn DrawingPagePort>,
    patience: Patience,
    held: Mutex<Held>,
    /// There is something to draw.
    is_due: Condvar,
}

struct Held {
    shelf: DrawingShelf,
    /// The thread runs.
    is_drawing: bool,
    wake: Option<Wake>,
}

impl DrawingDesk {
    pub(crate) fn new(page: Arc<dyn DrawingPagePort>) -> Arc<Self> {
        Self::patient(page, PATIENCE)
    }

    fn patient(page: Arc<dyn DrawingPagePort>, patience: Patience) -> Arc<Self> {
        let held = Held { shelf: DrawingShelf::new(DRAWING_LIBRARIES), is_drawing: false, wake: None };
        Arc::new(Self { page, patience, held: Mutex::new(held), is_due: Condvar::new() })
    }

    fn held(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Has `wake` called, on another thread, whenever something was drawn.
    pub(super) fn wake_on_news(&self, wake: Wake) {
        self.held().wake = Some(wake);
    }

    /// Forgets what was drawn: another account is there.
    pub(super) fn forget(&self) {
        self.held().shelf.forget();
    }

    /// `window` is closed, and shows nothing any more.
    pub(super) fn close(&self, window: WindowId) {
        self.held().shelf.leave(&format!("{window:?}{END}"));
    }

    fn see(self: &Arc<Self>, viewer: &str, drawings: &[Drawing], sight: Sight) {
        let mut held = self.held();
        if !held.shelf.see(viewer, drawings, sight) {
            return;
        }
        if !held.is_drawing {
            let desk = Arc::clone(self);
            let started = thread::Builder::new().name(String::from("drawings")).spawn(move || desk.draw_all());
            // Without a thread the next one that is seen tries again.
            held.is_drawing = started.is_ok();
        }
        self.is_due.notify_one();
    }

    /// Draws all that is due, until nothing was for a while.
    fn draw_all(&self) {
        let mut page = None;
        while let Some((digest, drawing)) = self.next() {
            let state = self.drawn(&mut page, &drawing);
            let mut held = self.held();
            held.shelf.done(digest, state);
            let wake = held.wake.clone();
            drop(held);
            if let Some(wake) = wake {
                wake();
            }
        }
        if let Some(page) = page {
            self.page.close_page(page);
        }
    }

    /// What is drawn next, once there is something; `None` ends the thread.
    fn next(&self) -> Option<(Sha256Digest, Drawing)> {
        let mut held = self.held();
        loop {
            if let Some(next) = held.shelf.take_next() {
                return Some(next);
            }
            let (woken, waited) =
                self.is_due.wait_timeout(held, self.patience.page).unwrap_or_else(PoisonError::into_inner);
            held = woken;
            if waited.timed_out() {
                let next = held.shelf.take_next();
                held.is_drawing = next.is_some();
                return next;
            }
        }
    }

    /// Has `drawing` drawn in `page`, or in a new one if that is gone.
    fn drawn(&self, page: &mut Option<WebSurfaceHandle>, drawing: &Drawing) -> DrawingState {
        // A page that ended with its account or by itself, while it had nothing to do, took nothing with it.
        for _ in 0..2 {
            let Some(at) = page.or_else(|| self.page.open_page()) else { return DrawingState::Unloaded };
            *page = Some(at);
            let failure = match self.page.draw_in_page(at, drawing, self.patience.drawing) {
                Ok(drawn) => return DrawingState::Drawn(drawn),
                Err(DrawingFailure::Refused(why)) => return DrawingState::Refused(why.into()),
                Err(failure) => failure,
            };
            *page = None;
            self.page.close_page(at);
            if failure == DrawingFailure::Lost {
                return DrawingState::Lost;
            }
        }
        DrawingState::Unloaded
    }
}

/// The drawings as one window has them.
struct WindowDrawings {
    desk: Arc<DrawingDesk>,
    /// Before the names of those that show one here.
    window: String,
}

/// What ends the name of one that shows a drawing: no other begins with that name.
const END: char = '\0';

fn of_window(drawing: &ui::Drawing) -> Drawing {
    let ui::Drawing { kind, ref source, size, ink, is_dark, width, scale } = *drawing;
    let kind = match kind {
        ui::DrawingKind::Line => DrawingKind::Formula { is_apart: false },
        ui::DrawingKind::Apart => DrawingKind::Formula { is_apart: true },
        ui::DrawingKind::Diagram => DrawingKind::Diagram,
    };
    Drawing { kind, source: Arc::clone(source), size, ink, is_dark, width, scale }
}

fn shown(state: DrawingState) -> ui::DrawingState {
    match state {
        DrawingState::Awaited => ui::DrawingState::Awaited,
        DrawingState::Drawn(Drawn { width, height, ascent, margin, picture }) => {
            let picture =
                picture.map(|codepuppy_preview::Picture { width, height, rgba }| Picture { width, height, rgba });
            ui::DrawingState::Drawn(ui::Drawn { width, height, ascent, margin, picture })
        }
        DrawingState::Refused(why) => ui::DrawingState::Refused(why),
        DrawingState::Lost => ui::DrawingState::Lost,
        DrawingState::Unloaded => ui::DrawingState::Unloaded,
    }
}

impl WindowDrawings {
    fn viewer(&self, name: &str) -> String {
        format!("{}{END}{name}", self.window)
    }
}

impl Drawings for WindowDrawings {
    fn find(&self, drawing: &ui::Drawing) -> ui::DrawingState {
        shown(self.desk.held().shelf.find(&of_window(drawing)))
    }

    fn see(&self, viewer: &str, drawings: &[ui::Drawing], sight: ui::Sight) {
        let sight = match sight {
            ui::Sight::Away => Sight::Away,
            ui::Sight::Near => Sight::Near,
            ui::Sight::OnScreen => Sight::OnScreen,
        };
        let drawings: Vec<_> = drawings.iter().map(of_window).collect();
        self.desk.see(&format!("{}{END}", self.viewer(viewer)), &drawings, sight);
    }

    fn leave(&self, viewer: &str) {
        self.desk.held().shelf.leave(&format!("{}{END}", self.viewer(viewer)));
    }

    fn news(&self, viewers: &str) -> u64 {
        self.desk.held().shelf.news(&self.viewer(viewers))
    }
}

impl DesktopHost {
    /// Who draws the formulas and diagrams of `window`; `None` where nothing does, and their source is shown.
    pub(crate) fn drawings(&self, window: WindowId) -> Option<Rc<dyn Drawings>> {
        let desk = self.core.borrow().workspace.drawings().cloned()?;
        Some(Rc::new(WindowDrawings { desk, window: format!("{window:?}") }))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use std::sync::mpsc::{self, Receiver, Sender};
    use std::time::Instant;

    use codepuppy_ui::components::drawings::{DrawingKind as Kind, DrawingState as State, Sight as Seen};

    use super::*;

    /// A page of a test: what it is asked goes to the test, which says what comes of it.
    struct Page {
        told: Mutex<Sender<String>>,
        answers: Mutex<Receiver<Result<Drawn, DrawingFailure>>>,
        opened: Mutex<u64>,
        is_missing: Mutex<bool>,
    }

    impl Page {
        fn tell(&self, what: String) {
            self.told.lock().unwrap().send(what).ok();
        }
    }

    impl DrawingPagePort for Page {
        fn open_page(&self) -> Option<WebSurfaceHandle> {
            if *self.is_missing.lock().unwrap() {
                self.tell(String::from("missing"));
                return None;
            }
            let mut opened = self.opened.lock().unwrap();
            *opened += 1;
            self.tell(format!("open {opened}"));
            Some(WebSurfaceHandle(*opened))
        }

        fn draw_in_page(
            &self,
            page: WebSurfaceHandle,
            drawing: &Drawing,
            _: Duration,
        ) -> Result<Drawn, DrawingFailure> {
            self.tell(format!("{} in {}", drawing.source, page.0));
            self.answers.lock().unwrap().recv().unwrap_or(Err(DrawingFailure::NoPage))
        }

        fn close_page(&self, page: WebSurfaceHandle) {
            self.tell(format!("close {}", page.0));
        }
    }

    struct Test {
        desk: Arc<DrawingDesk>,
        page: Arc<Page>,
        told: Receiver<String>,
        answers: Sender<Result<Drawn, DrawingFailure>>,
        woken: Receiver<()>,
    }

    fn test(idle: Duration) -> Test {
        let ((tell, told), (answers, answer)) = (mpsc::channel(), mpsc::channel());
        let (opened, is_missing) = Default::default();
        let page = Arc::new(Page { told: Mutex::new(tell), answers: Mutex::new(answer), opened, is_missing });
        let desk = DrawingDesk::patient(page.clone(), Patience { page: idle, ..PATIENCE });
        let (wake, woken) = mpsc::channel();
        desk.wake_on_news(Arc::new(move || {
            wake.send(()).ok();
        }));
        Test { desk, page, told, answers, woken }
    }

    impl Test {
        fn window(&self, name: &str) -> WindowDrawings {
            WindowDrawings { desk: Arc::clone(&self.desk), window: name.to_owned() }
        }

        /// What the page was asked next.
        fn next(&self) -> String {
            self.told.recv_timeout(Duration::from_secs(20)).unwrap()
        }

        fn answers(&self, answer: Result<Drawn, DrawingFailure>) {
            self.answers.send(answer).unwrap();
            self.woken.recv_timeout(Duration::from_secs(20)).unwrap();
        }
    }

    const LONG: Duration = Duration::from_secs(600);

    fn formula(source: &str) -> ui::Drawing {
        let (size, ink) = (1400, [1, 2, 3]);
        let source = Arc::from(source);
        ui::Drawing { kind: Kind::Line, source, size, ink, is_dark: false, width: None, scale: 200 }
    }

    fn drawn() -> Drawn {
        let picture = codepuppy_preview::Picture { width: 1, height: 1, rgba: Arc::new([9; 4]) };
        Drawn { width: 7.0, height: 5.0, ascent: 4.0, margin: 1.0, picture: Some(picture) }
    }

    fn is_drawn(window: &WindowDrawings, drawing: &ui::Drawing) -> bool {
        matches!(window.find(drawing), State::Drawn(ui::Drawn { picture: Some(_), .. }))
    }

    #[test]
    fn one_page_draws_for_all_windows_one_after_the_other() {
        let test = test(LONG);
        let closes = WindowId::new(2);
        let (first, second) = (test.window("1"), test.window(&format!("{closes:?}")));
        let [one, two] = ["one", "two"].map(formula);
        first.see("a", std::slice::from_ref(&one), Seen::OnScreen);
        assert_eq!([test.next(), test.next()], ["open 1", "one in 1"]);
        second.see("a", &[one.clone(), two.clone()], Seen::OnScreen);
        assert_eq!(first.find(&one), State::Awaited);
        test.answers(Ok(drawn()));
        assert!(is_drawn(&first, &one) && is_drawn(&second, &one), "it is drawn once for both");
        assert!(first.news("a") > 0 && second.news("") > 0 && first.news("b") == 0);
        assert_eq!(test.next(), "two in 1");
        let before = (first.news(""), second.news(""));
        test.answers(Err(DrawingFailure::Refused(String::from("no"))));
        assert_eq!(second.find(&two), State::Refused("no".into()));
        assert!(first.news("") == before.0 && second.news("") > before.1, "only who shows it hears of it");
        // A window that closes shows nothing any more.
        test.desk.close(closes);
        assert_eq!(second.news(""), 0);
        assert!(first.news("") > 0);
    }

    #[test]
    fn one_that_takes_its_page_with_it_leaves_the_others_theirs() {
        let test = test(LONG);
        let window = test.window("1");
        let [bad, good] = ["bad", "good"].map(formula);
        window.see("a", std::slice::from_ref(&bad), Seen::OnScreen);
        window.see("b", std::slice::from_ref(&good), Seen::Near);
        assert_eq!([test.next(), test.next()], ["open 1", "bad in 1"]);
        test.answers(Err(DrawingFailure::Lost));
        assert_eq!([test.next(), test.next(), test.next()], ["close 1", "open 2", "good in 2"]);
        assert_eq!(window.find(&bad), State::Lost);
        // Its account went: a page of the next one draws it.
        test.answers.send(Err(DrawingFailure::NoPage)).unwrap();
        assert_eq!([test.next(), test.next(), test.next()], ["close 2", "open 3", "good in 3"]);
        test.answers(Ok(drawn()));
        assert!(is_drawn(&window, &good));
        window.see("a", std::slice::from_ref(&bad), Seen::Away);
        window.see("a", std::slice::from_ref(&bad), Seen::OnScreen);
        assert!(test.told.recv_timeout(Duration::from_millis(200)).is_err(), "it is not tried again");
    }

    #[test]
    fn the_page_is_given_back_when_nothing_was_drawn_for_a_while() {
        let test = test(Duration::from_millis(50));
        let window = test.window("1");
        window.see("a", &[formula("one")], Seen::OnScreen);
        assert_eq!([test.next(), test.next()], ["open 1", "one in 1"]);
        test.answers(Ok(drawn()));
        assert_eq!(test.next(), "close 1");
        window.see("a", &[formula("one"), formula("two")], Seen::OnScreen);
        assert_eq!([test.next(), test.next()], ["open 2", "two in 2"]);
        test.answers(Ok(drawn()));
    }

    #[test]
    fn without_a_page_the_source_stays_and_nobody_waits() {
        let test = test(LONG);
        let window = test.window("1");
        *test.page.is_missing.lock().unwrap() = true;
        let begun = Instant::now();
        window.see("a", &[formula("one")], Seen::OnScreen);
        assert_eq!(test.next(), "missing");
        test.woken.recv_timeout(Duration::from_secs(20)).unwrap();
        assert!(window.find(&formula("one")) == State::Unloaded && begun.elapsed() < Duration::from_secs(20));
        // What another account wrote is kept no longer than a page shows it.
        *test.page.is_missing.lock().unwrap() = false;
        let two = formula("two");
        window.see("b", std::slice::from_ref(&two), Seen::OnScreen);
        assert_eq!([test.next(), test.next()], ["open 1", "two in 1"]);
        test.answers(Ok(drawn()));
        test.desk.forget();
        assert!(is_drawn(&window, &two));
        window.leave("b");
        assert_eq!(window.find(&two), State::Awaited);
    }
}
