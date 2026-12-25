//! Whose turn it is on the lane of the terminals, and which windows hear of what a program wrote.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread::ThreadId;

use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, EngineStorageRoots};
use codepuppy_contracts::ports::ManualClock;
use codepuppy_ui::host::Env;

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
}

impl PtySupervisor for Programs {
    fn open(
        &self,
        lease: &ResourceLease,
        spec: &codepuppy_platform::pty::PtySessionSpec,
    ) -> Result<PtySessionHandle, PtyError> {
        self.sizes.lock().unwrap().push(spec.size);
        Ok(lease.into())
    }

    fn write(&self, _: PtySessionHandle, input: &[u8]) -> Result<(), PtyError> {
        if let Some(error) = self.write_error.lock().unwrap().clone() {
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
    assert_eq!(refused, before + 1 + usize::from(SIZE_REFUSALS));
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
        host.core.borrow().workspace.terminals[last].program == Program::Ended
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

    // A paste that exceeds the bounded pending queue while the PTY is blocked is refused honestly.
    programs.input_capacity.store(0, Ordering::SeqCst);
    let oversized = "b".repeat(codepuppy_workspace::MAX_TERMINAL_INPUT_QUEUE + 1);
    assert!(!host.paste_in_terminal(window, &oversized, screen), "overflowing paste must not report taken");
    programs.input_capacity.store(usize::MAX, Ordering::SeqCst);

    // Once the session refuses writes (ended), paste, key and IME commit are NOT reported as taken.
    *programs.write_error.lock().unwrap() = Some(PtyError::UnknownSession);
    assert!(!host.paste_in_terminal(window, "lost", screen), "failed paste must not report taken");
    assert!(!host.key_in_terminal(window, &enter, screen), "failed key must not report taken");
    assert!(
        !host.ime_in_terminal(window, &Ime::Commit(String::from("词")), screen),
        "failed IME must not report taken"
    );
}
