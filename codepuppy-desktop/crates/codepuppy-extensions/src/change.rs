//! What a change of the installed packages asks of the engines that run (writer `packages-ledger`).
//!
//! This only says what changed and whether it is code: whoever runs the engines decides whether one loads its
//! configuration again or another takes its place. The connectors that went on or off are told apart from that, as an
//! engine follows them while it runs.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use codepuppy_contracts::entities::{CanonicalDirectory, EngineGeneration};
use codepuppy_contracts::primitives::Sha256Digest;

use crate::admission::LedgerEntryKind;
use crate::key::PackageKey;
use crate::standing::Works;

/// An installed package as far as an engine that runs has it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub key: PackageKey,
    pub content: Sha256Digest,
    /// Everything the engine reads of it.
    pub reads: Sha256Digest,
    /// Its parts that are on, by their kind.
    pub parts: BTreeSet<(LedgerEntryKind, String)>,
    /// The code an engine that starts now runs of it, by the part it is of.
    pub code: BTreeMap<String, Sha256Digest>,
    /// Whether it [may run](crate::standing::allowed).
    pub is_allowed: bool,
}

/// The parts of `kind` that are on of a package, if it is there.
fn parts(row: Option<&Row>, kind: LedgerEntryKind) -> BTreeSet<&str> {
    let parts = row.into_iter().flat_map(|row| &row.parts);
    parts.filter(|(own, _)| *own == kind).map(|(_, part)| part.as_str()).collect()
}

/// What the engines that run take up only by loading their configuration again.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Asks {
    /// The packages that count for them as they were until they did.
    pub packages: HashSet<PackageKey>,
    /// It is the code of one of them, which an engine takes only as it starts.
    pub is_code: bool,
}

fn find<'a>(rows: &'a [Row], key: &PackageKey) -> Option<&'a Row> {
    rows.iter().find(|row| row.key == *key)
}

/// Whether a package that was `was` and is `now` has an engine that runs load its configuration again: for another
/// content of a skill it has and for whatever a part in the cloud says. The rest its extension follows by itself
/// (`ledgerDelta` of the released client).
fn loads_again(was: Option<&Row>, now: Option<&Row>) -> bool {
    let is_changed = was.map(|row| row.content) != now.map(|row| row.content);
    [LedgerEntryKind::Cloud, LedgerEntryKind::Skill].into_iter().any(|kind| {
        let (had, has) = (parts(was, kind), parts(now, kind));
        had != has || is_changed && !has.is_empty()
    })
}

/// What the engines that run are asked for the change of the packages from `before` to `now`; `None` when nothing.
/// Of a project the user `decided` about anew they load everything it brings along.
pub fn asks(before: &[Row], now: &[Row], decided: bool) -> Option<Asks> {
    let mut asks = Asks::default();
    let mut is_asked = decided;
    for is in now {
        let was = find(before, &is.key);
        let is_code = was.map_or(!is.code.is_empty(), |was| was.code != is.code);
        let is_let_in = decided && was.is_some_and(|was| was.is_allowed != is.is_allowed);
        if is_code || is_let_in || loads_again(was, Some(is)) {
            asks.packages.insert(is.key.clone());
        }
        asks.is_code |= is_code;
    }
    for gone in before.iter().filter(|was| find(now, &was.key).is_none()) {
        asks.is_code |= !gone.code.is_empty();
        is_asked |= loads_again(Some(gone), None);
    }
    (is_asked || asks.is_code || !asks.packages.is_empty()).then_some(asks)
}

/// What an engine that runs may not have of a package as it is installed now.
#[derive(Clone, Copy, Debug)]
struct Behind {
    /// The published list it is on as it is now. `None` where nothing changed but what comes with it.
    list: Option<u64>,
    /// The change the engines were asked to load.
    asked: Option<u64>,
    /// It changed once more since they were, in a way nobody asks them for.
    is_more: bool,
}

/// What the engines that run have read of the installed packages.
#[derive(Debug, Default)]
pub struct Loads {
    behind: HashMap<PackageKey, Behind>,
    /// The last change an engine could not load.
    failed: Option<u64>,
    /// What they were not asked for yet: the change is not published.
    noted: Option<Asks>,
    /// The published list the last engine that said so goes by, `None` for none it could read.
    read: Option<(EngineGeneration, Option<u64>)>,
}

impl Loads {
    /// The packages were `before` and are `now`, as the published `list` of this number says it.
    pub fn changed(&mut self, before: &[Row], now: &[Row], decided: bool, list: u64) {
        self.behind.retain(|key, _| find(now, key).is_some());
        let reads = |row: &Row| (row.reads, row.is_allowed);
        for is in now.iter().filter(|is| find(before, &is.key).map(reads) != Some(reads(is))) {
            let earlier = self.behind.get(&is.key).and_then(|behind| behind.asked);
            let behind = Behind { list: Some(list), asked: earlier, is_more: earlier.is_some() };
            self.behind.insert(is.key.clone(), behind);
        }
        if let Some(Asks { packages, is_code }) = asks(before, now, decided) {
            let noted = self.noted.get_or_insert_default();
            noted.packages.extend(packages);
            noted.is_code |= is_code;
        }
    }

    /// Something changed that every engine loads and that is of no package.
    pub fn note(&mut self) {
        self.noted.get_or_insert_default();
    }

    /// What the engines that run are to be asked for, now that it is published.
    pub fn to_ask(&mut self) -> Option<Asks> {
        self.noted.take()
    }

    /// They were asked to load `packages`, as the change of this number; without one none runs.
    pub fn asked(&mut self, packages: HashSet<PackageKey>, change: Option<u64>) {
        let Some(change) = change else {
            self.behind.values_mut().for_each(|behind| behind.asked = None);
            self.failed = None;
            return;
        };
        for package in packages {
            let list = self.behind.get(&package).and_then(|behind| behind.list);
            self.behind.insert(package, Behind { list, asked: Some(change), is_more: false });
        }
    }

    /// Every engine that runs has the packages as they were with `change`. Returns whether that is news.
    pub fn loaded(&mut self, change: u64) -> bool {
        let is_told = |behind: &Behind| behind.asked.is_some_and(|asked| asked <= change);
        let is_news = self.behind.values().any(is_told);
        self.behind.retain(|_, behind| !is_told(behind) || behind.is_more);
        self.behind.values_mut().filter(|behind| is_told(behind)).for_each(|behind| behind.asked = None);
        self.failed.take_if(|failed| *failed <= change).is_some() || is_news
    }

    /// An engine that runs could not load the packages as they were with `change`. Returns whether that is news.
    pub fn could_not(&mut self, change: u64) -> bool {
        let is_news = self.failed < Some(change);
        self.failed = self.failed.max(Some(change));
        is_news
    }

    /// `engine` says which of the published lists it goes by. Returns whether that is news.
    pub fn list_read(&mut self, engine: EngineGeneration, list: Option<u64>) -> bool {
        let is_late = self.read.is_some_and(|(last, _)| last > engine);
        !is_late && self.read.replace((engine, list)) != Some((engine, list))
    }

    /// Whether an engine works by what was there before a change it could not load.
    pub const fn is_behind(&self) -> bool {
        self.failed.is_some()
    }

    /// Whether the engine `present` has read the package `key` as it is installed now.
    pub fn read(&self, key: &PackageKey, present: Option<EngineGeneration>) -> Works {
        match (self.behind.get(key), present) {
            (Some(Behind { asked: Some(change), .. }), _) if Some(*change) <= self.failed => Works::NotLoaded,
            (Some(Behind { asked: Some(_), .. }), _) => Works::Loading,
            (_, None) => Works::Unseen,
            // It says so itself: one that was started since may have read the list before.
            (Some(Behind { list: Some(list), .. }), Some(present))
                if !self.read.is_some_and(|(engine, read)| engine == present && read >= Some(*list)) =>
            {
                Works::Unseen
            }
            _ => Works::Yes,
        }
    }
}

/// A connector whose package was switched on or off, set to something else, removed, or taken out of use because its
/// code broke. Its name and its project tell it from every other one: the ledger takes no second connector of that name
/// for the same project.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectorTurn {
    /// What the engine calls it.
    pub name: String,
    /// The project its package is installed for; `None` for one that applies everywhere.
    pub project: Option<CanonicalDirectory>,
    /// Stands for everything it is started from, which it is told anew when that changes.
    pub setup: Sha256Digest,
    pub is_on: bool,
}

impl ConnectorTurn {
    /// Whether both are about the same connector, however it is set up.
    pub fn is_about(&self, other: &Self) -> bool {
        (&self.name, &self.project) == (&other.name, &other.project)
    }
}

/// The connectors that are on, and those an engine that runs has still to hear of.
#[derive(Debug, Default)]
pub struct Turns {
    on: Vec<ConnectorTurn>,
    /// Those that turned and no engine was told of yet.
    turned: Vec<ConnectorTurn>,
    /// Those an engine was told of and did not follow everywhere.
    left: Vec<ConnectorTurn>,
}

impl Turns {
    /// `on` are the connectors that are on when nobody has to hear of it.
    pub fn starts_with(&mut self, on: Vec<ConnectorTurn>) {
        self.on = on;
    }

    /// `on` are those that are on now. Of one that turned more than once only the last counts.
    pub fn now_on(&mut self, on: Vec<ConnectorTurn>) {
        let before = std::mem::replace(&mut self.on, on);
        let off = before.iter().filter(|was| !self.on.iter().any(|is| is.is_about(was)));
        let off = off.map(|was| ConnectorTurn { is_on: false, ..was.clone() });
        let on = self.on.iter().filter(|is| !before.contains(is)).cloned();
        for turn in off.chain(on).collect::<Vec<_>>() {
            for earlier in [&mut self.turned, &mut self.left] {
                earlier.retain(|earlier| !earlier.is_about(&turn));
            }
            self.turned.push(turn);
        }
    }

    pub fn is_on(&self, name: &str) -> bool {
        self.on.iter().any(|is| is.name == name)
    }

    /// The connectors an engine is to be told of.
    pub fn turned(&self) -> &[ConnectorTurn] {
        &self.turned
    }

    pub fn told(&mut self) {
        self.turned.clear();
    }

    /// `left` were not followed everywhere: they are kept until [`Self::again`].
    pub fn left(&mut self, left: Vec<ConnectorTurn>) {
        self.left.extend(left);
    }

    /// Has an engine told once more of what is [left](Self::left), unless it turned again meanwhile. Returns whether
    /// there is anything to tell.
    pub fn again(&mut self) -> bool {
        for turn in std::mem::take(&mut self.left) {
            let now = self.on.iter().find(|is| is.is_about(&turn));
            let still_is = if turn.is_on { now == Some(&turn) } else { now.is_none() };
            if still_is && !self.turned.iter().any(|later| later.is_about(&turn)) {
                self.turned.push(turn);
            }
        }
        !self.turned.is_empty()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::slice::from_ref;

    use codepuppy_contracts::entities::{InstallScope, PackageId};

    use super::*;

    fn digest(name: &str) -> Sha256Digest {
        Sha256Digest::hash_bytes(name.as_bytes())
    }

    fn key(name: &str) -> PackageKey {
        PackageKey { id: PackageId::new(format!("package:{name}")).unwrap(), scope: InstallScope::Global }
    }

    /// The package `name` as `version`, with one part of `kind`.
    fn row(name: &str, version: &str, kind: LedgerEntryKind) -> Row {
        let part = String::from("part");
        let code = (kind == LedgerEntryKind::HostPlugin).then(|| (part.clone(), digest(version)));
        Row {
            key: key(name),
            content: digest(version),
            reads: digest(version),
            parts: [(kind, part)].into(),
            code: code.into_iter().collect(),
            is_allowed: true,
        }
    }

    #[test]
    fn an_engine_that_runs_is_asked_only_for_what_it_does_not_follow_by_itself() {
        use LedgerEntryKind::{Agent, Cloud, HostPlugin, Mcp, Skill};
        let asked = |name: &str, is_code| Some(Asks { packages: HashSet::from([key(name)]), is_code });
        let gone = |is_code| Some(Asks { packages: HashSet::new(), is_code });
        let off = |row: Row| Row { parts: BTreeSet::new(), code: BTreeMap::new(), reads: digest("off"), ..row };
        for (kind, new, removed) in [
            (Skill, asked("kit", false), gone(false)),
            (Cloud, asked("kit", false), gone(false)),
            (HostPlugin, asked("kit", true), gone(true)),
            (Agent, None, None),
            (Mcp, None, None),
        ] {
            let (one, two) = (row("kit", "1", kind), row("kit", "2", kind));
            assert_eq!(asks(&[], from_ref(&one), false), new, "a new one: {kind:?}");
            assert_eq!(asks(from_ref(&one), &[two], false), new, "another version: {kind:?}");
            assert_eq!(asks(from_ref(&one), &[off(one.clone())], false), new, "switched off: {kind:?}");
            assert_eq!(asks(&[off(one.clone())], from_ref(&one), false), new, "and on: {kind:?}");
            assert_eq!(asks(from_ref(&one), &[], false), removed, "removed: {kind:?}");
            assert_eq!(asks(from_ref(&one), from_ref(&one), false), None, "as it was: {kind:?}");
            let held = Row { is_allowed: false, code: BTreeMap::new(), ..one.clone() };
            let let_in = asks(&[held], &[one], true).unwrap();
            assert_eq!(let_in.packages, HashSet::from([key("kit")]), "its project is trusted: {kind:?}");
        }
    }

    #[test]
    fn a_package_is_read_by_the_engine_that_says_so() {
        let engine = |number| Some(EngineGeneration::new(number));
        let says = |loads: &mut Loads, number, list| loads.list_read(EngineGeneration::new(number), list);
        let mut loads = Loads::default();
        let (skill, agent) = (row("skill", "1", LedgerEntryKind::Skill), row("agent", "1", LedgerEntryKind::Agent));
        let read = |loads: &Loads, present| [loads.read(&skill.key, present), loads.read(&agent.key, present)];
        assert_eq!(read(&loads, None), [Works::Unseen; 2]);

        loads.changed(&[], &[skill.clone(), agent.clone()], false, 2);
        let Asks { packages, is_code } = loads.to_ask().unwrap();
        assert_eq!((&packages, is_code, loads.to_ask()), (&HashSet::from([skill.key.clone()]), false, None));
        assert!(says(&mut loads, 1, Some(1)) && !says(&mut loads, 1, Some(1)));
        loads.asked(packages.clone(), Some(7));
        assert_eq!(read(&loads, engine(1)), [Works::Loading, Works::Unseen], "nobody says that it has the agent");
        assert!(loads.could_not(7) && !loads.could_not(7) && loads.is_behind());
        assert_eq!(read(&loads, engine(1)), [Works::NotLoaded, Works::Unseen]);
        assert!(!loads.loaded(6), "that was before");
        assert!(loads.loaded(7) && !loads.loaded(7) && !loads.is_behind());
        assert_eq!(read(&loads, engine(1)), [Works::Yes, Works::Unseen]);
        assert!(says(&mut loads, 1, Some(2)));
        assert_eq!(read(&loads, engine(1)), [Works::Yes; 2], "it follows the agent by itself");
        assert_eq!(read(&loads, engine(2)), [Works::Yes, Works::Unseen], "the next one said nothing yet");
        assert!(says(&mut loads, 2, Some(3)) && !says(&mut loads, 1, Some(4)), "that one is gone");
        assert_eq!(read(&loads, engine(2)), [Works::Yes; 2], "it read them as it started");
        assert!(says(&mut loads, 2, None));
        assert_eq!(read(&loads, engine(2)), [Works::Yes, Works::Unseen], "it can read no list any more");

        // It changes in a way nobody asks for while the engine still loads what it was before.
        let (set, both) = (Row { reads: digest("set"), ..skill.clone() }, [skill.clone(), agent.clone()]);
        loads.asked(packages, Some(8));
        says(&mut loads, 2, Some(3));
        loads.changed(&both, &[set.clone(), agent.clone()], false, 4);
        assert_eq!(loads.read(&skill.key, engine(2)), Works::Loading);
        assert!(loads.loaded(8));
        assert_eq!(loads.read(&skill.key, engine(2)), Works::Unseen, "what it loaded is not what is there now");

        loads.changed(&[set.clone(), agent.clone()], from_ref(&agent), false, 5);
        assert!(loads.to_ask().is_some(), "a skill went");
        loads.asked(HashSet::new(), None);
        assert_eq!(loads.read(&skill.key, None), Works::Unseen);
    }

    /// It changed while an engine started, which had read the list before by then and runs only since.
    #[test]
    fn an_engine_that_read_the_list_before_a_change_has_not_read_the_package_however_late_it_runs() {
        let (agent, engine) = (row("agent", "1", LedgerEntryKind::Agent), EngineGeneration::new(1));
        let mut loads = Loads::default();
        loads.changed(&[], from_ref(&agent), false, 2);
        loads.list_read(engine, Some(1));
        assert_eq!(loads.read(&agent.key, Some(engine)), Works::Unseen);
        loads.list_read(engine, Some(2));
        assert_eq!(loads.read(&agent.key, Some(engine)), Works::Yes);
    }

    #[test]
    fn of_a_connector_that_turned_more_than_once_only_the_last_counts() {
        let turn = |name: &str, setup: &str, is_on| ConnectorTurn {
            name: name.to_owned(),
            project: None,
            setup: digest(setup),
            is_on,
        };
        let mut turns = Turns::default();
        turns.starts_with(vec![turn("notes", "1", true)]);
        assert!(turns.turned().is_empty() && !turns.again());
        turns.now_on(vec![turn("notes", "2", true), turn("docs", "1", true)]);
        assert_eq!(turns.turned(), [turn("notes", "2", true), turn("docs", "1", true)]);
        turns.now_on(vec![turn("docs", "1", true)]);
        assert_eq!(turns.turned(), [turn("docs", "1", true), turn("notes", "2", false)]);
        assert!(turns.is_on("docs") && !turns.is_on("notes"));

        // One the engine did not follow is told of again, unless it turned meanwhile.
        turns.told();
        turns.left(vec![turn("notes", "2", false), turn("docs", "1", true)]);
        turns.now_on(vec![turn("docs", "2", true)]);
        assert_eq!(turns.turned(), [turn("docs", "2", true)]);
        assert!(turns.again());
        assert_eq!(turns.turned(), [turn("docs", "2", true), turn("notes", "2", false)]);
    }
}
