//! The connectors the user wrote into the configuration themselves, beside those of the packages: which of them are on,
//! and what the engine that runs says of each. The user agreed to one by writing it, and what it is set to is theirs:
//! nothing but the engine says how it is.

use std::collections::{BTreeMap, BTreeSet};

use codepuppy_contracts::entities::EngineGeneration;
use codepuppy_contracts::primitives::Sha256Digest;

use crate::admission::LedgerEntryKind;
use crate::connection::{AuthorizationRequest, ConnectorOf};
use crate::connector_accounts::{AccountChange, ConnectorAccounts};
use crate::host_names::is_ours;
use crate::standing::{Seen, Standing, Works};
use crate::start::{Diagnosis, Obstacle, Start, StartId, StartState, Starts};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WrittenConnectors {
    /// Those that are on, by name, each with all that is written of it.
    on: BTreeMap<String, Sha256Digest>,
    seen: BTreeMap<String, WrittenWord>,
    /// The starts of those that are written otherwise by now, or were off since, as they were before.
    outdated: BTreeMap<String, BTreeSet<String>>,
    /// All that are written by now, where one of their names has yet to change hands.
    due: Option<BTreeMap<String, Sha256Digest>>,
}

/// What an engine says of one of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WrittenWord {
    pub seen: Seen,
    /// Whether the user is signed in with its service. The engine alone keeps that, and the next one goes on with it.
    /// `None` where the question failed, which is no answer.
    pub is_signed_in: Option<bool>,
}

impl WrittenWord {
    /// Whether the engine is to be asked again in a while: it may say more by then.
    pub fn is_open(&self) -> bool {
        self.seen.works == Works::Loading || self.is_signed_in.is_none()
    }
}

/// Whether the user is signed in to one of them, by what one engine `said` of that in its folders: it is so in all of
/// them. `None` where one of the questions failed and none was answered with yes.
pub fn signed_in_by(said: impl IntoIterator<Item = Option<bool>>) -> Option<bool> {
    let mut is_known = true;
    for said in said {
        match said {
            Some(true) => return said,
            Some(false) => {}
            None => is_known = false,
        }
    }
    is_known.then_some(false)
}

/// What the user has to know of one of them wherever they are, and can do something about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WrittenTrouble<'a> {
    /// This start of it stopped at that.
    Start(&'a Start, &'a Obstacle),
    SignIn,
    Failed,
}

/// How one of them is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WrittenState {
    /// What the engine lists it as.
    listed: Works,
    /// Its start in each folder it was started in. A service elsewhere has none.
    starts: Vec<Start>,
    pub is_signed_in: bool,
    /// The user signed out last or changed the account, and its service did not confirm that it took the old one back.
    pub is_unconfirmed: bool,
}

impl WrittenState {
    /// How it is for somebody who has `folder` open, and the start that says so. Where it was started in other folders
    /// only, that is what is worst of it there.
    pub fn in_folder(&self, folder: Option<&str>) -> (Works, Option<&Start>) {
        let here = self.starts.iter().find(|start| folder == Some(start.of.folder.as_str()));
        let start = here.or_else(|| self.starts.iter().min_by_key(|start| Works::from(&start.state).rank()));
        (start.map_or(self.listed, |start| Works::from(&start.state)), start)
    }

    /// Whether its service wants the user to sign in, whichever folder that was asked for in.
    pub fn wants_sign_in(&self, folder: Option<&str>) -> bool {
        self.trouble(folder) == Some(WrittenTrouble::SignIn)
    }

    /// What its start `of` stopped at, and what is known of that. One that is over by now, or that another one took the
    /// place of, needs no help any more.
    pub fn stopped(&self, of: &StartId) -> Option<(&Obstacle, &Diagnosis)> {
        self.starts.iter().find(|start| start.of == *of)?.stopped()
    }

    /// What is wrong with it for them.
    pub fn trouble(&self, folder: Option<&str>) -> Option<WrittenTrouble<'_>> {
        let (works, start) = self.in_folder(folder);
        if let Some((start, obstacle)) = start.and_then(|start| Some((start, start.obstacle()?))) {
            return obstacle.is_a_problem().then_some(WrittenTrouble::Start(start, obstacle));
        }
        match works {
            Works::NeedsSignIn => Some(WrittenTrouble::SignIn),
            Works::Failed(_) => Some(WrittenTrouble::Failed),
            _ => None,
        }
    }
}

impl WrittenConnectors {
    /// Those that are on in what the user has `written` are on from now, as far as each of them is what goes by its name
    /// already, which is so of `theirs` ([`ConnectorRegistrations::leave_to_the_user`]). The others are [due](Self::due).
    /// Returns whether others are on than before.
    ///
    /// [`ConnectorRegistrations::leave_to_the_user`]: crate::change::ConnectorRegistrations::leave_to_the_user
    pub fn now_written(
        &mut self,
        written: BTreeMap<String, Sha256Digest>,
        theirs: BTreeMap<String, Sha256Digest>,
        starts: &Starts,
    ) -> bool {
        self.due = (theirs != written).then_some(written);
        self.now_on(theirs, starts)
    }

    /// Those that are on, once each of their names is theirs. `None` while one has yet to change hands.
    pub fn settled(&self) -> Option<&BTreeMap<String, Sha256Digest>> {
        self.due.is_none().then_some(&self.on)
    }

    /// All that are written by now, as long as a name among them has yet to change hands. Until then no engine is told of
    /// any of it.
    pub const fn due(&self) -> Option<&BTreeMap<String, Sha256Digest>> {
        self.due.as_ref()
    }

    /// `on` are those that are on from now. What was heard of one that went, or that is written otherwise by now, says
    /// nothing of it any more, nor do those of the `starts` of the engine that runs that were its own. Returns whether it
    /// is about others than before.
    pub fn now_on(&mut self, on: BTreeMap<String, Sha256Digest>, starts: &Starts) -> bool {
        self.seen.retain(|name, word| on.get(name) == Some(&word.seen.revision));
        for (name, _) in self.on.iter().filter(|(name, revision)| on.get(*name) != Some(revision)) {
            let attempts = starts.of(name).map(|start| start.of.attempt.clone());
            self.outdated.insert(name.clone(), attempts.collect());
        }
        std::mem::replace(&mut self.on, on) != self.on
    }

    /// The `attempts` to start one called `name` were a package's, which had that name until now: they say nothing of theirs.
    pub fn outdate(&mut self, name: &str, attempts: impl IntoIterator<Item = String>) {
        self.outdated.entry(name.to_owned()).or_default().extend(attempts);
    }

    /// Those that are on, by name, each with all that is written of it.
    pub const fn on(&self) -> &BTreeMap<String, Sha256Digest> {
        &self.on
    }

    /// The names they have taken, beside which what a package brings goes by another. What is called as ours stays ours.
    pub fn names(&self) -> impl Iterator<Item = (LedgerEntryKind, &str)> {
        let names = self.on.keys().map(|name| (LedgerEntryKind::Mcp, name.as_str()));
        names.filter(|(kind, name)| !is_ours(*kind, name))
    }

    /// Whether `name` is one of these. A part of a package that goes by it has to give way ([`crate::giving_way`]).
    pub fn has_name(&self, kind: LedgerEntryKind, name: &str) -> bool {
        kind == LedgerEntryKind::Mcp && self.on.contains_key(name) && !is_ours(kind, name)
    }

    /// Keeps the `word` of an engine of the one called `name`, and what was said last of what it leaves open. Returns
    /// whether that is news.
    pub fn hear(&mut self, name: &str, word: WrittenWord, present: Option<EngineGeneration>) -> bool {
        let known = self.seen.get(name).and_then(|before| before.is_signed_in);
        let word = WrittenWord { is_signed_in: word.is_signed_in.or(known), ..word };
        self.on.get(name) == Some(&word.seen.revision)
            && word.seen.takes_over(self.seen.get(name).map(|before| &before.seen), present)
            && self.seen.insert(name.to_owned(), word) != Some(word)
    }

    /// What is asked of the user's account with the one called `name`. `None` for one that is not on.
    pub fn account(&self, name: &str) -> Option<AuthorizationRequest> {
        let of = ConnectorOf::Written { name: name.to_owned(), written: *self.on.get(name)? };
        Some(AuthorizationRequest { of, name: name.to_owned(), project: None, connector: name.to_owned() })
    }

    /// Where the `change` is of one of them the user signed in to it with the engine `by`, or out of it: what was heard of
    /// it before was heard with the account before.
    pub fn account_changed(&mut self, change: &AccountChange, by: Option<EngineGeneration>) {
        if let ConnectorOf::Written { name, written } = &change.of
            && self.on.get(name) == Some(written)
        {
            let works = if change.is_out { Works::NeedsSignIn } else { Works::Unseen };
            let seen = Seen { by, revision: *written, works };
            self.seen.insert(name.clone(), WrittenWord { seen, is_signed_in: Some(!change.is_out) });
        }
    }

    /// How each that is on is, with the engine `present` running, the `starts` it tells of and what the user did with their
    /// `accounts`. One it says nothing of is as far as that engine has `read` the configuration as it is now, and one that has
    /// yet to get its name is on its way.
    pub fn states(
        &self,
        present: Option<EngineGeneration>,
        read: Works,
        starts: &Starts,
        accounts: &ConnectorAccounts,
    ) -> BTreeMap<String, WrittenState> {
        let state = |(name, revision): (&String, &Sha256Digest)| {
            let word = self.seen.get(name);
            let said = word.map(|word| word.seen.now(present, revision));
            let is_outdated =
                |start: &Start| self.outdated.get(name).is_some_and(|attempts| attempts.contains(&start.of.attempt));
            let counts = |start: &&Start| start.state != StartState::Over && !is_outdated(start);
            let starts = starts.of(name).filter(counts).cloned().collect();
            let listed = said.filter(|said| *said != Works::Unseen).unwrap_or(read);
            let is_signed_in = word.is_some_and(|word| word.is_signed_in == Some(true));
            let of = ConnectorOf::Written { name: name.clone(), written: *revision };
            let is_unconfirmed = accounts.is_unconfirmed(&of);
            (name.clone(), WrittenState { listed, starts, is_signed_in, is_unconfirmed })
        };
        let waits = self.due.iter().flatten().filter(|(name, _)| !self.on.contains_key(*name));
        let waits = waits.map(|(name, _)| {
            let is_on_its_way =
                WrittenState { listed: Works::Loading, starts: Vec::new(), is_signed_in: false, is_unconfirmed: false };
            (name.clone(), is_on_its_way)
        });
        self.on.iter().map(state).chain(waits).collect()
    }
}

impl Standing {
    /// How something stands that the user wrote into the configuration themselves.
    pub const fn of_written(is_on: bool, works: Works) -> Self {
        Self { is_on, allowed: Ok(()), waits: None, is_signed_in: false, works }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::standing::{ConnectorWait, PackageRuntimeState as State};

    fn written(text: &str) -> Sha256Digest {
        Sha256Digest::hash_bytes(text.as_bytes())
    }

    fn on(connectors: &[(&str, &str)]) -> BTreeMap<String, Sha256Digest> {
        connectors.iter().map(|(name, text)| ((*name).to_owned(), written(text))).collect()
    }

    /// What an engine says of one nobody is signed in to, as it is written in `text`.
    fn said(by: Option<EngineGeneration>, text: &str, works: Works) -> WrittenWord {
        WrittenWord { seen: Seen { by, revision: written(text), works }, is_signed_in: Some(false) }
    }

    fn of(works: &[(&str, Works)]) -> BTreeMap<String, Works> {
        works.iter().map(|(name, works)| ((*name).to_owned(), *works)).collect()
    }

    impl WrittenConnectors {
        /// How each is where nothing was started.
        fn works(&self, present: Option<EngineGeneration>, read: Works) -> BTreeMap<String, Works> {
            let states = self.states(present, read, &Starts::default(), &ConnectorAccounts::default()).into_iter();
            states.map(|(name, state)| (name, state.in_folder(None).0)).collect()
        }
    }

    fn start(folder: &str, connector: &str, attempt: &str, state: StartState) -> Start {
        let [folder, connector, attempt] = [folder, connector, attempt].map(str::to_owned);
        Start::new(StartId { folder, connector, attempt }, state)
    }

    #[test]
    fn what_an_engine_says_counts_for_the_connector_as_it_was_written_then() {
        let engine = Some(EngineGeneration::new(2));
        let (none, mut own) = (Starts::default(), WrittenConnectors::default());
        assert!(own.now_on(on(&[("docs", "one"), ("search", "one")]), &none));
        assert!(!own.now_on(on(&[("docs", "one"), ("search", "one")]), &none), "nothing else is written");
        let seen = |text: &str, works| said(engine, text, works);
        assert!(own.hear("docs", seen("one", Works::Yes), engine));
        assert!(!own.hear("docs", seen("one", Works::Yes), engine), "it said so before");
        assert!(own.hear("search", seen("one", Works::NeedsSignIn), engine));
        let read = Works::Unseen;
        assert_eq!(own.works(engine, read), of(&[("docs", Works::Yes), ("search", Works::NeedsSignIn)]));
        assert_eq!(own.works(None, read), of(&[("docs", read), ("search", read)]), "nobody runs that says so");

        // An answer about what stood there before, one about a connector that is off by now, and one that is there no more.
        assert!(own.now_on(on(&[("docs", "two")]), &none));
        assert_eq!(own.works(engine, Works::Loading), of(&[("docs", Works::Loading)]));
        assert!(!own.hear("docs", seen("one", Works::Failed(None)), engine));
        assert!(!own.hear("search", seen("one", Works::Yes), engine));
        assert!(own.now_on(on(&[("docs", "two"), ("search", "one")]), &none));
        assert_eq!(own.works(engine, read), of(&[("docs", read), ("search", read)]), "it begins anew as well");
    }

    /// What goes by a name stays what it was until the name is free. Theirs that is to have it is on its way so long, and
    /// what they wrote beside it is on at once.
    #[test]
    fn one_that_has_yet_to_get_its_name_is_on_its_way_and_holds_up_no_other() {
        let engine = Some(EngineGeneration::new(1));
        let (none, mut own) = (Starts::default(), WrittenConnectors::default());
        let all = on(&[("docs", "one"), ("search", "one")]);
        assert!(own.now_written(all.clone(), on(&[("search", "one")]), &none));
        assert_eq!((own.due(), own.on()), (Some(&all), &on(&[("search", "one")])));
        assert!(!own.has_name(LedgerEntryKind::Mcp, "docs"), "somebody else goes by it");
        assert_eq!((own.account("docs"), own.account("search").is_some()), (None, true));
        own.hear("search", said(engine, "one", Works::Yes), engine);
        assert_eq!(own.works(engine, Works::Loading), of(&[("docs", Works::Loading), ("search", Works::Yes)]));

        assert!(own.now_written(all.clone(), all.clone(), &none));
        assert_eq!((own.due(), own.on()), (None, &all));
        // It is written otherwise by now, and stays what it was as well.
        own.hear("docs", said(engine, "one", Works::Yes), engine);
        assert!(!own.now_written(on(&[("docs", "two"), ("search", "one")]), all.clone(), &none));
        assert_eq!(own.works(engine, Works::Loading), of(&[("docs", Works::Yes), ("search", Works::Yes)]));
        assert!(own.due().is_some());
        assert!(!own.now_written(all.clone(), all, &none), "they took it back");
        assert_eq!(own.due(), None);
    }

    /// A question that failed is no answer: what was said last holds, and the engine is asked again.
    #[test]
    fn who_is_signed_in_stays_known_while_the_engine_does_not_say() {
        for (said, is_signed_in) in [
            (vec![], Some(false)),
            (vec![Some(false), Some(false)], Some(false)),
            (vec![Some(false), None], None),
            (vec![None], None),
            (vec![None, Some(true), None], Some(true)),
        ] {
            assert_eq!(signed_in_by(said.clone()), is_signed_in, "{said:?}");
        }

        let engine = Some(EngineGeneration::new(1));
        let (none, mut own) = (Starts::default(), WrittenConnectors::default());
        own.now_on(on(&[("docs", "one")]), &none);
        let word = |works, is_signed_in| WrittenWord { is_signed_in, ..said(engine, "one", works) };
        let is_in = |own: &WrittenConnectors| {
            own.states(engine, Works::Unseen, &none, &ConnectorAccounts::default())["docs"].is_signed_in
        };
        own.hear("docs", word(Works::Yes, None), engine);
        assert!(!is_in(&own), "nobody ever said so");
        for (said, is_signed_in, is_open) in [
            (word(Works::Yes, Some(true)), true, false),
            (word(Works::Yes, None), true, true),
            (word(Works::Failed(None), None), true, true),
            (word(Works::Loading, Some(true)), true, true),
            (word(Works::NeedsSignIn, Some(false)), false, false),
            (word(Works::Yes, None), false, true),
        ] {
            own.hear("docs", said, engine);
            assert_eq!((is_in(&own), said.is_open()), (is_signed_in, is_open), "{said:?}");
        }
        // Whoever has another connector there by now is not known to be signed in to it.
        own.hear("docs", word(Works::Yes, Some(true)), engine);
        own.now_on(on(&[("docs", "two")]), &none);
        own.hear("docs", WrittenWord { is_signed_in: None, ..said(engine, "two", Works::Yes) }, engine);
        assert!(!is_in(&own));
    }

    #[test]
    fn a_connector_nobody_changed_works_on_while_the_engine_reads_the_configuration() {
        let engine = Some(EngineGeneration::new(1));
        let (none, mut own) = (Starts::default(), WrittenConnectors::default());
        own.now_on(on(&[("docs", "one")]), &none);
        assert!(own.hear("docs", said(engine, "one", Works::Yes), engine));
        own.now_on(on(&[("docs", "one"), ("search", "one")]), &none);
        for read in [Works::Loading, Works::NotLoaded] {
            assert_eq!(own.works(engine, read), of(&[("docs", Works::Yes), ("search", read)]));
        }
    }

    #[test]
    fn its_start_says_how_it_is_in_the_folder_that_is_open_and_elsewhere_the_worst_of_them() {
        let engine = Some(EngineGeneration::new(1));
        let (mut starts, mut own) = (Starts::default(), WrittenConnectors::default());
        own.now_on(on(&[("docs", "one"), ("search", "one")]), &starts);
        assert!(own.hear("docs", said(engine, "one", Works::Failed(None)), engine));
        let stopped = StartState::Stopped(Obstacle::ProgramMissing(String::from("uvx")));
        starts.hear(start("/a", "docs", "1", StartState::Connected), 3);
        starts.hear(start("/b", "docs", "2", stopped.clone()), 2);
        let docs = |own: &WrittenConnectors, starts: &Starts, folder| {
            let states = own.states(engine, Works::Loading, starts, &ConnectorAccounts::default());
            let (works, start) = states["docs"].in_folder(folder);
            (works, start.map(|start| start.of.attempt.clone()))
        };
        let failed = Works::from(&stopped);
        assert_eq!(docs(&own, &starts, Some("/a")), (Works::Yes, Some(String::from("1"))), "whatever it is elsewhere");
        for folder in [Some("/b"), Some("/c"), None] {
            assert_eq!(docs(&own, &starts, folder), (failed, Some(String::from("2"))), "{folder:?}");
        }
        // A press on what it said helps against that start, as long as it is the one that stopped there.
        let is_helped = |starts: &Starts, folder, attempt| {
            let of = start(folder, "docs", attempt, StartState::Connecting).of;
            own.states(engine, Works::Loading, starts, &ConnectorAccounts::default())["docs"].stopped(&of).is_some()
        };
        assert_eq!(
            [("/a", "1"), ("/b", "2"), ("/b", "0")].map(|(at, one)| is_helped(&starts, at, one)),
            [false, true, false]
        );
        // It says nothing any more once it is over, nor does it say anything of another connector.
        starts.hear(start("/a", "docs", "1", StartState::Over), 4);
        assert_eq!(docs(&own, &starts, Some("/a")).0, failed);
        starts.hear(start("/b", "docs", "3", StartState::Over), 1);
        assert!(!is_helped(&starts, "/b", "2"), "another one took its place");
        assert_eq!(docs(&own, &starts, Some("/b")), (Works::Failed(None), None), "as the engine lists it");
        assert_eq!(
            own.states(engine, Works::Loading, &starts, &ConnectorAccounts::default())["search"].in_folder(None),
            (Works::Loading, None)
        );
    }

    #[test]
    fn a_start_of_what_was_written_before_says_nothing_of_what_is_written_now() {
        let mut starts = Starts::default();
        starts.hear(start("/a", "docs", "1", StartState::Stopped(Obstacle::FolderMissing)), 1);
        starts.hear(start("/a", "search", "2", StartState::Stopped(Obstacle::FolderMissing)), 1);
        let mut own = WrittenConnectors::default();
        let attempts = |own: &WrittenConnectors, starts: &Starts| {
            let states = own.states(None, Works::Unseen, starts, &ConnectorAccounts::default()).into_values();
            let of = |state: WrittenState| state.in_folder(None).1.map(|start| start.of.attempt.clone());
            states.map(of).collect::<Vec<_>>()
        };
        // The engine may have begun before the host read the configuration for the first time.
        own.now_on(on(&[("docs", "one"), ("search", "one")]), &starts);
        assert_eq!(attempts(&own, &starts), [Some(String::from("1")), Some(String::from("2"))]);
        own.now_on(on(&[("docs", "two"), ("search", "one")]), &starts);
        assert_eq!(attempts(&own, &starts), [None, Some(String::from("2"))]);
        starts.hear(start("/a", "docs", "3", StartState::Connecting), 1);
        assert_eq!(attempts(&own, &starts), [Some(String::from("3")), Some(String::from("2"))]);
        // One that is switched off and on again begins anew as well.
        own.now_on(on(&[("docs", "two")]), &starts);
        own.now_on(on(&[("docs", "two"), ("search", "one")]), &starts);
        assert_eq!(attempts(&own, &starts), [Some(String::from("3")), None]);
    }

    #[test]
    fn the_user_is_told_wherever_they_are_what_they_can_do_something_about() {
        let state = |listed, starts: &[&Start]| WrittenState {
            listed,
            starts: starts.iter().map(|start| (*start).clone()).collect(),
            is_signed_in: false,
            is_unconfirmed: false,
        };
        let stopped = |folder, obstacle| start(folder, "docs", "1", StartState::Stopped(obstacle));
        let missing = stopped("/a", Obstacle::FolderMissing);
        let told = state(Works::Failed(None), &[&missing]);
        let is_told = Some(WrittenTrouble::Start(&missing, &Obstacle::FolderMissing));
        assert_eq!([told.trouble(Some("/a")), told.trouble(None)], [is_told, is_told]);
        let no_repository = stopped("/a", Obstacle::FolderNoRepository);
        assert_eq!(state(Works::Failed(None), &[&no_repository]).trouble(None), None, "it has nothing to do there");
        let begins = start("/b", "docs", "2", StartState::Connecting);
        assert_eq!(state(Works::Failed(None), &[&missing, &begins]).trouble(Some("/b")), None, "it is on its way here");
        // A service elsewhere has no start.
        let of = |listed| state(listed, &[]);
        assert_eq!(of(Works::NeedsSignIn).trouble(None), Some(WrittenTrouble::SignIn));
        assert_eq!(of(Works::Failed(None)).trouble(None), Some(WrittenTrouble::Failed));
        for quiet in [Works::Yes, Works::Unseen, Works::Loading, Works::NotLoaded] {
            assert_eq!(of(quiet).trouble(None), None, "{quiet:?}");
        }
    }

    #[test]
    fn it_has_the_words_of_a_package_and_waits_for_nobodys_consent() {
        for (is_on, works, state) in [
            (true, Works::Unseen, State::Active),
            (true, Works::Yes, State::Works),
            (true, Works::Loading, State::PendingReload),
            (true, Works::NotLoaded, State::NotLoaded),
            (true, Works::NeedsSignIn, State::NeedsAuth(ConnectorWait::SignIn)),
            (true, Works::Failed(None), State::Failed),
            (false, Works::Failed(None), State::Disabled),
        ] {
            assert_eq!(Standing::of_written(is_on, works).state(), state, "{works:?}");
        }
    }
}
