//! Whose turn it is on the lane of the terminals, and which windows hear of what a program wrote.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex};
use std::thread::ThreadId;

use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, EngineStorageRoots};
use codepuppy_contracts::ports::{IdMintPort, ManualClock, SequentialIdMint};
use codepuppy_contracts::terminal::TerminalPoint;
use codepuppy_ui::{TerminalPlace, host::Env};
use codepuppy_workspace::MAX_SIZE_REFUSALS;

use super::*;
use crate::application::DEFAULT_CAPACITY;

/// What a program has for its terminal.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Has {
    /// This text, once.
    Said(&'static str),
    /// Something whenever the host asks.
    NoEnd,
    Ended,
}

/// Gate that pauses `Programs::open` until released by the test.
#[derive(Default)]
struct OpenGate {
    state: Mutex<(bool, bool)>,
    cv: Condvar,
}

impl OpenGate {
    fn hold(&self) {
        *self.state.lock().unwrap() = (true, false);
    }

    fn wait_entered(&self) {
        let mut guard = self.state.lock().unwrap();
        while !guard.1 {
            guard = self.cv.wait(guard).unwrap();
        }
    }

    fn release(&self) {
        let mut guard = self.state.lock().unwrap();
        guard.0 = false;
        self.cv.notify_all();
    }

    fn pause_if_held(&self) {
        let mut guard = self.state.lock().unwrap();
        if guard.0 {
            guard.1 = true;
            self.cv.notify_all();
            while guard.0 {
                guard = self.cv.wait(guard).unwrap();
            }
        }
    }
}

/// Programs that write what they are told to; one that is told nothing waits for its user.
struct Programs {
    host: ThreadId,
    have: Mutex<BTreeMap<LeaseId, Has>>,
    /// Extra output chunks popped by `take_output` (even on worker threads), for testing multi-chunk rounds.
    extra_output: Mutex<Vec<Vec<u8>>>,
    /// The size each was started with and those it was told since.
    sizes: Mutex<Vec<PtySize>>,
    /// One that still sets its terminal up cannot be told of a size.
    is_up: AtomicBool,
    /// The system does not do it.
    is_broken: AtomicBool,
    /// How often one was to be told a size.
    asked: AtomicUsize,
    /// Bytes accepted by `write`, in order.
    written: Mutex<Vec<u8>>,
    /// Bytes accepted by `write`, keyed by PTY session handle.
    written_by_session: Mutex<BTreeMap<(LeaseId, LeaseGeneration), Vec<u8>>>,
    /// Sessions passed to `release`, in order.
    released: Mutex<Vec<PtySessionHandle>>,
    /// Unread bytes currently held in the simulated PTY input buffer.
    pending_bytes: AtomicUsize,
    /// Maximum buffered bytes accepted by `write` before returning `WouldBlock` (`usize::MAX` = unlimited).
    input_capacity: AtomicUsize,
    /// Forced failure returned by `write` when set.
    write_error: Mutex<Option<PtyError>>,
    /// Forced failure returned by `open` when set.
    open_error: Mutex<Option<PtyError>>,
    /// Optional gate holding `open` in flight.
    open_gate: OpenGate,
}

impl PtySupervisor for Programs {
    fn open(
        &self,
        lease: &ResourceLease,
        spec: &codepuppy_platform::pty::PtySessionSpec,
    ) -> Result<PtySessionHandle, PtyError> {
        self.open_gate.pause_if_held();
        if let Some(error) = *self.open_error.lock().unwrap() {
            return Err(error);
        }
        self.sizes.lock().unwrap().push(spec.size);
        Ok(lease.into())
    }

    fn write(&self, session: PtySessionHandle, input: &[u8]) -> Result<(), PtyError> {
        if let Some(error) = *self.write_error.lock().unwrap() {
            return Err(error);
        }
        let capacity = self.input_capacity.load(Ordering::SeqCst);
        let accepted = self.pending_bytes.try_update(Ordering::SeqCst, Ordering::SeqCst, |waiting| {
            waiting.checked_add(input.len()).filter(|total| *total <= capacity)
        });
        accepted.map_err(|_| PtyError::Io(std::io::ErrorKind::WouldBlock))?;
        self.written.lock().unwrap().extend_from_slice(input);
        self.written_by_session
            .lock()
            .unwrap()
            .entry((session.lease, session.generation))
            .or_default()
            .extend_from_slice(input);
        Ok(())
    }

    fn resize(&self, _: PtySessionHandle, size: PtySize) -> Result<(), PtyError> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        if !self.is_up.load(Ordering::SeqCst) {
            return Err(PtyError::Io(std::io::ErrorKind::WouldBlock));
        }
        if self.is_broken.load(Ordering::SeqCst) {
            return Err(PtyError::Io(std::io::ErrorKind::Other));
        }
        self.sizes.lock().unwrap().push(size);
        Ok(())
    }

    fn takes_size(&self, _: PtySessionHandle) -> bool {
        self.is_up.load(Ordering::SeqCst)
    }

    fn take_output(&self, session: PtySessionHandle) -> Result<Vec<PtyOutputChunk>, PtyError> {
        if let Some(bytes) = self.extra_output.lock().unwrap().pop() {
            return Ok(vec![PtyOutputChunk { sequence: 0, bytes }]);
        }
        let mut have = self.have.lock().unwrap();
        let wrote = |text: &str| Ok(vec![PtyOutputChunk { sequence: 0, bytes: text.as_bytes().to_vec() }]);
        match have.get(&session.lease).copied() {
            Some(Has::Said(text)) => {
                have.remove(&session.lease);
                wrote(text)
            }
            // A round takes one bit of it, so the lane is never what the case waits for.
            Some(Has::NoEnd) if std::thread::current().id() == self.host => wrote("more\r\n"),
            Some(Has::Ended) => Err(PtyError::UnknownSession),
            Some(Has::NoEnd) | None => Ok(Vec::new()),
        }
    }

    fn release(&self, session: PtySessionHandle, _: Duration) -> Result<(), PtyError> {
        self.released.lock().unwrap().push(session);
        Ok(())
    }

    fn shutdown(&self, _: Instant) -> usize {
        0
    }
}

/// Minting port that always returns `fixed_lease` for `mint_lease_id`, exercising real lease-id reuse.
struct ReusingLeaseIds {
    inner: SequentialIdMint,
    fixed_lease: LeaseId,
}

impl IdMintPort for ReusingLeaseIds {
    fn mint_session_id(
        &self,
    ) -> Result<codepuppy_contracts::entities::SessionId, codepuppy_contracts::entities::IdError> {
        self.inner.mint_session_id()
    }
    fn mint_message_id(
        &self,
    ) -> Result<codepuppy_contracts::entities::MessageId, codepuppy_contracts::entities::IdError> {
        self.inner.mint_message_id()
    }
    fn mint_part_id(&self) -> Result<codepuppy_contracts::entities::PartId, codepuppy_contracts::entities::IdError> {
        self.inner.mint_part_id()
    }
    fn mint_request_id(
        &self,
    ) -> Result<codepuppy_contracts::entities::RequestId, codepuppy_contracts::entities::IdError> {
        self.inner.mint_request_id()
    }
    fn mint_window_id(&self) -> WindowId {
        self.inner.mint_window_id()
    }
    fn mint_lease_id(&self) -> LeaseId {
        self.fixed_lease
    }
}

/// A host in a folder of its own, whose terminals run `Programs`. Its clock stands still.
fn host(name: &str) -> (DesktopHost, Arc<Programs>) {
    host_with(name, |_| {})
}

fn host_with(name: &str, adapt: impl FnOnce(&mut crate::HostEnvironment)) -> (DesktopHost, Arc<Programs>) {
    let started = codepuppy_platform::SystemClock::new().now_utc();
    let root = std::env::temp_dir().join(format!("cp-terminals-{name}-{}", started.epoch_millis()));
    let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(root).unwrap() };
    let composition = crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
    let programs = Arc::new(Programs {
        host: std::thread::current().id(),
        have: Mutex::default(),
        extra_output: Mutex::default(),
        sizes: Mutex::default(),
        is_up: AtomicBool::new(true),
        is_broken: AtomicBool::new(false),
        asked: AtomicUsize::new(0),
        written: Mutex::default(),
        written_by_session: Mutex::default(),
        released: Mutex::default(),
        pending_bytes: AtomicUsize::new(0),
        input_capacity: AtomicUsize::new(usize::MAX),
        write_error: Mutex::default(),
        open_error: Mutex::default(),
        open_gate: OpenGate::default(),
    });
    let mut environment = crate::HostEnvironment::system(|_| None);
    environment.clock = Arc::new(ManualClock::starting_at(started));
    environment.pty = Some(programs.clone());
    adapt(&mut environment);
    let config = crate::launch_config(Some(Path::new("/tmp/cp-terminals-workspace"))).unwrap();
    (composition.desktop_host(config, environment), programs)
}

/// A new terminal of `window`, whose program runs.
fn terminal(host: &DesktopHost, window: WindowId) -> LeaseId {
    crate::application::workspace::tests::has_room(host, window);
    host.workspace_action(window, WorkspaceAction::NewTerminal).unwrap();
    host.flush_background();
    host.window_leases(window).last().unwrap().lease_id
}

/// One look at what the programs wrote, with the rounds that follow from it.
fn turn(host: &DesktopHost) {
    host.poll_background();
    host.flush_background();
}

/// Draws `windows` until nothing is left to draw.
fn settle(host: &DesktopHost, windows: &[WindowId]) {
    for _ in 0..3 {
        turn(host);
        windows.iter().for_each(|window| drop(host.present(*window, Env::new(false, 1.0), 1280.0)));
    }
    assert_eq!(stale(host, windows), vec![false; windows.len()]);
}

fn stale(host: &DesktopHost, windows: &[WindowId]) -> Vec<bool> {
    windows.iter().map(|window| host.is_stale(*window)).collect()
}

/// As in the released client, whose Chinese windows say so too.
#[test]
fn a_terminal_has_one_name_in_every_language() {
    let (host, _) = host("names");
    let window = host.open_window_with(Surface::Workspace, codepuppy_ui::Locale::ZhCn, None).window();
    let leases = [(); 2].map(|()| terminal(&host, window));
    let shown = || crate::application::workspace::tests::props(&host, window).terminals;
    assert_eq!(shown().iter().map(|tab| &*tab.title).collect::<Vec<_>>(), ["Terminal 1", "Terminal 2"]);
    let first = host.window_leases(window).into_iter().find(|lease| lease.lease_id == leases[0]).unwrap();
    host.workspace_action(window, WorkspaceAction::CloseTerminal { lease: first }).unwrap();
    terminal(&host, window);
    let mut titles: Vec<_> = shown().into_iter().map(|tab| tab.title).collect();
    titles.sort();
    assert_eq!(titles, ["Terminal 1", "Terminal 2"], "a free number is taken again");
}

/// The page is drawn after the press on a new terminal, and only then says how much room there is. The program
/// is there from the start in the size of its window; one that could not be told of another, because its
/// terminal was not set up yet, is told as soon as it is, although it writes nothing.
#[test]
fn a_terminal_starts_in_the_size_of_its_window_and_is_told_of_every_other() {
    let (host, programs) = host("sizes");
    let window = host.open_window(Surface::Workspace).window();
    let [first, second] = [(43, 98), (60, 40)].map(|(columns, rows)| PtySize { columns, rows });
    let fits = |PtySize { columns, rows }| {
        host.terminal_act(
            window,
            UiIntent::Terminal { terminal: TERMINAL_SCREEN_KEY, act: TerminalAct::Fits { columns, rows } },
        );
    };
    let told = || programs.sizes.lock().unwrap().clone();
    host.workspace_action(window, WorkspaceAction::NewTerminal).unwrap();
    turn(&host);
    fits(first);
    turn(&host);
    assert_eq!(told(), [first], "it never had another one");
    let lease = host.window_leases(window)[0].lease_id;
    let on_screen = || {
        let view = host.core.borrow().workspace.service.terminal(lease).unwrap().view;
        PtySize { columns: view.columns, rows: view.rows }
    };
    assert_eq!(on_screen(), first);

    programs.is_up.store(false, Ordering::SeqCst);
    fits(second);
    turn(&host);
    turn(&host);
    assert_eq!((told(), on_screen()), (vec![first], second));
    let asked = || programs.asked.load(Ordering::SeqCst);
    let before = asked();
    (0..5).for_each(|_| turn(&host));
    assert_eq!(asked(), before, "nobody asks while the answer is known");
    programs.is_up.store(true, Ordering::SeqCst);
    turn(&host);
    assert_eq!(told(), [first, second]);
    (0..5).for_each(|_| turn(&host));
    assert_eq!(asked(), before + 1, "it is told once");

    // One that cannot be told is asked a few times, and again with what it writes and with its next size.
    programs.is_broken.store(true, Ordering::SeqCst);
    fits(first);
    (0..10).for_each(|_| turn(&host));
    let refused = asked();
    assert_eq!(refused, before + 1 + usize::from(MAX_SIZE_REFUSALS));
    programs.is_broken.store(false, Ordering::SeqCst);
    programs.have.lock().unwrap().insert(lease, Has::Said("$ "));
    turn(&host);
    turn(&host);
    assert_eq!((told(), asked()), (vec![first, second, first], refused + 1));
}

/// More terminals than the lane has places, all but one of which write without an end. That one has its turn
/// all the same: here it is what says that its program ended.
#[test]
fn every_terminal_has_its_turn_however_much_the_others_write() {
    let (host, programs) = host("turns");
    let window = host.open_window(Surface::Workspace).window();
    let leases: Vec<LeaseId> = (0..=DEFAULT_CAPACITY).map(|_| terminal(&host, window)).collect();
    let (last, others) = leases.split_last().unwrap();
    *programs.have.lock().unwrap() =
        others.iter().map(|lease| (*lease, Has::NoEnd)).chain([(*last, Has::Ended)]).collect();
    let has_ended = (0..100).any(|_| {
        host.poll_background();
        // The rounds end; their receipts wait for the next look.
        std::thread::sleep(Duration::from_millis(20));
        host.core
            .borrow()
            .workspace
            .terminals
            .values()
            .any(|t| t.instance.lease().lease_id == *last && t.instance.is_ended())
    });
    assert!(has_ended, "nobody saw that its program ended");
}

/// What a program writes is new to the window that shows its screen and to no other: not to one beside it, nor to
/// its own while that shows something else. That it ended stands on its tab, whichever tab is open.
#[test]
fn what_a_program_writes_is_drawn_by_the_window_that_shows_it_alone() {
    let (host, programs) = host("windows");
    let windows @ [own, _] = [(); 2].map(|()| host.open_window(Surface::Workspace).window());
    let lease = terminal(&host, own);
    let has = |what| programs.have.lock().unwrap().insert(lease, what);
    let on_screen =
        |text: &str| host.core.borrow().workspace.service.terminal(lease).unwrap().view.text().contains(text);

    settle(&host, &windows);
    has(Has::Said("seen"));
    turn(&host);
    assert!(on_screen("seen"));
    assert_eq!(stale(&host, &windows), [true, false], "seen");

    host.workspace_action(own, WorkspaceAction::SelectTab(WorkspaceTab::Files)).unwrap();
    settle(&host, &windows);
    has(Has::Said("behind"));
    turn(&host);
    assert!(on_screen("behind"));
    assert_eq!(stale(&host, &windows), [false, false], "behind another page");

    has(Has::Ended);
    turn(&host);
    assert_eq!(stale(&host, &windows), [true, false], "its tab says that it ended");
}

/// 3-09: input the terminal did not take is not reported as taken, and a paste larger than the PTY's
/// 1 MiB input buffer is delivered in order with the keys that follow it.
#[test]
fn input_the_terminal_did_not_take_is_not_reported_as_taken() {
    let (host, programs) = host("input-taken");
    let window = host.open_window(Surface::Workspace).window();
    let _lease = terminal(&host, window);
    let screen = Some(TERMINAL_SCREEN_KEY);

    // 1 MiB + 1 byte paste followed by a key: chunked delivery preserves order and every byte.
    const ONE_MIB: usize = 1024 * 1024;
    programs.input_capacity.store(ONE_MIB, Ordering::SeqCst);
    let payload = "a".repeat(ONE_MIB) + "Z";
    assert!(host.paste_in_terminal(window, &payload, screen));
    let enter = KeyEvent { key: Key::Enter, mods: codepuppy_ui::host::Mods::NONE };
    assert!(host.key_in_terminal(window, &enter, screen));
    // Simulate the PTY draining its input buffer between polls.
    for _ in 0..4 {
        programs.pending_bytes.store(0, Ordering::SeqCst);
        turn(&host);
    }
    let received = programs.written.lock().unwrap().clone();
    assert_eq!(received.len(), ONE_MIB + 2, "every byte of the 1 MiB+1 paste and Enter must arrive");
    assert_eq!(&received[ONE_MIB..], b"Z\r", "paste tail and following key stay in order");

    // Ambiguous OS write failure reports unconfirmed (`HostError::Interrupted`) and never blindly replays.
    *programs.write_error.lock().unwrap() = Some(PtyError::Io(std::io::ErrorKind::Other));
    assert!(!host.paste_in_terminal(window, "ambiguous", screen));
    assert_eq!(host.job_error(window), Some(HostError::Interrupted));
    *programs.write_error.lock().unwrap() = None;
    turn(&host);
    assert_eq!(programs.written.lock().unwrap().len(), ONE_MIB + 2, "ambiguous write is never replayed blindly");

    // Once the session refuses writes (ended), paste, key and IME commit are NOT reported as taken
    // and report the refusal via record_intent_result.
    *programs.write_error.lock().unwrap() = Some(PtyError::UnknownSession);
    assert!(!host.paste_in_terminal(window, "lost", screen), "failed paste must not report taken");
    assert_eq!(host.job_error(window), Some(HostError::Workspace(DomainError::UnknownLease)));
    host.record_intent_result(window, Ok(()));
    assert!(!host.key_in_terminal(window, &enter, screen), "failed key must not report taken");
    assert_eq!(host.job_error(window), Some(HostError::Workspace(DomainError::UnknownLease)));
    host.record_intent_result(window, Ok(()));
    assert!(
        !host.ime_in_terminal(window, &Ime::Commit(String::from("词")), screen),
        "failed IME must not report taken"
    );
    assert_eq!(host.job_error(window), Some(HostError::Workspace(DomainError::UnknownLease)));
}

/// Repair #2: mouse, wheel and terminal auto-answers go through the same TerminalInput queue as pastes,
/// never interleaving into the middle of an in-flight paste.
#[test]
fn wheel_mouse_and_terminal_answers_wait_behind_an_in_flight_paste() {
    let (host, programs) = host("single-pty-writer");
    let window = host.open_window(Surface::Workspace).window();
    let lease = terminal(&host, window);
    let screen = Some(TERMINAL_SCREEN_KEY);

    // Enable SGR mouse + wheel reporting on the terminal screen.
    programs.have.lock().unwrap().insert(lease, Has::Said("\x1b[?1000h\x1b[?1006h"));
    turn(&host);

    const ONE_MIB: usize = 1024 * 1024;
    programs.input_capacity.store(ONE_MIB, Ordering::SeqCst);
    let payload = "a".repeat(2 * ONE_MIB);
    assert!(host.paste_in_terminal(window, &payload, screen));
    // Free just enough room for a small wheel/mouse/DSR report while the second 1 MiB of the paste is still queued.
    programs.pending_bytes.store(ONE_MIB - 128, Ordering::SeqCst);

    let at = TerminalPlace { point: TerminalPoint { line: 0, column: 2 }, row: 3 };
    host.terminal_act(
        window,
        UiIntent::Terminal {
            terminal: TERMINAL_SCREEN_KEY,
            act: TerminalAct::Wheel { at, lines: -1, held: HeldKeys::default() },
        },
    );
    // Also trigger a terminal DSR query (\x1b[6n -> answer \x1b[4;3R or \x1b[1;1R) while the paste is still queued.
    programs.have.lock().unwrap().insert(lease, Has::Said("\x1b[6n"));
    // Run the round (without clearing input_capacity first so paste stays partially queued while round finishes).
    let generation = host.window_leases(window).into_iter().find(|l| l.lease_id == lease).unwrap().generation;
    host.core.borrow_mut().draw_terminal(generation);
    host.flush_background();

    // Now drain the PTY buffer in polls until all queued bytes arrive.
    for _ in 0..8 {
        programs.pending_bytes.store(0, Ordering::SeqCst);
        turn(&host);
    }

    let received = programs.written.lock().unwrap().clone();
    assert!(
        received.len() > 2 * ONE_MIB,
        "paste plus trailing wheel and DSR reports must all arrive: {}",
        received.len()
    );
    assert!(
        received[..2 * ONE_MIB] == *payload.as_bytes(),
        "2 MiB paste must arrive byte-for-byte without interleaved wheel/mouse/DSR bytes"
    );
    let tail = String::from_utf8_lossy(&received[2 * ONE_MIB..]);
    assert!(tail.starts_with("\x1b[<65;"), "wheel report must follow the paste, got tail {tail:?}");
    assert!(tail.contains("\x1b[") && tail.ends_with('R'), "DSR answer must also follow the paste, got tail {tail:?}");
}

/// Repair #3: no 4 MiB cap on terminal pastes (4 MiB+1 and 20 MiB arrive whole in order), Ctrl+C drops
/// remaining queued input and goes first, pre-start input waits without size cap, and an ended terminal
/// reports the refusal via record_intent_result.
#[test]
fn unbounded_paste_ctrl_c_interrupt_and_ended_terminal_notice() {
    const ONE_MIB: usize = 1024 * 1024;
    let screen = Some(TERMINAL_SCREEN_KEY);

    // 1) Pre-start input >4 MiB waits in queue and delivers once the shell starts.
    let (host, programs) = host("unbounded-and-interrupt");
    let window = host.open_window(Surface::Workspace).window();
    host.workspace_action(window, WorkspaceAction::NewTerminal).unwrap();
    let pre_start = "p".repeat(4 * ONE_MIB + 1);
    assert!(host.paste_in_terminal(window, &pre_start, screen), "pre-start 4 MiB+1 paste must be accepted");
    crate::application::workspace::tests::has_room(&host, window);
    turn(&host);
    assert_eq!(programs.written.lock().unwrap().len(), 4 * ONE_MIB + 1);
    assert_eq!(programs.written.lock().unwrap().as_slice(), pre_start.as_bytes());
    programs.written.lock().unwrap().clear();

    // 2) Running terminal: 4 MiB + 1 byte and 20 MiB pastes arrive whole and in order under 1 MiB backpressure.
    programs.input_capacity.store(ONE_MIB, Ordering::SeqCst);
    let four_plus = "x".repeat(4 * ONE_MIB) + "!";
    assert!(host.paste_in_terminal(window, &four_plus, screen), "4 MiB+1 paste must be accepted");
    for _ in 0..8 {
        programs.pending_bytes.store(0, Ordering::SeqCst);
        turn(&host);
    }
    assert_eq!(programs.written.lock().unwrap().as_slice(), four_plus.as_bytes());
    programs.written.lock().unwrap().clear();

    let twenty_mib = "m".repeat(20 * ONE_MIB - 1) + "Z";
    assert!(host.paste_in_terminal(window, &twenty_mib, screen), "20 MiB paste must be accepted");
    for _ in 0..24 {
        programs.pending_bytes.store(0, Ordering::SeqCst);
        turn(&host);
    }
    let got_twenty = programs.written.lock().unwrap().clone();
    assert_eq!(got_twenty.len(), 20 * ONE_MIB);
    assert!(got_twenty.starts_with(b"mmmm") && got_twenty.ends_with(b"mmmZ"));
    assert!(got_twenty[..20 * ONE_MIB - 1].iter().all(|b| *b == b'm'));
    programs.written.lock().unwrap().clear();

    // 3) Ctrl+C drops the rest of a pending paste and sends \x03 first.
    let two_mib = "q".repeat(2 * ONE_MIB);
    assert!(host.paste_in_terminal(window, &two_mib, screen));
    assert_eq!(programs.written.lock().unwrap().len(), ONE_MIB);
    programs.pending_bytes.store(0, Ordering::SeqCst);
    let ctrl_c = KeyEvent {
        key: Key::Text(String::from("c")),
        mods: codepuppy_ui::host::Mods { ctrl: true, ..codepuppy_ui::host::Mods::NONE },
    };
    assert!(host.key_in_terminal(window, &ctrl_c, screen));
    for _ in 0..4 {
        programs.pending_bytes.store(0, Ordering::SeqCst);
        turn(&host);
    }
    let after_interrupt = programs.written.lock().unwrap().clone();
    assert_eq!(after_interrupt.len(), ONE_MIB + 1, "remaining queued paste must be dropped on Ctrl+C");
    assert_eq!(after_interrupt[ONE_MIB], 0x03, "Ctrl+C must arrive immediately after the already-sent bytes");

    // 4) Ended terminal reports refusal to the user via record_intent_result (never silent).
    let lease = host.window_leases(window).last().unwrap().lease_id;
    programs.have.lock().unwrap().insert(lease, Has::Ended);
    turn(&host);
    host.record_intent_result(window, Ok(()));
    assert_eq!(host.job_error(window), None);
    let enter = KeyEvent { key: Key::Enter, mods: codepuppy_ui::host::Mods::NONE };
    assert!(!host.paste_in_terminal(window, "lost", screen));
    assert_eq!(host.job_error(window), Some(HostError::Workspace(DomainError::UnknownLease)));
    host.record_intent_result(window, Ok(()));
    assert!(!host.key_in_terminal(window, &enter, screen));
    assert_eq!(host.job_error(window), Some(HostError::Workspace(DomainError::UnknownLease)));
    host.record_intent_result(window, Ok(()));
    assert!(!host.ime_in_terminal(window, &Ime::Commit(String::from("词")), screen));
    assert_eq!(host.job_error(window), Some(HostError::Workspace(DomainError::UnknownLease)));
}

/// Defect B: when a lease number is reused with a newer generation while an old round is settling,
/// neither the old terminal's late output nor its DSR auto-answers nor stale actions may touch the new terminal.
#[test]
fn reused_lease_id_never_receives_late_output_or_answers_from_prior_generation() {
    let (host, programs) = host("reused-lease-gen");
    let window = host.open_window(Surface::Workspace).window();
    let first_id = terminal(&host, window);
    let first_lease = host.window_leases(window).into_iter().find(|l| l.lease_id == first_id).unwrap();

    // Prepare an old Round from generation 1 carrying late output + DSR query `\x1b[6n`.
    let old_round = Round {
        buffer: host.core.borrow().workspace.terminals[&first_lease.generation].buffer.clone(),
        pty: programs.clone(),
        lease: first_lease.clone(),
        session: PtySessionHandle::from(&first_lease),
        size: None,
        acts: Vec::new(),
        output: vec![PtyOutputChunk { sequence: 0, bytes: b"OLD-GEN-SECRET\x1b[6n".to_vec() }],
    };

    // Close generation 1 and acquire a new terminal reusing the SAME LeaseId(first_id) at generation 2.
    host.workspace_action(window, WorkspaceAction::CloseTerminal { lease: first_lease.clone() }).unwrap();
    let workspace = host.chat(window).unwrap().workspace;
    let reused_lease = ResourceLease {
        lease_id: first_id,
        owner: LeaseOwner::Window { id: window },
        generation: LeaseGeneration::new(2),
    };
    {
        let mut core = host.core.borrow_mut();
        core.workspace
            .service
            .handle(WorkspaceCommand::AcquireLease { workspace: workspace.clone(), lease: reused_lease.clone() })
            .unwrap();
        core.workspace.leases.record(workspace.clone(), reused_lease.clone());
        let buffer = core.workspace.service.terminal_buffer(first_id).unwrap();
        buffer.change(|screen| {
            screen.bind_generation(reused_lease.generation);
            screen.resize(80, 24);
        });
        let mut instance = TerminalInstance::new(reused_lease.clone(), std::iter::empty(), Some(String::from("sh")));
        instance.begin_start(DEFAULT_TERMINAL_SIZE, true);
        instance.on_opened(reused_lease.generation, DEFAULT_TERMINAL_SIZE, |_| WriteStep::NotNow);
        let term =
            Terminal { instance, workspace, session: PtySessionHandle::from(&reused_lease), buffer, start: None };
        core.workspace.terminals.insert(reused_lease.generation, term);
    }
    programs.written.lock().unwrap().clear();

    // Stale action targeting generation 1 must be refused and never touch generation 2.
    let at = TerminalPlace { point: TerminalPoint { line: 0, column: 0 }, row: 0 };
    assert_eq!(
        host.workspace_action(
            window,
            WorkspaceAction::ActOnTerminal {
                lease: first_lease.clone(),
                act: TerminalAct::Wheel { at, lines: -1, held: HeldKeys::default() },
            },
        ),
        Err(HostError::Workspace(DomainError::UnknownLease)),
    );

    // Now the stale generation-1 round runs and settles.
    let done = old_round.run();
    {
        let mut core = host.core.borrow_mut();
        let mut effects = crate::application::receipts::Effects::new(crate::application::receipts::Standing::Current);
        core.own::<WorkspaceScope>().round_done(first_lease, done, &mut effects);
    }

    let screen_text = host.core.borrow().workspace.service.terminal(first_id).unwrap().view.text();
    assert!(
        !screen_text.contains("OLD-GEN-SECRET"),
        "late output from generation 1 must not appear in generation 2: {screen_text:?}"
    );
    assert!(
        programs.written.lock().unwrap().is_empty(),
        "DSR answer from generation 1 must not be written to generation 2: {:?}",
        programs.written.lock().unwrap()
    );
}

/// Defect C: when a session ends during round_done answer flush (while the window is on another tab),
/// owning windows must still be redrawn immediately so the tab says that it ended; and an engine
/// generation change while a terminal open is in flight must not swallow a startup failure.
#[test]
fn ending_on_round_flush_redraws_all_owning_windows_and_open_reports_failure_across_engine_change() {
    let (host, programs) = host("end-everywhere");
    let window = host.open_window(Surface::Workspace).window();
    let lease_id = terminal(&host, window);
    let lease = host.window_leases(window).into_iter().find(|l| l.lease_id == lease_id).unwrap();
    host.workspace_action(window, WorkspaceAction::SelectTab(WorkspaceTab::Files)).unwrap();
    settle(&host, &[window]);

    // Program emits DSR query `\x1b[6n` and exits before the answer is written.
    *programs.write_error.lock().unwrap() = Some(PtyError::UnknownSession);
    {
        let mut core = host.core.borrow_mut();
        let mut effects = crate::application::receipts::Effects::new(crate::application::receipts::Standing::Current);
        core.own::<WorkspaceScope>().round_done(lease, (Vec::new(), None, b"\x1b[1;1R".to_vec()), &mut effects);
    }
    assert!(
        host.is_stale(window),
        "window on Files tab must be redrawn immediately when its terminal ends during round flush"
    );

    // A terminal open failure across an engine generation change is still reported to the window and releases once.
    *programs.write_error.lock().unwrap() = None;
    *programs.open_error.lock().unwrap() = Some(PtyError::Spawn(std::io::ErrorKind::Other));
    host.record_intent_result(window, Ok(()));
    host.workspace_action(window, WorkspaceAction::NewTerminal).unwrap();
    host.core.borrow_mut().advance_engine_generation(EngineGeneration::new(99));
    host.flush_background();
    assert_eq!(host.job_error(window), Some(HostError::Workspace(DomainError::TerminalNotStarted)));
}

/// Defect D: if an in-flight resize fails after the window already returned to the size the PTY has,
/// no redundant retry is issued for the size the PTY already holds.
#[test]
fn failed_in_flight_resize_is_not_retried_when_window_returned_to_current_pty_size() {
    let (host, programs) = host("resize-last-only");
    let window = host.open_window(Surface::Workspace).window();
    let [first, second] = [(80, 24), (100, 30)].map(|(columns, rows)| PtySize { columns, rows });
    let fits = |PtySize { columns, rows }| {
        host.terminal_act(
            window,
            UiIntent::Terminal { terminal: TERMINAL_SCREEN_KEY, act: TerminalAct::Fits { columns, rows } },
        );
    };
    fits(first);
    let lease = terminal(&host, window);
    assert_eq!(*programs.sizes.lock().unwrap(), [first]);

    // Window asks for `second`, round starts while PTY temporarily refuses resize (`is_broken`),
    // and before the round settles the window returns to `first` (which the PTY ALREADY has!).
    programs.is_broken.store(true, Ordering::SeqCst);
    fits(second);
    host.poll_background();
    fits(first);
    host.poll_background();
    host.flush_background();

    programs.is_broken.store(false, Ordering::SeqCst);
    let asked_before = programs.asked.load(Ordering::SeqCst);
    turn(&host);
    assert_eq!(
        programs.asked.load(Ordering::SeqCst),
        asked_before,
        "must not retry resize for `first` when the PTY already has `first`"
    );
    let _ = lease;
}

/// Audit #2: every deferred flush (poll, after start, after round answers) hands on UnknownWrite,
/// tells the window it was typed in, and never sends the unconfirmed piece again.
#[test]
fn deferred_unknown_write_in_poll_open_and_round_reports_to_window_and_never_replays() {
    let (host, programs) = host("audit-2-unknown");
    let window = host.open_window(Surface::Workspace).window();
    let lease = terminal(&host, window);
    let screen = Some(TERMINAL_SCREEN_KEY);
    turn(&host);
    host.record_intent_result(window, Ok(()));

    // 1) Poll flush hits UnknownWrite after initial WouldBlock.
    *programs.write_error.lock().unwrap() = Some(PtyError::Io(std::io::ErrorKind::WouldBlock));
    assert!(host.paste_in_terminal(window, "deferred-poll", screen));
    assert_eq!(host.job_error(window), None);
    *programs.write_error.lock().unwrap() = Some(PtyError::Io(std::io::ErrorKind::Other));
    turn(&host);
    assert_eq!(host.job_error(window), Some(HostError::Interrupted), "poll flush must report UnknownWrite");
    *programs.write_error.lock().unwrap() = None;
    turn(&host);
    assert!(programs.written.lock().unwrap().is_empty(), "poll UnknownWrite piece must not replay");

    // 2) Round answer flush hits UnknownWrite.
    host.record_intent_result(window, Ok(()));
    *programs.write_error.lock().unwrap() = Some(PtyError::Io(std::io::ErrorKind::Other));
    programs.have.lock().unwrap().insert(lease, Has::Said("\x1b[6n"));
    turn(&host);
    assert_eq!(host.job_error(window), Some(HostError::Interrupted), "round flush must report UnknownWrite");
    *programs.write_error.lock().unwrap() = None;
    turn(&host);
    assert!(programs.written.lock().unwrap().is_empty(), "round UnknownWrite answer must not replay");

    // 3) Post-start flush hits UnknownWrite for pre-start typed input.
    let (host2, programs2) = self::host("audit-2-start");
    let window2 = host2.open_window(Surface::Workspace).window();
    host2.workspace_action(window2, WorkspaceAction::NewTerminal).unwrap();
    turn(&host2);
    host2.record_intent_result(window2, Ok(()));
    assert!(host2.paste_in_terminal(window2, "pre-start-cmd", screen));
    *programs2.write_error.lock().unwrap() = Some(PtyError::Io(std::io::ErrorKind::Other));
    crate::application::workspace::tests::has_room(&host2, window2);
    turn(&host2);
    assert_eq!(host2.job_error(window2), Some(HostError::Interrupted), "start flush must report UnknownWrite");
    *programs2.write_error.lock().unwrap() = None;
    turn(&host2);
    assert!(programs2.written.lock().unwrap().is_empty(), "start UnknownWrite piece must not replay");
}

/// Audit #3: reusing the same LeaseId through real NewTerminal produces a distinct workspace instance
/// number so an old round's late output and DSR answers never bleed into the new terminal.
#[test]
fn reused_lease_id_through_new_terminal_never_bleeds_old_output_or_answers() {
    let fixed = LeaseId::new(7);
    let (host, programs) = host_with("audit-3-reused-real", |env| {
        env.ids = Arc::new(ReusingLeaseIds { inner: SequentialIdMint::default(), fixed_lease: fixed });
    });
    let window = host.open_window(Surface::Workspace).window();
    let first_id = terminal(&host, window);
    assert_eq!(first_id, fixed);
    let first_lease = host.window_leases(window).into_iter().find(|l| l.lease_id == first_id).unwrap();

    // Capture a real Round from instance A with late output + DSR query.
    let old_round = Round {
        buffer: host.core.borrow().workspace.terminals[&first_lease.generation].buffer.clone(),
        pty: programs.clone(),
        lease: first_lease.clone(),
        session: PtySessionHandle::from(&first_lease),
        size: None,
        acts: Vec::new(),
        output: vec![PtyOutputChunk { sequence: 0, bytes: b"OLD-GEN-SECRET\x1b[6n".to_vec() }],
    };

    // Close A and create B through the REAL NewTerminal entry point (gets the SAME LeaseId(7)).
    host.workspace_action(window, WorkspaceAction::CloseTerminal { lease: first_lease.clone() }).unwrap();
    let second_id = terminal(&host, window);
    assert_eq!(second_id, fixed);
    let second_lease = host.window_leases(window).into_iter().find(|l| l.lease_id == second_id).unwrap();
    assert_ne!(
        first_lease.generation, second_lease.generation,
        "workspace instance counter must give B a new generation when LeaseId is reused"
    );
    programs.written.lock().unwrap().clear();

    // Run and settle A's late round after B is live.
    let done = old_round.run();
    {
        let mut core = host.core.borrow_mut();
        let mut effects = crate::application::receipts::Effects::new(crate::application::receipts::Standing::Current);
        core.own::<WorkspaceScope>().round_done(first_lease, done, &mut effects);
    }

    let screen_text = host.core.borrow().workspace.service.terminal(second_id).unwrap().view.text();
    assert!(!screen_text.contains("OLD-GEN-SECRET"), "B must not show A's late output: {screen_text:?}");
    assert!(programs.written.lock().unwrap().is_empty(), "B must not receive A's DSR answer");
}

/// Audit #4: IME composition belongs to the terminal it began in; switching terminals before commit
/// routes the commit to the original terminal (or nowhere + error if it ended), never to the newly focused one.
#[test]
fn ime_composition_belongs_to_the_terminal_it_began_in() {
    let (host, programs) = host("audit-4-ime");
    let window = host.open_window(Surface::Workspace).window();
    let lease_a_id = terminal(&host, window);
    let lease_b_id = terminal(&host, window);
    let leases = host.window_leases(window);
    let lease_a = leases.iter().find(|l| l.lease_id == lease_a_id).unwrap().clone();
    let lease_b = leases.iter().find(|l| l.lease_id == lease_b_id).unwrap().clone();
    let screen = Some(TERMINAL_SCREEN_KEY);
    let bytes_of = |lease: &ResourceLease| {
        programs
            .written_by_session
            .lock()
            .unwrap()
            .get(&(lease.lease_id, lease.generation))
            .cloned()
            .unwrap_or_default()
    };

    // Select A, start Chinese IME composition, switch to B (focus stays TERMINAL_SCREEN_KEY), then commit.
    host.workspace_action(window, WorkspaceAction::SelectTerminal { lease: lease_a.lease_id }).unwrap();
    assert!(host.ime_in_terminal(window, &Ime::Preedit(String::from("ni"), None, Vec::new()), screen));
    host.workspace_action(window, WorkspaceAction::SelectTerminal { lease: lease_b.lease_id }).unwrap();
    assert!(host.ime_in_terminal(window, &Ime::Commit(String::from("你")), screen));
    assert_eq!(bytes_of(&lease_a), "你".as_bytes(), "commit must go to terminal A where preedit began");
    assert!(bytes_of(&lease_b).is_empty(), "terminal B must NOT receive A's committed IME text");

    // Same across leave_composition poll between tab switch and late Commit.
    programs.written_by_session.lock().unwrap().clear();
    host.workspace_action(window, WorkspaceAction::SelectTerminal { lease: lease_a.lease_id }).unwrap();
    assert!(host.ime_in_terminal(window, &Ime::Preedit(String::from("hao"), None, Vec::new()), screen));
    host.workspace_action(window, WorkspaceAction::SelectTerminal { lease: lease_b.lease_id }).unwrap();
    host.leave_composition(window, screen);
    assert!(host.ime_in_terminal(window, &Ime::Commit(String::from("好")), screen));
    assert_eq!(bytes_of(&lease_a), "好".as_bytes(), "late commit after leave_composition must still go to A");
    assert!(bytes_of(&lease_b).is_empty(), "B must not receive late commit after leave_composition");

    // If A ends before Commit arrives while B has focus, Commit goes nowhere and reports error.
    programs.written_by_session.lock().unwrap().clear();
    host.workspace_action(window, WorkspaceAction::SelectTerminal { lease: lease_a.lease_id }).unwrap();
    assert!(host.ime_in_terminal(window, &Ime::Preedit(String::from("zao"), None, Vec::new()), screen));
    host.workspace_action(window, WorkspaceAction::SelectTerminal { lease: lease_b.lease_id }).unwrap();
    programs.have.lock().unwrap().insert(lease_a.lease_id, Has::Ended);
    turn(&host);
    host.record_intent_result(window, Ok(()));
    assert!(!host.ime_in_terminal(window, &Ime::Commit(String::from("早")), screen));
    assert_eq!(host.job_error(window), Some(HostError::Workspace(DomainError::UnknownLease)));
    assert!(bytes_of(&lease_a).is_empty() && bytes_of(&lease_b).is_empty());
}

/// Audit #6: a program that ended releases its active lease once right then while its tab and text stay
/// until closed; a failed start also releases its held lease (counted, not just error message).
#[test]
fn ended_program_and_failed_start_release_lease_once_while_ended_tab_keeps_text() {
    let (host, programs) = host("audit-6-release");
    let window = host.open_window(Surface::Workspace).window();
    let lease_id = terminal(&host, window);
    let lease = host.window_leases(window).into_iter().find(|l| l.lease_id == lease_id).unwrap();
    programs.have.lock().unwrap().insert(lease_id, Has::Said("kept-output"));
    turn(&host);
    assert_eq!(host.window_leases(window).len(), 1);

    // Program exits naturally: lease is released ONCE right then, while ended tab + text remain.
    programs.have.lock().unwrap().insert(lease_id, Has::Ended);
    turn(&host);
    assert!(host.window_leases(window).is_empty(), "active window lease must be released on natural program end");
    assert!(
        host.workspaces_snapshot().open[0].terminals.is_empty(),
        "workspace snapshot must hold no active lease after program end"
    );
    assert_eq!(programs.released.lock().unwrap().len(), 1, "PTY lease must be released once on program end");
    let shown = crate::application::workspace::tests::props(&host, window);
    assert_eq!(shown.terminals.len(), 1, "ended tab stays visible until user closes it");
    assert!(shown.terminals[0].ended && !shown.terminals[0].running);
    assert!(shown.terminal.unwrap().view.text().contains("kept-output"), "ended tab keeps its screen text");

    // Closing the ended tab removes the tab WITHOUT releasing the lease a second time.
    host.workspace_action(window, WorkspaceAction::CloseTerminal { lease }).unwrap();
    assert!(crate::application::workspace::tests::props(&host, window).terminals.is_empty());
    assert_eq!(programs.released.lock().unwrap().len(), 1, "closing an already-ended tab must not release twice");

    // Failed start releases its held lease once (counted in window_leases & snapshot).
    *programs.open_error.lock().unwrap() = Some(PtyError::Spawn(std::io::ErrorKind::Other));
    host.workspace_action(window, WorkspaceAction::NewTerminal).unwrap();
    assert_eq!(host.window_leases(window).len(), 1);
    host.flush_background();
    assert!(host.window_leases(window).is_empty(), "failed start must release window lease");
    assert!(host.workspaces_snapshot().open[0].terminals.is_empty(), "failed start must release workspace lease");
    assert_eq!(programs.released.lock().unwrap().len(), 2, "failed start releases lease once");
}

/// Audit #7: a size requested while the terminal is `Starting` is applied to BOTH PTY and screen once opened.
#[test]
fn resize_during_start_updates_both_pty_and_screen_once_opened() {
    let (host, programs) = host("audit-7-starting-resize");
    let window = host.open_window(Surface::Workspace).window();
    let [initial, wanted] = [(80, 24), (120, 40)].map(|(columns, rows)| PtySize { columns, rows });
    let fits = |PtySize { columns, rows }| {
        host.terminal_act(
            window,
            UiIntent::Terminal { terminal: TERMINAL_SCREEN_KEY, act: TerminalAct::Fits { columns, rows } },
        );
    };
    fits(initial);
    programs.open_gate.hold();
    host.workspace_action(window, WorkspaceAction::NewTerminal).unwrap();
    programs.open_gate.wait_entered();

    // Window resizes to 120x40 and polls while PTY open is still in flight (Starting).
    fits(wanted);
    host.poll_background();

    // Now open completes at 80x24; first resize fails, next resize succeeds.
    programs.is_broken.store(true, Ordering::SeqCst);
    programs.open_gate.release();
    turn(&host);
    programs.is_broken.store(false, Ordering::SeqCst);
    turn(&host);
    turn(&host);

    assert_eq!(programs.sizes.lock().unwrap().last().copied(), Some(wanted), "PTY must reach 120x40");
    let view = crate::application::workspace::tests::props(&host, window).terminal.unwrap().view;
    assert_eq!(PtySize { columns: view.columns, rows: view.rows }, wanted, "screen must also reach 120x40");
}

/// Audit #8: Round::run attempts a resize at most once per round even if more output arrives within 10ms.
#[test]
fn round_attempts_resize_at_most_once_per_round() {
    let (host, programs) = host("audit-8-single-resize");
    let window = host.open_window(Surface::Workspace).window();
    let lease_id = terminal(&host, window);
    let lease = host.window_leases(window).into_iter().find(|l| l.lease_id == lease_id).unwrap();

    programs.is_broken.store(true, Ordering::SeqCst);
    *programs.extra_output.lock().unwrap() = vec![b"chunk-3".to_vec(), b"chunk-2".to_vec()];
    let before = programs.asked.load(Ordering::SeqCst);
    let round = Round {
        buffer: host.core.borrow().workspace.terminals[&lease.generation].buffer.clone(),
        pty: programs.clone(),
        lease: lease.clone(),
        session: PtySessionHandle::from(&lease),
        size: Some(TerminalSize { columns: 100, rows: 30 }),
        acts: Vec::new(),
        output: vec![PtyOutputChunk { sequence: 0, bytes: b"chunk-1".to_vec() }],
    };
    let _ = round.run();
    assert_eq!(
        programs.asked.load(Ordering::SeqCst) - before,
        1,
        "Round::run must attempt resize at most once per round, never retrying stale size inside the output loop"
    );
}

/// Audit OBS-2: terminal start receipt redraws only windows showing that terminal, never an unrelated window.
#[test]
fn terminal_start_receipt_redraws_only_windows_showing_that_terminal() {
    let (host, programs) = host("audit-obs2-redraw");
    let windows @ [own, _other] = [(); 2].map(|()| host.open_window(Surface::Workspace).window());
    crate::application::workspace::tests::has_room(&host, own);
    settle(&host, &windows);

    programs.open_gate.hold();
    host.workspace_action(own, WorkspaceAction::NewTerminal).unwrap();
    programs.open_gate.wait_entered();
    // Draw both windows so neither is stale before the start receipt lands.
    windows.iter().for_each(|w| drop(host.present(*w, Env::new(false, 1.0), 1280.0)));
    assert_eq!(stale(&host, &windows), [false, false]);

    programs.open_gate.release();
    turn(&host);
    assert_eq!(
        stale(&host, &windows),
        [true, false],
        "start receipt must redraw the owning window showing the terminal, never an unrelated window"
    );
}
