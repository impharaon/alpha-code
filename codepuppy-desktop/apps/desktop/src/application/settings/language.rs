//! The language of the application. It is part of how the windows are, not of the settings: it can be picked
//! while those cannot be read. It is there from the first frame on, holds in every window at once, and without
//! a pick it is that of the system.

use codepuppy_workspace::InterfaceLanguage;

use super::*;
use crate::application::workspace::store_app_state;

const NOT_STORED: HostError = HostError::OperationRefused(Message::SettingsLanguageNotSaved);

const fn locale_of(language: InterfaceLanguage) -> Locale {
    match language {
        InterfaceLanguage::Chinese => Locale::ZhCn,
        InterfaceLanguage::English => Locale::EnUs,
    }
}

const fn language_of(locale: Locale) -> InterfaceLanguage {
    match locale {
        Locale::ZhCn => InterfaceLanguage::Chinese,
        Locale::EnUs => InterfaceLanguage::English,
    }
}

/// The language that was picked, or `otherwise`. One that cannot be read is none.
pub(in crate::application) fn picked_language(app_state: &AppStateFileStore, otherwise: Locale) -> Locale {
    let picked = app_state.read().ok().and_then(|document| document.state().language);
    picked.map_or(otherwise, locale_of)
}

impl HostCore {
    /// Every window speaks `locale` from now on.
    fn speak(&mut self, locale: Locale) {
        self.kernel.locale = locale;
        self.windows.values_mut().for_each(|state| state.summary.locale = locale);
        self.kernel.redraw();
    }

    /// `window` picks the language of every window. It holds at once; the row says whether the next start has it.
    pub(super) fn pick_language(&mut self, window: WindowId, locale: Locale) {
        self.speak(locale);
        let action = SettingsAction::SetLanguage(locale);
        let Some(row) = action.saving_row() else { return };
        let (store, clock) = (self.settings.app_state.clone(), Arc::clone(&self.kernel.clock));
        let mut own = self.own::<SettingsScope>();
        let seq = own.writer.number_edit();
        if let Some(part) = own.window(window) {
            part.rows.begin(row, seq, action);
        }
        let settle = move |own: &mut Own<'_, SettingsScope>, refused, now| {
            if let Some(part) = own.window(window) {
                part.rows.settle(row, seq, refused, now);
            }
        };
        let write = move || -> Settle<SettingsScope> {
            let is_stored = store_app_state(&store, &AppStateCommand::SetLanguage(language_of(locale))).is_some();
            let now = clock.monotonic();
            Box::new(move |own, _, _| {
                settle(own, (!is_stored).then_some(NOT_STORED), now);
                None
            })
        };
        let now = self.kernel.clock.monotonic();
        let write = Job::on(LaneName::Host, write)
            .within(&[])
            .lost_untold()
            .if_lost(move |own, _, _| settle(own, Some(NOT_STORED), now));
        if self.submit(write).is_err() {
            settle(&mut self.own::<SettingsScope>(), Some(NOT_STORED), now);
        }
    }

    /// The data root is emptied, and the pick with it.
    pub(in crate::application) fn language_cleared(&mut self) {
        self.settings.left_language = Some(self.kernel.locale);
        self.speak(self.settings.system_language);
    }

    /// Nothing of the data root was removed after all: the pick still holds, unless there is a new one.
    pub(in crate::application) fn language_returned(&mut self) {
        let left = self.settings.left_language.take();
        if let Some(left) = left.filter(|_| self.kernel.locale == self.settings.system_language) {
            self.speak(left);
        }
    }
}
