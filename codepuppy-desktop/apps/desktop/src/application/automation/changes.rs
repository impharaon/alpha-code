//! Changes of whether, when and where an automation is started. Each goes by where the automation is kept as its
//! turn comes, so there is one at a time for each automation, whichever window asks for it (`oneAtATime` of the
//! released `automation-ipc.ts`).

use std::collections::VecDeque;

use codepuppy_automation::{AutomationTask, TaskOptions};
use codepuppy_contracts::entities::{AccountEpoch, AutomationId, CanonicalDirectory};

use super::page::{Change, Press};
use super::*;

/// What a press asks for.
pub(super) enum Wish {
    Make(Box<Making>),
    /// The change `ticket` of an automation.
    Save {
        id: AutomationId,
        change: Change,
        ticket: u64,
    },
    Turn {
        id: AutomationId,
        enabled: bool,
    },
    Pause(bool),
    Remove(AutomationId),
}

/// A new automation, and where it is to be started.
pub(super) struct Making {
    pub(super) task: AutomationTask,
    pub(super) project: Option<CanonicalDirectory>,
    pub(super) options: TaskOptions,
    pub(super) in_cloud: bool,
}

impl Wish {
    fn press(&self) -> Press {
        match self {
            Self::Make(_) => Press::Make,
            Self::Save { ticket, .. } => Press::Save(*ticket),
            Self::Turn { id, .. } => Press::Enable(id.clone()),
            Self::Pause(_) => Press::PauseAll,
            Self::Remove(id) => Press::Remove(id.clone()),
        }
    }

    /// Which automation it changes; `None` for all of them.
    fn of(&self) -> Option<AutomationId> {
        match self {
            Self::Make(making) => Some(making.task.id.clone()),
            Self::Save { id, .. } | Self::Turn { id, .. } | Self::Remove(id) => Some(id.clone()),
            Self::Pause(_) => None,
        }
    }
}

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

/// The changes that began and have not ended, and those that wait for them, the oldest first.
#[derive(Default)]
pub(super) struct Changes {
    begun: Vec<Wanted>,
    waiting: VecDeque<(Wanted, Wish)>,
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
    fn next(&mut self) -> Option<(Wanted, Wish)> {
        let turn = self.waiting.iter().enumerate().position(|(at, (wanted, _))| !self.has_to_wait(wanted, at))?;
        self.waiting.remove(turn)
    }
}

impl HostCore {
    /// Begins what `window` wishes once every earlier change of the same has ended. That is the case when its
    /// press has.
    pub(super) fn in_turn(&mut self, window: WindowId, wish: Wish) -> Result<(), HostError> {
        let wanted = Wanted { window, press: wish.press(), of: wish.of(), epoch: self.account.epoch() };
        let changes = &mut self.automation.changes;
        if changes.has_to_wait(&wanted, changes.waiting.len()) {
            changes.waiting.push_back((wanted, wish));
            return Ok(());
        }
        changes.begun.push(wanted);
        self.begin_change(window, wish)
    }

    fn begin_change(&mut self, window: WindowId, wish: Wish) -> Result<(), HostError> {
        match wish {
            Wish::Make(making) => self.make_where_it_starts(window, *making),
            Wish::Save { id, change, ticket } => self.save(window, id, change, ticket),
            Wish::Turn { id, enabled } => self.turn_where_it_is(window, id, enabled),
            Wish::Pause(paused) => self.pause_on_both_sides(window, paused),
            Wish::Remove(id) => self.remove_where_it_is(window, id),
        }
    }

    /// Begins the changes whose turn has come.
    pub(in crate::application) fn begin_waiting_changes(&mut self) {
        while let Some((wanted, wish)) = self.automation.changes.next() {
            let (window, press) = (wanted.window, wanted.press.clone());
            self.automation.changes.begun.push(wanted);
            let begun = self.begin_change(window, wish);
            if let Err(error) = self.has_begun(window, &press, begun) {
                self.windows.tell(window, error);
            }
        }
    }
}
