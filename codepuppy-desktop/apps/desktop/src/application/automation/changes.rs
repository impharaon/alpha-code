//! Changes of whether, when and where an automation is started. Each goes by where the automation is kept as its
//! turn comes, so there is one at a time for each automation, whichever window asks for it (`oneAtATime` of the
//! released `automation-ipc.ts`).

use std::collections::VecDeque;

use codepuppy_contracts::entities::{AccountEpoch, AutomationId};

use super::page::Press;
use super::*;

/// A change that `press` of `window` asks for.
struct Wanted {
    window: WindowId,
    press: Press,
    /// Which automation it changes; `None` for all of them.
    of: Option<AutomationId>,
    /// Whoever was signed in. The cloud is told of it for nobody else.
    epoch: AccountEpoch,
}

impl Wanted {
    /// Whether it changes something that `other` changes as well.
    fn meets(&self, other: &Self) -> bool {
        self.of.is_none() || other.of.is_none() || self.of == other.of
    }
}

type Begin = Box<dyn FnOnce(&mut HostCore) -> Result<(), HostError> + Send + Sync>;

/// The changes that began and have not ended, and those that wait for them, the oldest first.
#[derive(Default)]
pub(super) struct Changes {
    begun: Vec<Wanted>,
    waiting: VecDeque<(Wanted, Begin)>,
}

impl Changes {
    /// Whether `wanted` waits: for one that has begun, or for one of the first `before` that wait themselves.
    fn has_to_wait(&self, wanted: &Wanted, before: usize) -> bool {
        let waiting = self.waiting.iter().take(before).map(|(other, _)| other);
        self.begun.iter().chain(waiting).any(|other| other.meets(wanted))
    }

    /// Whatever `press` of `window` asked for came to its end.
    pub(super) fn ended(&mut self, window: WindowId, press: &Press) {
        self.begun.retain(|wanted| (wanted.window, &wanted.press) != (window, press));
    }

    /// The account under which `press` of `window` asked for the change that has begun.
    pub(super) fn asked_under(&self, window: WindowId, press: &Press) -> Option<AccountEpoch> {
        self.begun.iter().find(|wanted| (wanted.window, &wanted.press) == (window, press)).map(|wanted| wanted.epoch)
    }

    /// The first one that does not have to wait any more.
    fn next(&mut self) -> Option<(Wanted, Begin)> {
        let turn = self.waiting.iter().enumerate().position(|(at, (wanted, _))| !self.has_to_wait(wanted, at))?;
        self.waiting.remove(turn)
    }
}

impl HostCore {
    /// Has `begin` make the change of `of` that `press` of `window` asks for, once every earlier one of it has
    /// ended. That is the case when the press has.
    pub(super) fn in_turn(
        &mut self,
        window: WindowId,
        press: Press,
        of: Option<AutomationId>,
        begin: impl FnOnce(&mut Self) -> Result<(), HostError> + Send + Sync + 'static,
    ) -> Result<(), HostError> {
        let wanted = Wanted { window, press, of, epoch: self.account.epoch() };
        let changes = &mut self.automation.changes;
        if changes.has_to_wait(&wanted, changes.waiting.len()) {
            changes.waiting.push_back((wanted, Box::new(begin)));
            return Ok(());
        }
        changes.begun.push(wanted);
        begin(self)
    }

    /// Begins the changes whose turn has come.
    pub(in crate::application) fn begin_waiting_changes(&mut self) {
        while let Some((wanted, begin)) = self.automation.changes.next() {
            let (window, press) = (wanted.window, wanted.press.clone());
            self.automation.changes.begun.push(wanted);
            let begun = begin(self);
            if let Err(error) = self.has_begun(window, &press, begun) {
                self.windows.tell(window, error);
            }
        }
    }
}
