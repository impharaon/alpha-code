//! What a window waits for of the extensions: each press that is not answered yet, and the place on the page that says
//! so. A press is answered once, whatever the window was asked since.

use std::collections::BTreeMap;

use codepuppy_contracts::entities::PackageId;

use crate::key::PackageKey;
use crate::sources::desk::{Asked, SourceDesk};
use crate::sources::newer::Here;

/// What a press waits for, as far as the page shows it at its place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Awaited {
    /// What the catalog has now.
    Catalog,
    /// This package.
    Package(PackageId),
    /// The connector the window typed.
    OwnConnector,
    /// What the window typed for the settings of this package, which the page has no place for either.
    Settings(PackageKey),
    /// What the window asked of a source outside the catalog, which [`Presses::sources`] has a place for.
    Source(Asked),
    /// The user, which the sign-in over the page says.
    SignIn,
    /// Something the page has no place for: it says as a whole that this is on its way.
    Other,
}

impl Awaited {
    /// Whether what the user sends after the press goes to an engine that has what comes of it. So it is with what they
    /// typed, which waits for nobody but the key store of the system. A message is not held up for what waits for a
    /// download, a service or a sign-in: that has minutes.
    pub const fn is_before_what_is_sent(&self) -> bool {
        matches!(self, Self::OwnConnector | Self::Settings(_))
    }
}

/// The presses of a window that are not answered yet, by their number, with what it adds from outside the catalog.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Presses {
    waits: BTreeMap<u64, Awaited>,
    pub sources: SourceDesk,
}

impl Presses {
    /// The press `number` waits for `awaited` from now on. One for the settings of a package takes the place of that
    /// before, which is what the user wanted of them no longer.
    pub fn begin(&mut self, number: u64, awaited: Awaited) {
        if matches!(awaited, Awaited::Settings(_)) {
            self.waits.retain(|_, held| *held != awaited);
        }
        self.waits.insert(number, awaited);
    }

    /// The press `number` is answered. What it waited for, unless it was answered before; a source is not waited for any
    /// more either, whatever was to come of it, and nor does a check wait for the catalog.
    pub fn answer(&mut self, number: u64) -> Option<Awaited> {
        let awaited = self.waits.remove(&number)?;
        match awaited {
            Awaited::Source(asked) => self.sources.give_up(asked),
            Awaited::Catalog => self.sources.catalog_asked(),
            Awaited::Package(_) | Awaited::OwnConnector | Awaited::Settings(_) | Awaited::SignIn | Awaited::Other => {}
        }
        Some(awaited)
    }

    /// The press `number` came to nothing. If it asked the catalog: whether the page says so for that alone. What a check
    /// came to that asks others as well is said for all of them together.
    pub fn catalog_failed(&self, number: u64) -> Option<bool> {
        (self.of(number) == Some(&Awaited::Catalog)).then(|| !self.sources.checks_others())
    }

    /// What the press `number` waits for.
    pub fn of(&self, number: u64) -> Option<&Awaited> {
        self.waits.get(&number)
    }

    fn any(&self, is_it: impl Fn(&Awaited) -> bool) -> bool {
        self.waits.values().any(is_it)
    }

    /// Whether the page as a whole says that something is on its way.
    pub fn works_on_page(&self) -> bool {
        self.sources.works_on_page() || self.any(|awaited| matches!(awaited, Awaited::Settings(_) | Awaited::Other))
    }

    /// Whether the catalog is being asked what it has now.
    pub fn asks_catalog(&self) -> bool {
        self.any(|awaited| *awaited == Awaited::Catalog)
    }

    /// Whether the connector that was typed is being added.
    pub fn adds_own(&self) -> bool {
        self.any(|awaited| *awaited == Awaited::OwnConnector)
    }

    /// Whether an install of the package `id` is on its way.
    pub fn installs(&self, id: &str) -> bool {
        self.any(|awaited| matches!(awaited, Awaited::Package(package) if package.as_str() == id))
    }

    /// Whether the installed package `key` is brought up to date or waits for that, or an install of it is on its way.
    pub fn is_busy_with(&self, key: &PackageKey) -> bool {
        self.installs(key.id.as_str()) || self.sources.updates(key)
    }

    /// The next package to bring up to date of all the user wants to be, beside what is `here`. It has its turn once nothing
    /// else of the window is on its way and the user `is_asked` nothing: each may ask them something, and shows it at the
    /// same place.
    pub fn next_update<'a>(&mut self, is_asked: bool, here: impl Iterator<Item = Here<'a>>) -> Option<PackageKey> {
        let is_busy = is_asked || !self.waits.is_empty();
        self.sources.next_update(is_busy, here)
    }

    /// The window waits for what it was asked before as well. What it was looking for and adding is there again where the
    /// page `is_the_same`, unless it looks for or adds something else by now.
    pub fn take_back(&mut self, left: Self, is_the_same: bool) {
        self.waits.extend(left.waits);
        if is_the_same && self.sources == SourceDesk::default() {
            self.sources = left.sources.come_back();
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::entities::InstallScope;
    use codepuppy_contracts::primitives::Sha256Digest;
    use serde_json::json;

    use super::*;
    use crate::facts::PackageFacts;

    fn package(id: &str) -> Awaited {
        Awaited::Package(PackageId::new(id).unwrap())
    }

    fn key(id: &str) -> PackageKey {
        PackageKey { id: PackageId::new(id).unwrap(), scope: InstallScope::Global }
    }

    /// What of the page says that something is on its way: the page itself, the catalog, the form, and `package:one`.
    fn says(presses: &Presses) -> [bool; 4] {
        [presses.works_on_page(), presses.asks_catalog(), presses.adds_own(), presses.installs("package:one")]
    }

    #[test]
    fn each_press_is_shown_where_it_was_made_until_it_is_answered() {
        for (awaited, shown) in [
            (Awaited::Other, [true, false, false, false]),
            (Awaited::Catalog, [false, true, false, false]),
            (Awaited::OwnConnector, [false, false, true, false]),
            (Awaited::Settings(key("package:one")), [true, false, false, false]),
            (Awaited::SignIn, [false; 4]),
            (package("package:one"), [false, false, false, true]),
            (package("package:two"), [false; 4]),
        ] {
            let mut presses = Presses::default();
            presses.begin(7, awaited.clone());
            assert_eq!((says(&presses), presses.of(7)), (shown, Some(&awaited)));
            assert_eq!([presses.answer(7), presses.answer(7)], [Some(awaited), None], "answered once");
            assert_eq!((says(&presses), presses.of(7)), ([false; 4], None));
        }
    }

    #[test]
    fn a_press_goes_on_while_another_of_its_kind_is_answered() {
        let mut presses = Presses::default();
        presses.begin(1, package("package:one"));
        presses.begin(2, package("package:one"));
        presses.answer(2);
        assert!(presses.installs("package:one"), "the first still waits");
        presses.answer(1);
        assert!(!presses.installs("package:one"));
    }

    /// What the user saves of the settings of a package once more is what they want of them, whatever is still on its way.
    #[test]
    fn a_save_takes_the_place_of_the_one_before_it_of_the_same_settings_alone() {
        let settings = |id: &str| Awaited::Settings(key(id));
        let mut presses = Presses::default();
        presses.begin(1, settings("package:one"));
        presses.begin(2, settings("package:two"));
        presses.begin(3, settings("package:one"));
        let waits = [1, 2, 3].map(|number| presses.of(number).cloned());
        assert_eq!(waits, [None, Some(settings("package:two")), Some(settings("package:one"))]);
    }

    #[test]
    fn a_source_is_waited_for_where_it_was_asked_until_its_press_is_answered() {
        let mut presses = Presses::default();
        presses.sources.open();
        presses.sources.typed("me/kit");
        let (asked, _) = presses.sources.ask_for_address().unwrap();
        presses.begin(1, Awaited::Source(asked));
        assert_eq!(says(&presses), [false; 4], "the dialog says it");
        let (folder, _) = presses.sources.ask_for_folder(String::from("/kit"));
        presses.begin(2, Awaited::Source(folder));
        assert_eq!(says(&presses), [true, false, false, false], "no dialog is there for a folder");
        // It is lost on its way, and the page does not wait for it for ever.
        assert_eq!(presses.answer(2), Some(Awaited::Source(folder)));
        assert_eq!(says(&presses), [false; 4]);
        presses.answer(1);
        assert!(presses.sources.ask_for_address().is_some(), "the address can be asked for again");
    }

    #[test]
    fn what_kept_the_catalog_from_answering_is_said_by_itself_unless_a_check_asks_others_too() {
        let (key, manifest) = (key("package:one"), Sha256Digest::hash_bytes(b""));
        let folder = json!({ "materialization": "copy", "source": { "kind": "folder", "locator": "/kit" } });
        for (definition, is_from_catalog) in [(json!({}), true), (folder, false)] {
            let facts = PackageFacts::of(&definition);
            let (key, manifest, facts) = (&key, &manifest, &facts);
            let one = Here { key, manifest, facts, is_from_catalog, offered: None, is_withdrawn: false };
            let mut presses = Presses::default();
            presses.begin(1, Awaited::Other);
            let (asks_catalog, others) = presses.sources.check([one].into_iter(), None, None).unwrap();
            assert_eq!((asks_catalog, others.is_empty()), (true, is_from_catalog));
            presses.begin(2, Awaited::Catalog);
            assert_eq!([presses.catalog_failed(1), presses.catalog_failed(2)], [None, Some(is_from_catalog)]);
            // The check goes on where there is somebody left to answer it.
            presses.answer(2);
            assert_eq!((presses.sources.is_checking(), presses.sources.checked()), (!is_from_catalog, None));
        }
    }

    #[test]
    fn what_is_to_be_brought_up_to_date_has_its_turn_once_nothing_else_is_on_its_way() {
        let [one, two] = ["package:one", "package:two"].map(key);
        let busy = |presses: &Presses| [&one, &two].map(|key| presses.is_busy_with(key));
        let (manifest, facts) = (Sha256Digest::hash_bytes(b""), PackageFacts::of(&json!({})));
        let is = |key| Here {
            key,
            manifest: &manifest,
            facts: &facts,
            is_from_catalog: true,
            offered: Some("2.0.0"),
            is_withdrawn: false,
        };
        let here = || [&one, &two].map(is).into_iter();
        let mut presses = Presses::default();
        presses.sources.update_all([one.clone(), two.clone()], here());
        assert_eq!(
            (busy(&presses), presses.next_update(true, here())),
            ([true; 2], None),
            "the user is asked something"
        );
        assert_eq!(presses.next_update(false, here()).as_ref(), Some(&one));
        presses.begin(1, package("package:one"));
        assert_eq!((busy(&presses), presses.next_update(false, here())), ([true; 2], None), "the first is on its way");
        presses.answer(1);
        assert_eq!((busy(&presses), presses.next_update(false, here()).as_ref()), ([false, true], Some(&two)));
        assert_eq!((busy(&presses), presses.next_update(false, here())), ([false; 2], None));
    }

    #[test]
    fn what_a_window_was_asked_before_comes_back_beside_what_it_was_asked_since() {
        let left = || {
            let mut left = Presses::default();
            left.begin(1, Awaited::Catalog);
            left.sources.open();
            left.sources.typed("me/kit");
            left
        };
        let mut now = Presses::default();
        now.begin(2, Awaited::Other);
        now.take_back(left(), true);
        assert_eq!((says(&now), now.sources.address()), ([true, true, false, false], "me/kit"));
        now.answer(1);
        assert_eq!(says(&now), [true, false, false, false]);
        // The user has begun something else by now.
        let mut now = Presses::default();
        now.sources.open();
        now.sources.typed("me/other");
        now.take_back(left(), true);
        assert_eq!(now.sources.address(), "me/other");
        // They went to another page by now, where nothing of it is shown.
        let mut now = Presses::default();
        now.take_back(left(), false);
        assert_eq!((says(&now), now.sources.is_open()), ([false, true, false, false], false));
    }
}
