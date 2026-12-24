//! Windows: the window scope (ADR-059 `LifecycleScope::Window`). Each window keeps its own page,
//! theme, locale, picker, page selections, typed drafts, input-method composition and
//! the leases it holds. Nothing here is a business fact: every window reads the domains' published
//! facts, so a commit in one window is what every window shows on its next frame, while what one
//! window types or selects never reaches another.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;

use codepuppy_contracts::entities::{
    AccountEpoch, ApprovalReceipt, ApprovalRequestId, AutomationId, CanonicalDirectory, ElicitationRequestId, PartId,
    SessionId, WindowId, WorkspaceId,
};
use codepuppy_contracts::primitives::{LeaseOwner, Redacted, ResourceLease};
use codepuppy_contracts::session::PromptDelivery;
use codepuppy_contracts::settings::{SettingsAuthority, SettingsWriteError};
use codepuppy_session::ModelPick;
use codepuppy_ui::{DesktopTheme, Locale, Node, ThemeChoice};
use codepuppy_workspace::{DeepLinkRoute, MemoryError, MemoryProjection};
use feature_customization::{CustomizationChannel, ItemRef};
use feature_models::{CustomProviderField, CustomProviderForm, SendNotice};
use feature_settings::{SavedRuleView, SettingsSectionTab, SettingsTextField};

use crate::application::HostError;
use crate::application::approval_desk::{ApprovalError, PresentedApproval};
use crate::navigation::Surface;
use crate::runtime::{HeldLease, LastRefusal, LeaseBook};

/// Window size of a real window, in points.
pub const WINDOW_SIZE: (f32, f32) = (960.0, 720.0);

/// What one window shows of the memory projection.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WindowMemory {
    /// The projection the window's draft is based on; `None` while it cannot be read.
    pub base: Option<MemoryProjection>,
    /// The window's unsaved text; `None` shows the base text.
    pub draft: Option<String>,
    /// The memory changed elsewhere while the window held a draft (or a save was refused for it).
    pub conflict: bool,
    /// The window's own writes still with the memory worker.
    pub writing: usize,
    /// The last write of this window refused for a reason other than a conflict.
    pub refused: LastRefusal<MemoryError>,
}

impl WindowMemory {
    /// Adopts a fresh read: a window without a draft simply shows it; a window with a draft keeps
    /// its text and is told the memory changed underneath it.
    pub fn observe(&mut self, current: Result<MemoryProjection, MemoryError>) {
        match current {
            Ok(projection) => {
                let moved = self.base.as_ref().is_some_and(|base| base.revision != projection.revision);
                if self.draft.is_some() && moved {
                    self.conflict = true;
                } else if self.draft.is_none() {
                    self.base = Some(projection);
                    self.conflict = false;
                }
            }
            Err(MemoryError::RevisionConflict { current }) => {
                self.conflict = true;
                if self.draft.is_none() {
                    self.base = Some(*current);
                }
            }
            Err(_) => {
                if self.draft.is_none() {
                    self.base = None;
                }
            }
        }
    }

    /// Throws the draft away and shows `current`.
    pub fn reload(&mut self, current: Result<MemoryProjection, MemoryError>) {
        self.draft = None;
        self.conflict = false;
        self.refused.clear();
        self.base = current.ok();
    }

    /// The result of this window's own write `seq`. A text typed while the write was in flight stays.
    pub fn written(&mut self, seq: u64, saved_text: Option<&str>, result: Result<MemoryProjection, MemoryError>) {
        self.writing = self.writing.saturating_sub(1);
        match result {
            Ok(projection) => {
                if self.draft.as_deref() == saved_text {
                    self.draft = None;
                }
                self.base = Some(projection);
                self.conflict = false;
                self.refused.committed(seq);
            }
            Err(conflict @ MemoryError::RevisionConflict { .. }) => self.observe(Err(conflict)),
            Err(error) => self.refused.refused(seq, error),
        }
    }
}

/// The window-local choices of the workspace page.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WorkspaceWindow {
    pub tab: feature_workspace::WorkspaceTab,
    /// Paths of the folders the window expanded in the file tree.
    pub expanded_folders: BTreeSet<String>,
    /// Entries the window asked to list of long folders, by path; the others keep the first batch.
    pub folder_limits: BTreeMap<String, usize>,
    /// Rows the window asked the whole tree to hold; less than the first batch asks for nothing.
    pub tree_row_limit: usize,
    pub selected_file: Option<String>,
    pub selected_change: Option<String>,
    pub selected_terminal: Option<codepuppy_contracts::primitives::LeaseId>,
}

/// The window-local choices of the Customization Center.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CustomizationWindow {
    pub channel: CustomizationChannel,
    pub selected: Option<ItemRef>,
    /// What the window typed for the options of the selected entry and has not saved, by option.
    pub option_drafts: BTreeMap<String, Redacted<String>>,
    /// The path of a file to import the window typed.
    pub import_input: String,
    /// What the window's last connector test or install ended in, as the page says it.
    pub notice: Option<String>,
}

/// What the user allowed for good, as a window last read it: by the account signed in then, in the
/// workspace the window was in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedRules {
    pub account_epoch: AccountEpoch,
    pub workspace: Option<WorkspaceId>,
    pub rules: Vec<SavedRuleView>,
}

/// The window-local choices of one window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowSummary {
    pub surface: Surface,
    /// What the window was switched to for now; without it the window follows the settings.
    pub theme: Option<ThemeChoice>,
    pub locale: Locale,
    pub picker_open: bool,
}

/// The workspace page a window drew. A press on it means the rows and terminals drawn here, whatever
/// another window changed since, and nothing of a folder the window went to since.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PresentedWorkspace {
    /// The workspace the window was in; `None` without one.
    pub workspace: Option<WorkspaceId>,
    pub props: feature_workspace::ViewProps,
}

/// What a window showed in its last frame.
#[derive(Clone, Debug, PartialEq)]
pub struct Presented {
    pub surface: Surface,
    pub theme: DesktopTheme,
    pub system_dark: bool,
    /// The settings authority the window showed: its edit base.
    pub settings: Option<SettingsAuthority>,
    /// The account epoch the window showed; its account presses carry it, so a press in a window
    /// still showing an earlier account is dropped.
    pub account_epoch: AccountEpoch,
    pub followup: PromptDelivery,
    pub font_size: u32,
    /// The page tree rendered in the body.
    pub page: Node,
    /// The status bar tree rendered under the body.
    pub status: Node,
    /// The approval card the window drew, if any: its buttons decide exactly this request.
    pub approval: Option<PresentedApproval>,
    /// The question the window drew, if any: its card settles exactly this one.
    pub elicitation: Option<ElicitationRequestId>,
    /// The past chats the window listed: a press finds its chat by position.
    pub chats: Option<Vec<feature_conversation::ChatView>>,
    /// What the page was drawn from while it was the workspace page.
    pub workspace: Option<Arc<PresentedWorkspace>>,
}

/// The chat a window shows: its workspace, that workspace's directory and the session slot
/// (`None` is the new-chat slot).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatSlot {
    pub workspace: WorkspaceId,
    pub directory: CanonicalDirectory,
    pub session: Option<SessionId>,
}

/// Something a window was asked to open and has not opened yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Opening {
    /// The folder the window starts in.
    Folder(CanonicalDirectory),
    Link(DeepLinkRoute),
}

/// What is shown of `typed` in a field for a key: a dot for each character.
pub(crate) fn dots(typed: &str) -> String {
    "•".repeat(typed.chars().count())
}

/// A single-line text field of a page whose text is the window's own draft.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PageTextField {
    CustomProvider(CustomProviderField),
    WorkspaceFolder,
    Attachment,
    AutomationPrompt,
    /// The search of the past chats.
    ChatSearch,
    /// The field at this index of the question the conversation page shows. Its text is kept with the
    /// question, for every window that shows it.
    Elicitation(usize),
    /// The path of a file to import into the extensions.
    Import,
    /// The option at this index of the entry the Customization Center shows; `secret` for one whose value
    /// is never shown.
    Option {
        field: usize,
        secret: bool,
    },
}

impl PageTextField {
    /// The accessibility key of the field on its page.
    pub(crate) const fn key(self) -> &'static str {
        match self {
            Self::CustomProvider(field) => field.key(),
            Self::WorkspaceFolder => feature_workspace::FOLDER_INPUT_KEY,
            Self::Attachment => feature_conversation::ATTACHMENT_INPUT,
            Self::AutomationPrompt => feature_automation::INSTRUCTIONS_INPUT_KEY,
            Self::ChatSearch => feature_conversation::CHAT_SEARCH,
            Self::Elicitation(field) => feature_conversation::elicitation_input(field),
            Self::Import => feature_customization::IMPORT_INPUT_KEY,
            Self::Option { field, .. } => feature_customization::option_input(field),
        }
    }

    /// Whether what is typed into the field is shown as dots and never kept beside it.
    pub(crate) const fn is_secret(self) -> bool {
        matches!(self, Self::CustomProvider(CustomProviderField::ApiKey) | Self::Option { secret: true, .. })
    }
}

/// Everything one window owns.
pub(crate) struct WindowState {
    pub(crate) summary: WindowSummary,
    pub(crate) section: SettingsSectionTab,
    /// The saved rules its settings page lists; `None` until it asked for them.
    pub(crate) saved_rules: Option<SavedRules>,
    pub(crate) memory: WindowMemory,
    /// The chat this window composes in; `None` until a workspace is chosen or a link opens one.
    pub(crate) chat: Option<ChatSlot>,
    /// The settings edit that picks a scheme in this window and ends its switch once saved: its number and
    /// the scheme.
    pub(crate) scheme_edit: Option<(u64, ThemeChoice)>,
    /// The scheme picked in this window while the settings could not be read. It holds, for this window
    /// only, as long as they cannot.
    pub(crate) unsaved_scheme: Option<ThemeChoice>,
    /// The model picked while the window had no chat yet: the first new chat it gets takes it over.
    pub(crate) early_pick: Option<ModelPick>,
    /// What the window typed into the open model picker's search field.
    pub(crate) picker_query: String,
    /// The custom endpoint the window is adding or editing; `None` while its form is closed.
    pub(crate) custom_provider_form: Option<CustomProviderForm>,
    /// The folder path the window typed and has not opened.
    pub(crate) workspace_folder_input: String,
    /// The attachment path the window typed and has not attached.
    pub(crate) attachment_input: String,
    /// The instructions the window typed for an automation it has not made.
    pub(crate) automation_prompt_input: String,
    /// The Customization Center channel and entry the window selected.
    pub(crate) customization: CustomizationWindow,
    /// The automation the window selected.
    pub(crate) automation: Option<AutomationId>,
    /// The workspace page's tab and selections.
    pub(crate) workspace_view: WorkspaceWindow,
    /// What the window typed into settings text fields and has not applied.
    pub(crate) text_drafts: BTreeMap<SettingsTextField, String>,
    /// The input method's open composition in a settings text field.
    pub(crate) composing: Option<(SettingsTextField, String)>,
    /// The input method's open composition in a page text field or the picker's search, as it shows,
    /// and the key of the field it is in.
    pub(crate) page_composing: Option<(&'static str, String)>,
    /// The input method's open composition in this window's draft.
    pub(crate) preedit: Option<String>,
    /// The window took the deep-link stream on its first frame.
    pub(crate) links_ready: bool,
    /// What the window still has to open, in the order it was asked.
    pub(crate) opening: VecDeque<Opening>,
    /// The folder of the first of them is being looked up; the others wait for it.
    pub(crate) looking_up: bool,
    /// A send that never reached the session domain (blocked, or no engine).
    pub(crate) transient: Option<SendNotice>,
    /// Why the window's last settings edit was refused, until a later edit commits.
    pub(crate) settings_error: LastRefusal<SettingsWriteError>,
    pub(crate) presented: Option<Presented>,
    /// The workspace page on the screen when the window's frame began. What the frame's poll brings
    /// is drawn, and so presented, before the frame hands on the press that waits: the press was
    /// made on this page and finds its row by position.
    pub(crate) workspace_on_screen: Option<Arc<PresentedWorkspace>>,
    pub(crate) rendered_generation: u64,
    /// The waiting approval requests whose card this window collapsed.
    pub(crate) collapsed_approvals: BTreeSet<ApprovalRequestId>,
    /// The tier selector of the conversation page is open.
    pub(crate) choosing_tier: bool,
    /// What the window searches the past chats for; `None` while their list is closed.
    pub(crate) chat_search: Option<String>,
    /// The tool cards this window opened or folded against what the settings say.
    pub(crate) turned_cards: BTreeSet<PartId>,
    /// What the window's last background approval decision ended in, until read.
    pub(crate) approval_outcome: Option<Result<Option<ApprovalReceipt>, ApprovalError>>,
    /// Why the window's last press, or the background work it queued, failed; until a later press
    /// is accepted.
    pub(crate) job_error: Option<HostError>,
    /// Where the layout last had the region of the native preview view.
    pub(crate) preview_region: Option<codepuppy_preview::NativeBounds>,
}

impl WindowState {
    pub(crate) fn new(summary: WindowSummary, chat: Option<ChatSlot>) -> WindowState {
        WindowState {
            summary,
            section: SettingsSectionTab::default(),
            saved_rules: None,
            memory: WindowMemory::default(),
            chat,
            scheme_edit: None,
            unsaved_scheme: None,
            early_pick: None,
            picker_query: String::new(),
            custom_provider_form: None,
            workspace_folder_input: String::new(),
            attachment_input: String::new(),
            automation_prompt_input: String::new(),
            customization: CustomizationWindow::default(),
            automation: None,
            workspace_view: WorkspaceWindow::default(),
            text_drafts: BTreeMap::new(),
            composing: None,
            page_composing: None,
            preedit: None,
            links_ready: false,
            opening: VecDeque::new(),
            looking_up: false,
            transient: None,
            settings_error: LastRefusal::default(),
            presented: None,
            workspace_on_screen: None,
            rendered_generation: 0,
            collapsed_approvals: BTreeSet::new(),
            choosing_tier: false,
            chat_search: None,
            turned_cards: BTreeSet::new(),
            approval_outcome: None,
            job_error: None,
            preview_region: None,
        }
    }

    /// The page text field keyed `key` with its text, when the page the window shows has it now.
    pub(crate) fn page_text(&self, key: &str) -> Option<(PageTextField, &str)> {
        match self.summary.surface {
            Surface::Models => {
                let form = self.custom_provider_form.as_ref()?;
                let field = CustomProviderField::from_key(key)?;
                Some((PageTextField::CustomProvider(field), form.text(field)))
            }
            Surface::Workspace => (key == feature_workspace::FOLDER_INPUT_KEY)
                .then_some((PageTextField::WorkspaceFolder, self.workspace_folder_input.as_str())),
            Surface::Conversation if key == feature_conversation::CHAT_SEARCH => {
                self.chat_search.as_deref().map(|query| (PageTextField::ChatSearch, query))
            }
            Surface::Conversation => (key == feature_conversation::ATTACHMENT_INPUT)
                .then_some((PageTextField::Attachment, self.attachment_input.as_str())),
            Surface::Automations => (key == feature_automation::INSTRUCTIONS_INPUT_KEY)
                .then_some((PageTextField::AutomationPrompt, self.automation_prompt_input.as_str())),
            Surface::Customization => (key == feature_customization::IMPORT_INPUT_KEY)
                .then_some((PageTextField::Import, self.customization.import_input.as_str())),
            Surface::Settings | Surface::Account => None,
        }
    }

    /// Replaces the text of a page text field; a form closed since then takes nothing.
    pub(crate) fn set_page_text(&mut self, field: PageTextField, text: String) {
        match field {
            PageTextField::CustomProvider(field) => {
                if let Some(form) = self.custom_provider_form.as_mut() {
                    form.set_text(field, text);
                }
            }
            PageTextField::WorkspaceFolder => self.workspace_folder_input = text,
            PageTextField::Attachment => self.attachment_input = text,
            PageTextField::AutomationPrompt => self.automation_prompt_input = text,
            PageTextField::ChatSearch => {
                if let Some(query) = self.chat_search.as_mut() {
                    *query = text;
                }
            }
            PageTextField::Import => self.customization.import_input = text,
            // The question itself keeps it, and the option at an index is the host's to know.
            PageTextField::Elicitation(_) | PageTextField::Option { .. } => {}
        }
    }

    /// The scheme this window is drawn in; `saved` is the one of the settings, if they can be read.
    pub(crate) fn scheme(&self, saved: Option<ThemeChoice>) -> ThemeChoice {
        self.summary.theme.or(saved).or(self.unsaved_scheme).unwrap_or_default()
    }

    /// Switches this window to the other of light and dark for now; `saved` as in [`Self::scheme`].
    /// A scheme picked here before and still on its way to the disk does not end this later switch.
    pub(crate) fn switch_scheme(&mut self, saved: Option<ThemeChoice>) {
        let system_dark = self.presented.as_ref().is_some_and(|presented| presented.system_dark);
        self.summary.theme = Some(self.scheme(saved).toggled(system_dark));
        self.scheme_edit = None;
    }

    /// The settings edit `seq` of this window was saved. If it picked the scheme, the window follows the
    /// settings from now on.
    pub(crate) fn scheme_saved(&mut self, seq: u64) {
        if self.scheme_edit.take_if(|(edit, _)| *edit == seq).is_some() {
            self.summary.theme = None;
        }
    }

    /// The settings edit `seq` of this window was refused because the settings cannot be read. If it picked
    /// the scheme, this window has it until they can. Returns whether it did.
    pub(crate) fn scheme_unsaved(&mut self, seq: u64) -> bool {
        let Some((_, picked)) = self.scheme_edit.take_if(|(edit, _)| *edit == seq) else { return false };
        self.summary.theme = None;
        self.unsaved_scheme = Some(picked);
        true
    }

    /// Forgets everything the window typed, selected or was told after the data root was emptied;
    /// the page it shows and its theme stay, and its chat returns to the new-chat slot.
    pub(crate) fn reset_after_data_clear(&mut self) {
        self.memory = WindowMemory::default();
        self.saved_rules = None;
        self.early_pick = None;
        self.unsaved_scheme = None;
        self.picker_query.clear();
        self.custom_provider_form = None;
        self.workspace_folder_input.clear();
        self.attachment_input.clear();
        self.automation_prompt_input.clear();
        self.customization = CustomizationWindow::default();
        self.automation = None;
        self.workspace_view = WorkspaceWindow::default();
        self.text_drafts.clear();
        self.composing = None;
        self.page_composing = None;
        self.preedit = None;
        self.transient = None;
        self.settings_error.clear();
        self.presented = None;
        self.workspace_on_screen = None;
        self.collapsed_approvals.clear();
        self.choosing_tier = false;
        self.chat_search = None;
        self.turned_cards.clear();
        self.approval_outcome = None;
        self.job_error = None;
        if let Some(chat) = self.chat.as_mut() {
            chat.session = None;
        }
    }
}

/// The open windows and the leases each holds.
#[derive(Default)]
pub(crate) struct WindowManager {
    windows: BTreeMap<WindowId, WindowState>,
    leases: LeaseBook,
}

impl WindowManager {
    pub(crate) fn insert(&mut self, window: WindowId, state: WindowState) {
        self.windows.insert(window, state);
    }

    /// Closes `window` and forgets the leases it held; the workspace domain releases those leases
    /// (and only those) when the window detaches.
    pub(crate) fn remove(&mut self, window: WindowId) {
        self.windows.remove(&window);
        self.leases.take_owned_by(&LeaseOwner::Window { id: window });
    }

    pub(crate) fn get(&self, window: &WindowId) -> Option<&WindowState> {
        self.windows.get(window)
    }

    pub(crate) fn get_mut(&mut self, window: &WindowId) -> Option<&mut WindowState> {
        self.windows.get_mut(window)
    }

    pub(crate) fn contains_key(&self, window: &WindowId) -> bool {
        self.windows.contains_key(window)
    }

    pub(crate) fn ids(&self) -> Vec<WindowId> {
        self.windows.keys().copied().collect()
    }

    pub(crate) fn iter_mut(&mut self) -> impl Iterator<Item = (&WindowId, &mut WindowState)> {
        self.windows.iter_mut()
    }

    pub(crate) fn values(&self) -> impl Iterator<Item = &WindowState> {
        self.windows.values()
    }

    pub(crate) fn values_mut(&mut self) -> impl Iterator<Item = &mut WindowState> {
        self.windows.values_mut()
    }

    /// Records a lease `window` took in `workspace`; it goes back when the window closes.
    pub(crate) fn hold_lease(&mut self, workspace: WorkspaceId, lease: ResourceLease) {
        self.leases.record(workspace, lease);
    }

    /// Forgets a lease that was released by its exact id and generation.
    pub(crate) fn lease_released(&mut self, lease: &ResourceLease) {
        self.leases.release(lease.lease_id, lease.generation);
    }

    /// The leases `window` holds now.
    pub(crate) fn leases_of(&self, window: WindowId) -> Vec<HeldLease> {
        self.leases.owned_by(&LeaseOwner::Window { id: window })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_saved_scheme_ends_the_switch_it_was_picked_over_and_not_a_later_one() {
        let summary =
            WindowSummary { surface: Surface::Settings, theme: None, locale: Locale::ZhCn, picker_open: false };
        let mut state = WindowState::new(summary, None);
        state.switch_scheme(Some(ThemeChoice::Dark));
        assert_eq!(state.summary.theme, Some(ThemeChoice::Light));
        state.scheme_edit = Some((7, ThemeChoice::Dark));
        state.scheme_saved(6);
        assert_eq!(state.summary.theme, Some(ThemeChoice::Light), "an earlier edit was not the pick");
        state.scheme_saved(7);
        assert_eq!(state.summary.theme, None);

        // Switched again while the next pick was on its way to the disk: the last thing done holds.
        state.scheme_edit = Some((8, ThemeChoice::Light));
        state.switch_scheme(None);
        state.scheme_saved(8);
        assert_eq!(state.summary.theme, Some(ThemeChoice::Dark));
    }

    #[test]
    fn a_data_clear_forgets_every_page_draft_and_selection_of_the_window() {
        let summary =
            WindowSummary { surface: Surface::Workspace, theme: None, locale: Locale::ZhCn, picker_open: false };
        let mut state = WindowState::new(summary, None);
        state.custom_provider_form = Some(CustomProviderForm::default());
        state.set_page_text(PageTextField::CustomProvider(CustomProviderField::ApiKey), String::from("sk-typed"));
        state.set_page_text(PageTextField::WorkspaceFolder, String::from("/project"));
        state.set_page_text(PageTextField::Attachment, String::from("/project/a.png"));
        state.set_page_text(PageTextField::AutomationPrompt, String::from("summarise"));
        state.chat_search = Some(String::new());
        state.set_page_text(PageTextField::ChatSearch, String::from("定价"));
        state.saved_rules =
            Some(SavedRules { account_epoch: AccountEpoch::new(1), workspace: None, rules: Vec::new() });
        state.turned_cards.extend(PartId::new("prt_1"));
        state.workspace_view.expanded_folders.insert(String::from("src"));
        state.customization.notice = Some(String::from("search"));

        state.reset_after_data_clear();

        assert_eq!(state.custom_provider_form, None);
        assert_eq!((state.workspace_folder_input.as_str(), state.attachment_input.as_str()), ("", ""));
        assert_eq!(state.automation_prompt_input, "");
        assert_eq!((state.chat_search, state.saved_rules.is_none(), state.turned_cards.len()), (None, true, 0));
        assert_eq!(state.workspace_view, WorkspaceWindow::default());
        assert_eq!(state.customization, CustomizationWindow::default());
        assert_eq!(state.summary, summary, "the page and theme stay");
    }
}
