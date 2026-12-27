//! The kernel of the host: its lanes, clock, ids and what counts for every use case alike. A use case
//! keeps its own state in its own file; nothing here knows any of them.

use codepuppy_platform::RootOwnership;

use super::look_ups::LookUps;
use super::receipts::Ticket;
use super::use_cases::HostReceipt;
use super::*;
use crate::bootstrap::LaterLaunch;

/// How many folders are looked at beside each other for the requests of the engine. As many may never answer
/// before another one has to wait for them.
pub(super) const LOOK_UPS: usize = 4;

/// How many commands are on their way beside each other. As many may wait for the user, each in a chat of its
/// own, before another one has to wait for them.
const COMMANDS: usize = 4;

/// What a data clear, which empties the data root, has to do with a lane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InAClear {
    /// What runs on it may write to the data root, or start an engine that does: the clear waits until nothing is on
    /// it, and what is handed to it from then on waits for the clear ([`WriteGate`]).
    Writes,
    /// What runs on it reads files and folders for a page, which writes nothing there: the clear waits until nothing
    /// is on it, and a folder can be opened meanwhile. The few jobs of it that do write there go through the gate
    /// themselves.
    Reads,
    /// The steps of the clear are done on it, behind what was there before.
    HasTheClear,
    /// What runs on it writes nothing there, and may take however long: it asks a provider, draws a screen, looks at a
    /// drive that is gone or fetches a release.
    Apart,
}

/// The background lanes. Work of one lane runs in order; no lane waits for another. What writes one
/// document, or moves one generation on, stays in one lane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LaneName {
    /// Short commits to the stores of this computer.
    Host,
    /// What a request of the engine is about is looked up here, before the desk has it or decides it
    /// ([`super::look_ups`]): one of [`LaneName::REQUESTS`].
    Request(u8),
    /// Approvals, the generation the desk decides under and the rules that are kept for good.
    Decision,
    /// The automations ledger. A run that starts may wait here for its engine.
    Automation,
    Prompt,
    /// A message that calls something goes out here: the engine answers a command when it is done, however long
    /// that takes. One of [`LaneName::COMMANDS`], each of which is given one at a time.
    Command(u8),
    /// What is asked of a turn that runs: it never waits for a prompt on its way.
    Control,
    Account,
    /// The credentials are renewed here: the turns that run need them, and a cloud that is slow holds up none.
    Renewal,
    Cloud,
    /// Files are read and converted for the preview here, however large they are.
    Files,
    /// Folders are looked up here: a volume that does not answer holds up nothing else.
    Folder,
    /// The screens of the terminals: what their programs write is drawn here, however much that is.
    Terminal,
    Engine,
    /// Waits for a user who signs in with a connector's service, or closed that page: nothing else
    /// may wait with it.
    ConnectorSignIn,
    /// Packages are fetched, checked and unpacked here, however long that takes. While none is, what else
    /// a plugin needs of the outside is done here. Its ledger is written on the host lane, afterwards.
    ExtensionIo,
    /// The list of the providers a user can bring a key of is fetched here, and a provider is asked whether it
    /// answers: neither waits for the platform, nor keeps an engine from starting.
    Models,
    /// A newer release of the application is looked for, fetched and laid out here, which takes minutes. It
    /// lies outside the data root, and quitting does not wait for it: the next start goes on with it.
    Update,
}

impl LaneName {
    /// In the order the end of the host waits for them: a finished sign-in hands the cloud lane
    /// work. The time that is left goes last to those a folder may keep for ever.
    pub(super) const ALL: [LaneName; 16 + COMMANDS + LOOK_UPS] = [
        Self::Host,
        Self::Decision,
        Self::Automation,
        Self::Prompt,
        Self::Command(0),
        Self::Command(1),
        Self::Command(2),
        Self::Command(3),
        Self::Control,
        Self::Account,
        Self::Renewal,
        Self::Cloud,
        Self::Files,
        Self::Folder,
        Self::Terminal,
        Self::Engine,
        Self::ConnectorSignIn,
        Self::ExtensionIo,
        Self::Models,
        Self::Update,
        Self::Request(0),
        Self::Request(1),
        Self::Request(2),
        Self::Request(3),
    ];

    pub(super) const COMMANDS: [LaneName; COMMANDS] =
        [Self::Command(0), Self::Command(1), Self::Command(2), Self::Command(3)];

    pub(super) const REQUESTS: [LaneName; LOOK_UPS] =
        [Self::Request(0), Self::Request(1), Self::Request(2), Self::Request(3)];

    /// What a data clear has to do with it.
    const fn in_a_clear(self) -> InAClear {
        match self {
            Self::Host
            | Self::Decision
            | Self::Automation
            | Self::Prompt
            | Self::Command(_)
            | Self::Control
            | Self::Account
            | Self::Renewal
            | Self::Cloud
            | Self::ConnectorSignIn
            | Self::ExtensionIo => InAClear::Writes,
            Self::Files | Self::Folder => InAClear::Reads,
            Self::Engine => InAClear::HasTheClear,
            Self::Request(_) | Self::Terminal | Self::Models | Self::Update => InAClear::Apart,
        }
    }

    /// What the lane is called where its load is reported.
    const fn name(self) -> &'static str {
        match self {
            Self::Host => "host",
            Self::Request(0) => "request",
            Self::Request(1) => "request-2",
            Self::Request(2) => "request-3",
            Self::Request(_) => "request-4",
            Self::Decision => "decision",
            Self::Automation => "automation",
            Self::Prompt => "prompt",
            Self::Command(0) => "command",
            Self::Command(1) => "command-2",
            Self::Command(2) => "command-3",
            Self::Command(_) => "command-4",
            Self::Control => "control",
            Self::Account => "account",
            Self::Renewal => "renewal",
            Self::Cloud => "cloud",
            Self::Files => "files",
            Self::Folder => "folder",
            Self::Terminal => "terminal",
            Self::Engine => "engine",
            Self::ConnectorSignIn => "connector-sign-in",
            Self::ExtensionIo => "extension-io",
            Self::Models => "models",
            Self::Update => "update",
        }
    }

    /// Starts the lane, counted in `diagnostics` from now on. What ends on it wakes `waker`.
    fn start(self, diagnostics: &RuntimeDiagnostics, writes: &Arc<WriteGate>, waker: &Waker) -> HostLane {
        let name = format!("codepuppy-{}-worker", self.name());
        let gate = (self.in_a_clear() == InAClear::Writes).then(|| Arc::clone(writes));
        let lane = SerialLane::start_waking(&name, DEFAULT_CAPACITY, gate, waker);
        // A turn can always be stopped, however much else is asked of the engine.
        let lane = if self == Self::Control { lane.keeping(CONTROL_RESERVE) } else { lane };
        diagnostics.watch_lane(self.name(), lane.gauge());
        lane
    }
}

/// Places of the control lane that only the stop of a turn may use.
const CONTROL_RESERVE: usize = 16;

/// One lane for each [`LaneName`].
pub(super) struct Lanes {
    /// Custom endpoint saves and extensions ledger changes run on this lane, off the frame and input
    /// path.
    pub(super) host: HostLane,
    /// What the requests of the engine are about is looked up on these lanes.
    pub(super) request: [HostLane; LOOK_UPS],
    /// Approval decisions, the fence advances of the desk and the changes of its saved rules.
    pub(super) decision: HostLane,
    /// Automation ledger changes, the start of a run among them.
    pub(super) automation: HostLane,
    /// Prompt sends and their read-only checks run on this lane: an engine that answers slowly holds
    /// up neither the frame nor the jobs above, which engine events wait for.
    pub(super) prompt: HostLane,
    /// The messages that call something: a command that waits for the user holds up no other message.
    pub(super) command: [HostLane; COMMANDS],
    /// Stop, steer and the withdrawal of a queued follow-up run on this lane: a prompt that takes
    /// long to be sent never holds up the stop of the turn that runs.
    pub(super) control: HostLane,
    /// Sign-ins and sign-outs run on this lane: the key store, the browser and the token endpoint
    /// answer when they do.
    pub(super) account: HostLane,
    /// The renewals of the credentials ahead of their end.
    pub(super) renewal: HostLane,
    /// The restore of the pending cloud runs.
    pub(super) cloud: HostLane,
    /// Files are read and converted for the preview on this lane.
    pub(super) files: HostLane,
    /// The folders windows open are looked up on this lane.
    pub(super) folder: HostLane,
    /// What the terminals write is drawn on their screens on this lane.
    pub(super) terminal: HostLane,
    /// The reads that follow from what the engine reports: a long history holds up no prompt and no
    /// decision.
    pub(super) engine: HostLane,
    /// The sign-ins with the services of connectors.
    pub(super) connector_sign_in: HostLane,
    /// The files of the packages that are being installed, and what else a plugin needs of the outside.
    pub(super) extension_io: HostLane,
    /// The questions to the providers of models.
    pub(super) models: HostLane,
    /// The updates of the application.
    pub(super) update: HostLane,
}

/// Work a lane did not begin, because its account had gone, comes back without a receipt.
pub(super) type HostLane = SerialLane<Option<HostReceipt>, Ticket>;

impl Lanes {
    fn start(diagnostics: &RuntimeDiagnostics, writes: &Arc<WriteGate>, waker: &Waker) -> Self {
        Self {
            host: LaneName::Host.start(diagnostics, writes, waker),
            request: LaneName::REQUESTS.map(|lane| lane.start(diagnostics, writes, waker)),
            decision: LaneName::Decision.start(diagnostics, writes, waker),
            automation: LaneName::Automation.start(diagnostics, writes, waker),
            prompt: LaneName::Prompt.start(diagnostics, writes, waker),
            command: LaneName::COMMANDS.map(|lane| lane.start(diagnostics, writes, waker)),
            control: LaneName::Control.start(diagnostics, writes, waker),
            account: LaneName::Account.start(diagnostics, writes, waker),
            renewal: LaneName::Renewal.start(diagnostics, writes, waker),
            cloud: LaneName::Cloud.start(diagnostics, writes, waker),
            files: LaneName::Files.start(diagnostics, writes, waker),
            folder: LaneName::Folder.start(diagnostics, writes, waker),
            terminal: LaneName::Terminal.start(diagnostics, writes, waker),
            engine: LaneName::Engine.start(diagnostics, writes, waker),
            connector_sign_in: LaneName::ConnectorSignIn.start(diagnostics, writes, waker),
            extension_io: LaneName::ExtensionIo.start(diagnostics, writes, waker),
            models: LaneName::Models.start(diagnostics, writes, waker),
            update: LaneName::Update.start(diagnostics, writes, waker),
        }
    }

    pub(super) fn free_command(&self) -> Option<LaneName> {
        LaneName::COMMANDS.into_iter().zip(&self.command).find(|(_, lane)| lane.pending() == 0).map(|(name, _)| name)
    }
}

/// What the host has for every use case and none of them owns.
pub(super) struct Kernel {
    pub(super) lanes: Lanes,
    /// Has the windows look for what a lane or a terminal has for them. Without a window on a screen
    /// nobody is woken.
    pub(super) waker: Waker,
    pub(super) look_ups: LookUps,
    /// What writes to the data root passes it, on whichever thread; a data clear shuts it while it removes.
    pub(super) writes: Arc<WriteGate>,
    /// How much work the lanes were ever given; a data clear tells by it whether anything ran beside
    /// its last wipe.
    pub(super) submitted: u64,
    /// What keeps a live application going while no window draws.
    pub(super) ticker: Option<ScheduleTicker>,
    /// This process as the one of its data root: where later launches arrive.
    pub(super) instance: Option<RunningInstance>,
    /// Later launches that arrived while there was no window to take them.
    pub(super) kept_launches: Vec<LaterLaunch>,
    pub(super) diagnostics: Arc<RuntimeDiagnostics>,
    pub(super) clock: Arc<dyn ClockPort>,
    pub(super) ids: Arc<dyn IdMintPort>,
    pub(super) locale: Locale,
    pub(super) timeline: StartupTimeline,
    /// Bumped whenever something changed that any window may show. What one window or one chat has for itself
    /// is told to the windows instead ([`WindowManager::redraw`], [`WindowManager::redraw_chat`]).
    pub(super) generation: u64,
    /// How often the data root was emptied.
    root: u64,
    /// Whether what is being done settles something whose account or data root has gone: no lane takes work
    /// for it.
    pub(super) is_over: bool,
    /// Whether the application is to end: what is on its way still ends, and nothing begins by itself.
    pub(super) is_ending: bool,
    /// Whether the lanes were stopped for good: the application quits.
    pub(super) has_ended: bool,
    /// The number of the last request of each kind a window made.
    asked: BTreeMap<(Option<WindowId>, &'static str), u64>,
}

impl Kernel {
    pub(super) fn start(
        diagnostics: Arc<RuntimeDiagnostics>,
        writes: Arc<WriteGate>,
        clock: Arc<dyn ClockPort>,
        ids: Arc<dyn IdMintPort>,
        locale: Locale,
        timeline: StartupTimeline,
    ) -> Self {
        #[cfg(test)]
        redraw_trace::clear();
        let waker = Waker::default();
        Self {
            lanes: Lanes::start(&diagnostics, &writes, &waker),
            waker,
            look_ups: LookUps::default(),
            writes,
            submitted: 0,
            ticker: None,
            instance: None,
            kept_launches: Vec::new(),
            diagnostics,
            clock,
            ids,
            locale,
            timeline,
            generation: 0,
            root: 0,
            is_over: false,
            is_ending: false,
            has_ended: false,
            asked: BTreeMap::new(),
        }
    }

    pub(super) const fn lane(&mut self, name: LaneName) -> &mut HostLane {
        match name {
            LaneName::Host => &mut self.lanes.host,
            LaneName::Request(at) => &mut self.lanes.request[at as usize],
            LaneName::Decision => &mut self.lanes.decision,
            LaneName::Automation => &mut self.lanes.automation,
            LaneName::Prompt => &mut self.lanes.prompt,
            LaneName::Command(at) => &mut self.lanes.command[at as usize],
            LaneName::Control => &mut self.lanes.control,
            LaneName::Account => &mut self.lanes.account,
            LaneName::Renewal => &mut self.lanes.renewal,
            LaneName::Cloud => &mut self.lanes.cloud,
            LaneName::Files => &mut self.lanes.files,
            LaneName::Folder => &mut self.lanes.folder,
            LaneName::Terminal => &mut self.lanes.terminal,
            LaneName::Engine => &mut self.lanes.engine,
            LaneName::ConnectorSignIn => &mut self.lanes.connector_sign_in,
            LaneName::ExtensionIo => &mut self.lanes.extension_io,
            LaneName::Models => &mut self.lanes.models,
            LaneName::Update => &mut self.lanes.update,
        }
    }

    /// Whether anything of the account is on its way, or what came of it is not kept yet.
    pub(super) fn is_fetching(&self) -> bool {
        let lanes = [&self.lanes.account, &self.lanes.renewal, &self.lanes.cloud, &self.lanes.host];
        lanes.into_iter().any(|lane| lane.pending() > 0)
    }

    /// Whether anything is on its way that a clear waits for.
    pub(super) fn holds_up_a_clear(&mut self) -> bool {
        let waited_for = LaneName::ALL.into_iter().filter(|lane| lane.in_a_clear() != InAClear::Apart);
        waited_for.into_iter().any(|lane| self.lane(lane).pending() > 0)
    }

    /// The proof that this process is the one of the data root; `None` for a host that only looks at it.
    pub(super) fn root_ownership(&self) -> Option<RootOwnership> {
        self.instance.as_ref().map(|instance| instance.ownership().clone())
    }

    /// Something was handed to a lane, whichever kind of lane it is.
    pub(super) const fn count_work(&mut self) {
        self.submitted += 1;
    }

    /// Something any window may show changed.
    pub(super) fn redraw(&mut self) {
        self.generation += 1;
        #[cfg(test)]
        redraw_trace::note_redraw(self.generation);
    }

    pub(super) const fn root(&self) -> u64 {
        self.root
    }

    /// Whatever was asked before is of the data root that is gone.
    pub(super) const fn root_emptied(&mut self) {
        self.root += 1;
    }

    /// Counts one more request `what` of `window`.
    pub(super) fn asked(&mut self, window: Option<WindowId>, what: &'static str) -> u64 {
        let number = self.asked.entry((window, what)).or_default();
        *number += 1;
        *number
    }

    pub(super) fn last_asked(&self, window: Option<WindowId>, what: &'static str) -> u64 {
        self.asked.get(&(window, what)).copied().unwrap_or_default()
    }

    /// `window` closed.
    pub(super) fn window_gone(&mut self, window: WindowId) {
        self.asked.retain(|(of, _), _| *of != Some(window));
    }
}

#[cfg(test)]
pub(crate) mod redraw_trace {
    use std::cell::RefCell;

    use super::receipts::Ticket;
    use super::use_cases::HostReceipt;
    use super::{LaneName, Scope};
    use crate::runtime::LaneOutcome;

    #[derive(Clone, Debug)]
    pub(crate) struct TicketRedraw {
        lane: Option<LaneName>,
        use_case: &'static str,
        scopes: &'static [Scope],
    }

    impl std::fmt::Display for TicketRedraw {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "Ticket.draws_all(lane={:?}, use_case={}, scopes={:?})", self.lane, self.use_case, self.scopes)
        }
    }

    #[derive(Clone, Debug)]
    pub(crate) struct RedrawEntry {
        generation: u64,
        tickets: Vec<TicketRedraw>,
    }

    impl std::fmt::Display for RedrawEntry {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            if self.tickets.is_empty() {
                write!(f, "gen={} Kernel::redraw(direct)", self.generation)
            } else {
                let joined: Vec<String> = self.tickets.iter().map(ToString::to_string).collect();
                write!(f, "gen={} [{}]", self.generation, joined.join(", "))
            }
        }
    }

    #[derive(Default)]
    struct TraceState {
        absorbing_lane: Option<LaneName>,
        pending_tickets: Vec<TicketRedraw>,
        redraws: Vec<RedrawEntry>,
    }

    thread_local! {
        static TRACE: RefCell<TraceState> = RefCell::new(TraceState::default());
    }

    pub(crate) fn clear() {
        TRACE.with(|t| *t.borrow_mut() = TraceState::default());
    }

    pub(crate) fn set_absorbing_lane(lane: Option<LaneName>) {
        TRACE.with(|t| t.borrow_mut().absorbing_lane = lane);
    }

    pub(crate) fn end_absorb() {
        TRACE.with(|t| t.borrow_mut().absorbing_lane = None);
    }

    pub(crate) fn note_outcome(outcome: &LaneOutcome<Option<HostReceipt>, Ticket>) {
        if !outcome.meta().draws_all() {
            return;
        }
        let scopes = outcome.meta().within();
        let use_case = match outcome {
            LaneOutcome::Completed { result: Some(receipt), .. } => receipt.use_case_name(),
            LaneOutcome::Completed { meta, result: None } | LaneOutcome::NotBegun { meta } => {
                meta.fallback_use_case_name()
            }
            LaneOutcome::Aborted { meta } => meta.lost_use_case_name(),
        };
        TRACE.with(|t| {
            let mut s = t.borrow_mut();
            let lane = s.absorbing_lane;
            s.pending_tickets.push(TicketRedraw { lane, use_case, scopes });
        });
    }

    pub(crate) fn note_redraw(generation: u64) {
        TRACE.with(|t| {
            let mut s = t.borrow_mut();
            let tickets = std::mem::take(&mut s.pending_tickets);
            s.redraws.push(RedrawEntry { generation, tickets });
            if s.redraws.len() > 512 {
                let drain = s.redraws.len() - 256;
                s.redraws.drain(0..drain);
            }
        });
    }

    pub(crate) fn format_since(rendered_generation: u64) -> String {
        TRACE.with(|t| {
            let items: Vec<String> = t
                .borrow()
                .redraws
                .iter()
                .filter(|r| r.generation > rendered_generation)
                .map(ToString::to_string)
                .collect();
            format!("[{}]", items.join("; "))
        })
    }
}
