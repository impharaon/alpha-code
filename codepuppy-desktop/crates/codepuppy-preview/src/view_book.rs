//! The views the windows are on: which of them open and which end, and whose answer still counts. The page of one and
//! what is asked for it belong to whoever draws and asks.

use std::collections::BTreeMap;

use codepuppy_contracts::entities::{EngineGeneration, McpAppViewId, SessionId};

use crate::{ConnectorView, NativeBounds, ViewContents, ViewFailure, ViewStage, call_of_view};

/// A view a window is on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShownView {
    pub view: McpAppViewId,
    /// The window is a dark one.
    pub is_dark: bool,
    /// The room there is for it, once it was drawn.
    pub room: Option<NativeBounds>,
}

impl ShownView {
    /// Whether it is of a call of `chat`, which its window is on. One that left the chat has the view no more.
    pub fn is_of(&self, chat: Option<&SessionId>) -> bool {
        call_of_view(&self.view).is_some_and(|(of, _)| Some(&of) == chat)
    }
}

/// Whether the call that `view` is of has it open in one of the windows, which are on `shown`: only then somebody can
/// answer what it asks. `state` says how far a view is.
pub fn is_open_in(
    shown: &[ShownView],
    view: &McpAppViewId,
    state: impl FnOnce(&McpAppViewId) -> Option<ConnectorView>,
) -> bool {
    let is_it = |shown: &&ShownView| call_of_view(&shown.view) == call_of_view(view);
    shown.iter().find(is_it).and_then(|shown| state(&shown.view)).is_some_and(|state| state.stage() == ViewStage::Open)
}

/// Where a view is from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewSource {
    /// The engine that has its connector.
    pub generation: EngineGeneration,
    /// The folder of its chat by the engine's name for it.
    pub directory: String,
    /// The engine's name for the connector as it was set up when it was called.
    pub server_key: String,
}

/// One time a view is opened: what comes for one that is gone is known by it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Opening {
    pub view: McpAppViewId,
    number: u64,
}

/// A view that is open, as its page asks for something.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Speaker {
    pub opening: Opening,
    pub of: ViewSource,
    pub is_dark: bool,
    pub room: Option<NativeBounds>,
}

/// A view that ended, with what is still asked for it: nothing of that goes on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EndedView<A> {
    pub view: McpAppViewId,
    pub asked: Vec<A>,
}

struct OpenView<P, A> {
    number: u64,
    view: ConnectorView,
    is_dark: bool,
    room: Option<NativeBounds>,
    of: Option<ViewSource>,
    /// Its page, until that is drawn.
    page: Option<P>,
    /// What is asked for it now.
    asked: Vec<A>,
}

impl<P, A> OpenView<P, A> {
    /// Whether it opens or is open.
    const fn is_there(&self) -> bool {
        !matches!(self.view.stage(), ViewStage::Failed(_))
    }
}

/// The views the windows are on. `P` is a page that can be drawn, `A` a question on its way.
pub struct ViewBook<P, A> {
    views: BTreeMap<McpAppViewId, OpenView<P, A>>,
    /// Counts the views that were opened.
    opened: u64,
}

impl<P, A> Default for ViewBook<P, A> {
    fn default() -> Self {
        Self { views: BTreeMap::new(), opened: 0 }
    }
}

impl<P, A> ViewBook<P, A> {
    fn at(&mut self, opening: &Opening) -> Option<&mut OpenView<P, A>> {
        self.views.get_mut(&opening.view).filter(|open| open.number == opening.number)
    }

    /// The windows are on `shown` now: the views to be asked of their connectors, and those that ended.
    pub fn shows(&mut self, shown: &[ShownView]) -> (Vec<Opening>, Vec<EndedView<A>>) {
        let is_left = |view: &McpAppViewId| !shown.iter().any(|shown| shown.view == *view);
        let left: Vec<_> = self.views.keys().filter(|view| is_left(view)).cloned().collect();
        let ended = left.into_iter().filter_map(|view| {
            let asked = self.views.remove(&view)?.asked;
            Some(EndedView { view, asked })
        });
        let ended = ended.collect();
        let mut opens = Vec::new();
        for ShownView { view, is_dark, room } in shown {
            if let Some(open) = self.views.get_mut(view) {
                (open.is_dark, open.room) = (*is_dark, *room);
                continue;
            }
            self.opened += 1;
            let open = OpenView {
                number: self.opened,
                view: ConnectorView::default(),
                is_dark: *is_dark,
                room: *room,
                of: None,
                page: None,
                asked: Vec::new(),
            };
            self.views.insert(view.clone(), open);
            opens.push(Opening { view: view.clone(), number: self.opened });
        }
        (opens, ended)
    }

    /// Those that are from where `is_gone` says end: nobody there can be asked any more.
    fn end(&mut self, is_gone: impl Fn(&ViewSource) -> bool) -> Vec<EndedView<A>> {
        let gone = self.views.iter_mut().filter(|(_, open)| open.is_there() && open.of.as_ref().is_some_and(&is_gone));
        gone.map(|(view, open)| {
            open.view.fails(ViewFailure::Disconnected);
            EndedView { view: view.clone(), asked: std::mem::take(&mut open.asked) }
        })
        .collect()
    }

    /// The engine `runs`, or none does. What is from another one ends.
    pub fn engine_is(&mut self, runs: Option<EngineGeneration>) -> Vec<EndedView<A>> {
        self.end(|of| runs != Some(of.generation))
    }

    /// The engine of `generation` closed the folder `directory`, or in it only the connection to `server`.
    pub fn is_closed(
        &mut self,
        generation: EngineGeneration,
        directory: &str,
        server: Option<&str>,
    ) -> Vec<EndedView<A>> {
        self.end(|of| {
            of.generation == generation
                && of.directory == directory
                && server.is_none_or(|server| of.server_key == server)
        })
    }

    /// Whether somebody waits for what is asked for `opening`.
    pub fn is_wanted(&self, opening: &Opening) -> bool {
        self.views.get(&opening.view).is_some_and(|open| open.number == opening.number && open.is_there())
    }

    /// Has `sends` send what is asked for `opening`, which ends with it. For one that ended nothing is sent, and none ends
    /// in between: that takes the book, too. `None` as well where nobody took it.
    pub fn asks(&mut self, opening: &Opening, sends: impl FnOnce() -> Option<A>) -> Option<A>
    where
        A: Clone,
    {
        let open = self.at(opening).filter(|open| open.is_there())?;
        let asked = sends()?;
        open.asked.push(asked.clone());
        Some(asked)
    }

    /// Nothing is asked for `opening` any more. One at a time is: its page has a single credit.
    pub fn is_answered(&mut self, opening: &Opening) {
        if let Some(open) = self.at(opening) {
            open.asked.clear();
        }
    }

    /// `opening` is called `title` until its document says more.
    pub fn is_called(&mut self, opening: &Opening, title: &str) {
        if let Some(open) = self.at(opening) {
            open.view.is_called(title);
        }
    }

    /// The document of `opening` came, or why there is none. Returns whether that is news: for a view that is gone it
    /// is dropped, and one that ended meanwhile stays so.
    pub fn came(&mut self, opening: &Opening, document: Result<(ViewContents, ViewSource, P), ViewFailure>) -> bool {
        let Some(open) = self.at(opening) else { return false };
        match document {
            Ok((contents, of, page)) => {
                if open.view.opens(contents) {
                    (open.of, open.page) = (Some(of), Some(page));
                }
            }
            Err(why) => open.view.fails(why),
        }
        true
    }

    /// The page of `view` asks for something. `None` once it ended.
    pub fn speaks(&self, view: &McpAppViewId) -> Option<Speaker> {
        let open = self.views.get(view).filter(|open| open.is_there())?;
        let opening = Opening { view: view.clone(), number: open.number };
        Some(Speaker { opening, of: open.of.clone()?, is_dark: open.is_dark, room: open.room })
    }

    /// The page of `opening` is ready: what it is told of its call now.
    pub fn is_ready(&mut self, opening: &Opening) -> Vec<String> {
        self.at(opening).map(|open| open.view.is_told()).unwrap_or_default()
    }

    /// The page of `opening` says how much room it takes.
    pub fn takes(&mut self, opening: &Opening, width: Option<u32>, height: Option<u32>) {
        if let Some(open) = self.at(opening) {
            open.view.takes(width, height);
        }
    }

    /// Where `view` stands in the `room` its window has. `None` while there is nothing to draw.
    pub fn place(&self, view: &McpAppViewId, room: NativeBounds) -> Option<NativeBounds> {
        let open = self.views.get(view).filter(|open| open.view.stage() == ViewStage::Open)?;
        Some(open.view.place(room))
    }

    /// The page of `view`, for whoever draws it, once.
    pub fn take_page(&mut self, view: &McpAppViewId) -> Option<P> {
        self.views.get_mut(view)?.page.take()
    }

    /// `view` was to be drawn: why it is not, and whether its page was kept from an address. Returns whether it ended.
    pub fn is_drawn(&mut self, view: &McpAppViewId, failed: Option<ViewFailure>, was_refused: bool) -> bool {
        let Some(open) = self.views.get_mut(view) else { return false };
        if let Some(why) = failed {
            open.view.fails(why);
        }
        if was_refused {
            open.view.is_blocked();
        }
        failed.is_some()
    }

    pub fn view(&self, view: &McpAppViewId) -> Option<ConnectorView> {
        self.views.get(view).map(|open| open.view.clone())
    }

    /// The user knows that `view` was kept from an address.
    pub fn is_known_to_be_blocked(&mut self, view: &McpAppViewId) {
        if let Some(open) = self.views.get_mut(view) {
            open.view.is_known_to_be_blocked();
        }
    }

    /// The user wants `view` again. One that ended opens with the next look at what the windows are on.
    pub fn open_again(&mut self, view: &McpAppViewId) {
        if self.views.get(view).is_some_and(|open| !open.is_there()) {
            self.views.remove(view);
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::entities::WindowId;

    use super::*;
    use crate::{connector_view_of, view_in};

    type Book = ViewBook<&'static str, u8>;

    const ENGINE: EngineGeneration = EngineGeneration::new(1);

    fn view(name: &str) -> McpAppViewId {
        McpAppViewId::new(name).unwrap()
    }

    fn on(names: &[&str]) -> Vec<ShownView> {
        names.iter().map(|name| ShownView { view: view(name), is_dark: false, room: None }).collect()
    }

    fn document(server: &str) -> Result<(ViewContents, ViewSource, &'static str), ViewFailure> {
        let of = ViewSource { generation: ENGINE, directory: String::from("/work"), server_key: server.to_owned() };
        Ok((ViewContents::default(), of, "page"))
    }

    /// The views `names` of the connectors of the same name, open.
    fn open(names: &[&str]) -> (Book, Vec<Opening>) {
        let mut book = Book::default();
        let (opens, _) = book.shows(&on(names));
        for opening in &opens {
            assert!(book.came(opening, document(opening.view.as_str())));
        }
        (book, opens)
    }

    fn stage(book: &Book, name: &str) -> Option<ViewStage> {
        book.view(&view(name)).map(|view| view.stage())
    }

    #[test]
    fn a_view_is_asked_for_once_while_a_window_is_on_it_and_ends_with_what_is_asked_for_it() {
        let mut book = Book::default();
        let (opens, ended) = book.shows(&on(&["a", "b"]));
        assert_eq!((opens.len(), ended), (2, Vec::new()));
        assert_eq!(book.shows(&on(&["a", "b"])), (Vec::new(), Vec::new()), "it is there");
        assert_eq!(book.asks(&opens[0], || Some(7)), Some(7));
        assert!(book.is_wanted(&opens[0]));
        let (none, ended) = book.shows(&on(&["b"]));
        assert_eq!((none, ended), (Vec::new(), vec![EndedView { view: view("a"), asked: vec![7] }]));
        assert!(!book.is_wanted(&opens[0]) && book.is_wanted(&opens[1]));
    }

    /// The window left the view while its connector was asked, and came back to it: another opening is asked for, and
    /// what comes for the one before changes nothing.
    #[test]
    fn an_answer_for_a_view_that_is_gone_is_dropped() {
        let mut book = Book::default();
        let (first, _) = book.shows(&on(&["a"]));
        book.shows(&[]);
        assert!(!book.came(&first[0], document("k")), "nobody is on it");
        let (next, _) = book.shows(&on(&["a"]));
        assert!(!book.came(&first[0], Err(ViewFailure::NoView)));
        book.is_called(&first[0], "old");
        assert_eq!(book.asks(&first[0], || Some(1)), None);
        assert_eq!((stage(&book, "a"), book.view(&view("a")).unwrap().title()), (Some(ViewStage::Opening), None));
        assert!(book.came(&next[0], document("k")));
        assert_eq!((stage(&book, "a"), book.take_page(&view("a"))), (Some(ViewStage::Open), Some("page")));
        assert_eq!(book.take_page(&view("a")), None, "it is drawn once");
        assert_eq!(book.shows(&[]).1, [EndedView { view: view("a"), asked: Vec::new() }]);
    }

    /// A page is heard, and closed before what it asks for goes out: its window leaves it, its connection ends, or the user
    /// has it opened anew. Red where the question goes first and the page is looked at after that: what one that is closed
    /// says of itself would go with the next message of the user.
    #[test]
    fn what_a_page_asks_for_leaves_only_while_that_page_is_open() {
        for ends in ["left", "disconnected", "opened anew"] {
            let (mut book, _) = open(&["a"]);
            let sent = std::cell::Cell::new(0);
            let sends = |taken: Option<u8>| {
                sent.set(sent.get() + 1);
                taken
            };
            let heard = book.speaks(&view("a")).unwrap().opening;
            assert_eq!(book.asks(&heard, || sends(None)), None, "{ends}: nobody took it");
            if ends == "disconnected" {
                assert_eq!(book.is_closed(ENGINE, "/work", None), [EndedView { view: view("a"), asked: Vec::new() }]);
            } else {
                book.shows(&[]);
            }
            let anew = if ends == "opened anew" { book.shows(&on(&["a"])).0 } else { Vec::new() };
            assert_eq!((book.asks(&heard, || sends(Some(7))), sent.get()), (None, 1), "{ends}");
            for opening in &anew {
                assert_eq!(book.asks(opening, || sends(Some(8))), Some(8), "{ends}: this one is open");
            }
            let asked: Vec<_> = book.shows(&[]).1.into_iter().flat_map(|ended| ended.asked).collect();
            assert_eq!((asked.len(), sent.get()), (anew.len(), 1 + anew.len()), "{ends}");
        }
    }

    #[test]
    fn a_view_ends_with_its_connector_its_folder_and_its_engine_and_opens_again_only_when_asked() {
        let gone = |ended: Vec<EndedView<u8>>| -> Vec<String> {
            ended.iter().map(|ended| ended.view.as_str().to_owned()).collect()
        };
        let (mut book, _) = open(&["a", "b"]);
        assert!(gone(book.engine_is(Some(ENGINE))).is_empty());
        assert!(gone(book.is_closed(ENGINE.next(), "/work", None)).is_empty(), "another engine says so");
        assert!(gone(book.is_closed(ENGINE, "/other", Some("a"))).is_empty());
        assert_eq!(gone(book.is_closed(ENGINE, "/work", Some("a"))), ["a"]);
        assert!(gone(book.is_closed(ENGINE, "/work", Some("a"))).is_empty(), "it ends once");
        assert_eq!(stage(&book, "a"), Some(ViewStage::Failed(ViewFailure::Disconnected)));
        assert!(book.speaks(&view("a")).is_none() && book.speaks(&view("b")).is_some());
        assert_eq!(gone(book.is_closed(ENGINE, "/work", None)), ["b"]);

        assert!(book.shows(&on(&["a", "b"])).0.is_empty(), "nobody asked for it");
        book.open_again(&view("a"));
        assert_eq!(book.shows(&on(&["a", "b"])).0.len(), 1);

        for runs in [None, Some(ENGINE.next())] {
            let (mut book, opens) = open(&["a"]);
            assert_eq!(book.asks(&opens[0], || Some(3)), Some(3));
            assert_eq!(book.engine_is(runs), [EndedView { view: view("a"), asked: vec![3] }]);
        }
        let mut book = Book::default();
        book.shows(&on(&["a"]));
        assert!(gone(book.engine_is(None)).is_empty(), "an engine is started for one that opens");
    }

    #[test]
    fn a_view_has_a_place_only_while_it_is_open() {
        let room = NativeBounds { x: 1, y: 2, width: 300, height: 400 };
        let mut book = Book::default();
        let (opens, _) = book.shows(&on(&["a"]));
        assert_eq!(book.place(&view("a"), room), None);
        book.came(&opens[0], document("k"));
        book.takes(&opens[0], Some(100), None);
        assert_eq!(book.place(&view("a"), room), Some(NativeBounds { width: 100, ..room }));
        assert!(!book.is_drawn(&view("a"), None, true));
        assert!(book.view(&view("a")).unwrap().was_blocked());
        book.is_known_to_be_blocked(&view("a"));
        assert!(!book.view(&view("a")).unwrap().was_blocked());
        book.is_drawn(&view("a"), None, true);
        assert!(!book.view(&view("a")).unwrap().was_blocked(), "it is the same page, and the user knows");
        assert_eq!((book.shows(&[]).1.len(), book.shows(&on(&["a"])).0.len()), (1, 1), "it is closed and opened");
        book.is_drawn(&view("a"), None, true);
        assert!(book.view(&view("a")).unwrap().was_blocked(), "this one nobody was told of");
        assert!(book.is_drawn(&view("a"), Some(ViewFailure::NotDrawn), false));
        assert_eq!(book.place(&view("a"), room), None);
    }

    #[test]
    fn a_view_ends_with_the_chat_of_its_window_and_asks_only_while_it_is_open() {
        let [first, other] = ["ses_1", "ses_2"].map(|chat| SessionId::new(chat).unwrap());
        let view = connector_view_of(&first, "a").unwrap();
        let shown = ShownView { view: view_in(WindowId::new(1), &view).unwrap(), is_dark: false, room: None };
        assert_eq!([Some(&first), Some(&other), None].map(|chat| shown.is_of(chat)), [true, false, false]);

        let open = || {
            let mut view = ConnectorView::default();
            view.opens(ViewContents::default());
            view
        };
        let shown = [shown];
        assert!(is_open_in(&shown, &view, |_| Some(open())), "by whichever window it is asked");
        assert!(!is_open_in(&shown, &view, |_| Some(ConnectorView::default())), "its page is not there yet");
        assert!(!is_open_in(&shown, &view, |_| None));
        let closed = connector_view_of(&first, "b").unwrap();
        assert!(!is_open_in(&shown, &closed, |_| Some(open())) && !is_open_in(&[], &view, |_| Some(open())));
    }
}
