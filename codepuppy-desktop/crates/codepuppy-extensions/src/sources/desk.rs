//! Adding from a source, as the page has it: the address that is typed, the list a marketplace has, what is on its way
//! and what kept it from coming.

use std::collections::BTreeMap;
use std::sync::Arc;

use super::{Found, Market, Offer, Plugin, SourceRefusal};

/// What the page shows of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Shown<'a> {
    Nothing,
    /// The address, which the user types.
    Address {
        typed: &'a str,
        is_busy: bool,
        refusal: Option<&'a SourceRefusal>,
    },
    /// What a marketplace has.
    Market(Vec<Row<'a>>),
}

/// One of the list of a marketplace.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row<'a> {
    pub offer: &'a Offer,
    pub is_busy: bool,
    /// Why nothing came of it the last time.
    pub refusal: Option<&'a SourceRefusal>,
}

/// What came of something that was asked of a source.
#[derive(Debug)]
pub enum Came {
    /// It is asked for like any other package from here on.
    Plugin(Box<Plugin>),
    /// The dialog shows it.
    Shown,
    /// Nothing came of it, and no dialog is there to say so.
    Refused(SourceRefusal),
    /// The user called it off in the meantime.
    Late,
}

/// Tells an answer that is waited for from one that is not.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Asked(u64);

/// Where the answer to something shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    /// On the page itself: a folder the system's window named, or one of a list that was closed since.
    Page,
    Address,
    /// At this one of the list.
    Row(usize),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum Dialog {
    #[default]
    None,
    Address {
        typed: String,
        refusal: Option<SourceRefusal>,
    },
    Market {
        market: Arc<Market>,
        offers: Vec<Offer>,
        refused: BTreeMap<usize, SourceRefusal>,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SourceDesk {
    dialog: Dialog,
    /// What is on its way, and where its answer shows.
    waits: BTreeMap<Asked, Place>,
    asked: u64,
}

impl SourceDesk {
    pub fn shown(&self) -> Shown<'_> {
        match &self.dialog {
            Dialog::None => Shown::Nothing,
            Dialog::Address { typed, refusal } => {
                Shown::Address { typed, is_busy: self.waits_at(Place::Address), refusal: refusal.as_ref() }
            }
            Dialog::Market { offers, refused, .. } => {
                let row =
                    |(at, offer)| Row { offer, is_busy: self.waits_at(Place::Row(at)), refusal: refused.get(&at) };
                Shown::Market(offers.iter().enumerate().map(row).collect())
            }
        }
    }

    pub const fn is_open(&self) -> bool {
        !matches!(self.dialog, Dialog::None)
    }

    /// Whether something is on its way that no dialog shows.
    pub fn works_on_page(&self) -> bool {
        self.waits_at(Place::Page)
    }

    /// The address as it is typed so far.
    pub fn address(&self) -> &str {
        if let Dialog::Address { typed, .. } = &self.dialog { typed } else { "" }
    }

    fn waits_at(&self, place: Place) -> bool {
        self.waits.values().any(|held| *held == place)
    }

    /// The user wants to type an address.
    pub fn open(&mut self) {
        self.close();
        self.dialog = Dialog::Address { typed: String::new(), refusal: None };
    }

    /// The user is done with the dialog. An address that is being read comes to nothing; what was chosen of a list, and a
    /// folder, still come.
    pub fn close(&mut self) {
        self.dialog = Dialog::None;
        self.waits.retain(|_, place| *place != Place::Address);
        self.waits.values_mut().for_each(|place| *place = Place::Page);
    }

    /// The user typed an address. It stays as it is while it is being read.
    pub fn typed(&mut self, text: &str) {
        if self.waits_at(Place::Address) {
            return;
        }
        if let Dialog::Address { typed, refusal } = &mut self.dialog
            && typed != text
        {
            text.clone_into(typed);
            *refusal = None;
        }
    }

    fn ask(&mut self, place: Place) -> Asked {
        self.asked += 1;
        let asked = Asked(self.asked);
        self.waits.insert(asked, place);
        asked
    }

    /// Asks for what is at the address, once: with the address to read, unless none is typed or it is asked for already.
    pub fn ask_for_address(&mut self) -> Option<(Asked, String)> {
        let is_busy = self.waits_at(Place::Address);
        let Dialog::Address { typed, refusal } = &mut self.dialog else { return None };
        let address = typed.trim().to_owned();
        if is_busy || address.is_empty() {
            return None;
        }
        *refusal = None;
        Some((self.ask(Place::Address), address))
    }

    /// The user chose a folder in the window of the system.
    pub fn ask_for_folder(&mut self) -> Asked {
        self.ask(Place::Page)
    }

    /// Asks for the one at `at` of the list, once.
    pub fn take(&mut self, at: usize) -> Option<(Asked, Arc<Market>)> {
        let is_busy = self.waits_at(Place::Row(at));
        let Dialog::Market { market, offers, refused } = &mut self.dialog else { return None };
        if is_busy || at >= offers.len() {
            return None;
        }
        refused.remove(&at);
        let market = Arc::clone(market);
        Some((self.ask(Place::Row(at)), market))
    }

    /// What a place turned out to have. A list stays open for the next one.
    pub fn found(&mut self, asked: Asked, found: Result<Found, SourceRefusal>) -> Came {
        let Some(place) = self.waits.remove(&asked) else { return Came::Late };
        match (found, place, &mut self.dialog) {
            (Ok(Found::Plugin(plugin)), ..) => {
                if place == Place::Address {
                    self.dialog = Dialog::None;
                }
                Came::Plugin(plugin)
            }
            (Ok(Found::Market(market)), ..) => {
                self.close();
                let offers = market.offers();
                self.dialog = Dialog::Market { market: Arc::from(market), offers, refused: BTreeMap::new() };
                Came::Shown
            }
            (Err(why), Place::Address, Dialog::Address { refusal, .. }) => {
                *refusal = Some(why);
                Came::Shown
            }
            (Err(why), Place::Row(at), Dialog::Market { refused, .. }) => {
                refused.insert(at, why);
                Came::Shown
            }
            (Err(why), ..) => Came::Refused(why),
        }
    }

    /// Nobody answers what was `asked` any more.
    pub fn give_up(&mut self, asked: Asked) {
        self.waits.remove(&asked);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::super::FetchFault;
    use super::super::tests::Web;
    use super::*;

    const LIST: &str = r#"{"plugins":[{"name":"one","source":"./one"},{"name":"gone","source":"./gone"}]}"#;

    fn web() -> Web {
        let web = Web::default();
        web.folder(
            "/list",
            &[(".claude-plugin/marketplace.json", LIST), ("one/skills/a/SKILL.md", "---\nname: a\n---\n")],
        );
        web.folder("/plugin", &[("SKILL.md", "---\nname: a\n---\n")]);
        web
    }

    /// The page after the user chose the folder of a list.
    fn at_list(web: &Web) -> SourceDesk {
        let mut desk = SourceDesk::default();
        let asked = desk.ask_for_folder();
        assert!(desk.works_on_page());
        assert!(matches!(desk.found(asked, Found::in_folder("/list", web)), Came::Shown));
        assert!(!desk.works_on_page());
        desk
    }

    /// The names of the list, which of them are on their way and what kept others from coming.
    fn rows(desk: &SourceDesk) -> Vec<(String, bool, Option<SourceRefusal>)> {
        let Shown::Market(rows) = desk.shown() else { panic!("{:?}", desk.shown()) };
        rows.into_iter().map(|row| (row.offer.name.clone(), row.is_busy, row.refusal.cloned())).collect()
    }

    fn row(name: &str, is_busy: bool, refusal: Option<SourceRefusal>) -> (String, bool, Option<SourceRefusal>) {
        (name.to_owned(), is_busy, refusal)
    }

    #[test]
    fn an_address_is_asked_for_once_and_what_kept_it_from_coming_stands_beside_it() {
        let mut desk = SourceDesk::default();
        assert_eq!(desk.shown(), Shown::Nothing);
        assert_eq!(desk.ask_for_address(), None);
        desk.open();
        assert_eq!(desk.shown(), Shown::Address { typed: "", is_busy: false, refusal: None });
        desk.typed("  ");
        assert_eq!(desk.ask_for_address(), None, "nothing is typed");
        desk.typed(" me/kit ");
        let (asked, address) = desk.ask_for_address().unwrap();
        assert_eq!((address.as_str(), desk.address()), ("me/kit", " me/kit "));
        assert_eq!(desk.shown(), Shown::Address { typed: " me/kit ", is_busy: true, refusal: None });
        assert_eq!(desk.ask_for_address(), None, "it is on its way");
        desk.typed("else");
        assert_eq!(desk.shown(), Shown::Address { typed: " me/kit ", is_busy: true, refusal: None });
        let refusal = SourceRefusal::Fetch(FetchFault::Http(404));
        assert!(matches!(desk.found(asked, Err(refusal.clone())), Came::Shown));
        assert_eq!(desk.shown(), Shown::Address { typed: " me/kit ", is_busy: false, refusal: Some(&refusal) });
        // It goes when the address is changed, and another press asks again.
        desk.typed("me/kit2");
        assert_eq!(desk.shown(), Shown::Address { typed: "me/kit2", is_busy: false, refusal: None });
        let (asked, _) = desk.ask_for_address().unwrap();
        assert!(matches!(desk.found(asked, Found::in_folder("/plugin", &web())), Came::Plugin(_)));
        assert!(!desk.is_open(), "the card asks from here on");
    }

    #[test]
    fn an_address_that_was_called_off_comes_to_nothing_and_a_folder_that_was_chosen_still_comes() {
        let web = web();
        let mut desk = SourceDesk::default();
        desk.open();
        desk.typed("me/kit");
        let (asked, _) = desk.ask_for_address().unwrap();
        desk.close();
        assert!(matches!(desk.found(asked, Found::in_folder("/list", &web)), Came::Late));
        assert_eq!(desk.shown(), Shown::Nothing);
        // Also when the same is open again and waits for something else.
        desk.open();
        desk.typed("me/other");
        let (later, _) = desk.ask_for_address().unwrap();
        assert!(matches!(desk.found(asked, Found::in_folder("/plugin", &web)), Came::Late));
        assert!(matches!(desk.found(later, Found::in_folder("/plugin", &web)), Came::Plugin(_)));
        // A folder that has nothing is said on the page: there is no dialog for it.
        let folder = desk.ask_for_folder();
        desk.open();
        desk.close();
        assert!(desk.works_on_page());
        assert!(matches!(desk.found(folder, Found::in_folder("/none", &web)), Came::Refused(SourceRefusal::Said(_))));
        assert!(!desk.is_open() && !desk.works_on_page());
        // What nobody answers is waited for no longer.
        let folder = desk.ask_for_folder();
        desk.give_up(folder);
        assert!(!desk.works_on_page());
    }

    #[test]
    fn several_of_a_list_are_taken_side_by_side_and_come_when_it_was_closed_too() {
        let web = web();
        let mut desk = at_list(&web);
        assert_eq!(rows(&desk), [row("one", false, None), row("gone", false, None)]);
        assert!(desk.take(2).is_none());
        let (gone, market) = desk.take(1).unwrap();
        let (one, _) = desk.take(0).unwrap();
        assert!(desk.take(0).is_none(), "it is on its way");
        assert_eq!(rows(&desk), [row("one", true, None), row("gone", true, None)]);
        assert!(matches!(desk.found(gone, market.take(1, &web)), Came::Shown));
        assert_eq!(rows(&desk), [row("one", true, None), row("gone", false, Some(SourceRefusal::Changed))]);
        assert!(matches!(desk.found(one, market.take(0, &web)), Came::Plugin(_)));
        assert_eq!(rows(&desk)[0], row("one", false, None));
        // Another press asks again.
        let (gone, _) = desk.take(1).unwrap();
        assert_eq!(rows(&desk)[1], row("gone", true, None));
        let (one, _) = desk.take(0).unwrap();
        desk.close();
        assert!(!desk.is_open() && desk.works_on_page());
        assert!(matches!(desk.found(gone, market.take(1, &web)), Came::Refused(SourceRefusal::Changed)));
        assert!(matches!(desk.found(one, market.take(0, &web)), Came::Plugin(_)));
        assert!(!desk.works_on_page());
    }
}
