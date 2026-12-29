//! Adding from a source, as the page has it: the address that is typed, the list a marketplace has, what was looked for
//! and found, what is newer than what is installed, what is on its way and what kept it from coming.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use codepuppy_contracts::entities::{PackageId, ProjectId};
use codepuppy_contracts::primitives::{Sha256Digest, UtcTimestamp};

use super::newer::{self, Checked, Here, Unseen, Updates};
use super::search::{self, Hit, Outside, Query, Refer, Search};
use super::{Found, Market, Offer, Plugin, SourcePorts, SourceRefusal};
use crate::conversion::local::ConvertedLocal;
use crate::facts::PackageFacts;
use crate::key::PackageKey;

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

/// One of those that were found.
#[derive(Clone, Copy, Debug)]
pub struct Look<'a> {
    pub hit: &'a Hit,
    pub is_busy: bool,
    /// Why nothing came of it the last time.
    pub refusal: Option<&'a SourceRefusal>,
}

/// Everything that was found, but for what is here already.
#[derive(Debug)]
pub struct Looks<'a> {
    pub hits: Vec<Look<'a>>,
    /// What is, by its place among what is installed and among what the catalogue has beyond that.
    pub installed: BTreeSet<usize>,
    pub offered: BTreeSet<usize>,
}

/// What came of something that was asked of a source.
#[derive(Debug)]
pub enum Came {
    /// It is asked for like any other package from here on.
    Plugin(Box<Plugin>),
    /// The page or its dialog shows it at its place.
    Shown,
    /// Nothing came of it, and its place is gone.
    Refused(SourceRefusal),
    /// The user called it off in the meantime.
    Late,
}

/// What the user wants of a source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Wanted {
    Address(String),
    Folder(String),
    /// The plugin `name` that another tool keeps in `folder`, as the package `id`.
    Kept {
        folder: String,
        id: String,
        name: String,
    },
    /// The one at this place of the list of a marketplace.
    Listed(Arc<Market>, usize),
    Hit(Arc<Hit>),
    /// This one, which was fetched before.
    Made(Arc<ConvertedLocal>),
}

impl Wanted {
    /// Fetches it, which may take minutes.
    pub fn fetch(&self, ports: &dyn SourcePorts) -> Result<Found, SourceRefusal> {
        match self {
            Self::Address(address) => Found::at_address(address, ports),
            Self::Folder(folder) => Found::in_folder(folder, ports),
            Self::Kept { folder, id, name } => Found::kept_in(folder, id, name, ports),
            Self::Listed(market, at) => market.take(*at, ports),
            Self::Hit(hit) => hit.take(ports),
            Self::Made(made) => Ok(Found::plugin(made.as_ref().clone(), ports)),
        }
    }
}

/// What a window wants to know of the sources. Each is asked beside the others.
#[derive(Clone, Debug)]
pub enum Inquiry {
    /// What they have for some words.
    Search(Query),
    /// What one has now of what is installed from it.
    Check(newer::Ask),
}

/// What came of it.
#[derive(Debug)]
pub enum Reply {
    Search(search::Answered),
    Check(newer::Answered),
}

impl Inquiry {
    /// Asks, which may take minutes.
    pub fn answer(self, ports: &dyn SourcePorts) -> Reply {
        match self {
            Self::Search(query) => Reply::Search(query.answer(ports)),
            Self::Check(ask) => Reply::Check(ask.answer(ports)),
        }
    }

    /// Nobody could ask, or came to say what was answered.
    pub fn lost(self) -> Reply {
        match self {
            Self::Search(query) => Reply::Search(query.lost()),
            Self::Check(ask) => Reply::Check(ask.lost()),
        }
    }
}

/// Tells an answer that is waited for from one that is not.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Asked(u64);

/// Where the answer to something shows.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Place {
    /// On the page itself: a folder the system's window named, or one of a list that was closed since.
    Page,
    Address,
    /// At this one of the list.
    Row(usize),
    /// At this one of those that were found.
    Hit(String),
    /// At this package, which is brought up to date.
    Update(PackageKey),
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
    search: Search,
    /// Why nothing came of one of those that were found, by its id.
    refused: BTreeMap<String, SourceRefusal>,
    updates: Updates,
    /// What is on its way, and where its answer shows.
    waits: BTreeMap<Asked, Place>,
    asked: u64,
}

impl SourceDesk {
    pub fn shown(&self) -> Shown<'_> {
        match &self.dialog {
            Dialog::None => Shown::Nothing,
            Dialog::Address { typed, refusal } => {
                Shown::Address { typed, is_busy: self.waits_at(&Place::Address), refusal: refusal.as_ref() }
            }
            Dialog::Market { offers, refused, .. } => {
                let row =
                    |(at, offer)| Row { offer, is_busy: self.waits_at(&Place::Row(at)), refusal: refused.get(&at) };
                Shown::Market(offers.iter().enumerate().map(row).collect())
            }
        }
    }

    pub const fn is_open(&self) -> bool {
        !matches!(self.dialog, Dialog::None)
    }

    /// Whether something is on its way that shows nowhere else.
    pub fn works_on_page(&self) -> bool {
        self.waits.values().any(|place| match place {
            Place::Page => true,
            Place::Hit(id) => self.search.hit(id).is_none(),
            Place::Address | Place::Row(_) | Place::Update(_) => false,
        })
    }

    /// What the user looks for, and what has come of it.
    pub const fn search(&self) -> &Search {
        &self.search
    }

    /// Everything that was found, as it stands on the page beside what is `installed` and what the catalogue has `offered`
    /// beyond that. What two sources have is there once.
    pub fn looks(
        &self,
        installed: &[(&PackageId, &PackageFacts)],
        offered: &[(&PackageId, &PackageFacts)],
    ) -> Looks<'_> {
        let by_id = |known: &[(&PackageId, &PackageFacts)]| -> BTreeMap<PackageId, usize> {
            known.iter().enumerate().map(|(at, (id, _))| ((*id).clone(), at)).collect()
        };
        let (own, listed) = (by_id(installed), by_id(offered));
        // There are thousands of them, and only some say what is in them.
        let among = |hit: &Hit, ids: &BTreeMap<PackageId, usize>, known: &[(&PackageId, &PackageFacts)]| {
            let is_it = |(id, facts): &(&PackageId, &PackageFacts)| hit.is_of(id, facts);
            let same = || hit.facts.as_ref().and_then(|_| known.iter().position(is_it));
            ids.get(&hit.found.package).copied().or_else(same)
        };
        let mut looks = Looks { hits: Vec::new(), installed: BTreeSet::new(), offered: BTreeSet::new() };
        let mut before = BTreeSet::new();
        for hit in self.search.hits() {
            let id = &hit.found.id;
            if let Some(at) = among(hit, &own, installed) {
                looks.installed.insert(at);
            } else if let Some(at) = among(hit, &listed, offered) {
                looks.offered.insert(at);
            } else if before.insert(&hit.found.package) {
                let is_busy = self.waits.values().any(|place| matches!(place, Place::Hit(own) if own == id));
                looks.hits.push(Look { hit, is_busy, refusal: self.refused.get(id) });
            }
        }
        looks
    }

    /// The user typed what they look for: what there is to ask, unless the words are the same.
    #[must_use = "nothing is looked for before somebody asks"]
    pub fn search_for(&mut self, typed: &str) -> Option<Inquiry> {
        let query = self.search.turn_to(typed);
        if query.is_some() || self.search.words().is_empty() {
            self.refused.clear();
        }
        query.map(Inquiry::Search)
    }

    /// The user looks for nothing any more.
    pub fn stop_search(&mut self) {
        (self.search, self.refused) = (Search::default(), BTreeMap::new());
    }

    /// What came of an inquiry by `at`. Returns what there is to ask next.
    #[must_use = "the rest is not asked before somebody does"]
    pub fn heard(&mut self, reply: Reply, at: UtcTimestamp, refer: &Refer<'_>) -> Vec<Inquiry> {
        match reply {
            Reply::Search(answered) => {
                self.search.take_in(answered, at, refer).into_iter().map(Inquiry::Search).collect()
            }
            Reply::Check(answered) => self.updates.answered(answered).into_iter().map(Inquiry::Check).collect(),
        }
    }

    /// The user wants what did not come to be asked for once more.
    #[must_use = "nothing is looked for before somebody asks"]
    pub fn search_again(&mut self) -> Vec<Inquiry> {
        self.search.again().into_iter().map(Inquiry::Search).collect()
    }

    /// The user wants to know what is newer than what is `here` and counts in `project`, or than `only` that one. Returns
    /// whether the catalogue is asked, and what else there is to ask; `None` while a check is on its way.
    #[must_use = "nothing is checked before somebody asks"]
    pub fn check<'a>(
        &mut self,
        here: impl Iterator<Item = Here<'a>>,
        project: Option<&ProjectId>,
        only: Option<&PackageKey>,
    ) -> Option<(bool, Vec<Inquiry>)> {
        let (number, here) = (self.number(), here.filter(|one| one.key.counts_with(project)));
        let (asks_catalog, asks) = self.updates.begin(number, here, only)?;
        Some((asks_catalog, asks.into_iter().map(Inquiry::Check).collect()))
    }

    /// The catalogue answered whoever checks, and this is how what is `here` stands since.
    pub fn catalog_answered<'a>(&mut self, here: impl Iterator<Item = Here<'a>>) {
        self.updates.catalog_answered(here);
    }

    /// Whoever asked the catalogue is done. If it gave no answer that holds, what is from there was not reached.
    pub fn catalog_asked(&mut self) {
        self.updates.catalog_asked();
    }

    /// Whether a check asks somebody beside the catalogue. What it came to is said for all together then.
    pub fn checks_others(&self) -> bool {
        self.updates.asks_others()
    }

    /// What a check came to once everybody has answered. It is said once.
    pub fn checked(&mut self) -> Option<Checked> {
        self.updates.over()
    }

    pub const fn is_checking(&self) -> bool {
        self.updates.is_checking()
    }

    /// Whether the package `key` alone is looked for.
    pub fn checks(&self, key: &PackageKey) -> bool {
        self.updates.checks(key)
    }

    /// What there is that is newer than the definition `manifest` of the package `key`, from where that came from.
    pub fn newer(&self, key: &PackageKey, manifest: &Sha256Digest) -> Option<&str> {
        self.updates.version(key, manifest)
    }

    /// Whether the package `key` is being brought up to date, or waits for its turn.
    pub fn updates(&self, key: &PackageKey) -> bool {
        self.updates.is_due(key) || self.waits.values().any(|place| matches!(place, Place::Update(own) if own == key))
    }

    /// Asks for what is newer than the package `key`, once; or [`Self::asks`] the user first.
    pub fn update(&mut self, key: &PackageKey) -> Option<(Asked, Wanted)> {
        let place = Place::Update(key.clone());
        let wanted = if self.waits_at(&place) { None } else { self.updates.wanted(key) }?;
        Some((self.ask(place), wanted))
    }

    /// What has to run to bring a package up to date and did not find the one that is installed. The user is asked about
    /// it before anything else.
    pub fn asks(&self) -> Option<(&PackageKey, &Unseen)> {
        self.updates.asks()
    }

    /// Whether they were asked about the package `key`, and agreed: [`Self::update`] goes on with what they were shown.
    pub fn agree(&mut self, key: &PackageKey) -> bool {
        self.updates.agree(key)
    }

    /// Whether they were asked anything, and did not agree. It is as it was before.
    pub fn decline(&mut self) -> bool {
        self.updates.decline()
    }

    /// The user wants all of `keys` up to date, as they stand `here`.
    pub fn update_all<'a>(&mut self, keys: impl IntoIterator<Item = PackageKey>, here: impl Iterator<Item = Here<'a>>) {
        self.updates.want(keys, here);
    }

    /// The next of them that stands `here` as it did then. One comes after the other, for each may have something to ask of
    /// the user: none while the window `is_busy` with anything.
    pub fn next_update<'a>(&mut self, is_busy: bool, here: impl Iterator<Item = Here<'a>>) -> Option<PackageKey> {
        if is_busy || self.asks().is_some() { None } else { self.updates.next(here) }
    }

    /// Somebody else is signed in: what the one before wanted up to date and has not begun does not begin any more.
    pub fn call_off_updates(&mut self) {
        self.updates.call_off();
    }

    /// The user wants to know why the source at `place` of [`Outside::ALL`] did not answer, or no longer.
    pub fn diagnose(&mut self, place: usize) {
        Outside::ALL.get(place).into_iter().for_each(|from| self.search.turn(*from));
    }

    /// The user took along what is said of it.
    pub fn copied(&mut self, place: usize) {
        Outside::ALL.get(place).into_iter().for_each(|from| self.search.copied(*from));
    }

    /// Asks for the one `id` of those that were found, once.
    pub fn take_hit(&mut self, id: &str) -> Option<(Asked, Wanted)> {
        let (hit, place) = (Arc::clone(self.search.hit(id)?), Place::Hit(id.to_owned()));
        if self.waits_at(&place) {
            return None;
        }
        self.refused.remove(id);
        Some((self.ask(place), Wanted::Hit(hit)))
    }

    /// It is on the page again after it was not. What was on its way came to nothing in the meantime.
    pub fn come_back(self) -> Self {
        let search = if self.search.is_asking() { Search::default() } else { self.search };
        Self { search, updates: self.updates.come_back(), waits: BTreeMap::new(), ..self }
    }

    /// The address as it is typed so far.
    pub fn address(&self) -> &str {
        if let Dialog::Address { typed, .. } = &self.dialog { typed } else { "" }
    }

    fn waits_at(&self, place: &Place) -> bool {
        self.waits.values().any(|held| held == place)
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
        let rows = self.waits.values_mut().filter(|place| matches!(place, Place::Row(_)));
        rows.for_each(|place| *place = Place::Page);
    }

    /// The user typed an address. It stays as it is while it is being read.
    pub fn typed(&mut self, text: &str) {
        if self.waits_at(&Place::Address) {
            return;
        }
        if let Dialog::Address { typed, refusal } = &mut self.dialog
            && typed != text
        {
            text.clone_into(typed);
            *refusal = None;
        }
    }

    const fn number(&mut self) -> Asked {
        self.asked += 1;
        Asked(self.asked)
    }

    fn ask(&mut self, place: Place) -> Asked {
        let asked = self.number();
        self.waits.insert(asked, place);
        asked
    }

    /// Asks for what is at the address, once: with the address to read, unless none is typed or it is asked for already.
    pub fn ask_for_address(&mut self) -> Option<(Asked, Wanted)> {
        let is_busy = self.waits_at(&Place::Address);
        let Dialog::Address { typed, refusal } = &mut self.dialog else { return None };
        let address = typed.trim().to_owned();
        if is_busy || address.is_empty() {
            return None;
        }
        *refusal = None;
        Some((self.ask(Place::Address), Wanted::Address(address)))
    }

    /// Asks for what is in `folder`, which the user chose in the window of the system.
    pub fn ask_for_folder(&mut self, folder: String) -> (Asked, Wanted) {
        (self.ask(Place::Page), Wanted::Folder(folder))
    }

    /// Asks for `wanted`, which was chosen somewhere else than on this desk.
    pub fn ask_for(&mut self, wanted: Wanted) -> (Asked, Wanted) {
        (self.ask(Place::Page), wanted)
    }

    /// Asks for the one at `at` of the list, once.
    pub fn take(&mut self, at: usize) -> Option<(Asked, Wanted)> {
        let is_busy = self.waits_at(&Place::Row(at));
        let Dialog::Market { market, offers, refused } = &mut self.dialog else { return None };
        if is_busy || at >= offers.len() {
            return None;
        }
        refused.remove(&at);
        let wanted = Wanted::Listed(Arc::clone(market), at);
        Some((self.ask(Place::Row(at)), wanted))
    }

    /// What a place turned out to have. A list stays open for the next one.
    pub fn found(&mut self, asked: Asked, found: Result<Found, SourceRefusal>) -> Came {
        let Some(place) = self.waits.remove(&asked) else { return Came::Late };
        match (found, place, &mut self.dialog) {
            (Ok(Found::Plugin(mut plugin)), place, _) => {
                match place {
                    Place::Address => self.dialog = Dialog::None,
                    // It takes the place of the one that is there, whatever that is known as.
                    Place::Update(key) => plugin.made.plugin.definition["id"] = key.id.as_str().into(),
                    Place::Page | Place::Row(_) | Place::Hit(_) => {}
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
            (Err(why), Place::Hit(id), _) if self.search.hit(&id).is_some() => {
                self.refused.insert(id, why);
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
    use super::super::tests::{RELAY, Web};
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
        let (asked, folder) = desk.ask_for_folder("/list".into());
        assert!(desk.works_on_page());
        assert!(matches!(desk.found(asked, folder.fetch(web)), Came::Shown));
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
        assert_eq!((address, desk.address()), (Wanted::Address("me/kit".into()), " me/kit "));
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
        let (asked, folder) = desk.ask_for_folder("/none".into());
        desk.open();
        desk.close();
        assert!(desk.works_on_page());
        assert!(matches!(desk.found(asked, folder.fetch(&web)), Came::Refused(SourceRefusal::Said(_))));
        assert!(!desk.is_open() && !desk.works_on_page());
        // What nobody answers is waited for no longer.
        let (asked, _) = desk.ask_for_folder("/plugin".into());
        desk.give_up(asked);
        assert!(!desk.works_on_page());
        // Nor is what was on its way as the page went and came back, which has what was typed as it was.
        desk.open();
        desk.typed("me/kit");
        let (asked, _) = desk.ask_for_address().unwrap();
        let query = desk.search_for("kit");
        let mut desk = desk.come_back();
        assert_eq!(desk.shown(), Shown::Address { typed: "me/kit", is_busy: false, refusal: None });
        assert!(matches!(desk.found(asked, Found::in_folder("/plugin", &web)), Came::Late));
        assert!(query.is_some() && desk.search().typed().is_empty());
        assert_eq!(desk.clone().come_back(), desk);
    }

    #[test]
    fn what_was_found_goes_with_the_words_and_what_was_pressed_of_it_still_comes() {
        let web = web();
        let list = r#"{"plugins":[{"name":"kit","source":"./kit"},{"name":"kit-two","source":"./two"}]}"#;
        let path = "raw/anthropics/claude-plugins-official/main/.claude-plugin/marketplace.json";
        web.put(&format!("{RELAY}/{path}"), list.as_bytes());
        let at = UtcTimestamp::from_epoch_millis(0);
        let mut desk = SourceDesk::default();
        let mut queries: Vec<Inquiry> = desk.search_for("kit").into_iter().collect();
        assert!(desk.search_for("kit ").is_none(), "the same words");
        while !queries.is_empty() {
            let replies: Vec<Reply> = queries.into_iter().map(|query| query.answer(&web)).collect();
            let mut heard = |reply| desk.heard(reply, at, &|_| String::new());
            queries = replies.into_iter().flat_map(&mut heard).collect();
        }
        let looks = |desk: &SourceDesk| -> Vec<(String, bool, bool)> {
            let looks = desk.looks(&[], &[]).hits.into_iter();
            looks.map(|look| (look.hit.found.name.clone(), look.is_busy, look.refusal.is_some())).collect()
        };
        let is = |name: &str, is_busy: bool, is_refused: bool| (name.to_owned(), is_busy, is_refused);
        assert_eq!(looks(&desk), [is("kit", false, false), is("kit-two", false, false)]);
        // What of it is here already is left to what stands for it.
        let packages: Vec<_> = desk.search().hits().map(|hit| hit.found.package.clone()).collect();
        let (none, facts) = (PackageId::new("mcp:git").unwrap(), PackageFacts::of(&serde_json::json!({})));
        let beside = |installed: &[(&PackageId, &PackageFacts)], offered: &[(&PackageId, &PackageFacts)]| {
            let looks = desk.looks(installed, offered);
            let names: Vec<_> = looks.hits.iter().map(|look| look.hit.found.name.clone()).collect();
            (names, Vec::from_iter(looks.installed), Vec::from_iter(looks.offered))
        };
        let [kit, two] = [0, 1].map(|at| (&packages[at], &facts));
        assert_eq!(beside(&[(&none, &facts), kit], &[]), (vec![String::from("kit-two")], vec![1], vec![]));
        assert_eq!(beside(&[two], &[two, kit]), (vec![], vec![0], vec![1]));

        let id = |name: &str| format!("marketplace:claude:anthropics/claude-plugins-official#{name}");
        let (asked, hit) = desk.take_hit(&id("kit")).unwrap();
        assert!(desk.take_hit(&id("kit")).is_none() && desk.take_hit(&id("none")).is_none());
        let (other, _) = desk.take_hit(&id("kit-two")).unwrap();
        assert_eq!(looks(&desk), [is("kit", true, false), is("kit-two", true, false)]);
        assert!(!desk.works_on_page(), "it says so where it was pressed");
        assert!(matches!(desk.found(asked, hit.fetch(&web)), Came::Shown));
        assert_eq!(looks(&desk), [is("kit", false, true), is("kit-two", true, false)], "nobody had its files");
        // Another press asks again, and other words have nothing to do with what was wrong.
        let (asked, _) = desk.take_hit(&id("kit")).unwrap();
        assert_eq!(looks(&desk)[0], is("kit", true, false));
        desk.stop_search();
        assert_eq!((desk.search(), looks(&desk).len()), (&Search::default(), 0));
        assert!(desk.works_on_page());
        assert!(matches!(desk.found(asked, hit.fetch(&web)), Came::Refused(_)));
        assert!(matches!(desk.found(other, Found::in_folder("/plugin", &web)), Came::Plugin(_)));
        assert!(!desk.works_on_page());
    }

    #[test]
    fn several_of_a_list_are_taken_side_by_side_and_come_when_it_was_closed_too() {
        let web = web();
        let mut desk = at_list(&web);
        assert_eq!(rows(&desk), [row("one", false, None), row("gone", false, None)]);
        assert!(desk.take(2).is_none());
        let (gone, second) = desk.take(1).unwrap();
        let (one, first) = desk.take(0).unwrap();
        assert!(desk.take(0).is_none(), "it is on its way");
        assert_eq!(rows(&desk), [row("one", true, None), row("gone", true, None)]);
        assert!(matches!(desk.found(gone, second.fetch(&web)), Came::Shown));
        assert_eq!(rows(&desk), [row("one", true, None), row("gone", false, Some(SourceRefusal::Changed))]);
        assert!(matches!(desk.found(one, first.fetch(&web)), Came::Plugin(_)));
        assert_eq!(rows(&desk)[0], row("one", false, None));
        // Another press asks again.
        let (gone, _) = desk.take(1).unwrap();
        assert_eq!(rows(&desk)[1], row("gone", true, None));
        let (one, _) = desk.take(0).unwrap();
        desk.close();
        assert!(!desk.is_open() && desk.works_on_page());
        assert!(matches!(desk.found(gone, second.fetch(&web)), Came::Refused(SourceRefusal::Changed)));
        assert!(matches!(desk.found(one, first.fetch(&web)), Came::Plugin(_)));
        assert!(!desk.works_on_page());
    }
}
