//! Formulas and diagrams of an answer. A page of the application draws them with the libraries of the released
//! client, one at a time; what came out is kept here for as long as somebody looks at it.
//!
//! [`DrawingShelf`] decides which one is drawn next and which pixels are given back. It draws nothing and has no
//! clock: who has the page asks for the [next](DrawingShelf::take_next) one and says what
//! [became](DrawingShelf::done) of it.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use codepuppy_contracts::primitives::Sha256Digest;

use crate::Picture;

/// How many bytes of pixels are kept of drawings nobody looks at.
const MAX_IDLE_BYTES: usize = 64 * 1024 * 1024;
/// How many drawings are remembered that nobody shows.
const MAX_IDLE: usize = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DrawingKind {
    /// A formula in TeX: between the words of a line, or on lines of its own.
    Formula { is_apart: bool },
    /// A diagram in the language of Mermaid.
    Diagram,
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
    /// `None` once its pixels were given back.
    pub picture: Option<Picture>,
}

/// What became of a drawing.
#[derive(Clone, Debug, PartialEq)]
pub enum DrawingState {
    /// Nobody drew it yet.
    Awaited,
    Drawn(Drawn),
    /// The library says what is wrong with the source, in its own words.
    Refused(Arc<str>),
    /// It took too long, or its page ended with it. It is not tried again.
    Lost,
    /// There was no page to draw it. Another one is tried when somebody comes near it again.
    Unloaded,
}

/// How near somebody who shows a drawing is to seeing it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Sight {
    Away,
    /// It comes into view when the page moves on a little.
    Near,
    OnScreen,
}

#[derive(Debug)]
struct Entry {
    drawing: Drawing,
    state: DrawingState,
    /// Who shows it.
    viewers: BTreeMap<String, Sight>,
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

    fn bytes(&self) -> usize {
        match &self.state {
            DrawingState::Drawn(Drawn { picture: Some(picture), .. }) => picture.rgba.len(),
            _ => 0,
        }
    }

    /// Whether somebody who comes near has to wait for it.
    fn is_wanting(&self) -> bool {
        matches!(self.state, DrawingState::Awaited | DrawingState::Drawn(Drawn { picture: None, .. }))
    }
}

/// The drawings of every window.
#[derive(Debug, Default)]
pub struct DrawingShelf {
    /// The names and versions of the libraries they are drawn with.
    libraries: String,
    entries: BTreeMap<Sha256Digest, Entry>,
    /// The one that is drawn now.
    current: Option<Sha256Digest>,
    /// What was written in those that were lost, in any look.
    lost: BTreeSet<Sha256Digest>,
    /// When something changed last for each who shows a drawing.
    news: BTreeMap<String, u64>,
    /// Counts what happened here.
    now: u64,
}

impl DrawingShelf {
    pub fn new(libraries: impl Into<String>) -> Self {
        Self { libraries: libraries.into(), ..Self::default() }
    }

    /// What there is of `drawing` now.
    pub fn find(&self, drawing: &Drawing) -> DrawingState {
        match self.entries.get(&drawing.digest(&self.libraries)) {
            Some(entry) => entry.state.clone(),
            None if self.lost.contains(&drawing.written()) => DrawingState::Lost,
            None => DrawingState::Awaited,
        }
    }

    /// A number that is larger after something changed for one of the viewers whose names begin with `viewers`.
    pub fn news(&self, viewers: &str) -> u64 {
        let all = self.news.range(viewers.to_owned()..).take_while(|(name, _)| name.starts_with(viewers));
        all.map(|(_, when)| *when).max().unwrap_or_default()
    }

    /// `viewer` shows `drawings` and nothing else, and is so near to seeing them. Returns whether one of them has
    /// to be drawn.
    pub fn see(&mut self, viewer: &str, drawings: &[Drawing], sight: Sight) -> bool {
        self.now += 1;
        let now = self.now;
        let shown: BTreeMap<_, _> = drawings.iter().map(|drawing| (drawing.digest(&self.libraries), drawing)).collect();
        for (digest, entry) in &mut self.entries {
            if !shown.contains_key(digest) {
                entry.viewers.remove(viewer);
            }
        }
        let mut is_wanting = false;
        for (digest, drawing) in shown {
            let is_lost = self.lost.contains(&drawing.written());
            let state = if is_lost { DrawingState::Lost } else { DrawingState::Awaited };
            let entry = self.entries.entry(digest).or_insert_with(|| Entry {
                drawing: drawing.clone(),
                state,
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
            entry.viewers.insert(viewer.to_owned(), sight);
            entry.seen = now;
            is_wanting |= sight > Sight::Away && entry.is_wanting();
        }
        self.give_back();
        is_wanting
    }

    /// Whose names begin with `viewers` are gone.
    pub fn leave(&mut self, viewers: &str) {
        for entry in self.entries.values_mut() {
            entry.viewers.retain(|name, _| !name.starts_with(viewers));
        }
        self.news.retain(|name, _| !name.starts_with(viewers));
        self.give_back();
    }

    /// The drawing that is drawn next, if one is due: of those on the screen the one that was asked for first, and
    /// then of those that are near. What nobody is near to any more is not drawn. One at a time: there is no next
    /// one before this is [`done`](Self::done).
    pub fn take_next(&mut self) -> Option<(Sha256Digest, Drawing)> {
        if self.current.is_some() {
            return None;
        }
        let due = self.entries.iter().filter(|(_, entry)| entry.sight() > Sight::Away && entry.is_wanting());
        let (digest, entry) = due.min_by_key(|(_, entry)| (std::cmp::Reverse(entry.sight()), entry.asked))?;
        self.current = Some(*digest);
        Some((*digest, entry.drawing.clone()))
    }

    /// The one that was given out as the next one is drawn, or not.
    pub fn done(&mut self, digest: Sha256Digest, state: DrawingState) {
        self.current.take_if(|current| *current == digest);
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
    /// large as it was, and they are drawn again when somebody comes near.
    fn give_back(&mut self) {
        let away = |entry: &Entry| entry.sight() == Sight::Away;
        let mut idle: Vec<_> = self.entries.iter().filter(|(_, entry)| away(entry)).collect();
        idle.sort_by_key(|(_, entry)| std::cmp::Reverse(entry.seen));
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
                if is_over && self.current != Some(*digest) {
                    gone.push(*digest);
                }
            }
        }
        for digest in unshown {
            if let Some(entry) = self.entries.get_mut(&digest)
                && let DrawingState::Drawn(drawn) = &mut entry.state
            {
                drawn.picture = None;
                told(&mut self.news, self.now, entry);
            }
        }
        for digest in gone {
            self.entries.remove(&digest);
        }
    }
}

/// Something changed `now` for all who show `entry`.
fn told(news: &mut BTreeMap<String, u64>, now: u64, entry: &Entry) {
    news.extend(entry.viewers.keys().map(|viewer| (viewer.clone(), now)));
}

#[cfg(test)]
#[allow(clippy::panic)]
mod tests {
    use super::*;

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

    fn drawn(bytes: usize) -> DrawingState {
        let picture = Picture { width: (bytes / 4) as u32, height: 1, rgba: vec![0; bytes].into() };
        DrawingState::Drawn(Drawn { width: 9.0, height: 8.0, ascent: 6.0, margin: 2.0, picture: Some(picture) })
    }

    /// The source of what is drawn next; it stays the current one.
    fn next(shelf: &mut DrawingShelf) -> Option<String> {
        shelf.take_next().map(|(_, drawing)| drawing.source.to_string())
    }

    fn finish(shelf: &mut DrawingShelf, drawing: &Drawing, state: DrawingState) {
        shelf.done(drawing.digest("test 1"), state);
    }

    #[test]
    fn those_on_the_screen_are_drawn_first_and_one_at_a_time() {
        let mut shelf = DrawingShelf::new("test 1");
        let [near, first, second] = ["near", "first", "second"].map(formula);
        assert!(shelf.see("a", std::slice::from_ref(&near), Sight::Near));
        assert!(shelf.see("b", &[first.clone(), second.clone()], Sight::OnScreen));
        let drawing = shelf.take_next().map(|(_, drawing)| drawing);
        assert!(drawing == Some(first.clone()) || drawing == Some(second.clone()), "{drawing:?}");
        assert_eq!(shelf.take_next(), None, "one is drawn now");
        let (one, other) = if drawing == Some(first.clone()) { (first, second) } else { (second, first) };
        finish(&mut shelf, &one, drawn(4));
        assert_eq!(next(&mut shelf), Some(other.source.to_string()));
        finish(&mut shelf, &other, drawn(4));
        assert_eq!(next(&mut shelf), Some(String::from("near")));
        finish(&mut shelf, &near, DrawingState::Refused("no".into()));
        assert_eq!(next(&mut shelf), None);
        assert_eq!(shelf.find(&near), DrawingState::Refused("no".into()));
        assert!(!shelf.see("a", std::slice::from_ref(&near), Sight::OnScreen), "it is not asked for again");
    }

    #[test]
    fn what_nobody_is_near_to_any_more_is_not_drawn() {
        let mut shelf = DrawingShelf::new("test 1");
        let [passed, gone, stays] = ["passed", "gone", "stays"].map(formula);
        shelf.see("a", std::slice::from_ref(&passed), Sight::OnScreen);
        shelf.see("b", std::slice::from_ref(&gone), Sight::OnScreen);
        shelf.see("c", std::slice::from_ref(&stays), Sight::Near);
        shelf.see("a", std::slice::from_ref(&passed), Sight::Away);
        shelf.leave("b");
        assert_eq!(next(&mut shelf), Some(String::from("stays")));
        finish(&mut shelf, &stays, drawn(4));
        assert_eq!(next(&mut shelf), None);
        // One that is shown in two places counts as the nearer of them.
        shelf.see("d", std::slice::from_ref(&passed), Sight::OnScreen);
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
        shelf.see("chat:block1", std::slice::from_ref(&light), Sight::OnScreen);
        shelf.see("chat:block2", std::slice::from_ref(&light), Sight::Away);
        assert_eq!(shelf.news(""), 0);
        shelf.take_next();
        finish(&mut shelf, &light, drawn(4));
        assert_eq!(shelf.find(&light), drawn(4));
        for look in &looks {
            assert_eq!(shelf.find(look), DrawingState::Awaited, "{look:?}");
        }
        assert_ne!(light.digest("test 1"), light.digest("test 2"), "another library draws it another way");
        let news =
            |shelf: &DrawingShelf| ["chat", "chat:block1", "chat:block2", "chat:block3"].map(|key| shelf.news(key));
        let before = news(&shelf);
        assert!(before[0] > 0 && before[3] == 0, "{before:?}");
        assert_eq!(before, [before[0], before[0], before[0], 0]);
        // What comes later is always more, also once somebody left.
        shelf.see("chat:block2", std::slice::from_ref(&looks[0]), Sight::OnScreen);
        shelf.leave("chat:block1");
        shelf.take_next();
        finish(&mut shelf, &looks[0], drawn(4));
        let after = news(&shelf);
        assert!(after[0] > before[0] && after[1] == 0 && after[2] == after[0], "{after:?}");
        shelf.leave("chat");
        assert_eq!(news(&shelf), [0; 4]);
    }

    #[test]
    fn without_a_page_the_source_stays_until_somebody_comes_near_again() {
        let mut shelf = DrawingShelf::new("test 1");
        let one = formula("one");
        shelf.see("a", std::slice::from_ref(&one), Sight::OnScreen);
        shelf.take_next();
        finish(&mut shelf, &one, DrawingState::Unloaded);
        assert_eq!((shelf.find(&one), next(&mut shelf)), (DrawingState::Unloaded, None));
        assert!(!shelf.see("a", std::slice::from_ref(&one), Sight::OnScreen), "it is not tried over and over");
        shelf.see("a", std::slice::from_ref(&one), Sight::Away);
        assert!(shelf.see("a", std::slice::from_ref(&one), Sight::OnScreen));
        assert_eq!(next(&mut shelf), Some(String::from("one")));
    }

    #[test]
    fn one_that_was_lost_is_not_tried_again_in_any_look() {
        let mut shelf = DrawingShelf::new("test 1");
        let light = Drawing { kind: DrawingKind::Diagram, ..formula("loops") };
        let dark = Drawing { is_dark: true, ..light.clone() };
        let other = formula("loops");
        shelf.see("a", std::slice::from_ref(&light), Sight::OnScreen);
        shelf.see("b", std::slice::from_ref(&dark), Sight::Near);
        shelf.take_next();
        finish(&mut shelf, &light, DrawingState::Lost);
        assert_eq!([shelf.find(&light), shelf.find(&dark)], [DrawingState::Lost, DrawingState::Lost]);
        assert!(shelf.news("a") > 0 && shelf.news("a") == shelf.news("b"), "both hear of it");
        assert_eq!(next(&mut shelf), None);
        shelf.forget();
        let large = Drawing { scale: 400, ..light };
        assert!(!shelf.see("a", std::slice::from_ref(&large), Sight::OnScreen));
        assert_eq!(shelf.find(&large), DrawingState::Lost);
        assert!(shelf.see("a", std::slice::from_ref(&other), Sight::OnScreen), "a formula is no diagram");
    }

    #[test]
    fn pixels_nobody_looks_at_are_given_back_and_their_place_is_kept() {
        let mut shelf = DrawingShelf::new("test 1");
        let all: Vec<_> = (0..4).map(|number| formula(&number.to_string())).collect();
        for (number, drawing) in all.iter().enumerate() {
            shelf.see(&format!("{number}"), std::slice::from_ref(drawing), Sight::OnScreen);
            shelf.take_next();
            finish(&mut shelf, drawing, drawn(MAX_IDLE_BYTES / 2));
        }
        let has_pixels = |shelf: &DrawingShelf| {
            let of = |drawing| matches!(shelf.find(drawing), DrawingState::Drawn(Drawn { picture: Some(_), .. }));
            all.iter().map(of).collect::<Vec<_>>()
        };
        assert_eq!(has_pixels(&shelf), [true; 4], "all of them are seen");
        for (number, drawing) in all.iter().enumerate().take(3) {
            shelf.see(&format!("{number}"), std::slice::from_ref(drawing), Sight::Away);
        }
        assert_eq!(has_pixels(&shelf), [false, true, true, true], "the one that was seen the longest ago");
        let DrawingState::Drawn(Drawn { width, height, picture: None, .. }) = shelf.find(&all[0]) else {
            panic!("{:?}", shelf.find(&all[0]));
        };
        assert_eq!([width, height], [9.0, 8.0]);
        assert!(shelf.news("0") > shelf.news("3"), "who still shows it hears that it is gone");
        assert!(shelf.see("0", std::slice::from_ref(&all[0]), Sight::Near));
        assert_eq!(next(&mut shelf), Some(String::from("0")));
    }
}
