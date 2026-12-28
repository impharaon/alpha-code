//! The language of the application. It is part of how the windows are, not of the settings: it can be picked
//! while those cannot be read. It is there from the first frame on, holds in every window at once, and without
//! a pick it is that of the system.

use codepuppy_workspace::InterfaceLanguage;

use super::*;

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

/// The language that was picked, or `otherwise`; and whether that could be read.
pub(in crate::application) fn picked_language(app_state: &AppStateFileStore, otherwise: Locale) -> (Locale, bool) {
    let stored = app_state.read();
    let picked = stored.as_ref().ok().and_then(|document| document.state().language);
    (picked.map_or(otherwise, locale_of), stored.is_ok())
}

impl SettingsScope {
    /// The windows spoke `spoken` until now; what they speak without a pick.
    const fn leave_language(&mut self, spoken: Locale) -> Locale {
        self.left_language = Some(spoken);
        self.system_language
    }

    /// The language that was left, unless `spoken` was picked since.
    fn language_left(&mut self, spoken: Locale) -> Option<Locale> {
        self.left_language.take().filter(|_| spoken == self.system_language)
    }
}

impl Own<'_, SettingsScope> {
    /// The row of `window` shows `locale`. Returns the edit that is, and what stores it for the next start.
    fn language_picked(
        &mut self,
        window: WindowId,
        locale: Locale,
        clock: Arc<dyn ClockPort>,
    ) -> Option<((&'static str, u64), Job<SettingsScope>)> {
        let action = SettingsAction::SetLanguage(locale);
        let edit = (action.saving_row()?, self.writer.number_edit());
        if let Some(part) = self.window(window) {
            part.rows.begin(edit.0, edit.1, action);
        }
        let (store, now) = (self.app_state.clone(), clock.monotonic());
        let write = move || -> Settle<SettingsScope> {
            let is_stored = store.update(AppStateCommand::SetLanguage(language_of(locale))).is_ok();
            let now = clock.monotonic();
            Box::new(move |own, _, _| {
                own.language_stored(window, edit, is_stored, now);
                None
            })
        };
        let write = Job::on(LaneName::Host, write).within(&[]).lost_untold();
        Some((edit, write.if_lost(move |own, _, _| own.language_stored(window, edit, false, now))))
    }

    /// The row of `window` says whether the next start has what was picked with the edit `seq` of `row`.
    fn language_stored(
        &mut self,
        window: WindowId,
        (row, seq): (&'static str, u64),
        is_stored: bool,
        now: MonotonicInstant,
    ) {
        if let Some(part) = self.window(window) {
            part.rows.settle(row, seq, (!is_stored).then_some(NOT_STORED), now);
        }
    }
}

impl HostCore {
    /// Every window speaks `locale` from now on.
    fn speak(&mut self, locale: Locale) {
        self.kernel.locale = locale;
        self.windows.values_mut().for_each(|state| state.summary.locale = locale);
        self.kernel.redraw();
    }

    /// What was picked is `stored`. The windows speak it now if that could not be read as they opened.
    pub(in crate::application) fn language_read(&mut self, stored: Option<InterfaceLanguage>) {
        if !std::mem::replace(&mut self.settings.is_language_known, true) {
            stored.map(locale_of).into_iter().for_each(|locale| self.speak(locale));
        }
    }

    /// `window` picks the language of every window. It holds at once; the row says whether the next start has it.
    pub(super) fn pick_language(&mut self, window: WindowId, locale: Locale) {
        self.settings.is_language_known = true;
        self.speak(locale);
        let clock = Arc::clone(&self.kernel.clock);
        let now = clock.monotonic();
        let Some((edit, write)) = self.own::<SettingsScope>().language_picked(window, locale, clock) else { return };
        if self.submit(write).is_err() {
            self.own::<SettingsScope>().language_stored(window, edit, false, now);
        }
    }

    /// The data root is emptied, and the pick with it.
    pub(in crate::application) fn language_cleared(&mut self) {
        let system = self.settings.leave_language(self.kernel.locale);
        self.speak(system);
    }

    /// Nothing of the data root was removed after all: the pick still holds, unless there is a new one.
    pub(in crate::application) fn language_returned(&mut self) {
        if let Some(left) = self.settings.language_left(self.kernel.locale) {
            self.speak(left);
        }
    }
}
