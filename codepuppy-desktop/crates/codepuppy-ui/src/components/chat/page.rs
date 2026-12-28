//! The page of a chat and the first page, with the composer at the same place in both: what is typed and the
//! keyboard stay when the first message makes a chat of the first page.

use std::collections::BTreeMap;
use std::rc::Rc;

use rune::{El, Icon, ScrollSource, ScrollSpec, Transition, TxHandler, col, el, row};

use super::super::draw::{Draw, around, raised};
use super::super::layout::{TextSize, Weight};
use super::super::{Button, ChoiceLabel, Fact, Node, NodeKey, OptionalLabel, Part, Places, Role, UiIntent};
use crate::i18n::Message;
use crate::icons::{IconName, stroked};
use crate::tokens::leading;

/// How wide the messages and the composer are at most, and the room at both sides.
const COLUMN: f32 = 680.0;
const SIDE: f32 = 32.0;

/// The room at both sides of the composer besides that of the messages, and between two things over it.
const AROUND: f32 = 20.0;
const BETWEEN: f32 = 10.0;

/// How far from the end the reader counts as having left it.
const LEFT: f32 = 48.0;

/// How far from the end a page that follows it can stand.
const ENDS: f32 = 0.5;

/// How near the first or the last turn that is there comes before others are asked for.
const NEAR: f32 = 600.0;

/// How one chat is scrolled, for as long as its window shows it or another page in its place.
#[derive(Default)]
pub(in crate::components) struct ChatScroll {
    chat: String,
    /// The reader left the end: what is written there does not move the page.
    is_away: bool,
    /// The page goes back to the end by itself.
    is_returning: bool,
    /// How far the messages could be scrolled last.
    end: f32,
    /// Where the messages begin in the window.
    top: f32,
    /// Where each turn stands in the window: its upper and its lower edge.
    turns: BTreeMap<String, [f32; 2]>,
    /// What others were asked for around, and the first turn that was there then.
    asked: Option<[String; 2]>,
    /// The last question that was seen.
    newest: Option<String>,
}

impl ChatScroll {
    /// The first of `turns` that is not wholly above the page.
    fn first_in_view(&self, turns: &[String]) -> Option<usize> {
        turns.iter().position(|turn| self.turns.get(turn).is_some_and(|[_, bottom]| *bottom > self.top + 1.0))
    }

    /// The turn the reader left the page at, and how far under its upper edge that stood.
    fn left_at(&self, turns: &[String]) -> Option<(String, f32)> {
        let turn = turns.get(self.first_in_view(turns).filter(|_| self.is_away)?)?;
        Some((turn.clone(), self.turns.get(turn)?[0] - self.top))
    }
}

/// The page of a chat, or the first page, where a chat begins. It takes the whole place: the messages scroll in
/// it, the composer stays.
///
/// A long chat gives it only the turns around those the reader sees. When others are needed the page is told by
/// the number of the turn that is first in view, and what the reader sees stays where it is. At the end it
/// follows what is written.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ChatPage {
    pub key: NodeKey,
    /// The words over the composer of the first page.
    pub greeting: Option<ChoiceLabel>,
    /// Which chat it is, and what its messages are called for a reader.
    pub chat: Option<(String, ChoiceLabel)>,
    pub newest: Option<String>,
    pub has_more: [bool; 2],
    pub around: Option<&'static str>,
    pub latest: Option<UiIntent>,
    pub foot: Option<ChoiceLabel>,
    pub places: Places<4>,
}

impl ChatPage {
    /// The first page, with `greeting` over its composer.
    pub fn first(key: impl Into<NodeKey>, greeting: impl Into<ChoiceLabel>) -> ChatPage {
        ChatPage { greeting: Some(greeting.into()), ..ChatPage::new(key.into()) }
    }

    /// The chat `id`. `label` is what its messages are called, for a reader.
    pub fn chat(key: impl Into<NodeKey>, id: impl Into<String>, label: impl Into<ChoiceLabel>) -> ChatPage {
        ChatPage { chat: Some((id.into(), label.into())), ..ChatPage::new(key.into()) }
    }

    fn new(key: NodeKey) -> ChatPage {
        let places = Places::new(&key);
        ChatPage {
            key,
            greeting: None,
            chat: None,
            newest: None,
            has_more: [false, false],
            around: None,
            latest: None,
            foot: None,
            places,
        }
    }

    with! {
        /// Whether there are turns before the first that is given, and after the last.
        fn more(before: bool, after: bool) => has_more = [before, after];
        /// What asks for the turns around one: [`UiIntent::Choose`] with this list and the number of the turn.
        /// Those around it are given from then on, whatever is written at the end.
        fn around(list: &'static str) => around = Some(list);
        /// Sent when the reader is at the end again: the last turns are given from then on.
        fn latest(intent: impl Into<UiIntent>) => latest = Some(intent.into());
        /// Which question is the last one. Another one moves the page to the end.
        fn newest(question: Option<String>) => newest = question;
        /// A line under the composer.
        fn foot(words: impl Into<OptionalLabel>) => foot = words.into().0;
    }
    places! {
        /// What is said in the middle of a chat without messages, or over the greeting of the first page.
        fn notice => 0;
        /// The turns, one after another. Each keeps its key while it is there.
        fn turns => 1;
        /// What the user has to answer now, over the composer.
        fn cards => 2;
        /// The [`super::ComposerSurface`].
        fn composer => 3;
    }

    /// What the page is told when others than the turns that are there are needed, or the last ones.
    fn log(&self, draw: &Draw<'_>, chat: &str, label: &ChoiceLabel) -> El {
        let palette = draw.palette();
        let key = format!("{}:log", self.key);
        let held = draw.memory.chat(&self.key);
        if held.borrow().chat != chat {
            *held.borrow_mut() = ChatScroll { chat: chat.to_owned(), ..ChatScroll::default() };
        }
        let is_away = held.borrow().is_away;
        let nodes = self.places.at(1);
        let turns: Rc<[String]> = nodes.iter().map(|node| node.key().to_owned()).collect();
        let asked_for = |index: usize| self.around.map(|listbox| UiIntent::Choose { listbox, index });
        let asks: Rc<[Option<TxHandler>]> =
            (0..turns.len()).map(|index| asked_for(index).map(|intent| draw.press(intent))).collect();
        let latest = self.latest.map(|intent| draw.press(intent));
        let [has_older, has_newer] = self.has_more;

        // At the end again, wherever the page was.
        let to_end = |glides: bool| {
            let (held, latest, key) = (Rc::clone(&held), latest.clone(), key.clone());
            TxHandler::from_erased(move |state, tx| {
                let glides = glides && !has_newer;
                let was_away = {
                    let mut scroll = held.borrow_mut();
                    scroll.is_returning = glides;
                    std::mem::take(&mut scroll.is_away)
                };
                if glides {
                    tx.scroll_to_bottom(key.clone());
                } else {
                    tx.scroll_to_bottom_instant(key.clone());
                }
                if let Some(latest) = latest.as_ref().filter(|_| was_away) {
                    latest.call(state, tx);
                }
            })
        };
        // It is shown again after another page: where the reader left it.
        let shown = {
            let (held, turns) = (Rc::clone(&held), Rc::clone(&turns));
            TxHandler::from_erased(move |_, tx| match held.borrow_mut().left_at(&turns) {
                Some((turn, at)) => tx.scroll_key_to(turn, at),
                None => tx.live_only(),
            })
        };
        // A page at its end has the last turns, whatever was given before.
        let follows = latest
            .clone()
            .filter(|_| has_newer && !is_away)
            .map(|latest| el().key(format!("{key}:follows")).size(0.0, 0.0).a11y_hidden().on_mount_handler(latest));
        let asked = self.newest.as_ref().map(|question| {
            let (held, newest, to_end) = (Rc::clone(&held), question.clone(), to_end(false));
            el().key(format!("{key}:newest:{question}")).size(0.0, 0.0).a11y_hidden().on_mount_handler(
                TxHandler::from_erased(move |state, tx| {
                    let before = held.borrow_mut().newest.replace(newest.clone());
                    match before {
                        Some(before) if before != newest => to_end.call(state, tx),
                        _ => tx.live_only(),
                    }
                }),
            )
        });
        let scrolled = {
            let (held, turns, latest, key) = (Rc::clone(&held), Rc::clone(&turns), latest.clone(), key.clone());
            move |state: rune::StateAccess<'_>, at: rune::ScrollPos, tx: &mut rune::Tx| {
                let left = at.max[1] - at.offset[1];
                let mut scroll = held.borrow_mut();
                let has_grown = (at.max[1] - scroll.end).abs() > ENDS;
                scroll.end = at.max[1];
                let is_by_hand = matches!(at.source, ScrollSource::Direct | ScrollSource::Momentum);
                let is_returning = std::mem::take(&mut scroll.is_returning);
                // What is written does not leave the reader behind who stands a little over the end.
                if !scroll.is_away && !is_by_hand && (is_returning || has_grown) {
                    scroll.is_returning = is_returning && left > ENDS;
                    if !scroll.is_returning {
                        tx.scroll_to_bottom_instant(key.clone());
                    }
                    return tx.live_only();
                }
                let was_away = scroll.is_away;
                scroll.is_away = left > LEFT || (was_away && has_newer);
                if !scroll.is_away {
                    drop(scroll);
                    match &latest {
                        Some(latest) if was_away => latest.call(state, tx),
                        _ if was_away => {}
                        _ => tx.live_only(),
                    }
                    return;
                }
                let is_near = (at.offset[1] < NEAR && has_older) || (left < NEAR && has_newer);
                let first = scroll.first_in_view(&turns).filter(|_| !was_away || is_near);
                let asks = first.and_then(|first| Some((first, asks.get(first)?.as_ref()?)));
                if let Some((first, ask)) = asks {
                    let around = Some([turns[first].clone(), turns[0].clone()]);
                    if scroll.asked != around {
                        scroll.asked = around;
                        drop(scroll);
                        tx.keep_on_screen(turns[first].clone());
                        ask.call(state, tx);
                        return;
                    }
                }
                if was_away {
                    tx.live_only();
                }
            }
        };
        let place = {
            let held = Rc::clone(&held);
            move |[_, y, _, _]: [f32; 4], tx: &mut rune::Tx| {
                held.borrow_mut().top = y;
                tx.live_only();
            }
        };
        held.borrow_mut().turns.retain(|turn, _| turns.contains(turn));
        let drawn = draw.nodes(nodes).into_iter().zip(turns.iter()).map(|(turn, key)| {
            let (held, key) = (Rc::clone(&held), key.clone());
            turn.on_layout_any(move |[_, y, _, height], tx| {
                held.borrow_mut().turns.insert(key.clone(), [y, y + height]);
                tx.live_only();
            })
        });
        let column = col().w_full().max_w(COLUMN).gap(16.0).instant_changes().children(drawn);
        let column =
            col().w_full().items_center().px(SIDE).pt(28.0).pb(56.0).child(column).children(asked).children(follows);
        let log = col()
            .key(key.clone())
            .role("log")
            .label(draw.say(label))
            .focusable(true)
            .no_focus_ring()
            .w_full()
            .h_full()
            .scroll(ScrollSpec::stick_bottom())
            .scroll_anchor()
            .on_layout_any(place)
            .on_scroll_offset_handler(scrolled)
            .on_mount_handler(shown)
            .child(column);

        let jump = is_away.then(|| {
            let words = Message::ConversationToEnd;
            let to = format!("{key}:jump");
            let button = Button::new(to.clone(), words).sm().pill().icon(IconName::ChevronDown);
            let button = raised(button.drawn(draw, Some(to_end(true))), draw.theme.shadows.md);
            around(&to, row().pin(Some(0.0), None, Some(0.0), Some(14.0)).justify_center().child(button))
        });
        let notice = self.places.at(0);
        let notice = (!notice.is_empty()).then(|| {
            let middle = col().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).padding(20.0).center();
            middle.children(draw.nodes(notice))
        });
        // Another chat is another log: it begins at its end.
        let page = col().key(format!("{key}:{chat}")).role("none").w_full().grow(1.0).shrink().min_h(0.0);
        page.fill(palette.canvas.color()).child(log).children(notice).children(jump)
    }

    fn over_the_composer(&self, draw: &Draw<'_>, greeting: &ChoiceLabel) -> Vec<El> {
        let palette = draw.palette();
        let notice = self.places.at(0);
        let notice =
            (!notice.is_empty()).then(|| col().w_full().max_w(COLUMN).mb(16.0).children(draw.in_column(notice)));
        let style = draw.style(TextSize::Hero, Weight::Medium);
        let words = rune::text(draw.say(greeting)).font(style.lh(style.size * leading::TIGHT));
        let words = words.color(palette.text_primary.color()).wrap().align(rune::Align::Center);
        // It rises to its place when a chat ends and this page comes back.
        let rises = Transition::asymmetric(Transition::offset(0.0, 10.0), Transition::none());
        let heading = col().key(format!("{}:greeting", self.key)).role(Role::Heading.aria()).level(1);
        let heading = heading.label(draw.say(greeting)).w_full().items_center().pl(style.size / 2.0).mb(28.0);
        // Its upper edge is at 36 parts of 100 of the window, of which 44 points are over this page and 4 under it.
        let room = el().flex_basis_frac(0.36).shrink().min_h(0.0).mb(0.36 * 48.0 - 44.0);
        vec![
            room,
            col()
                .w_full()
                .items_center()
                .px(40.0)
                .shrink_by(0.0)
                .children(notice)
                .child(heading.child(words).transition(rises)),
        ]
    }
}

impl Part for ChatPage {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Group
    }

    fn nodes(&self) -> &[Node] {
        &self.places.0
    }

    fn nodes_mut(&mut self) -> &mut [Node] {
        &mut self.places.0
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(self.greeting.as_ref()));
        tell(Fact::Words(self.chat.as_ref().map(|(_, label)| label)));
        tell(Fact::Words(self.foot.as_ref()));
        tell(Fact::Sends(self.around.map(|listbox| UiIntent::Choose { listbox, index: 0 })));
        tell(Fact::Sends(self.latest));
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let above = match (&self.chat, &self.greeting) {
            (Some((chat, label)), _) => vec![self.log(draw, chat, label)],
            (None, Some(greeting)) => self.over_the_composer(draw, greeting),
            (None, None) => Vec::new(),
        };
        let cards = self.places.at(2);
        let dock = col().key(format!("{}:dock", self.key)).role("none").w_full().items_center().shrink_by(0.0);
        let dock = match (&self.chat, cards.is_empty()) {
            (None, _) => dock.px(40.0),
            // The place of the cards stays when there are none.
            (Some(_), true) => dock.pt(12.0 + BETWEEN),
            (Some(_), false) => dock.pt(12.0),
        };
        let cards = (!cards.is_empty()).then(|| {
            // They have a place of their own to scroll in: the composer stays whole. It is wider than they are,
            // up to the composer, so that nothing cuts off their shadows.
            let cards = col().w_full().gap(BETWEEN).children(draw.in_column(cards));
            col()
                .key(format!("{}:cards", self.key))
                .mx(-AROUND)
                .px(AROUND)
                .mt(-12.0)
                .pt(12.0)
                .mb(-BETWEEN)
                .pb(BETWEEN)
                .min_h(0.0)
                .shrink()
                .scroll(ScrollSpec::default())
                .child(cards)
        });
        let foot = self.foot.as_ref().map(|words| {
            let style = draw.style(TextSize::Micro, Weight::Regular);
            let words = rune::text(draw.say(words)).font(style.lh(style.size * 1.45));
            let words = words.color(palette.text_muted.color()).shrink().wrap();
            row().key(format!("{}:foot", self.key)).role("none").w_full().justify_center().mt(6.0).child(words)
        });
        let composer = col().key(format!("{}:composer", self.key)).role("none").w_full().shrink_by(0.0);
        let composer = composer.children(draw.nodes(self.places.at(3))).children(foot);
        let inside = col().key(format!("{}:dock-inside", self.key)).role("none").w_full().max_w(COLUMN).min_h(0.0);
        let inside = inside.shrink().gap(BETWEEN).children(cards).child(composer);
        let dock = if self.chat.is_some() { dock.px(SIDE + AROUND).pb(16.0).max_h_frac(0.7) } else { dock };
        col()
            .key(&*self.key)
            .role("none")
            .w_full()
            .h_full()
            .min_h(0.0)
            .fill(palette.canvas.color())
            .instant_changes()
            .children(above)
            .child(dock.child(inside))
    }
}

static DOWN: Icon = stroked!("chat-begins", "1.7", r#"<path d="M12 5v14M5 12l7 7 7-7"/>"#);

/// What stands in the middle of a chat that has no messages: it is being read, it could not be, or there are
/// none yet.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ChatNotice {
    pub key: NodeKey,
    pub words: ChoiceLabel,
    pub hint: Option<ChoiceLabel>,
    pub is_busy: bool,
    /// The key of the button that tries again, its words and what it sends.
    pub retry: Option<(NodeKey, ChoiceLabel, UiIntent)>,
}

impl ChatNotice {
    /// `words` are the name of the chat or what went wrong.
    pub fn new(key: impl Into<NodeKey>, words: impl Into<ChoiceLabel>) -> ChatNotice {
        ChatNotice { key: key.into(), words: words.into(), hint: None, is_busy: false, retry: None }
    }

    with! {
        /// How to begin.
        fn hint(words: impl Into<OptionalLabel>) => hint = words.into().0;
        /// It is being read: a small ring turns before the words.
        fn busy() => is_busy = true;
    }

    /// The button that tries again.
    #[must_use]
    pub fn retry(
        mut self,
        key: impl Into<NodeKey>,
        words: impl Into<ChoiceLabel>,
        press: impl Into<UiIntent>,
    ) -> ChatNotice {
        self.retry = Some((key.into(), words.into(), press.into()));
        self
    }
}

impl Part for ChatNotice {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        if self.retry.is_some() { Role::Alert } else { Role::Status }
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.words)));
        tell(Fact::Words(self.hint.as_ref()));
        if let Some((_, words, press)) = &self.retry {
            tell(Fact::Words(Some(words)));
            tell(Fact::Sends(Some(*press)));
        }
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let notice = col().key(&*self.key).role(self.role().aria()).items_center().gap(8.0);
        let quiet = |words: &ChoiceLabel| {
            let words = draw.words(draw.say(words), TextSize::Small, Weight::Regular, palette.text_muted);
            words.max_w(400.0).align(rune::Align::Center)
        };
        if self.is_busy {
            let line = row().items_center().gap(8.0).child(draw.ring(false));
            return notice.child(line.child(quiet(&self.words)));
        }
        let name = draw.words(draw.say(&self.words), TextSize::Title, Weight::Strong, palette.text_primary);
        let hint = self.hint.as_ref().map(quiet);
        let sign = self
            .hint
            .as_ref()
            .map(|_| rune::icon(&DOWN, 16.0).color(palette.text_disabled.color()).mt(2.0).a11y_hidden());
        let retry = self.retry.as_ref().map(|(key, words, press)| {
            Button::ghost(key.clone(), words.clone()).sm().drawn(draw, Some(draw.press(*press)))
        });
        notice.child(name.align(rune::Align::Center)).children(hint).children(sign).children(retry)
    }
}
