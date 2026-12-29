//! What is switched on of the connectors of the installed packages, and whether something that was begun of one is about
//! that still (writer `mcp-governance`).
//!
//! A start, a test and a sign-in take their time. Meanwhile the user switches the package off, removes or updates it or
//! takes every sign-in back, and another engine takes the place of the one that was asked. Whoever began something
//! earlier has no right of his own: it is asked here right before a connector is started, before a sign-in is booked
//! and before a result is shown.

use codepuppy_contracts::entities::EngineGeneration;
use codepuppy_contracts::primitives::Sha256Digest;

use crate::connector_verdict::Verdict;
use crate::definition::LoginNeed;
use crate::key::PackageKey;
use crate::standing::Seen;

/// A connector that is switched on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectorInUse {
    pub package: PackageKey,
    /// Its id in the definition of the package.
    pub entry: String,
    /// Stands for everything it is started from, the files of the version that is installed among it.
    pub setup: Sha256Digest,
    /// What it signs in with.
    pub login: Option<LoginNeed>,
    /// The user agreed to what its package needs that for, and nothing of that broke.
    pub is_allowed: bool,
    /// It waits for a key or a sign-in: nothing of it is started before.
    pub waits: bool,
}

impl ConnectorInUse {
    const fn may_start(&self) -> bool {
        self.is_allowed && !self.waits
    }
}

/// Something that was begun of a connector.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Begun {
    pub package: PackageKey,
    /// The id of the connector in the definition of the package.
    pub entry: String,
    pub step: BegunStep,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BegunStep {
    /// It is started from what `setup` stands for.
    Start { setup: Sha256Digest },
    /// Whoever runs it said how it works.
    Word(Seen),
    /// The user is asked to sign in with `login`, in this turn of all sign-ins. They may do so before the package is
    /// allowed to run.
    SignIn { login: LoginNeed, turn: u64, was_allowed: bool },
}

/// The sign-ins the user was asked for and that are not booked yet, the last of which waits for them. One that a change
/// ended stays so, though its connector is on again by the time the user is done.
#[derive(Debug, Default)]
pub(crate) struct SignIns(Vec<Begun>);

impl SignIns {
    pub fn asked(&mut self, begun: Begun) {
        self.0.push(begun);
    }

    /// Ends those that nothing can come of as things are `now`. Returns whether the one that waits for the user is
    /// among them.
    pub fn end_what_is_over(&mut self, now: &InUse) -> bool {
        self.end(|asked| !now.holds(asked))
    }

    /// Ends those of the connector `entry` of `package`, which the user signs out of. Returns whether the one that waits
    /// for them is among them.
    pub fn end_those_of(&mut self, package: &PackageKey, entry: &str) -> bool {
        self.end(|asked| asked.package == *package && asked.entry == entry)
    }

    fn end(&mut self, is_over: impl Fn(&Begun) -> bool) -> bool {
        let waits_no_more = self.0.last().is_some_and(&is_over);
        self.0.retain(|asked| !is_over(asked));
        waits_no_more
    }

    /// Whether the one that was `begun` may be booked as things are `now`, which it is once.
    pub fn book(&mut self, begun: &Begun, now: &InUse) -> bool {
        let asked = self.0.iter().position(|asked| asked == begun);
        asked.map(|at| self.0.remove(at)).is_some_and(|asked| now.holds(&asked))
    }
}

/// What is on now.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InUse {
    pub connectors: Vec<ConnectorInUse>,
    /// The engine that runs.
    pub engine: Option<EngineGeneration>,
}

impl InUse {
    /// Whether what was `begun` of a connector is about what is on. A sign-in is of use for as long as its connector is
    /// at the service it was asked for and allowed what it was then, however that is set up otherwise and whatever else
    /// it waits for.
    pub fn holds(&self, begun: &Begun) -> bool {
        self.connector(begun).is_some_and(|on| match &begun.step {
            BegunStep::Start { setup } => on.may_start() && on.setup == *setup,
            BegunStep::Word(seen) => on.may_start() && seen.is_of(self.engine, &on.setup),
            BegunStep::SignIn { login, was_allowed, .. } => {
                on.login.as_ref() == Some(login) && (on.is_allowed || !was_allowed)
            }
        })
    }

    /// What `verdict`, which asking a connector came to as `word` says, says of it now. One that is not on any more is
    /// not asked any more. Of one that is set to something else since, or that another engine runs, nobody can tell.
    pub fn says(&self, word: &Begun, verdict: Verdict) -> Option<Verdict> {
        self.connector(word).filter(|on| on.may_start())?;
        Some(if self.holds(word) { verdict } else { Verdict::Unknown })
    }

    fn connector(&self, begun: &Begun) -> Option<&ConnectorInUse> {
        self.connectors.iter().find(|on| on.package == begun.package && on.entry == begun.entry)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::entities::{InstallScope, PackageId, ProjectId};

    use super::*;
    use crate::standing::Works;

    fn digest(text: &str) -> Sha256Digest {
        Sha256Digest::hash_bytes(text.as_bytes())
    }

    fn login(service: &str) -> LoginNeed {
        LoginNeed { service_id: service.to_owned(), server_url: format!("https://{service}.example/mcp") }
    }

    fn of_project(name: &str) -> PackageKey {
        let project_id = ProjectId::new(name).unwrap();
        PackageKey { id: PackageId::new("acme:notes").unwrap(), scope: InstallScope::Project { project_id } }
    }

    fn notes() -> ConnectorInUse {
        ConnectorInUse {
            package: of_project("a"),
            entry: "mcp:notes".to_owned(),
            setup: digest("1"),
            login: Some(login("notes")),
            is_allowed: true,
            waits: false,
        }
    }

    fn sign_in(turn: u64, was_allowed: bool) -> BegunStep {
        BegunStep::SignIn { login: login("notes"), turn, was_allowed }
    }

    fn begun(step: BegunStep) -> Begun {
        Begun { package: of_project("a"), entry: "mcp:notes".to_owned(), step }
    }

    fn word(by: Option<u64>, setup: &str) -> Begun {
        let by = by.map(EngineGeneration::new);
        begun(BegunStep::Word(Seen { by, revision: digest(setup), works: Works::Yes }))
    }

    #[test]
    fn what_was_begun_of_a_connector_holds_only_while_that_is_what_is_on() {
        let steps = [begun(BegunStep::Start { setup: digest("1") }), word(Some(4), "1"), begun(sign_in(7, true))];
        let now = |on: ConnectorInUse, engine: u64| {
            let of_b = ConnectorInUse { package: of_project("b"), ..notes() };
            let other = ConnectorInUse { entry: "mcp:docs".to_owned(), ..notes() };
            let now = InUse { connectors: vec![of_b, other, on], engine: Some(EngineGeneration::new(engine)) };
            [&steps[0], &steps[1], &steps[2]].map(|begun| now.holds(begun))
        };
        for (what, on, engine, holds) in [
            ("it is as it was", notes(), 4, [true, true, true]),
            (
                "it is on for another project alone",
                ConnectorInUse { package: of_project("c"), ..notes() },
                4,
                [false; 3],
            ),
            ("it is another connector", ConnectorInUse { entry: "mcp:board".to_owned(), ..notes() }, 4, [false; 3]),
            ("it is set to something else", ConnectorInUse { setup: digest("2"), ..notes() }, 4, [false, false, true]),
            ("it waits for a key", ConnectorInUse { waits: true, ..notes() }, 4, [false, false, true]),
            ("its project is not trusted", ConnectorInUse { is_allowed: false, ..notes() }, 4, [false; 3]),
            ("another engine runs", notes(), 5, [true, false, true]),
            (
                "it signs in elsewhere",
                ConnectorInUse { login: Some(login("others")), ..notes() },
                4,
                [true, true, false],
            ),
            ("it signs in nowhere", ConnectorInUse { login: None, ..notes() }, 4, [true, true, false]),
        ] {
            assert_eq!(now(on, engine), holds, "{what}: a start, a word and a sign-in");
        }
        assert_eq!(steps.map(|begun| InUse::default().holds(&begun)), [false; 3], "nothing is on");
    }

    #[test]
    fn a_sign_in_is_booked_once_and_not_after_a_change_ended_it() {
        let of_notes = begun(sign_in(1, true));
        let of_docs = Begun { entry: "mcp:docs".to_owned(), ..begun(sign_in(2, true)) };
        let on = |entries: &[&str]| {
            let on = |entry: &&str| ConnectorInUse { entry: (*entry).to_owned(), ..notes() };
            InUse { connectors: entries.iter().map(on).collect(), engine: None }
        };
        let both = on(&["mcp:notes", "mcp:docs"]);
        let asked = || {
            let mut sign_ins = SignIns::default();
            sign_ins.asked(of_notes.clone());
            sign_ins.asked(of_docs.clone());
            sign_ins
        };

        let mut sign_ins = asked();
        assert!(!sign_ins.end_what_is_over(&both));
        // The user was done with the first before they were asked for the second.
        assert!(sign_ins.book(&of_notes, &both) && !sign_ins.book(&of_notes, &both), "it is booked twice");
        assert!(!sign_ins.book(&of_docs, &on(&["mcp:notes"])), "nobody was told yet that it is off");

        // The one that waits is over, which takes nothing from the one the user is done with.
        let mut sign_ins = asked();
        assert!(sign_ins.end_what_is_over(&on(&["mcp:notes"])) && !sign_ins.book(&of_docs, &both));
        assert!(sign_ins.book(&of_notes, &both));
        // And the other way round.
        let mut sign_ins = asked();
        assert!(!sign_ins.end_what_is_over(&on(&["mcp:docs"])) && !sign_ins.book(&of_notes, &both));
        assert!(sign_ins.book(&of_docs, &both));
        assert!(!SignIns::default().end_what_is_over(&both), "nobody is asked");
    }

    /// One window signs out of a connector while others sign in, one of them to the same connector.
    #[test]
    fn a_sign_out_ends_the_sign_ins_of_that_connector_alone() {
        let of_docs = Begun { entry: "mcp:docs".to_owned(), ..begun(sign_in(2, true)) };
        let of_b = Begun { package: of_project("b"), ..begun(sign_in(3, true)) };
        let on =
            |begun: &Begun| ConnectorInUse { package: begun.package.clone(), entry: begun.entry.clone(), ..notes() };
        let of_notes = begun(sign_in(1, true));
        let now = InUse { connectors: [&of_notes, &of_docs, &of_b].map(on).to_vec(), engine: None };
        for (asked, waits_no_more) in [
            ([&of_docs, &of_b, &of_notes], true),
            // The user is done with it, and it is not booked yet.
            ([&of_notes, &of_docs, &of_b], false),
        ] {
            let mut sign_ins = SignIns::default();
            asked.iter().for_each(|begun| sign_ins.asked(Begun::clone(begun)));
            assert_eq!(sign_ins.end_those_of(&of_project("a"), "mcp:notes"), waits_no_more);
            let is_booked = [&of_notes, &of_docs, &of_b].map(|begun| sign_ins.book(begun, &now));
            assert_eq!(is_booked, [false, true, true]);
        }
    }

    #[test]
    fn the_user_may_sign_in_before_they_trust_the_project_and_afterwards_only_while_they_do() {
        let now = |is_allowed| InUse {
            connectors: vec![ConnectorInUse { is_allowed, waits: true, ..notes() }],
            engine: None,
        };
        for (was_allowed, is_allowed, holds) in
            [(false, false, true), (false, true, true), (true, true, true), (true, false, false)]
        {
            assert_eq!(now(is_allowed).holds(&begun(sign_in(1, was_allowed))), holds, "{was_allowed}, {is_allowed}");
        }
    }

    #[test]
    fn a_test_says_nothing_of_what_went_off_and_that_nobody_knows_of_what_is_another_by_now() {
        let now = |on: Vec<ConnectorInUse>, engine: Option<u64>| InUse {
            connectors: on,
            engine: engine.map(EngineGeneration::new),
        };
        let healthy = Verdict::Healthy;
        let set_anew = ConnectorInUse { setup: digest("2"), ..notes() };
        let waits = ConnectorInUse { waits: true, ..notes() };
        for (on, engine, by, says) in [
            (vec![notes()], Some(4), Some(4), Some(healthy)),
            // It failed before any engine ran, and none does.
            (vec![notes()], None, None, Some(healthy)),
            (vec![notes()], Some(5), Some(4), Some(Verdict::Unknown)),
            (vec![notes()], Some(5), None, Some(Verdict::Unknown)),
            (vec![set_anew], Some(4), Some(4), Some(Verdict::Unknown)),
            (vec![waits], Some(4), Some(4), None),
            (vec![], Some(4), Some(4), None),
        ] {
            let now = now(on, engine);
            assert_eq!(now.says(&word(by, "1"), healthy), says, "{now:?}, said by {by:?}");
        }
    }
}
