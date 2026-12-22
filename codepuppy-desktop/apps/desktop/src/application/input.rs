//! Input routing: keys and input-method events go to the focused text field or a bound command.

use super::*;

impl DesktopHost {
    /// The settings text field `focused` names in `window`, when the window shows the settings
    /// page and the field takes typing now; with its current text.
    pub(super) fn focused_settings_field(
        &self,
        window: WindowId,
        focused: Option<&str>,
    ) -> Option<(SettingsTextField, String)> {
        let field = SettingsTextField::from_key(focused?)?;
        let core = self.core.borrow();
        let state = core.windows.get(&window)?;
        if state.summary.surface != Surface::Settings {
            return None;
        }
        let settings = core.settings.shared_snapshot();
        let props = core.settings_props(state, &settings);
        if !props.editable(field) {
            return None;
        }
        Some((field, props.field_text(field)?))
    }

    /// Replaces the text of a settings field with what the user typed: the memory editor's text
    /// is the window's memory draft, every other field's is the window's text draft.
    pub(super) fn edit_settings_field(&self, window: WindowId, field: SettingsTextField, text: String) {
        if field == SettingsTextField::Memory {
            // A memory that cannot be read takes no typing; the key is still consumed.
            self.set_memory_draft(window, &text).ok();
            return;
        }
        let mut core = self.core.borrow_mut();
        if let Some(state) = core.windows.get_mut(&window) {
            state.text_drafts.insert(field, text);
        }
        core.generation += 1;
    }

    /// Text arriving in a settings field: a single-line field takes no line breaks.
    pub(super) fn typed_into(field: SettingsTextField, current: &str, typed: &str) -> String {
        let typed: String = if field.multiline() {
            typed.to_owned()
        } else {
            typed.chars().filter(|c| *c != '\n' && *c != '\r').collect()
        };
        format!("{current}{typed}")
    }

    /// Whether `focused` is the window's draft: the models page's draft box or the conversation
    /// composer. Both edit the same draft of the chat the window shows.
    pub(super) fn draft_focused(&self, window: WindowId, focused: Option<&str>) -> bool {
        let core = self.core.borrow();
        core.windows.get(&window).is_some_and(|state| match state.summary.surface {
            Surface::Models => focused == Some(feature_models::DRAFT_KEY),
            Surface::Conversation => focused == Some(feature_conversation::COMPOSER),
            _ => false,
        })
    }

    /// Whether `focused` is the open model picker's search field.
    pub(super) fn search_focused(&self, window: WindowId, focused: Option<&str>) -> bool {
        let core = self.core.borrow();
        focused == Some(feature_models::SEARCH_KEY)
            && core
                .windows
                .get(&window)
                .is_some_and(|state| state.summary.surface == Surface::Models && state.summary.picker_open)
    }

    /// Applies one edit of the picker's search field.
    pub(super) fn edit_search(&self, window: WindowId, edit: SearchEdit) {
        let action = {
            let core = self.core.borrow();
            let Some(state) = core.windows.get(&window) else { return };
            feature_models::edit_search(
                &models_binding::picker_props(&core.window_models(window), &state.picker_query),
                edit,
            )
        };
        // Changing the search text cannot fail.
        self.picker_action(window, action).ok();
    }

    /// Routes an input method event to the focused text: the models draft, or a settings text
    /// field. The open composition shows in the field without being part of it, and committed
    /// text is appended to it. Any other event, or one while nothing editable has focus, is not
    /// this window's.
    pub fn handle_ime(&self, window: WindowId, event: &Ime, focused: Option<&str>) -> bool {
        if let Some((field, current)) = self.focused_settings_field(window, focused) {
            let composing = match event {
                Ime::Preedit(text, ..) => Some((!text.is_empty()).then(|| (field, text.clone()))),
                Ime::Commit(_) | Ime::Disabled => Some(None),
                _ => None,
            };
            let Some(composing) = composing else { return false };
            {
                let mut core = self.core.borrow_mut();
                if let Some(state) = core.windows.get_mut(&window) {
                    state.composing = composing;
                }
                core.generation += 1;
            }
            if let Ime::Commit(text) = event {
                self.edit_settings_field(window, field, Self::typed_into(field, &current, text));
            }
            return true;
        }
        if self.search_focused(window, focused) {
            match event {
                Ime::Commit(text) => self.edit_search(window, SearchEdit::Append(text.clone())),
                Ime::Preedit(..) | Ime::Disabled => {}
                _ => return false,
            }
            return true;
        }
        if !self.draft_focused(window, focused) {
            return false;
        }
        let composing = match event {
            Ime::Preedit(text, ..) => Some((!text.is_empty()).then(|| text.clone())),
            Ime::Commit(_) | Ime::Disabled => Some(None),
            _ => None,
        };
        let Some(preedit) = composing else { return false };
        {
            let mut core = self.core.borrow_mut();
            if let Some(state) = core.windows.get_mut(&window) {
                state.preedit = preedit;
            }
            core.generation += 1;
        }
        if let Ime::Commit(text) = event {
            // A refused edit leaves the draft as it was; the commit is still consumed.
            self.models_action(window, ModelsAction::AppendDraft(text.clone())).ok();
        }
        true
    }

    /// Routes a key typed into a settings text field: text and backspace edit the field, Return
    /// starts a new line in the memory editor and applies a single-line field.
    pub(super) fn handle_settings_key(
        &self,
        window: WindowId,
        field: SettingsTextField,
        current: String,
        key: &Key,
    ) -> bool {
        match key {
            Key::Text(typed) => self.edit_settings_field(window, field, Self::typed_into(field, &current, typed)),
            Key::Backspace => {
                let mut text = current;
                if text.pop().is_some() {
                    self.edit_settings_field(window, field, text);
                }
            }
            Key::Enter if field.multiline() => self.edit_settings_field(window, field, format!("{current}\n")),
            Key::Enter => {
                if let Some(action) = field.apply(current) {
                    // A refused apply is shown in the window; the key is still consumed.
                    let taken = self.settings_action(window, action);
                    self.record_intent_result(window, taken);
                }
            }
            _ => return false,
        }
        true
    }

    /// Routes a key: typed text and backspace edit the focused models draft or settings text
    /// field; other keys run the command bound to them in the user's keybinds.
    pub fn handle_key(&self, window: WindowId, event: &KeyEvent, focused: Option<&str>) -> bool {
        let plain = !(event.mods.cmd || event.mods.ctrl || event.mods.alt || event.mods.logo);
        if plain
            && let Some((field, current)) = self.focused_settings_field(window, focused)
            && self.handle_settings_key(window, field, current, &event.key)
        {
            return true;
        }
        if plain && self.search_focused(window, focused) {
            let edit = match &event.key {
                Key::Text(text) => Some(SearchEdit::Append(text.clone())),
                Key::Backspace => Some(SearchEdit::DeleteBackward),
                _ => None,
            };
            if let Some(edit) = edit {
                self.edit_search(window, edit);
                return true;
            }
        }
        let typing = self.draft_focused(window, focused);
        let registry = {
            let core = self.core.borrow();
            let settings = core.settings.shared_snapshot();
            match &settings.ui {
                Some(ui) => CommandRegistry::from_overrides(&ui.value.keybinds),
                None => CommandRegistry::with_defaults(),
            }
        };
        if typing && plain {
            let action = match &event.key {
                Key::Text(text) => Some(ModelsAction::AppendDraft(text.clone())),
                Key::Backspace => Some(ModelsAction::DeleteBackward),
                _ => None,
            };
            if let Some(action) = action {
                // A refused edit leaves the draft as it was; the key is still consumed.
                self.models_action(window, action).ok();
                return true;
            }
        }
        match registry.lookup(event, KeyPlatform::current()) {
            Some(command) => {
                // A bound command is a press: a refused one leaves every domain as it was and the
                // window says why.
                let taken = self.run_command(window, command);
                self.record_intent_result(window, taken);
                true
            }
            None => false,
        }
    }
}
