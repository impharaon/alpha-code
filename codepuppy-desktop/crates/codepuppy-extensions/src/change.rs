//! What a change of the installed packages asks of the engines that run (writer `packages-ledger`).
//!
//! This only says what changed and whether it is code: whoever runs the engines decides whether one loads its
//! configuration again or another takes its place. The connectors that went on or off are told apart from that, as an
//! engine follows them while it runs.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use codepuppy_contracts::entities::{CanonicalDirectory, EngineGeneration, SessionId};
use codepuppy_contracts::primitives::Sha256Digest;

use crate::admission::LedgerEntryKind;
use crate::connection::ConnectorOf;
use crate::host_names::is_ours;
use crate::key::PackageKey;
use crate::standing::Works;

mod connecting;
mod enabling;

pub(crate) use self::connecting::CONNECTS_WITHIN;
pub use self::connecting::{StartSteps, start_and_wait};
pub use self::enabling::{ConnectorSteps, WantedConnector};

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

    /// What was started of a connector as `was` came up only after that one went off or was set to something else: an
    /// engine is told once more how it is now, however often it was before.
    pub fn came_late(&mut self, was: ConnectorTurn) {
        let now = self.on.iter().find(|is| is.is_about(&was)).cloned();
        if now.as_ref() != Some(&was) {
            self.left.push(now.unwrap_or(ConnectorTurn { is_on: false, ..was }));
        }
    }

    /// The connectors an engine is to be told of.
    pub fn turned(&self) -> &[ConnectorTurn] {
        &self.turned
    }

    pub fn told(&mut self) {
        self.turned.clear();
    }

    /// Of those no engine was told of it has to hear of the ones that are `news` alone.
    pub fn only(&mut self, news: &[ConnectorTurn]) {
        self.turned.retain(|turn| news.contains(turn));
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

/// A call of a connector that waits for the user.
#[derive(Clone, Copy, Debug)]
pub struct WaitingCall<'a> {
    pub chat: &'a SessionId,
    /// What the engine calls the connector; `None` where it did not say.
    pub connector: Option<&'a str>,
    /// The folder it works in; `None` where nobody knows it.
    pub folder: Option<&'a CanonicalDirectory>,
}

/// Those `waiting` that are denied as the connector they wait in is among those that `turned` and went off: one in each
/// chat, as a denial releases its whole chat in the engine. `waits_in` says whether what waits in such a folder under the
/// name of a connector does so in that one.
pub fn denied<'a, R>(
    turned: &[ConnectorTurn],
    waiting: impl IntoIterator<Item = (R, WaitingCall<'a>)>,
    waits_in: impl Fn(&ConnectorTurn, Option<&CanonicalDirectory>) -> bool,
) -> Vec<R> {
    let mut chats = BTreeSet::new();
    let mut denied = Vec::new();
    for (request, WaitingCall { chat, connector, folder }) in waiting {
        let mut off = turned.iter().filter(|turn| !turn.is_on && Some(turn.name.as_str()) == connector);
        if off.any(|turn| waits_in(turn, folder)) && chats.insert(chat) {
            denied.push(request);
        }
    }
    denied
}

/// Where an engine holds a connector: one name in one open folder of one engine generation.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ConnectorPlace {
    pub generation: EngineGeneration,
    pub name: String,
    pub folder: CanonicalDirectory,
}

/// The operation identity of registering a connector at a [`ConnectorPlace`]: which package's
/// project it belongs to, its package-level setup digest, the digest of the exact launch config
/// (local command/cwd/env/timeouts or remote URL), and whether it is a remote service.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectorSpec {
    pub project: Option<CanonicalDirectory>,
    pub setup: Option<Sha256Digest>,
    pub config: Sha256Digest,
    pub is_remote: bool,
}

/// What the engine currently reports for a connector name in a folder when looked up (`GET`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListedConnector {
    /// The engine does not list this name in this folder.
    Absent,
    /// Listed as disabled; `signs_in` is true when an OAuth sign-in is attached.
    Disabled {
        signs_in: bool,
    },
    Pending,
    Connected,
    NeedsSignIn,
    Failed,
}

impl ListedConnector {
    /// Whether the engine runs nothing under this name (absent, or a disabled placeholder with no sign-in).
    pub const fn is_free(self) -> bool {
        matches!(self, Self::Absent | Self::Disabled { signs_in: false })
    }

    /// Whether the engine already confirms this connector is live, connecting, or awaiting sign-in.
    pub const fn is_confirmed_live(self) -> bool {
        matches!(self, Self::Connected | Self::Pending | Self::NeedsSignIn)
    }

    /// Whether the engine lists it in a stopped/failed state that needs an explicit `connect`.
    pub const fn needs_connect(self) -> bool {
        matches!(self, Self::Disabled { .. } | Self::Failed)
    }
}

/// Where one connector registration stands in the engine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RegistrationPhase {
    /// Confirmed registered and active (or awaiting sign-in / failed after start).
    Confirmed,
    /// Explicitly switched off while preserving a remote sign-in.
    Off,
    /// `PUT` succeeded (2xx), and the follow-up read (`GET`) or `connect` has not finished yet.
    PutConfirmed,
    /// `PUT` was sent and its answer was lost (`Unconfirmed`): look first on the next turn, never blindly re-PUT.
    PutUnconfirmed,
    /// `POST /connect` was sent and its answer was lost (`Unconfirmed`): look first, never blindly re-connect.
    ConnectUnconfirmed,
    /// After a lost answer, looking at the engine did not confirm it live: stays unclear with no automatic retry.
    Unclear,
}

/// What this process knows of a connector registered at a [`ConnectorPlace`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeldRegistration {
    pub spec: ConnectorSpec,
    pub phase: RegistrationPhase,
    /// True ONLY when nothing with this name was live or registered in the engine right before the
    /// `PUT` for `spec` left (`ListedConnector::Absent`). A live listing alone confirms an
    /// unconfirmed write ONLY when this is true.
    pub clean_before_put: bool,
}

/// Why an enable decision is being asked: automatic reconciliation vs an explicit user press.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnableReason {
    /// Automatic turn, folder open, or pre-prompt prepare: never repeats an unconfirmed write.
    Automatic,
    /// Explicit user press (e.g. testing the connection): a new user request that looks first and
    /// may register once when the slot is free.
    UserRequest,
}

/// What the adapter should do for one connector at a [`ConnectorPlace`] after looking first (`GET`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnableAction {
    /// Already registered as requested (or owned by the user): do nothing.
    Done,
    /// Register once with `PUT`. `clean_before` says whether nothing with this name was live or
    /// registered before this `PUT` left.
    Put { clean_before: bool },
    /// Take the old connector off by its name (idempotent `disconnect` + `DELETE`), look (`GET`)
    /// that it is gone (`Absent`), then register `spec` once with `PUT`.
    TakeOffAndPut,
    /// `PUT` already succeeded and the engine lists it disabled/failed: send `POST /connect` once.
    Connect,
    /// An earlier sent `PUT`/`connect` lost its answer and still is not confirmed live: stop
    /// without an automatic second write.
    Unclear,
}

/// Fact reported by the adapter after attempting one write (`PUT` or `POST /connect`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendOutcome {
    /// Engine answered 2xx.
    Ok,
    /// Definite not sent: no byte left this process (or folder taken back before send).
    NotSent,
    /// Request left and no usable answer came back: effect is unknown.
    Unconfirmed,
    /// Definite refusal or malformed answer from the engine.
    Refused,
}

/// What the adapter does immediately after [`ConnectorRegistrations::record_put`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PutNext {
    /// `PUT` succeeded (2xx): read back once (`GET`) to see whether `connect` is needed.
    ReadAfterPut,
    /// Keep the turn for a later check (`NotSent` may try again; clean `Unconfirmed` looks first without re-PUTting).
    AskAgain,
    /// Definite refusal: settle without retrying.
    Done,
    /// Unconfirmed replacement while an older entry was already present: stop without looping until the next turn
    /// that needs it or an explicit user press.
    Unclear,
}

/// What the adapter does after the follow-up `GET` following a confirmed `PUT`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AfterPut {
    /// Confirmed live (or absent/unclear without looping).
    Done,
    /// Engine lists it disabled/failed: send `POST /connect` once.
    Connect,
    /// Follow-up read was lost (`Opening` / `Unavailable`): keep `PutConfirmed` and look again later, never re-PUT.
    AskAgain,
}

/// Whether a connector turn needs another pass, settled cleanly, or stayed unclear without looping.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FollowUp {
    Done,
    AskAgain,
    Unclear,
}

/// What `prepare` should do before a prompt runs in a folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrepareAction {
    /// Already active as set, owned by the user, or stayed unclear: do nothing.
    Skip,
    /// Remove the stopped/failed entry we previously registered so a fresh `PUT` starts it while the prompt runs.
    Replace,
    /// Hand to the normal look-first enable flow (`add`).
    Enable,
}

/// Tracks every connector this process has registered in running engines, and is the single place
/// that decides whether a connector is already registered, registers once, connects once, looks
/// again by the same operation identity, or stops as unclear when a write's answer was lost.
#[derive(Debug, Default)]
pub struct ConnectorRegistrations {
    held: BTreeMap<ConnectorPlace, HeldRegistration>,
    /// The connectors the user wrote themselves, by name, each with all that is written of it.
    theirs: BTreeMap<String, Sha256Digest>,
    /// The names an engine is being told something of right now, each as often as it is.
    told: BTreeMap<String, usize>,
    /// Those among them that somebody else gets as soon as it has answered. Nobody begins to tell it more under these.
    due: BTreeSet<String>,
    /// Those among them it is being told to sign out of. It is told of no connector under these before it has answered.
    left: BTreeSet<String>,
}

impl ConnectorRegistrations {
    pub fn get(&self, place: &ConnectorPlace) -> Option<&HeldRegistration> {
        self.held.get(place)
    }

    pub fn places_of(&self, generation: EngineGeneration) -> Vec<ConnectorPlace> {
        self.held.keys().filter(|place| place.generation == generation).cloned().collect()
    }

    /// Drops records for folders of `generation` that the engine no longer has open.
    pub fn retain_folders(&mut self, generation: EngineGeneration, open: &[CanonicalDirectory]) {
        self.held.retain(|place, _| place.generation != generation || open.contains(&place.folder));
    }

    fn record(&mut self, place: ConnectorPlace, entry: HeldRegistration) {
        self.held.retain(|other, _| other.generation >= place.generation);
        self.held.insert(place, entry);
    }

    /// Decides what to do for `spec` at `place` after reading `listed` from the engine.
    pub fn decide_enable(
        &mut self,
        place: &ConnectorPlace,
        spec: &ConnectorSpec,
        listed: ListedConnector,
        reason: EnableReason,
    ) -> EnableAction {
        let Some(existing) = self.held.get_mut(place) else {
            return if listed == ListedConnector::Absent {
                EnableAction::Put { clean_before: true }
            } else if listed.is_free() {
                EnableAction::Put { clean_before: false }
            } else {
                EnableAction::Done
            };
        };
        if existing.spec != *spec {
            if listed == ListedConnector::Absent {
                return EnableAction::Put { clean_before: true };
            }
            if !existing.spec.is_remote {
                return EnableAction::TakeOffAndPut;
            }
            return EnableAction::Put { clean_before: false };
        }
        match existing.phase {
            RegistrationPhase::Confirmed => {
                if listed == ListedConnector::Absent {
                    EnableAction::Put { clean_before: true }
                } else if listed.is_free() {
                    EnableAction::Put { clean_before: false }
                } else {
                    EnableAction::Done
                }
            }
            RegistrationPhase::Off => EnableAction::Put { clean_before: listed == ListedConnector::Absent },
            RegistrationPhase::PutConfirmed => {
                if listed.is_confirmed_live() {
                    existing.phase = RegistrationPhase::Confirmed;
                    EnableAction::Done
                } else if listed.needs_connect() {
                    EnableAction::Connect
                } else {
                    existing.phase = RegistrationPhase::Unclear;
                    EnableAction::Unclear
                }
            }
            RegistrationPhase::PutUnconfirmed | RegistrationPhase::ConnectUnconfirmed | RegistrationPhase::Unclear => {
                if listed.is_confirmed_live() && existing.clean_before_put {
                    existing.phase = RegistrationPhase::Confirmed;
                    EnableAction::Done
                } else if !existing.clean_before_put {
                    if existing.spec.is_remote {
                        // Remote PUT replaces in place and starts no local process
                        // (`packages/core/src/mcp/index.ts:1812-1827, 2184-2190`): once per turn that needs it
                        // and once per user press, never in a loop of its own.
                        EnableAction::Put { clean_before: listed == ListedConnector::Absent }
                    } else if listed == ListedConnector::Absent {
                        if existing.phase == RegistrationPhase::Unclear || reason == EnableReason::UserRequest {
                            EnableAction::Put { clean_before: true }
                        } else {
                            existing.phase = RegistrationPhase::Unclear;
                            EnableAction::Unclear
                        }
                    } else {
                        // Local old connector stayed listed: taking off by name is safe to repeat, and PUT leaves
                        // only after confirming `Absent` so two processes of one name never run beside each other.
                        EnableAction::TakeOffAndPut
                    }
                } else if reason == EnableReason::UserRequest && listed.is_free() {
                    if listed == ListedConnector::Absent {
                        EnableAction::Put { clean_before: true }
                    } else if !existing.spec.is_remote {
                        EnableAction::TakeOffAndPut
                    } else {
                        EnableAction::Put { clean_before: false }
                    }
                } else {
                    existing.phase = RegistrationPhase::Unclear;
                    EnableAction::Unclear
                }
            }
        }
    }

    /// Records the outcome of `PUT` for `spec` at `place`. `clean_before_put` must be `true` ONLY
    /// when nothing with this name was live or registered before the `PUT` left.
    pub fn record_put(
        &mut self,
        place: ConnectorPlace,
        spec: ConnectorSpec,
        outcome: SendOutcome,
        clean_before_put: bool,
    ) -> PutNext {
        match outcome {
            SendOutcome::Ok => {
                self.record(
                    place,
                    HeldRegistration { spec, phase: RegistrationPhase::PutConfirmed, clean_before_put: true },
                );
                PutNext::ReadAfterPut
            }
            SendOutcome::Unconfirmed => {
                let is_remote = spec.is_remote;
                if is_remote && !clean_before_put {
                    self.record(
                        place,
                        HeldRegistration { spec, phase: RegistrationPhase::Unclear, clean_before_put: false },
                    );
                    PutNext::Unclear
                } else {
                    self.record(
                        place,
                        HeldRegistration { spec, phase: RegistrationPhase::PutUnconfirmed, clean_before_put },
                    );
                    PutNext::AskAgain
                }
            }
            SendOutcome::NotSent => PutNext::AskAgain,
            SendOutcome::Refused => PutNext::Done,
        }
    }

    /// Marks `place` as unclear when an old entry could not be cleared before registering `spec`.
    pub fn record_unclear(&mut self, place: ConnectorPlace, spec: ConnectorSpec) {
        self.record(place, HeldRegistration { spec, phase: RegistrationPhase::Unclear, clean_before_put: false });
    }

    /// Records the outcome of the follow-up `GET` right after a confirmed `PUT`.
    pub fn record_after_put(&mut self, place: &ConnectorPlace, read: Option<ListedConnector>) -> AfterPut {
        let Some(listed) = read else {
            return AfterPut::AskAgain;
        };
        if listed.is_confirmed_live() {
            if let Some(held) = self.held.get_mut(place) {
                held.phase = RegistrationPhase::Confirmed;
            }
            AfterPut::Done
        } else if listed.needs_connect() {
            AfterPut::Connect
        } else {
            if let Some(held) = self.held.get_mut(place) {
                held.phase = RegistrationPhase::Unclear;
            }
            AfterPut::Done
        }
    }

    /// Records the outcome of `POST /connect` at `place`.
    pub fn record_connect(&mut self, place: &ConnectorPlace, outcome: SendOutcome) -> FollowUp {
        match outcome {
            SendOutcome::Ok | SendOutcome::Refused => {
                if let Some(held) = self.held.get_mut(place) {
                    held.phase = RegistrationPhase::Confirmed;
                }
                FollowUp::Done
            }
            SendOutcome::Unconfirmed => {
                if let Some(held) = self.held.get_mut(place) {
                    held.phase = RegistrationPhase::ConnectUnconfirmed;
                }
                FollowUp::AskAgain
            }
            SendOutcome::NotSent => FollowUp::AskAgain,
        }
    }

    /// Directly confirms a connector registered outside the turn loop (e.g. during sign-in).
    pub fn record_confirmed(&mut self, place: ConnectorPlace, spec: ConnectorSpec) {
        self.record(place, HeldRegistration { spec, phase: RegistrationPhase::Confirmed, clean_before_put: true });
    }

    /// Marks a remote connector at `place` as switched off while preserving its sign-in.
    pub fn record_off(&mut self, place: &ConnectorPlace) {
        if let Some(held) = self.held.get_mut(place) {
            held.phase = RegistrationPhase::Off;
        }
    }

    /// Forgets a local connector that was removed from the engine.
    pub fn remove(&mut self, place: &ConnectorPlace) {
        self.held.remove(place);
    }

    /// Whether `place` holds a local (non-remote) registration.
    pub fn is_local_held(&self, place: &ConnectorPlace) -> bool {
        self.held.get(place).is_some_and(|held| !held.spec.is_remote)
    }

    /// Whether `place` holds an active registration matching `project` and `setup`.
    pub fn is_owned_for_setup(
        &self,
        place: &ConnectorPlace,
        project: Option<&CanonicalDirectory>,
        setup: Option<Sha256Digest>,
    ) -> bool {
        self.held.get(place).is_some_and(|held| {
            held.phase != RegistrationPhase::Off && held.spec.project.as_ref() == project && held.spec.setup == setup
        })
    }

    /// If `place` is held active for `project`, returns whether it is remote (`true`) or local (`false`).
    pub fn active_is_remote(&self, place: &ConnectorPlace, project: Option<&CanonicalDirectory>) -> Option<bool> {
        self.held
            .get(place)
            .filter(|held| held.phase != RegistrationPhase::Off && held.spec.project.as_ref() == project)
            .map(|held| held.spec.is_remote)
    }

    /// Whether what is held at `place` is on for the time of a sign-in alone. A package that has a connector run there
    /// says how it is set up, whether it is the one that was signed in to or another that has the name since.
    pub fn is_on_for_a_sign_in(&self, place: &ConnectorPlace) -> bool {
        self.held.get(place).is_some_and(|held| held.spec.setup.is_none())
    }

    /// Active `(name, project)` registrations held in `folder` of `generation`.
    pub fn active_in_folder(
        &self,
        generation: EngineGeneration,
        folder: &CanonicalDirectory,
    ) -> Vec<(String, Option<CanonicalDirectory>)> {
        self.held
            .iter()
            .filter(|(place, held)| {
                place.generation == generation && place.folder == *folder && held.phase != RegistrationPhase::Off
            })
            .map(|(place, held)| (place.name.clone(), held.spec.project.clone()))
            .collect()
    }

    /// Whether `place` is currently switched off (`Off`) for `project` (keeping its remote sign-in).
    pub fn is_off_for(&self, place: &ConnectorPlace, project: Option<&CanonicalDirectory>) -> bool {
        self.held
            .get(place)
            .is_some_and(|held| held.phase == RegistrationPhase::Off && held.spec.project.as_ref() == project)
    }

    /// Whether `place` is held by us (not switched off) for `project`: includes unconfirmed/unclear
    /// registrations so switching the package off still tears down anything that took effect late.
    pub fn is_owned_active(&self, place: &ConnectorPlace, project: Option<&CanonicalDirectory>) -> bool {
        self.active_is_remote(place, project).is_some()
    }

    /// Whether `place` is known to belong to `project` (even if currently switched off).
    pub fn is_known_for(&self, place: &ConnectorPlace, project: Option<&CanonicalDirectory>) -> bool {
        self.held.get(place).is_some_and(|held| held.spec.project.as_ref() == project)
    }

    /// Whether what an engine lists as `listed` at `place` came with no package: the user has a connector of that name
    /// there. It is nobody's to test, sign in to or replace but the user's.
    pub fn is_the_users(&self, place: &ConnectorPlace, listed: ListedConnector) -> bool {
        // What is off here points nowhere: under a name of theirs it is theirs that is there.
        let is_ours = |held: &HeldRegistration| held.phase != RegistrationPhase::Off || !self.gives_way(&place.name);
        !listed.is_free() && !self.held.get(place).is_some_and(is_ours)
    }

    /// The connectors that are `written`, by name, each with all that is written of it, are the user's own from now on, and
    /// no others. A name an engine is being told something of stays with whoever has it until that [is
    /// over](Self::answered), and holds up no other. Returns those that are the user's own now: where these are not the
    /// ones that are `written`, that is to be done once more then.
    pub fn leave_to_the_user(&mut self, written: BTreeMap<String, Sha256Digest>) -> BTreeMap<String, Sha256Digest> {
        let mut theirs = written;
        self.due = self.told.keys().filter(|name| self.theirs.get(*name) != theirs.get(*name)).cloned().collect();
        for name in &self.due {
            match self.theirs.get(name) {
                Some(before) => theirs.insert(name.clone(), *before),
                None => theirs.remove(name),
            };
        }
        self.theirs.clone_from(&theirs);
        theirs
    }

    /// An engine is told something of whoever goes by `name`, and does that to whatever has the name when it gets there.
    pub fn tells(&mut self, name: &str) {
        *self.told.entry(name.to_owned()).or_default() += 1;
    }

    /// It has answered that, or never will. Returns whether somebody waits for the name who can have it now.
    pub fn answered(&mut self, name: &str) -> bool {
        let Some(times) = self.told.get_mut(name) else { return false };
        *times -= 1;
        let is_over = *times == 0;
        if is_over {
            self.told.remove(name);
            self.left.remove(name);
        }
        is_over && self.due.contains(name)
    }

    /// An engine is told to sign out of what goes by `name`, and ends what it keeps under that when it gets there: whoever
    /// is to have the name next is registered only once that [is over](Self::answered).
    pub fn leaves(&mut self, name: &str) {
        self.left.insert(name.to_owned());
    }

    /// Whether an engine is being told to sign out of what goes by `name`.
    pub fn is_left(&self, name: &str) -> bool {
        self.left.contains(name)
    }

    /// Whether what was registered under `name` ends without a word to what an engine lists there: that is the user's, or
    /// will be once the engine has read what they wrote. What is called as ours stays ours.
    pub fn gives_way(&self, name: &str) -> bool {
        (self.theirs.contains_key(name) || self.due.contains(name)) && !is_ours(LedgerEntryKind::Mcp, name)
    }

    /// Whether what goes by `name` still is the connector `of` that somebody meant by it. An engine is told of one by its
    /// name alone, and does that to whatever goes by it. A package's has the name until the user gives it to one of theirs,
    /// and one of theirs is that one for as long as it is written as it was. Which package's it is only the ledger knows
    /// ([`ConnectorAccounts::follow_names`](crate::connector_accounts::ConnectorAccounts::follow_names)).
    pub fn is_still(&self, name: &str, of: &ConnectorOf) -> bool {
        match of {
            ConnectorOf::Package { .. } => !self.gives_way(name),
            ConnectorOf::Written { written, .. } => self.theirs.get(name) == Some(written) && !self.due.contains(name),
        }
    }

    /// Whether a connector of `project` that was switched off still remains active in any of `folders`.
    pub fn still_active_anywhere(
        &self,
        generation: EngineGeneration,
        folders: &[CanonicalDirectory],
        name: &str,
        project: Option<&CanonicalDirectory>,
    ) -> bool {
        folders.iter().any(|folder| {
            let place = ConnectorPlace { generation, name: name.to_owned(), folder: folder.clone() };
            self.is_owned_active(&place, project)
        })
    }

    /// Whether a status read (`listed`) should report the engine's state for `(project, setup)` at `place`,
    /// promoting a late-confirmed registration ONLY when nothing with that name existed before the `PUT`.
    /// A failure the engine itself lists (`ListedConnector::Failed`) is always shown as that failure without retrying.
    pub fn observe_listed(
        &mut self,
        place: &ConnectorPlace,
        project: Option<&CanonicalDirectory>,
        setup: Option<Sha256Digest>,
        listed: ListedConnector,
    ) -> bool {
        let Some(held) = self.held.get_mut(place) else { return false };
        if held.spec.project.as_ref() != project || held.spec.setup != setup {
            return false;
        }
        match held.phase {
            RegistrationPhase::Confirmed => true,
            RegistrationPhase::Off => false,
            RegistrationPhase::PutConfirmed
            | RegistrationPhase::PutUnconfirmed
            | RegistrationPhase::ConnectUnconfirmed
            | RegistrationPhase::Unclear => {
                if listed == ListedConnector::Failed {
                    return true;
                }
                if listed.is_confirmed_live() && held.clean_before_put {
                    held.phase = RegistrationPhase::Confirmed;
                    true
                } else {
                    false
                }
            }
        }
    }

    /// Decides what `prepare` should do before a prompt runs in `place.folder`.
    pub fn decide_prepare(
        &mut self,
        place: &ConnectorPlace,
        spec: &ConnectorSpec,
        listed: ListedConnector,
    ) -> PrepareAction {
        let Some(existing) = self.held.get_mut(place) else {
            return if listed.is_free() { PrepareAction::Enable } else { PrepareAction::Skip };
        };
        if existing.spec != *spec {
            if !existing.spec.is_remote {
                return PrepareAction::Enable;
            }
            return if listed.is_free() || listed == ListedConnector::Failed {
                PrepareAction::Replace
            } else {
                PrepareAction::Enable
            };
        }
        match existing.phase {
            RegistrationPhase::Confirmed => {
                if !listed.is_free() {
                    PrepareAction::Skip
                } else if listed == ListedConnector::Absent {
                    PrepareAction::Enable
                } else {
                    PrepareAction::Replace
                }
            }
            RegistrationPhase::Off => {
                if listed.is_free() || listed == ListedConnector::Failed {
                    PrepareAction::Replace
                } else {
                    PrepareAction::Enable
                }
            }
            RegistrationPhase::PutConfirmed => {
                if listed.is_confirmed_live() {
                    existing.phase = RegistrationPhase::Confirmed;
                    PrepareAction::Skip
                } else {
                    PrepareAction::Enable
                }
            }
            RegistrationPhase::PutUnconfirmed | RegistrationPhase::ConnectUnconfirmed | RegistrationPhase::Unclear => {
                if listed.is_confirmed_live() && existing.clean_before_put {
                    existing.phase = RegistrationPhase::Confirmed;
                    PrepareAction::Skip
                } else if !existing.clean_before_put {
                    PrepareAction::Enable
                } else {
                    existing.phase = RegistrationPhase::Unclear;
                    PrepareAction::Skip
                }
            }
        }
    }

    /// Whether an explicit user connection test (`launch`) must run `add(..., UserRequest)` before
    /// connecting: true whenever the slot is free, the spec changed, or an earlier write stayed unclear.
    pub fn launch_needs_enable(&self, place: &ConnectorPlace, spec: &ConnectorSpec, listed: ListedConnector) -> bool {
        let Some(existing) = self.held.get(place) else {
            return listed.is_free();
        };
        if existing.spec != *spec {
            return true;
        }
        match existing.phase {
            RegistrationPhase::Confirmed => listed.is_free(),
            RegistrationPhase::Off => true,
            RegistrationPhase::PutConfirmed => !listed.is_confirmed_live(),
            RegistrationPhase::PutUnconfirmed | RegistrationPhase::ConnectUnconfirmed | RegistrationPhase::Unclear => {
                !(listed.is_confirmed_live() && existing.clean_before_put)
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::slice::from_ref;

    use codepuppy_contracts::entities::{InstallScope, PackageId};

    use super::*;
    use crate::definition::LoginNeed;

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

    /// The user has given the name to a connector of their own. What was told of a package's there is the package's until
    /// it is off, and then it is out of the way of theirs.
    #[test]
    fn a_place_that_is_off_is_the_users_as_soon_as_they_have_one_of_that_name() {
        let folder = CanonicalDirectory::new("/work").unwrap();
        let place = ConnectorPlace { generation: EngineGeneration::new(1), name: String::from("docs"), folder };
        let spec = ConnectorSpec { project: None, setup: None, config: digest("docs"), is_remote: true };
        let mut regs = ConnectorRegistrations::default();
        regs.record_confirmed(place.clone(), spec);
        for (is_off, theirs, expected) in
            [(false, "notes", false), (false, "docs", false), (true, "docs", true), (true, "notes", false)]
        {
            if is_off {
                regs.record_off(&place);
            }
            regs.leave_to_the_user(BTreeMap::from([(theirs.to_owned(), digest(theirs))]));
            assert_eq!(regs.is_the_users(&place, ListedConnector::Connected), expected, "{is_off} {theirs}");
            assert!(!regs.is_the_users(&place, ListedConnector::Absent), "nothing is there");
        }
    }

    /// A connector is on while the user signs in to it or out of it, and off again after that. By the time a sign-out that
    /// hung is over its name may be that of another package, whose connector goes on running there.
    #[test]
    fn a_place_is_there_for_a_sign_in_until_a_package_has_its_connector_run_there() {
        let folder = CanonicalDirectory::new("/work").unwrap();
        let place = ConnectorPlace { generation: EngineGeneration::new(1), name: String::from("docs"), folder };
        let spec = |setup| ConnectorSpec { project: None, setup, config: digest("docs"), is_remote: true };
        let mut regs = ConnectorRegistrations::default();
        assert!(!regs.is_on_for_a_sign_in(&place));
        regs.record_confirmed(place.clone(), spec(None));
        assert!(regs.is_on_for_a_sign_in(&place));
        regs.record_confirmed(place.clone(), spec(Some(digest("another"))));
        assert!(!regs.is_on_for_a_sign_in(&place));
        assert_eq!(regs.active_is_remote(&place, None), Some(true), "whoever goes by the name alone would end it");
    }

    /// What was asked of a connector is about that one alone, whoever goes by its name when it is that far.
    #[test]
    fn a_name_is_what_was_meant_by_it_until_somebody_else_goes_by_it() {
        let package = PackageKey { id: PackageId::new("git:kit").unwrap(), scope: InstallScope::Global };
        let login = LoginNeed { service_id: String::from("docs"), server_url: String::from("https://docs.example") };
        let of_package = ConnectorOf::Package { package, entry: String::from("mcp:docs"), login };
        let written = |text| ConnectorOf::Written { name: String::from("docs"), written: digest(text) };
        let is_still = |theirs: &[(&str, &str)], name: &str, of: &ConnectorOf| {
            let theirs: BTreeMap<_, _> = theirs.iter().map(|(name, text)| ((*name).to_owned(), digest(text))).collect();
            let mut regs = ConnectorRegistrations::default();
            assert_eq!(regs.leave_to_the_user(theirs.clone()), theirs);
            regs.is_still(name, of)
        };
        assert!(is_still(&[], "docs", &of_package) && is_still(&[("notes", "1")], "docs", &of_package));
        assert!(!is_still(&[("docs", "1")], "docs", &of_package));
        assert!(is_still(&[("codepuppy-word", "1")], "codepuppy-word", &of_package), "that is ours whoever writes it");
        assert!(is_still(&[("docs", "1")], "docs", &written("1")));
        for theirs in [&[][..], &[("docs", "2")], &[("notes", "1")]] {
            assert!(!is_still(theirs, "docs", &written("1")), "{theirs:?}");
        }
    }

    /// What an engine is told of a name it does to whatever has that by then. So the name stays with the one it was told
    /// of until it has answered, whoever is to have it next, and nobody begins to tell it more meanwhile. No other name
    /// waits for that.
    #[test]
    fn a_name_changes_hands_once_what_an_engine_was_told_of_it_is_over() {
        let theirs = |written: &[(&str, &str)]| -> BTreeMap<String, Sha256Digest> {
            written.iter().map(|(name, text)| ((*name).to_owned(), digest(text))).collect()
        };
        let own = |text| ConnectorOf::Written { name: String::from("docs"), written: digest(text) };
        for (before, next, meanwhile) in [
            (&[][..], &[("docs", "1"), ("notes", "1")][..], &[("notes", "1")][..]),
            (&[("docs", "1")], &[("docs", "2"), ("notes", "1")], &[("docs", "1"), ("notes", "1")]),
            (&[("docs", "1"), ("notes", "1")], &[], &[("docs", "1")]),
        ] {
            let mut regs = ConnectorRegistrations::default();
            regs.leave_to_the_user(theirs(before));
            // Two tell it something of that one, and somebody else of another.
            ["docs", "docs", "search"].iter().for_each(|name| regs.tells(name));
            let is_it = |regs: &ConnectorRegistrations| ["1", "2"].map(|text| regs.is_still("docs", &own(text)));
            for _ in 0..2 {
                assert_eq!(regs.leave_to_the_user(theirs(next)), theirs(meanwhile), "{next:?}");
                assert_eq!((regs.gives_way("docs"), is_it(&regs)), (true, [false; 2]), "{next:?}");
            }
            assert_eq!(["search", "docs", "docs"].map(|name| regs.answered(name)), [false, false, true], "{next:?}");
            assert!(regs.gives_way("docs"), "nobody comes in between");
            assert_eq!(regs.leave_to_the_user(theirs(next)), theirs(next));
            let is_theirs = |text| next.contains(&("docs", text));
            assert_eq!(regs.gives_way("docs"), next.iter().any(|(name, _)| *name == "docs"));
            assert_eq!(is_it(&regs), ["1", "2"].map(is_theirs), "{next:?}");
        }

        // The user takes it back before that is over: nothing is to change hands, and nobody waits.
        let mut regs = ConnectorRegistrations::default();
        regs.tells("docs");
        assert_eq!(regs.leave_to_the_user(theirs(&[("docs", "1")])), theirs(&[]));
        assert_eq!(regs.leave_to_the_user(theirs(&[])), theirs(&[]));
        assert_eq!((regs.gives_way("docs"), regs.answered("docs")), (false, false));
    }

    #[test]
    fn what_waits_in_a_connector_that_went_off_is_denied_once_in_each_chat() {
        let turn =
            |name: &str, is_on| ConnectorTurn { name: name.to_owned(), project: None, setup: digest(name), is_on };
        let turned = [turn("notes", false), turn("files", true), turn("mail", false)];
        let [one, two, three] = ["ses_1", "ses_2", "ses_3"].map(|chat| SessionId::new(chat).unwrap());
        let [here, elsewhere] = ["/work/here", "/work/elsewhere"].map(|at| CanonicalDirectory::new(at).unwrap());
        let call = |chat, connector, folder| WaitingCall { chat, connector, folder };
        let waiting = [
            ("first", call(&one, Some("notes"), Some(&here))),
            ("second of its chat", call(&one, Some("mail"), Some(&here))),
            ("of one that is on", call(&two, Some("files"), Some(&here))),
            ("of nobody knows whom", call(&two, None, Some(&here))),
            ("where another of that name runs", call(&two, Some("notes"), Some(&elsewhere))),
            ("nobody knows where", call(&three, Some("notes"), None)),
        ];
        let waits_in = |_: &ConnectorTurn, folder: Option<&CanonicalDirectory>| folder != Some(&elsewhere);
        assert_eq!(denied(&turned, waiting, waits_in), ["first", "nobody knows where"]);
        assert_eq!(denied(&[], waiting, waits_in), [""; 0], "nothing went off");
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
        turns.now_on(vec![turn("notes", "1", true)]);
        turns.told();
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

    #[test]
    fn an_engine_is_told_again_how_a_connector_is_that_came_up_after_it_turned() {
        let turn =
            |setup: &str, is_on| ConnectorTurn { name: "notes".to_owned(), project: None, setup: digest(setup), is_on };
        for (now, told) in [
            (vec![turn("1", true)], vec![]),
            (vec![turn("2", true)], vec![turn("2", true)]),
            (vec![], vec![turn("1", false)]),
        ] {
            let mut turns = Turns::default();
            turns.now_on(vec![turn("1", true)]);
            turns.now_on(now);
            turns.told();
            turns.came_late(turn("1", true));
            assert_eq!((turns.again(), turns.turned()), (!told.is_empty(), &told[..]));
        }
    }

    #[test]
    fn connector_registration_looks_first_and_never_repeats_an_unconfirmed_write() {
        let place = ConnectorPlace {
            generation: EngineGeneration::new(1),
            name: "notes".into(),
            folder: CanonicalDirectory::new("/work/site").unwrap(),
        };
        let spec = |config: &str| ConnectorSpec {
            project: None,
            setup: Some(digest("pkg")),
            config: digest(config),
            is_remote: false,
        };
        let mut regs = ConnectorRegistrations::default();

        // 1. User's own connector (not held, already live): left alone.
        assert_eq!(
            regs.decide_enable(&place, &spec("v1"), ListedConnector::Connected, EnableReason::Automatic),
            EnableAction::Done
        );

        // 2. PUT succeeds, follow-up GET is lost: next turn looks first and never sends a second PUT.
        assert_eq!(
            regs.decide_enable(&place, &spec("v1"), ListedConnector::Absent, EnableReason::Automatic),
            EnableAction::Put { clean_before: true }
        );
        assert_eq!(regs.record_put(place.clone(), spec("v1"), SendOutcome::Ok, true), PutNext::ReadAfterPut);
        assert_eq!(regs.record_after_put(&place, None), AfterPut::AskAgain);
        assert_eq!(
            regs.decide_enable(&place, &spec("v1"), ListedConnector::Connected, EnableReason::Automatic),
            EnableAction::Done
        );
        assert_eq!(
            regs.decide_enable(&place, &spec("v1"), ListedConnector::Connected, EnableReason::Automatic),
            EnableAction::Done
        );
        assert!(regs.observe_listed(&place, None, Some(digest("pkg")), ListedConnector::Connected));

        // 3. New config (e.g. rotated key) while live: takes old one off first, never PUTs beside it.
        assert_eq!(
            regs.decide_enable(&place, &spec("v2"), ListedConnector::Connected, EnableReason::Automatic),
            EnableAction::TakeOffAndPut
        );
        // Once removed and verified absent, definite NotSent may retry later.
        regs.remove(&place);
        assert_eq!(
            regs.decide_enable(&place, &spec("v2"), ListedConnector::Absent, EnableReason::Automatic),
            EnableAction::Put { clean_before: true }
        );
        assert_eq!(regs.record_put(place.clone(), spec("v2"), SendOutcome::NotSent, true), PutNext::AskAgain);
        assert_eq!(
            regs.decide_enable(&place, &spec("v2"), ListedConnector::Absent, EnableReason::Automatic),
            EnableAction::Put { clean_before: true }
        );

        // 4. PUT succeeds, follow-up GET lost, next lookup sees Disabled -> Connect only (no second PUT);
        // if connect loses its answer and engine lists Failed, failure is shown without retrying.
        assert_eq!(regs.record_put(place.clone(), spec("v2"), SendOutcome::Ok, true), PutNext::ReadAfterPut);
        assert_eq!(regs.record_after_put(&place, None), AfterPut::AskAgain);
        assert_eq!(
            regs.decide_enable(
                &place,
                &spec("v2"),
                ListedConnector::Disabled { signs_in: false },
                EnableReason::Automatic
            ),
            EnableAction::Connect
        );
        assert_eq!(regs.record_connect(&place, SendOutcome::Unconfirmed), FollowUp::AskAgain);
        assert!(
            regs.observe_listed(&place, None, Some(digest("pkg")), ListedConnector::Failed),
            "listed engine failure is shown even while unconfirmed"
        );
        assert_eq!(
            regs.decide_enable(&place, &spec("v2"), ListedConnector::Failed, EnableReason::Automatic),
            EnableAction::Unclear,
            "lost connect answer with failed state stays unclear without re-connecting"
        );
        assert!(
            regs.observe_listed(&place, None, Some(digest("pkg")), ListedConnector::Failed),
            "listed engine failure stays shown while unclear"
        );

        // 5. PUT sent with clean_before_put == false (prior live local connector): a live listing NEVER confirms it,
        // and the next turn that needs it clears the old one first rather than dead-ending!
        assert_eq!(regs.record_put(place.clone(), spec("v2b"), SendOutcome::Unconfirmed, false), PutNext::AskAgain);
        assert!(!regs.observe_listed(&place, None, Some(digest("pkg")), ListedConnector::Connected));
        assert_eq!(
            regs.decide_enable(&place, &spec("v2b"), ListedConnector::Connected, EnableReason::Automatic),
            EnableAction::TakeOffAndPut
        );
        assert_eq!(regs.decide_prepare(&place, &spec("v2b"), ListedConnector::Connected), PrepareAction::Enable);
        assert!(!regs.observe_listed(&place, None, Some(digest("pkg")), ListedConnector::Connected));

        // 6. PUT answer itself lost when clean before PUT: Absent stays Unclear automatically,
        // explicit user press may register once when absent, and late Connected confirms.
        regs.remove(&place);
        assert_eq!(regs.record_put(place.clone(), spec("v3"), SendOutcome::Unconfirmed, true), PutNext::AskAgain);
        assert!(regs.is_owned_active(&place, None), "still owned if user turns package off");
        assert_eq!(
            regs.decide_enable(&place, &spec("v3"), ListedConnector::Absent, EnableReason::Automatic),
            EnableAction::Unclear
        );
        assert_eq!(regs.decide_prepare(&place, &spec("v3"), ListedConnector::Absent), PrepareAction::Skip);
        assert!(!regs.observe_listed(&place, None, Some(digest("pkg")), ListedConnector::Absent));
        assert_eq!(
            regs.decide_enable(&place, &spec("v3"), ListedConnector::Absent, EnableReason::UserRequest),
            EnableAction::Put { clean_before: true },
            "explicit user press may register once when absent"
        );
        // Late confirmation via status poll promotes to Confirmed because clean_before_put is true.
        assert!(regs.observe_listed(&place, None, Some(digest("pkg")), ListedConnector::Connected));
        assert_eq!(
            regs.decide_enable(&place, &spec("v3"), ListedConnector::Connected, EnableReason::Automatic),
            EnableAction::Done
        );
    }

    #[test]
    fn unclear_old_local_and_changed_remote_recover_without_dead_end_or_loop() {
        let place = ConnectorPlace {
            generation: EngineGeneration::new(1),
            name: "notes".into(),
            folder: CanonicalDirectory::new("/work/site").unwrap(),
        };
        let local = |config: &str| ConnectorSpec {
            project: None,
            setup: Some(digest(config)),
            config: digest(config),
            is_remote: false,
        };
        let remote =
            |url: &str| ConnectorSpec { project: None, setup: Some(digest(url)), config: digest(url), is_remote: true };

        // 1a (local): old connector stayed listed after first DELETE (`record_unclear`).
        let mut regs = ConnectorRegistrations::default();
        regs.record_unclear(place.clone(), local("v2"));
        assert!(!regs.observe_listed(&place, None, Some(digest("v2")), ListedConnector::Connected));
        assert_eq!(
            regs.decide_prepare(&place, &local("v2"), ListedConnector::Connected),
            PrepareAction::Enable,
            "next turn that needs it must retry taking off the old local connector"
        );
        assert_eq!(
            regs.decide_enable(&place, &local("v2"), ListedConnector::Connected, EnableReason::Automatic),
            EnableAction::TakeOffAndPut,
            "automatic turn retries taking off old local connector, never dead-ends"
        );
        assert_eq!(
            regs.decide_enable(&place, &local("v2"), ListedConnector::Connected, EnableReason::UserRequest),
            EnableAction::TakeOffAndPut,
            "user press retries taking off old local connector, never dead-ends"
        );

        // 1b (remote): changed URL whose PUT answer was lost does not loop, never says ready, and
        // is made clear by one replacement PUT on the next turn that needs it or on user press.
        let mut regs = ConnectorRegistrations::default();
        regs.record_confirmed(place.clone(), remote("https://a.example/mcp"));
        assert_eq!(
            regs.decide_enable(
                &place,
                &remote("https://b.example/mcp"),
                ListedConnector::Connected,
                EnableReason::Automatic
            ),
            EnableAction::Put { clean_before: false }
        );
        assert_ne!(
            regs.record_put(place.clone(), remote("https://b.example/mcp"), SendOutcome::Unconfirmed, false),
            PutNext::AskAgain,
            "unclear remote replacement must not spin in an automatic loop of its own"
        );
        assert!(!regs.observe_listed(&place, None, Some(digest("https://b.example/mcp")), ListedConnector::Connected));
        assert_eq!(
            regs.decide_prepare(&place, &remote("https://b.example/mcp"), ListedConnector::Connected),
            PrepareAction::Enable
        );
        assert_eq!(
            regs.decide_enable(
                &place,
                &remote("https://b.example/mcp"),
                ListedConnector::Connected,
                EnableReason::Automatic
            ),
            EnableAction::Put { clean_before: false }
        );
        assert_eq!(
            regs.decide_enable(
                &place,
                &remote("https://b.example/mcp"),
                ListedConnector::Connected,
                EnableReason::UserRequest
            ),
            EnableAction::Put { clean_before: false }
        );
    }
}
