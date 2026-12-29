//! Input routing: keys and input-method events go to the focused text field or a bound command, a
//! paste goes to the focused text field, and dropped files and folders to the chat and the workspace.

use std::path::PathBuf;

use codepuppy_contracts::system::SystemFailure;
use codepuppy_ui::host::{ClipboardContent, Mods};
use codepuppy_ui::{EditChord, Message};
use feature_automation::TextInput;

use super::conversation::Export;
use super::*;
use crate::shell::{DropInbox, DropTarget, DroppedPaths, EditOrigin, EditedField, TextEditing};
use codepuppy_session::ElicitationEdit;

use crate::windows::{PageComposition, PageTextField, TextOwner, dots};

/// Text arriving in a single-line field: it takes no line breaks.
pub(super) fn single_line(typed: &str) -> String {
    typed.chars().filter(|c| *c != '\n' && *c != '\r').collect()
}

/// `current` with what was typed or pasted into `field`.
pub(super) fn typed_in(field: PageTextField, current: String, typed: &str) -> String {
    current + &if field.is_multiline() { typed.to_owned() } else { single_line(typed) }
}

impl HostCore {
    /// What the text keyed `key` on the page of `window` is of, where others have theirs under the same key.
    pub(super) fn text_owner(&self, window: WindowId, key: &str) -> Option<TextOwner> {
        if key == feature_workspace::TERMINAL_SCREEN_KEY {
            return self.typed_terminal(window, Some(key)).map(TextOwner::Terminal);
        }
        let numbered = || self.customization_page(window)?.field_at(key).map(TextOwner::Numbered);
        let automation = || match TextInput::from_key(key)? {
            TextInput::Name | TextInput::Prompt => self.shown_automation(window).map(TextOwner::Automation),
            TextInput::Sentence => None,
        };
        let dialog = || {
            let (shown, dialog) = self.windows.get(&window)?.parts.extensions().dialog_of(key)?;
            Some(TextOwner::Dialog(shown.clone(), dialog))
        };
        if key == feature_workspace::TURN_COMMENT_KEY {
            let writing = self.conversation.snapshot().writing_in(window)?;
            return Some(TextOwner::Comment(writing.line.clone(), writing.of()));
        }
        let asked = self.windows.get(&window).and_then(|state| self.conversation.question_at(state, key));
        asked.map(TextOwner::Question).or_else(automation).or_else(numbered).or_else(dialog)
    }

    /// Whether what is composed at `key` in `window` is of a text that stood there before. A poll has the system end
    /// it, and what it says until then is not of the text that is there now.
    fn composes_for_another(&self, window: WindowId, key: &str) -> bool {
        let open = self.windows.get(&window).and_then(|state| state.page_composing.as_ref());
        open.is_some_and(|open| open.field == key && open.owner != self.text_owner(window, key))
    }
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
            return Some((
                key,
                EditedField::Search,
                core.windows.get(&window)?.parts.models().picker_query().to_owned(),
            ));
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

    /// Takes away the selected text an input method writes over. An open composition writes nothing: the
    /// text stays, still selected, so that it is there when the composition is cancelled.
    pub(crate) fn edit_before_ime(
        &self,
        window: WindowId,
        event: &Ime,
        focused: Option<&str>,
        editing: &mut TextEditing,
    ) {
        editing.follow(self.edited_field(window, focused));
        let writes = matches!(event, Ime::Commit(text) if !text.is_empty());
        if writes && editing.erase_selected(true) {
            self.replace_text(window, editing, String::new());
        }
    }

    /// Remembers what an edit from `origin` made of the focused text, for an undo.
    pub(crate) fn edit_done(
        &self,
        window: WindowId,
        focused: Option<&str>,
        origin: EditOrigin,
        editing: &mut TextEditing,
    ) {
        editing.edited(self.edited_field(window, focused), origin);
    }

    /// Adds the text of the clipboard to the focused text, in place of what is selected of it. That goes the way
    /// of what is typed: nothing an input method has open is ended by it, for this text or for another one.
    pub(crate) fn paste(&self, window: WindowId, text: &str, focused: Option<&str>, editing: &mut TextEditing) -> bool {
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        let text = if self.search_focused(window, focused) { single_line(&text) } else { text };
        if text.is_empty() {
            return false;
        }
        let pasted = KeyEvent { key: Key::Text(text), mods: Mods::NONE };
        self.edit_before_key(window, &pasted, focused, editing);
        let taken = self.handle_key(window, &pasted, focused);
        self.edit_done(window, focused, EditOrigin::Pasted, editing);
        taken
    }

    /// A key the composer of the chat answers itself: one for the list it has open, Enter to send and to begin
    /// a line, and the way into the plan mode and back.
    pub(crate) fn composer_key(&self, window: WindowId, event: &KeyEvent, focused: Option<&str>) -> bool {
        let plain = Mods { shift: event.mods.shift, ..Mods::NONE } == event.mods;
        if !plain || focused != Some(feature_conversation::COMPOSER) || !self.draft_focused(window, focused) {
            return false;
        }
        let taken = match &event.key {
            Key::Tab if event.mods.shift => self.core.borrow_mut().own::<ConversationScope>().turn_plan(window),
            _ if self.offers_key(window, &event.key) => return true,
            Key::Enter if event.mods.shift => {
                self.models_action(window, ModelsAction::AppendDraft(String::from("\n"))).map(drop)
            }
            Key::Enter => {
                let has_a_draft = |key| self.core.borrow().conversation.has_a_draft(&key);
                if !self.draft_key(window).is_some_and(has_a_draft) {
                    return true;
                }
                self.run_command(window, Command::ConversationSend)
            }
            _ => return false,
        };
        self.record_intent_result(window, taken);
        true
    }

    /// Takes what the clipboard has besides text into the composer: files that were copied, or a picture.
    /// Whether there was any; no text goes along with it.
    pub(crate) fn paste_files(
        &self,
        window: WindowId,
        content: &ClipboardContent,
        focused: Option<&str>,
        inbox: &DropInbox,
    ) -> bool {
        if focused != Some(feature_conversation::COMPOSER) || !self.draft_focused(window, focused) {
            return false;
        }
        let files = content.files();
        if !files.is_empty() {
            self.drop_paths(window, files, inbox);
            return true;
        }
        let Some(picture) = content.image() else { return false };
        let attached = self.core.borrow_mut().attach_picture(window, picture.png());
        self.record_intent_result(window, attached);
        true
    }

    /// The chat of `window` files are to be chosen for.
    pub(crate) fn take_choosing(&self, window: WindowId) -> Option<DropTarget> {
        self.core.borrow_mut().own::<ConversationScope>().take_choosing(window)
    }

    /// The words of the file dialog of `window`.
    pub(crate) fn choosing_title(&self, window: WindowId) -> &'static str {
        let locale = self.window(window).map(|summary| summary.locale).unwrap_or_default();
        codepuppy_ui::I18nCatalog::new(locale).text(Message::ConversationAttach)
    }

    /// The dialog of `window` closed on `chosen`, for the chat it was opened from.
    pub(crate) fn files_chosen(
        &self,
        window: WindowId,
        target: DropTarget,
        chosen: Result<Vec<PathBuf>, SystemFailure>,
        inbox: &DropInbox,
    ) {
        match chosen {
            Ok(files) => {
                let chosen = DroppedPaths { target, folders: Vec::new(), files };
                inbox.lock().unwrap_or_else(PoisonError::into_inner).push(chosen);
            }
            Err(_) => {
                let refused = Err(HostError::OperationRefused(Message::ComposerDialogFailed));
                self.record_intent_result(window, refused);
            }
        }
    }

    /// What `window` writes out and wants to know a place for, with the words of the dialog that asks.
    pub(crate) fn take_export(&self, window: WindowId) -> Option<(Export, &'static str)> {
        let mut core = self.core.borrow_mut();
        let locale = core.windows.get(&window)?.summary.locale;
        let export = core.own::<ConversationScope>().take_export(window)?;
        Some((export, codepuppy_ui::I18nCatalog::new(locale).text(Message::ChatExport)))
    }

    /// The dialog of `window` that asked where `export` goes closed on `place`.
    pub(crate) fn export_placed(
        &self,
        window: WindowId,
        export: Export,
        place: Result<Option<PathBuf>, SystemFailure>,
    ) {
        let placed = self.core.borrow_mut().export_placed(window, export, place);
        self.record_intent_result(window, placed);
    }

    /// The address of the page `window` wants to show the user.
    pub(crate) fn take_page(&self, window: WindowId) -> Option<String> {
        self.core.borrow_mut().own::<ConversationScope>().take_page(window)
    }

    /// `window` wanted to show a page and no browser came up.
    pub(crate) fn page_not_opened(&self, window: WindowId) {
        self.record_intent_result(window, Err(HostError::OperationRefused(Message::AccountBrowserFailed)));
    }

    /// Paths were dropped on `window`. Which of them are folders is looked up off the frame, and left in
    /// `inbox` for [`Self::take_dropped`], with the chat they were dropped on.
    pub(crate) fn drop_paths(&self, window: WindowId, paths: &[PathBuf], inbox: &DropInbox) {
        let target = self.core.borrow().drop_target(window);
        let queued = self.core.borrow_mut().sort_dropped(window, target, paths.to_vec(), Arc::clone(inbox));
        self.record_intent_result(window, queued);
    }

    /// Attaches the dropped files to the chat they were dropped on and opens the dropped folders: the
    /// first in `window`, unless files stay with its chat, and every further one in a window of its own.
    /// The window shows where they went, or why they went nowhere. What was dropped under another
    /// account goes nowhere; an engine that started since changes nothing.
    pub(crate) fn take_dropped(&self, window: WindowId, inbox: &DropInbox) {
        let dropped = std::mem::take(&mut *inbox.lock().unwrap_or_else(PoisonError::into_inner));
        for DroppedPaths { target, folders, files } in dropped {
            if target.account_epoch != self.core.borrow().fence().account_epoch {
                continue;
            }
            let mut taken = Ok(());
            let mut folders = folders.into_iter();
            if !files.is_empty() {
                taken = self.core.borrow_mut().attach_dropped(window, &target, files);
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

    /// The settings text field `focused` names in `window`, when the window shows the settings
    /// page and the field takes typing now; with its current text.
    pub(super) fn focused_settings_field(
        &self,
        window: WindowId,
        focused: Option<&str>,
    ) -> Option<(SettingsTextField, String)> {
        let field = SettingsTextField::from_key(focused?)?;
        let core = self.core.borrow();
        core.windows.get(&window).filter(|state| state.summary.surface == Surface::Settings)?;
        Some((field, core.setting_text(window, field)?))
    }

    /// Replaces the text of a settings field with what the user typed: the memory editor's text
    /// is the window's memory draft, the other one's is the window's text draft.
    pub(super) fn edit_settings_field(&self, window: WindowId, field: SettingsTextField, text: String) {
        if field == SettingsTextField::Memory {
            // A memory that cannot be read takes no typing; the key is still consumed.
            self.set_memory_draft(window, &text).ok();
            return;
        }
        self.core.borrow_mut().own::<SettingsScope>().type_capability(window, text);
    }

    /// The page text field `focused` names in `window`, with its current text.
    fn focused_page_text(&self, window: WindowId, focused: Option<&str>) -> Option<(PageTextField, String)> {
        let (core, focused) = (self.core.borrow(), focused?);
        let state = core.windows.get(&window)?;
        // The keyboard is in the field that was drawn there, which may stand elsewhere by now.
        let drawn = state.pressed(|shown| shown.page.as_ref()?.customization()).and_then(|page| page.field_at(focused));
        let focused = match drawn {
            Some(field) => core.customization_page(window)?.key_of(&field)?,
            None => focused,
        };
        let option = || {
            let page = state.shows(Surface::Customization).then(|| state.parts.extensions())?;
            core.extensions.option_text(page, focused)
        };
        let asked = core.conversation.elicitation_text(state, focused).or_else(option);
        let asked = asked.or_else(|| core.automation_text(window, focused));
        let asked = asked.or_else(|| core.comment_text(window, focused).filter(|_| state.shows(Surface::Workspace)));
        if let Some(asked) = asked.or_else(|| core.cloud_task_text(window, focused)) {
            return Some(asked);
        }
        let (field, text) = state.page_text(focused)?;
        Some((field, text.to_owned()))
    }

    /// Replaces the text of a page text field with what the user typed.
    fn edit_page_text(&self, window: WindowId, field: PageTextField, text: String) {
        let mut core = self.core.borrow_mut();
        match field {
            PageTextField::CustomProvider(field) => core.type_in_form(window, field, text),
            PageTextField::PlatformSearch => core.search_platform(window, text),
            PageTextField::WorkspaceFolder => core.type_in_workspace(window, text),
            PageTextField::LineComment => core.type_comment(window, text),
            PageTextField::Attachment => core.own::<ConversationScope>().type_attachment(window, text),
            PageTextField::Automation(input) => core.type_automation(window, input, text),
            PageTextField::ChatSearch => core.own::<ConversationScope>().type_chat_search(window, text),
            PageTextField::Elicitation(asked) => {
                core.fill_elicitation(window, asked, ElicitationEdit::Type(text));
            }
            PageTextField::Import => core.own::<ExtensionsScope>().type_import(window, text),
            PageTextField::OwnConnector(field) => {
                core.own::<ExtensionsScope>().type_own_connector(window, field, text);
            }
            PageTextField::SourceAddress => core.own::<ExtensionsScope>().type_source(window, &text),
            PageTextField::Builtin => core.own::<ExtensionsScope>().type_builtin(window, text),
            PageTextField::SignInAddress => core.own::<ExtensionsScope>().type_sign_in_address(window, text),
            PageTextField::PackageSearch => core.own::<ExtensionsScope>().type_search(window, text),
            PageTextField::Option { field, .. } => core.own::<ExtensionsScope>().type_option(window, field, text),
            PageTextField::CloudTask { field, .. } => core.type_in_task(window, field, text),
            PageTextField::ChatName => core.type_chat_name(window, text),
            PageTextField::Palette => core.type_palette(window, text),
            PageTextField::ToolSearch => core.own::<ToolRulesScope>().type_search(window, text),
            PageTextField::PackageTools => core.own::<ExtensionsScope>().type_tool_search(window, text),
        }
        core.windows.redraw(window);
    }

    /// Keeps the composition the input method has open in the page text field or picker search keyed
    /// `field`, for that field to show, as dots when it is `secret`; a committed or abandoned one is gone.
    /// `false` for an event that says nothing about a composition.
    pub(super) fn compose_in_page(&self, window: WindowId, field: &'static str, secret: bool, event: &Ime) -> bool {
        let composition = match event {
            Ime::Preedit(text, ..) => text.as_str(),
            Ime::Commit(_) | Ime::Disabled => "",
            _ => return false,
        };
        let shown = if secret { dots(composition) } else { composition.to_owned() };
        let mut core = self.core.borrow_mut();
        core.own::<ConversationScope>().drop_composition(window);
        let owner = core.text_owner(window, field);
        if let Some(state) = core.windows.get_mut(&window) {
            if field != feature_workspace::TERMINAL_SCREEN_KEY {
                state.terminal_composing.clear();
            }
            state.page_composing = (!shown.is_empty()).then_some(PageComposition { field, shown, owner, ends: false });
        }
        core.windows.redraw(window);
        true
    }

    /// The key of the element of `window` something is composed at.
    pub(crate) fn composed_at(&self, window: WindowId) -> Option<&'static str> {
        let core = self.core.borrow();
        let state = core.windows.get(&window)?;
        let page = || state.page_composing.as_ref().map(|open| open.field);
        state.parts.conversation().composed_at().or(state.parts.settings().composed_at()).or_else(page)
    }

    /// Ends what is composed in `window` once the keyboard is not in that text any more, for another field, page
    /// or chat: it stays there as it shows. Whether the keyboard is still at the same element, for another text now:
    /// then the system goes on with it until the element is asked for anew.
    pub(crate) fn leave_composition(&self, window: WindowId, focused: Option<&str>) -> bool {
        let Some(at) = self.composed_at(window) else { return false };
        let is_there = focused == Some(at);
        let now = self.edited_field(window, focused).filter(|_| is_there).map(|(_, field, _)| field);
        let mut core = self.core.borrow_mut();
        let (draft, setting) = match &now {
            Some(EditedField::Draft(key)) if core.own::<ConversationScope>().ends_for(window, key) => return true,
            Some(EditedField::Draft(key)) => (Some(key), None),
            Some(EditedField::Setting(field)) => (None, Some(*field)),
            _ => (None, None),
        };
        if let Some((key, text)) = core.own::<ConversationScope>().leave_draft(window, draft) {
            // A refused edit leaves the draft as it was.
            core.conversation.append_draft(&key, &text).ok();
            return false;
        }
        if let Some((field, text)) = core.own::<SettingsScope>().leave_setting(window, setting) {
            let current = core.setting_text(window, field);
            drop(core);
            if let Some(current) = current {
                self.edit_settings_field(window, field, current + &text);
            }
            return false;
        }
        // A program of the terminal hears only what is committed.
        let is_typed = is_there && (now.is_some() || core.typed_terminal(window, focused).is_some());
        let owner = core.text_owner(window, at);
        let mut composing = core.windows.get_mut(&window).map(|state| &mut state.page_composing);
        let open = composing.as_mut().and_then(|open| open.as_mut());
        if is_typed && open.is_some_and(|open| open.owner != owner && open.is_to_end()) {
            return true;
        }
        let left = composing.and_then(|open| open.take_if(|open| !is_typed || open.owner != owner));
        drop(core);
        let Some(open) = left else { return false };
        let (is_terminal, was_told) = (matches!(open.owner, Some(TextOwner::Terminal(_))), open.ends);
        self.keep_page_text(window, open);
        !was_told && (now.is_some() || (is_terminal && is_typed))
    }

    /// What was composed in a text field of a page, or in the picker's search, is part of its text now.
    fn keep_page_text(&self, window: WindowId, open: PageComposition) {
        let mut core = self.core.borrow_mut();
        core.windows.redraw(window);
        let mut at = open.field;
        match open.owner {
            Some(TextOwner::Numbered(field)) => {
                let Some(now) = core.customization_page(window).and_then(|page| page.key_of(&field)) else { return };
                at = now;
            }
            Some(TextOwner::Question(asked)) => return core.type_answer(asked, open.field, &open.shown),
            Some(TextOwner::Automation(id)) => return core.finish_automation_text(window, id, open.field, &open.shown),
            Some(TextOwner::Terminal(_)) => return,
            // What was typed in a dialog went with it, and what was in a comment was put down with that.
            Some(TextOwner::Dialog(..) | TextOwner::Comment(..))
                if core.text_owner(window, open.field) != open.owner =>
            {
                return;
            }
            Some(TextOwner::Dialog(..) | TextOwner::Comment(..)) | None => {}
        }
        let page = core.windows.get(&window).map(|state| state.parts.extensions());
        let option = page.and_then(|page| core.extensions.option_text(page, at));
        let option = option.or_else(|| core.cloud_task_text(window, at));
        let automation = || core.kept_automation_text(window, open.field);
        let kept = || {
            let (field, text) = core.windows.get(&window)?.kept_text(open.field)?;
            Some((field, text.to_owned()))
        };
        let comment = || core.comment_text(window, open.field);
        let left = option.or_else(automation).or_else(comment).or_else(kept);
        drop(core);
        match left {
            // Its dots are not what was typed.
            Some((field, _)) if field.is_secret() => {}
            Some((field, text)) => self.edit_page_text(window, field, typed_in(field, text, &open.shown)),
            None if open.field == feature_models::SEARCH_KEY => {
                self.edit_search(window, SearchEdit::Append(open.shown));
            }
            None => {}
        }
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

    /// Whether `focused` is the open model picker's search field, on its own page or at the composer.
    pub(super) fn search_focused(&self, window: WindowId, focused: Option<&str>) -> bool {
        let core = self.core.borrow();
        core.windows.get(&window).filter(|state| state.summary.picks_model()).is_some_and(|state| {
            match state.summary.surface {
                Surface::Models => focused == Some(feature_models::SEARCH_KEY),
                Surface::Conversation => focused == Some(feature_conversation::MODEL_SEARCH),
                _ => false,
            }
        })
    }

    /// Applies one edit of the picker's search field.
    pub(super) fn edit_search(&self, window: WindowId, edit: SearchEdit) {
        let action = {
            let core = self.core.borrow();
            let Some(state) = core.windows.get(&window) else { return };
            let models = core.window_models(window, &core.settings.shared_snapshot());
            feature_models::edit_search(
                &models_binding::picker_props(&models, state.parts.models().picker_query()),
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
            let mut core = self.core.borrow_mut();
            core.own::<ConversationScope>().drop_composition(window);
            core.own::<SettingsScope>().compose_setting(window, composing);
            drop(core);
            if let Ime::Commit(text) = event {
                self.edit_settings_field(window, field, current + text);
            }
            return true;
        }
        if self.search_focused(window, focused) {
            let taken = self.compose_in_page(window, feature_models::SEARCH_KEY, false, event);
            if let Ime::Commit(text) = event {
                self.edit_search(window, SearchEdit::Append(text.clone()));
            }
            return taken;
        }
        if let Some((field, current)) = self.focused_page_text(window, focused) {
            if self.core.borrow().composes_for_another(window, field.key()) {
                return true;
            }
            let taken = self.compose_in_page(window, field.key(), field.is_secret(), event);
            if let Ime::Commit(text) = event {
                self.edit_page_text(window, field, typed_in(field, current, text));
            }
            return taken;
        }
        if !self.draft_focused(window, focused) {
            return false;
        }
        match event {
            Ime::Preedit(text, ..) => {
                let text = text.clone();
                self.core.borrow_mut().own::<ConversationScope>().compose_draft(window, text);
            }
            Ime::Commit(text) => self.write_composed(window, text),
            Ime::Disabled => self.core.borrow_mut().own::<ConversationScope>().drop_composition(window),
            _ => return false,
        }
        self.core.borrow_mut().windows.redraw(window);
        true
    }

    /// Routes a key typed into a text of the settings: text and backspace edit it, Return starts a new line.
    pub(super) fn handle_settings_key(
        &self,
        window: WindowId,
        field: SettingsTextField,
        current: String,
        key: &Key,
    ) -> bool {
        match key {
            Key::Text(typed) => self.edit_settings_field(window, field, current + typed),
            Key::Backspace => {
                let mut text = current;
                if text.pop().is_some() {
                    self.edit_settings_field(window, field, text);
                }
            }
            Key::Enter => self.edit_settings_field(window, field, format!("{current}\n")),
            _ => return false,
        }
        true
    }

    /// Takes a key for the text that has the focus: typed text and backspace edit the draft, settings text
    /// field, picker search or page text field. Any other key is left to [`Self::run_key`].
    pub fn handle_key(&self, window: WindowId, event: &KeyEvent, focused: Option<&str>) -> bool {
        if focused == Some(feature_workspace::TURN_COMMENT_KEY) && self.comment_key(window, event) {
            return true;
        }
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
        // Return begins a line with ⌥ as well.
        let is_return = event.key == Key::Enter && !(event.mods.cmd || event.mods.ctrl || event.mods.logo);
        if (plain || is_return)
            && let Some((field, current)) = self.focused_page_text(window, focused)
        {
            let edited = match &event.key {
                Key::Text(typed) => Some(typed_in(field, current, typed)),
                Key::Enter if field.is_multiline() => Some(current + "\n"),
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
        if plain && self.draft_focused(window, focused) {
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
        false
    }

    /// Runs the command bound to a key in the user's keybinds, if there is one.
    pub(crate) fn run_key(&self, window: WindowId, event: &KeyEvent) -> bool {
        let registry = CommandRegistry::from_overrides(&self.keybinds());
        match registry.lookup(event, KeyPlatform::current()) {
            Some(Command::ConversationStop) if !self.core.borrow().has_to_stop(window) => false,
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
pub(super) mod tests {
    use std::io::Read;
    use std::path::Path;

    use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, EngineStorageRoots};
    use codepuppy_platform::{ManagedChild, ProcessSpec};
    use codepuppy_session::composer::PLAN_AGENT;
    use codepuppy_ui::components::Component;
    use codepuppy_ui::host::{A11yRole, Mods, Runtime};
    use feature_conversation::{COMPOSER, MODEL_BUTTON, MODEL_SEARCH, elicitation_input};
    use feature_models::CustomProviderField;
    use feature_workspace::FOLDER_INPUT_KEY;

    use super::*;

    /// A host over a data root that these tests never write.
    fn host(name: &str) -> DesktopHost {
        let nonce = crate::HostEnvironment::system(|_| None).ids.mint_request_id().unwrap();
        let root = std::env::temp_dir().join(format!("cp-input-{name}-{}", nonce.as_str()));
        host_at(root)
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

    /// Asks every chat a question with one line to fill in, which its page has beside the composer.
    fn ask(host: &DesktopHost) {
        let form =
            r#"{ "id": "frm_1", "sessionID": "global", "title": "?", "fields": [{ "key": "a", "type": "string" }] }"#;
        host.elicitation_asked(serde_json::from_str(form).unwrap());
    }

    /// What was typed into that line in `window`.
    fn answer(host: &DesktopHost, window: WindowId) -> String {
        let core = host.core.borrow();
        let state = core.windows.get(&window).unwrap();
        core.conversation.elicitation_text(state, elicitation_input(0)).unwrap().1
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
        assert_eq!(read(&host, window, |state| state.parts.workspace().typed().to_owned()), "/项目/a演示");
        assert_eq!(read(&host, other, |state| state.parts.workspace().typed().to_owned()), "");

        // The settings have no folder field; a chat that asks something has one of its own.
        host.set_surface(window, Surface::Settings);
        assert!(!press(&host, window, FOLDER_INPUT_KEY, Key::Text(String::from("x"))));
        ask(&host);
        host.set_surface(window, Surface::Conversation);
        assert!(press(&host, window, elicitation_input(0), Key::Text(String::from("正式"))));
        assert_eq!(answer(&host, window), "正式");
        assert_eq!(read(&host, window, |state| state.parts.workspace().typed().to_owned()), "/项目/a演示");
    }

    /// The open composition `window`'s page shows in the field keyed `key`.
    fn composition(host: &DesktopHost, window: WindowId, key: &str) -> Option<String> {
        match host.page(window)?.find(key)? {
            Node::Textbox { preedit, .. } => preedit.clone(),
            Node::Component(Component::ComposerSurface(field)) => field.preedit.clone(),
            Node::Component(Component::SearchField(field)) => field.preedit.clone(),
            Node::Component(Component::TextField(field)) => field.preedit.clone(),
            Node::Component(Component::TextArea(field)) => field.preedit.clone(),
            _ => None,
        }
    }

    #[test]
    fn an_open_composition_shows_in_every_page_text_field_and_is_gone_once_committed_or_dropped() {
        let host = host("composition");
        let window = host.open_window(Surface::Workspace).window();
        host.picker_action(window, PickerAction::AddCustomProvider).unwrap();
        ask(&host);
        let name = CustomProviderField::Name.key();
        let api_key = CustomProviderField::ApiKey.key();
        let fields = [
            (Surface::Workspace, FOLDER_INPUT_KEY, "yan"),
            (Surface::Conversation, COMPOSER, "yan"),
            (Surface::Conversation, MODEL_SEARCH, "yan"),
            (Surface::Conversation, elicitation_input(0), "yan"),
            (Surface::Automations, feature_automation::TextInput::Sentence.key(), "yan"),
            (Surface::Models, feature_models::SEARCH_KEY, "yan"),
            (Surface::Models, name, "yan"),
            // An API key is never on screen, not even while it is composed.
            (Surface::Models, api_key, "•••"),
        ];
        let compose = |text: &str| Ime::Preedit(String::from(text), None, Vec::new());
        for (surface, field, shown) in fields {
            host.set_surface(window, surface);
            match (surface, field) {
                (Surface::Conversation, COMPOSER) => begin_chat(&host, window),
                (Surface::Conversation, MODEL_SEARCH) => {
                    host.models_action(window, ModelsAction::TogglePicker).unwrap();
                }
                _ => {}
            }
            for end in [Ime::Commit(String::from("演")), Ime::Disabled, compose("")] {
                assert!(host.handle_ime(window, &compose("yan"), Some(field)));
                assert_eq!(composition(&host, window, field).as_deref(), Some(shown), "{field}");
                assert!(host.handle_ime(window, &end, Some(field)));
                assert_eq!(composition(&host, window, field), None, "{field} after {end:?}");
            }
        }
        assert_eq!(
            read(&host, window, |state| state.parts.workspace().typed().to_owned()),
            "演",
            "only the commit is kept"
        );
        assert_eq!(host.draft(window), "演");
        host.set_surface(window, Surface::Automations);
        assert!(!press(&host, window, elicitation_input(0), Key::Text(String::from("示"))), "it is on another page");
        host.set_surface(window, Surface::Conversation);
        assert!(press(&host, window, elicitation_input(0), Key::Text(String::from("示x"))));
        assert!(press(&host, window, elicitation_input(0), Key::Backspace));
        assert_eq!(answer(&host, window), "演示", "a question is filled in like any other field");
        assert!(!press(&host, window, elicitation_input(1), Key::Text(String::from("x"))), "it asks for one thing");
    }

    #[test]
    fn the_custom_endpoint_form_takes_typing_only_while_it_is_open() {
        let host = host("form");
        let window = host.open_window(Surface::Models).window();
        let key = CustomProviderField::ApiKey.key();
        assert!(!press(&host, window, key, Key::Text(String::from("sk"))));

        host.picker_action(window, PickerAction::AddCustomProvider).unwrap();
        for field in CustomProviderField::ALL {
            assert!(press(&host, window, field.key(), Key::Text(format!("{field:?}"))));
        }
        let form = read(&host, window, |state| state.parts.models().form().cloned()).unwrap();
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
    pub(in crate::application) fn run_tool(program: &str, args: &[&str], folder: &Path) -> String {
        let spec = args.iter().fold(ProcessSpec::new(program, folder), |spec, arg| spec.arg(*arg));
        let mut child = ManagedChild::spawn(&spec.inherit_env(&["PATH"])).unwrap();
        let mut printed = String::new();
        child.take_stdout().unwrap().read_to_string(&mut printed).unwrap();
        printed
    }

    /// Puts `window` into a new chat of the folder `/项目`.
    fn begin_chat(host: &DesktopHost, window: WindowId) {
        host.core.borrow_mut().windows.get_mut(&window).unwrap().chat = Some(ChatSlot {
            workspace: WorkspaceId::new("wsp_1").unwrap(),
            directory: CanonicalDirectory::new("/项目").unwrap(),
            session: None,
        });
    }

    /// A live headless window of `host` on `surface`, in a new chat.
    fn live(host: &DesktopHost, surface: Surface) -> Runtime<WindowShell> {
        let shell = host.open_window(surface);
        begin_chat(host, shell.window());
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

    fn compose(rt: &mut Runtime<WindowShell>, composition: &str) {
        rt.ime(Ime::Preedit(composition.to_owned(), None, Vec::new()));
        rt.frame(0.0);
    }

    /// Whether the window had the system end what it composes. It says so then, as macOS does.
    pub(in crate::application) fn system_ended(rt: &mut Runtime<WindowShell>) -> bool {
        // Once for what the window asks, once for where the keyboard goes.
        rt.frame(0.0);
        rt.frame(0.0);
        let is_ended = std::mem::take(&mut rt.core_mut().edit.ime_reset);
        if is_ended {
            rt.ime(Ime::Disabled);
            rt.frame(0.0);
        }
        is_ended
    }

    fn drop_paths(host: &DesktopHost, rt: &mut Runtime<WindowShell>, paths: Vec<PathBuf>) {
        rt.drop_files(paths, None);
        settle_drop(host, rt);
    }

    fn settle_drop(host: &DesktopHost, rt: &mut Runtime<WindowShell>) {
        // Once to tell the files from the folders, once for what each of them asks for.
        for _ in 0..3 {
            rt.frame(0.0);
            host.flush_background();
        }
        rt.frame(0.0);
    }

    /// Drops `paths` while the folder lane is busy, does `meanwhile` before anybody looked at them, and
    /// lets the lane go on.
    fn drop_paths_slowly(
        host: &DesktopHost,
        rt: &mut Runtime<WindowShell>,
        paths: Vec<PathBuf>,
        meanwhile: impl FnOnce(&DesktopHost, WindowId),
    ) {
        // What the host changed since the last frame is drawn before anything is dropped on it, with the entry
        // of the chat brought into view, and what the frames began is done: what was typed is written, so the
        // paths are all that waits.
        for _ in 0..2 {
            rt.frame(0.0);
            host.flush_background();
        }
        let release = host.core.borrow_mut().hold_lane(LaneName::Folder);
        rt.frame(0.0);
        rt.drop_files(paths, None);
        rt.frame(0.0);
        assert_eq!(host.pending_background_jobs(), 2, "the dropped paths wait behind the busy lane");
        meanwhile(host, rt.state.window());
        rt.frame(0.0);
        drop(release);
        settle_drop(host, rt);
    }

    fn session(id: &str) -> Option<SessionId> {
        Some(SessionId::new(id).unwrap())
    }

    /// The names of the files attached to the draft of `key`.
    fn attached(host: &DesktopHost, key: &DraftKey) -> Vec<String> {
        let snapshot = host.session_snapshot();
        let held = snapshot.drafts.get(key).map(|draft| draft.attachments.clone()).unwrap_or_default();
        held.into_iter().filter_map(|held| held.filename).collect()
    }

    fn value(rt: &Runtime<WindowShell>, field: &str) -> String {
        rt.accessibility_tree()
            .nodes
            .into_iter()
            .map(|(_, node)| node)
            .filter(|node| matches!(node.role(), A11yRole::TextInput | A11yRole::MultilineTextInput))
            .find(|node| node.author_id() == Some(field))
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

        ask(&host);
        rt.frame(0.0);
        click(&mut rt, elicitation_input(0));
        paste(&mut rt, "正式\n环境");
        assert_eq!(answer(&host, window), "正式环境");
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
    fn a_composition_over_the_selected_text_replaces_it_once_committed_and_leaves_it_when_cancelled() {
        let host = host("compose-over");
        let mut rt = live(&host, Surface::Conversation);
        let window = rt.state.window();
        ask(&host);
        rt.frame(0.0);
        for field in [COMPOSER, elicitation_input(0)] {
            let cancels: [fn(&mut Runtime<WindowShell>); 2] = [
                |rt| compose(rt, ""),
                |rt| {
                    rt.ime(Ime::Disabled);
                    rt.frame(0.0);
                },
            ];
            for cancel in cancels {
                click(&mut rt, field);
                select_all(&mut rt);
                hit(&mut rt, Key::Backspace, Mods::NONE);
                paste(&mut rt, "原来的中文草稿");
                select_all(&mut rt);
                compose(&mut rt, "n");
                compose(&mut rt, "ni");
                assert_eq!(value(&rt, field), "原来的中文草稿", "{field}: nothing is written yet");
                cancel(&mut rt);
                assert_eq!(value(&rt, field), "原来的中文草稿", "{field}: nothing was written");

                // Some systems end the composition before they commit it.
                compose(&mut rt, "ni hao");
                compose(&mut rt, "");
                commit(&mut rt, "你好");
                assert_eq!(value(&rt, field), "你好", "{field}");
                undo(&mut rt);
                assert_eq!(value(&rt, field), "原来的中文草稿", "{field}: one step brings the replaced text back");
            }
        }
        assert_eq!(host.draft(window), "原来的中文草稿");
    }

    #[test]
    fn selected_text_is_highlighted_until_a_press_or_another_key() {
        let host = host("highlight");
        let mut rt = live(&host, Surface::Conversation);
        ask(&host);
        rt.frame(0.0);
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
            [|rt| hit(rt, Key::Left, Mods::NONE), |rt| click(rt, COMPOSER), |rt| click(rt, elicitation_input(0))];
        for release in releases {
            click(&mut rt, COMPOSER);
            select_all(&mut rt);
            assert_ne!(drawn(&mut rt), plain);
            release(&mut rt);
            assert_eq!(drawn(&mut rt), plain);
        }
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
        ask(&host);
        rt.frame(0.0);
        click(&mut rt, elicitation_input(0));
        undo(&mut rt);
        assert_eq!(host.draft(window), "草稿");
        click(&mut rt, COMPOSER);
        write(&mut rt, "一");
        host.conversation_action(window, ConversationAction::EditDraft(String::from("别处写的"))).unwrap();
        undo(&mut rt);
        assert_eq!(host.draft(window), "别处写的");
    }

    #[test]
    fn undo_goes_back_to_an_empty_text_however_many_steps_that_takes() {
        let host = host("undo-all");
        let mut rt = live(&host, Surface::Conversation);
        let window = rt.state.window();
        click(&mut rt, COMPOSER);
        write(&mut rt, "字");
        write(&mut rt, &" 字".repeat(120));
        for _ in 0..120 {
            undo(&mut rt);
        }
        assert_eq!(host.draft(window), "字");
        undo(&mut rt);
        assert_eq!(host.draft(window), "");
    }

    #[test]
    fn one_pasted_character_is_a_step_of_its_own_between_typed_ones() {
        let host = host("undo-paste");
        let mut rt = live(&host, Surface::Conversation);
        let window = rt.state.window();
        click(&mut rt, COMPOSER);
        write(&mut rt, "ba");
        paste(&mut rt, "好");
        write(&mut rt, "cd");
        for before in ["ba好", "ba", ""] {
            undo(&mut rt);
            assert_eq!(host.draft(window), before);
        }
    }

    #[test]
    fn an_api_key_leaves_no_steps_to_bring_it_back_with() {
        let host = host("secret");
        let mut rt = live(&host, Surface::Models);
        let window = rt.state.window();
        host.picker_action(window, PickerAction::AddCustomProvider).unwrap();
        rt.frame(0.0);
        let field = CustomProviderField::ApiKey;
        let typed = |host: &DesktopHost| {
            read(host, window, |state| state.parts.models().form().cloned()).unwrap().text(field).to_owned()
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
        let files = vec![folder.with("第一份 报告.txt"), folder.with("图.png"), folder.with("空格结尾 ")];
        let mut rt = live(&host, Surface::Settings);
        let window = rt.state.window();
        host.core.borrow_mut().own::<ConversationScope>().type_attachment(window, String::from("/写了一半"));

        drop_paths(&host, &mut rt, files);
        let key = host.draft_key(window).unwrap();
        assert_eq!(attached(&host, &key), ["第一份 报告.txt", "图.png", "空格结尾 "]);
        assert_eq!(host.window(window).unwrap().surface, Surface::Conversation, "the files show where they went");
        assert_eq!(read(&host, window, |state| state.parts.conversation().attachment_input().to_owned()), "/写了一半");
        assert_eq!(host.job_error(window), None);

        // A file that is gone by the time it is read is said, and is not attached.
        drop_paths(&host, &mut rt, vec![folder.0.join("没有.txt")]);
        assert_eq!(attached(&host, &key).len(), 3);
        assert!(host.job_error(window).is_some());
    }

    #[test]
    fn a_file_dropped_on_one_session_stays_with_it_when_the_window_moves_to_another() {
        let host = host("drop-switch");
        let folder = Folder::new("drop-switch");
        let mut rt = live(&host, Surface::Conversation);
        let window = rt.state.window();
        let draft_in = |id: &str, text: &str| {
            host.open_chat_session(window, session(id)).unwrap();
            host.conversation_action(window, ConversationAction::EditDraft(text.to_owned())).unwrap();
            host.draft_key(window).unwrap()
        };
        let second = draft_in("ses_b", "乙会话的草稿");
        let first = draft_in("ses_a", "甲会话的草稿");

        drop_paths_slowly(&host, &mut rt, vec![folder.with("甲的资料.txt")], |host, window| {
            host.open_chat_session(window, session("ses_b")).unwrap();
            host.set_surface(window, Surface::Settings);
        });
        assert_eq!((attached(&host, &first), attached(&host, &second)), (vec![String::from("甲的资料.txt")], vec![]));
        assert_eq!(host.job_error(window), None);
        assert_eq!(host.draft_key(window).unwrap(), second, "the window stays in the session it moved to");
        assert_eq!(host.window(window).unwrap().surface, Surface::Settings, "and on its page: the file is not there");
        assert_eq!(host.draft(window), "乙会话的草稿");

        // One that cannot be read is said, and offers the session of the window no path of the other.
        let gone = folder.0.join("没有.txt");
        host.open_chat_session(window, session("ses_a")).unwrap();
        drop_paths_slowly(&host, &mut rt, vec![gone], |host, window| {
            host.open_chat_session(window, session("ses_b")).unwrap();
        });
        assert_eq!((attached(&host, &first).len(), attached(&host, &second).len()), (1, 0));
        assert!(host.job_error(window).is_some());
        assert_eq!(read(&host, window, |state| state.parts.conversation().attachment_input().to_owned()), "");
    }

    #[test]
    fn a_file_dropped_on_a_new_chat_follows_it_into_the_session_it_becomes() {
        let host = host("drop-new-chat");
        let folder = Folder::new("drop-new-chat");
        let mut rt = live(&host, Surface::Conversation);
        let window = rt.state.window();
        host.conversation_action(window, ConversationAction::EditDraft(String::from("先发出去"))).unwrap();
        let slot = host.draft_key(window).unwrap();
        drop_paths_slowly(&host, &mut rt, vec![folder.with("后到.txt")], |host, window| {
            let slot = host.draft_key(window).unwrap();
            let directory = host.chat(window).unwrap().directory;
            host.core.borrow_mut().send_and_admit(window, &slot, directory);
        });
        let became = host.draft_key(window).unwrap();
        assert!(became.session.is_some());
        assert_eq!((attached(&host, &became), attached(&host, &slot)), (vec![String::from("后到.txt")], vec![]));

        // A session the window only moves to is not what the new chat became.
        host.open_chat_session(window, None).unwrap();
        drop_paths_slowly(&host, &mut rt, vec![folder.with("留在新会话.txt")], |host, window| {
            host.open_chat_session(window, became.session.clone()).unwrap();
        });
        assert_eq!((attached(&host, &became).len(), attached(&host, &slot)), (1, vec![String::from("留在新会话.txt")]));
    }

    /// Another new chat may have become a session meanwhile, or the window may have gone on to one: the file is of
    /// the new chat it was dropped on, whatever that has become.
    #[test]
    fn a_file_dropped_on_a_new_chat_goes_to_what_that_chat_became_and_to_no_other() {
        let host = host("drop-became");
        let folder = Folder::new("drop-became");
        let (mut rt, beside) = (live(&host, Surface::Conversation), live(&host, Surface::Conversation));
        let (window, other) = (rt.state.window(), beside.state.window());
        let write = |window, text: &str| {
            host.conversation_action(window, ConversationAction::EditDraft(text.to_owned())).unwrap();
        };
        let start = |host: &DesktopHost, window| {
            let slot = host.draft_key(window).unwrap();
            let directory = host.chat(window).unwrap().directory;
            host.core.borrow_mut().send_and_admit(window, &slot, directory);
            host.draft_key(window).unwrap()
        };
        write(other, "另一个窗口先发");
        let slot = host.draft_key(window).unwrap();
        drop_paths_slowly(&host, &mut rt, vec![folder.with("留在这里.txt")], |host, window| {
            let theirs = start(host, other);
            host.open_chat_session(window, theirs.session).unwrap();
        });
        let shown = host.draft_key(window).unwrap();
        assert_eq!((attached(&host, &shown), attached(&host, &slot)), (vec![], vec![String::from("留在这里.txt")]));

        // Its own first message left, and it is in the next new chat by now.
        host.open_chat_session(window, None).unwrap();
        write(window, "这一条先发");
        let became = std::cell::RefCell::new(None);
        drop_paths_slowly(&host, &mut rt, vec![folder.with("跟着走.txt")], |host, window| {
            became.replace(Some(start(host, window)));
            host.conversation_action(window, ConversationAction::NewChat).unwrap();
        });
        let became = became.take().unwrap();
        assert_eq!(attached(&host, &became), ["跟着走.txt"], "the other one left with the message");
        assert_eq!((host.draft_key(window), attached(&host, &slot)), (Some(slot.clone()), vec![]));
    }

    /// An open composition is of the chat it was begun in. The input method may end it after the window went to
    /// another one: it is neither shown there nor written there.
    #[test]
    fn a_composition_stays_with_the_chat_it_was_begun_in() {
        let host = host("compose-switch");
        let mut rt = live(&host, Surface::Conversation);
        let window = rt.state.window();
        let draft_in = |id: &str, text: &str| {
            host.open_chat_session(window, session(id)).unwrap();
            host.conversation_action(window, ConversationAction::EditDraft(text.to_owned())).unwrap();
            host.draft_key(window).unwrap()
        };
        let second = draft_in("ses_b", "乙的草稿");
        let first = draft_in("ses_a", "甲的草稿");
        rt.frame(0.0);
        let written = |key: &DraftKey| host.session_snapshot().drafts[key].text.clone();
        let composed = || format!("{:?}", host.page(window).unwrap()).contains("ni hao");
        click(&mut rt, COMPOSER);
        compose(&mut rt, "ni hao");
        assert!(composed());

        host.open_chat_session(window, session("ses_b")).unwrap();
        assert!(!composed(), "it is not of this chat");
        // macOS ends the composition before it says what it came to, both at once, and hears of the other chat with
        // the next frame.
        rt.ime(Ime::Preedit(String::new(), None, Vec::new()));
        commit(&mut rt, "你好");
        assert_eq!((written(&first), written(&second)), (String::from("甲的草稿你好"), String::from("乙的草稿")));

        // The next one is of the chat it is begun in.
        compose(&mut rt, "ni hao");
        assert!(composed());
        commit(&mut rt, "你好");
        assert_eq!(written(&second), "乙的草稿你好");

        // One that was given up writes nothing, and what is put in without one is of the chat in the window.
        compose(&mut rt, "ni hao");
        host.open_chat_session(window, session("ses_a")).unwrap();
        compose(&mut rt, "");
        commit(&mut rt, "🙂");
        assert_eq!((written(&first), written(&second)), (String::from("甲的草稿你好🙂"), String::from("乙的草稿你好")));
    }

    /// The keyboard goes to another chat, page or field while letters are composed: they stay where they were
    /// written as they showed, the system ends them, and the next ones are of the text on the screen.
    #[test]
    fn unfinished_letters_stay_in_the_text_the_keyboard_leaves_and_the_next_begin_in_another() {
        type Leave = fn(&mut Runtime<WindowShell>);
        let ways: [(&str, Leave, Option<&str>); 3] = [
            ("chat", |rt| hit(rt, Key::Command('n'), Mods::CMD), Some(COMPOSER)),
            ("page", |rt| hit(rt, Key::Command(','), Mods::CMD), None),
            ("field", |rt| click(rt, MODEL_BUTTON), Some(MODEL_SEARCH)),
        ];
        for (way, leave, next) in ways {
            let folder = Folder::new("leave");
            let host = host_at(folder.0.clone());
            let mut rt = live(&host, Surface::Conversation);
            let window = rt.state.window();
            host.open_chat_session(window, session("ses_a")).unwrap();
            host.conversation_action(window, ConversationAction::EditDraft(String::from("甲的草稿"))).unwrap();
            let first = host.draft_key(window).unwrap();
            let written = |key: &DraftKey| host.session_snapshot().drafts.get(key).map(|draft| draft.text.clone());
            rt.frame(0.0);
            click(&mut rt, COMPOSER);
            compose(&mut rt, "ni hao");

            leave(&mut rt);
            assert!(system_ended(&mut rt), "{way}: the system goes on with it");
            assert_eq!(written(&first).as_deref(), Some("甲的草稿ni hao"), "{way}");
            let shown = format!("{:?}", host.page(window).unwrap());
            assert!(!shown.contains("preedit: Some"), "{way}: nothing is composed any more");
            let Some(next) = next else { continue };
            compose(&mut rt, "ma");
            assert_eq!(composition(&host, window, next).as_deref(), Some("ma"), "{way}");
            commit(&mut rt, "吗");
            assert_eq!(
                (value(&rt, next).as_str(), written(&first).as_deref()),
                ("吗", Some("甲的草稿ni hao")),
                "{way}"
            );
        }
    }

    #[test]
    fn unfinished_letters_stay_in_any_field_but_a_secret_one() {
        let folder = Folder::new("leave-fields");
        let host = host_at(folder.0.clone());
        let mut rt = live(&host, Surface::Conversation);
        let window = rt.state.window();
        host.flush_background();
        let mut leaves = |from: Surface, field: &str, page: Surface| {
            host.set_surface(window, from);
            rt.frame(0.0);
            click(&mut rt, field);
            compose(&mut rt, "zi ti");
            host.set_surface(window, page);
            assert!(system_ended(&mut rt), "{field}: the system goes on with it");
        };
        host.models_action(window, ModelsAction::TogglePicker).unwrap();
        leaves(Surface::Conversation, MODEL_SEARCH, Surface::Settings);
        let tools = SettingsSectionTab::Tools;
        host.settings_action(window, feature_settings::FeatureAction::SelectSection(tools)).unwrap();
        host.flush_background();
        let capability = SettingsTextField::Capability;
        let before = host.focused_settings_field(window, Some(capability.key())).unwrap().1;
        leaves(Surface::Settings, capability.key(), Surface::Models);
        host.picker_action(window, PickerAction::AddCustomProvider).unwrap();
        let form = [CustomProviderField::Name, CustomProviderField::ApiKey];
        form.iter().for_each(|field| leaves(Surface::Models, field.key(), Surface::Settings));

        let after = host.focused_settings_field(window, Some(capability.key())).unwrap().1;
        assert_eq!(after, format!("{before}zi ti"));
        assert_eq!(read(&host, window, |state| state.parts.models().picker_query().to_owned()), "zi ti");
        let filled = |field| read(&host, window, |state| state.parts.models().form().unwrap().text(field).to_owned());
        assert_eq!(form.map(filled), ["zi ti", ""]);
        for page in Surface::ALL {
            host.set_surface(window, page);
            assert!(!format!("{:?}", host.page(window)).contains("preedit: Some"), "{page:?}: nothing is composed");
        }

        // The letter after the keyboard was sent to another field is heard there before the window is polled.
        host.set_surface(window, Surface::Models);
        rt.frame(0.0);
        click(&mut rt, form[0].key());
        compose(&mut rt, "hao");
        rt.update(|_, tx| tx.focus(form[1].key(), true));
        compose(&mut rt, "hao m");
        assert!(system_ended(&mut rt));
        assert_eq!(filled(form[0]), "zi tihao");
    }

    /// The questions of two chats have their fields under the same keys.
    #[test]
    fn a_composition_stays_with_the_question_it_was_begun_in() {
        let folder = Folder::new("leave-question");
        let host = host_at(folder.0.clone());
        let mut rt = live(&host, Surface::Conversation);
        let window = rt.state.window();
        for (id, chat) in [("frm_1", "ses_a"), ("frm_2", "ses_b")] {
            let chat = session(chat).unwrap();
            host.core.borrow_mut().open_history(window, &chat).ok();
            let asked = format!(
                r#"{{ "id": "{id}", "sessionID": "{chat}", "title": "?", "fields": [{{ "key": "a", "type": "string" }}] }}"#
            );
            host.elicitation_asked(serde_json::from_str(&asked).unwrap());
        }
        host.open_chat_session(window, session("ses_a")).unwrap();
        rt.frame(0.0);
        let field = elicitation_input(0);
        click(&mut rt, field);
        compose(&mut rt, "ni hao");
        host.open_chat_session(window, session("ses_b")).unwrap();
        assert!(system_ended(&mut rt), "the system goes on with it");
        assert_eq!((composition(&host, window, field), value(&rt, field)), (None, String::new()));
        compose(&mut rt, "ma");
        commit(&mut rt, "吗");
        assert_eq!(value(&rt, field), "吗");
        host.open_chat_session(window, session("ses_a")).unwrap();
        rt.frame(0.0);
        assert_eq!(value(&rt, field), "ni hao");
    }

    /// What did not arrive comes back while the user writes the next message and has letters composed for it: neither
    /// is broken into, and what the message said is no part of it.
    #[test]
    fn what_comes_back_is_not_put_into_what_is_being_written() {
        use codepuppy_contracts::session::{DefiniteSendError, PromptAdmission, SendFailure};
        let folder = Folder::new("comes-back");
        let host = host_at(folder.0.clone());
        let mut rt = live(&host, Surface::Conversation);
        let window = rt.state.window();
        host.open_chat_session(window, session("ses_a")).unwrap();
        rt.frame(0.0);
        click(&mut rt, COMPOSER);
        write(&mut rt, "先发这条");
        let slot = host.draft_key(window).unwrap();
        let directory = host.chat(window).unwrap().directory;
        let sent = host.core.borrow_mut().begin_send(&slot, directory);
        rt.frame(0.0);
        write(&mut rt, "在写的");
        compose(&mut rt, "ni hao");
        let failure = SendFailure::Definite { error: DefiniteSendError::InvalidRequest };
        host.core.borrow_mut().end_send(window, &sent, PromptAdmission::Rejected { failure });
        assert!(!system_ended(&mut rt), "the text is the same one");
        commit(&mut rt, "你好");
        let draft = host.draft(window);
        assert_eq!(draft.rsplit("\n\n").next(), Some("在写的你好"), "{draft}");
    }

    /// The same with nothing written yet: letters that are composed are what the user is writing.
    #[test]
    fn what_comes_back_waits_while_the_first_letters_are_composed() {
        use codepuppy_contracts::session::{DefiniteSendError, PromptAdmission, SendFailure};
        let folder = Folder::new("comes-back-composing");
        let host = host_at(folder.0.clone());
        let mut rt = live(&host, Surface::Conversation);
        let window = rt.state.window();
        host.open_chat_session(window, session("ses_a")).unwrap();
        rt.frame(0.0);
        click(&mut rt, COMPOSER);
        write(&mut rt, "先发这条");
        let slot = host.draft_key(window).unwrap();
        let directory = host.chat(window).unwrap().directory;
        let sent = host.core.borrow_mut().begin_send(&slot, directory);
        rt.frame(0.0);
        compose(&mut rt, "ni hao");
        let failure = SendFailure::Definite { error: DefiniteSendError::InvalidRequest };
        host.core.borrow_mut().end_send(window, &sent, PromptAdmission::Rejected { failure });
        commit(&mut rt, "你好");
        assert_eq!(host.draft(window), "你好");
    }

    /// What goes on in the same text is not ended, and what the system says of the text before is heard there.
    #[test]
    fn a_composition_ends_only_when_the_keyboard_leaves_its_text() {
        let folder = Folder::new("compose-on");
        let host = host_at(folder.0.clone());
        let mut rt = live(&host, Surface::Conversation);
        let window = rt.state.window();
        click(&mut rt, COMPOSER);
        write(&mut rt, "先发这条");
        let slot = host.draft_key(window).unwrap();
        compose(&mut rt, "ni hao");
        let directory = host.chat(window).unwrap().directory;
        host.core.borrow_mut().send_and_admit(window, &slot, directory);
        let became = host.draft_key(window).unwrap();
        assert!(became.session.is_some() && !system_ended(&mut rt), "the chat is the same one");
        commit(&mut rt, "你好");
        assert_eq!(host.draft(window), "你好");
        // Given up: it writes nothing.
        compose(&mut rt, "ni hao");
        compose(&mut rt, "");
        assert!(!system_ended(&mut rt));

        // The system had the choice of the user before it heard of the other chat.
        compose(&mut rt, "ni hao");
        host.open_chat_session(window, session("ses_b")).unwrap();
        rt.ime(Ime::Preedit(String::new(), None, Vec::new()));
        commit(&mut rt, "你好");
        assert_eq!(
            (host.session_snapshot().drafts[&became].text.as_str(), host.draft(window)),
            ("你好你好", String::new())
        );
        // And another letter.
        compose(&mut rt, "ni hao");
        host.open_chat_session(window, became.session.clone()).unwrap();
        rt.ime(Ime::Preedit(String::from("ni hao m"), None, Vec::new()));
        system_ended(&mut rt);
        let kept = host
            .session_snapshot()
            .drafts
            .iter()
            .find(|(key, _)| key.session == session("ses_b"))
            .map(|(_, draft)| draft.text.clone());
        assert_eq!((kept.as_deref(), host.draft(window)), (Some("ni hao m"), String::from("你好你好")));
    }

    /// Shift and Tab in the composer have the chat in front of the user plan first, and work again.
    #[test]
    fn the_plan_key_turns_the_chat_of_the_window_to_planning_and_back() {
        let host = host("plan-key");
        let (mut rt, beside) = (live(&host, Surface::Conversation), live(&host, Surface::Conversation));
        let windows = [rt.state.window(), beside.state.window()];
        host.open_chat_session(windows[1], session("ses_b")).unwrap();
        let plans = || {
            let chats = windows.map(|window| host.core.borrow().draft_key(window).unwrap());
            let drafts = &host.session_snapshot().drafts;
            chats.map(|chat| drafts.get(&chat).and_then(|draft| draft.agent.as_deref()) == Some(PLAN_AGENT))
        };
        let mut seen = vec![plans()];
        for _ in 0..2 {
            click(&mut rt, COMPOSER);
            hit(&mut rt, Key::Tab, Mods { shift: true, ..Mods::NONE });
            seen.push(plans());
        }
        assert_eq!(seen, [[false, false], [true, false], [false, false]]);
    }

    /// What the user puts in is for the chat in front of them, whatever is still composed in the window beside it or
    /// was composed in this one.
    #[test]
    fn what_is_put_in_goes_to_the_chat_of_the_window_whatever_is_composed_for_another_one() {
        type PutIn = fn(&DesktopHost, &mut Runtime<WindowShell>, PathBuf);
        let ways: [(&str, PutIn); 3] = [
            ("typed", |_, rt, _| write(rt, "放进来的")),
            ("pasted", |_, rt, _| paste(rt, "放进来的")),
            ("dropped", |host, rt, file| drop_paths(host, rt, vec![file])),
        ];
        let folder = Folder::new("put-in");
        let put = |host: &DesktopHost, key: &DraftKey| {
            (host.session_snapshot().drafts[key].text.clone(), attached(host, key))
        };
        let with = |draft: &str, way: &str| match way {
            "dropped" => (draft.to_owned(), vec![String::from("放进来的.txt")]),
            _ => (format!("{draft}放进来的"), vec![]),
        };
        let mut astray = Vec::new();
        for (way, put_in) in ways {
            for is_beside in [false, true] {
                let kept = Folder::new("put-in-host");
                let host = host_at(kept.0.clone());
                let (mut rt, mut beside) = (live(&host, Surface::Conversation), live(&host, Surface::Conversation));
                let (window, other) = (rt.state.window(), beside.state.window());
                let draft_in = |window, id: &str, text: &str| {
                    host.open_chat_session(window, session(id)).unwrap();
                    host.conversation_action(window, ConversationAction::EditDraft(text.to_owned())).unwrap();
                    host.draft_key(window).unwrap()
                };
                let second = draft_in(if is_beside { other } else { window }, "ses_b", "乙的草稿");
                let first = draft_in(window, "ses_a", "甲的草稿");
                rt.frame(0.0);
                click(&mut rt, COMPOSER);
                compose(&mut rt, "ni hao");

                // The other chat comes into this window, or is in one beside it.
                let shown = if is_beside {
                    beside.frame(0.0);
                    click(&mut beside, COMPOSER);
                    &mut beside
                } else {
                    host.open_chat_session(window, session("ses_b")).unwrap();
                    assert!(system_ended(&mut rt), "the system goes on with it");
                    &mut rt
                };
                put_in(&host, shown, folder.with("放进来的.txt"));
                let came = (put(&host, &first), put(&host, &second));
                commit(&mut rt, "你好");
                let ended = (put(&host, &first).0, put(&host, &second));
                let theirs = with("乙的草稿", way);
                // In one window the next word is of the other chat, as is all else.
                let (left, ends) = if is_beside {
                    ("甲的草稿", ("甲的草稿你好", theirs.clone()))
                } else {
                    ("甲的草稿ni hao", ("甲的草稿ni hao", (format!("{}你好", theirs.0), theirs.1.clone())))
                };
                let is_right =
                    came == ((left.to_owned(), vec![]), theirs) && (ended.0.as_str(), ended.1.clone()) == ends;
                if !is_right {
                    astray.push((way, is_beside, came, ended));
                }
            }
        }
        assert!(astray.is_empty(), "{astray:#?}");
    }

    #[test]
    fn a_dropped_file_outlives_an_engine_start_but_neither_its_account_nor_its_folder() {
        let host = host("drop-fences");
        let folder = Folder::new("drop-fences");
        let mut rt = live(&host, Surface::Conversation);
        let window = rt.state.window();
        let key = host.draft_key(window).unwrap();
        drop_paths_slowly(&host, &mut rt, vec![folder.with("引擎启动.txt")], |host, _| {
            host.core.borrow_mut().server.set_generation(EngineGeneration::new(9));
        });
        assert_eq!(attached(&host, &key), ["引擎启动.txt"], "an engine that starts takes no file away");

        drop_paths_slowly(&host, &mut rt, vec![folder.with("换了账号.txt")], |host, _| {
            host.account_service().unwrap().forget_all_credentials();
            host.account_changed();
        });
        assert_eq!((attached(&host, &key).len(), host.job_error(window)), (1, None));

        // The window left the folder, which another window still has open: the draft is there to go back to.
        let elsewhere = |host: &DesktopHost, window: WindowId| {
            let mut core = host.core.borrow_mut();
            let chat = core.windows.get_mut(&window).unwrap().chat.as_mut().unwrap();
            chat.workspace = WorkspaceId::new("wsp_2").unwrap();
        };
        let (other, here) = (live(&host, Surface::Conversation), host.chat(window));
        drop_paths_slowly(&host, &mut rt, vec![folder.with("离开了文件夹.txt")], elsewhere);
        assert_eq!((attached(&host, &key).len(), host.job_error(window)), (2, None));

        // No window has it open any more: nobody could find the draft again.
        host.close_window(other.state.window());
        host.core.borrow_mut().windows.get_mut(&window).unwrap().chat = here;
        drop_paths_slowly(&host, &mut rt, vec![folder.with("换了文件夹.txt")], elsewhere);
        assert_eq!(host.job_error(window), Some(HostError::NoWorkspace));
        let there = host.draft_key(window).unwrap();
        assert_eq!((attached(&host, &key).len(), attached(&host, &there)), (2, vec![]));
    }

    /// It is on the draft before it is read, and the draft stays when the account goes.
    #[test]
    fn an_attached_file_is_read_whatever_becomes_of_the_account() {
        let host = host("attach-account");
        let folder = Folder::new("attach-account");
        let rt = live(&host, Surface::Conversation);
        let (window, key) = (rt.state.window(), host.draft_key(rt.state.window()).unwrap());
        host.flush_background();
        let release = host.core.borrow_mut().hold_lane(LaneName::Folder);
        let target = host.core.borrow().drop_target(window);
        host.core.borrow_mut().attach_dropped(window, &target, vec![folder.with("说明.txt")]).unwrap();
        host.account_service().unwrap().forget_all_credentials();
        host.account_changed();
        drop(release);
        host.flush_background();
        assert_eq!((attached(&host, &key), host.job_error(window)), (vec![String::from("说明.txt")], None));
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
        assert!(host.shows(window, Surface::Workspace));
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
        assert_eq!(read(&host, window, |state| state.parts.conversation().attachment_input().to_owned()), "");

        // The folder that opens before the file was looked at takes it.
        drop_paths_slowly(&host, &mut rt, vec![folder.with("早到.txt")], |host, window| {
            host.core.borrow_mut().windows.get_mut(&window).unwrap().chat = Some(ChatSlot {
                workspace: WorkspaceId::new("wsp_1").unwrap(),
                directory: CanonicalDirectory::new("/项目").unwrap(),
                session: None,
            });
        });
        assert_eq!(attached(&host, &host.draft_key(window).unwrap()), ["早到.txt"]);
    }
}
