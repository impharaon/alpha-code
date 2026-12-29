//! Formulas, diagrams and pictures of an answer. A page of the application draws the first two with the libraries of
//! the released client, one at a time; the file of a picture is loaded from where the answer says it is, and the page
//! draws it where the system would not, or would leave something of it out. What came out is kept here for as long as
//! somebody looks at it.
//!
//! [`DrawingShelf`] decides what is done next, how long it may take and which pixels are given back. It does nothing
//! of it and has no clock: who has the page does one [step](DrawingShelf::next_step) after the other, who loads does
//! what is due for the [pictures](DrawingShelf::next_picture), and both say what came of it.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use codepuppy_contracts::entities::WindowId;
use codepuppy_contracts::primitives::Sha256Digest;

use crate::image::{SmallPicture, decode_shown, for_page, pictures_in, png_of};
use crate::{CancellationToken, DrawMedia, Picture};

/// How long the page may take for one drawing. After that its source is shown, and the page that did not answer is
/// closed.
const DRAWN_WITHIN: Duration = Duration::from_secs(10);
/// How long it may take until the pixels of a picture that came are there, with the time a program of the system takes
/// for them. After that its words are shown, and the next one has its turn.
const DECODED_WITHIN: Duration = Duration::from_secs(30);
/// How long the page is kept while there is nothing to draw.
const PAGE_KEPT: Duration = Duration::from_secs(30);
/// How many pixels the page draws for a point of a picture, in hundredths: two, as the screen has.
const PICTURE_SCALE: u16 = 200;

/// How many bytes of pixels are kept of drawings nobody looks at.
const MAX_IDLE_BYTES: usize = 64 * 1024 * 1024;
/// How many drawings are remembered that nobody shows.
const MAX_IDLE: usize = 512;
/// How many pictures are loaded at the same time, with those that wait to be decoded or for the page: one whose server
/// does not answer leaves the others theirs.
const LOADED_AT_ONCE: usize = 12;
/// How many bytes of files are kept of the pictures that were seen last, to show them again, copy and save them.
const MAX_FILE_BYTES: usize = 64 * 1024 * 1024;
/// How many bytes of pixels there are at most before the next picture waits until others are out of sight. An answer
/// can name any number of them, each as large as a picture can be, and be on the screen with all of them at once.
const MAX_SHOWN_BYTES: usize = 1024 * 1024 * 1024;

/// How many bytes of pixels all pictures of one that moves may take while it plays.
const MAX_FILM_BYTES: usize = 16 * 1024 * 1024;
/// How many of them there are at a time where all would take more: the first, the one that is seen and the next.
const AT_A_TIME: usize = 3;
/// The longest side of one that is played. A larger one stands still.
const LONGEST_PLAYED: u32 = 8192;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DrawingKind {
    /// A formula in TeX: between the words of a line, or on lines of its own.
    Formula { is_apart: bool },
    /// A diagram in the language of Mermaid.
    Diagram,
    /// A picture of the web, or one that is written into the answer itself. Its source is its address, and nothing
    /// else tells it from others.
    Picture,
}

/// A drawing as it is written, and all that its pixels depend on.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Drawing {
    pub kind: DrawingKind,
    pub source: Arc<str>,
    /// The size of the letters around a formula, in hundredths of a point. A diagram has sizes of its own.
    pub size: u16,
    /// The colour of a formula. A diagram has colours of its own, for a light or a dark window.
    pub ink: [u8; 3],
    pub is_dark: bool,
    /// How wide the place of a formula is, in points, for one that has to go on in the next line or stands at its
    /// edge. Any other is as wide as it is.
    pub width: Option<u16>,
    /// How many pixels a point has, in hundredths.
    pub scale: u16,
}

impl Drawing {
    /// What tells this drawing, made with these `libraries`, from every other.
    pub fn digest(&self, libraries: &str) -> Sha256Digest {
        let Self { kind, source, size, ink, is_dark, width, scale } = self;
        let look = format!("{libraries}\0{kind:?}\0{size}\0{ink:?}\0{is_dark}\0{width:?}\0{scale}\0{source}");
        Sha256Digest::hash_bytes(look.as_bytes())
    }

    /// The same for what is written, however it looks.
    fn written(&self) -> Sha256Digest {
        Sha256Digest::hash_bytes(format!("{:?}\0{}", self.kind, self.source).as_bytes())
    }
}

/// A drawing that was drawn. The sizes are in points.
#[derive(Clone, Debug, PartialEq)]
pub struct Drawn {
    pub width: f32,
    pub height: f32,
    /// How much of the height is above the line the letters stand on.
    pub ascent: f32,
    /// The picture is so much larger on every side, for what reaches over the edges.
    pub margin: f32,
    /// `None` once its pixels were given back. Of one that moves it is the picture that stands still.
    pub picture: Option<Picture>,
    /// What is played in its place where it moves.
    pub film: Option<Film>,
}

/// A picture that moves, for who plays it: a GIF, a WebP or a PNG with more than one picture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Film {
    pub file: Arc<[u8]>,
    /// How many bytes of pixels there are of it at most while it plays. Where all of its pictures would take more there
    /// are only the few that are next.
    pub held: usize,
}

impl Film {
    fn of(file: &Arc<[u8]>) -> Option<Self> {
        let ((width, height), pictures) = pictures_in(file)?;
        if pictures < 2 || width.max(height) > LONGEST_PLAYED {
            return None;
        }
        // Four bytes a pixel, and a third more for the smaller copies it is drawn from in a smaller place.
        let one = (width as usize * height as usize * 16).div_ceil(3);
        let all = one.saturating_mul(pictures);
        let held = if all > MAX_FILM_BYTES { one * AT_A_TIME } else { all };
        Some(Self { file: Arc::clone(file), held })
    }
}

/// What became of a drawing.
#[derive(Clone, Debug, PartialEq)]
pub enum DrawingState {
    /// Nobody drew it yet.
    Awaited,
    Drawn(Drawn),
    /// The library says what is wrong with the source, in its own words. Of a picture: its file is none that can be
    /// shown.
    Refused(Arc<str>),
    /// It took too long, or its page ended with it. It is not tried again.
    Lost,
    /// There was no page to draw it, or the file of a picture did not come. Another try is made when somebody comes
    /// near it again.
    Unloaded,
}

impl DrawingState {
    /// What is shown of `file`, which came as a picture: one that is as large as it has pixels, or as it says of a drawing
    /// (SVG). What is not decoded here is drawn by `draw`. It takes its time, and ends early when nobody waits for it.
    pub fn of_picture(file: &Arc<[u8]>, draw: DrawMedia, cancel: &CancellationToken) -> Self {
        let Some(SmallPicture { picture, size: (width, height) }) = decode_shown(file, draw, cancel) else {
            return Self::Refused("".into());
        };
        let [width, height] = [width, height].map(|side| side as f32);
        let film = Film::of(file);
        Self::Drawn(Drawn { width, height, ascent: height, margin: 0.0, picture: Some(picture), film })
    }
}

/// What was found in the file of a picture.
#[derive(Clone, Debug, PartialEq)]
pub enum PictureFound {
    /// What is shown of it, or that nothing is.
    Shown(DrawingState),
    /// A drawing (SVG) the system does not draw, or would leave something out of. The page draws this document of it.
    ForPage(Arc<str>),
}

impl PictureFound {
    /// Looks into `file`, as [`DrawingState::of_picture`] does. Where nobody `has_page` nothing is for it.
    pub fn of(file: &Arc<[u8]>, draw: DrawMedia, has_page: bool, cancel: &CancellationToken) -> Self {
        let state = DrawingState::of_picture(file, draw, cancel);
        let is_open = has_page && matches!(state, DrawingState::Refused(_));
        match is_open.then(|| for_page(file)).flatten() {
            Some(document) => Self::ForPage(document.into()),
            None => Self::Shown(state),
        }
    }
}

/// Why the page drew nothing.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DrawingFailure {
    /// What the library says is wrong with the source.
    #[error("the source is refused: {0}")]
    Refused(String),
    /// The page did not answer in time, ended with this drawing, or could draw nothing.
    #[error("the page drew nothing")]
    Lost,
    /// The page was closed before it was asked, or could not be loaded.
    #[error("there is no page to draw it")]
    NoPage,
}

/// What whoever has the page does next.
#[derive(Clone, Debug, PartialEq)]
pub enum PageStep {
    /// Open a page, and say whether [there is one](DrawingShelf::opened).
    Open,
    /// Have the page draw this and wait for it no longer, and say what [came](DrawingShelf::drawn). The source of a
    /// picture is no address here, but the document it is drawn from.
    Draw { drawing: Drawing, within: Duration },
    /// Close the page.
    Close,
    /// Nothing is to be drawn. The next step is asked for as soon as something is, or after this time, which is
    /// [said](DrawingShelf::waited).
    Wait(Duration),
    /// There is no page, and nothing is to be drawn.
    Rest,
}

/// The page, as far as its steps go.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Page {
    #[default]
    None,
    Open,
    /// There was nothing to draw for as long as it is kept.
    Idle,
    /// It did not draw what it was given.
    Spent,
}

/// What is done for a picture, on whatever thread has the time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PictureWork {
    /// Load the file at this address, and say what [came](DrawingShelf::loaded).
    Load(Arc<str>),
    /// Look [what is in this file](PictureFound::of), wait for that no longer, and say what was
    /// [found](DrawingShelf::decoded): it is [lost](DrawingState::Lost) when it took too long.
    Decode { file: Arc<[u8]>, within: Duration },
}

/// The file of a picture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PictureFile {
    pub bytes: Arc<[u8]>,
    /// What tells it from every other that stood or will stand at its address.
    digest: Sha256Digest,
}

impl PictureFile {
    /// It takes its time.
    pub fn new(bytes: impl Into<Arc<[u8]>>) -> Self {
        let bytes = bytes.into();
        Self { digest: Sha256Digest::hash_bytes(&bytes), bytes }
    }
}

/// A picture as it is on the page at one moment, to be saved like that whatever becomes of the page and the address.
#[derive(Clone, Debug, PartialEq)]
pub struct SeenPicture {
    pub address: Arc<str>,
    /// The file it is from, if that is still here.
    pub file: Option<Arc<[u8]>>,
    digest: Option<Sha256Digest>,
    /// `None` where only the words of it are shown.
    pixels: Option<Picture>,
}

impl SeenPicture {
    /// The file that is saved, now that `came` from its address: the one it is from, or else a PNG of what is shown. It
    /// takes its time.
    pub fn saved(self, came: Option<PictureFile>) -> Option<Arc<[u8]>> {
        let is_it = |came: &PictureFile| self.pixels.is_none() || Some(came.digest) == self.digest;
        let came = came.filter(is_it).map(|came| came.bytes);
        self.file.or(came).or_else(|| Some(png_of(self.pixels.as_ref()?)?.into()))
    }
}

/// How near somebody who shows a drawing is to seeing it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Sight {
    Away,
    /// It comes into view when the page moves on a little.
    Near,
    OnScreen,
}

/// Who shows a drawing: a part of the page of a window, by its name there.
type Viewer = (WindowId, String);

#[derive(Debug)]
struct Entry {
    drawing: Drawing,
    state: DrawingState,
    /// The file of a picture, as long as it is kept, and which one came last: its pixels are of that.
    file: Option<Arc<[u8]>>,
    came: Option<Sha256Digest>,
    /// What the page draws of a picture, until it is given that.
    document: Option<Arc<str>>,
    /// Who shows it.
    viewers: BTreeMap<Viewer, Sight>,
    /// When it was asked for first since it was last away, and when somebody last saw it. Both count what
    /// happened here.
    asked: u64,
    seen: u64,
    /// Whether it stays for a while when nobody shows it any more. One of an account that is gone does not.
    is_kept: bool,
}

impl Entry {
    fn sight(&self) -> Sight {
        self.viewers.values().copied().max().unwrap_or(Sight::Away)
    }

    /// What there is of it to be shown, in bytes.
    fn bytes(&self) -> usize {
        let DrawingState::Drawn(Drawn { picture, film, .. }) = &self.state else { return 0 };
        let played = film.as_ref().map_or(0, |film| film.held.saturating_add(film.file.len()));
        picture.as_ref().map_or(0, |picture| picture.rgba.len()).saturating_add(played)
    }

    /// Whether somebody who comes near has to wait for it.
    fn is_wanting(&self) -> bool {
        matches!(self.state, DrawingState::Awaited | DrawingState::Drawn(Drawn { picture: None, .. }))
    }

    fn is_due(&self) -> bool {
        self.is_wanting() && self.sight() > Sight::Away
    }

    fn is_picture(&self) -> bool {
        self.drawing.kind == DrawingKind::Picture
    }

    /// Whether the page is what draws it.
    fn is_for_page(&self) -> bool {
        !self.is_picture() || self.document.is_some()
    }

    /// What the page is given of it.
    fn on_page(&mut self) -> Drawing {
        match self.document.take() {
            Some(source) => Drawing { source, scale: PICTURE_SCALE, ..self.drawing.clone() },
            None => self.drawing.clone(),
        }
    }
}

/// The drawings of every window.
#[derive(Debug)]
pub struct DrawingShelf {
    /// The names and versions of the libraries they are drawn with.
    libraries: String,
    entries: BTreeMap<Sha256Digest, Entry>,
    page: Page,
    /// The one that is drawn now, with what the page is given of it, and whether a page went before it could draw it.
    current: Option<(Sha256Digest, Drawing)>,
    has_lost_page: bool,
    /// The pictures whose files are loaded now, and the one that is decoded: that may need much memory.
    loading: BTreeSet<Sha256Digest>,
    decoding: Option<Sha256Digest>,
    /// [`MAX_SHOWN_BYTES`].
    room: usize,
    /// What was written in those that were lost, in any look.
    lost: BTreeSet<Sha256Digest>,
    /// When something changed last for each who shows a drawing.
    news: BTreeMap<Viewer, u64>,
    /// Counts what happened here.
    now: u64,
}

impl DrawingShelf {
    pub fn new(libraries: impl Into<String>) -> Self {
        let (entries, page, current, has_lost_page, loading, decoding, lost, news, now) = Default::default();
        Self {
            libraries: libraries.into(),
            entries,
            page,
            current,
            has_lost_page,
            loading,
            decoding,
            room: MAX_SHOWN_BYTES,
            lost,
            news,
            now,
        }
    }

    /// What there is of `drawing` now.
    pub fn find(&self, drawing: &Drawing) -> DrawingState {
        match self.entries.get(&drawing.digest(&self.libraries)) {
            Some(entry) => entry.state.clone(),
            None if self.lost.contains(&drawing.written()) => DrawingState::Lost,
            None => DrawingState::Awaited,
        }
    }

    /// A number that is larger after something changed for one of the viewers of `window` whose names begin with
    /// `viewers`.
    pub fn news(&self, window: WindowId, viewers: &str) -> u64 {
        let all = self.news.range((window, viewers.to_owned())..);
        let all = all.take_while(|((at, name), _)| *at == window && name.starts_with(viewers));
        all.map(|(_, when)| *when).max().unwrap_or_default()
    }

    /// `viewer` in `window` shows `drawings` and nothing else, and is so near to seeing them. Returns whether the
    /// page has something to draw then. There may be something [to do](Self::next_picture) for pictures as well.
    pub fn see(&mut self, window: WindowId, viewer: &str, drawings: &[Drawing], sight: Sight) -> bool {
        let viewer = (window, viewer.to_owned());
        self.now += 1;
        let now = self.now;
        let shown: BTreeMap<_, _> = drawings.iter().map(|drawing| (drawing.digest(&self.libraries), drawing)).collect();
        for (digest, entry) in &mut self.entries {
            if !shown.contains_key(digest) {
                entry.viewers.remove(&viewer);
            }
        }
        let mut is_wanting = false;
        for (digest, drawing) in shown {
            let is_lost = self.lost.contains(&drawing.written());
            let state = if is_lost { DrawingState::Lost } else { DrawingState::Awaited };
            let entry = self.entries.entry(digest).or_insert_with(|| Entry {
                drawing: drawing.clone(),
                state,
                file: None,
                came: None,
                document: None,
                viewers: BTreeMap::new(),
                asked: now,
                seen: now,
                is_kept: true,
            });
            if entry.sight() == Sight::Away {
                entry.asked = now;
                if entry.state == DrawingState::Unloaded {
                    entry.state = DrawingState::Awaited;
                }
            }
            entry.viewers.insert(viewer.clone(), sight);
            entry.seen = now;
            is_wanting |= entry.is_for_page() && entry.is_due();
        }
        self.give_back();
        is_wanting
    }

    /// `viewer` in `window` is gone.
    pub fn leave(&mut self, window: WindowId, viewer: &str) {
        self.leave_if(|(at, name)| *at == window && name == viewer);
    }

    /// `window` is closed.
    pub fn close(&mut self, window: WindowId) {
        self.leave_if(|(at, _)| *at == window);
    }

    fn leave_if(&mut self, is_gone: impl Fn(&Viewer) -> bool) {
        for entry in self.entries.values_mut() {
            entry.viewers.retain(|viewer, _| !is_gone(viewer));
        }
        self.news.retain(|viewer, _| !is_gone(viewer));
        self.give_back();
    }

    /// What is done with the page now. What came of a step is said before the next one is asked for. Of the drawings
    /// on the screen the one that was asked for first is drawn first, and then those that are near; what nobody is
    /// near to any more is not drawn.
    pub fn next_step(&mut self) -> PageStep {
        if self.page == Page::Spent {
            self.page = Page::None;
            return PageStep::Close;
        }
        if self.current.is_none() {
            let next = self.due(true).first().map(|(digest, _)| **digest);
            self.current = next.and_then(|digest| Some((digest, self.entries.get_mut(&digest)?.on_page())));
            self.has_lost_page = false;
        }
        let drawing = self.current.as_ref().map(|(_, drawing)| drawing.clone());
        match (self.page, drawing) {
            (Page::None, None) => PageStep::Rest,
            (Page::None, Some(_)) => PageStep::Open,
            (_, Some(drawing)) => PageStep::Draw { drawing, within: DRAWN_WITHIN },
            (Page::Open, None) => PageStep::Wait(PAGE_KEPT),
            (Page::Idle | Page::Spent, None) => {
                self.page = Page::None;
                PageStep::Close
            }
        }
    }

    /// Which one is drawn now.
    fn current(&self) -> Option<Sha256Digest> {
        self.current.as_ref().map(|(digest, _)| *digest)
    }

    /// A page was opened, or there is none.
    pub fn opened(&mut self, is_there: bool) {
        if is_there {
            self.page = Page::Open;
        } else if let Some(current) = self.current() {
            self.done(current, DrawingState::Unloaded);
        }
    }

    /// Nothing was to be drawn for as long as the page is kept.
    pub fn waited(&mut self) {
        self.page = Page::Idle;
    }

    /// What came of the drawing the page was given.
    pub fn drawn(&mut self, came: Result<Drawn, DrawingFailure>) {
        self.page = Page::Open;
        let state = match came {
            Ok(drawn) => DrawingState::Drawn(drawn),
            Err(DrawingFailure::Refused(why)) => DrawingState::Refused(why.into()),
            Err(failure) => {
                self.page = Page::Spent;
                // A page that ended with its account or by itself, while it had nothing to do, took nothing with it:
                // the next one draws it.
                if failure == DrawingFailure::NoPage && !std::mem::replace(&mut self.has_lost_page, true) {
                    return;
                }
                if failure == DrawingFailure::Lost { DrawingState::Lost } else { DrawingState::Unloaded }
            }
        };
        if let Some(current) = self.current() {
            self.done(current, state);
        }
    }

    /// What is done next for a picture, in the same order; several are loaded at the same time, and one is decoded.
    /// `None` while no more may be, or while there are more pixels than fit.
    pub fn next_picture(&mut self) -> Option<(Sha256Digest, PictureWork)> {
        if self.entries.values().map(Entry::bytes).fold(0, usize::saturating_add) >= self.room {
            return None;
        }
        let due = self.due(false);
        let come: Vec<_> = due.iter().filter_map(|(digest, entry)| Some((**digest, entry.file.clone()?))).collect();
        if self.decoding.is_none()
            && let Some((digest, file)) = come.first()
        {
            self.decoding = Some(*digest);
            return Some((*digest, PictureWork::Decode { file: Arc::clone(file), within: DECODED_WITHIN }));
        }
        let for_page = self.entries.values().filter(|entry| entry.document.is_some()).count();
        if self.loading.len() + come.len() + for_page >= LOADED_AT_ONCE {
            return None;
        }
        let (digest, entry) = due.into_iter().find(|(_, entry)| entry.file.is_none())?;
        let (digest, address) = (*digest, Arc::clone(&entry.drawing.source));
        self.loading.insert(digest);
        Some((digest, PictureWork::Load(address)))
    }

    /// What is next of those the page draws, or of the others, and what comes after it.
    fn due(&self, is_for_page: bool) -> Vec<(&Sha256Digest, &Entry)> {
        let is_due = |digest: &Sha256Digest, entry: &Entry| {
            entry.is_for_page() == is_for_page && entry.is_due() && !self.is_taken(digest)
        };
        let mut due: Vec<_> = self.entries.iter().filter(|(digest, entry)| is_due(digest, entry)).collect();
        due.sort_by_key(|(_, entry)| (Reverse(entry.sight()), entry.asked));
        due
    }

    /// Whether somebody has it in hand.
    fn is_taken(&self, digest: &Sha256Digest) -> bool {
        [self.current(), self.decoding].contains(&Some(*digest)) || self.loading.contains(digest)
    }

    /// The picture at `address` as it is shown now.
    pub fn seen(&self, address: &str) -> SeenPicture {
        let is_it = |entry: &&Entry| entry.is_picture() && *entry.drawing.source == *address;
        let entry = self.entries.values().filter(is_it).max_by_key(|entry| (entry.bytes() > 0, entry.file.is_some()));
        let drawn = entry.and_then(|entry| match &entry.state {
            DrawingState::Drawn(drawn) => Some(drawn),
            _ => None,
        });
        let pixels = drawn.and_then(|drawn| drawn.picture.clone());
        let (file, digest) = entry.map(|entry| (entry.file.clone(), entry.came)).unwrap_or_default();
        // One that moves is played from its file.
        let file = file.or_else(|| Some(Arc::clone(&drawn?.film.as_ref()?.file)));
        SeenPicture { address: address.into(), file, digest, pixels }
    }

    /// The file of the picture `digest` came, or none did.
    pub fn loaded(&mut self, digest: Sha256Digest, file: Option<PictureFile>) {
        let Some(file) = file else { return self.done(digest, DrawingState::Unloaded) };
        self.loading.remove(&digest);
        if let Some(entry) = self.entries.get_mut(&digest) {
            (entry.file, entry.came) = (Some(file.bytes), Some(file.digest));
        }
        self.give_back();
    }

    /// What was found in the file of the picture `digest`. Returns whether the page has something to draw then.
    pub fn decoded(&mut self, digest: Sha256Digest, found: PictureFound) -> bool {
        let document = match found {
            PictureFound::Shown(state) => {
                self.done(digest, state);
                return false;
            }
            PictureFound::ForPage(document) => document,
        };
        self.decoding.take_if(|decoding| *decoding == digest);
        if let Some(entry) = self.entries.get_mut(&digest) {
            entry.document = Some(document);
        }
        self.give_back();
        self.entries.get(&digest).is_some_and(Entry::is_for_page)
    }

    /// What became of the drawing `digest`, which was given out to be drawn, loaded or decoded.
    pub fn done(&mut self, digest: Sha256Digest, state: DrawingState) {
        self.current.take_if(|(current, _)| *current == digest);
        self.decoding.take_if(|decoding| *decoding == digest);
        self.loading.remove(&digest);
        self.now += 1;
        let Some(entry) = self.entries.get_mut(&digest) else { return };
        if state == DrawingState::Lost {
            let written = entry.drawing.written();
            self.lost.insert(written);
            // Neither is it tried in another colour or at another size.
            for entry in self.entries.values_mut().filter(|entry| entry.is_wanting()) {
                if entry.drawing.written() == written {
                    entry.state = DrawingState::Lost;
                    told(&mut self.news, self.now, entry);
                }
            }
        } else {
            entry.state = state;
            told(&mut self.news, self.now, entry);
        }
        self.give_back();
    }

    /// Forgets every drawing: they are of an account that is gone. One that a page still shows goes with the page,
    /// which would not ask for it again.
    pub fn forget(&mut self) {
        for entry in self.entries.values_mut() {
            entry.is_kept = false;
        }
        self.give_back();
    }

    /// Gives pixels back that nobody looks at, those first that were seen the longest ago. Their place stays as
    /// large as it was, and they are drawn again when somebody comes near. Files go in the same order.
    fn give_back(&mut self) {
        let has_file = |entry: &&mut Entry| entry.file.is_some() || entry.document.is_some();
        let mut files: Vec<_> = self.entries.values_mut().filter(has_file).collect();
        files.sort_by_key(|entry| Reverse((entry.is_due(), entry.sight(), entry.seen)));
        let mut kept = 0_usize;
        for entry in files {
            kept = kept.saturating_add(entry.file.as_ref().map_or(0, |file| file.len()));
            // One that waits to be decoded would only be loaded again.
            if entry.is_due() {
                continue;
            }
            // What the page would draw is found in the file once more.
            entry.document = None;
            if kept > MAX_FILE_BYTES {
                entry.file = None;
            }
        }
        let away = |entry: &Entry| entry.sight() == Sight::Away;
        let mut idle: Vec<_> = self.entries.iter().filter(|(_, entry)| away(entry)).collect();
        idle.sort_by_key(|(_, entry)| Reverse(entry.seen));
        let mut bytes = 0_usize;
        let mut count = 0_usize;
        let (mut unshown, mut gone) = (Vec::new(), Vec::new());
        for (digest, entry) in idle {
            bytes = bytes.saturating_add(entry.bytes());
            if entry.bytes() > 0 && bytes > MAX_IDLE_BYTES {
                unshown.push(*digest);
            }
            if entry.viewers.is_empty() {
                count += 1;
                let is_over = count > MAX_IDLE || !entry.is_kept || entry.state == DrawingState::Awaited;
                if is_over && !self.is_taken(digest) {
                    gone.push(*digest);
                }
            }
        }
        for digest in unshown {
            if let Some(entry) = self.entries.get_mut(&digest)
                && let DrawingState::Drawn(drawn) = &mut entry.state
            {
                (drawn.picture, drawn.film) = (None, None);
                told(&mut self.news, self.now, entry);
            }
        }
        for digest in gone {
            self.entries.remove(&digest);
        }
    }
}

/// Something changed `now` for all who show `entry`.
fn told(news: &mut BTreeMap<Viewer, u64>, now: u64, entry: &Entry) {
    news.extend(entry.viewers.keys().map(|viewer| (viewer.clone(), now)));
}

#[cfg(test)]
#[allow(clippy::panic)]
mod tests {
    use super::*;
    use crate::MediaFormat;
    use crate::image::tests::{AVIF, FRAMES, bytes_of, moving_png, moving_webp};

    const HERE: WindowId = WindowId::new(1);
    const THERE: WindowId = WindowId::new(2);

    fn formula(source: &str) -> Drawing {
        Drawing {
            kind: DrawingKind::Formula { is_apart: false },
            source: Arc::from(source),
            size: 1400,
            ink: [20, 20, 20],
            is_dark: false,
            width: None,
            scale: 200,
        }
    }

    fn picture(address: &str) -> Drawing {
        Drawing { kind: DrawingKind::Picture, ..formula(address) }
    }

    fn pixels(bytes: usize) -> Drawn {
        let picture = Picture { width: (bytes / 4) as u32, height: 1, rgba: vec![0; bytes].into() };
        Drawn { width: 9.0, height: 8.0, ascent: 6.0, margin: 2.0, picture: Some(picture), film: None }
    }

    /// What is shown of `file` where the system draws nothing.
    fn of(file: &[u8]) -> DrawingState {
        DrawingState::of_picture(&Arc::from(file), |_, _| None, &CancellationToken::default())
    }

    /// A GIF of this size in which a pixel is red, green and blue, a tenth of a second each, over and over.
    fn moving(width: u16, height: u16) -> Vec<u8> {
        let size = [width.to_le_bytes(), height.to_le_bytes()].concat();
        let mut file = [b"GIF89a".as_slice(), &size, &[0x91, 0, 0]].concat();
        file.extend([255, 0, 0, 0, 255, 0, 0, 0, 255, 0, 0, 0]);
        file.extend(b"\x21\xff\x0bNETSCAPE2.0\x03\x01\0\0\0");
        for colour in 0..3 {
            file.extend(b"\x21\xf9\x04\0\x0a\0\0\0\x2c\0\0\0\0\x01\0\x01\0\0\x02\x02");
            file.extend([0x44 | colour << 3, 1, 0]);
        }
        file.push(0x3b);
        file
    }

    fn see(shelf: &mut DrawingShelf, viewer: &str, drawing: &Drawing, sight: Sight) -> bool {
        shelf.see(HERE, viewer, std::slice::from_ref(drawing), sight)
    }

    /// The source of what the page is given next. It has one, and stays at that until it is `drawn`.
    fn next(shelf: &mut DrawingShelf) -> Option<String> {
        loop {
            match shelf.next_step() {
                PageStep::Open => shelf.opened(true),
                PageStep::Close => {}
                PageStep::Draw { drawing, .. } => return Some(drawing.source.to_string()),
                PageStep::Wait(_) | PageStep::Rest => return None,
            }
        }
    }

    /// All that may be done for pictures now: the addresses that are loaded and the sizes of the files that are
    /// decoded.
    fn work(shelf: &mut DrawingShelf) -> Vec<String> {
        let work = std::iter::from_fn(|| shelf.next_picture());
        let said = work.map(|(_, work)| match work {
            PictureWork::Load(address) => format!("load {address}"),
            PictureWork::Decode { file, .. } => format!("decode {}", file.len()),
        });
        said.collect()
    }

    fn loaded(shelf: &mut DrawingShelf, address: &str, bytes: usize) {
        shelf.loaded(picture(address).digest("test 1"), Some(PictureFile::new(vec![1; bytes])));
    }

    fn done(shelf: &mut DrawingShelf, address: &str, state: DrawingState) {
        shelf.done(picture(address).digest("test 1"), state);
    }

    #[test]
    fn those_on_the_screen_are_drawn_first_and_one_at_a_time() {
        let mut shelf = DrawingShelf::new("test 1");
        let [near, first, second] = ["near", "first", "second"].map(formula);
        assert!(see(&mut shelf, "a", &near, Sight::Near));
        assert!(shelf.see(HERE, "b", &[first.clone(), second.clone()], Sight::OnScreen));
        let one = next(&mut shelf);
        assert_eq!(next(&mut shelf), one, "one is drawn now");
        let (one, other) = if one.as_deref() == Some("first") { (first, second) } else { (second, first) };
        shelf.drawn(Ok(pixels(4)));
        assert_eq!(shelf.find(&one), DrawingState::Drawn(pixels(4)));
        assert_eq!(next(&mut shelf), Some(other.source.to_string()));
        shelf.drawn(Ok(pixels(4)));
        assert_eq!(next(&mut shelf), Some(String::from("near")));
        shelf.drawn(Err(DrawingFailure::Refused(String::from("no"))));
        assert_eq!(next(&mut shelf), None);
        assert_eq!(shelf.find(&near), DrawingState::Refused("no".into()));
        assert!(!see(&mut shelf, "a", &near, Sight::OnScreen), "it is not asked for again");
    }

    #[test]
    fn what_nobody_is_near_to_any_more_is_not_drawn() {
        let mut shelf = DrawingShelf::new("test 1");
        let [passed, gone, closed, stays] = ["passed", "gone", "closed", "stays"].map(formula);
        see(&mut shelf, "a", &passed, Sight::OnScreen);
        see(&mut shelf, "b", &gone, Sight::OnScreen);
        see(&mut shelf, "bc", &stays, Sight::Near);
        shelf.see(THERE, "b", std::slice::from_ref(&closed), Sight::OnScreen);
        see(&mut shelf, "a", &passed, Sight::Away);
        shelf.leave(HERE, "b");
        shelf.close(THERE);
        assert_eq!(next(&mut shelf), Some(String::from("stays")), "the name of another begins like that");
        shelf.drawn(Ok(pixels(4)));
        assert_eq!(next(&mut shelf), None);
        // One that is shown in two places counts as the nearer of them.
        see(&mut shelf, "d", &passed, Sight::OnScreen);
        assert_eq!(next(&mut shelf), Some(String::from("passed")));
    }

    #[test]
    fn every_look_is_a_drawing_of_its_own_and_those_who_show_it_hear_of_it() {
        let mut shelf = DrawingShelf::new("test 1");
        let light = formula("x");
        let looks = [
            Drawing { ink: [240, 240, 240], ..light.clone() },
            Drawing { is_dark: true, ..light.clone() },
            Drawing { size: 1800, ..light.clone() },
            Drawing { width: Some(300), ..light.clone() },
            Drawing { scale: 400, ..light.clone() },
            Drawing { kind: DrawingKind::Formula { is_apart: true }, ..light.clone() },
            Drawing { kind: DrawingKind::Diagram, ..light.clone() },
        ];
        see(&mut shelf, "chat:block1", &light, Sight::OnScreen);
        see(&mut shelf, "chat:block2", &light, Sight::Away);
        assert_eq!(shelf.news(HERE, ""), 0);
        next(&mut shelf);
        shelf.drawn(Ok(pixels(4)));
        assert_eq!(shelf.find(&light), DrawingState::Drawn(pixels(4)));
        for look in &looks {
            assert_eq!(shelf.find(look), DrawingState::Awaited, "{look:?}");
        }
        assert_ne!(light.digest("test 1"), light.digest("test 2"), "another library draws it another way");
        let news = |shelf: &DrawingShelf| {
            ["chat", "chat:block1", "chat:block2", "chat:block3"].map(|viewers| shelf.news(HERE, viewers))
        };
        let before = news(&shelf);
        assert!(before[0] > 0);
        assert_eq!(before, [before[0], before[0], before[0], 0]);
        assert_eq!(shelf.news(THERE, ""), 0, "another window hears nothing");
        // What comes later is always more, also once somebody left.
        see(&mut shelf, "chat:block2", &looks[0], Sight::OnScreen);
        shelf.leave(HERE, "chat:block1");
        next(&mut shelf);
        shelf.drawn(Ok(pixels(4)));
        let after = news(&shelf);
        assert!(after[0] > before[0] && after[1] == 0 && after[2] == after[0], "{after:?}");
        shelf.close(HERE);
        assert_eq!(news(&shelf), [0; 4]);
    }

    #[test]
    fn the_page_is_opened_for_the_first_drawing_and_closed_when_none_came_for_a_while() {
        let mut shelf = DrawingShelf::new("test 1");
        assert_eq!(shelf.next_step(), PageStep::Rest, "nothing is opened ahead");
        let draw = |source: &str| PageStep::Draw { drawing: formula(source), within: Duration::from_secs(10) };
        see(&mut shelf, "a", &formula("one"), Sight::Near);
        assert_eq!(shelf.next_step(), PageStep::Open);
        shelf.opened(true);
        assert_eq!(shelf.next_step(), draw("one"));
        shelf.drawn(Ok(pixels(4)));
        assert_eq!(shelf.next_step(), PageStep::Wait(Duration::from_secs(30)));
        // One that comes just then still has it.
        see(&mut shelf, "a", &formula("two"), Sight::OnScreen);
        shelf.waited();
        assert_eq!(shelf.next_step(), draw("two"));
        shelf.drawn(Err(DrawingFailure::Refused(String::from("no"))));
        assert_eq!(shelf.next_step(), PageStep::Wait(Duration::from_secs(30)), "it is as good as before");
        shelf.waited();
        assert_eq!([shelf.next_step(), shelf.next_step()], [PageStep::Close, PageStep::Rest]);
        see(&mut shelf, "a", &formula("three"), Sight::OnScreen);
        assert_eq!(shelf.next_step(), PageStep::Open);
    }

    #[test]
    fn a_page_that_went_with_its_account_took_nothing_with_it_but_one_that_does_not_answer_did() {
        let mut shelf = DrawingShelf::new("test 1");
        let [good, bad, last] = ["good", "bad", "last"].map(formula);
        see(&mut shelf, "a", &good, Sight::OnScreen);
        assert_eq!(next(&mut shelf), Some(String::from("good")));
        shelf.drawn(Err(DrawingFailure::NoPage));
        assert_eq!([shelf.next_step(), shelf.next_step()], [PageStep::Close, PageStep::Open], "in the next one");
        shelf.opened(true);
        assert_eq!(next(&mut shelf), Some(String::from("good")));
        shelf.drawn(Ok(pixels(4)));
        // The page of a drawing it could not draw is not used again, and the others have a new one.
        see(&mut shelf, "b", &bad, Sight::OnScreen);
        assert_eq!(next(&mut shelf), Some(String::from("bad")));
        see(&mut shelf, "c", &last, Sight::OnScreen);
        shelf.drawn(Err(DrawingFailure::Lost));
        assert_eq!([shelf.next_step(), shelf.next_step()], [PageStep::Close, PageStep::Open]);
        assert_eq!(shelf.find(&bad), DrawingState::Lost);
        // It is not opened over and over.
        shelf.opened(true);
        assert_eq!(next(&mut shelf), Some(String::from("last")));
        shelf.drawn(Err(DrawingFailure::NoPage));
        assert_eq!(next(&mut shelf), Some(String::from("last")));
        shelf.drawn(Err(DrawingFailure::NoPage));
        assert_eq!((shelf.find(&last), next(&mut shelf)), (DrawingState::Unloaded, None));
    }

    #[test]
    fn without_a_page_the_source_stays_until_somebody_comes_near_again() {
        let mut shelf = DrawingShelf::new("test 1");
        let one = formula("one");
        see(&mut shelf, "a", &one, Sight::OnScreen);
        assert_eq!(shelf.next_step(), PageStep::Open);
        shelf.opened(false);
        assert_eq!((shelf.find(&one), shelf.next_step()), (DrawingState::Unloaded, PageStep::Rest));
        assert!(!see(&mut shelf, "a", &one, Sight::OnScreen), "it is not tried over and over");
        see(&mut shelf, "a", &one, Sight::Away);
        assert!(see(&mut shelf, "a", &one, Sight::OnScreen));
        assert_eq!(next(&mut shelf), Some(String::from("one")));
    }

    #[test]
    fn one_that_was_lost_is_not_tried_again_in_any_look() {
        let mut shelf = DrawingShelf::new("test 1");
        let light = Drawing { kind: DrawingKind::Diagram, ..formula("loops") };
        let dark = Drawing { is_dark: true, ..light.clone() };
        let other = formula("loops");
        see(&mut shelf, "a", &light, Sight::OnScreen);
        see(&mut shelf, "b", &dark, Sight::Near);
        next(&mut shelf);
        shelf.drawn(Err(DrawingFailure::Lost));
        assert_eq!([shelf.find(&light), shelf.find(&dark)], [DrawingState::Lost, DrawingState::Lost]);
        let [one, other_one] = ["a", "b"].map(|viewer| shelf.news(HERE, viewer));
        assert!(one > 0 && one == other_one, "both hear of it");
        assert_eq!(next(&mut shelf), None);
        shelf.forget();
        let large = Drawing { scale: 400, ..light };
        assert!(!see(&mut shelf, "a", &large, Sight::OnScreen));
        assert_eq!(shelf.find(&large), DrawingState::Lost);
        assert!(see(&mut shelf, "a", &other, Sight::OnScreen), "a formula is no diagram");
    }

    #[test]
    fn what_another_account_showed_is_forgotten_as_soon_as_no_page_shows_it() {
        let mut shelf = DrawingShelf::new("test 1");
        let all = ["left", "shown", "in hand", "waits"];
        let shows = |shelf: &mut DrawingShelf, source: &str| see(shelf, source, &formula(source), Sight::OnScreen);
        let drawn =
            |shelf: &DrawingShelf| all.map(|source| shelf.find(&formula(source)) == DrawingState::Drawn(pixels(4)));
        for source in &all[..2] {
            shows(&mut shelf, source);
            next(&mut shelf);
            shelf.drawn(Ok(pixels(4)));
        }
        shelf.leave(HERE, "left");
        shows(&mut shelf, "in hand");
        next(&mut shelf);
        shows(&mut shelf, "waits");
        assert_eq!(drawn(&shelf), [true, true, false, false]);
        shelf.forget();
        assert_eq!(drawn(&shelf), [false, true, false, false]);
        // A page says only what is new to it: nobody would ask again for what it shows.
        shelf.drawn(Ok(pixels(4)));
        assert_eq!((drawn(&shelf), next(&mut shelf).as_deref()), ([false, true, true, false], Some("waits")));
        all.iter().for_each(|viewer| shelf.leave(HERE, viewer));
        shelf.drawn(Ok(pixels(4)));
        assert_eq!((drawn(&shelf), next(&mut shelf)), ([false; 4], None));
    }

    #[test]
    fn pixels_nobody_looks_at_are_given_back_and_their_place_is_kept() {
        let mut shelf = DrawingShelf::new("test 1");
        let all: Vec<_> = (0..4).map(|number| formula(&number.to_string())).collect();
        for (number, drawing) in all.iter().enumerate() {
            see(&mut shelf, &number.to_string(), drawing, Sight::OnScreen);
            next(&mut shelf);
            shelf.drawn(Ok(pixels(MAX_IDLE_BYTES / 2)));
        }
        let has_pixels = |shelf: &DrawingShelf| {
            let of = |drawing| matches!(shelf.find(drawing), DrawingState::Drawn(Drawn { picture: Some(_), .. }));
            all.iter().map(of).collect::<Vec<_>>()
        };
        assert_eq!(has_pixels(&shelf), [true; 4], "all of them are seen");
        for (number, drawing) in all.iter().enumerate().take(3) {
            see(&mut shelf, &number.to_string(), drawing, Sight::Away);
        }
        assert_eq!(has_pixels(&shelf), [false, true, true, true], "the one that was seen the longest ago");
        let DrawingState::Drawn(Drawn { width, height, picture: None, .. }) = shelf.find(&all[0]) else {
            panic!("{:?}", shelf.find(&all[0]));
        };
        assert_eq!([width, height], [9.0, 8.0]);
        assert!(shelf.news(HERE, "0") > shelf.news(HERE, "3"), "who still shows it hears that it is gone");
        assert!(see(&mut shelf, "0", &all[0], Sight::Near));
        assert_eq!(next(&mut shelf), Some(String::from("0")));
    }

    #[test]
    fn several_pictures_are_loaded_at_once_and_one_is_decoded() {
        let mut shelf = DrawingShelf::new("test 1");
        let addresses: Vec<_> = (10..=10 + LOADED_AT_ONCE).map(|number| number.to_string()).collect();
        let all: Vec<_> = addresses.iter().map(|address| picture(address)).collect();
        assert!(!shelf.see(HERE, "a", &all, Sight::Near), "there is nothing to draw");
        assert!(shelf.see(HERE, "b", &[formula("x"), picture("seen")], Sight::OnScreen));
        assert_eq!(next(&mut shelf), Some(String::from("x")), "none keeps a drawing waiting");
        let first = work(&mut shelf);
        assert_eq!((first.len(), &*first[0]), (LOADED_AT_ONCE, "load seen"));
        let waits: Vec<_> = first[1..4].iter().filter_map(|work| work.strip_prefix("load ")).collect();

        // Those that wait for the decoder count as well.
        loaded(&mut shelf, "seen", 5);
        assert_eq!(work(&mut shelf).len(), 2, "it is decoded, and another one is loaded");
        waits.iter().zip(1..).for_each(|(address, bytes)| loaded(&mut shelf, address, bytes));
        assert_eq!(work(&mut shelf), Vec::<String>::new());
        done(&mut shelf, "seen", DrawingState::Drawn(pixels(4)));
        let second = work(&mut shelf);
        assert!(second.len() == 2 && second[0].starts_with("decode "), "{second:?}");

        // One that is gone from the page meanwhile leaves its place to the next as well.
        shelf.leave(HERE, "a");
        shelf.see(HERE, "c", &[picture("late")], Sight::OnScreen);
        assert_eq!(work(&mut shelf), ["load late"]);
    }

    #[test]
    fn a_picture_that_did_not_come_is_tried_again_but_not_a_file_that_is_none() {
        let mut shelf = DrawingShelf::new("test 1");
        let both = ["away", "none"].map(picture);
        shelf.see(HERE, "a", &both, Sight::OnScreen);
        assert_eq!(work(&mut shelf).len(), 2);
        shelf.loaded(both[0].digest("test 1"), None);
        loaded(&mut shelf, "none", 3);
        assert_eq!(work(&mut shelf), ["decode 3"]);
        done(&mut shelf, "none", of(b"<html>"));
        assert_eq!(
            both.each_ref().map(|one| shelf.find(one)),
            [DrawingState::Unloaded, DrawingState::Refused("".into())]
        );
        shelf.see(HERE, "a", &both, Sight::OnScreen);
        assert_eq!(work(&mut shelf), Vec::<String>::new(), "not over and over");
        shelf.see(HERE, "a", &both, Sight::Away);
        shelf.see(HERE, "a", &both, Sight::Near);
        assert_eq!(work(&mut shelf), ["load away"]);
        assert_eq!(shelf.find(&both[1]), DrawingState::Refused("".into()));
    }

    #[test]
    fn a_picture_that_takes_too_long_gives_way_to_the_next_and_is_not_tried_again() {
        let mut shelf = DrawingShelf::new("test 1");
        for (viewer, address, bytes) in [("a", "stuck", 1), ("b", "next", 2)] {
            see(&mut shelf, viewer, &picture(address), Sight::OnScreen);
            assert_eq!(work(&mut shelf).last(), Some(&format!("load {address}")));
            loaded(&mut shelf, address, bytes);
            if address == "stuck" {
                let Some((_, PictureWork::Decode { within, .. })) = shelf.next_picture() else {
                    panic!("it is decoded first");
                };
                assert_eq!(within, DECODED_WITHIN);
            }
        }
        assert_eq!(work(&mut shelf), Vec::<String>::new(), "one is decoded at a time, for as long as it may take");
        done(&mut shelf, "stuck", DrawingState::Lost);
        assert_eq!(work(&mut shelf), ["decode 2"]);
        done(&mut shelf, "next", DrawingState::Drawn(pixels(4)));
        assert_eq!(shelf.find(&picture("next")), DrawingState::Drawn(pixels(4)));
        for sight in [Sight::Away, Sight::OnScreen] {
            see(&mut shelf, "a", &picture("stuck"), sight);
        }
        assert_eq!((work(&mut shelf), shelf.find(&picture("stuck"))), (Vec::new(), DrawingState::Lost));
    }

    /// What is found in `file` where there is a page and the system draws nothing.
    fn found(file: &str) -> PictureFound {
        PictureFound::of(&Arc::from(file.as_bytes()), |_, _| None, true, &CancellationToken::default())
    }

    const LABELS: &str = "<svg width='40' height='30'><foreignObject/></svg>";

    #[test]
    fn a_drawing_the_system_draws_in_part_is_drawn_by_the_page_in_its_own_size_and_twice_as_sharp() {
        let mut shelf = DrawingShelf::new("test 1");
        let labels = Drawing { scale: 100, ..picture("labels") };
        assert!(!see(&mut shelf, "a", &labels, Sight::OnScreen), "it has to be loaded first");
        assert_eq!(work(&mut shelf), ["load labels"]);
        shelf.loaded(labels.digest("test 1"), Some(PictureFile::new(LABELS.as_bytes())));
        assert_eq!(work(&mut shelf), [format!("decode {}", LABELS.len())]);
        assert!(shelf.decoded(labels.digest("test 1"), found(LABELS)), "now the page has something to draw");
        assert_eq!((shelf.find(&labels), shelf.next_step()), (DrawingState::Awaited, PageStep::Open));
        shelf.opened(true);
        let document = r#"<svg width="40" height="30" viewBox="0 0 40 30"><foreignObject/></svg>"#;
        let drawing = Drawing { source: document.into(), scale: 200, ..labels.clone() };
        let asked = PageStep::Draw { drawing, within: Duration::from_secs(10) };
        assert_eq!(shelf.next_step(), asked);
        assert_eq!(work(&mut shelf), Vec::<String>::new(), "nobody else has it in hand");
        // The next page has the same, although nobody is near to it any more.
        see(&mut shelf, "a", &labels, Sight::Away);
        shelf.drawn(Err(DrawingFailure::NoPage));
        assert_eq!([shelf.next_step(), shelf.next_step()], [PageStep::Close, PageStep::Open]);
        shelf.opened(true);
        assert_eq!(shelf.next_step(), asked);
        shelf.drawn(Ok(pixels(4)));
        assert_eq!((shelf.find(&labels), next(&mut shelf)), (DrawingState::Drawn(pixels(4)), None));
        assert_eq!(shelf.seen("labels").file.as_deref(), Some(LABELS.as_bytes()), "it is saved as it came");
    }

    #[test]
    fn what_the_system_draws_whole_is_for_no_page_and_without_one_the_words_stand_there() {
        fn white(_: &[u8], _: MediaFormat) -> Option<Vec<u8>> {
            png_of(&Picture { width: 1, height: 1, rgba: vec![255; 4].into() })
        }
        const WHOLE: &str = "<svg width='40' height='30'><!-- <marker/> --><text>marker</text></svg>";
        let at = |file: &str, draw: DrawMedia, has_page| {
            PictureFound::of(&Arc::from(file.as_bytes()), draw, has_page, &CancellationToken::default())
        };
        assert!(matches!(at(WHOLE, white, true), PictureFound::Shown(DrawingState::Drawn(_))));
        for part in ["foreignObject", "marker", "s:textPath"] {
            let document = format!("<svg width='40' height='30'><g><{part}/></g></svg>");
            assert!(matches!(at(&document, white, true), PictureFound::ForPage(_)), "{part}");
        }
        assert!(matches!(found(WHOLE), PictureFound::ForPage(_)), "the system could not draw it");
        let none = PictureFound::Shown(DrawingState::Refused("".into()));
        assert_eq!([found("<html/>"), at(LABELS, white, false)], [none.clone(), none]);
    }

    #[test]
    fn those_that_wait_for_the_page_come_in_turn_and_are_found_in_their_files_again() {
        let mut shelf = DrawingShelf::new("test 1");
        let all: Vec<_> = (10..=10 + LOADED_AT_ONCE).map(|number| picture(&number.to_string())).collect();
        for drawing in &all[..LOADED_AT_ONCE] {
            see(&mut shelf, &drawing.source, drawing, Sight::Near);
            assert_eq!(work(&mut shelf), [format!("load {}", drawing.source)]);
            shelf.loaded(drawing.digest("test 1"), Some(PictureFile::new(LABELS.as_bytes())));
            assert_eq!(work(&mut shelf).len(), 1, "it is decoded, whatever the page has to do");
            assert!(shelf.decoded(drawing.digest("test 1"), found(LABELS)));
        }
        see(&mut shelf, "last", &all[LOADED_AT_ONCE], Sight::Near);
        assert_eq!(work(&mut shelf), Vec::<String>::new(), "there are as many as may be");
        // One on the screen is drawn before all of them.
        see(&mut shelf, "b", &formula("x"), Sight::OnScreen);
        assert_eq!(next(&mut shelf), Some(String::from("x")));
        shelf.drawn(Ok(pixels(4)));
        assert!(next(&mut shelf).is_some_and(|source| source.starts_with("<svg")));
        shelf.drawn(Err(DrawingFailure::Refused(String::from("no"))));
        assert_eq!(shelf.find(&all[0]), DrawingState::Refused("no".into()), "the one that was asked for first");
        assert_eq!(work(&mut shelf), [format!("load {}", all[LOADED_AT_ONCE].source)]);

        // What nobody is near to is not drawn, and takes nothing but its file.
        for drawing in &all[1..LOADED_AT_ONCE] {
            see(&mut shelf, &drawing.source, drawing, Sight::Away);
        }
        assert_eq!(next(&mut shelf), None);
        assert!(shelf.entries.values().all(|entry| entry.document.is_none()));
        assert!(!see(&mut shelf, &all[1].source, &all[1], Sight::OnScreen));
        assert_eq!(work(&mut shelf), [format!("decode {}", LABELS.len())]);
        assert!(shelf.decoded(all[1].digest("test 1"), found(LABELS)));
        // One that is gone when it is found is for nobody.
        see(&mut shelf, &all[2].source, &all[2], Sight::OnScreen);
        assert_eq!(work(&mut shelf).len(), 1);
        see(&mut shelf, &all[2].source, &all[2], Sight::Away);
        assert!(!shelf.decoded(all[2].digest("test 1"), found(LABELS)));
    }

    #[test]
    fn a_picture_is_as_large_as_it_has_pixels() {
        let file = include_bytes!("../samples/pillow.png");
        let DrawingState::Drawn(Drawn { width, height, ascent, margin, picture: Some(picture), film: None }) = of(file)
        else {
            panic!("it is a picture");
        };
        assert_eq!([width, height, ascent, margin], [48.0, 32.0, 32.0, 0.0]);
        assert_eq!([picture.width, picture.height], [48, 32]);
        assert_eq!(of(&file[..60]), DrawingState::Refused("".into()));
    }

    #[test]
    fn what_the_system_draws_is_as_large_as_it_says_and_what_it_cannot_draw_is_refused() {
        /// White, and as large as the file has to be drawn.
        fn drawn(file: &[u8], format: MediaFormat) -> Option<Vec<u8>> {
            let (width, height) = match format {
                MediaFormat::Avif => (48, 32),
                _ => (80, 60),
            };
            let document = std::str::from_utf8(file).unwrap_or(r#"width="80" height="60""#);
            assert!(document.contains(r#"width="80" height="60""#), "two pixels for a point: {document}");
            png_of(&Picture { width, height, rgba: vec![255; (width * height * 4) as usize].into() })
        }
        let (drawing, photo) = (b"<svg width='40' height='30'><rect/></svg>", bytes_of(AVIF));
        for (file, points, pixels) in [(&drawing[..], [40.0, 30.0], [80, 60]), (&photo, [48.0, 32.0], [48, 32])] {
            let shown = DrawingState::of_picture(&Arc::from(file), drawn, &CancellationToken::default());
            let DrawingState::Drawn(Drawn { width, height, ascent, margin, picture: Some(picture), .. }) = shown else {
                panic!("the system draws it: {shown:?}");
            };
            assert_eq!([width, height, ascent, margin], [points[0], points[1], points[1], 0.0]);
            assert_eq!([picture.width, picture.height], pixels);
            assert_eq!(of(file), DrawingState::Refused("".into()), "its words stand there");
        }
    }

    /// What is played of `file`, which is a picture.
    fn film(file: &[u8]) -> Option<Film> {
        match of(file) {
            DrawingState::Drawn(Drawn { film, picture: Some(_), .. }) => film,
            other => panic!("it is a picture: {other:?}"),
        }
    }

    #[test]
    fn a_webp_and_a_png_of_several_pictures_are_played_from_their_files_as_well() {
        for (file, pictures) in [(moving_webp([48, 32], &FRAMES), 2), (moving_png([48, 32], 3), 3)] {
            // Each has 1536 pixels, with a third more than its four bytes a pixel.
            assert_eq!(film(&file), Some(Film { file: Arc::from(&file[..]), held: pictures * 8192 }));
        }
        for still in [moving_webp([48, 32], &FRAMES[..1]), moving_png([48, 32], 1)] {
            assert_eq!(film(&still), None, "one picture does not move");
        }
    }

    #[test]
    fn a_gif_of_several_pictures_moves_and_is_played_from_its_file() {
        let three = moving(3, 2);
        // Three pictures of six pixels, each with a third more than its four bytes a pixel.
        assert_eq!(film(&three), Some(Film { file: Arc::from(&three[..]), held: 3 * 32 }));
        let second = three.windows(3).position(|bytes| bytes == [0x44, 1, 0]).map_or(0, |at| at + 3);
        let one = [&three[..second], &[0x3b]].concat();
        for still in [&one[..], &three[..second], include_bytes!("../samples/pillow.png")] {
            assert_eq!(film(still), None, "{} bytes", still.len());
        }
        // Of large ones there are only three at a time, and one that is too large to be played stands still.
        assert_eq!(film(&moving(2000, 1500)).map(|film| film.held), Some(3 * 16_000_000));
        let wide = [LONGEST_PLAYED as u16, LONGEST_PLAYED as u16 + 1].map(|width| film(&moving(width, 1)).is_some());
        assert_eq!(wide, [true, false]);
    }

    #[test]
    fn what_nobody_sees_of_one_that_moves_is_given_back_with_what_plays_it() {
        let mut shelf = DrawingShelf::new("test 1");
        let moves = picture("moves");
        see(&mut shelf, "a", &moves, Sight::OnScreen);
        assert_eq!(work(&mut shelf), ["load moves"]);
        loaded(&mut shelf, "moves", 3);
        assert_eq!(work(&mut shelf), ["decode 3"]);
        let file: Arc<[u8]> = vec![7; 9].into();
        let played = Arc::downgrade(&file);
        // What it takes while it plays is more than is kept of all that nobody looks at.
        let film = Some(Film { file, held: MAX_IDLE_BYTES });
        done(&mut shelf, "moves", DrawingState::Drawn(Drawn { film, ..pixels(4) }));
        assert!(matches!(shelf.find(&moves), DrawingState::Drawn(Drawn { film: Some(_), picture: Some(_), .. })));
        see(&mut shelf, "a", &moves, Sight::Away);
        let away = Drawn { picture: None, ..pixels(4) };
        assert_eq!((shelf.find(&moves), played.strong_count()), (DrawingState::Drawn(away), 0));
        // It is there again when somebody comes near.
        see(&mut shelf, "a", &moves, Sight::Near);
        assert_eq!(work(&mut shelf), ["decode 3"]);
    }

    #[test]
    fn one_that_moves_is_saved_as_its_file_also_when_the_files_of_others_took_its_place() {
        let mut shelf = DrawingShelf::new("test 1");
        let file: Arc<[u8]> = moving(1, 1).into();
        for (address, bytes) in [("moves", file.to_vec()), ("large", vec![1; MAX_FILE_BYTES])] {
            see(&mut shelf, address, &picture(address), Sight::OnScreen);
            assert_eq!(work(&mut shelf).len(), 1);
            shelf.loaded(picture(address).digest("test 1"), Some(PictureFile::new(bytes)));
            assert_eq!(work(&mut shelf).len(), 1);
            let state = if address == "moves" { of(&file) } else { DrawingState::Drawn(pixels(4)) };
            done(&mut shelf, address, state);
        }
        assert!(shelf.entries.values().any(|entry| entry.file.is_none()), "there was no room for both files");
        assert_eq!(shelf.seen("moves").saved(None), Some(file));
    }

    #[test]
    fn a_picture_is_shown_again_from_its_file_as_long_as_that_is_kept() {
        let mut shelf = DrawingShelf::new("test 1");
        let all = ["0", "1", "2"];
        for address in all {
            see(&mut shelf, address, &picture(address), Sight::OnScreen);
            assert_eq!(work(&mut shelf), [format!("load {address}")]);
            loaded(&mut shelf, address, MAX_FILE_BYTES / 2);
            assert_eq!(work(&mut shelf).len(), 1);
            done(&mut shelf, address, DrawingState::Drawn(pixels(MAX_IDLE_BYTES)));
        }
        let kept = |shelf: &DrawingShelf| all.map(|address| shelf.seen(address).file.is_some());
        assert_eq!(kept(&shelf), [false, true, true], "the one that came first was seen the longest ago");
        for address in all {
            see(&mut shelf, address, &picture(address), Sight::Away);
        }
        let found = shelf.find(&picture("1"));
        assert!(matches!(found, DrawingState::Drawn(Drawn { picture: None, .. })), "its place stays: {found:?}");
        see(&mut shelf, "1", &picture("1"), Sight::Near);
        see(&mut shelf, "0", &picture("0"), Sight::Near);
        assert_eq!(work(&mut shelf), [format!("decode {}", MAX_FILE_BYTES / 2), String::from("load 0")]);
        // The file of one that waits to be decoded stays, however many there are.
        loaded(&mut shelf, "0", MAX_FILE_BYTES);
        assert!(kept(&shelf)[..2] == [true; 2], "{:?}", kept(&shelf));
        shelf.forget();
        all.iter().for_each(|address| shelf.leave(HERE, address));
        done(&mut shelf, "1", DrawingState::Drawn(pixels(4)));
        assert_eq!(kept(&shelf), [false; 3], "they are of an account that is gone");
    }

    /// Its file went, and what comes from its address by now may be another picture.
    #[test]
    fn a_picture_is_saved_as_it_was_seen_whatever_became_of_its_file_and_its_address() {
        let mut shelf = DrawingShelf::new("test 1");
        for address in ["cat", "dog"] {
            see(&mut shelf, address, &picture(address), Sight::OnScreen);
            assert_eq!(work(&mut shelf).len(), 1);
            loaded(&mut shelf, address, MAX_FILE_BYTES);
            assert_eq!(work(&mut shelf).len(), 1);
            done(&mut shelf, address, DrawingState::Drawn(pixels(8)));
        }
        let [own, other] = [vec![1; MAX_FILE_BYTES], vec![1; 9]].map(PictureFile::new);
        let [cat, dog] = ["cat", "dog"].map(|address| shelf.seen(address));
        assert_eq!([cat.file.is_some(), dog.file.is_some()], [false, true]);
        let shown = png_of(&Picture { width: 2, height: 1, rgba: vec![0; 8].into() }).unwrap_or_default();
        // It is what it was when it was seen.
        shelf.leave(HERE, "cat");
        shelf.forget();
        for (seen, came, saved) in [
            (&cat, Some(&own), Some(&own.bytes[..])),
            (&cat, Some(&other), Some(&shown[..])),
            (&cat, None, Some(&shown[..])),
            (&dog, Some(&other), Some(&own.bytes[..])),
            // Of one that is not shown nobody has seen anything.
            (&shelf.seen("cat"), Some(&other), Some(&other.bytes[..])),
            (&shelf.seen("cat"), None, None),
        ] {
            assert!(seen.clone().saved(came.cloned()).as_deref() == saved, "{} {}", seen.address, came.is_some());
        }
    }

    #[test]
    fn pictures_wait_while_there_are_more_pixels_than_fit() {
        let mut shelf = DrawingShelf { room: 100, ..DrawingShelf::new("test 1") };
        see(&mut shelf, "a", &picture("large"), Sight::OnScreen);
        see(&mut shelf, "b", &picture("small"), Sight::OnScreen);
        assert_eq!(work(&mut shelf).len(), 2);
        loaded(&mut shelf, "large", 1);
        assert_eq!(work(&mut shelf), ["decode 1"]);
        done(&mut shelf, "large", DrawingState::Drawn(pixels(MAX_IDLE_BYTES + 4)));
        // Its file came, and there is no room for what is on it.
        loaded(&mut shelf, "small", 2);
        see(&mut shelf, "c", &picture("last"), Sight::OnScreen);
        assert_eq!((work(&mut shelf), shelf.find(&picture("small"))), (vec![], DrawingState::Awaited));
        see(&mut shelf, "a", &picture("large"), Sight::Away);
        assert_eq!(work(&mut shelf), ["decode 2", "load last"]);
    }
}
