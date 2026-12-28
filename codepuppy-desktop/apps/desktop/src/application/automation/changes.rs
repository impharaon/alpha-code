//! Changes of whether, when and where an automation is started. Each goes by where the automation is kept as its
//! turn comes, so there is one at a time for each automation, whichever window asks for it (`oneAtATime` of the
//! released `automation-ipc.ts`).

use codepuppy_automation::{AutomationChangeQueue, AutomationTask, ChangeOrigin, CloudWish, TaskOptions};
use codepuppy_contracts::entities::{AutomationId, CanonicalDirectory};

use super::in_cloud::cloud_owner;
use super::page::{Change, Press};
use super::*;

/// What a press asks for.
pub(super) enum Wish {
    Make(Box<Making>),
    Save { id: AutomationId, change: Change, ticket: u64 },
    Turn { id: AutomationId, enabled: bool },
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

    fn of(&self) -> Option<AutomationId> {
        match self {
            Self::Make(making) => Some(making.task.id.clone()),
            Self::Save { id, .. } | Self::Turn { id, .. } | Self::Remove(id) => Some(id.clone()),
            Self::Pause(_) => None,
        }
    }
}

#[derive(Default)]
pub(super) struct Changes(AutomationChangeQueue<(WindowId, Press), Wish>);

impl Changes {
    pub(super) fn ended(&mut self, window: WindowId, press: &Press) {
        self.0.finish(&(window, press.clone()));
    }
}

impl HostCore {
    pub(super) fn change_origin(&self) -> ChangeOrigin {
        ChangeOrigin { owner: cloud_owner(&self.account), epoch: self.account.epoch() }
    }

    pub(super) fn is_origin_current(&self, origin: &ChangeOrigin) -> bool {
        self.account.is_still(origin.epoch) && self.account.signed_in().as_ref() == origin.account()
    }

    pub(super) fn in_turn(&mut self, window: WindowId, wish: Wish) -> Result<(), HostError> {
        let key = (window, wish.press());
        let target = wish.of();
        let origin = self.change_origin();
        let Some((origin, wish)) = self.automation.changes.0.start_or_queue(key, target, origin, wish) else {
            return Ok(());
        };
        self.begin_change(window, origin, wish)
    }

    fn begin_change(&mut self, window: WindowId, origin: ChangeOrigin, wish: Wish) -> Result<(), HostError> {
        let ignore = || Arc::new(|_: &mut Own<'_, AutomationScope>, r: Result<(), HostError>| r.err());
        match wish {
            Wish::Make(making) => self.make_where_it_starts(window, origin, *making),
            Wish::Save { id, change, ticket } => self.save(window, origin, id, change, ticket),
            Wish::Turn { id, enabled } => self.run_cloud_wish(
                window,
                origin,
                Press::Enable(id.clone()),
                CloudWish::Turn { id, enabled },
                ignore(),
            ),
            Wish::Pause(paused) => {
                self.run_cloud_wish(window, origin, Press::PauseAll, CloudWish::PauseAll(paused), ignore())
            }
            Wish::Remove(id) => {
                self.run_cloud_wish(window, origin, Press::Remove(id.clone()), CloudWish::Remove(id), ignore())
            }
        }
    }

    pub(in crate::application) fn begin_waiting_changes(&mut self) {
        while let Some(((window, press), origin, wish)) = self.automation.changes.0.take_ready() {
            let begun = self.begin_change(window, origin, wish);
            if let Err(error) = self.own::<AutomationScope>().has_begun(window, &press, begun) {
                self.windows.tell(window, error);
            }
        }
    }
}
