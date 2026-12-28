//! Changes of whether, when and where an automation is started. Each is written down for whoever is signed in before
//! anything is done about it, and is carried out in its turn: `codepuppy-automation` says which one that is, whichever
//! window asked for it (`oneAtATime` of the released `automation-ipc.ts`).

use codepuppy_automation::{ChangeQueue, CloudWish};
use codepuppy_contracts::entities::{AutomationId, RequestId};

use super::in_cloud::in_ledger_change;
use super::page::Press;
use super::*;

/// The press of a window that waits for a change of this automation.
type Waiting = (WindowId, Press, Option<AutomationId>);
pub(super) type Changes = ChangeQueue<Waiting>;

impl Own<'_, AutomationScope> {
    /// What was done about the change `id` ended with `result`. As long as the ledger has it, it is owed and tried
    /// again another time: then nobody is told that it was not done, and a row goes on saying that it is saved.
    pub(super) fn change_settled(&mut self, id: &RequestId, result: Result<(), HostError>) -> Option<HostError> {
        if self.view.service().is_some_and(|service| service.is_owed(id)) {
            let left = self.changes.rest(id, |(_, press, _)| matches!(press, Press::Save(_)));
            if let Some((window, press, _)) = left {
                self.end_press(Some(window), Some(&press));
            }
            return None;
        }
        let waiting = self.changes.end(id)?;
        self.press_ended(waiting, result)
    }

    /// Tells the press how its change ended, in the place of the page it was made in. A failure nobody shows is
    /// returned.
    fn press_ended(&mut self, (window, press, of): Waiting, result: Result<(), HostError>) -> Option<HostError> {
        let failure = match (&press, of) {
            (Press::Save(ticket), _) => self.saved(window, *ticket, result),
            (Press::Make, Some(id)) => self.made(window, id, result),
            _ => result.err(),
        };
        self.end_press(Some(window), Some(&press));
        failure
    }
}

impl HostCore {
    /// Has `wish` written down, for its turn. `press` of `window` waits until it is done.
    pub(super) fn in_turn(&mut self, window: WindowId, press: Press, wish: CloudWish) -> Result<(), HostError> {
        let account = self.account.signed_in();
        let waiting = (window, press.clone(), wish.target().cloned());
        let accepted: Arc<Mutex<Option<RequestId>>> = Arc::default();
        let id = Arc::clone(&accepted);
        let job = AutomationJob {
            window: Some(window),
            press: None,
            change: in_ledger_change(move |service, ctx| {
                let id = service.accept_change(wish, account, ctx)?;
                *accepted.lock().unwrap_or_else(PoisonError::into_inner) = Some(id);
                Ok(())
            }),
            settled: Box::new(move |own, _, result| {
                match id.lock().unwrap_or_else(PoisonError::into_inner).take() {
                    Some(id) => own.changes.waits_for(id, waiting),
                    None => return own.press_ended(waiting, result.map_err(HostError::from)),
                }
                None
            }),
        };
        let job = self.automation.job(job, None).if_lost(move |own, _, effects| {
            own.end_press(Some(window), Some(&press));
            effects.look_again(AutomationEffect::ReadBack);
        });
        Ok(self.submit(job)?)
    }

    /// Carries out what is accepted and has its turn now, also what an earlier process left.
    pub(in crate::application) fn begin_waiting_changes(&mut self) {
        if self.may_begin().is_err() {
            return;
        }
        let (account, epoch, now) = (self.account.signed_in(), self.account.epoch(), self.kernel.clock.monotonic());
        loop {
            let AutomationScope { view, changes, .. } = &mut self.automation;
            let Some(service) = view.service() else { return };
            let Some(id) = changes.take_next(service, account.as_ref(), epoch, now) else {
                let quiet = changes.take_quiet(service);
                let mut own = self.own::<AutomationScope>();
                quiet.into_iter().for_each(|waiting| drop(own.press_ended(waiting, Ok(()))));
                return;
            };
            // A lane that is full takes it once one of its jobs has ended.
            if self.begin_change(id.clone()).is_err() {
                self.automation.changes.put_back(&id);
                return;
            }
        }
    }
}
