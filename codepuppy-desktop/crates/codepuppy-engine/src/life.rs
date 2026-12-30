//! What follows when something is wrong with the engine of the conversations (ADR-059, design §4.9), decided in one
//! place. Whoever starts, hears, ends or loses an engine says so ([`Life::take`]). Whoever is about to use one asks what
//! follows ([`Life::next`]), and so does the host every few seconds. No clock, no thread and no port is in here: the
//! registry of the host carries it out, as it alone knows whether something still holds the engine.

use std::collections::BTreeSet;
use std::time::Duration;

use codepuppy_contracts::entities::EngineGeneration;
use codepuppy_contracts::ports::MonotonicInstant;
use codepuppy_contracts::primitives::UtcTimestamp;
use codepuppy_extensions::supervisor::TripReason;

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
/// How long somebody waits for an engine before they are told that it does not come, and from when on it is worth to have
/// it started anew, as in the released client (`codepuppy-composer.tsx`).
const LATE: Duration = Duration::from_secs(10);
const STUCK: Duration = Duration::from_secs(30);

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
    pub const ALL: [Self; 5] = [Self::Account, Self::Folders, Self::Projects, Self::Packages, Self::Files];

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

/// What happened. A fact about an engine changes nothing any more once it ended or another was started.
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
    /// It gave a sign of life. One that never gives any is not judged by it.
    Heard(EngineGeneration),
    /// The host looks after it, as every few seconds, and says whether it `runs_code` of a plugin, unless that cannot
    /// be told at this moment.
    Looked { engine: EngineGeneration, runs_code: Option<bool> },
    /// Whoever watches the plugins says that the code of one does not come back.
    Hangs(EngineGeneration),
    /// The host has it end because that [follows](Next::Now) though somebody uses it.
    Replaced(EngineGeneration),
    /// The host has it end for a reason of its own: nobody needed it for long, the user pressed for that, signed out or
    /// removed everything, or the application ends.
    LetGo(EngineGeneration),
    /// It ended without being asked to.
    Ended(EngineGeneration),
    /// One is being asked for to [come by itself](Next::BringBack).
    BringingBack,
    /// Asking for one to [come by itself](Next::BringBack) came back without a running engine.
    NotBroughtBack,
    /// A chat ran on the one that is gone, so another one has to run though nobody asks for it. One that ended without
    /// being asked to is always missed.
    Missed,
    /// Nobody waits any more for what the one that is gone was at: the chats were removed.
    NotMissed,
    /// The user has another one take the place of the one there is, or of the start under way.
    Anew,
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
    /// Where the next one `is_awaited`, it starts then though nobody asks for it.
    WhenIdle { takes_work: bool, is_awaited: bool },
    /// It ends now, whatever runs in it.
    Now,
    /// None runs and one is needed: it starts by itself after so long.
    BringBack(Duration),
    /// None runs. One starts when somebody asks for it.
    UntilUsed,
    /// So many were lost in a row that none starts by itself any more. The next press begins anew.
    GiveUp,
}

/// An engine somebody waits for does not come, or says nothing any more.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Delay {
    pub since: MonotonicInstant,
    /// It takes the place of one that was lost, or that the user [had end](Fact::Anew).
    pub is_another: bool,
    /// It has been so long that the user is offered to have it started anew.
    pub is_stuck: bool,
}

/// The [`Delay`] as the pages say it, with the time of day since when. That is worked out once for each, as the two
/// clocks are never read at the same moment: the pages change only when there is something else to say.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ToldDelay(Option<(Delay, UtcTimestamp)>);

impl ToldDelay {
    /// `delay` is how it is `now`, at that `time_of_day`. Returns whether that is something else than before.
    pub fn follow(&mut self, delay: Option<Delay>, now: MonotonicInstant, time_of_day: UtcTimestamp) -> bool {
        if self.0.map(|(told, _)| told) == delay {
            return false;
        }
        self.0 = delay.map(|delay| {
            let waited = now.saturating_elapsed_since(delay.since) / 1_000_000;
            let since = time_of_day.epoch_millis().saturating_sub(i64::try_from(waited).unwrap_or(i64::MAX));
            (delay, UtcTimestamp::from_epoch_millis(since))
        });
        true
    }

    pub const fn told(&self) -> Option<(Delay, UtcTimestamp)> {
        self.0
    }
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

impl End {
    /// Whether nobody wanted the end of an engine that ran.
    pub const fn is_by_itself(self) -> bool {
        self.breaks_off().is_some()
    }

    /// How it counts against the code of a package that was still in the engine; `None` where somebody wanted it, and for
    /// one that never ran.
    pub const fn breaks_off(self) -> Option<TripReason> {
        match self {
            Self::Broke => Some(TripReason::SidecarUnexpectedExit),
            Self::Silent => Some(TripReason::HeartbeatStall),
            Self::Planned | Self::NotStarted => None,
        }
    }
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
    /// Since when it is waited for.
    due: MonotonicInstant,
    is_another: bool,
}

impl Engine {
    const fn starts(generation: EngineGeneration, due: MonotonicInstant, is_another: bool) -> Self {
        Self {
            generation,
            stage: Stage::Starts,
            behind: BTreeSet::new(),
            waits: false,
            hangs: false,
            runs_code: false,
            heard: None,
            looked: None,
            due,
            is_another,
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
            Stage::Runs if matters || self.waits && need == Need::Nobody => {
                Next::WhenIdle { takes_work, is_awaited: self.waits }
            }
            _ => Next::Keep,
        }
    }
}

/// How it is with the engine of the conversations.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Life {
    /// The one that was started last, whatever became of it.
    engine: Option<Engine>,
    /// One is being asked for to [come by itself](Next::BringBack), before its start has begun.
    bringing_back: bool,
    is_missed: bool,
    /// When the one was lost that is missed, whatever became of those that were to take its place.
    missed_since: Option<MonotonicInstant>,
    /// The user has the next one take the place of the last.
    is_anew: bool,
    is_asleep: bool,
    restarts: Restarts,
}

impl Life {
    /// The only way it changes.
    pub fn take(&mut self, fact: Fact, now: MonotonicInstant) {
        match fact {
            Fact::Starts(generation) => {
                if self.engine.as_ref().is_none_or(|last| last.generation < generation) {
                    let is_another = std::mem::take(&mut self.is_anew) || self.is_missed;
                    self.engine = Some(Engine::starts(generation, self.missed_since.unwrap_or(now), is_another));
                    self.bringing_back = false;
                }
            }
            Fact::Started(generation) => {
                if let Some(engine) = self.present(generation).filter(|engine| engine.stage == Stage::Starts) {
                    engine.stage = Stage::Runs;
                    engine.heard = engine.heard.map(|heard| heard.max(now));
                    (self.is_missed, self.is_anew) = (false, false);
                    self.missed_since = None;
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
            Fact::Heard(generation) => {
                if let Some(engine) = self.present(generation) {
                    engine.heard = engine.heard.max(Some(now));
                }
            }
            Fact::Looked { engine: generation, runs_code } => {
                let Some(engine) = self.present(generation) else { return };
                engine.runs_code = runs_code.unwrap_or(engine.runs_code);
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
                let end = if self.stands(now) { End::Silent } else { End::Planned };
                self.ends(generation, end, now);
            }
            Fact::LetGo(generation) => self.ends(generation, End::Planned, now),
            Fact::Ended(generation) => self.ends(generation, End::Broke, now),
            Fact::BringingBack => {
                if !self.engine.as_ref().is_some_and(Engine::is_there) {
                    self.bringing_back = true;
                }
            }
            Fact::NotBroughtBack => {
                if std::mem::take(&mut self.bringing_back) {
                    self.restarts.lost(now);
                } else if let Some(starting) =
                    self.engine.as_ref().filter(|engine| engine.stage == Stage::Starts).map(|engine| engine.generation)
                {
                    self.ends(starting, End::NotStarted, now);
                }
            }
            // The next one may be on its way already, and come to nothing.
            Fact::Missed => self.is_missed |= !self.engine.as_ref().is_some_and(|engine| engine.stage == Stage::Runs),
            Fact::NotMissed => {
                self.is_missed = false;
                self.missed_since = None;
                self.bringing_back = false;
            }
            Fact::Anew => {
                self.is_anew = true;
                // The time it is waited for begins anew as well.
                self.missed_since = None;
            }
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
            None if need != Need::Nobody || !self.is_missed => Next::UntilUsed,
            None if self.bringing_back => Next::Keep,
            None => self.restarts.left(now).map_or(Next::GiveUp, Next::BringBack),
        }
    }

    /// How it is for whoever waits for the engine. `None` while that is there, or may come in good time.
    pub fn delay(&self, now: MonotonicInstant) -> Option<Delay> {
        let last = self.engine.as_ref();
        let (since, is_another, limit) = match last.map(|engine| (engine, engine.stage)) {
            // The one the user wants instead has yet to begin.
            _ if self.is_anew => return None,
            Some((engine, Stage::Starts)) => (engine.due, engine.is_another, LATE),
            // One that works may say nothing for a moment.
            Some((engine, Stage::Runs)) => (engine.heard.filter(|_| !self.is_asleep)?, false, STUCK),
            _ if self.next(Need::Nobody, now) == Next::GiveUp => return None,
            _ => (self.missed_since?, true, LATE),
        };
        let is_stuck = has_passed(since, STUCK, now);
        has_passed(since, limit, now).then_some(Delay { since, is_another, is_stuck })
    }

    /// The engine that was started last, and how it ended if it has.
    pub fn latest(&self) -> Option<(EngineGeneration, Option<End>)> {
        self.engine.as_ref().map(|engine| {
            let Stage::Ended(end) = engine.stage else { return (engine.generation, None) };
            (engine.generation, Some(end))
        })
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
        let since = match engine.stage {
            Stage::Starts => engine.due,
            _ if end == End::Silent => engine.heard.unwrap_or(now),
            _ => now,
        };
        engine.stage = Stage::Ended(end);
        match end {
            End::Broke | End::Silent => {
                self.is_missed = true;
                self.missed_since.get_or_insert(since);
                self.restarts.lost(now);
            }
            End::NotStarted => self.restarts.lost(now),
            End::Planned => self.restarts.planned(now),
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
struct Restarts {
    losses: usize,
    /// When the last of them was.
    last: Option<MonotonicInstant>,
    /// Since when the engine runs, until it is lost.
    since: Option<MonotonicInstant>,
}

impl Restarts {
    /// An engine runs, whoever asked for it.
    const fn runs(&mut self, now: MonotonicInstant) {
        if self.losses > PAUSES.len() {
            // None was started any more by itself, so somebody asked for this one.
            self.losses = 0;
        }
        self.since = Some(now);
    }

    /// The host ended the engine itself.
    fn planned(&mut self, now: MonotonicInstant) {
        if self.since.take().is_some_and(|since| has_passed(since, STEADY, now)) {
            self.losses = 0;
        }
    }

    /// The engine ended by itself, or did not start.
    fn lost(&mut self, now: MonotonicInstant) {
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
}

fn has_passed(from: MonotonicInstant, pause: Duration, now: MonotonicInstant) -> bool {
    u128::from(now.saturating_elapsed_since(from)) >= pause.as_nanos()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::Aspect::{Account, Files, Folders, Packages, Projects};
    use super::Fact::{
        Anew, Behind, BringingBack, Ended, Hangs, Heard, LetGo, Looked, Missed, NotBroughtBack, NotMissed, NotStarted,
        Replaced, Slept, Started, Starts, Waits, Woke,
    };
    use super::Need::{InTheFence, Look, Nobody, Turn};
    use super::Next::{BringBack, GiveUp, Keep, Now, UntilUsed, WhenIdle};
    use super::*;

    const NEEDS: [Need; 4] = [Nobody, Look, InTheFence, Turn];
    const NOTHING_BEGINS: Next = WhenIdle { takes_work: false, is_awaited: false };
    const WORK_BEGINS: Next = WhenIdle { takes_work: true, is_awaited: false };
    const ANOTHER_IS_AWAITED: Next = WhenIdle { takes_work: true, is_awaited: true };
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
        after([(0, Starts(ONE)), (0, Heard(ONE)), (0, Started(ONE))].into_iter().chain(facts))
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
        let look = |second, runs_code| (second, Looked { engine: ONE, runs_code: Some(runs_code) });
        let no_word_of_plugins = |second| (second, Looked { engine: ONE, runs_code: None });
        let heard = |second| (second, Heard(ONE));
        let table = [
            ("in a plugin, a moment too soon", vec![look(5, true)], 29, Keep),
            ("in a plugin", vec![look(5, true)], 30, Now),
            ("without one, a moment too soon", vec![look(5, false)], 119, Keep),
            ("without one", vec![look(5, false)], 120, Now),
            ("the plugin is gone", vec![look(5, true), look(20, false)], 119, Keep),
            ("it is there as far as anybody knows", vec![look(5, true), no_word_of_plugins(20)], 30, Now),
            ("it said something", vec![look(5, true), heard(20)], 49, Keep),
            ("and then nothing", vec![look(5, true), heard(20)], 50, Now),
            ("the computer sleeps", vec![look(5, true), (6, Slept)], 999, Keep),
            ("it has just woken", vec![look(5, true), (6, Slept), (99, Woke)], 158, Keep),
            ("it woke long ago", vec![look(5, true), (6, Slept), (99, Woke)], 159, Now),
            ("the host stood still itself", vec![look(5, true), look(40, true)], 99, Keep),
            ("whatever it knows of the plugins", vec![look(5, true), no_word_of_plugins(40)], 99, Keep),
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
        let hangs = || (5, Hangs(ONE));
        let table = [
            ("it broke", vec![(9, Ended(ONE))], End::Broke, AFTER_A_SECOND),
            ("it was unused, or the user quit", vec![(9, LetGo(ONE))], End::Planned, UntilUsed),
            ("it broke as it was to end", vec![(8, LetGo(ONE)), (9, Ended(ONE))], End::Planned, UntilUsed),
            ("a chat ran on it", vec![(8, LetGo(ONE)), (9, Missed)], End::Planned, AT_ONCE),
            ("it still ran when that was said", vec![(8, Missed), (9, LetGo(ONE))], End::Planned, UntilUsed),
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
        let waiting = while_one_runs([(5, behind([Packages])), (6, Waits(ONE))]);
        let awaited = [ANOTHER_IS_AWAITED, ANOTHER_IS_AWAITED, Keep, ANOTHER_IS_AWAITED];
        assert_eq!(NEEDS.map(|need| waiting.next(need, at(6))), awaited);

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
            // Refusal without a start, death during start (by one or both paths, before or after poll), and crash.
            let next = nth(losses + 1);
            life.take(BringingBack, at(now));
            assert_eq!(life.next(Nobody, at(now)), Keep, "one is asked for already");
            let attempt: &[Fact] = match losses {
                1 => &[NotBroughtBack],
                2 => &[Starts(next), NotStarted(next), NotBroughtBack],
                3 => &[Starts(next), Ended(next), NotStarted(next), NotBroughtBack],
                4 => &[Starts(next), Started(next), Ended(next), NotBroughtBack],
                _ => &[Starts(next), NotBroughtBack, LetGo(next)],
            };
            attempt.iter().cloned().for_each(|fact| life.take(fact, at(now)));
        }
        assert_eq!(life.next(Nobody, at(9_999)), GiveUp);

        let pressed = |facts: [Fact; 3]| {
            let mut life = life.clone();
            facts.into_iter().for_each(|fact| life.take(fact, at(10_000)));
            life.next(Nobody, at(10_000))
        };
        assert_eq!(pressed([Starts(nth(7)), NotStarted(nth(7)), Missed]), GiveUp, "whoever pressed is told");
        assert_eq!(pressed([Starts(nth(7)), Started(nth(7)), Ended(nth(7))]), AFTER_A_SECOND, "another row begins");
    }

    #[test]
    fn whoever_waits_for_an_engine_hears_since_when_and_may_soon_have_it_started_anew() {
        let starts = |facts: Vec<(u64, Fact)>| after([(0, Starts(ONE))].into_iter().chain(facts));
        let late = |since, is_another| (at(since), is_another);
        let of_the_first = late(0, false);
        // When they are told and when they are offered more, and since when they wait by then.
        let table = [
            ("its start takes its time", starts(vec![]), Some((10, 30, of_the_first))),
            ("it runs", starts(vec![(40, Started(ONE))]), None),
            ("nobody misses it", starts(vec![(5, Started(ONE)), (9, LetGo(ONE))]), None),
            ("its start came to nothing", starts(vec![(9, NotStarted(ONE))]), None),
            ("it is lost", while_one_runs([(9, Ended(ONE))]), Some((19, 39, late(9, true)))),
            (
                "the next ones come to nothing",
                while_one_runs([(9, Ended(ONE)), (10, Starts(TWO)), (12, NotStarted(TWO))]),
                Some((19, 39, late(9, true))),
            ),
            (
                "the next one starts",
                while_one_runs([(9, Ended(ONE)), (10, Starts(TWO))]),
                Some((19, 39, late(9, true))),
            ),
            ("the chats were removed", while_one_runs([(9, Ended(ONE)), (10, NotMissed)]), None),
            ("the user wants another", starts(vec![(35, Anew)]), None),
            (
                "which starts",
                starts(vec![(35, Anew), (36, LetGo(ONE)), (36, Starts(TWO))]),
                Some((46, 66, late(36, true))),
            ),
            (
                "and which runs already, before one is needed again",
                after([(0, Starts(ONE)), (35, Anew), (36, Started(ONE)), (40, LetGo(ONE)), (50, Starts(TWO))]),
                Some((60, 80, late(50, false))),
            ),
            ("it says nothing any more", while_one_runs([(5, Heard(ONE))]), Some((35, 35, late(5, false)))),
            ("the computer sleeps", while_one_runs([(5, Slept)]), None),
            ("and woke", while_one_runs([(5, Slept), (50, Woke)]), Some((110, 110, late(80, false)))),
        ];
        for (what, life, expected) in table {
            let Some((told, offered, (since, is_another))) = expected else {
                assert_eq!(life.delay(at(999)), None, "{what}: {life:?}");
                continue;
            };
            let delay = |is_stuck| Some(Delay { since, is_another, is_stuck });
            assert_eq!(life.delay(at(told - 1)), None, "{what}: {life:?}");
            assert_eq!(life.delay(at(told)), delay(told == offered), "{what}: {life:?}");
            let before = (told != offered).then(|| delay(false)).flatten();
            assert_eq!([offered - 1, offered].map(|second| life.delay(at(second))), [before, delay(true)], "{what}");
        }
        // Once none comes any more by itself, that is what is said, and not how long.
        let mut life = while_one_runs([(0, Ended(ONE))]);
        for nth in (2..=6).map(EngineGeneration::new) {
            assert!(life.delay(at(20)).is_some(), "{life:?}");
            [Starts(nth), NotStarted(nth)].into_iter().for_each(|fact| life.take(fact, at(20)));
        }
        assert_eq!((life.next(Nobody, at(20)), life.delay(at(20))), (GiveUp, None));
    }

    #[test]
    fn the_pages_hear_of_a_delay_once_with_the_time_of_day_it_began() {
        let (mut told, noon) = (ToldDelay::default(), UtcTimestamp::from_epoch_millis(1_765_000_000_000));
        let before_noon = |seconds: i64| UtcTimestamp::from_epoch_millis(noon.epoch_millis() - seconds * 1_000);
        let late = |is_stuck| Delay { since: at(5), is_another: false, is_stuck };
        assert!(!told.follow(None, at(9), noon));
        assert!(told.follow(Some(late(false)), at(17), noon));
        assert_eq!(told.told(), Some((late(false), before_noon(12))));
        // The clocks do not go alike, and no page is drawn anew for that.
        assert!(!told.follow(Some(late(false)), at(20), noon));
        assert_eq!(told.told(), Some((late(false), before_noon(12))));
        assert!(told.follow(Some(late(true)), at(35), noon));
        assert_eq!(told.told(), Some((late(true), before_noon(30))));
        assert!(told.follow(None, at(36), noon));
        assert_eq!(told.told(), None);
    }

    /// The host may hear only as the next one starts already that a chat ran on the one that is gone.
    #[test]
    fn a_chat_that_lost_its_engine_gets_another_until_one_runs() {
        let table = [
            ("the next one does not come up", vec![NotStarted(TWO)], AFTER_A_SECOND),
            ("nobody waits for it any more", vec![LetGo(TWO)], AT_ONCE),
            ("it runs", vec![Started(TWO), LetGo(TWO)], UntilUsed),
            ("it runs and breaks", vec![Started(TWO), Ended(TWO)], AFTER_A_SECOND),
        ];
        let next = |facts: [Fact; 3], then: Vec<Fact>| {
            while_one_runs(facts.into_iter().chain(then).map(|fact| (9, fact))).next(Nobody, at(9))
        };
        for (what, then, expected) in table {
            assert_eq!(next([LetGo(ONE), Starts(TWO), Missed], then), expected, "{what}");
        }
        let late = next([LetGo(ONE), Starts(TWO), Started(TWO)], vec![Missed, LetGo(TWO)]);
        assert_eq!(late, UntilUsed, "the one that ran has read the chat");
    }

    /// Two may be under way at once: the start of the next does not wait for the last word of the one before it.
    #[test]
    fn what_becomes_of_an_earlier_engine_changes_nothing_any_more() {
        let of_the_first = [
            Starts(ONE),
            Heard(ONE),
            Started(ONE),
            NotStarted(ONE),
            behind([Account]),
            Waits(ONE),
            Hangs(ONE),
            Looked { engine: ONE, runs_code: Some(true) },
            Replaced(ONE),
            LetGo(ONE),
            Ended(ONE),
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

    /// Red where an end the host wanted counts against a package that was at work in the engine, which would be switched off
    /// for it, or where one that nobody wanted is not reported as lost.
    #[test]
    fn only_an_engine_that_ran_and_ended_unwanted_is_lost_and_counts_against_what_ran_in_it() {
        let ends = [End::Broke, End::Silent, End::Planned, End::NotStarted];
        assert_eq!(ends.map(End::is_by_itself), [true, true, false, false]);
        let reasons = [Some(TripReason::SidecarUnexpectedExit), Some(TripReason::HeartbeatStall), None, None];
        assert_eq!(ends.map(End::breaks_off), reasons);
    }

    #[test]
    fn an_engine_that_ran_for_a_minute_came_back() {
        let after_the_second = |lost| {
            let facts = [(5, Ended(ONE)), (6, Starts(TWO)), (6, Started(TWO)), (lost, Ended(TWO))];
            while_one_runs(facts).next(Nobody, at(lost))
        };
        assert_eq!(after_the_second(65), BringBack(Duration::from_secs(2)), "after 59 s it is the second in a row");
        assert_eq!(after_the_second(66), AFTER_A_SECOND, "after 60 s it is the first again");
    }
}
