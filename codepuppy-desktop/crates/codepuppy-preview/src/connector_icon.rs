//! The icon a connector gives a tool, as far as it is shown: an image of pixels that came with the word of it. No address
//! is ever asked for one, so none tells its connector who looks, and a drawing, which can do things, is none. A tool
//! without one keeps the sign every connector has (`packages/ui-mac/src/shared/mcp-safe-icons.ts`).

use std::collections::BTreeMap;

use codepuppy_contracts::entities::{CanonicalDirectory, EngineGeneration};
use codepuppy_contracts::ports::MonotonicInstant;
use serde::Deserialize;
use serde_json::Value;

use crate::image::{ImageSummary, Picture, pixels_of, within};
use crate::office::CancellationToken;

/// The most pixels one has across and down: it stands in a line of words.
const SIDE: usize = 64;
/// After how many nanoseconds an engine that did not say is asked once more: it knows nothing of a connector before it has
/// opened the folder, which may be as late as with the next message.
const ASKED_AGAIN_NS: u64 = 10_000_000_000;
/// How the images that are shown begin.
const TYPES: [&str; 3] = ["image/png", "image/jpeg", "image/webp"];

/// What a connector says the icons of a tool are, the one it would have first.
#[derive(Clone, Debug, Deserialize)]
#[serde(transparent)]
pub struct GivenIcons(Value);

/// The icon of a tool, in a light window and in a dark one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectorIcon {
    light: Picture,
    dark: Picture,
}

impl ConnectorIcon {
    /// The first of `given` that is shown, one for the light or the dark before one for both and that before any other.
    /// `decode` reads base64.
    pub fn of(given: &GivenIcons, decode: impl Fn(&str) -> Option<Vec<u8>>) -> Option<Self> {
        let icons = given.0.as_array()?;
        let mut read: Vec<Option<Option<Picture>>> = vec![None; icons.len()];
        let mut first = |theme: &str| {
            let rank = |icon: &Value| match icon["theme"].as_str() {
                Some(of) if of == theme => 0,
                Some("light" | "dark") => 2,
                _ => 1,
            };
            let mut order: Vec<usize> = (0..icons.len()).collect();
            order.sort_by_key(|at| rank(&icons[*at]));
            order.into_iter().find_map(|at| read[at].get_or_insert_with(|| shown(&icons[at], &decode)).clone())
        };
        Some(Self { light: first("light")?, dark: first("dark")? })
    }

    pub fn in_window(&self, is_dark: bool) -> &Picture {
        if is_dark { &self.dark } else { &self.light }
    }
}

/// The icons of the tools of the connectors in every folder. Each engine is asked for them until it said what they are, and
/// that stays until another says something else.
#[derive(Default)]
pub struct IconBook(BTreeMap<(CanonicalDirectory, String), Known>);

/// What a connector said its tools look like, and the engine that was asked for it last.
#[derive(Default)]
struct Known {
    asked: Option<EngineGeneration>,
    /// When that one was asked and did not say.
    unsaid: Option<MonotonicInstant>,
    of: BTreeMap<String, ConnectorIcon>,
}

impl IconBook {
    /// The icon of `tool` of `connector` in `folder` for a dark window or a light one, as far as it is known, and the
    /// engine to ask for those of the connector `now`, of the one that `runs`. It counts as asked from here on: whoever
    /// cannot ask it says so ([`Self::nobody_asks`]).
    pub fn icon(
        &mut self,
        (folder, connector): (&CanonicalDirectory, &str),
        tool: &str,
        is_dark: bool,
        (runs, now): (Option<EngineGeneration>, MonotonicInstant),
    ) -> (Option<Picture>, Option<EngineGeneration>) {
        let known = self.0.entry((folder.clone(), connector.to_owned())).or_default();
        let is_late = |unsaid: MonotonicInstant| now.saturating_elapsed_since(unsaid) >= ASKED_AGAIN_NS;
        let asks = runs.filter(|_| known.asked != runs || known.unsaid.is_some_and(is_late));
        if asks.is_some() {
            (known.asked, known.unsaid) = (runs, None);
        }
        (known.of.get(tool).map(|icon| icon.in_window(is_dark).clone()), asks)
    }

    /// What is known of the connector at `place`, for what `engine` says or does not say of it. `None` once another one was
    /// asked: whatever comes of `engine` then counts no more.
    fn asked_of(
        &mut self,
        (folder, connector): (&CanonicalDirectory, &str),
        engine: EngineGeneration,
    ) -> Option<&mut Known> {
        self.0.get_mut(&(folder.clone(), connector.to_owned())).filter(|known| known.asked == Some(engine))
    }

    /// Nobody could go and ask `engine` for the icons of the connector at `place`: whoever looks at one next has it asked.
    pub fn nobody_asks(&mut self, place: (&CanonicalDirectory, &str), engine: EngineGeneration) {
        if let Some(known) = self.asked_of(place, engine) {
            known.asked = None;
        }
    }

    /// `engine` was asked for the icons of the connector at `place` and did not say, by `now`: that is no answer, and it is
    /// asked once more after a while.
    pub fn did_not_say(&mut self, place: (&CanonicalDirectory, &str), engine: EngineGeneration, now: MonotonicInstant) {
        if let Some(known) = self.asked_of(place, engine) {
            known.unsaid = Some(now);
        }
    }

    /// `engine` says that the connector at `place` has the icons `of` its tools. Returns whether that is news.
    pub fn put(
        &mut self,
        place: (&CanonicalDirectory, &str),
        engine: EngineGeneration,
        of: BTreeMap<String, ConnectorIcon>,
    ) -> bool {
        let known = self.asked_of(place, engine).filter(|known| known.of != of);
        known.map(|known| known.of = of).is_some()
    }
}

/// The pixels of `icon`; `None` for what is not shown. What it says it is has to be what it is.
fn shown(icon: &Value, decode: impl Fn(&str) -> Option<Vec<u8>>) -> Option<Picture> {
    let (kind, bytes) = icon["src"].as_str()?.strip_prefix("data:")?.split_once(";base64,")?;
    let kind = TYPES.into_iter().find(|known| *known == kind)?;
    if icon.get("mimeType").is_some_and(|said| said != kind) {
        return None;
    }
    let bytes = decode(bytes)?;
    if ImageSummary::of(&bytes).media_type != Some(kind) {
        return None;
    }
    within(pixels_of(&bytes, &CancellationToken::default())?, SIDE)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::image::tests::stored_png;

    /// An image of one level: black or white.
    fn image(width: u32, height: usize, level: u8) -> Vec<u8> {
        stored_png(width, &vec![vec![level; width as usize / 8]; height])
    }

    /// The bytes are written by their names here: which letters they come in is for whoever reads them.
    fn read(icons: Value) -> Option<ConnectorIcon> {
        let bytes = |name: &str| match name {
            "black" => Some(image(8, 2, 0)),
            "white" => Some(image(8, 2, 0xff)),
            "large" => Some(image(640, 320, 0xff)),
            "cut" => Some(image(8, 2, 0)[..40].to_vec()),
            "drawing" => Some(b"<svg xmlns='http://www.w3.org/2000/svg'/>".to_vec()),
            _ => None,
        };
        ConnectorIcon::of(&serde_json::from_value(icons).unwrap(), bytes)
    }

    fn icon(name: &str) -> Value {
        json!({ "src": format!("data:image/png;base64,{name}") })
    }

    fn themed(name: &str, theme: &str) -> Value {
        let mut icon = icon(name);
        icon["theme"] = json!(theme);
        icon
    }

    fn colour(icons: Value, is_dark: bool) -> Option<[u8; 4]> {
        read(icons)?.in_window(is_dark).rgba.first_chunk().copied()
    }

    const BLACK: Option<[u8; 4]> = Some([0, 0, 0, 255]);
    const WHITE: Option<[u8; 4]> = Some([255; 4]);

    #[test]
    fn each_engine_is_asked_once_for_the_icons_of_a_connector_and_what_is_known_stays_meanwhile() {
        let folder = CanonicalDirectory::new("/work").unwrap();
        let (first, place, now) = (EngineGeneration::new(1), (&folder, "standin"), MonotonicInstant::from_nanos(7));
        let mut book = IconBook::default();
        assert_eq!(book.icon(place, "chart", false, (None, now)), (None, None));
        assert_eq!(book.icon(place, "chart", false, (Some(first), now)), (None, Some(first)));
        assert_eq!(book.icon(place, "chart", false, (Some(first), now)), (None, None), "it is asked already");
        let drawn = read(json!([{ "src": "data:image/png;base64,black" }])).unwrap();
        let icons = BTreeMap::from([(String::from("chart"), drawn.clone())]);
        assert!(book.put(place, first, icons.clone()));
        assert!(!book.put(place, first, icons), "nothing new");
        let shown = Some(drawn.in_window(false).clone());
        assert_eq!(book.icon(place, "chart", false, (None, now)), (shown.clone(), None));
        assert_eq!(book.icon(place, "chart", false, (Some(first.next()), now)), (shown, Some(first.next())));
        assert_eq!(book.icon(place, "note", false, (None, now)), (None, None));
        assert!(!book.put((&folder, "other"), first, BTreeMap::new()), "nobody looks at it");
    }

    /// The first engine is still at the icons it was given as the next one says what they are. Red where only what an engine
    /// does not say is looked at for who says it: the old icons would stand over the new ones, and nobody asks again.
    #[test]
    fn the_icons_of_an_engine_that_is_gone_do_not_stand_over_those_of_the_next() {
        let folder = CanonicalDirectory::new("/work").unwrap();
        let (first, place, now) = (EngineGeneration::new(1), (&folder, "standin"), MonotonicInstant::from_nanos(7));
        let mut book = IconBook::default();
        let [old, new] = ["black", "white"]
            .map(|name| BTreeMap::from([(String::from("chart"), read(json!([icon(name)])).unwrap())]));
        for engine in [first, first.next()] {
            assert_eq!(book.icon(place, "chart", false, (Some(engine), now)).1, Some(engine));
        }
        let shown = Some(new["chart"].in_window(false).clone());
        assert!(book.put(place, first.next(), new));
        assert!(!book.put(place, first, old));
        assert_eq!(book.icon(place, "chart", false, (Some(first.next()), now)), (shown, None));
    }

    /// Red where an engine counts as asked although nobody went: it would never be asked for these icons again. The same
    /// where it did not say, as it does not for a folder it has not opened yet.
    #[test]
    fn an_engine_nobody_could_ask_is_asked_with_the_next_look_and_one_that_did_not_say_after_a_while() {
        let folder = CanonicalDirectory::new("/work").unwrap();
        let (first, place, now) = (EngineGeneration::new(1), (&folder, "standin"), MonotonicInstant::from_nanos(7));
        let mut book = IconBook::default();
        let asks = |book: &mut IconBook, runs, now| book.icon(place, "chart", false, (Some(runs), now)).1;
        for _ in 0..2 {
            assert_eq!(asks(&mut book, first, now), Some(first));
            book.nobody_asks(place, first);
        }
        assert_eq!([(); 2].map(|()| asks(&mut book, first, now)), [Some(first), None], "somebody goes this time");
        book.did_not_say(place, first, now);
        let after = |nanos| MonotonicInstant::from_nanos(now.nanos() + nanos);
        let (late, soon) = (after(ASKED_AGAIN_NS), after(ASKED_AGAIN_NS - 1));
        assert_eq!(asks(&mut book, first, soon), None, "not with every frame");
        assert_eq!([(); 2].map(|()| asks(&mut book, first, late)), [Some(first), None]);

        // Another engine runs while the first is asked: what comes of that is nothing to it.
        let next = first.next();
        assert_eq!(asks(&mut book, next, late), Some(next));
        book.nobody_asks(place, first);
        book.did_not_say(place, first, late);
        assert_eq!(asks(&mut book, next, after(3 * ASKED_AGAIN_NS)), None);
        book.nobody_asks((&folder, "other"), first);
        assert_eq!(book.0.len(), 1, "nobody looked at the other one");
    }

    #[test]
    fn a_tool_shows_the_first_icon_that_is_for_its_window() {
        let both = json!([themed("white", "dark"), themed("black", "light")]);
        assert_eq!((colour(both.clone(), false), colour(both, true)), (BLACK, WHITE));
        let plain = json!([themed("white", "dark"), icon("black")]);
        assert_eq!((colour(plain.clone(), false), colour(plain, true)), (BLACK, WHITE));
        let only = json!([themed("white", "dark")]);
        assert_eq!(colour(only, false), WHITE, "one for the other light is better than none");
        assert_eq!(colour(json!([icon("cut"), icon("black"), icon("white")]), true), BLACK);
    }

    #[test]
    fn an_icon_that_has_to_be_fetched_or_is_not_what_it_says_is_none() {
        let refused = [
            json!([]),
            json!(null),
            json!(["black", null, 3]),
            json!([{ "src": "https://icons.example/red.png" }]),
            json!([{ "src": "file:///work/red.png" }]),
            json!([{ "src": "data:image/svg+xml;base64,drawing" }]),
            json!([{ "src": "data:image/png;base64,drawing" }]),
            json!([{ "src": "data:image/jpeg;base64,black" }]),
            json!([{ "src": "data:image/png;base64,black", "mimeType": "image/jpeg" }]),
            json!([icon("nothing"), icon("cut")]),
        ];
        for icons in refused {
            assert_eq!(read(icons.clone()), None, "{icons}");
        }
        let said = json!([{ "src": "data:image/png;base64,black", "mimeType": "image/png" }]);
        assert_eq!(colour(said, false), BLACK);
    }

    #[test]
    fn a_large_icon_is_kept_small() {
        let icon = read(json!([icon("large")])).unwrap();
        let shown = icon.in_window(false);
        assert_eq!((shown.width, shown.height, shown.rgba.len()), (64, 32, 64 * 32 * 4));
        assert_eq!(shown.rgba.first_chunk(), Some(&[255; 4]));
    }
}
