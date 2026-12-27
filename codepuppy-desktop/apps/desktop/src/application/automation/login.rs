//! Whether the application starts when the user logs in. The system keeps that, so it is read again while a
//! window shows it: the user may change it in the settings of the system too.

use std::time::Duration;

use codepuppy_ui::system::{LoginItemPort, LoginItemState};

use super::*;

/// How often the system is asked while a window shows it.
const READ_EVERY: Duration = Duration::from_secs(10);

/// The entry of the application among what the system starts at a login.
pub(super) struct LoginSwitch {
    port: Arc<dyn LoginItemPort>,
    /// `None` until it was read, and for a program that can have none.
    state: Option<LoginItemState>,
    asked: Option<MonotonicInstant>,
}

impl LoginSwitch {
    /// Whether it is on, and whether the user has to allow it first.
    pub(super) const fn shown(&self) -> Option<(bool, bool)> {
        match self.state {
            Some(LoginItemState::On) => Some((true, false)),
            Some(LoginItemState::Off) => Some((false, false)),
            Some(LoginItemState::WaitsForApproval) => Some((true, true)),
            None => None,
        }
    }

    fn is_due(&self, now: MonotonicInstant) -> bool {
        self.asked.is_none_or(|asked| u128::from(now.saturating_elapsed_since(asked)) >= READ_EVERY.as_nanos())
    }
}

impl HostCore {
    /// Reads the switch now and then while a window shows it. Returns whether it asked.
    pub(super) fn follow_start_at_login(&mut self) -> bool {
        let is_shown = !self.windows.on_page(Surface::Automations).is_empty();
        let now = self.kernel.clock.monotonic();
        let own = self.own::<AutomationScope>();
        let Some(login) = own.login.as_ref().filter(|login| is_shown && login.is_due(now)) else { return false };
        let port = Arc::clone(&login.port);
        let read = move || -> Settle<AutomationScope> {
            let state = port.state().ok();
            Box::new(move |own, _, _| {
                if let Some(login) = &mut own.login {
                    login.state = state;
                }
                None
            })
        };
        if self.submit(Job::on(LaneName::Host, read).within(&[])).is_err() {
            return false;
        }
        if let Some(login) = &mut self.own::<AutomationScope>().login {
            login.asked = Some(now);
        }
        true
    }

    /// Has the system start the application when the user logs in, or not any more.
    pub(in crate::application) fn start_at_login(&mut self, window: WindowId, on: bool) -> Result<(), HostError> {
        if !self.own::<AutomationScope>().begins(window, &Press::Login)? {
            return Ok(());
        }
        let failed = if on { Message::AutomationLoginNotOn } else { Message::AutomationLoginNotOff };
        let port = self.automation.login.as_ref().map(|login| Arc::clone(&login.port));
        let begun = port.ok_or(HostError::OperationRefused(failed)).and_then(|port| {
            let turn = move || -> Settle<AutomationScope> {
                let turned = port.turn(on);
                Box::new(move |own, _, _| {
                    own.end_press(Some(window), Some(&Press::Login));
                    let state = turned.map_err(|_| HostError::OperationRefused(failed));
                    if let (Some(login), Ok(state)) = (&mut own.login, &state) {
                        login.state = Some(*state);
                    }
                    state.err()
                })
            };
            let turn = Job::on(LaneName::Host, turn).asked_in(window).within(&[]);
            Ok(self.submit(turn.if_lost(move |own, _, _| own.end_press(Some(window), Some(&Press::Login))))?)
        });
        self.own::<AutomationScope>().has_begun(window, &Press::Login, begun)
    }

    /// Opens the page of the system where the user allows it.
    pub(in crate::application) fn allow_start_at_login(&mut self, window: WindowId) -> Result<(), HostError> {
        let Some(login) = &mut self.own::<AutomationScope>().login else { return Ok(()) };
        // Whatever the user does there is read as soon as they are back.
        login.asked = None;
        let port = Arc::clone(&login.port);
        let open = move || -> Settle<AutomationScope> {
            let opened = port.open_settings();
            Box::new(move |_, _, _| opened.err().map(|_| HostError::OperationRefused(Message::AppOperationFailed)))
        };
        Ok(self.submit(Job::on(LaneName::Host, open).asked_in(window).within(&[]))?)
    }
}

impl DesktopHost {
    /// Lets the user have the application started by `port` when they log in.
    pub fn start_at_login_by(&self, port: Arc<dyn LoginItemPort>) {
        self.core.borrow_mut().own::<AutomationScope>().login = Some(LoginSwitch { port, state: None, asked: None });
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
pub(super) mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use codepuppy_contracts::system::SystemFailure;

    use super::*;

    /// The entry as the system keeps it.
    pub(in crate::application) struct Entry {
        state: Mutex<LoginItemState>,
        /// Whether the system does what it is asked.
        obeys: Mutex<Result<(), SystemFailure>>,
        /// Whether the user has to allow it before it is on.
        guarded: Mutex<bool>,
        asked: AtomicUsize,
        opened: AtomicUsize,
    }

    impl Default for Entry {
        fn default() -> Self {
            Self {
                state: Mutex::new(LoginItemState::Off),
                obeys: Mutex::new(Ok(())),
                guarded: Mutex::default(),
                asked: AtomicUsize::default(),
                opened: AtomicUsize::default(),
            }
        }
    }

    impl Entry {
        pub(in crate::application) fn is(&self) -> LoginItemState {
            *self.state.lock().unwrap()
        }

        /// The user changes it in the settings of the system.
        pub(in crate::application) fn becomes(&self, state: LoginItemState) {
            *self.state.lock().unwrap() = state;
        }

        pub(in crate::application) fn refuses(&self, refuses: bool) {
            *self.obeys.lock().unwrap() = if refuses { Err(SystemFailure::Unknown) } else { Ok(()) };
        }

        pub(in crate::application) fn is_guarded(&self) {
            *self.guarded.lock().unwrap() = true;
        }

        pub(in crate::application) fn asked(&self) -> usize {
            self.asked.load(Ordering::SeqCst)
        }

        pub(in crate::application) fn opened(&self) -> usize {
            self.opened.load(Ordering::SeqCst)
        }
    }

    impl LoginItemPort for Entry {
        fn state(&self) -> Result<LoginItemState, SystemFailure> {
            self.asked.fetch_add(1, Ordering::SeqCst);
            Ok(self.is())
        }

        fn turn(&self, on: bool) -> Result<LoginItemState, SystemFailure> {
            (*self.obeys.lock().unwrap())?;
            self.becomes(match (on, *self.guarded.lock().unwrap()) {
                (false, _) => LoginItemState::Off,
                (true, false) => LoginItemState::On,
                (true, true) => LoginItemState::WaitsForApproval,
            });
            Ok(self.is())
        }

        fn open_settings(&self) -> Result<(), SystemFailure> {
            self.opened.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }
}
