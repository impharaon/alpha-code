//! Trying a sound: the one that is chosen for an event is heard once.

use feature_settings::AlertKind;

use super::*;

const NOT_PLAYED: HostError = HostError::OperationRefused(Message::SettingsSoundNotPlayed);

impl HostCore {
    /// Plays the sound `window` shows for `kind`.
    pub(super) fn try_sound(&mut self, window: WindowId, kind: AlertKind) -> Result<(), HostError> {
        let settings = self.settings.shared_snapshot();
        let state = self.windows.get(&window).ok_or(HostError::UnknownWindow)?;
        let shown = self.settings_props(window, state, &settings).settings;
        let sound = shown.map(|ui| kind.sound(&ui.sounds).to_owned());
        let Some((player, sound)) = self.system.sounds().zip(sound) else { return Ok(()) };
        let play = move || -> Settle<SettingsScope> {
            let played = player.play(&sound);
            Box::new(move |_, _, _| played.is_err().then_some(NOT_PLAYED))
        };
        Ok(self.submit(Job::on(LaneName::Host, play).asked_in(window).within(&[]))?)
    }
}
