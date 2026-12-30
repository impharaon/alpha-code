//! How an installed package stands: four facts, each decided here and nowhere else (AC-14, writer `mcp-governance`).
//!
//! That it is *installed* is its row in the ledger ([`crate::key`]). That it is *on* is a switch of the user. Whether
//! it is *allowed* follows from what the user agreed to and from what its code did to an engine ([`allowed`]). That it
//! *works* only the engine says that runs now, and only of what is installed now ([`crate::heard`]): what another engine
//! said, or this one of an earlier revision, says nothing of it. Until then nothing is known against it, and nothing
//! is said for it either. The page, the title bar and the engine's own tools read the one [`PackageRuntimeState`]
//! that comes of the four.

use codepuppy_contracts::entities::EngineGeneration;
use codepuppy_contracts::primitives::Sha256Digest;

use crate::connector_failure::ConnectorFailure;
use crate::connector_verdict::Verdict;
use crate::definition::ConnectorNeeds;
use crate::governance::{McpSkillConsentState, ProjectTrustState};
use crate::supervisor::{QuarantineState, TripReason};

/// What the user did not agree to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Unagreed {
    /// Nobody was asked yet about the project the package is installed for.
    Project,
    /// The user does not trust that project.
    ProjectDenied,
    /// The code it runs, as it is installed now.
    Code,
}

/// What keeps a package from running that is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Held {
    /// Its code broke engines.
    ///
    /// OPEN (WATCHER, cut A commit 3): the released client also holds back a plugin that was still loading when the
    /// last run ended (`incompleteStart` of `host-code-supervisor.ts`). It belongs here as one more way to be broken,
    /// once it is on record that a run ended as planned: without that every quit would be put down to a plugin.
    Broken(TripReason),
    Unagreed(Unagreed),
}

/// Whether what the user decided about its project and its code, and what that did to engines, lets a package run.
pub const fn allowed(
    trust: ProjectTrustState,
    code: McpSkillConsentState,
    quarantine: QuarantineState,
) -> Result<(), Held> {
    if let QuarantineState::Tripped { reason, .. } = quarantine {
        return Err(Held::Broken(reason));
    }
    match (trust, code) {
        (ProjectTrustState::Undecided, _) => Err(Held::Unagreed(Unagreed::Project)),
        (ProjectTrustState::Denied, _) => Err(Held::Unagreed(Unagreed::ProjectDenied)),
        (_, McpSkillConsentState::Pending | McpSkillConsentState::Denied) => Err(Held::Unagreed(Unagreed::Code)),
        _ => Ok(()),
    }
}

/// What a connector waits for before it may run, in the order the user is asked for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ConnectorWait {
    Key,
    SignIn,
}

/// Whether something works, by what the engine says that runs now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Works {
    /// It said nothing of it as it is now, or none runs.
    Unseen,
    /// It was told of it and has not taken it up yet.
    Loading,
    /// It could not take it up as it is now, and works by what was there before.
    NotLoaded,
    /// Its service wants the user to sign in.
    NeedsSignIn,
    Failed(Option<ConnectorFailure>),
    Yes,
}

impl Works {
    /// The order the user has to know of them in: what they have to do something about, then what is worst off. One
    /// nobody saw keeps the others from being called working.
    pub(crate) const fn rank(&self) -> u8 {
        match self {
            Self::NeedsSignIn => 0,
            Self::NotLoaded => 1,
            Self::Loading => 2,
            Self::Failed(_) => 3,
            Self::Unseen => 4,
            Self::Yes => 5,
        }
    }

    /// What it failed at, where anybody knows that.
    pub const fn failure(self) -> Option<ConnectorFailure> {
        if let Self::Failed(failure) = self { failure } else { None }
    }

    /// A connector of which one engine `said` this in the folders it runs it in: the worst of it, where it says
    /// anything.
    pub fn of_folders(said: impl IntoIterator<Item = Self>) -> Self {
        said.into_iter().filter(|works| *works != Self::Unseen).min_by_key(Self::rank).unwrap_or(Self::Unseen)
    }

    /// A package of which the engine that runs `read` what is installed, and whose `parts` that are on it said this
    /// of. A part that only has to be read has no word of its own.
    pub fn of_package(read: Self, parts: impl IntoIterator<Item = Option<Self>>) -> Self {
        let on_its_way = matches!(read, Self::Loading | Self::NotLoaded).then_some(read);
        let parts = parts.into_iter().map(|part| part.unwrap_or(read));
        parts.chain(on_its_way).min_by_key(Self::rank).unwrap_or(Self::Unseen)
    }
}

impl From<Verdict> for Works {
    fn from(verdict: Verdict) -> Self {
        match verdict {
            Verdict::Healthy => Self::Yes,
            Verdict::Failed(failure) => Self::Failed(failure),
            Verdict::NeedsAuth => Self::NeedsSignIn,
            Verdict::Unknown => Self::Unseen,
        }
    }
}

/// What an engine said of one part of a package.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Seen {
    /// The engine that said it; `None` when another took its place meanwhile and nobody knows which of them did.
    pub by: Option<EngineGeneration>,
    /// What it said it of.
    pub revision: Sha256Digest,
    pub works: Works,
}

impl Seen {
    /// Whether that was said of the part as it is at `revision`, by the engine `present` that runs, or before any did.
    pub fn is_of(&self, present: Option<EngineGeneration>, revision: &Sha256Digest) -> bool {
        self.by == present && self.revision == *revision
    }

    /// What that says of the part as it is at `revision`, with the engine `present` running.
    pub fn now(&self, present: Option<EngineGeneration>, revision: &Sha256Digest) -> Works {
        if present.is_some() && self.is_of(present, revision) { self.works } else { Works::Unseen }
    }

    /// Whether this is to be kept where `before` was said, with the engine `present` running: what another engine says
    /// takes nothing from what that one said.
    pub fn takes_over(&self, before: Option<&Self>, present: Option<EngineGeneration>) -> bool {
        self.works != Works::Unseen && (self.by == present || before.is_none_or(|before| before.by != present))
    }
}

impl From<&ConnectorNeeds> for ConnectorWait {
    /// What a connector that has to be given `needs` waits for first: a key, unless a sign-in is all it takes.
    fn from(needs: &ConnectorNeeds) -> Self {
        if needs.login.is_some() && needs.secrets.is_empty() { Self::SignIn } else { Self::Key }
    }
}

/// The facts about one installed package.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Standing {
    pub is_on: bool,
    pub allowed: Result<(), Held>,
    /// What the first of its connectors that waits does so for: a key comes before a sign-in.
    pub waits: Option<ConnectorWait>,
    /// The user signed in with a service of it.
    pub is_signed_in: bool,
    pub works: Works,
}

/// How a package is, in the one word every reader shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PackageRuntimeState {
    Disabled,
    Quarantined(TripReason),
    NeedsConsent(Unagreed),
    NeedsAuth(ConnectorWait),
    /// The engine that runs has not loaded it yet as it is installed now.
    PendingReload,
    /// That engine could not.
    NotLoaded,
    /// A connector of it does not work.
    Failed,
    /// It may run, and nothing is known against it. No engine that runs said that it works.
    Active,
    Works,
}

/// What keeps a package that is on from working, as the user is told of it (`extension-status-projection.ts`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PackageTrouble {
    NeedsKey,
    NeedsSignIn,
    /// Its host code failed again and again and is not started any more.
    Paused,
    /// It is signed in, and its connector does not answer.
    Disconnected,
    Failed,
}

impl Standing {
    /// How a part of a package that stands so does that is no connector, and so waits for nothing by itself: the engine
    /// that runs `read` what is installed, and `said` this of the part.
    pub fn of_part(self, read: Works, said: Option<Works>) -> Self {
        Self { waits: None, is_signed_in: false, works: Works::of_package(read, [said]), ..self }
    }

    /// The same of a part that is on by itself or off.
    pub const fn if_on(self, is_on: bool) -> Self {
        Self { is_on: self.is_on && is_on, ..self }
    }

    /// Whether engines may have it. One that waits for a key or a sign-in is among those: what of it does not wait
    /// is there, and its service is asked for the sign-in. So is one that does not work, which no other than an
    /// engine that has it can tell.
    pub const fn may_run(&self) -> bool {
        self.is_on && self.allowed.is_ok()
    }

    /// What the user has to do before it goes on, whatever else is up with it.
    pub const fn needs(&self) -> Option<ConnectorWait> {
        match (self.waits, self.works) {
            (None, Works::NeedsSignIn) => Some(ConnectorWait::SignIn),
            (waits, _) => waits,
        }
    }

    pub const fn state(&self) -> PackageRuntimeState {
        if !self.is_on {
            return PackageRuntimeState::Disabled;
        }
        match self.allowed {
            Err(Held::Broken(reason)) => return PackageRuntimeState::Quarantined(reason),
            Err(Held::Unagreed(what)) => return PackageRuntimeState::NeedsConsent(what),
            Ok(()) => {}
        }
        if let Some(wait) = self.needs() {
            return PackageRuntimeState::NeedsAuth(wait);
        }
        match self.works {
            Works::NotLoaded => PackageRuntimeState::NotLoaded,
            Works::Loading => PackageRuntimeState::PendingReload,
            Works::Failed(_) => PackageRuntimeState::Failed,
            Works::Unseen | Works::NeedsSignIn => PackageRuntimeState::Active,
            Works::Yes => PackageRuntimeState::Works,
        }
    }

    pub const fn trouble(&self) -> Option<PackageTrouble> {
        Some(match self.state() {
            PackageRuntimeState::Quarantined(_) => PackageTrouble::Paused,
            PackageRuntimeState::NeedsConsent(_) => PackageTrouble::Failed,
            PackageRuntimeState::NeedsAuth(ConnectorWait::Key) => PackageTrouble::NeedsKey,
            PackageRuntimeState::NeedsAuth(ConnectorWait::SignIn) => PackageTrouble::NeedsSignIn,
            PackageRuntimeState::Failed if self.is_signed_in => PackageTrouble::Disconnected,
            PackageRuntimeState::Failed => PackageTrouble::Failed,
            // One that is not loaded is said on every page there is something of it.
            PackageRuntimeState::Disabled
            | PackageRuntimeState::PendingReload
            | PackageRuntimeState::NotLoaded
            | PackageRuntimeState::Active
            | PackageRuntimeState::Works => return None,
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::primitives::UtcTimestamp;

    use super::*;
    use crate::definition::LoginNeed;

    const TRIPPED: QuarantineState = QuarantineState::Tripped {
        reason: TripReason::RepeatedCrashThreshold,
        tripped_at: UtcTimestamp::from_epoch_millis(1),
        attempts: 2,
    };

    #[test]
    fn a_package_runs_once_the_user_agreed_to_all_of_it_and_while_its_code_breaks_nothing() {
        use McpSkillConsentState as Code;
        use ProjectTrustState as Trust;
        let clear = QuarantineState::Clear;
        for (trust, code, quarantine, wanted) in [
            (Trust::NotRequired, Code::NotRequired, clear, Ok(())),
            (Trust::Trusted, Code::Granted, clear, Ok(())),
            (Trust::Undecided, Code::NotRequired, clear, Err(Held::Unagreed(Unagreed::Project))),
            (Trust::Undecided, Code::Pending, clear, Err(Held::Unagreed(Unagreed::Project))),
            (Trust::Denied, Code::Granted, clear, Err(Held::Unagreed(Unagreed::ProjectDenied))),
            // To trust a project is no consent to the code of a package.
            (Trust::Trusted, Code::Pending, clear, Err(Held::Unagreed(Unagreed::Code))),
            (Trust::NotRequired, Code::Denied, clear, Err(Held::Unagreed(Unagreed::Code))),
            (Trust::Undecided, Code::Pending, TRIPPED, Err(Held::Broken(TripReason::RepeatedCrashThreshold))),
        ] {
            assert_eq!(allowed(trust, code, quarantine), wanted, "{trust:?} {code:?} {quarantine:?}");
        }
    }

    #[test]
    fn only_what_failed_has_failed_at_something() {
        let failed = Works::Failed(Some(ConnectorFailure::NothingServes));
        assert_eq!(failed.failure(), Some(ConnectorFailure::NothingServes));
        for works in [Works::Failed(None), Works::Yes, Works::NeedsSignIn, Works::NotLoaded, Works::Unseen] {
            assert_eq!(works.failure(), None, "{works:?}");
        }
    }

    #[test]
    fn a_connector_waits_for_its_keys_before_it_waits_for_a_sign_in() {
        let login =
            || Some(LoginNeed { service_id: String::from("notes"), server_url: String::from("https://notes.example") });
        let needs =
            |keys: &[&str], login| ConnectorNeeds { secrets: keys.iter().map(ToString::to_string).collect(), login };
        assert_eq!(ConnectorWait::from(&needs(&[], login())), ConnectorWait::SignIn);
        assert_eq!(ConnectorWait::from(&needs(&["token"], None)), ConnectorWait::Key);
        assert_eq!(ConnectorWait::from(&needs(&["token"], login())), ConnectorWait::Key);
    }

    #[test]
    fn only_the_engine_that_runs_says_that_something_works_and_only_of_what_is_installed() {
        let (engine, revision) = (EngineGeneration::new, |name: &str| Sha256Digest::hash_bytes(name.as_bytes()));
        let seen = Seen { by: Some(engine(2)), revision: revision("now"), works: Works::Yes };
        let failed = Seen { works: Works::Failed(None), ..seen };
        assert_eq!(seen.now(Some(engine(2)), &revision("now")), Works::Yes);
        for (present, installed) in [(Some(3), "now"), (Some(1), "now"), (None, "now"), (Some(2), "later")] {
            for seen in [seen, failed] {
                let now = seen.now(present.map(engine), &revision(installed));
                assert_eq!(now, Works::Unseen, "{present:?} {installed} {seen:?}");
            }
        }
        let unknown = Seen { by: None, ..seen };
        assert_eq!(unknown.now(None, &revision("now")), Works::Unseen, "nobody knows who said it");

        // An engine that works for an automation at the same time.
        let other = Seen { by: Some(engine(3)), ..failed };
        assert!(!other.takes_over(Some(&seen), Some(engine(2))));
        assert!(other.takes_over(Some(&seen), Some(engine(3))), "it took the place of the other");
        assert!(failed.takes_over(Some(&seen), Some(engine(2))) && other.takes_over(None, Some(engine(2))));
        assert!(!Seen { works: Works::Unseen, ..seen }.takes_over(None, Some(engine(2))));
    }

    #[test]
    fn a_package_works_when_everything_of_it_does_that_is_on() {
        let failed = Works::Failed(None);
        for (read, parts, wanted) in [
            (Works::Yes, vec![None, None], Works::Yes),
            (Works::Yes, vec![None, Some(Works::Yes)], Works::Yes),
            (Works::Yes, vec![Some(Works::Yes), Some(Works::Unseen)], Works::Unseen),
            // A connector that answered needs nobody to have read the package again.
            (Works::Unseen, vec![Some(Works::Yes)], Works::Yes),
            (Works::Unseen, vec![Some(Works::Yes), None], Works::Unseen),
            (Works::Loading, vec![Some(Works::Yes)], Works::Loading),
            (Works::NotLoaded, vec![Some(failed)], Works::NotLoaded),
            (Works::Yes, vec![Some(Works::Yes), Some(failed), Some(Works::Unseen)], failed),
            (Works::Loading, vec![Some(Works::NeedsSignIn)], Works::NeedsSignIn),
            (Works::Yes, vec![], Works::Unseen),
        ] {
            assert_eq!(Works::of_package(read, parts.clone()), wanted, "{read:?} {parts:?}");
        }
    }

    #[test]
    fn a_part_of_a_package_is_allowed_as_that_is_and_works_and_is_on_by_itself() {
        let failed = Works::Failed(None);
        let package = Standing {
            is_on: true,
            allowed: Err(Held::Unagreed(Unagreed::Code)),
            waits: Some(ConnectorWait::Key),
            is_signed_in: true,
            works: failed,
        };
        for (read, said, works) in [
            // One that only has to be read works once the package was.
            (Works::Yes, None, Works::Yes),
            (Works::Unseen, None, Works::Unseen),
            (Works::NotLoaded, None, Works::NotLoaded),
            (Works::Yes, Some(failed), failed),
            (Works::Yes, Some(Works::Unseen), Works::Unseen),
        ] {
            let part = package.of_part(read, said);
            assert_eq!(part, Standing { waits: None, is_signed_in: false, works, ..package }, "{read:?} {said:?}");
        }
        let is_on = |package_is_on, part_is_on| Standing { is_on: package_is_on, ..package }.if_on(part_is_on).is_on;
        assert_eq!([is_on(true, true), is_on(true, false), is_on(false, true)], [true, false, false]);
    }

    #[test]
    fn every_reader_has_the_same_word_for_the_four_facts() {
        use PackageRuntimeState as State;
        let works = Standing { is_on: true, allowed: Ok(()), waits: None, is_signed_in: false, works: Works::Yes };
        let broken = Err(Held::Broken(TripReason::ImportCrash));
        let asks = |what| Standing { allowed: Err(Held::Unagreed(what)), ..works };
        let waits = |waits| Standing { waits: Some(waits), works: Works::Failed(None), ..works };
        let is = |now| Standing { works: now, ..works };
        for (standing, state, trouble, may_run) in [
            (works, State::Works, None, true),
            (is(Works::Unseen), State::Active, None, true),
            (is(Works::Loading), State::PendingReload, None, true),
            (is(Works::NotLoaded), State::NotLoaded, None, true),
            (is(Works::Failed(None)), State::Failed, Some(PackageTrouble::Failed), true),
            (
                Standing { is_signed_in: true, ..is(Works::Failed(None)) },
                State::Failed,
                Some(PackageTrouble::Disconnected),
                true,
            ),
            (is(Works::NeedsSignIn), State::NeedsAuth(ConnectorWait::SignIn), Some(PackageTrouble::NeedsSignIn), true),
            (waits(ConnectorWait::Key), State::NeedsAuth(ConnectorWait::Key), Some(PackageTrouble::NeedsKey), true),
            (asks(Unagreed::Project), State::NeedsConsent(Unagreed::Project), Some(PackageTrouble::Failed), false),
            (
                Standing { waits: Some(ConnectorWait::Key), ..asks(Unagreed::Code) },
                State::NeedsConsent(Unagreed::Code),
                Some(PackageTrouble::Failed),
                false,
            ),
            (
                Standing { allowed: broken, ..works },
                State::Quarantined(TripReason::ImportCrash),
                Some(PackageTrouble::Paused),
                false,
            ),
            // One that is off is said to be off and nothing else.
            (Standing { is_on: false, allowed: broken, ..works }, State::Disabled, None, false),
        ] {
            assert_eq!((standing.state(), standing.trouble()), (state, trouble), "{standing:?}");
            assert_eq!(standing.may_run(), may_run, "{standing:?}");
        }
    }
}
