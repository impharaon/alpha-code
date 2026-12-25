//! The sleep of the computer and the lock of its screen.
//!
//! While a chat or an automation works here, the computer does not go to sleep by itself: an engine that sleeps
//! loses its connection to the model. The screen goes dark and locks as always. Once it is locked nobody sees what
//! is done in the place of the user, and that ends.

use codepuppy_ui::system::PowerChange;

use super::*;

/// Keeps the computer awake for as long as it is there. Made and dropped on a lane.
pub type Hold = Box<dyn Send>;

/// What the sleep of this computer is held up with, and what ends with its lock.
#[derive(Clone, Default)]
pub struct AwakePorts {
    pub hold: Option<Arc<dyn Fn() -> Result<Hold, SystemFailure> + Send + Sync>>,
    /// Ends what is using the mouse, the keyboard and the screen for the user. Called on a lane, once for every
    /// window that hears of the lock.
    pub end_control: Option<Arc<dyn Fn() + Send + Sync>>,
}

#[derive(Default)]
enum Held {
    #[default]
    Nothing,
    /// It is being made or dropped.
    Moving,
    There(Hold),
    /// The system does not let it, and is not asked again for this work.
    Refused,
}

/// What the host keeps of it.
#[derive(Default)]
pub(super) struct Awake {
    ports: AwakePorts,
    held: Held,
}

impl Awake {
    pub(super) fn new(ports: AwakePorts) -> Self {
        Self { ports, ..Self::default() }
    }
}

impl HostCore {
    /// Holds up the sleep of the computer when work begins, and lets it go when the last of it ended.
    pub(in crate::application) fn follow_work(&mut self) {
        let Some(hold) = self.system.awake.ports.hold.clone() else { return };
        let works = self.server.engine().is_some_and(|engine| engine.has_running_turns());
        let job: Box<dyn FnOnce() -> Settle<SystemScope> + Send> =
            match (works, std::mem::replace(&mut self.system.awake.held, Held::Moving)) {
                (true, Held::Nothing) => Box::new(move || {
                    let held = hold().map_or(Held::Refused, Held::There);
                    Box::new(move |own, _, _| {
                        own.awake.held = held;
                        None
                    })
                }),
                (false, Held::There(held)) => Box::new(move || {
                    drop(held);
                    Box::new(|own, _, _| {
                        own.awake.held = Held::Nothing;
                        None
                    })
                }),
                (false, Held::Refused) => return self.system.awake.held = Held::Nothing,
                (_, held) => return self.system.awake.held = held,
            };
        let job = Job::on(LaneName::Control, job).within(&[]).lost_untold();
        if self.submit(job.if_lost(|own, _, _| own.awake.held = Held::Nothing)).is_err() {
            // The next look tries again.
            self.system.awake.held = Held::Nothing;
        }
    }

    fn end_control(&mut self) {
        let Some(end) = self.system.awake.ports.end_control.clone() else { return };
        let end = move || -> Settle<SystemScope> {
            end();
            Box::new(|_, _, _| None)
        };
        self.submit(Job::on(LaneName::Control, end).within(&[]).lost_untold()).ok();
    }
}

impl DesktopHost {
    /// The computer went to sleep or woke, or who sits at it left or came back.
    pub(crate) fn power_changed(&self, change: PowerChange) {
        match change {
            // What came due meanwhile starts now, and not with the next look at the clock.
            PowerChange::Woke { .. } => drop(self.on_system_wake()),
            PowerChange::UserLeft => self.core.borrow_mut().end_control(),
            PowerChange::WillSleep | PowerChange::UserIsBack => {}
        }
    }
}
