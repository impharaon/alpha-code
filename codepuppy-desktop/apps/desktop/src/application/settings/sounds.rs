//! Trying a sound: the one that is chosen for an event is heard once.

use feature_settings::AlertKind;

use super::*;

const NOT_PLAYED: HostError = HostError::OperationRefused(Message::SettingsSoundNotPlayed);

impl HostCore {
    /// Plays the sound `window` shows for `kind`.
    pub(super) fn try_sound(&mut self, window: WindowId, kind: AlertKind) -> Result<(), HostError> {
        let settings = self.settings.shared_snapshot();
        let state = self.windows.get(&window).ok_or(HostError::UnknownWindow)?;
        let shown = self.settings_props(state, &settings).settings;
        let sound = shown.map(|ui| kind.sound(&ui.sounds).to_owned());
        let Some((player, sound)) = self.settings.sounds.clone().zip(sound) else { return Ok(()) };
        let play = move || -> Settle<SettingsScope> {
            let played = player.play(&sound);
            Box::new(move |_, _, _| played.is_err().then_some(NOT_PLAYED))
        };
        Ok(self.submit(Job::on(LaneName::Host, play).asked_in(window).within(&[]))?)
    }
}

impl DesktopHost {
    /// Connects what plays the sounds. Until then none can be tried.
    pub fn connect_sounds(&self, player: Arc<dyn SoundPort>) {
        let mut core = self.core.borrow_mut();
        core.settings.sounds = Some(player);
        core.kernel.redraw();
    }
}
