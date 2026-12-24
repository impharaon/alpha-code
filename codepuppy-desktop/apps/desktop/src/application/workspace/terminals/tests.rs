//! Whose turn it is on the lane of the terminals, and which windows hear of what a program wrote.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Mutex;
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
}

impl PtySupervisor for Programs {
    fn open(
        &self,
        lease: &ResourceLease,
        _: &codepuppy_platform::pty::PtySessionSpec,
    ) -> Result<PtySessionHandle, PtyError> {
        Ok(lease.into())
    }

    fn write(&self, _: PtySessionHandle, _: &[u8]) -> Result<(), PtyError> {
        Ok(())
    }

    fn resize(&self, _: PtySessionHandle, _: PtySize) -> Result<(), PtyError> {
        Ok(())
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
    let programs = Arc::new(Programs { host: std::thread::current().id(), have: Mutex::default() });
    let mut environment = crate::HostEnvironment::system(|_| None);
    environment.clock = Arc::new(ManualClock::starting_at(started));
    environment.pty = Some(programs.clone());
    let config = crate::launch_config(Some(Path::new("/tmp/cp-terminals-workspace"))).unwrap();
    (composition.desktop_host(config, environment), programs)
}

/// A new terminal of `window`, whose program runs.
fn terminal(host: &DesktopHost, window: WindowId) -> LeaseId {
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
