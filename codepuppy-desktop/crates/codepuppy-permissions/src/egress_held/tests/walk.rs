//! Every order of acts on two connections to one address: they come, look what became of them, give up, arrive and end,
//! while time runs out, tiers change, the disk fills up, and the user allows or refuses whichever card he sees, also one
//! that nobody waits for any more, or clears his data. Whatever the order: nothing passes that neither the user nor the
//! tier of that moment let through, a refusal reaches only those its card was shown for, the assistant is told that
//! something waits exactly while it does, and the log holds what passed since the last clear, with what let it pass.

use std::collections::BTreeSet;

use super::*;

/// Eight hold as well, and take half a minute.
const ACTS: usize = 6;
const RUN: [u8; 16] = [3; 16];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Act {
    Comes(usize),
    Looks(usize),
    HangsUp(usize),
    /// Its name was looked up: it goes where it leads.
    Arrives(usize),
    /// It is known what became of it.
    Ends(usize),
    TimeRunsOut,
    /// All that runs is of this chat, which works under a tier that does not ask. `None`: somebody asks.
    Vouches(Option<u8>),
    Allows(usize),
    AllowsForGood(usize),
    Denies(usize),
    NextEngine,
    DiskFills(bool),
    Clears,
}

/// Where a connection stands.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Stands {
    Away,
    Waits {
        card: usize,
        since: MonotonicInstant,
    },
    /// The user let it through.
    Allowed,
    /// This chat did, after so many clears.
    Vouched(u8, Vouched, usize),
    /// It went there after so many clears, and is in the log by this number.
    UnderWay(u64, usize),
    Over,
}

/// A card as it was asked for: what the user said to it, and what became of the last that waited for it.
#[derive(Clone, Debug)]
struct Card {
    request: ApprovalRequestId,
    engine: EgressProxyIdentity,
    answer: Option<(bool, MonotonicInstant)>,
    has_passed: bool,
    is_cleared: bool,
}

#[derive(Clone)]
struct Moment {
    state: EgressState,
    /// How long it goes on, in milliseconds.
    age: u32,
    engine: EgressProxyIdentity,
    vouches: Option<u8>,
    allowed: Option<MonotonicInstant>,
    cards: Vec<Card>,
    connections: [Stands; 2],
    /// What the assistant heard last of each card.
    told: BTreeMap<ApprovalRequestId, EgressWord>,
    is_shown: bool,
    clears: usize,
    is_full: bool,
    /// The log on the disk, and what the settings ought to list.
    disk: Vec<EgressLogRecord>,
    log: Vec<EgressLogRecord>,
    numbers: BTreeSet<u64>,
}

fn api() -> EgressDestination {
    dest("api.example.com", 443)
}

/// The sites as they are on disk once the user allowed this one for good.
fn with_site(clock: &ManualClock) -> EgressSitesDocument {
    let mut sites = EgressSitesDocument::default();
    sites.remember(EgressSite::of(api().host()).unwrap(), SavedAt::from_utc(clock.now_utc()));
    sites
}

fn basis(chat: u8) -> EgressPassBasis {
    let directory = CanonicalDirectory::new("/work").unwrap();
    let session = SessionId::new(format!("ses_{chat}")).unwrap();
    let session = EgressSessionRef { generation: 1, session, directory };
    EgressPassBasis::new(vec![EgressPassSession { session, tier: EgressPassTier::Allow }], u64::from(chat)).unwrap()
}

impl Moment {
    fn new(is_shown: bool) -> Self {
        let mut state = EgressState::default();
        assert_eq!(state.register_proxy(F1), Ok(0));
        let mut first = Self {
            state,
            age: 0,
            engine: F1,
            vouches: None,
            allowed: None,
            cards: Vec::new(),
            connections: [Stands::Away, Stands::Away],
            told: BTreeMap::new(),
            is_shown,
            clears: 0,
            is_full: false,
            disk: Vec::new(),
            log: Vec::new(),
            numbers: BTreeSet::new(),
        };
        first.listens();
        first
    }

    /// The engine there is hears what becomes of its connections, and works for a chat.
    fn listens(&mut self) {
        assert!(self.state.hear_on(0, self.engine.engine_generation));
        self.works();
        self.vouches(None);
    }

    fn works(&mut self) {
        let said = self.state.set_running(self.engine.engine_generation, vec![work("w1")], &[self.engine]);
        assert_eq!(said, []);
    }

    fn vouches(&mut self, chat: Option<u8>) {
        let engine = self.engine.engine_generation;
        assert!(self.state.set_pass_basis(engine, chat.map(basis), &self.clock()));
        self.vouches = chat;
    }

    fn clock(&self) -> ManualClock {
        let clock = clock();
        clock.advance_millis(self.age);
        clock
    }

    fn hear(&mut self, said: Vec<EgressNotice>) {
        self.told.extend(said.into_iter().map(|notice| (notice.request, notice.word)));
    }

    /// The cards on the screen, as numbers of `cards`.
    fn seen(&mut self) -> Vec<usize> {
        let held = self.state.held_for(self.is_shown, &[self.engine]);
        let place = |held: &HeldConnection| self.cards.iter().position(|card| card.request == held.request).unwrap();
        if self.is_shown { held.iter().map(place).collect() } else { Vec::new() }
    }

    fn waits_for(&self, asked: usize) -> bool {
        self.connections.iter().any(|stands| matches!(stands, Stands::Waits { card, .. } if *card == asked))
    }

    /// Whether the user can still answer `card`.
    fn is_open(&self, card: &Card) -> bool {
        card.answer.is_none() && card.engine == self.engine && !card.has_passed && !card.is_cleared
    }

    fn answered(&mut self, is_allowed: bool, card: usize) {
        let now = self.clock().monotonic();
        if is_allowed {
            self.allowed.get_or_insert(now);
        }
        for at in 0..self.cards.len() {
            if self.is_open(&self.cards[at]) && (at == card || is_allowed) {
                self.cards[at].answer = Some((is_allowed, now));
            }
        }
    }

    /// Connection `at` comes, and is judged or asked about.
    fn comes(&mut self, at: usize) {
        let (engine, clock) = (self.engine, self.clock());
        self.connections[at] = match self.state.judge(0, engine, &api(), false) {
            HeldGateVerdict::Approved => {
                assert!(self.allowed.is_some(), "nobody allowed it");
                Stands::Allowed
            }
            HeldGateVerdict::AllowPublic(vouched) => {
                assert_eq!(self.allowed, None, "it is not said that the user was not asked");
                Stands::Vouched(self.vouches.unwrap(), vouched, self.clears)
            }
            HeldGateVerdict::NeedsApproval { .. } => {
                assert_eq!((self.allowed, self.vouches), (None, None), "it is known what becomes of it");
                let next = req(&format!("net_{}", self.cards.len()));
                let (request, since, said) =
                    self.state.begin_hold(0, engine, &api(), &clock, &[engine], || Some(next.clone())).unwrap();
                let shared =
                    (0..self.cards.len()).find(|card| self.waits_for(*card) && self.is_open(&self.cards[*card]));
                let card = shared.unwrap_or(self.cards.len());
                if shared.is_none() {
                    let (answer, has_passed, is_cleared) = (None, false, false);
                    self.cards.push(Card { request: next, engine, answer, has_passed, is_cleared });
                }
                assert_eq!(request, self.cards[card].request, "it is asked about with those that wait now");
                self.hear(said);
                Stands::Waits { card, since }
            }
            other => panic!("{other:?}"),
        };
    }

    /// Connection `at` looks what became of it, or its client `is_gone`.
    fn looks(&mut self, at: usize, is_gone: bool) {
        let Stands::Waits { card, since } = self.connections[at].clone() else { panic!("{at} does not wait") };
        let (asked, clock) = (self.cards[card].clone(), self.clock());
        let ended =
            self.state.poll_hold(&asked.request, 0, asked.engine, &api(), since, &clock, !is_gone, &[self.engine]);
        let limit = HELD_CONNECTION_MILLIS * 1_000_000;
        let is_in_time = |at: MonotonicInstant| at.saturating_elapsed_since(since) < limit;
        let is_late = !is_in_time(clock.monotonic());
        let Some((verdict, said)) = ended else {
            assert!(!is_gone && !is_late && !asked.is_cleared, "nothing is left to wait for");
            assert_eq!((asked.answer, self.vouches), (None, None), "it is known what becomes of it");
            return;
        };
        let is_answered = |is_allowed| asked.answer.is_some_and(|(said, at)| said == is_allowed && is_in_time(at));
        let is_so = match &verdict {
            HeldGateVerdict::Approved => is_answered(true),
            HeldGateVerdict::AllowPublic(_) => asked.answer.is_none() && !asked.is_cleared && self.vouches.is_some(),
            HeldGateVerdict::DenyUser => is_answered(false),
            HeldGateVerdict::DenyTimeout => is_late,
            HeldGateVerdict::DenyUnregistered => is_gone,
            HeldGateVerdict::DenyUnavailable => asked.is_cleared,
            HeldGateVerdict::NeedsApproval { .. } => false,
        };
        assert!(is_so, "{verdict:?}, but {asked:?}");
        self.connections[at] = match verdict {
            HeldGateVerdict::Approved => Stands::Allowed,
            HeldGateVerdict::AllowPublic(vouched) => Stands::Vouched(self.vouches.unwrap(), vouched, self.clears),
            _ => Stands::Over,
        };
        if !self.waits_for(card) {
            self.cards[card].has_passed = matches!(self.connections[at], Stands::Vouched(..));
        }
        self.hear(said);
    }

    /// Connection `at` goes where its name leads.
    fn arrives(&mut self, at: usize) {
        let Stands::Vouched(chat, vouched, after) = self.connections[at].clone() else { panic!("{at} is not") };
        let now = self.clock().now_utc();
        self.connections[at] = match self.state.record_pass(RUN, &vouched, &api(), false, now) {
            Some(number) => {
                assert!(self.numbers.insert(number), "{number} names another one");
                let record = EgressPassRecord::new(RUN, number, SavedAt::from_utc(now), &api(), &basis(chat));
                self.log.push(EgressLogRecord::Pass(record));
                Stands::UnderWay(number, self.clears)
            }
            None => {
                assert!(after < self.clears, "nobody is told of it");
                Stands::Over
            }
        };
        assert!(after == self.clears || self.connections[at] == Stands::Over, "it is of before the clear");
        self.writes();
    }

    fn ends(&mut self, at: usize) {
        let Stands::UnderWay(number, after) = self.connections[at] else { panic!("{at} is not") };
        self.state.record_dial(RUN, number, EgressDialResult::Connected);
        if after == self.clears {
            let record = EgressDialRecord::new(RUN, number, EgressDialResult::Connected);
            self.log.push(EgressLogRecord::Dial(record));
        }
        self.connections[at] = Stands::Over;
        self.writes();
    }

    /// Every line is written at once, as far as the disk takes it.
    fn writes(&mut self) {
        let Some((lines, end)) = self.state.unlogged() else { return };
        assert!(end.is_none_or(|end| end == self.disk.len()), "the log does not end at {end:?}");
        let count = lines.len();
        if !self.is_full {
            self.disk.extend(lines);
        }
        self.state.logged(count, (!self.is_full).then_some(self.disk.len()));
    }

    fn clears(&mut self) {
        self.vouches(None);
        let said = self.state.adopt(EgressSitesDocument::default(), &self.clock(), &[self.engine]);
        assert_eq!(said, []);
        self.state.clear_this_run();
        self.disk.clear();
        self.log.clear();
        self.allowed = None;
        self.clears += 1;
        self.cards.iter_mut().for_each(|card| card.is_cleared = true);
        self.works();
    }

    fn allows(&mut self, card: usize, is_for_good: bool) {
        let (clock, engine) = (self.clock(), self.engine);
        let request = self.cards[card].request.clone();
        if is_for_good {
            let said = self.state.allow_for_good(&request, with_site(&clock), &clock, &[engine]);
            assert!(!self.state.has_unsaved_sites(), "the user sees the card he answers");
            self.hear(said);
        }
        let (is_done, said) = self.state.allow(&request, &api(), dec("dec_1"), &clock, &[engine]);
        assert!(is_done, "the user sees the card he answers");
        self.hear(said);
        self.answered(true, card);
    }

    fn does(&mut self, act: Act) {
        self.age += 1;
        let seen = self.seen();
        match act {
            Act::Comes(at) => self.comes(at),
            Act::Looks(at) => self.looks(at, false),
            Act::HangsUp(at) => self.looks(at, true),
            Act::Arrives(at) => self.arrives(at),
            Act::Ends(at) => self.ends(at),
            Act::TimeRunsOut => self.age += u32::try_from(HELD_CONNECTION_MILLIS).unwrap(),
            Act::Vouches(chat) => self.vouches(chat),
            Act::Allows(card) => self.allows(seen[card], false),
            Act::AllowsForGood(card) => self.allows(seen[card], true),
            Act::Denies(card) => {
                let said = self.state.deny(&self.cards[seen[card]].request.clone(), &self.clock());
                self.hear(said);
                self.answered(false, seen[card]);
            }
            Act::NextEngine => {
                self.engine = F2;
                self.listens();
                self.state.judge(0, F2, &dest("other.example.com", 443), false);
            }
            Act::DiskFills(is_full) => self.is_full = is_full,
            Act::Clears => self.clears(),
        }
    }

    /// Can `act` happen, and does it change anything?
    fn can(&self, act: Act, seen: &[usize]) -> bool {
        let engine_of = |at: usize| match &self.connections[at] {
            Stands::Waits { card, .. } => Some(self.cards[*card].engine),
            _ => None,
        };
        match act {
            // Which of the two comes first makes no difference.
            Act::Comes(at) => self.connections[at] == Stands::Away && (at == 0 || self.connections[0] != Stands::Away),
            // The proxy lets nothing wait for an engine that is gone.
            Act::Looks(at) => engine_of(at) == Some(self.engine),
            Act::HangsUp(at) => engine_of(at).is_some(),
            Act::Arrives(at) => matches!(self.connections[at], Stands::Vouched(..)),
            Act::Ends(at) => matches!(self.connections[at], Stands::UnderWay(..)),
            Act::Vouches(chat) => self.vouches != chat,
            Act::Allows(card) | Act::AllowsForGood(card) | Act::Denies(card) => card < seen.len(),
            Act::NextEngine => self.engine == F1,
            Act::TimeRunsOut => self.connections.iter().any(|stands| matches!(stands, Stands::Waits { .. })),
            Act::DiskFills(is_full) => self.is_full != is_full,
            Act::Clears => self.connections[0] != Stands::Away,
        }
    }

    /// What holds whatever happened before.
    fn holds(&mut self, way: &[Act]) {
        let seen = self.seen();
        for (at, card) in self.cards.iter().enumerate() {
            assert_eq!(seen.contains(&at), self.is_shown && self.is_open(card), "is it seen? {card:?} {way:?}");
            if card.engine == self.engine && !card.is_cleared {
                let ought = match card.answer {
                    None if self.waits_for(at) => EgressWord::Waiting,
                    None if card.has_passed => EgressWord::Allowed,
                    None => EgressWord::TimedOut,
                    Some((true, _)) => EgressWord::Allowed,
                    Some((false, _)) => EgressWord::UserDenied,
                };
                assert_eq!(self.told.get(&card.request), Some(&ought), "what was said last of {card:?} {way:?}");
            }
        }
        let waits = |stands: &&Stands| matches!(stands, Stands::Waits { card, .. } if !self.cards[*card].is_cleared);
        assert_eq!(self.state.waiting_count(), self.connections.iter().filter(waits).count(), "{way:?}");
        let unwritten = self.state.unlogged().map(|(lines, _)| lines).unwrap_or_default();
        assert_eq!([&self.disk[..], &unwritten[..]].concat(), self.log, "what the settings list {way:?}");
        // An answer for good that comes when nobody waits for it lets nothing through, and is not taken.
        if self.allowed.is_none()
            && let Some(over) = self.cards.iter().rev().find(|card| !self.is_open(card))
        {
            let (mut late, clock, request) = (self.state.clone(), self.clock(), &over.request);
            assert_eq!(late.allow_for_good(request, with_site(&clock), &clock, &[self.engine]), [], "{way:?}");
            assert_eq!((late.sites(), late.has_unsaved_sites()), (self.state.sites(), true), "{way:?}");
            assert_eq!(late.allow(request, &api(), dec("dec_1"), &clock, &[self.engine]), (false, vec![]), "{way:?}");
        }
    }
}

fn walk(is_shown: bool) {
    let of_one: [fn(usize) -> Act; 8] =
        [Act::Comes, Act::Looks, Act::HangsUp, Act::Arrives, Act::Ends, Act::Allows, Act::AllowsForGood, Act::Denies];
    let acts: Vec<Act> = of_one
        .into_iter()
        .flat_map(|act| [act(0), act(1)])
        .chain([None, Some(1), Some(2)].map(Act::Vouches))
        .chain([Act::DiskFills(true), Act::DiskFills(false), Act::TimeRunsOut, Act::NextEngine, Act::Clears])
        .collect();
    let mut moments = vec![(Moment::new(is_shown), Vec::new())];
    while let Some((mut moment, way)) = moments.pop() {
        moment.holds(&way);
        if way.len() == ACTS {
            continue;
        }
        let seen = moment.seen();
        for act in acts.iter().filter(|act| moment.can(**act, &seen)) {
            let (mut next, mut way) = (moment.clone(), way.clone());
            way.push(*act);
            next.does(*act);
            moments.push((next, way));
        }
    }
}

#[test]
fn whatever_the_order_a_connection_goes_by_its_own_answer_and_the_log_says_why_it_passed() {
    [true, false].into_iter().for_each(walk);
}
