//! Every order of acts on two connections to one address: they come, look what became of them, give up and arrive,
//! while time runs out, tiers change, and the user allows or refuses whichever card he sees, also one that nobody waits
//! for any more. Whatever the order: nothing passes that neither the user nor the tier of that moment let through, a
//! refusal reaches only those its card was shown for, and the assistant is told that something waits exactly while it does.

use super::*;

const ACTS: usize = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Act {
    Comes(usize),
    Looks(usize),
    HangsUp(usize),
    /// Its name was looked up: it goes where it leads.
    Arrives(usize),
    TimeRunsOut,
    /// All that runs is of this chat, which works under a tier that does not ask. `None`: somebody asks.
    Vouches(Option<u8>),
    Allows(usize),
    AllowsForGood(usize),
    Denies(usize),
    NextEngine,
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
    /// This chat did.
    Vouched(u8, Vouched),
    Refused,
}

/// A card as it was asked for: what the user said to it, and what became of the last that waited for it.
#[derive(Clone, Debug)]
struct Card {
    request: ApprovalRequestId,
    engine: EgressProxyIdentity,
    answer: Option<(bool, MonotonicInstant)>,
    has_passed: bool,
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
}

fn api() -> EgressDestination {
    dest("api.example.com", 443)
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
        let connections = [Stands::Away, Stands::Away];
        let (cards, told) = (Vec::new(), BTreeMap::new());
        let mut first =
            Self { state, age: 0, engine: F1, vouches: None, allowed: None, cards, connections, told, is_shown };
        first.listens();
        first
    }

    /// The engine there is hears what becomes of its connections, and works for a chat.
    fn listens(&mut self) {
        assert!(self.state.hear_on(0, self.engine.engine_generation));
        let said = self.state.set_running(self.engine.engine_generation, vec![work("w1")], &[self.engine]);
        assert_eq!(said, []);
        self.vouches(None);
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

    fn answered(&mut self, is_allowed: bool, card: usize) {
        let (now, engine) = (self.clock().monotonic(), self.engine);
        if is_allowed {
            self.allowed.get_or_insert(now);
        }
        for (at, asked) in self.cards.iter_mut().enumerate() {
            let is_open = asked.answer.is_none() && asked.engine == engine && !asked.has_passed;
            if at == card || (is_allowed && is_open) {
                asked.answer.get_or_insert((is_allowed, now));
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
                Stands::Vouched(self.vouches.unwrap(), vouched)
            }
            HeldGateVerdict::NeedsApproval { .. } => {
                assert_eq!((self.allowed, self.vouches), (None, None), "it is known what becomes of it");
                let next = req(&format!("net_{}", self.cards.len()));
                let (request, since, said) =
                    self.state.begin_hold(0, engine, &api(), &clock, &[engine], || Some(next.clone())).unwrap();
                let open = (0..self.cards.len()).find(|card| {
                    self.waits_for(*card) && self.cards[*card].answer.is_none() && self.cards[*card].engine == engine
                });
                let card = open.unwrap_or(self.cards.len());
                if open.is_none() {
                    self.cards.push(Card { request: next, engine, answer: None, has_passed: false });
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
        let is_over = !is_in_time(clock.monotonic());
        let Some((verdict, said)) = ended else {
            assert!(!is_gone && !is_over, "it has waited long enough");
            assert_eq!((asked.answer, self.vouches), (None, None), "it is known what becomes of it");
            return;
        };
        self.connections[at] = match verdict {
            HeldGateVerdict::Approved => {
                assert!(asked.answer.is_some_and(|(is_allowed, at)| is_allowed && is_in_time(at)), "{asked:?}");
                Stands::Allowed
            }
            HeldGateVerdict::AllowPublic(vouched) => {
                assert_eq!(asked.answer, None, "the user has said it");
                Stands::Vouched(self.vouches.unwrap(), vouched)
            }
            HeldGateVerdict::DenyUser => {
                assert!(asked.answer.is_some_and(|(is_allowed, at)| !is_allowed && is_in_time(at)), "{asked:?}");
                Stands::Refused
            }
            HeldGateVerdict::DenyTimeout => {
                assert!(is_over, "it still has time");
                Stands::Refused
            }
            HeldGateVerdict::DenyUnregistered => {
                assert!(is_gone, "its client waits");
                Stands::Refused
            }
            other => panic!("{other:?}"),
        };
        if !self.waits_for(card) {
            self.cards[card].has_passed = matches!(self.connections[at], Stands::Vouched(..));
        }
        self.hear(said);
    }

    fn does(&mut self, act: Act) {
        self.age += 1;
        let (clock, seen, engine) = (self.clock(), self.seen(), self.engine);
        match act {
            Act::Comes(at) => self.comes(at),
            Act::Looks(at) => self.looks(at, false),
            Act::HangsUp(at) => self.looks(at, true),
            Act::Arrives(at) => {
                let Stands::Vouched(chat, vouched) = self.connections[at].clone() else { panic!("{at} was not") };
                let (_, record) = self.state.record_pass([3; 16], &vouched, &api(), false, clock.now_utc()).unwrap();
                let now = SavedAt::from_utc(clock.now_utc());
                let number = self.state.passes;
                let ought = EgressPassRecord::new([3; 16], number, now, &api(), &basis(chat));
                assert_eq!(record, EgressLogRecord::Pass(ought), "with what let it through");
                self.connections[at] = Stands::Refused;
            }
            Act::TimeRunsOut => self.age += u32::try_from(HELD_CONNECTION_MILLIS).unwrap(),
            Act::Vouches(chat) => self.vouches(chat),
            Act::Allows(card) | Act::AllowsForGood(card) => {
                if matches!(act, Act::AllowsForGood(_)) {
                    let mut sites = EgressSitesDocument::default();
                    sites.remember(EgressSite::of(api().host()).unwrap(), SavedAt::from_utc(clock.now_utc()));
                    let said = self.state.adopt(sites, &clock, &[engine]);
                    self.hear(said);
                }
                let request = self.cards[seen[card]].request.clone();
                let (is_done, said) = self.state.allow(&request, &api(), dec("dec_1"), &clock, &[engine]);
                assert!(is_done, "the user sees the card he answers");
                self.hear(said);
                self.answered(true, seen[card]);
            }
            Act::Denies(card) => {
                let said = self.state.deny(&self.cards[seen[card]].request.clone(), &clock);
                self.hear(said);
                self.answered(false, seen[card]);
            }
            Act::NextEngine => {
                self.engine = F2;
                self.listens();
                self.state.judge(0, F2, &dest("other.example.com", 443), false);
            }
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
            Act::Vouches(chat) => self.vouches != chat,
            Act::Allows(card) | Act::AllowsForGood(card) | Act::Denies(card) => card < seen.len(),
            Act::NextEngine => self.engine == F1,
            Act::TimeRunsOut => self.connections.iter().any(|stands| matches!(stands, Stands::Waits { .. })),
        }
    }

    /// What holds whatever happened before.
    fn holds(&mut self, way: &[Act]) {
        let seen = self.seen();
        for (at, card) in self.cards.iter().enumerate() {
            let is_asked = self.waits_for(at) && card.answer.is_none();
            let is_here = card.engine == self.engine;
            if self.is_shown && is_here {
                let is_left = !card.has_passed && card.answer.is_none();
                assert_eq!(seen.contains(&at), is_left, "is it on the screen? {card:?} {way:?}");
            } else {
                assert!(!seen.contains(&at), "{card:?} {way:?}");
            }
            if is_here {
                let ought = match card.answer {
                    _ if is_asked => EgressWord::Waiting,
                    Some((true, _)) => EgressWord::Allowed,
                    Some((false, _)) => EgressWord::UserDenied,
                    None if card.has_passed => EgressWord::Allowed,
                    None => EgressWord::TimedOut,
                };
                assert_eq!(self.told.get(&card.request), Some(&ought), "what was said last of {card:?} {way:?}");
            }
        }
        let waits = |engine| {
            let of =
                |stands: &&Stands| matches!(stands, Stands::Waits { card, .. } if self.cards[*card].engine == engine);
            self.connections.iter().filter(of).count()
        };
        assert_eq!(self.state.waiting_count(), waits(F1) + waits(F2), "{way:?}");
    }
}

fn walk(is_shown: bool) -> usize {
    let each = |act: fn(usize) -> Act| [act(0), act(1)];
    let acts: Vec<Act> =
        [Act::Comes, Act::Looks, Act::HangsUp, Act::Arrives, Act::Allows, Act::AllowsForGood, Act::Denies]
            .into_iter()
            .flat_map(each)
            .chain([None, Some(1), Some(2)].map(Act::Vouches))
            .chain([Act::TimeRunsOut, Act::NextEngine])
            .collect();
    let (mut moments, mut count) = (vec![(Moment::new(is_shown), Vec::new())], 0);
    while let Some((mut moment, way)) = moments.pop() {
        moment.holds(&way);
        count += 1;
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
    count
}

#[test]
fn whatever_the_order_a_connection_goes_by_its_own_answer_and_the_assistant_knows_what_waits() {
    for is_shown in [true, false] {
        println!("shown {is_shown}: {} moments", walk(is_shown));
    }
}
