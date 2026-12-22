//! Input routing: keys and input-method events go to the focused text field or a bound command.

use feature_models::CustomProviderField;

use super::*;
use crate::windows::PageTextField;

/// Shown for each character composed into an API key.
const KEY_DOT: &str = "•";

/// Text arriving in a single-line field: it takes no line breaks.
fn single_line(typed: &str) -> String {
    typed.chars().filter(|c| *c != '\n' && *c != '\r').collect()
}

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
        let typed = if field.multiline() { typed.to_owned() } else { single_line(typed) };
        format!("{current}{typed}")
    }

    /// The page text field `focused` names in `window`, with its current text.
    fn focused_page_text(&self, window: WindowId, focused: Option<&str>) -> Option<(PageTextField, String)> {
        let core = self.core.borrow();
        let (field, text) = core.windows.get(&window)?.page_text(focused?)?;
        Some((field, text.to_owned()))
    }

    /// Replaces the text of a page text field with what the user typed.
    fn edit_page_text(&self, window: WindowId, field: PageTextField, text: String) {
        let mut core = self.core.borrow_mut();
        if let Some(state) = core.windows.get_mut(&window) {
            state.set_page_text(field, text);
        }
        core.generation += 1;
    }

    /// Keeps the composition the input method has open in the page text field or picker search keyed
    /// `field`, for that field to show; a committed or abandoned one is gone. `false` for an event that
    /// says nothing about a composition.
    fn compose_in_page(&self, window: WindowId, field: &'static str, event: &Ime) -> bool {
        let composition = match event {
            Ime::Preedit(text, ..) => text.as_str(),
            Ime::Commit(_) | Ime::Disabled => "",
            _ => return false,
        };
        let shown = if field == CustomProviderField::ApiKey.key() {
            KEY_DOT.repeat(composition.chars().count())
        } else {
            composition.to_owned()
        };
        let mut core = self.core.borrow_mut();
        if let Some(state) = core.windows.get_mut(&window) {
            state.page_composing = (!shown.is_empty()).then_some((field, shown));
        }
        core.generation += 1;
        true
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

    /// Routes an input method event to the focused text: the draft, a settings text field, the
    /// picker's search or a page's own text field. The open composition shows in the focused text
    /// without being part of it, and committed text is appended to it. Any other event, or one while nothing editable has focus, is not this window's.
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
            let taken = self.compose_in_page(window, feature_models::SEARCH_KEY, event);
            if let Ime::Commit(text) = event {
                self.edit_search(window, SearchEdit::Append(text.clone()));
            }
            return taken;
        }
        if let Some((field, current)) = self.focused_page_text(window, focused) {
            let taken = self.compose_in_page(window, field.key(), event);
            if let Ime::Commit(text) = event {
                self.edit_page_text(window, field, current + &single_line(text));
            }
            return taken;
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

    /// Routes a key: typed text and backspace edit the focused draft, settings text field, picker
    /// search or page text field; other keys run the command bound to them in the user's keybinds.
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
        if plain && let Some((field, current)) = self.focused_page_text(window, focused) {
            let edited = match &event.key {
                Key::Text(typed) => Some(current + &single_line(typed)),
                Key::Backspace => {
                    let mut text = current;
                    text.pop();
                    Some(text)
                }
                _ => None,
            };
            if let Some(text) = edited {
                self.edit_page_text(window, field, text);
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

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, EngineStorageRoots};
    use codepuppy_ui::host::Mods;
    use feature_automation::INSTRUCTIONS_INPUT_KEY;
    use feature_conversation::ATTACHMENT_INPUT;
    use feature_models::CustomProviderForm;
    use feature_workspace::FOLDER_INPUT_KEY;

    use super::*;

    /// A host over a data root that these tests never write.
    fn host(name: &str) -> DesktopHost {
        let root = std::env::temp_dir().join(format!("cp-input-{name}"));
        let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(root).unwrap() };
        let composition = crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
        crate::desktop_host(&composition, None).unwrap()
    }

    fn press(host: &DesktopHost, window: WindowId, focused: &str, key: Key) -> bool {
        host.handle_key(window, &KeyEvent { key, mods: Mods::NONE }, Some(focused))
    }

    fn read<T>(host: &DesktopHost, window: WindowId, read: impl FnOnce(&WindowState) -> T) -> T {
        read(host.core.borrow().windows.get(&window).unwrap())
    }

    #[test]
    fn typing_into_a_page_text_field_edits_that_windows_draft_on_that_page_only() {
        let host = host("fields");
        let window = host.open_window(Surface::Workspace).window();
        let other = host.open_window(Surface::Workspace).window();

        assert!(press(&host, window, FOLDER_INPUT_KEY, Key::Text(String::from("/项目/ab"))));
        assert!(press(&host, window, FOLDER_INPUT_KEY, Key::Backspace));
        let composing = Ime::Preedit(String::from("yan shi"), None, Vec::new());
        assert!(host.handle_ime(window, &composing, Some(FOLDER_INPUT_KEY)));
        assert!(host.handle_ime(window, &Ime::Commit(String::from("演示\n")), Some(FOLDER_INPUT_KEY)));
        assert_eq!(read(&host, window, |state| state.workspace_folder_input.clone()), "/项目/a演示");
        assert_eq!(read(&host, other, |state| state.workspace_folder_input.clone()), "");

        // The conversation page has an attachment field and no folder field.
        host.set_surface(window, Surface::Conversation);
        assert!(!press(&host, window, FOLDER_INPUT_KEY, Key::Text(String::from("x"))));
        assert!(press(&host, window, ATTACHMENT_INPUT, Key::Text(String::from("/图.png"))));
        assert_eq!(read(&host, window, |state| state.attachment_input.clone()), "/图.png");
        assert_eq!(read(&host, window, |state| state.workspace_folder_input.clone()), "/项目/a演示");
    }

    /// The open composition `window`'s page shows in the field keyed `key`.
    fn composition(host: &DesktopHost, window: WindowId, key: &str) -> Option<String> {
        match host.page(window)?.find(key)? {
            Node::Textbox { preedit, .. } => preedit.clone(),
            _ => None,
        }
    }

    #[test]
    fn an_open_composition_shows_in_every_page_text_field_and_is_gone_once_committed_or_dropped() {
        let host = host("composition");
        let window = host.open_window(Surface::Workspace).window();
        {
            let mut core = host.core.borrow_mut();
            let state = core.windows.get_mut(&window).unwrap();
            state.custom_provider_form = Some(CustomProviderForm::default());
            state.summary.picker_open = true;
        }
        let name = CustomProviderField::Name.key();
        let api_key = CustomProviderField::ApiKey.key();
        let fields = [
            (Surface::Workspace, FOLDER_INPUT_KEY, "yan"),
            (Surface::Conversation, ATTACHMENT_INPUT, "yan"),
            (Surface::Automations, INSTRUCTIONS_INPUT_KEY, "yan"),
            (Surface::Models, feature_models::SEARCH_KEY, "yan"),
            (Surface::Models, name, "yan"),
            // An API key is never on screen, not even while it is composed.
            (Surface::Models, api_key, "•••"),
        ];
        let compose = |text: &str| Ime::Preedit(String::from(text), None, Vec::new());
        for (surface, field, shown) in fields {
            host.set_surface(window, surface);
            for end in [Ime::Commit(String::from("演")), Ime::Disabled, compose("")] {
                assert!(host.handle_ime(window, &compose("yan"), Some(field)));
                assert_eq!(composition(&host, window, field).as_deref(), Some(shown), "{field}");
                assert!(host.handle_ime(window, &end, Some(field)));
                assert_eq!(composition(&host, window, field), None, "{field} after {end:?}");
            }
        }
        assert_eq!(read(&host, window, |state| state.workspace_folder_input.clone()), "演", "only the commit is kept");
    }

    #[test]
    fn the_custom_endpoint_form_takes_typing_only_while_it_is_open() {
        let host = host("form");
        let window = host.open_window(Surface::Models).window();
        let key = CustomProviderField::ApiKey.key();
        assert!(!press(&host, window, key, Key::Text(String::from("sk"))));

        host.core.borrow_mut().windows.get_mut(&window).unwrap().custom_provider_form =
            Some(CustomProviderForm::default());
        for field in CustomProviderField::ALL {
            assert!(press(&host, window, field.key(), Key::Text(format!("{field:?}"))));
        }
        let form = read(&host, window, |state| state.custom_provider_form.clone()).unwrap();
        for field in CustomProviderField::ALL {
            assert_eq!(form.text(field), format!("{field:?}"));
        }
    }
}
