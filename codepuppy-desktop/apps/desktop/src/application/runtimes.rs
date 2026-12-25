//! The large parts of the application that are fetched, for the page 运行环境: the host has them looked at, begins and
//! ends their fetch and draws the settings again when one got on. Nothing here waits for the disk or the network.

use codepuppy_settings::runtimes::{RuntimeId, RuntimeStatus, Runtimes, RuntimesPort};

use super::*;

pub(super) struct RuntimesScope {
    /// `None` where nothing fetches them.
    runtimes: Option<Arc<Runtimes>>,
    /// They are being looked at on a lane.
    is_looking: bool,
    /// As the settings were last drawn with.
    drawn: Vec<RuntimeStatus>,
}

/// Nothing else has it do anything.
pub(super) enum RuntimesEffect {}

impl RuntimesScope {
    pub(super) fn start(port: Option<Arc<dyn RuntimesPort>>) -> Self {
        Self { runtimes: port.map(Runtimes::new), is_looking: false, drawn: Vec::new() }
    }

    /// The application ends, and gives up what is on its way.
    pub(super) fn stop(&self) {
        self.runtimes.iter().for_each(|runtimes| runtimes.stop_all());
    }
}

/// Whether a page shows the same of both. It says how many percent of one are here.
fn look_alike(one: &RuntimeStatus, other: &RuntimeStatus) -> bool {
    one.id == other.id && one.percent() == other.percent() && (one.percent().is_some() || one == other)
}

impl HostCore {
    pub(super) fn runtimes_effect(&mut self, effect: RuntimesEffect) -> Result<(), HostError> {
        match effect {}
    }

    /// Draws the settings again when one of them got on. Returns whether one did.
    pub(super) fn follow_runtimes(&mut self) -> bool {
        let Some(runtimes) = &self.runtimes.runtimes else { return false };
        let now = runtimes.statuses();
        let drawn = &self.runtimes.drawn;
        if now.len() == drawn.len() && now.iter().zip(drawn).all(|(now, drawn)| look_alike(now, drawn)) {
            return false;
        }
        self.runtimes.drawn = now;
        for window in self.windows.on_page(Surface::Settings) {
            self.windows.redraw(window);
        }
        true
    }

    fn look_at_runtimes(&mut self) -> Result<(), HostError> {
        let Some(runtimes) = self.runtimes.runtimes.clone().filter(|_| !self.runtimes.is_looking) else {
            return Ok(());
        };
        let look = move || -> Settle<RuntimesScope> {
            runtimes.look();
            Box::new(|own, _, _| {
                own.is_looking = false;
                None
            })
        };
        let look = Job::on(LaneName::Files, look).within(&[]).lost_untold().if_lost(|own, _, _| own.is_looking = false);
        self.submit(look)?;
        self.runtimes.is_looking = true;
        Ok(())
    }
}

impl DesktopHost {
    /// Where each of the large parts is that the application fetches: nothing until [`Self::look_at_runtimes`] came
    /// back once, or where nothing fetches them.
    pub fn runtimes(&self) -> Vec<RuntimeStatus> {
        self.core.borrow().runtimes.runtimes.as_ref().map(|runtimes| runtimes.statuses()).unwrap_or_default()
    }

    /// Has a lane look what of them is on this computer. The page that shows them asks when it opens.
    pub fn look_at_runtimes(&self) -> Result<(), HostError> {
        self.core.borrow_mut().look_at_runtimes()
    }

    /// Has `id` fetched from now on. Returns whether there was something to fetch.
    pub fn fetch_runtime(&self, id: RuntimeId) -> bool {
        self.core.borrow().runtimes.runtimes.as_ref().is_some_and(|runtimes| runtimes.fetch(id))
    }

    /// Gives up the fetch of `id`. Returns whether it was on its way.
    pub fn stop_runtime(&self, id: RuntimeId) -> bool {
        self.core.borrow().runtimes.runtimes.as_ref().is_some_and(|runtimes| runtimes.stop(id))
    }
}
