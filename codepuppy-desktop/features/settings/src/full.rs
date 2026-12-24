//! The frame of the settings: the page around the cards of one section, everything the sections show
//! ([`ViewProps`]) and everything a press on them asks for ([`FeatureAction`]). The sections themselves are
//! in [`crate::sections`], one file each.
//!
//! It shows committed values and emits typed field actions; [`FeatureAction::edit_ui`] and
//! [`FeatureAction::edit_endpoints`] build the candidate the settings domain validates and commits, each
//! touching only the field it names.

use std::collections::BTreeMap;

use codepuppy_contracts::session::PromptDelivery;
use codepuppy_contracts::settings::{CodePuppySettings, EndpointOverridesV1};
use codepuppy_ui::components::{Banner, Button, InlineNotice, PageScaffold, Skeleton, Stack};
use codepuppy_ui::{Command, Message, Node, ShortcutReport, ThemeChoice, Tone, UiIntent, nodes};

use crate::sections::{AlertKind, EndpointKind, FOLDER_RULE, FontSlot, GeneralToggle, MEMORY_MAX_ITEMS, TABS_KEY};
use crate::{DocumentHealth, FONT_SIZES, SettingsSectionTab};

/// A field of the page the user types into. Keystrokes and input method events reach the field
/// that has focus; what is typed stays the window's own draft until it is applied (single-line
/// fields: Return or the section's apply button) or saved (the memory text).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SettingsTextField {
    OpenFilesWith,
    /// The font size as typed; a size outside [`FONT_SIZES`] is not applied.
    FontSize,
    Font(FontSlot),
    Endpoint(EndpointKind),
    /// The memory projection; its draft belongs to the memory editor, not to this page.
    Memory,
    /// The user capability document (`config.jsonc`), edited as the text it is.
    Capability,
}

impl SettingsTextField {
    pub const ALL: [SettingsTextField; 12] = [
        SettingsTextField::OpenFilesWith,
        SettingsTextField::FontSize,
        SettingsTextField::Font(FontSlot::Sans),
        SettingsTextField::Font(FontSlot::Mono),
        SettingsTextField::Font(FontSlot::Terminal),
        SettingsTextField::Endpoint(EndpointKind::Web),
        SettingsTextField::Endpoint(EndpointKind::Platform),
        SettingsTextField::Endpoint(EndpointKind::Account),
        SettingsTextField::Endpoint(EndpointKind::Cloud),
        SettingsTextField::Endpoint(EndpointKind::Mcp),
        SettingsTextField::Memory,
        SettingsTextField::Capability,
    ];

    /// Key of the field's text box.
    pub const fn key(self) -> &'static str {
        match self {
            Self::OpenFilesWith => "settings/open-files-with",
            Self::FontSize => "settings/font-size",
            Self::Font(slot) => slot.key(),
            Self::Endpoint(kind) => kind.key(),
            Self::Memory => "settings/memory-text",
            Self::Capability => "settings/capability-text",
        }
    }

    /// The field whose text box is keyed `key`.
    pub fn from_key(key: &str) -> Option<SettingsTextField> {
        Self::ALL.into_iter().find(|field| field.key() == key)
    }

    /// Return starts a new line instead of applying the field.
    pub const fn multiline(self) -> bool {
        matches!(self, Self::Memory | Self::Capability)
    }

    /// The value committed for this field, as the field shows it; `None` while it cannot be read.
    pub fn committed(self, ui: Option<&CodePuppySettings>, endpoints: Option<&EndpointOverridesV1>) -> Option<String> {
        match self {
            Self::OpenFilesWith => ui.map(|ui| ui.general.open_files_with.clone()),
            Self::FontSize => ui.map(|ui| ui.appearance.font_size.to_string()),
            Self::Font(slot) => ui.map(|ui| slot.value(ui).to_owned()),
            Self::Endpoint(kind) => endpoints.map(|endpoints| kind.get(endpoints).cloned().unwrap_or_default()),
            Self::Memory | Self::Capability => None,
        }
    }

    /// Whether a draft of `text` would commit exactly `committed`, so nothing is left to apply.
    pub fn settled(self, text: &str, committed: &str) -> bool {
        match self {
            Self::Endpoint(_) => text.trim() == committed,
            Self::FontSize => typed_font_size(text).is_some_and(|size| size.to_string() == committed),
            _ => text == committed,
        }
    }

    /// The action applying `text` to this single-line field; `None` for a multiline text.
    pub fn apply(self, text: String) -> Option<FeatureAction> {
        (!self.multiline()).then(|| FeatureAction::ApplyText(vec![(self, text)]))
    }
}

/// The font size `text` names, when it is one the desktop takes.
fn typed_font_size(text: &str) -> Option<u32> {
    text.trim().parse().ok().filter(|size| FONT_SIZES.contains(size))
}

/// Whether the memory projection shown matches what conversations receive.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MemoryProjectionStatus {
    Synced,
    /// An edit is being written.
    Pending,
    /// The memory changed elsewhere since it was shown; saving would overwrite that change.
    Conflict,
    /// The last edit was not written, for this reason. The text is still the window's.
    NotSaved(Message),
    /// It cannot be read, for this reason.
    Unavailable(Message),
}

/// An agent-proposed memory waiting for the user (never part of the editable text).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryCandidateView {
    /// The entry's identity in the memory file.
    pub id: String,
    pub text: String,
}

/// The memory projection as the memory domain publishes it, with the window's draft of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryProjectionView {
    pub status: MemoryProjectionStatus,
    /// The text shown and edited (the window's draft once the user types).
    pub text: String,
    /// Candidates the user may confirm or dismiss, in stored order.
    pub candidates: Vec<MemoryCandidateView>,
}

impl MemoryProjectionView {
    pub(crate) const fn message(&self) -> Message {
        match self.status {
            MemoryProjectionStatus::Synced => Message::SettingsMemorySynced,
            MemoryProjectionStatus::Pending => Message::SettingsMemoryPending,
            MemoryProjectionStatus::Conflict => Message::SettingsMemoryConflict,
            MemoryProjectionStatus::NotSaved(reason) | MemoryProjectionStatus::Unavailable(reason) => reason,
        }
    }

    pub(crate) const fn can_save(&self) -> bool {
        matches!(self.status, MemoryProjectionStatus::Synced | MemoryProjectionStatus::NotSaved(_))
    }
}

/// How the capability document stands between the disk and this window.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CapabilityDocumentStatus {
    /// The window shows what is stored.
    Stored,
    /// The window's text differs from what is stored.
    Edited,
    /// The window's text is being written.
    Saving,
    /// The document cannot be read as text.
    Unavailable,
}

/// The user capability document with the window's edit of it.
#[derive(Clone, PartialEq, Eq)]
pub struct CapabilityDocumentView {
    pub status: CapabilityDocumentStatus,
    /// The text shown and edited (the window's own once the user types).
    pub text: String,
    /// Why what is stored has no effect or cannot be shown.
    pub problem: Option<CapabilityProblemView>,
}

/// What is wrong with the stored capability document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CapabilityProblemView {
    pub reason: Message,
    /// The file it is in, to be opened wherever the user mends it.
    pub file: String,
}

impl std::fmt::Debug for CapabilityDocumentView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // A server entry may hold a credential the user typed: only the size is shown.
        f.debug_struct("CapabilityDocumentView")
            .field("status", &self.status)
            .field("bytes", &self.text.len())
            .finish_non_exhaustive()
    }
}

/// One call the user allowed for good: an engine permission action and what it is allowed for.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct SavedRuleView {
    pub action: String,
    pub resource: String,
}

impl SavedRuleView {
    /// The rule in the user's words where it has some: a folder or a command as it is, anything else with
    /// the action it allows (`capabilityContent` of `settings-tools.tsx`).
    pub(crate) fn label(&self) -> String {
        let resource = self.resource.as_str();
        match self.action.as_str() {
            FOLDER_RULE => resource.strip_suffix("/*").or_else(|| resource.strip_suffix("\\*")),
            "shell" | "bash" => resource.strip_suffix(" *"),
            action if resource == "*" => Some(action),
            action => return format!("{action} · {resource}"),
        }
        .unwrap_or(resource)
        .to_owned()
    }
}

/// Everything the full page shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewProps {
    pub section: SettingsSectionTab,
    pub health: DocumentHealth,
    /// The committed preferences; `None` while no valid UI authority is readable.
    pub settings: Option<CodePuppySettings>,
    /// The manual endpoints; `None` while the document cannot be read.
    pub endpoints: Option<EndpointOverridesV1>,
    pub memory: MemoryProjectionView,
    /// The capability document; `None` until it was read, or where no editor of it is connected.
    pub capability: Option<CapabilityDocumentView>,
    /// What the user allowed for good where the window works, for the account that is signed in.
    pub saved_rules: Vec<SavedRuleView>,
    /// Whether this system confines what the assistant runs.
    pub os_sandbox: bool,
    /// Whether what opens the stored credentials is in the keychain of the system, where a clear leaves it.
    pub keychain: bool,
    /// A clear of stored data runs; no other can start.
    pub clearing: bool,
    pub last_error: Option<Message>,
    /// The scheme picked in this window while the document could not be read. It holds here only.
    pub unsaved_scheme: Option<ThemeChoice>,
    /// Sound ids the page offers; a committed sound outside the list is shown too.
    pub sound_options: Vec<String>,
    /// The shortcut list of the platform the window runs on, built from `settings.keybinds`.
    pub shortcuts: ShortcutReport,
    /// What the window typed into single-line fields and has not applied yet.
    pub text_drafts: BTreeMap<SettingsTextField, String>,
    /// The input method's open composition and the field it is in; shown after the field's
    /// text and not part of it.
    pub composing: Option<(SettingsTextField, String)>,
}

impl ViewProps {
    /// The text a single-line field shows: the window's draft, else the committed value.
    pub fn field_text(&self, field: SettingsTextField) -> Option<String> {
        match field {
            SettingsTextField::Memory => return Some(self.memory.text.clone()),
            SettingsTextField::Capability => return self.capability.as_ref().map(|document| document.text.clone()),
            _ => {}
        }
        self.text_drafts
            .get(&field)
            .cloned()
            .or_else(|| field.committed(self.settings.as_ref(), self.endpoints.as_ref()))
    }

    /// Drafts of `fields` that differ from what is committed, in field order.
    pub(crate) fn pending(
        &self,
        fields: impl IntoIterator<Item = SettingsTextField>,
    ) -> Vec<(SettingsTextField, String)> {
        fields
            .into_iter()
            .filter_map(|field| {
                let draft = self.text_drafts.get(&field)?;
                let committed = field.committed(self.settings.as_ref(), self.endpoints.as_ref())?;
                (!field.settled(draft, &committed)).then(|| (field, draft.clone()))
            })
            .collect()
    }

    /// Whether `field` takes typing now.
    pub fn editable(&self, field: SettingsTextField) -> bool {
        match field {
            SettingsTextField::Memory => !matches!(self.memory.status, MemoryProjectionStatus::Unavailable(_)),
            // What is being written is what the window shows until the write lands.
            SettingsTextField::Capability => self.capability.as_ref().is_some_and(|document| {
                matches!(document.status, CapabilityDocumentStatus::Stored | CapabilityDocumentStatus::Edited)
            }),
            SettingsTextField::Endpoint(_) => self.endpoints.is_some(),
            SettingsTextField::OpenFilesWith | SettingsTextField::FontSize | SettingsTextField::Font(_) => {
                self.settings.is_some()
            }
        }
    }

    /// The font size `by` away from the one shown; `None` past either end of the range. A typed
    /// text that names no size is stepped over from the committed one.
    pub(crate) fn stepped_font_size(&self, by: i32) -> Option<u32> {
        let committed = self.settings.as_ref()?.appearance.font_size;
        let typed = self.text_drafts.get(&SettingsTextField::FontSize).and_then(|text| typed_font_size(text));
        typed.unwrap_or(committed).checked_add_signed(by).filter(|size| FONT_SIZES.contains(size))
    }
}

/// What a press on the full page asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FeatureAction {
    SelectSection(SettingsSectionTab),
    SetGeneral(GeneralToggle, bool),
    SetFollowup(PromptDelivery),
    /// Editor bundle id; empty means the system default.
    SetOpenFilesWith(String),
    SetFontSize(u32),
    /// Font family; empty means the default.
    SetFont(FontSlot, String),
    /// Every font family back to the default.
    ResetFonts,
    /// Light or dark for every window that is not switched for now.
    SetTheme(ThemeChoice),
    /// Drops the overrides of every listed command; overrides of other surfaces are kept.
    ResetKeybinds,
    SetMemoryInject(bool),
    SetMemoryMaxItems(u32),
    /// Write the shown memory text.
    SaveMemory(String),
    /// Throw away the draft and show the memory as it is now.
    ReloadMemory,
    /// The user confirms the candidate with this identity: it enters conversations from now on.
    ConfirmMemoryCandidate(String),
    /// The user dismisses the candidate with this identity: it is deleted (ADR-025#workspace).
    DismissMemoryCandidate(String),
    /// The window's typed text of these single-line fields, applied together.
    ApplyText(Vec<(SettingsTextField, String)>),
    /// `provider/model`, or empty for automatic.
    SetNewChatModel(String),
    SetNotification(AlertKind, bool),
    SetSoundEnabled(AlertKind, bool),
    SetSound(AlertKind, String),
    /// `None` returns the endpoint to its default.
    SetEndpoint(EndpointKind, Option<String>),
    ResetEndpoints,
    /// Store this text as the capability document.
    SaveCapability(String),
    /// Take back a call the user allowed for good: it is asked about again from now on.
    RevokeRule(SavedRuleView),
    /// Sign out and forget every stored credential.
    ClearCredentials,
    /// Remove everything the desktop stored on this computer.
    ClearData,
    /// Explicit repair: back up the unusable document, then rebuild it.
    Repair,
}

impl FeatureAction {
    /// Applies what is typed into `fields`, if anything is.
    pub(crate) fn applying(fields: Vec<(SettingsTextField, String)>) -> Option<FeatureAction> {
        (!fields.is_empty()).then_some(FeatureAction::ApplyText(fields))
    }

    /// Applies this action to the `ui` candidate, touching only the field it names. Returns false
    /// (and leaves `ui` untouched) when the action does not edit the `ui` section or its value is
    /// out of range.
    pub fn edit_ui(&self, ui: &mut CodePuppySettings) -> bool {
        match self {
            Self::SetGeneral(toggle, on) => *toggle.slot(&mut ui.general) = *on,
            Self::SetFollowup(delivery) => ui.general.followup = *delivery,
            Self::SetOpenFilesWith(bundle) => ui.general.open_files_with.clone_from(bundle),
            Self::SetTheme(scheme) => ui.appearance.color_scheme = *scheme,
            Self::SetFontSize(size) => ui.appearance.font_size = *size,
            Self::SetFont(slot, family) => slot.slot(ui).clone_from(family),
            Self::ResetFonts => FontSlot::ALL.into_iter().for_each(|slot| slot.slot(ui).clear()),
            Self::ResetKeybinds => ui.keybinds.retain(|id, _| Command::from_id_str(id).is_none()),
            Self::SetMemoryInject(on) => ui.memory.inject = *on,
            Self::SetMemoryMaxItems(limit) if MEMORY_MAX_ITEMS.contains(limit) => ui.memory.max_items = *limit,
            Self::ApplyText(fields) => {
                let mut next = ui.clone();
                for (field, text) in fields {
                    match field {
                        SettingsTextField::OpenFilesWith => next.general.open_files_with.clone_from(text),
                        SettingsTextField::FontSize => match typed_font_size(text) {
                            Some(size) => next.appearance.font_size = size,
                            None => return false,
                        },
                        SettingsTextField::Font(slot) => slot.slot(&mut next).clone_from(text),
                        SettingsTextField::Endpoint(_) | SettingsTextField::Memory | SettingsTextField::Capability => {
                            return false;
                        }
                    }
                }
                if fields.is_empty() {
                    return false;
                }
                *ui = next;
            }
            Self::SetNewChatModel(reference) => ui.models.new_chat.clone_from(reference),
            Self::SetNotification(kind, on) => match kind {
                AlertKind::Agent => ui.notifications.agent = *on,
                AlertKind::Permissions => ui.notifications.permissions = *on,
                AlertKind::Errors => ui.notifications.errors = *on,
            },
            Self::SetSoundEnabled(kind, on) => match kind {
                AlertKind::Agent => ui.sounds.agent_enabled = *on,
                AlertKind::Permissions => ui.sounds.permissions_enabled = *on,
                AlertKind::Errors => ui.sounds.errors_enabled = *on,
            },
            Self::SetSound(kind, sound) => match kind {
                AlertKind::Agent => ui.sounds.agent.clone_from(sound),
                AlertKind::Permissions => ui.sounds.permissions.clone_from(sound),
                AlertKind::Errors => ui.sounds.errors.clone_from(sound),
            },
            Self::SelectSection(_)
            | Self::SetMemoryMaxItems(_)
            | Self::SaveMemory(_)
            | Self::ReloadMemory
            | Self::ConfirmMemoryCandidate(_)
            | Self::DismissMemoryCandidate(_)
            | Self::SetEndpoint(..)
            | Self::ResetEndpoints
            | Self::SaveCapability(_)
            | Self::RevokeRule(_)
            | Self::ClearCredentials
            | Self::ClearData
            | Self::Repair => return false,
        }
        true
    }

    /// Applies this action to the manual endpoints, touching only the endpoint it names. Returns
    /// false when the action does not edit endpoints. A blank override means the default.
    pub fn edit_endpoints(&self, endpoints: &mut EndpointOverridesV1) -> bool {
        match self {
            Self::SetEndpoint(kind, url) => {
                *kind.slot(endpoints) = url.as_deref().map(str::trim).filter(|url| !url.is_empty()).map(str::to_owned);
            }
            Self::ResetEndpoints => EndpointKind::ALL.into_iter().for_each(|kind| *kind.slot(endpoints) = None),
            Self::ApplyText(fields) => {
                let kinds: Option<Vec<(EndpointKind, &String)>> = fields
                    .iter()
                    .map(|(field, text)| match field {
                        SettingsTextField::Endpoint(kind) => Some((*kind, text)),
                        _ => None,
                    })
                    .collect();
                let Some(kinds) = kinds.filter(|kinds| !kinds.is_empty()) else { return false };
                for (kind, url) in kinds {
                    *kind.slot(endpoints) = Some(url.trim()).filter(|url| !url.is_empty()).map(str::to_owned);
                }
            }
            _ => return false,
        }
        true
    }
}

/// The field's text box: a text input showing the window's draft (or the committed value), or,
/// while the input method composes in it, a text box showing the composition after the text.
pub(crate) fn text_field(props: &ViewProps, field: SettingsTextField, label: Message, placeholder: Message) -> Node {
    let value = props.field_text(field).unwrap_or_default();
    match &props.composing {
        Some((composing, preedit)) if *composing == field => {
            Node::Textbox { key: field.key(), message: label.key(), value, preedit: Some(preedit.clone()) }
        }
        _ => Node::TextInput {
            key: field.key(),
            label_message: label.key(),
            value,
            placeholder_message: placeholder.key(),
            editable: props.editable(field),
        },
    }
}

/// Repair rebuilds an unusable document; it is offered only then.
pub(crate) const fn repairable(health: DocumentHealth) -> bool {
    matches!(health, DocumentHealth::UiInvalid | DocumentHealth::Corrupt)
}

/// Why the document cannot be used, with the way out.
fn health_notice(health: DocumentHealth) -> Option<Node> {
    let words = match health {
        DocumentHealth::Loading | DocumentHealth::Healthy => return None,
        DocumentHealth::UiInvalid => Message::SettingsHealthUiInvalid,
        DocumentHealth::Corrupt => Message::SettingsHealthCorrupt,
    };
    let repair = Button::new("settings/repair", Message::SettingsRepair).sm().press(Command::SettingsRepair);
    Some(Banner::new("settings/health", Tone::Warning, words).actions(nodes![repair]).into())
}

/// The page of one section: its title with the buttons that are about all of it, and its cards.
pub fn view(props: &ViewProps) -> Node {
    let section = props.section;
    let mut parts: Vec<Node> = health_notice(props.health).into_iter().collect();
    parts.extend(props.last_error.map(|why| InlineNotice::new("settings/error", Tone::Danger, why).into()));
    let cards = section.cards(props);
    if cards.is_empty() && props.health == DocumentHealth::Loading {
        parts.push(Skeleton::new("settings/reading").into());
    }
    parts.extend(cards);
    PageScaffold::new(section.section_key(), section.message())
        .centered()
        .actions(section.head(props))
        .children(nodes![Stack::column("settings/cards").gap(24).children(parts)])
        .into()
}

/// What a rendered control of the page asks for, or `None` when the intent is not this page's or the control
/// cannot be used now.
pub fn intent_action(props: &ViewProps, intent: UiIntent) -> Option<FeatureAction> {
    let mut sections = SettingsSectionTab::ALL.into_iter();
    match intent {
        UiIntent::Command(id) if Command::from_id_str(id) == Some(Command::SettingsRepair) => {
            repairable(props.health).then_some(FeatureAction::Repair)
        }
        UiIntent::Command(id) => sections.find_map(|section| section.command(props, id)),
        UiIntent::Choose { listbox: TABS_KEY, index } => {
            SettingsSectionTab::ALL.get(index).copied().map(FeatureAction::SelectSection)
        }
        UiIntent::Choose { listbox, index } => sections.find_map(|section| section.choose(props, listbox, index)),
        UiIntent::Placed { .. } | UiIntent::Terminal { .. } | UiIntent::Diff { .. } => None,
    }
}

#[cfg(test)]
mod tests;
