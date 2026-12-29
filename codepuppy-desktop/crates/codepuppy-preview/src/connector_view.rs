//! The views connectors have for the results of their tools: which one belongs to which call, how far one is, and what
//! it is told of its call.

use std::collections::BTreeSet;

use codepuppy_contracts::entities::{McpAppViewId, SessionId, WindowId};
use codepuppy_contracts::primitives::UtcTimestamp;
use serde_json::{Map, Value, json};

use crate::NativeBounds;

/// The last a view hears before it ends.
pub const VIEW_FAREWELL: &str = r#"{"jsonrpc":"2.0","id":"teardown","method":"ui/resource-teardown","params":{}}"#;

/// Why there is no view.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ViewFailure {
    /// What the connector has under its name is no view.
    NoView,
    /// The connector or the engine cannot be asked, or went.
    Disconnected,
    /// The chat has no such call.
    NotOfTheChat,
    /// This system does not draw it.
    NotDrawn,
}

/// How far a view is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ViewStage {
    /// The connector is asked for it.
    #[default]
    Opening,
    /// Its page can be drawn.
    Open,
    Failed(ViewFailure),
}

/// What a view is opened with.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ViewContents {
    pub title: String,
    /// What the tool was called with, and what its view gets of the answer; each a JSON object.
    pub input: Option<String>,
    pub result: Option<String>,
}

/// Which views open by themselves in a window: that of a call which ended while the window was on its chat, once. What
/// the chat had before opens when the user asks for it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NewViews {
    /// The chat the window is on, and since when.
    chat: Option<(SessionId, UtcTimestamp)>,
    opened: BTreeSet<String>,
}

impl NewViews {
    /// The view that opens now, in a window that is on `chat` at `now`: that of the call which ended last of those that
    /// `ended`, if it did so before the eyes of the user. While there `is_no_place` for it, it waits.
    pub fn next<'a>(
        &mut self,
        chat: Option<&SessionId>,
        now: UtcTimestamp,
        is_no_place: bool,
        ended: impl IntoIterator<Item = (&'a str, UtcTimestamp)>,
    ) -> Option<McpAppViewId> {
        self.is_on(chat, now);
        let chat = chat.filter(|_| !is_no_place)?;
        connector_view_of(chat, self.due(ended)?)
    }

    /// The user opens the view `of` a call in `window`. Returns the one that window has of it.
    pub fn opens(&mut self, window: WindowId, of: &McpAppViewId) -> Option<McpAppViewId> {
        let view = view_in(window, of)?;
        if let Some((_, call)) = call_of_view(&view) {
            self.opened.insert(call.to_owned());
        }
        Some(view)
    }

    /// The window is on `chat` at `now`, or on none.
    fn is_on(&mut self, chat: Option<&SessionId>, now: UtcTimestamp) {
        if self.chat.as_ref().map(|(on, _)| on) != chat {
            *self = Self { chat: chat.map(|chat| (chat.clone(), now)), opened: BTreeSet::new() };
        }
    }

    /// The call among those of the chat that `ended` whose view opens now: of several the last.
    fn due<'a>(&mut self, ended: impl IntoIterator<Item = (&'a str, UtcTimestamp)>) -> Option<&'a str> {
        let (_, since) = self.chat.as_ref()?;
        let new = ended.into_iter().filter(|(_, at)| at >= since);
        new.filter(|(call, _)| self.opened.insert((*call).to_owned())).last().map(|(call, _)| call)
    }
}

/// Whether the page of a view was kept from an address.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Blocked {
    #[default]
    No,
    Yes,
    /// The user knows. That holds for as long as the page is shown: what it was kept from stays kept.
    Known,
}

/// One view of a connector while it is shown.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConnectorView {
    stage: ViewStage,
    contents: ViewContents,
    /// Its page asked for the first message of its call.
    is_ready: bool,
    blocked: Blocked,
    width: Option<u32>,
    height: Option<u32>,
}

impl ConnectorView {
    pub const fn stage(&self) -> ViewStage {
        self.stage
    }

    /// What it is called, as soon as that is known.
    pub fn title(&self) -> Option<&str> {
        Some(self.contents.title.as_str()).filter(|title| !title.is_empty())
    }

    /// Its page was kept from an address, and the user has not said that they know.
    pub const fn was_blocked(&self) -> bool {
        matches!(self.blocked, Blocked::Yes)
    }

    pub fn is_called(&mut self, title: &str) {
        title.clone_into(&mut self.contents.title);
    }

    /// Its document came. One that failed meanwhile stays so.
    pub fn opens(&mut self, contents: ViewContents) -> bool {
        let opens = self.stage == ViewStage::Opening;
        if opens {
            (self.stage, self.contents) = (ViewStage::Open, contents);
        }
        opens
    }

    /// There is none, or not any more. The first reason is the one that is told.
    pub fn fails(&mut self, why: ViewFailure) {
        if !matches!(self.stage, ViewStage::Failed(_)) {
            self.stage = ViewStage::Failed(why);
        }
    }

    pub const fn is_blocked(&mut self) {
        if matches!(self.blocked, Blocked::No) {
            self.blocked = Blocked::Yes;
        }
    }

    pub const fn is_known_to_be_blocked(&mut self) {
        self.blocked = Blocked::Known;
    }

    /// Who shows it and how: in the dark or not, with room for `room`.
    pub fn greeting(is_dark: bool, room: Option<NativeBounds>) -> String {
        let mut context = Map::from_iter([(String::from("theme"), json!(if is_dark { "dark" } else { "light" }))]);
        if let Some(room) = room {
            let most = json!({ "maxWidth": room.width, "maxHeight": room.height });
            context.insert(String::from("containerDimensions"), most);
        }
        json!({
            "protocolVersion": "2026-01-26",
            "hostInfo": { "name": "Code Puppy", "version": "1" },
            "hostCapabilities": { "serverTools": {}, "serverResources": {} },
            "hostContext": context,
        })
        .to_string()
    }

    /// Its page is ready: what it is told of its call now, once.
    pub fn is_told(&mut self) -> Vec<String> {
        if std::mem::replace(&mut self.is_ready, true) {
            return Vec::new();
        }
        let of = |text: &Option<String>| serde_json::from_str::<Value>(text.as_deref()?).ok();
        let input = of(&self.contents.input).map(|input| ("tool-input", json!({ "arguments": input })));
        let told = input.into_iter().chain(of(&self.contents.result).map(|result| ("tool-result", result)));
        let message = |(what, params)| {
            json!({ "jsonrpc": "2.0", "method": format!("ui/notifications/{what}"), "params": params }).to_string()
        };
        told.map(message).collect()
    }

    /// Its page says how much room it takes. What it leaves out may be as large as there is room.
    pub const fn takes(&mut self, width: Option<u32>, height: Option<u32>) {
        (self.width, self.height) = (width, height);
    }

    /// Where it stands in the `room` there is: never larger, whatever its page says.
    pub fn place(&self, room: NativeBounds) -> NativeBounds {
        let within = |own: Option<u32>, most: u32| own.map_or(most, |own| own.min(most));
        NativeBounds { width: within(self.width, room.width), height: within(self.height, room.height), ..room }
    }
}

/// What the view of `call` in the chat `session` is called. It names the call and nothing that ends, so it can be
/// opened again as long as the chat has the call. `None` for a name that is too long.
pub fn connector_view_of(session: &SessionId, call: &str) -> Option<McpAppViewId> {
    McpAppViewId::new(format!("{session}/{call}")).ok()
}

/// The view `of` a call as `window` has it: every window has one of its own.
pub fn view_in(window: WindowId, of: &McpAppViewId) -> Option<McpAppViewId> {
    let of = of.as_str();
    let of = of.split_once(OF_WINDOW).map_or(of, |(_, of)| of);
    McpAppViewId::new(format!("{}{OF_WINDOW}{of}", window.get())).ok()
}

/// Stands between a window and the view it has. No chat is called after one.
const OF_WINDOW: &str = "|";

/// The chat and the call `view` belongs to.
pub fn call_of_view(view: &McpAppViewId) -> Option<(SessionId, &str)> {
    let of = view.as_str();
    let (session, call) = of.split_once(OF_WINDOW).map_or(of, |(_, of)| of).split_once('/')?;
    Some((SessionId::new(session).ok()?, call))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn contents() -> ViewContents {
        ViewContents {
            title: String::from("Chart"),
            input: Some(String::from(r#"{"of":1}"#)),
            result: Some(String::from(r#"{"content":[]}"#)),
        }
    }

    #[test]
    fn a_view_is_called_after_its_call_and_nothing_else() {
        let chat = SessionId::new("ses_1").unwrap();
        let view = connector_view_of(&chat, "call_1/2").unwrap();
        assert_eq!(call_of_view(&view), Some((chat, "call_1/2")));
        assert_eq!(call_of_view(&McpAppViewId::new("call_1").unwrap()), None);

        let [first, second] = [1, 2].map(|window| view_in(WindowId::new(window), &view).unwrap());
        assert_ne!(first, second);
        assert_eq!(view_in(WindowId::new(2), &first), Some(second.clone()));
        assert_eq!(call_of_view(&second), call_of_view(&view));
    }

    /// The order of `packages/ui-mac/src/main/mcp-app-bridge.ts`.
    #[test]
    fn a_page_is_told_of_its_call_once_and_only_after_it_is_ready() {
        let mut view = ConnectorView::default();
        assert!(view.opens(contents()));
        let told: Vec<Value> = view.is_told().iter().map(|said| serde_json::from_str(said).unwrap()).collect();
        let [input, result] = &told[..] else { panic!("{told:?}") };
        assert_eq!(
            (&input["method"], &input["params"]),
            (&json!("ui/notifications/tool-input"), &json!({ "arguments": { "of": 1 } }))
        );
        assert_eq!(
            (&result["method"], &result["params"]),
            (&json!("ui/notifications/tool-result"), &json!({ "content": [] }))
        );
        assert_eq!(view.is_told(), [] as [String; 0]);

        let mut silent = ConnectorView::default();
        silent.opens(ViewContents { input: None, result: None, ..contents() });
        assert_eq!(silent.is_told(), [] as [String; 0]);
    }

    #[test]
    fn a_view_opens_by_itself_once_and_only_of_a_call_that_ended_before_the_eyes_of_the_user() {
        let at = UtcTimestamp::from_epoch_millis;
        let [first, other] = ["ses_1", "ses_2"].map(|chat| SessionId::new(chat).unwrap());
        let of = |call: &str| connector_view_of(&first, call);
        let mut new = NewViews::default();
        assert_eq!(new.next(None, at(4), false, [("old", at(5))]), None, "it is on no chat");
        assert_eq!(new.next(Some(&first), at(10), false, [("old", at(9))]), None);
        let ended = [("old", at(9)), ("a", at(11)), ("b", at(12))];
        assert_eq!(new.next(Some(&first), at(13), true, ended), None, "there is no place for it");
        assert_eq!(new.next(Some(&first), at(14), false, ended), of("b"), "one place, and the last is newest");
        assert_eq!(new.next(Some(&first), at(20), false, ended), None, "the user may have closed it");
        let window = WindowId::new(3);
        let opened = of("c").unwrap();
        assert_eq!(new.opens(window, &opened), view_in(window, &opened));
        assert_eq!(new.next(Some(&first), at(22), false, [("c", at(21))]), None, "the user opened it themselves");
        assert_eq!(new.next(Some(&other), at(30), false, []), None);
        assert_eq!(new.next(Some(&first), at(31), false, []), None);
        assert_eq!(new.next(Some(&first), at(33), false, [("a", at(11)), ("d", at(32))]), of("d"));
        assert_eq!(new.next(None, at(40), false, [("e", at(41))]), None);
    }

    #[test]
    fn a_view_that_ended_while_its_page_was_fetched_stays_ended() {
        let mut view = ConnectorView::default();
        view.fails(ViewFailure::Disconnected);
        assert!(!view.opens(contents()));
        view.fails(ViewFailure::NoView);
        assert_eq!(view.stage(), ViewStage::Failed(ViewFailure::Disconnected));
    }

    #[test]
    fn a_page_makes_itself_smaller_and_never_larger_than_its_room() {
        let room = NativeBounds { x: 10, y: 20, width: 300, height: 400 };
        let mut view = ConnectorView::default();
        assert_eq!(view.place(room), room);
        view.takes(Some(200), Some(4_000));
        assert_eq!(view.place(room), NativeBounds { width: 200, ..room });
        view.takes(None, Some(80));
        assert_eq!(view.place(room), NativeBounds { height: 80, ..room });

        let greeting: Value = serde_json::from_str(&ConnectorView::greeting(true, Some(room))).unwrap();
        let context = json!({ "theme": "dark", "containerDimensions": { "maxWidth": 300, "maxHeight": 400 } });
        assert_eq!((&greeting["hostContext"], &greeting["protocolVersion"]), (&context, &json!("2026-01-26")));
        let greeting: Value = serde_json::from_str(&ConnectorView::greeting(false, None)).unwrap();
        assert_eq!(greeting["hostContext"], json!({ "theme": "light" }));
    }
}
