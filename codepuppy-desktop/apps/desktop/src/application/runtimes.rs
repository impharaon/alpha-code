//! The large parts of the application that are fetched, for the page 运行环境: the host has them looked at, begins and
//! ends their fetch and draws the settings again when one got on. Nothing here waits for the disk or the network.

use codepuppy_settings::runtimes::{RuntimeId, RuntimeState, RuntimeStatus, Runtimes, RuntimesPort};
use codepuppy_ui::I18nCatalog;
use feature_settings::ComponentView;

use super::*;
use crate::bindings::components;

pub(super) struct RuntimesScope {
    /// `None` where nothing fetches them.
    runtimes: Option<Arc<Runtimes>>,
    /// They are being looked at on a lane.
    is_looking: bool,
    /// The window each was asked for in that is on its way since. It says how that ended.
    asked: BTreeMap<RuntimeId, WindowId>,
    /// As the settings were last drawn with.
    drawn: Vec<RuntimeStatus>,
}

/// Nothing else has it do anything.
pub(super) enum RuntimesEffect {}

impl RuntimesScope {
    pub(super) fn start(port: Option<Arc<dyn RuntimesPort>>) -> Self {
        Self { runtimes: port.map(Runtimes::new), is_looking: false, asked: BTreeMap::new(), drawn: Vec::new() }
    }

    /// The application ends, and gives up what is on its way.
    pub(super) fn stop(&self) {
        self.runtimes.iter().for_each(|runtimes| runtimes.stop_all());
    }

    /// How each of them is, as far as somebody looked.
    pub(super) fn statuses(&self) -> Vec<RuntimeStatus> {
        self.runtimes.as_ref().map(|runtimes| runtimes.statuses()).unwrap_or_default()
    }

    /// Handle to the runtime manager so data clear can stop and wait for in-flight downloads off the frame.
    pub(super) fn handle(&self) -> Option<Arc<Runtimes>> {
        self.runtimes.clone()
    }

    /// The parts as the settings of `window` show them, in the order of the page; `None` until somebody looked.
    pub(super) fn views(&self, window: WindowId, say: &I18nCatalog) -> Option<Vec<ComponentView>> {
        let statuses = match &self.runtimes {
            Some(runtimes) => runtimes.statuses(),
            // Nothing fetches them, so there is none for this computer.
            None => {
                let none =
                    |id| RuntimeStatus { id, state: RuntimeState::Unsupported, version: String::new(), bytes: 0 };
                RuntimeId::ALL.map(none).to_vec()
            }
        };
        let is_asked = |id| self.asked.get(id) == Some(&window);
        let views = statuses.iter().map(|status| components::fetched_view(status, is_asked(&status.id), say));
        (statuses.len() == RuntimeId::ALL.len()).then(|| views.collect())
    }

    /// Those of `now` whose fetch ended since the last look, with the window each was asked for in.
    fn take_ended(&mut self, now: &[RuntimeStatus]) -> Vec<(WindowId, RuntimeStatus)> {
        let ended = now.iter().filter(|status| !matches!(status.state, RuntimeState::Fetching(_)));
        ended.filter_map(|status| Some((self.asked.remove(&status.id)?, status.clone()))).collect()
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

    /// Draws the settings again when one of them got on, and has the window that asked for one say how that ended.
    /// Returns whether one did.
    pub(super) fn follow_runtimes(&mut self) -> bool {
        let Some(runtimes) = &self.runtimes.runtimes else { return false };
        let now = runtimes.statuses();
        for (window, status) in self.runtimes.take_ended(&now) {
            self.say_of_component(window, |say| Some(components::fetched_view(&status, false, say)));
        }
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

    /// `window` says for a moment how the installation of the part ended that `view` has.
    pub(super) fn say_of_component(
        &mut self,
        window: WindowId,
        view: impl FnOnce(&I18nCatalog) -> Option<ComponentView>,
    ) {
        let Some(state) = self.windows.get(&window) else { return };
        let say = I18nCatalog::new(state.summary.locale);
        if let Some(view) = view(&say) {
            self.say(window, components::ended(&view, &say));
        }
    }

    pub(super) fn look_at_runtimes(&mut self) -> Result<(), HostError> {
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
        self.core.borrow().runtimes.statuses()
    }

    /// Has a lane look what of them is on this computer. The page that shows them asks when it opens.
    pub fn look_at_runtimes(&self) -> Result<(), HostError> {
        self.core.borrow_mut().look_at_runtimes()
    }

    /// Has `id` fetched from now on, for the user of `window`. Returns whether there was something to fetch.
    pub fn fetch_runtime(&self, window: WindowId, id: RuntimeId) -> bool {
        let mut core = self.core.borrow_mut();
        if !core.data_clear.allows_writer(ClearWriterKind::Download) {
            return false;
        }
        let own = &mut core.runtimes;
        let is_begun = own.runtimes.as_ref().is_some_and(|runtimes| runtimes.fetch(id));
        if is_begun {
            own.asked.insert(id, window);
        }
        is_begun
    }

    /// Gives up the fetch of `id`. Returns whether it was on its way.
    pub fn stop_runtime(&self, id: RuntimeId) -> bool {
        self.core.borrow().runtimes.runtimes.as_ref().is_some_and(|runtimes| runtimes.stop(id))
    }
}
