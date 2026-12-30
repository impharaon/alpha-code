//! 存储与记忆: how much the application keeps, and what it remembers for every chat.

use codepuppy_contracts::primitives::RevisionToken;
use codepuppy_ui::components::{
    Badge, Button, Dialog, EmptyState, Form, IconButton, InlineNotice, Item, NumberStepper, Segmented, Select,
    SettingGroup, SettingRow, TextArea, TextField,
};
use codepuppy_ui::{ChoiceLabel, I18nCatalog, IconName, Message, Node, Tone, nodes};

use super::storage;
use crate::full::{FeatureAction, SettingsTextField, ViewProps};

/// The memory projection's item limit the document accepts; the page offers every value in it.
pub const MEMORY_MAX_ITEMS: std::ops::RangeInclusive<u32> = 1..=40;

pub const MEMORY_INJECT_KEY: &str = "settings/memory-inject";
pub const MEMORY_LIMIT_KEY: &str = "settings/memory-max-items";
const INJECT: &str = "settings.memory.inject";
const OPEN_FOLDER: &str = "settings.memory.open-folder";
const REVIEW: &str = "settings.memory.review";
const ADD: &str = "settings.memory.add";
const CLOSE: &str = "settings.memory.close";
const SAVE: &str = "settings.memory.save";
/// Which memories are listed: all of them, then those of the project.
const FILTER_KEY: &str = "settings/memory-filter";
/// The buttons of the memories, by the place of each in the list.
const CONFIRM_KEY: &str = "settings/memory-confirm";
const EDIT_KEY: &str = "settings/memory-edit";
const DELETE_KEY: &str = "settings/memory-delete";
/// Where the memory in the dialog belongs.
const SCOPE_KEY: &str = "settings/memory-scope";

/// Which chats use a memory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MemoryScopeView {
    /// Those of the project of the window.
    Here,
    /// Those of another project, by its name.
    Project(String),
    Everywhere,
    Nowhere,
}

impl MemoryScopeView {
    fn label(&self) -> ChoiceLabel {
        match self {
            Self::Here => Message::SettingsMemoryHere.into(),
            Self::Project(name) => name.clone().into(),
            Self::Everywhere => Message::SettingsMemoryEverywhere.into(),
            Self::Nowhere => Message::SettingsMemoryNowhere.into(),
        }
    }
}

/// One memory in the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryRowView {
    /// The name of its file, which no other has.
    pub file: String,
    /// The version that is shown.
    pub revision: RevisionToken,
    pub title: String,
    pub scope: MemoryScopeView,
    /// The day it was changed last.
    pub day: String,
    /// Whether it is a proposal the user has not confirmed.
    pub waits: bool,
}

/// How many memories a window with a project has to choose from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemoryCounts {
    pub all: usize,
    pub of_project: usize,
}

/// The memories a window lists.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MemoryListView {
    pub rows: Vec<MemoryRowView>,
    /// The files nobody can read, and why.
    pub unread: Vec<(String, Message)>,
    /// How many wait for the user, in any project.
    pub waiting: usize,
    /// `None` in a window without a project, which lists all.
    pub counts: Option<MemoryCounts>,
    pub is_of_project: bool,
}

/// The memory in the dialog of a window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryDraftView {
    pub is_new: bool,
    pub title: String,
    pub body: String,
    pub scope: MemoryScopeView,
    /// Where it can belong.
    pub scopes: Vec<MemoryScopeView>,
    pub is_saving: bool,
}

impl MemoryDraftView {
    fn is_titled(&self) -> bool {
        !self.title.trim().is_empty()
    }

    fn dialog(&self, props: &ViewProps) -> Node {
        let composed = |field| match &props.composing {
            Some((composing, preedit)) if *composing == field => Some(preedit.clone()),
            _ => None,
        };
        let mut title =
            TextField::new(SettingsTextField::MemoryTitle.key(), Message::SettingsMemoryName, self.title.clone())
                .read_only(self.is_saving);
        title.preedit = composed(SettingsTextField::MemoryTitle);
        let mut body =
            TextArea::new(SettingsTextField::MemoryBody.key(), Message::SettingsMemoryBody, self.body.clone())
                .rows(6)
                .read_only(self.is_saving);
        body.preedit = composed(SettingsTextField::MemoryBody);
        let scopes = self.scopes.iter().map(|scope| Item::new(scope.label()));
        let chosen = self.scopes.iter().position(|scope| *scope == self.scope);
        let scope = Select::new(SCOPE_KEY, Message::SettingsMemoryCarriedInto, scopes, chosen);
        let save = Button::primary("settings/memory-save", Message::ShellSave)
            .busy(self.is_saving)
            .blocked((!self.is_titled()).then_some(Message::SettingsMemoryNameFirst))
            .press(SAVE);
        let title_of_all = if self.is_new { Message::SettingsMemoryNew } else { Message::SettingsMemoryChange };
        Dialog::new("settings/memory-dialog", title_of_all)
            .children(nodes![Form::new("settings/memory-form", nodes![title, body, scope])])
            .footer(nodes![save])
            .close(CLOSE)
            .into()
    }
}

/// The memories as one window shows them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MemoryView {
    /// The list, or why it cannot be read; `None` until it was.
    pub list: Option<Result<MemoryListView, Message>>,
    pub draft: Option<MemoryDraftView>,
}

impl MemoryView {
    fn listed(&self) -> Option<&MemoryListView> {
        self.list.as_ref()?.as_ref().ok()
    }
}

pub(super) fn saving_rows() -> impl Iterator<Item = &'static str> {
    [MEMORY_INJECT_KEY, MEMORY_LIMIT_KEY].into_iter()
}

pub(super) fn contents() -> Vec<Message> {
    let memory = [Message::SettingsMemoryInject, Message::SettingsMemoryMaxItems, Message::SettingsMemoryItems];
    storage::contents().into_iter().chain(memory).collect()
}

/// The key of the button that confirms the first memory which waits.
pub fn first_waiting_memory(props: &ViewProps) -> Option<String> {
    let index = props.memory.listed()?.rows.iter().position(|row| row.waits)?;
    Some(format!("{CONFIRM_KEY}:{index}"))
}

/// Whether and how much of it goes along, and the folder all of it is in.
fn use_of_it(props: &ViewProps) -> SettingGroup {
    let rows = props.settings.as_ref().map(|ui| {
        let words = Message::SettingsMemoryMaxItems;
        let bounds = i32::try_from(*MEMORY_MAX_ITEMS.start()).unwrap_or_default()
            ..=i32::try_from(*MEMORY_MAX_ITEMS.end()).unwrap_or(i32::MAX);
        let most = i32::try_from(ui.memory.max_items).unwrap_or(i32::MAX);
        let most = NumberStepper::new(MEMORY_LIMIT_KEY, words, most, bounds).unit(Message::SettingsMemoryUnit);
        let inject = SettingRow::switch(MEMORY_INJECT_KEY, Message::SettingsMemoryInject, ui.memory.inject, INJECT);
        nodes![
            props.saving(MEMORY_INJECT_KEY, inject),
            props.saving(
                MEMORY_LIMIT_KEY,
                SettingRow::new("settings/memory-max-items:row", words).control(nodes![most]),
            ),
        ]
    });
    let folder = Button::ghost("settings/memory-folder", Message::SettingsMemoryOpenFolder)
        .sm()
        .icon(IconName::FolderOpen)
        .press(OPEN_FOLDER);
    SettingGroup::new("settings/memory-use", Message::SettingsMemoryTitle)
        .children(rows.unwrap_or_default())
        .actions(nodes![folder])
}

fn row(index: usize, memory: &MemoryRowView, say: &I18nCatalog) -> Node {
    let named = |message| ChoiceLabel::Text(say.filled(message, &memory.title));
    let button = |list: &'static str, icon, words| {
        IconButton::new(format!("{list}:{index}"), icon, named(words)).sm().press((list, index))
    };
    let confirm = memory.waits.then(|| {
        Button::new(format!("{CONFIRM_KEY}:{index}"), Message::SettingsMemoryConfirm).sm().press((CONFIRM_KEY, index))
    });
    let waits = memory.waits.then(|| {
        let key = format!("settings/memory-item:{index}:waits");
        Badge::new(key, Message::SettingsMemoryWaits).tone(Tone::Warning).into()
    });
    let scope = match memory.scope.label() {
        ChoiceLabel::Message(key) => say.text_or_key(key).to_owned(),
        ChoiceLabel::Text(name) => name,
    };
    let mut control: Vec<Node> = confirm.map(Node::from).into_iter().collect();
    control.extend(nodes![
        button(EDIT_KEY, IconName::Pencil, Message::SettingsMemoryEdit),
        button(DELETE_KEY, IconName::Trash, Message::SettingsMemoryDelete),
    ]);
    SettingRow::new(format!("settings/memory-item:{index}"), memory.title.clone())
        .description(format!("{} · {}", scope, memory.day))
        .badge(waits.into_iter().collect())
        .control(control)
        .into()
}

fn items(props: &ViewProps) -> SettingGroup {
    let listed = props.memory.listed();
    let which = listed.and_then(|list| Some((list.counts?, list.is_of_project))).map(|(counts, is_of_project)| {
        let items = [
            Item::new(Message::SettingsMemoryAll).count(counts.all),
            Item::new(Message::SettingsMemoryOfProject).count(counts.of_project),
        ];
        Segmented::new(FILTER_KEY, Message::SettingsMemoryWhich, items, usize::from(is_of_project)).sm().into()
    });
    let add = Button::new("settings/memory-add", Message::SettingsMemoryAdd).sm().icon(IconName::Plus).press(ADD);
    let actions = which.into_iter().chain([add.into()]).collect();
    let children = match &props.memory.list {
        None => Vec::new(),
        Some(Err(why)) => nodes![InlineNotice::new("settings/memory-unread", Tone::Danger, *why)],
        Some(Ok(list)) if list.rows.is_empty() && list.unread.is_empty() => nodes![
            EmptyState::new("settings/memory-empty", Message::SettingsMemoryEmpty)
                .icon(IconName::Notebook)
                .description(Message::SettingsMemoryEmptyHint)
        ],
        Some(Ok(list)) => {
            let say = I18nCatalog::new(props.language);
            let unread = list.unread.iter().enumerate().map(|(index, (file, why))| {
                let row = SettingRow::new(format!("settings/memory-file:{index}"), file.clone());
                row.description(*why).alert(true).into()
            });
            let rows = list.rows.iter().enumerate().map(|(index, memory)| row(index, memory, &say));
            unread.chain(rows).collect()
        }
    };
    SettingGroup::new("settings/memory", Message::SettingsMemoryItems).children(children).actions(actions)
}

pub(super) fn cards(props: &ViewProps) -> Vec<Node> {
    let waiting = props.memory.listed().map(|list| list.waiting).filter(|waiting| *waiting > 0).map(|waiting| {
        let words = I18nCatalog::new(props.language).filled(Message::SettingsMemoryWaiting, &waiting.to_string());
        let review = Button::new("settings/memory-review", Message::ProblemView).sm().press(REVIEW);
        InlineNotice::new("settings/memory-waiting", Tone::Info, words).actions(nodes![review]).into()
    });
    let mut cards: Vec<Node> = storage::card(props).into_iter().chain([use_of_it(props)]).map(Node::from).collect();
    cards.extend(waiting);
    cards.push(items(props).into());
    cards.extend(props.memory.draft.as_ref().map(|draft| draft.dialog(props)));
    cards
}

pub(super) fn command(props: &ViewProps, id: &str) -> Option<FeatureAction> {
    let draft = props.memory.draft.as_ref();
    match id {
        INJECT => Some(FeatureAction::SetMemoryInject(!props.settings.as_ref()?.memory.inject)),
        OPEN_FOLDER => Some(FeatureAction::OpenMemoryFolder),
        REVIEW => Some(FeatureAction::ReviewMemories),
        ADD => Some(FeatureAction::AddMemory),
        CLOSE => draft.map(|_| FeatureAction::CloseMemory),
        SAVE => draft.filter(|draft| draft.is_titled() && !draft.is_saving).map(|_| FeatureAction::SaveMemory),
        other => storage::command(props, other),
    }
}

pub(super) fn choose(props: &ViewProps, list: &str, index: usize) -> Option<FeatureAction> {
    let row = || props.memory.listed()?.rows.get(index);
    let shown = |row: &MemoryRowView| (row.file.clone(), row.revision.clone());
    match list {
        MEMORY_LIMIT_KEY => {
            props.settings.as_ref()?;
            MEMORY_MAX_ITEMS.into_iter().nth(index).map(FeatureAction::SetMemoryMaxItems)
        }
        FILTER_KEY => (index < 2).then_some(FeatureAction::ListMemories { of_project: index == 1 }),
        CONFIRM_KEY => {
            let (file, shown) = row().filter(|row| row.waits).map(shown)?;
            Some(FeatureAction::ConfirmMemory { file, shown })
        }
        EDIT_KEY => row().map(|row| FeatureAction::EditMemory(row.file.clone())),
        DELETE_KEY => row().map(shown).map(|(file, shown)| FeatureAction::DeleteMemory { file, shown }),
        SCOPE_KEY => props.memory.draft.as_ref()?.scopes.get(index).cloned().map(FeatureAction::GiveMemoryTo),
        _ => None,
    }
}
