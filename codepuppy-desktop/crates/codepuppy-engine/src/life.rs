//! What follows when something is wrong with the engine of the conversations (ADR-059, design §4.9), decided in one
//! place. Whoever starts, hears, ends or loses an engine says so ([`Life::take`]). Whoever is about to use one asks what
//! follows ([`Life::next`]), and so does the host every few seconds. No clock, no thread and no port is in here: the
//! registry of the host carries it out, as it alone knows whether something still holds the engine.

use std::collections::BTreeSet;
use std::time::Duration;

use codepuppy_contracts::entities::EngineGeneration;
use codepuppy_contracts::ports::MonotonicInstant;

use crate::sidecar_wire::PluginRefusal;

/// How long after each loss in a row the next start is, as in the released client (`sidecar-self-heal.ts`).
const PAUSES: [Duration; 5] = [
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
    Duration::from_secs(8),
    Duration::from_secs(16),
];
/// An engine that ran for so long came back for good: what happens to it later begins another row.
const STEADY: Duration = Duration::from_secs(60);
/// How long an engine with code of a plugin in it may say nothing, as in the released client (`HOST_CODE_TIMING`).
const SILENT_IN_A_PLUGIN: Duration = Duration::from_secs(30);
/// How long one without it may say nothing, whatever it works on.
const SILENT: Duration = Duration::from_secs(120);
/// How long nothing is expected of an engine after the computer woke, or the host stood still itself.
const GRACE: Duration = Duration::from_secs(30);

/// What an engine that runs can be behind in: it has it from its start, or could not take it up since.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Aspect {
    /// Whom it works for, where it calls models and with which keys of the user.
    Account,
    /// The folders it writes in: one the user took back is still open.
    Folders,
    /// The projects of the user: one that was closed is still open.
    Projects,
    /// The code of the packages, and what else changed about them that it could not load.
    Packages,
    /// The files it reads as it starts: the user's configuration, their endpoints and the lists of models.
    Files,
}

impl Aspect {
    /// Whether `need` goes by it. What only reads needs nothing of what changed in the files, and what runs inside the
    /// fence goes by nothing but the fence.
    const fn matters_for(self, need: Need) -> bool {
        match need {
            Need::Nobody | Need::InTheFence => matches!(self, Self::Folders),
            Need::Look => !matches!(self, Self::Files),
            Need::Turn => true,
        }
    }

    /// Whether work begins on an engine that is behind in it, while something else still runs there. In the others the
    /// user no longer allows what it would do.
    const fn lets_work_begin(self) -> bool {
        matches!(self, Self::Projects | Self::Packages | Self::Files)
    }
}

/// What somebody is about to do with the engine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Need {
    /// Nothing: the host looks after it.
    Nobody,
    /// Something is asked of it that begins no turn.
    Look,
    /// Something is run inside its fence.
    InTheFence,
    /// A turn begins, of the user or of an automation.
    Turn,
}

/// What happened. A fact about an engine changes nothing any more once another was started, and nothing but
/// [`Self::Missed`] does once it ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fact {
    /// Its start began. It reads what there is now.
    Starts(EngineGeneration),
    /// It runs, and whoever waited for it has it from now on.
    Started(EngineGeneration),
    /// Its start came to nothing.
    NotStarted(EngineGeneration),
    /// All it is behind in now.
    Behind(EngineGeneration, BTreeSet<Aspect>),
    /// It took up what it can of a change about the packages, which it does while nothing runs in it. The rest only
    /// another one has.
    Waits(EngineGeneration),
    /// It gave a sign of life, and says which plugins it would not load. One that never gives any is not judged by it.
    Heard(EngineGeneration, Vec<PluginRefusal>),
    /// The host looks after it, as every few seconds, and says whether it `runs_code` of a plugin.
    Looked { engine: EngineGeneration, runs_code: bool },
    /// Whoever watches the plugins says that the code of one does not come back.
    Hangs(EngineGeneration),
    /// The host has it end because that [follows](Next::Now).
    Replaced(EngineGeneration),
    /// The host has it end for a reason of its own: nobody needed it for long, the user pressed for that, signed out or
    /// removed everything, or the application ends.
    LetGo(EngineGeneration),
    /// It ended without being asked to.
    Ended(EngineGeneration),
    /// None came up when one was to [come by itself](Next::BringBack).
    NotBroughtBack,
    /// A chat ran on it as it ended, so another one is needed though nobody asks for it. One that ended without being
    /// asked to is always missed.
    Missed(EngineGeneration),
    /// Nobody waits any more for what the one that is gone was at: the chats were removed.
    NotMissed,
    /// The computer goes to sleep.
    Slept,
    /// The computer woke.
    Woke,
}

/// What follows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    /// The engine is as it should be, or it starts.
    Keep,
    /// Another one takes its place once nothing runs in it. Until then it `takes_work`, or what is about to begin waits.
    WhenIdle { takes_work: bool },
    /// It ends now, whatever runs in it.
    Now,
    /// None runs and one is needed: it starts by itself after so long.
    BringBack(Duration),
    /// None runs. One starts when somebody asks for it.
    UntilUsed,
    /// So many were lost in a row that none starts by itself any more. The next press begins anew.
    GiveUp,
}

/// How an engine ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    /// The host had it end.
    Planned,
    /// By itself.
    Broke,
    /// The host had to end it, as nothing came from it any more.
    Silent,
    /// It never ran.
    NotStarted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Starts,
    Runs,
    Ended(End),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Engine {
    generation: EngineGeneration,
    stage: Stage,
    behind: BTreeSet<Aspect>,
    waits: bool,
    hangs: bool,
    runs_code: bool,
    /// Its last sign of life, or the later moment from which on its silence counts.
    heard: Option<MonotonicInstant>,
    looked: Option<MonotonicInstant>,
    refused: Vec<PluginRefusal>,
}

impl Engine {
    const fn starts(generation: EngineGeneration) -> Self {
        Self {
            generation,
            stage: Stage::Starts,
            behind: BTreeSet::new(),
            waits: false,
            hangs: false,
            runs_code: false,
            heard: None,
            looked: None,
            refused: Vec::new(),
        }
    }

    const fn is_there(&self) -> bool {
        !matches!(self.stage, Stage::Ended(_))
    }

    /// Whether nothing came from it for too long. What keeps it from that while it starts, its start has a limit for.
    fn is_silent(&self, now: MonotonicInstant) -> bool {
        let limit = if self.runs_code { SILENT_IN_A_PLUGIN } else { SILENT };
        self.stage == Stage::Runs && self.heard.is_some_and(|heard| has_passed(heard, limit, now))
    }

    fn next(&self, need: Need) -> Next {
        let takes_work = self.behind.iter().all(|aspect| aspect.lets_work_begin());
        let matters = self.behind.iter().any(|aspect| aspect.matters_for(need));
        match self.stage {
            // Nobody was given it yet.
            Stage::Starts if !takes_work => Next::Now,
            // The page of the packages waits for another one, whoever else needs none.
            Stage::Runs if matters || self.waits && need == Need::Nobody => Next::WhenIdle { takes_work },
            _ => Next::Keep,
        }
    }
}

/// How it is with the engine of the conversations.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Life {
    /// The one that was started last, whatever became of it.
    engine: Option<Engine>,
    is_missed: bool,
    is_asleep: bool,
    restarts: Restarts,
}

impl Life {
    /// The only way it changes.
    pub fn take(&mut self, fact: Fact, now: MonotonicInstant) {
        match fact {
            Fact::Starts(generation) => {
                if self.engine.as_ref().is_none_or(|last| last.generation < generation) {
                    self.engine = Some(Engine::starts(generation));
                }
            }
            Fact::Started(generation) => {
                if let Some(engine) = self.present(generation).filter(|engine| engine.stage == Stage::Starts) {
                    engine.stage = Stage::Runs;
                    engine.heard = engine.heard.map(|heard| heard.max(now));
                    self.is_missed = false;
                    self.restarts.runs(now);
                }
            }
            Fact::NotStarted(generation) => self.ends(generation, End::NotStarted, now),
            Fact::Behind(generation, aspects) => {
                if let Some(engine) = self.present(generation) {
                    engine.behind = aspects;
                }
            }
            Fact::Waits(generation) => {
                if let Some(engine) = self.present(generation) {
                    engine.waits = true;
                }
            }
            Fact::Heard(generation, refused) => {
                if let Some(engine) = self.present(generation) {
                    engine.heard = engine.heard.max(Some(now));
                    engine.refused = refused;
                }
            }
            Fact::Looked { engine: generation, runs_code } => {
                let Some(engine) = self.present(generation) else { return };
                engine.runs_code = runs_code;
                // Whatever was said while the host stood still, it could not hear.
                if engine.looked.replace(now).is_some_and(|before| has_passed(before, GRACE, now)) {
                    self.wakes(now);
                }
            }
            Fact::Hangs(generation) => {
                if let Some(engine) = self.present(generation) {
                    engine.hangs = true;
                }
            }
            Fact::Replaced(generation) => {
                self.is_missed |= self.present(generation).is_some_and(|engine| engine.waits);
                let end = if self.stands(now) { End::Silent } else { End::Planned };
                self.ends(generation, end, now);
            }
            Fact::LetGo(generation) => self.ends(generation, End::Planned, now),
            Fact::Ended(generation) => self.ends(generation, End::Broke, now),
            Fact::NotBroughtBack => self.restarts.lost(now),
            Fact::Missed(generation) => {
                self.is_missed |= matches!(self.latest(), Some((last, Some(_))) if last == generation);
            }
            Fact::NotMissed => self.is_missed = false,
            Fact::Slept => self.is_asleep = true,
            Fact::Woke => self.wakes(now),
        }
    }

    /// What follows from all that for `need`. It changes nothing.
    pub fn next(&self, need: Need, now: MonotonicInstant) -> Next {
        match self.engine.as_ref().filter(|engine| engine.is_there()) {
            Some(_) if self.stands(now) => Next::Now,
            Some(engine) => engine.next(need),
            // Whoever needs one gets one, whatever became of those before it.
            None if need != Need::Nobody => Next::UntilUsed,
            None => match self.restarts.left(now) {
                None => Next::GiveUp,
                Some(left) if self.is_missed => Next::BringBack(left),
                Some(_) => Next::UntilUsed,
            },
        }
    }

    /// The engine that was started last, and how it ended if it has.
    pub fn latest(&self) -> Option<(EngineGeneration, Option<End>)> {
        self.engine.as_ref().map(|engine| {
            let Stage::Ended(end) = engine.stage else { return (engine.generation, None) };
            (engine.generation, Some(end))
        })
    }

    /// The plugins the engine that was started last would not load, as it said last.
    pub fn refused(&self) -> &[PluginRefusal] {
        self.engine.as_ref().map_or(&[], |engine| &engine.refused)
    }

    fn present(&mut self, generation: EngineGeneration) -> Option<&mut Engine> {
        self.engine.as_mut().filter(|engine| engine.generation == generation && engine.is_there())
    }

    /// Whether nothing comes from the engine any more.
    fn stands(&self, now: MonotonicInstant) -> bool {
        self.engine.as_ref().is_some_and(|engine| engine.hangs || !self.is_asleep && engine.is_silent(now))
    }

    fn ends(&mut self, generation: EngineGeneration, end: End, now: MonotonicInstant) {
        let Some(engine) = self.present(generation) else { return };
        engine.stage = Stage::Ended(end);
        if matches!(end, End::Broke | End::Silent) {
            self.is_missed = true;
            self.restarts.lost(now);
        }
    }

    /// Its silence counts from a while after `now` on.
    fn wakes(&mut self, now: MonotonicInstant) {
        self.is_asleep = false;
        let nanos = u64::try_from(GRACE.as_nanos()).unwrap_or(u64::MAX);
        let from = MonotonicInstant::from_nanos(now.nanos().saturating_add(nanos));
        if let Some(heard) = self.engine.as_mut().and_then(|engine| engine.heard.as_mut()) {
            *heard = from.max(*heard);
        }
    }
}

/// The losses in a row: engines that ended by themselves, and starts nobody pressed for that came to nothing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Restarts {
    losses: usize,
    /// When the last of them was.
    last: Option<MonotonicInstant>,
    /// Since when the engine runs, until it is lost.
    since: Option<MonotonicInstant>,
}

impl Restarts {
    /// An engine runs, whoever asked for it.
    pub const fn runs(&mut self, now: MonotonicInstant) {
        if self.have_failed() {
            // None was started any more by itself, so somebody asked for this one.
            self.losses = 0;
        }
        self.since = Some(now);
    }

    /// The engine ended by itself, or did not start.
    pub fn lost(&mut self, now: MonotonicInstant) {
        if self.since.take().is_some_and(|since| has_passed(since, STEADY, now)) {
            self.losses = 0;
        }
        self.losses = self.losses.saturating_add(1);
        self.last = Some(now);
    }

    /// How long after `now` an engine that is needed may be started: at once when nothing was wrong with the last one,
    /// and `None` when so many were lost in a row that none is until somebody presses for one.
    fn left(&self, now: MonotonicInstant) -> Option<Duration> {
        let Some(last) = self.last.filter(|_| self.losses > 0) else { return Some(Duration::ZERO) };
        let pause = PAUSES.get(self.losses - 1)?;
        Some(pause.saturating_sub(Duration::from_nanos(now.saturating_elapsed_since(last))))
    }

    /// Whether an engine that is needed at `now` may be started.
    pub fn is_due(&self, now: MonotonicInstant) -> bool {
        self.left(now).is_some_and(|left| left.is_zero())
    }

    /// Whether so many were lost in a row that none is started any more until somebody presses for one.
    pub const fn have_failed(&self) -> bool {
        self.losses > PAUSES.len()
    }
}

fn has_passed(from: MonotonicInstant, pause: Duration, now: MonotonicInstant) -> bool {
    u128::from(now.saturating_elapsed_since(from)) >= pause.as_nanos()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::entities::PackageId;

    use super::Aspect::{Account, Files, Folders, Packages, Projects};
    use super::Fact::{
        Behind, Ended, Hangs, Heard, LetGo, Looked, Missed, NotBroughtBack, NotMissed, NotStarted, Replaced, Slept,
        Started, Starts, Waits, Woke,
    };
    use super::Need::{InTheFence, Look, Nobody, Turn};
    use super::Next::{BringBack, GiveUp, Keep, Now, UntilUsed, WhenIdle};
    use super::*;
    use crate::sidecar_wire::HostCodeError;

    const NEEDS: [Need; 4] = [Nobody, Look, InTheFence, Turn];
    const NOTHING_BEGINS: Next = WhenIdle { takes_work: false };
    const WORK_BEGINS: Next = WhenIdle { takes_work: true };
    const AT_ONCE: Next = BringBack(Duration::ZERO);
    const AFTER_A_SECOND: Next = BringBack(Duration::from_secs(1));

    const ONE: EngineGeneration = EngineGeneration::new(1);
    const TWO: EngineGeneration = EngineGeneration::new(2);

    const fn at(seconds: u64) -> MonotonicInstant {
        MonotonicInstant::from_nanos(seconds * 1_000_000_000)
    }

    fn after(facts: impl IntoIterator<Item = (u64, Fact)>) -> Life {
        let mut life = Life::default();
        facts.into_iter().for_each(|(second, fact)| life.take(fact, at(second)));
        life
    }

    /// The first engine runs since second 0, and `facts` happened then.
    fn while_one_runs(facts: impl IntoIterator<Item = (u64, Fact)>) -> Life {
        after([(0, Starts(ONE)), (0, Heard(ONE, vec![])), (0, Started(ONE))].into_iter().chain(facts))
    }

    fn behind(aspects: impl IntoIterator<Item = Aspect>) -> Fact {
        Behind(ONE, aspects.into_iter().collect())
    }

    #[test]
    fn an_engine_that_is_as_it_should_be_is_kept_whoever_needs_it() {
        for life in [while_one_runs([]), after([(0, Starts(ONE))]), while_one_runs([(1, behind([]))])] {
            assert!(NEEDS.into_iter().all(|need| life.next(need, at(1)) == Keep), "{life:?}");
        }
        assert!(NEEDS.into_iter().all(|need| Life::default().next(need, at(0)) == UntilUsed), "there is none yet");
    }

    /// The rules of the released client, which are to stay as they are.
    #[test]
    fn what_an_engine_is_behind_in_and_who_needs_it_decide_whether_another_takes_its_place() {
        // For nobody, for a look, inside the fence and for a turn.
        let table = [
            (vec![Account], [Keep, NOTHING_BEGINS, Keep, NOTHING_BEGINS]),
            (vec![Folders], [NOTHING_BEGINS; 4]),
            (vec![Projects], [Keep, WORK_BEGINS, Keep, WORK_BEGINS]),
            (vec![Packages], [Keep, WORK_BEGINS, Keep, WORK_BEGINS]),
            (vec![Files], [Keep, Keep, Keep, WORK_BEGINS]),
            // The one that lets least begin says what happens.
            (vec![Files, Packages, Account], [Keep, NOTHING_BEGINS, Keep, NOTHING_BEGINS]),
            (vec![Projects, Folders], [NOTHING_BEGINS; 4]),
        ];
        for (aspects, expected) in table {
            let life = while_one_runs([(1, behind(aspects.clone()))]);
            assert_eq!(NEEDS.map(|need| life.next(need, at(1))), expected, "{aspects:?}");
            // It took it up, or the user took it back.
            let life = while_one_runs([(1, behind(aspects)), (2, behind([]))]);
            assert_eq!(NEEDS.map(|need| life.next(need, at(2))), [Keep; 4]);
        }
    }

    #[test]
    fn an_engine_nobody_was_given_yet_goes_at_once_where_nobody_could_use_it() {
        for (aspect, expected) in [(Account, Now), (Folders, Now), (Projects, Keep), (Packages, Keep), (Files, Keep)] {
            let life = after([(0, Starts(ONE)), (1, behind([aspect]))]);
            assert!(NEEDS.into_iter().all(|need| life.next(need, at(1)) == expected), "{aspect:?}");
        }
    }

    #[test]
    fn an_engine_that_says_nothing_any_more_ends_and_sooner_where_a_plugin_may_stand_in_it() {
        let look = |second, runs_code| (second, Looked { engine: ONE, runs_code });
        let heard = |second| (second, Heard(ONE, vec![]));
        let table = [
            ("in a plugin, a moment too soon", vec![look(5, true)], 29, Keep),
            ("in a plugin", vec![look(5, true)], 30, Now),
            ("without one, a moment too soon", vec![look(5, false)], 119, Keep),
            ("without one", vec![look(5, false)], 120, Now),
            ("the plugin is gone", vec![look(5, true), look(20, false)], 119, Keep),
            ("it said something", vec![look(5, true), heard(20)], 49, Keep),
            ("and then nothing", vec![look(5, true), heard(20)], 50, Now),
            ("the computer sleeps", vec![look(5, true), (6, Slept)], 999, Keep),
            ("it has just woken", vec![look(5, true), (6, Slept), (99, Woke)], 158, Keep),
            ("it woke long ago", vec![look(5, true), (6, Slept), (99, Woke)], 159, Now),
            ("the host stood still itself", vec![look(5, true), look(40, true)], 99, Keep),
            ("and goes on", vec![look(5, true), look(40, true)], 100, Now),
            ("it says something as the computer woke", vec![look(5, true), (9, Woke), heard(10)], 68, Keep),
            ("a plugin that never finished loading", vec![(5, Hangs(ONE))], 5, Now),
        ];
        for (what, facts, second, expected) in table {
            let life = while_one_runs(facts);
            assert!(NEEDS.into_iter().all(|need| life.next(need, at(second)) == expected), "{what}: {life:?}");
        }
        let starting = after([(0, Starts(ONE)), heard(0), look(5, true)]);
        assert_eq!(starting.next(Nobody, at(999)), Keep, "its start has a limit of its own");
        let mute = after([(0, Starts(ONE)), (0, Started(ONE)), look(5, true)]);
        assert_eq!(mute.next(Nobody, at(999)), Keep, "it never gave a sign");
        let slow = after([(0, Starts(ONE)), heard(0), (90, Started(ONE)), look(95, true)]);
        assert_eq!([119, 120].map(|second| slow.next(Nobody, at(second))), [Keep, Now], "since it runs");
    }

    #[test]
    fn how_an_engine_ended_says_whether_another_comes_by_itself() {
        let packages = [(5, behind([Packages])), (6, Waits(ONE))];
        let hangs = || (5, Hangs(ONE));
        let table = [
            ("it broke", vec![(9, Ended(ONE))], End::Broke, AFTER_A_SECOND),
            ("it was unused, or the user quit", vec![(9, LetGo(ONE))], End::Planned, UntilUsed),
            ("it broke as it was to end", vec![(8, LetGo(ONE)), (9, Ended(ONE))], End::Planned, UntilUsed),
            ("a chat ran on it", vec![(8, LetGo(ONE)), (9, Missed(ONE))], End::Planned, AT_ONCE),
            ("it still ran when that was said", vec![(8, Missed(ONE)), (9, LetGo(ONE))], End::Planned, UntilUsed),
            ("all chats were removed", vec![(8, Ended(ONE)), (9, NotMissed)], End::Broke, UntilUsed),
            ("nothing came from it", vec![hangs(), (9, Replaced(ONE))], End::Silent, AFTER_A_SECOND),
            ("signed out meanwhile", vec![hangs(), (9, LetGo(ONE))], End::Planned, UntilUsed),
            ("it had earlier files", vec![(5, behind([Files])), (9, Replaced(ONE))], End::Planned, UntilUsed),
        ];
        for (what, facts, end, expected) in table {
            let life = while_one_runs(facts);
            assert_eq!(life.latest(), Some((ONE, Some(end))), "{what}");
            assert_eq!(life.next(Nobody, at(9)), expected, "{what}");
            // Whoever asks for one waits for no pause.
            assert!([Look, InTheFence, Turn].into_iter().all(|need| life.next(need, at(9)) == UntilUsed), "{what}");
        }
        // The page of the packages waits for the next one. The host does not see all that runs in an engine, so that one
        // says itself when nothing does.
        let waiting = while_one_runs(packages.clone());
        assert_eq!(NEEDS.map(|need| waiting.next(need, at(6))), [WORK_BEGINS, WORK_BEGINS, Keep, WORK_BEGINS]);
        let left = |fact| while_one_runs(packages.clone().into_iter().chain([(9, fact)])).next(Nobody, at(9));
        assert_eq!([left(Replaced(ONE)), left(LetGo(ONE))], [AT_ONCE, UntilUsed]);

        let came_back = [(7, Ended(ONE)), (8, Starts(TWO)), (8, Started(TWO)), (9, LetGo(TWO))];
        assert_eq!(
            while_one_runs(came_back).next(Nobody, at(9)),
            UntilUsed,
            "the one before it is not missed any more"
        );
        let unborn = after([(8, Starts(ONE)), (9, Ended(ONE)), (9, Started(ONE))]);
        assert_eq!((unborn.latest(), unborn.next(Nobody, at(9))), (Some((ONE, Some(End::Broke))), AFTER_A_SECOND));
    }

    #[test]
    fn six_in_a_row_are_given_up_until_somebody_presses() {
        let mut life = while_one_runs([(100, Ended(ONE))]);
        let mut now = 100;
        let nth = EngineGeneration::new;
        for (losses, pause) in (1..).zip([1, 2, 4, 8, 16]) {
            assert_eq!(life.next(Nobody, at(now)), BringBack(Duration::from_secs(pause)), "after {losses}");
            now += pause;
            assert_eq!(life.next(Nobody, at(now - 1)), AFTER_A_SECOND);
            assert_eq!(life.next(Nobody, at(now)), AT_ONCE);
            // Every other one comes up and breaks, the rest do not come up at all.
            let next = nth(losses + 1);
            life.take(Starts(next), at(now));
            assert_eq!(life.next(Nobody, at(now)), Keep, "one starts already");
            let ends = if losses % 2 == 0 { [Started(next), Ended(next)] } else { [NotStarted(next), NotBroughtBack] };
            ends.into_iter().for_each(|fact| life.take(fact, at(now)));
        }
        assert_eq!(life.next(Nobody, at(9_999)), GiveUp);

        let pressed = |facts: [Fact; 3]| {
            let mut life = life.clone();
            facts.into_iter().for_each(|fact| life.take(fact, at(10_000)));
            life.next(Nobody, at(10_000))
        };
        assert_eq!(pressed([Starts(nth(7)), NotStarted(nth(7)), Missed(nth(7))]), GiveUp, "whoever pressed is told");
        assert_eq!(pressed([Starts(nth(7)), Started(nth(7)), Ended(nth(7))]), AFTER_A_SECOND, "another row begins");
    }

    /// Two may be under way at once: the start of the next does not wait for the last word of the one before it.
    #[test]
    fn what_becomes_of_an_earlier_engine_changes_nothing_any_more() {
        let of_the_first = [
            Starts(ONE),
            Heard(ONE, vec![refusal()]),
            Started(ONE),
            NotStarted(ONE),
            behind([Account]),
            Waits(ONE),
            Hangs(ONE),
            Looked { engine: ONE, runs_code: true },
            Replaced(ONE),
            LetGo(ONE),
            Ended(ONE),
            Missed(ONE),
        ];
        for of_the_second in [vec![Starts(TWO)], vec![Starts(TWO), Started(TWO)], vec![Starts(TWO), LetGo(TWO)]] {
            let mut life = while_one_runs(of_the_second.clone().into_iter().map(|fact| (1, fact)));
            let before = life.clone();
            // Nor does it when the same is said twice.
            for fact in of_the_first.clone().into_iter().chain(of_the_second) {
                life.take(fact.clone(), at(99));
                assert_eq!(life, before, "{fact:?}");
            }
        }
    }

    #[test]
    fn what_an_engine_would_not_load_is_known_until_another_one_starts() {
        let mut life = while_one_runs([(5, Heard(ONE, vec![refusal()]))]);
        assert_eq!((life.refused(), life.next(Turn, at(5))), ([refusal()].as_slice(), Keep));
        life.take(Ended(ONE), at(6));
        assert_eq!(life.refused(), [refusal()], "its page still says why");
        life.take(Starts(TWO), at(7));
        assert_eq!(life.refused(), []);
    }

    fn refusal() -> PluginRefusal {
        PluginRefusal {
            package_id: PackageId::new("com.example.notes").unwrap(),
            scope_key: "user".to_owned(),
            entry_id: "main".to_owned(),
            directory: "/projects/one".to_owned(),
            code: HostCodeError::PolicyDenied,
        }
    }

    #[test]
    fn an_engine_that_keeps_ending_is_started_five_times_and_each_time_later() {
        let mut restarts = Restarts::default();
        assert!(restarts.is_due(at(9)), "nothing is wrong with one that was only let go of");
        restarts.runs(at(10));
        let mut now = 20;
        for pause in [1, 2, 4, 8, 16] {
            restarts.lost(at(now));
            assert!(!restarts.have_failed());
            assert!(!restarts.is_due(at(now + pause - 1)), "{pause} s after the end, not before");
            assert!(restarts.is_due(at(now + pause)));
            // It runs for a moment, or does not come up at all.
            if pause < 4 {
                restarts.runs(at(now + pause));
            }
            now += pause + 1;
        }
        restarts.lost(at(now));
        assert!(restarts.have_failed());
        assert!(!restarts.is_due(at(now + 9_999)), "none is started by itself any more");

        restarts.runs(at(now + 10_000));
        assert!(!restarts.have_failed(), "somebody pressed for one");
        restarts.lost(at(now + 10_005));
        assert!(restarts.is_due(at(now + 10_006)), "another row begins with the shortest pause");
    }

    #[test]
    fn an_engine_that_ran_for_a_minute_came_back() {
        let mut restarts = Restarts::default();
        restarts.runs(at(0));
        restarts.lost(at(5));
        restarts.runs(at(6));
        restarts.lost(at(65));
        assert!(!restarts.is_due(at(66)), "after 59 s it is the second in a row");
        assert!(restarts.is_due(at(67)));
        restarts.runs(at(67));
        restarts.lost(at(127));
        assert!(restarts.is_due(at(128)), "after 60 s it is the first again");
    }
}
