//! The threads that have the formulas and diagrams of answers drawn and their pictures loaded. One page of the
//! application, off the screen, draws the first two and any picture the system does not, or only in part; a picture is
//! loaded on a thread of its own. What is done next, how long it may take and what becomes of it is up to
//! [`DrawingShelf`].

use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, mpsc};
use std::time::Duration;
use std::{slice, thread};

use codepuppy_contracts::entities::WindowId;
use codepuppy_contracts::primitives::Sha256Digest;
use codepuppy_preview::{
    CancellationToken, Drawing, DrawingFailure, DrawingKind, DrawingShelf, DrawingState, Drawn, PageStep, Picture,
    PictureFile, PictureFound, PictureWork, SeenPicture, Sight,
};

use crate::media_drawer::draw_media;
use crate::network::PictureFilePort;
use crate::web_surface::{
    DRAWING_LIBRARIES, ManagedWebSurfaceCarrier, NativeWebViewBackend, WebSurfaceCarrier, WebSurfaceHandle,
};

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

/// Has whoever shows a drawing look at it.
type Wake = Arc<dyn Fn() + Send + Sync>;

/// The drawings of all windows.
pub struct DrawingDesk {
    /// `None` leaves the source of formulas and diagrams, and the words of a picture the system does not draw whole.
    page: Option<Arc<dyn DrawingPagePort>>,
    /// `None` leaves the words of pictures.
    pictures: Option<Arc<dyn PictureFilePort>>,
    held: Mutex<Held>,
    /// There is something to draw.
    is_due: Condvar,
}

struct Held {
    shelf: DrawingShelf,
    /// The thread that has the page runs.
    is_drawing: bool,
    wake: Option<Wake>,
}

impl fmt::Debug for DrawingDesk {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DrawingDesk").finish_non_exhaustive()
    }
}

impl DrawingDesk {
    pub fn new(page: Option<Arc<dyn DrawingPagePort>>, pictures: Option<Arc<dyn PictureFilePort>>) -> Arc<Self> {
        let held = Held { shelf: DrawingShelf::new(DRAWING_LIBRARIES), is_drawing: false, wake: None };
        Arc::new(Self { page, pictures, held: Mutex::new(held), is_due: Condvar::new() })
    }

    fn held(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Has `wake` called, on another thread, whenever something came of a drawing.
    pub fn wake_on_news(&self, wake: Arc<dyn Fn() + Send + Sync>) {
        self.held().wake = Some(wake);
    }

    /// Something came: `does` puts it on the shelf.
    fn tell(&self, does: impl FnOnce(&mut DrawingShelf)) {
        let mut held = self.held();
        does(&mut held.shelf);
        let wake = held.wake.clone();
        drop(held);
        if let Some(wake) = wake {
            wake();
        }
    }

    /// [`DrawingShelf::forget`]
    pub fn forget(&self) {
        self.held().shelf.forget();
    }

    /// [`DrawingShelf::find`]
    pub fn find(&self, drawing: &Drawing) -> DrawingState {
        self.held().shelf.find(drawing)
    }

    /// [`DrawingShelf::news`]
    pub fn news(&self, window: WindowId, viewers: &str) -> u64 {
        self.held().shelf.news(window, viewers)
    }

    /// [`DrawingShelf::see`]; what is due then begins.
    pub fn see(self: &Arc<Self>, window: WindowId, viewer: &str, drawings: &[Drawing], sight: Sight) {
        let mut held = self.held();
        let is_due = held.shelf.see(window, viewer, drawings, sight);
        self.go_on(&mut held.shelf);
        if is_due {
            self.draw_on(&mut held);
        }
    }

    /// Has the page go on, for which there is something to draw.
    fn draw_on(self: &Arc<Self>, held: &mut Held) {
        let Some(page) = &self.page else { return };
        if !held.is_drawing {
            let (desk, page) = (Arc::clone(self), Arc::clone(page));
            let draws = thread::Builder::new().name(String::from("drawings")).spawn(move || desk.draw(&*page));
            // Without a thread the next one that is for the page tries again.
            held.is_drawing = draws.is_ok();
        }
        self.is_due.notify_one();
    }

    /// [`DrawingShelf::leave`], which may make room for others.
    pub fn leave(self: &Arc<Self>, window: WindowId, viewer: &str) {
        let mut held = self.held();
        held.shelf.leave(window, viewer);
        self.go_on(&mut held.shelf);
    }

    /// [`DrawingShelf::close`]
    pub fn close(self: &Arc<Self>, window: WindowId) {
        let mut held = self.held();
        held.shelf.close(window);
        self.go_on(&mut held.shelf);
    }

    /// Does one step after the other until there is no page and nothing to draw.
    fn draw(self: &Arc<Self>, port: &dyn DrawingPagePort) {
        let mut page = None;
        loop {
            let mut held = self.held();
            match held.shelf.next_step() {
                PageStep::Open => {
                    drop(held);
                    page = port.open_page();
                    self.tell(|shelf| shelf.opened(page.is_some()));
                }
                PageStep::Draw { drawing, within } => {
                    drop(held);
                    let came = page.ok_or(DrawingFailure::NoPage);
                    let came = came.and_then(|page| port.draw_in_page(page, &drawing, within));
                    self.tell(|shelf| shelf.drawn(came));
                    // A picture that waited for the page leaves its place to the next.
                    self.go_on(&mut self.held().shelf);
                }
                PageStep::Close => {
                    drop(held);
                    if let Some(page) = page.take() {
                        port.close_page(page);
                    }
                }
                PageStep::Wait(time) => {
                    let (mut held, waited) =
                        self.is_due.wait_timeout(held, time).unwrap_or_else(PoisonError::into_inner);
                    if waited.timed_out() {
                        held.shelf.waited();
                    }
                }
                PageStep::Rest => {
                    held.is_drawing = false;
                    return;
                }
            }
        }
    }

    /// Begins all that may be done for pictures now, each on a thread of its own.
    fn go_on(self: &Arc<Self>, shelf: &mut DrawingShelf) {
        while let Some((digest, work)) = shelf.next_picture() {
            let desk = Arc::clone(self);
            let does = move || desk.work(digest, &work);
            if thread::Builder::new().name(String::from("picture")).spawn(does).is_err() {
                shelf.done(digest, DrawingState::Unloaded);
            }
        }
    }

    fn work(self: &Arc<Self>, digest: Sha256Digest, work: &PictureWork) {
        // A file can be too much for who reads it. That one is not shown, and no other waits for it.
        let done = catch_unwind(AssertUnwindSafe(|| match work {
            PictureWork::Load(address) => {
                let file = self.load(address);
                self.tell(|shelf| shelf.loaded(digest, file));
            }
            PictureWork::Decode { file, within } => {
                let (file, has_page) = (Arc::clone(file), self.page.is_some());
                let found = read_within(*within, move |cancel| PictureFound::of(&file, draw_media, has_page, cancel));
                let mut is_for_page = false;
                self.tell(|shelf| is_for_page = shelf.decoded(digest, found));
                if is_for_page {
                    self.draw_on(&mut self.held());
                }
            }
        }));
        if done.is_err() {
            self.tell(|shelf| shelf.done(digest, DrawingState::Lost));
        }
        self.go_on(&mut self.held().shelf);
    }

    fn load(&self, address: &str) -> Option<PictureFile> {
        self.pictures.as_ref()?.picture_file(address).map(PictureFile::new)
    }

    /// [`DrawingShelf::seen`]
    pub fn seen(&self, address: &str) -> SeenPicture {
        self.held().shelf.seen(address)
    }

    /// What is seen of the picture in `file`, as the pages show it: of one that moves the first. `None` when nothing is. It
    /// is drawn beside those of the pages, by the same rules and in the same time. Not from the UI thread.
    pub fn pixels_of(&self, file: Arc<[u8]>) -> Option<Picture> {
        struct AtHand(Arc<[u8]>);
        impl PictureFilePort for AtHand {
            fn picture_file(&self, _: &str) -> Option<Vec<u8>> {
                Some(self.0.to_vec())
            }
        }
        let desk = Self::new(self.page.clone(), Some(Arc::new(AtHand(file))));
        let (tell, told) = mpsc::channel();
        desk.wake_on_news(Arc::new(move || {
            tell.send(()).ok();
        }));
        let (kind, source) = (DrawingKind::Picture, Arc::from(""));
        let picture = Drawing { kind, source, size: 0, ink: [0; 3], is_dark: false, width: None, scale: 100 };
        desk.see(WindowId::new(0), "", slice::from_ref(&picture), Sight::OnScreen);
        loop {
            match desk.find(&picture) {
                // A thread that could not begin tells nobody.
                DrawingState::Awaited => {
                    told.recv_timeout(Duration::from_secs(1)).ok();
                }
                DrawingState::Drawn(drawn) => return drawn.picture,
                _ => return None,
            }
        }
    }

    /// [`SeenPicture::saved`], for one whose file is not here any more: its address is asked again. Not from the UI thread.
    pub fn saved(&self, seen: SeenPicture) -> Option<Arc<[u8]>> {
        let came = self.load(&seen.address);
        seen.saved(came)
    }
}

/// What `reads` finds in a picture. One it is not done with in this time is lost, as one is that is too much for it: it
/// hears that nobody waits any more, and what never ends keeps a thread of its own and nobody else.
fn read_within(
    within: Duration,
    reads: impl FnOnce(&CancellationToken) -> PictureFound + Send + 'static,
) -> PictureFound {
    let cancel = CancellationToken::default();
    let (tell, told) = mpsc::channel();
    let waited_for = cancel.clone();
    let read = move || drop(tell.send(reads(&waited_for)));
    if thread::Builder::new().name(String::from("picture reader")).spawn(read).is_err() {
        return PictureFound::Shown(DrawingState::Unloaded);
    }
    told.recv_timeout(within).unwrap_or_else(|_| {
        cancel.cancel();
        PictureFound::Shown(DrawingState::Lost)
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::mpsc::{Receiver, Sender};

    use codepuppy_preview::MediaFormat;

    use super::*;

    const SOON: Duration = Duration::from_secs(20);
    const HERE: WindowId = WindowId::new(1);
    const THERE: WindowId = WindowId::new(2);

    fn formula(source: &str) -> Drawing {
        let kind = DrawingKind::Formula { is_apart: false };
        Drawing { kind, source: Arc::from(source), size: 1400, ink: [1, 2, 3], is_dark: false, width: None, scale: 200 }
    }

    fn picture(address: &str) -> Drawing {
        Drawing { kind: DrawingKind::Picture, ..formula(address) }
    }

    fn is_drawn(desk: &DrawingDesk, drawing: &Drawing) -> bool {
        matches!(desk.find(drawing), DrawingState::Drawn(Drawn { picture: Some(_), .. }))
    }

    /// Who hears of it whenever `desk` has news.
    fn woken(desk: &DrawingDesk) -> Receiver<()> {
        let (wake, woken) = mpsc::channel();
        desk.wake_on_news(Arc::new(move || {
            wake.send(()).ok();
        }));
        woken
    }

    /// A page of a test: what it is asked goes to the test, which says what comes of it.
    struct Page {
        told: Mutex<Sender<String>>,
        answers: Mutex<Receiver<Result<Drawn, DrawingFailure>>>,
        opened: Mutex<u64>,
    }

    impl Page {
        fn tell(&self, what: String) {
            self.told.lock().unwrap().send(what).ok();
        }
    }

    impl DrawingPagePort for Page {
        fn open_page(&self) -> Option<WebSurfaceHandle> {
            let mut opened = self.opened.lock().unwrap();
            *opened += 1;
            self.tell(format!("open {opened}"));
            Some(WebSurfaceHandle(*opened))
        }

        fn draw_in_page(
            &self,
            page: WebSurfaceHandle,
            drawing: &Drawing,
            within: Duration,
        ) -> Result<Drawn, DrawingFailure> {
            self.tell(format!("{} in {} within {within:?}", drawing.source, page.0));
            self.answers.lock().unwrap().recv().unwrap_or(Err(DrawingFailure::NoPage))
        }

        fn close_page(&self, page: WebSurfaceHandle) {
            self.tell(format!("close {}", page.0));
        }
    }

    #[test]
    fn one_page_draws_for_all_windows_and_another_one_after_it_was_lost() {
        let ((tell, told), (answers, answer)) = (mpsc::channel(), mpsc::channel());
        let page = Page { told: Mutex::new(tell), answers: Mutex::new(answer), opened: Mutex::default() };
        let desk = DrawingDesk::new(Some(Arc::new(page)), None);
        let woken = woken(&desk);
        let next = || told.recv_timeout(SOON).unwrap();
        let [one, two] = ["one", "two"].map(formula);
        desk.see(HERE, "a", std::slice::from_ref(&one), Sight::OnScreen);
        assert_eq!([next(), next()], ["open 1", "one in 1 within 10s"]);
        // Whoever shows one waits for none.
        desk.see(THERE, "a", &[one.clone(), two.clone()], Sight::OnScreen);
        assert_eq!(desk.find(&one), DrawingState::Awaited);
        let dot = || Picture { width: 1, height: 1, rgba: Arc::new([9; 4]) };
        let drawn =
            || Ok(Drawn { width: 7.0, height: 5.0, ascent: 4.0, margin: 1.0, picture: Some(dot()), film: None });
        answers.send(drawn()).unwrap();
        assert_eq!(next(), "two in 1 within 10s");
        assert!(is_drawn(&desk, &one), "it is drawn once for both");
        assert!([HERE, THERE].iter().all(|window| desk.news(*window, "") > 0));
        answers.send(Err(DrawingFailure::Lost)).unwrap();
        assert_eq!(next(), "close 1");
        desk.see(HERE, "a", &[formula("three")], Sight::OnScreen);
        assert_eq!([next(), next()], ["open 2", "three in 2 within 10s"]);
        assert_eq!(desk.find(&two), DrawingState::Lost);
        answers.send(drawn()).unwrap();
        let since = std::time::Instant::now();
        while !is_drawn(&desk, &formula("three")) {
            woken.recv_timeout(SOON.saturating_sub(since.elapsed())).unwrap();
        }
        desk.close(THERE);
        assert_eq!(desk.news(THERE, ""), 0);
    }

    /// The web of a test: an address answers once the test says what with.
    #[derive(Default)]
    struct Web {
        files: Mutex<BTreeMap<String, Option<Vec<u8>>>>,
        is_there: Condvar,
        asked: Mutex<Vec<String>>,
    }

    impl Web {
        fn answers(&self, address: &str, file: Option<&[u8]>) {
            self.files.lock().unwrap().insert(address.to_owned(), file.map(<[u8]>::to_vec));
            self.is_there.notify_all();
        }

        /// The addresses that were asked for, sorted.
        fn asked(&self) -> Vec<String> {
            let mut asked = self.asked.lock().unwrap().clone();
            asked.sort();
            asked
        }
    }

    impl PictureFilePort for Web {
        fn picture_file(&self, address: &str) -> Option<Vec<u8>> {
            self.asked.lock().unwrap().push(address.to_owned());
            let files = self.files.lock().unwrap();
            let is_open = |files: &mut BTreeMap<String, Option<Vec<u8>>>| !files.contains_key(address);
            let (mut files, _) = self.is_there.wait_timeout_while(files, SOON, is_open).unwrap();
            files.remove(address).flatten()
        }
    }

    #[test]
    fn pictures_are_loaded_side_by_side_and_their_files_are_kept() {
        let web = Arc::new(Web::default());
        let desk = DrawingDesk::new(None, Some(web.clone()));
        let woken = woken(&desk);
        let until = |drawing: &Drawing, is_it: fn(&DrawingState) -> bool| {
            while !is_it(&desk.find(drawing)) {
                woken.recv_timeout(SOON).unwrap();
            }
        };
        let [cat, gone, text] = ["cat", "gone", "text"].map(picture);
        let all = [cat.clone(), gone.clone(), text.clone(), formula("x")];
        desk.see(HERE, "a", &all, Sight::OnScreen);

        // One that takes its time holds up none.
        web.answers("gone", None);
        until(&gone, |state| *state == DrawingState::Unloaded);
        web.answers("text", Some(b"<html>no picture</html>"));
        until(&text, |state| matches!(state, DrawingState::Refused(_)));
        assert!(desk.find(&cat) == DrawingState::Awaited && desk.seen("cat").file.is_none());
        let file = include_bytes!("../../codepuppy-preview/samples/pillow.png");
        web.answers("cat", Some(file));
        until(&cat, |state| matches!(state, DrawingState::Drawn(_)));
        assert_eq!(desk.seen("cat").file.as_deref(), Some(&file[..]));
        assert_eq!(web.asked(), ["cat", "gone", "text"]);
        // Where no page draws, the source of a formula stays.
        assert_eq!(desk.find(&formula("x")), DrawingState::Awaited);

        // Whoever comes by again has the one that did not come tried once more, and no other.
        desk.see(HERE, "a", &all, Sight::Away);
        desk.see(HERE, "a", &all, Sight::OnScreen);
        web.answers("gone", Some(file));
        until(&gone, |state| matches!(state, DrawingState::Drawn(_)));
        assert!(is_drawn(&desk, &cat));
        assert_eq!(web.asked(), ["cat", "gone", "gone", "text"]);
        // An account that is gone takes them along once no page shows them.
        desk.forget();
        assert!(is_drawn(&desk, &cat));
        desk.leave(HERE, "a");
        assert!(desk.seen("cat").file.is_none() && desk.find(&cat) == DrawingState::Awaited);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_drawing_and_a_photo_in_avif_come_as_pixels_and_what_the_system_cannot_draw_is_refused() {
        let folder = std::env::temp_dir().join(format!("cp-desk-avif-{}", std::process::id()));
        let head = "<svg xmlns='http://www.w3.org/2000/svg' width='40' height='30'><rect width='40' height='30'";
        let web = Arc::new(Web::default());
        web.answers("drawing", Some(format!("{head}/></svg>").as_bytes()));
        web.answers("photo", Some(&crate::media_drawer::tests::blue_photo(&folder)));
        web.answers("cut", Some(head.as_bytes()));
        let desk = DrawingDesk::new(None, Some(web));
        let woken = woken(&desk);
        let all = ["drawing", "photo", "cut"].map(picture);
        desk.see(HERE, "a", &all, Sight::OnScreen);
        while all.iter().any(|one| desk.find(one) == DrawingState::Awaited) {
            woken.recv_timeout(SOON).unwrap();
        }
        let sizes = all.each_ref().map(|one| match desk.find(one) {
            DrawingState::Drawn(Drawn {
                width,
                height,
                picture: Some(Picture { width: across, height: down, .. }),
                ..
            }) => Some(([width, height], [across, down])),
            _ => None,
        });
        // A drawing has two pixels for a point, as the screen has, and a photo one for each of its own.
        assert_eq!(sizes, [Some(([40.0, 30.0], [80, 60])), Some(([48.0, 32.0], [48, 32])), None]);
        assert_eq!(desk.find(&all[2]), DrawingState::Refused("".into()));
    }

    #[test]
    fn a_drawing_the_system_draws_in_part_goes_to_the_page_and_its_words_stay_where_there_is_none() {
        let ((tell, told), (answers, answer)) = (mpsc::channel(), mpsc::channel());
        let page = Page { told: Mutex::new(tell), answers: Mutex::new(answer), opened: Mutex::default() };
        let all = ["labels", "cat"].map(picture);
        let seen = |page: Option<Arc<dyn DrawingPagePort>>| {
            let web = Arc::new(Web::default());
            web.answers("labels", Some(b"<svg width='40' height='30'><foreignObject/></svg>"));
            web.answers("cat", Some(include_bytes!("../../codepuppy-preview/samples/pillow.png")));
            let desk = DrawingDesk::new(page, Some(web));
            let woken = woken(&desk);
            desk.see(HERE, "a", &all, Sight::OnScreen);
            (desk, woken)
        };
        let (desk, woken) = seen(Some(Arc::new(page)));
        // Nobody asked for a formula, and there is a page all the same.
        let next = || told.recv_timeout(SOON).unwrap();
        let document = r#"<svg width="40" height="30" viewBox="0 0 40 30"><foreignObject/></svg>"#;
        assert_eq!([next(), next()], [String::from("open 1"), format!("{document} in 1 within 10s")]);
        assert_eq!(desk.find(&all[0]), DrawingState::Awaited);
        while !is_drawn(&desk, &all[1]) {
            woken.recv_timeout(SOON).unwrap();
        }
        let dot = Picture { width: 1, height: 1, rgba: Arc::new([9; 4]) };
        let drawn = Drawn { width: 40.0, height: 30.0, ascent: 30.0, margin: 0.0, picture: Some(dot), film: None };
        answers.send(Ok(drawn.clone())).unwrap();
        while desk.find(&all[0]) == DrawingState::Awaited {
            woken.recv_timeout(SOON).unwrap();
        }
        assert_eq!(desk.find(&all[0]), DrawingState::Drawn(drawn));
        assert!(told.try_recv().is_err(), "the other one is decoded here");

        let (desk, woken) = seen(None);
        while all.iter().any(|one| desk.find(one) == DrawingState::Awaited) {
            woken.recv_timeout(SOON).unwrap();
        }
        assert_eq!(desk.find(&all[0]), DrawingState::Refused("".into()));
        assert!(is_drawn(&desk, &all[1]));
    }

    #[test]
    fn what_is_seen_of_one_picture_is_had_without_the_pages_that_show_others() {
        let ((tell, told), (answers, answer)) = (mpsc::channel(), mpsc::channel());
        let page = Page { told: Mutex::new(tell), answers: Mutex::new(answer), opened: Mutex::default() };
        let desk = DrawingDesk::new(Some(Arc::new(page)), None);
        let pixels = |file: &[u8]| desk.pixels_of(Arc::from(file)).map(|seen| (seen.width, seen.height, seen.rgba));

        // A GIF of one pixel, which is red, then green, then blue.
        let mut moving = b"GIF89a\x01\0\x01\0\x91\0\0".to_vec();
        moving.extend([255, 0, 0, 0, 255, 0, 0, 0, 255, 0, 0, 0]);
        for colour in 0..3 {
            moving.extend(b"\x21\xf9\x04\0\x0a\0\0\0\x2c\0\0\0\0\x01\0\x01\0\0\x02\x02");
            moving.extend([0x44 | colour << 3, 1, 0]);
        }
        moving.push(0x3b);
        assert_eq!(pixels(&moving), Some((1, 1, Arc::from([255, 0, 0, 255]))), "the first");
        assert_eq!(pixels(b"no picture"), None);
        assert!(told.try_recv().is_err(), "none of these was for the page");

        // What the system would leave out is seen on the page, so it is in what is had of it.
        let labels = b"<svg width='40' height='30'><foreignObject/></svg>";
        let dot = Picture { width: 1, height: 1, rgba: Arc::new([9; 4]) };
        let drawn = Drawn { width: 40.0, height: 30.0, ascent: 30.0, margin: 0.0, picture: Some(dot), film: None };
        answers.send(Ok(drawn)).unwrap();
        assert_eq!(pixels(labels), Some((1, 1, Arc::from([9; 4]))));
        let document = r#"<svg width="40" height="30" viewBox="0 0 40 30"><foreignObject/></svg>"#;
        let next = || told.recv_timeout(SOON).unwrap();
        assert_eq!([next(), next()], [String::from("open 1"), format!("{document} in 1 within 10s")]);
        answers.send(Err(DrawingFailure::Lost)).unwrap();
        assert_eq!(pixels(labels), None);
        assert_eq!(desk.find(&picture("")), DrawingState::Awaited, "no page shows it");
    }

    /// Its memory is free for the next one then: no pixels are made of what the system still drew of it either.
    #[test]
    fn a_picture_whose_reader_does_not_end_is_lost_and_the_reader_hears_that_nobody_waits() {
        const PIXELS: &[u8] = include_bytes!("../../codepuppy-preview/samples/pillow.png");
        fn drawn(_: &[u8], _: MediaFormat) -> Option<Vec<u8>> {
            Some(PIXELS.to_vec())
        }
        let lost = PictureFound::Shown(DrawingState::Lost);
        let none = PictureFound::Shown(DrawingState::Refused("".into()));
        // As much of an AVIF as says that it is one.
        let photo = b"\0\0\0\x14ftypavif\0\0\0\0avif";
        for file in [PIXELS, b"<svg width='40' height='30'></svg>", photo] {
            let file: Arc<[u8]> = file.into();
            let in_time = PictureFound::of(&file, drawn, false, &CancellationToken::default());
            assert!(matches!(in_time, PictureFound::Shown(DrawingState::Drawn(_))), "{in_time:?}");
            let (tell, told) = mpsc::channel();
            let found = read_within(Duration::from_millis(20), move |cancel| {
                while !cancel.is_cancelled() {
                    thread::yield_now();
                }
                let too_late = PictureFound::of(&file, drawn, false, cancel);
                tell.send(too_late.clone()).ok();
                too_late
            });
            assert_eq!(found, lost);
            assert_eq!(told.recv_timeout(SOON).unwrap(), none);
        }
        assert_eq!(read_within(SOON, |_| PictureFound::Shown(DrawingState::Refused("".into()))), none);
        assert_eq!(read_within(SOON, |_| panic!("one that is too much")), lost);
    }

    /// As many as are loaded at the same time end their threads, and the next one is there all the same.
    #[test]
    fn a_file_that_ends_who_reads_it_holds_up_no_other_picture() {
        struct Falls;
        impl PictureFilePort for Falls {
            fn picture_file(&self, address: &str) -> Option<Vec<u8>> {
                assert_eq!(address, "cat", "one that is too much");
                Some(include_bytes!("../../codepuppy-preview/samples/pillow.png").to_vec())
            }
        }
        let desk = DrawingDesk::new(None, Some(Arc::new(Falls)));
        let woken = woken(&desk);
        let all: Vec<Drawing> = (0..12).map(|number| picture(&format!("falls {number}"))).collect();
        desk.see(HERE, "a", &all, Sight::OnScreen);
        desk.see(HERE, "b", &[picture("cat")], Sight::OnScreen);
        while !is_drawn(&desk, &picture("cat")) || all.iter().any(|one| desk.find(one) != DrawingState::Lost) {
            woken.recv_timeout(SOON).unwrap();
        }
    }
}
