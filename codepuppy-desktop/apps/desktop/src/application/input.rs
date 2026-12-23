//! Input routing: keys and input-method events go to the focused text field or a bound command, a
//! paste goes to the focused text field, and dropped files and folders to the chat and the workspace.

use std::path::{Path, PathBuf};

use codepuppy_platform::directory_identity;
use codepuppy_ui::EditChord;
use feature_models::CustomProviderField;

use self::background::HostApply;
use super::*;
use crate::shell::{DropInbox, DroppedPaths, EditedField, TextEditing};
use crate::windows::PageTextField;

/// Shown for each character composed into an API key.
const KEY_DOT: &str = "•";

/// Text arriving in a single-line field: it takes no line breaks.
fn single_line(typed: &str) -> String {
    typed.chars().filter(|c| *c != '\n' && *c != '\r').collect()
}

fn lock(inbox: &DropInbox) -> MutexGuard<'_, Vec<DroppedPaths>> {
    inbox.lock().unwrap_or_else(PoisonError::into_inner)
}

impl DesktopHost {
    /// The text field that has the focus in `window`, with its text.
    fn edited_field(&self, window: WindowId, focused: Option<&str>) -> Option<(String, EditedField, String)> {
        let key = focused?.to_owned();
        if let Some((field, text)) = self.focused_settings_field(window, focused) {
            return Some((key, EditedField::Setting(field), text));
        }
        if self.search_focused(window, focused) {
            let core = self.core.borrow();
            return Some((key, EditedField::Search, core.windows.get(&window)?.picker_query.clone()));
        }
        if let Some((field, text)) = self.focused_page_text(window, focused) {
            return Some((key, EditedField::Page(field), text));
        }
        let draft = self.draft_key(window).filter(|_| self.draft_focused(window, focused))?;
        Some((key, EditedField::Draft(draft), self.draft(window)))
    }

    /// Replaces the text of the field `editing` is in. A refused edit leaves it as it was.
    fn replace_text(&self, window: WindowId, editing: &mut TextEditing, text: String) {
        let Some(field) = editing.replaced_with(&text) else { return };
        match field {
            EditedField::Setting(field) => self.edit_settings_field(window, field, text),
            EditedField::Search => {
                self.picker_action(window, PickerAction::SetSearchQuery(text)).ok();
            }
            EditedField::Page(field) => self.edit_page_text(window, field, text),
            EditedField::Draft(_) => {
                self.conversation_action(window, ConversationAction::EditDraft(text)).ok();
            }
        }
    }

    /// Edits the focused text by a key that concerns all of it: select all, undo, and what is typed or
    /// erased over the selected text. Whether the key is spent; typed text is not, it is still to be
    /// added. Any other key lets go of the selection.
    pub(crate) fn edit_before_key(
        &self,
        window: WindowId,
        event: &KeyEvent,
        focused: Option<&str>,
        editing: &mut TextEditing,
    ) -> bool {
        editing.follow(self.edited_field(window, focused));
        if !editing.has_field() {
            return false;
        }
        match EditChord::of(event, KeyPlatform::current()) {
            Some(EditChord::SelectAll) => {
                editing.select_all();
                return true;
            }
            Some(EditChord::Undo) => {
                if let Some(before) = editing.undo() {
                    self.replace_text(window, editing, before);
                }
                return true;
            }
            None => {}
        }
        if event.mods.cmd || event.mods.ctrl || event.mods.alt || event.mods.logo {
            return false;
        }
        let erases = matches!(event.key, Key::Backspace | Key::Delete);
        if (erases || matches!(event.key, Key::Text(_))) && editing.erase_selected(!erases) {
            self.replace_text(window, editing, String::new());
            return erases;
        }
        editing.deselect();
        false
    }

    /// Takes away the selected text an input method starts to write over.
    pub(crate) fn edit_before_ime(
        &self,
        window: WindowId,
        event: &Ime,
        focused: Option<&str>,
        editing: &mut TextEditing,
    ) {
        editing.follow(self.edited_field(window, focused));
        let writes = matches!(event, Ime::Preedit(text, ..) | Ime::Commit(text) if !text.is_empty());
        if writes && editing.erase_selected(true) {
            self.replace_text(window, editing, String::new());
        }
    }

    /// Remembers what became of the focused text, for an undo; `erased` when a key took a part of it away.
    pub(crate) fn edit_done(&self, window: WindowId, focused: Option<&str>, erased: bool, editing: &mut TextEditing) {
        editing.edited(self.edited_field(window, focused), erased);
    }

    /// Adds the text of the clipboard to the focused text, in place of what is selected of it.
    pub(crate) fn paste(&self, window: WindowId, text: &str, focused: Option<&str>, editing: &mut TextEditing) -> bool {
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        let text = if self.search_focused(window, focused) { single_line(&text) } else { text };
        let pasted = Ime::Commit(text);
        self.edit_before_ime(window, &pasted, focused, editing);
        let taken = self.handle_ime(window, &pasted, focused);
        self.edit_done(window, focused, false, editing);
        taken
    }

    /// Paths were dropped on `window`. Which of them are folders is looked up off the frame, and left in
    /// `inbox` for [`Self::take_dropped`].
    pub(crate) fn drop_paths(&self, window: WindowId, paths: &[PathBuf], inbox: &DropInbox) {
        let (paths, inbox) = (paths.to_vec(), Arc::clone(inbox));
        let look_up = move || -> HostApply {
            let (folders, files) = paths.into_iter().partition(|path| directory_identity(path).is_ok());
            Box::new(move |_, _, current| {
                if current {
                    lock(&inbox).push(DroppedPaths { folders, files });
                }
                None
            })
        };
        let queued = self.core.borrow_mut().submit_lane_work(Some(window), LaneName::Folder, look_up);
        self.record_intent_result(window, queued.map_err(HostError::from));
    }

    /// Attaches the dropped files to the chat of `window` and opens the dropped folders: the first in
    /// `window`, unless files stay with its chat, and every further one in a window of its own. The
    /// window shows where they went, or why they went nowhere.
    pub(crate) fn take_dropped(&self, window: WindowId, inbox: &DropInbox) {
        let dropped = std::mem::take(&mut *lock(inbox));
        for DroppedPaths { folders, files } in dropped {
            let mut taken = Ok(());
            let mut folders = folders.into_iter();
            if !files.is_empty() {
                self.set_surface(window, Surface::Conversation);
                for file in &files {
                    taken = taken.and(self.attach_dropped(window, file));
                }
            } else if let Some(folder) = folders.next() {
                self.set_surface(window, Surface::Workspace);
                let path = folder.to_string_lossy().into_owned();
                taken = self.workspace_action(window, WorkspaceAction::OpenDirectory { path });
            }
            for folder in folders {
                match CanonicalDirectory::new(folder.to_string_lossy()) {
                    Ok(folder) => drop(self.open_window_in(folder)),
                    Err(_) => taken = taken.and(Err(HostError::NoWorkspace)),
                }
            }
            self.record_intent_result(window, taken);
        }
    }

    /// Attaches the file at `path` the way a typed path is attached; what the user typed there stays.
    fn attach_dropped(&self, window: WindowId, path: &Path) -> Result<(), HostError> {
        let put = |text: String| {
            let mut core = self.core.borrow_mut();
            core.windows.get_mut(&window).map(|state| std::mem::replace(&mut state.attachment_input, text))
        };
        let typed = put(path.to_string_lossy().into_owned()).ok_or(HostError::UnknownWindow)?;
        let taken = self.conversation_action(window, ConversationAction::Attach);
        put(typed);
        taken
    }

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
    use std::io::Read;

    use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, EngineStorageRoots};
    use codepuppy_platform::{ManagedChild, ProcessSpec};
    use codepuppy_ui::host::{A11yRole, Mods, Runtime};
    use feature_automation::INSTRUCTIONS_INPUT_KEY;
    use feature_conversation::{ATTACHMENT_INPUT, COMPOSER};
    use feature_models::CustomProviderForm;
    use feature_workspace::FOLDER_INPUT_KEY;

    use super::*;

    /// A host over a data root that these tests never write.
    fn host(name: &str) -> DesktopHost {
        host_at(std::env::temp_dir().join(format!("cp-input-{name}")))
    }

    fn host_at(root: PathBuf) -> DesktopHost {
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

    /// A real folder, removed on drop. Only adapters touch files, so the system's own tools do it here.
    struct Folder(PathBuf);

    impl Folder {
        fn new(tag: &str) -> Folder {
            let make = "cd \"$(mktemp -d \"./cp-input-$1.XXXXXX\")\" && pwd -P";
            let path = run_tool("/bin/sh", &["-c", make, "sh", tag], &std::env::temp_dir());
            let folder = Folder(PathBuf::from(path.trim_end()));
            assert!(folder.0.is_absolute(), "no folder was made for {tag}");
            folder
        }

        fn with(&self, name: &str) -> PathBuf {
            run_tool("/usr/bin/touch", &[name], &self.0);
            self.0.join(name)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            run_tool("/bin/rm", &["-rf", &self.0.to_string_lossy()], &std::env::temp_dir());
        }
    }

    /// What a system tool printed once it ended.
    fn run_tool(program: &str, args: &[&str], folder: &Path) -> String {
        let spec = args.iter().fold(ProcessSpec::new(program, folder), |spec, arg| spec.arg(*arg));
        let mut child = ManagedChild::spawn(&spec.inherit_env(&["PATH"])).unwrap();
        let mut printed = String::new();
        child.take_stdout().unwrap().read_to_string(&mut printed).unwrap();
        printed
    }

    /// A live headless window of `host` on `surface`, in a new chat of the folder `/项目`.
    fn live(host: &DesktopHost, surface: Surface) -> Runtime<WindowShell> {
        let shell = host.open_window(surface);
        host.core.borrow_mut().windows.get_mut(&shell.window()).unwrap().chat = Some(ChatSlot {
            workspace: WorkspaceId::new("wsp_1").unwrap(),
            directory: CanonicalDirectory::new("/项目").unwrap(),
            session: None,
        });
        let mut rt = shell.headless((960.0, 1200.0), Env::new(false, 1.0));
        rt.frame(0.0);
        rt
    }

    fn click(rt: &mut Runtime<WindowShell>, field: &str) {
        let (x, y) = rt.find(field).unwrap_or_else(|| panic!("{field} not drawn"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.0);
    }

    fn hit(rt: &mut Runtime<WindowShell>, key: Key, mods: Mods) {
        rt.key(KeyEvent { key, mods });
        rt.frame(0.0);
    }

    fn write(rt: &mut Runtime<WindowShell>, text: &str) {
        for typed in text.chars() {
            hit(rt, Key::Text(typed.to_string()), Mods::NONE);
        }
    }

    fn commit(rt: &mut Runtime<WindowShell>, text: &str) {
        rt.ime(Ime::Commit(text.to_owned()));
        rt.frame(0.0);
    }

    fn paste(rt: &mut Runtime<WindowShell>, text: &str) {
        rt.paste(text);
        rt.frame(0.0);
    }

    fn select_all(rt: &mut Runtime<WindowShell>) {
        hit(rt, Key::Command('a'), Mods::CMD);
    }

    fn undo(rt: &mut Runtime<WindowShell>) {
        hit(rt, Key::Command('z'), Mods::CMD);
    }

    fn drop_paths(host: &DesktopHost, rt: &mut Runtime<WindowShell>, paths: Vec<PathBuf>) {
        rt.drop_files(paths, None);
        // Once to tell the files from the folders, once for what each of them asks for.
        for _ in 0..3 {
            rt.frame(0.0);
            host.flush_background();
        }
        rt.frame(0.0);
    }

    fn value(rt: &Runtime<WindowShell>, field: &str) -> String {
        rt.accessibility_tree()
            .nodes
            .into_iter()
            .map(|(_, node)| node)
            .find(|node| node.author_id() == Some(field) && node.role() == A11yRole::TextInput)
            .and_then(|node| node.value().map(str::to_owned))
            .unwrap_or_default()
    }

    #[test]
    fn pasted_chinese_lands_whole_in_the_focused_text_and_a_single_line_takes_no_breaks() {
        let host = host("paste");
        let mut rt = live(&host, Surface::Conversation);
        let window = rt.state.window();
        paste(&mut rt, "没有焦点");
        assert_eq!(host.draft(window), "", "nothing has the focus yet");

        click(&mut rt, COMPOSER);
        write(&mut rt, "看");
        paste(&mut rt, "第一行：你好\r\n第二行 👩‍💻");
        assert_eq!(host.draft(window), "看第一行：你好\n第二行 👩‍💻");
        assert_eq!(value(&rt, COMPOSER), host.draft(window), "a screen reader finds what was pasted");
        hit(&mut rt, Key::Backspace, Mods::NONE);
        assert!(host.draft(window).starts_with("看第一行：你好\n第二行 "), "a character went, not a byte");

        click(&mut rt, ATTACHMENT_INPUT);
        paste(&mut rt, "/项目/图\n.png");
        assert_eq!(read(&host, window, |state| state.attachment_input.clone()), "/项目/图.png");
    }

    #[test]
    fn what_is_typed_pasted_composed_or_erased_over_the_selected_text_replaces_all_of_it() {
        let host = host("select");
        let mut rt = live(&host, Surface::Conversation);
        let window = rt.state.window();
        click(&mut rt, COMPOSER);
        type Edit = (&'static str, fn(&mut Runtime<WindowShell>), &'static str);
        let edits: [Edit; 5] = [
            ("typed", |rt| write(rt, "x"), "x"),
            ("pasted", |rt| paste(rt, "粘贴的文字"), "粘贴的文字"),
            ("composed", |rt| commit(rt, "演示"), "演示"),
            ("erased", |rt| hit(rt, Key::Backspace, Mods::NONE), ""),
            ("deleted", |rt| hit(rt, Key::Delete, Mods::NONE), ""),
        ];
        for (how, edit, left) in edits {
            select_all(&mut rt);
            hit(&mut rt, Key::Backspace, Mods::NONE);
            paste(&mut rt, "原来的中文内容");
            select_all(&mut rt);
            assert_eq!(host.draft(window), "原来的中文内容", "{how}: selecting changes nothing");
            edit(&mut rt);
            assert_eq!(host.draft(window), left, "{how}");
            undo(&mut rt);
            assert_eq!(host.draft(window), "原来的中文内容", "{how}: one step brings the replaced text back");
        }

        // Going elsewhere or pressing anywhere lets go of the selection: what follows is added.
        select_all(&mut rt);
        hit(&mut rt, Key::Right, Mods::NONE);
        write(&mut rt, "，加");
        select_all(&mut rt);
        click(&mut rt, COMPOSER);
        write(&mut rt, "一");
        assert_eq!(host.draft(window), "原来的中文内容，加一");
    }

    #[test]
    fn selected_text_is_highlighted_until_a_press_or_another_key() {
        let host = host("highlight");
        let mut rt = live(&host, Surface::Conversation);
        click(&mut rt, COMPOSER);
        write(&mut rt, "你好");
        let drawn = |rt: &mut Runtime<WindowShell>| {
            rt.settle_all();
            rt.frame(0.0);
            let text = codepuppy_ui::widgets::preview_text_key(COMPOSER);
            rt.elements().into_iter().find(|info| info.key.as_deref() == Some(&text)).unwrap().fill
        };
        let plain = drawn(&mut rt);
        let releases: [fn(&mut Runtime<WindowShell>); 3] =
            [|rt| hit(rt, Key::Left, Mods::NONE), |rt| click(rt, COMPOSER), |rt| click(rt, ATTACHMENT_INPUT)];
        for release in releases {
            click(&mut rt, COMPOSER);
            select_all(&mut rt);
            assert_ne!(drawn(&mut rt), plain);
            release(&mut rt);
            assert_eq!(drawn(&mut rt), plain);
        }
    }

    #[test]
    fn a_font_set_in_the_settings_is_the_one_the_window_draws_with() {
        let folder = Folder::new("fonts");
        let host = host_at(folder.0.clone());
        let mut rt = live(&host, Surface::Settings);
        let window = rt.state.window();
        let drawn = |rt: &Runtime<WindowShell>| {
            let fonts = rt.elements().into_iter().filter_map(|info| info.text_style?.family);
            fonts.collect::<BTreeSet<_>>()
        };
        let before = drawn(&rt);
        let field = SettingsTextField::from_key("settings/font-sans").unwrap();
        let apply = field.apply(String::from("ui-monospace, Inter")).unwrap();
        host.settings_action(window, apply).unwrap();
        host.flush_background();
        rt.frame(0.0);
        let after = drawn(&rt);
        // What neither font has, such as Chinese, is drawn in another one before and after.
        assert!(before.contains("Inter") && !after.contains("Inter"), "{before:?} and {after:?}");
    }

    #[test]
    fn undo_goes_back_step_by_step_and_never_into_another_text() {
        let host = host("undo");
        let mut rt = live(&host, Surface::Conversation);
        let window = rt.state.window();
        click(&mut rt, COMPOSER);
        write(&mut rt, "one two");
        commit(&mut rt, "你好");
        paste(&mut rt, "，世界");
        hit(&mut rt, Key::Backspace, Mods::NONE);
        hit(&mut rt, Key::Backspace, Mods::NONE);
        assert_eq!(host.draft(window), "one two你好，");
        for before in ["one two你好，世界", "one two你好", "one two", "one", "", ""] {
            undo(&mut rt);
            assert_eq!(host.draft(window), before);
        }

        // Each field has steps of its own, and text that was changed for the user is not taken back.
        write(&mut rt, "草稿");
        click(&mut rt, ATTACHMENT_INPUT);
        undo(&mut rt);
        assert_eq!(host.draft(window), "草稿");
        click(&mut rt, COMPOSER);
        write(&mut rt, "一");
        host.conversation_action(window, ConversationAction::EditDraft(String::from("别处写的"))).unwrap();
        undo(&mut rt);
        assert_eq!(host.draft(window), "别处写的");
    }

    #[test]
    fn an_api_key_leaves_no_steps_to_bring_it_back_with() {
        let host = host("secret");
        let mut rt = live(&host, Surface::Models);
        let window = rt.state.window();
        {
            let mut core = host.core.borrow_mut();
            let state = core.windows.get_mut(&window).unwrap();
            state.custom_provider_form = Some(CustomProviderForm::default());
            state.summary.picker_open = true;
            core.generation += 1;
        }
        rt.frame(0.0);
        let field = CustomProviderField::ApiKey;
        let typed = |host: &DesktopHost| {
            read(host, window, |state| state.custom_provider_form.clone()).unwrap().text(field).to_owned()
        };
        click(&mut rt, field.key());
        paste(&mut rt, "sk-secret\n");
        assert_eq!(typed(&host), "sk-secret");
        select_all(&mut rt);
        hit(&mut rt, Key::Backspace, Mods::NONE);
        undo(&mut rt);
        assert_eq!(typed(&host), "");
    }

    #[test]
    fn dropped_files_are_attached_to_the_chat_and_what_was_typed_stays() {
        let host = host("drop-files");
        let folder = Folder::new("drop-files");
        let files = vec![folder.with("第一份 报告.txt"), folder.with("图.png")];
        let mut rt = live(&host, Surface::Settings);
        let window = rt.state.window();
        host.core.borrow_mut().windows.get_mut(&window).unwrap().attachment_input = String::from("/写了一半");

        drop_paths(&host, &mut rt, files);
        let key = host.draft_key(window).unwrap();
        let names: Vec<_> =
            host.session_snapshot().drafts[&key].attachments.iter().map(|held| held.filename.clone()).collect();
        assert_eq!(names, [Some(String::from("第一份 报告.txt")), Some(String::from("图.png"))]);
        assert_eq!(host.window(window).unwrap().surface, Surface::Conversation, "the files show where they went");
        assert_eq!(read(&host, window, |state| state.attachment_input.clone()), "/写了一半");
        assert_eq!(host.job_error(window), None);

        // A file that is gone by the time it is read is said, and is not attached.
        drop_paths(&host, &mut rt, vec![folder.0.join("没有.txt")]);
        assert_eq!(host.session_snapshot().drafts[&key].attachments.len(), 2);
        assert!(host.job_error(window).is_some());
    }

    #[test]
    fn a_dropped_folder_opens_in_the_window_and_every_further_one_in_its_own() {
        let host = host("drop-folders");
        let (first, second) = (Folder::new("drop-项目一"), Folder::new("drop-项目二"));
        let mut rt = live(&host, Surface::Conversation);
        let window = rt.state.window();
        drop_paths(&host, &mut rt, vec![first.0.clone(), second.0.clone()]);

        let opened = |window| host.chat(window).map(|chat| chat.directory.as_str().to_owned());
        assert_eq!(host.job_error(window), None);
        assert_eq!(opened(window).as_deref(), first.0.to_str());
        assert_eq!(host.window(window).unwrap().surface, Surface::Workspace);
        let others: Vec<_> = host.open_windows().iter().map(WindowShell::window).filter(|one| *one != window).collect();
        assert_eq!(others.iter().map(|one| opened(*one)).collect::<Vec<_>>(), [second.0.to_str().map(str::to_owned)]);

        // Files dropped with a folder stay with the chat of the window.
        drop_paths(&host, &mut rt, vec![first.with("说明.txt"), second.0.clone()]);
        assert_eq!(opened(window).as_deref(), first.0.to_str());
        assert_eq!(host.session_snapshot().drafts[&host.draft_key(window).unwrap()].attachments.len(), 1);
        assert_eq!(host.open_windows().len(), 3);
    }

    #[test]
    fn a_file_dropped_without_a_folder_open_says_why_it_went_nowhere() {
        let host = host("drop-nowhere");
        let folder = Folder::new("drop-nowhere");
        let mut rt = host.open_window(Surface::Conversation).headless((960.0, 1200.0), Env::new(false, 1.0));
        let window = rt.state.window();
        rt.frame(0.0);
        drop_paths(&host, &mut rt, vec![folder.with("图.png")]);
        assert_eq!(host.job_error(window), Some(HostError::NoWorkspace));
        assert_eq!(read(&host, window, |state| state.attachment_input.clone()), "");
    }
}
