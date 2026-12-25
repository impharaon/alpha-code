//! Scenario (`app.relaunch`): the application opens itself again. The host is the production one on a data root of
//! its own, and whatever would start or open something only takes a note.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/wave1.rs"]
mod fixtures;
#[path = "../support/packages.rs"]
mod packages;
#[path = "../support/production.rs"]
mod production;
#[path = "../support/desktop.rs"]
mod support;
#[path = "../support/wave2.rs"]
mod wave2;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use codepuppy_contracts::entities::WindowId;
use codepuppy_contracts::layout::BuildChannel;
use codepuppy_contracts::system::SystemFailure;
use codepuppy_desktop::application::system::SystemPorts;
use codepuppy_desktop::{CompositionProfile, DesktopHost, HostConfig, HostError, Surface, WindowShell};
use codepuppy_platform::system::relaunch::RelaunchPort;
use codepuppy_ui::host::Runtime;
use codepuppy_ui::{Command, Locale, Message};
use production::{CountingEngine, Outside, open_drawn, poll_until};
use support::TempRoot;

/// Starts nothing, and counts how often it was to.
#[derive(Default)]
struct Again {
    refuses: AtomicBool,
    arranged: AtomicUsize,
}

impl RelaunchPort for Again {
    fn once_ended(&self) -> Result<(), SystemFailure> {
        if self.refuses.load(Ordering::SeqCst) {
            return Err(SystemFailure::Unsupported);
        }
        self.arranged.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

struct Desktop {
    host: DesktopHost,
    window: WindowId,
    rt: Runtime<WindowShell>,
    _outside: Outside,
    _root: TempRoot,
}

impl Desktop {
    fn new(name: &str, system: SystemPorts) -> Self {
        let (root, mut outside) = (TempRoot::new(name, BuildChannel::Dev), Outside::new(CountingEngine::managed()));
        outside.system = system;
        let composed = outside.compose(&root, CompositionProfile::Production).unwrap();
        let host = composed.desktop_host(HostConfig { locale: Locale::ZhCn, ..outside.config() });
        let (window, rt) = open_drawn(&host, Surface::Conversation);
        Self { host, window, rt, _outside: outside, _root: root }
    }

    /// The menu runs `command`, and what it began has ended.
    fn runs(&mut self, command: Command) {
        self.host.run_command(self.window, command).unwrap();
        self.redraw();
        poll_until(&self.host, "the end of it", |host| host.pending_background_jobs() == 0);
        self.redraw();
    }

    fn redraw(&mut self) {
        self.rt.invalidate();
        self.rt.frame(1.0 / 60.0);
        self.rt.settle_all();
        self.rt.frame(0.0);
    }

    fn quits(&mut self) -> bool {
        self.rt.take_shell_request().is_some_and(|asked| format!("{asked:?}") == "Quit")
    }

    fn says(&self) -> Option<HostError> {
        self.host.job_error(self.window)
    }
}

const fn refused(why: Message) -> Option<HostError> {
    Some(HostError::OperationRefused(why))
}

#[test]
fn a_new_start_is_arranged_before_the_application_quits() {
    let again = Arc::<Again>::default();
    let ports = SystemPorts { relaunch: Some(again.clone()), ..SystemPorts::default() };
    let mut desktop = Desktop::new("relaunch", ports);
    desktop.runs(Command::Relaunch);
    assert_eq!((again.arranged.load(Ordering::SeqCst), desktop.says()), (1, None));
    assert!(desktop.quits(), "the application ends the way its menu ends it");

    // Without one the user would have quit and sit there.
    again.refuses.store(true, Ordering::SeqCst);
    desktop.runs(Command::Relaunch);
    assert_eq!((desktop.quits(), desktop.says()), (false, refused(Message::RelaunchFailed)));
}

#[test]
fn a_computer_without_one_says_so_and_nothing_quits() {
    let mut desktop = Desktop::new("relaunch-none", SystemPorts::default());
    assert_eq!(desktop.host.run_command(desktop.window, Command::Relaunch).err(), refused(Message::RelaunchFailed));
    assert!(!desktop.quits());
}
