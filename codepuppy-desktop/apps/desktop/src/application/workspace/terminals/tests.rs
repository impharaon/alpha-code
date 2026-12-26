//! Whose turn it is on the lane of the terminals, and which windows hear of what a program wrote.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread::ThreadId;

use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, EngineStorageRoots};
use codepuppy_contracts::ports::ManualClock;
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

/// Programs that write what they are told to; one that is told nothing waits for its user.
struct Programs {
    host: ThreadId,
    have: Mutex<BTreeMap<LeaseId, Has>>,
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
    /// Unread bytes currently held in the simulated PTY input buffer.
    pending_bytes: AtomicUsize,
    /// Maximum buffered bytes accepted by `write` before returning `WouldBlock` (`usize::MAX` = unlimited).
    input_capacity: AtomicUsize,
    /// Forced failure returned by `write` when set.
    write_error: Mutex<Option<PtyError>>,
    /// Forced failure returned by `open` when set.
    open_error: Mutex<Option<PtyError>>,
}

impl PtySupervisor for Programs {
    fn open(
        &self,
        lease: &ResourceLease,
        spec: &codepuppy_platform::pty::PtySessionSpec,
    ) -> Result<PtySessionHandle, PtyError> {
        if let Some(error) = *self.open_error.lock().unwrap() {
            return Err(error);
        }
        self.sizes.lock().unwrap().push(spec.size);
        Ok(lease.into())
    }

    fn write(&self, _: PtySessionHandle, input: &[u8]) -> Result<(), PtyError> {
        if let Some(error) = *self.write_error.lock().unwrap() {
            return Err(error);
        }
        let capacity = self.input_capacity.load(Ordering::SeqCst);
        let accepted = self.pending_bytes.try_update(Ordering::SeqCst, Ordering::SeqCst, |waiting| {
            waiting.checked_add(input.len()).filter(|total| *total <= capacity)
        });
        accepted.map_err(|_| PtyError::Io(std::io::ErrorKind::WouldBlock))?;
        self.written.lock().unwrap().extend_from_slice(input);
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

    fn release(&self, _: PtySessionHandle, _: Duration) -> Result<(), PtyError> {
        Ok(())
    }

    fn shutdown(&self, _: Instant) -> usize {
        0
    }
}

/// A host in a folder of its own, whose terminals run `Programs`. Its clock stands still.
fn host(name: &str) -> (DesktopHost, Arc<Programs>) {
    let started = codepuppy_platform::SystemClock::new().now_utc();
    let root = std::env::temp_dir().join(format!("cp-terminals-{name}-{}", started.epoch_millis()));
    let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(root).unwrap() };
    let composition = crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
    let programs = Arc::new(Programs {
        host: std::thread::current().id(),
        have: Mutex::default(),
        sizes: Mutex::default(),
        is_up: AtomicBool::new(true),
        is_broken: AtomicBool::new(false),
        asked: AtomicUsize::new(0),
        written: Mutex::default(),
        pending_bytes: AtomicUsize::new(0),
        input_capacity: AtomicUsize::new(usize::MAX),
        write_error: Mutex::default(),
        open_error: Mutex::default(),
    });
    let mut environment = crate::HostEnvironment::system(|_| None);
    environment.clock = Arc::new(ManualClock::starting_at(started));
    environment.pty = Some(programs.clone());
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
        host.core.borrow().workspace.terminals[last].instance.is_ended()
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
    host.core.borrow_mut().draw_terminal(lease);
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
        service: Arc::clone(&host.core.borrow().workspace.service),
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
        core.workspace.leases.record(workspace, reused_lease.clone());
        let mut instance = TerminalInstance::new(reused_lease.clone(), std::iter::empty(), Some(String::from("sh")));
        instance.begin_start(DEFAULT_TERMINAL_SIZE, true);
        instance.on_opened(reused_lease.generation, DEFAULT_TERMINAL_SIZE, |_| WriteStep::Refused);
        let term = Terminal { instance, session: PtySessionHandle::from(&reused_lease), start: None };
        core.workspace.terminals.insert(first_id, term);
        core.workspace.service.with_terminal(first_id, |screen| {
            screen.bind_generation(reused_lease.generation);
            screen.resize(80, 24);
        });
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
