//! 存储与记忆: how much the application keeps, and what it remembers for every chat.

use codepuppy_ui::components::{Button, NumberStepper, SettingGroup, SettingRow};
use codepuppy_ui::{ActionListButton, Message, Node, nodes};

use super::storage;
use crate::full::{FeatureAction, MemoryProjectionStatus, SettingsTextField, ViewProps, text_field};

/// The memory projection's item limit the document accepts; the page offers every value in it.
pub const MEMORY_MAX_ITEMS: std::ops::RangeInclusive<u32> = 1..=40;

pub const MEMORY_INJECT_KEY: &str = "settings/memory-inject";
pub const MEMORY_LIMIT_KEY: &str = "settings/memory-max-items";
const MEMORY_INJECT_COMMAND: &str = "settings.memory.inject";
const MEMORY_SAVE: &str = "settings.memory.save";
const MEMORY_RELOAD: &str = "settings.memory.reload";
const MEMORY_CANDIDATES_KEY: &str = "settings/memory-candidates";
/// The buttons of every memory candidate, in order: confirm, then dismiss.
const MEMORY_CANDIDATE_BUTTONS: [ActionListButton; 2] = [
    ActionListButton { part: "confirm", message: Message::SettingsMemoryCandidateConfirm.key() },
    ActionListButton { part: "dismiss", message: Message::SettingsMemoryCandidateDismiss.key() },
];

pub(super) fn saving_rows() -> impl Iterator<Item = &'static str> {
    [MEMORY_INJECT_KEY, MEMORY_LIMIT_KEY].into_iter()
}

pub(super) fn contents() -> Vec<Message> {
    let memory = [Message::SettingsMemoryInject, Message::SettingsMemoryMaxItems, Message::SettingsMemoryText];
    storage::contents().into_iter().chain(memory).collect()
}

/// The text of the memory with its state and its buttons. It has a source of its own and stays when the
/// settings cannot be read.
fn text_of_the_memory(props: &ViewProps) -> SettingGroup {
    let memory = &props.memory;
    let status = memory.message().key();
    let key = "settings/memory-status";
    let mut parts = vec![match memory.status {
        MemoryProjectionStatus::Synced | MemoryProjectionStatus::Pending => Node::Notice { key, message: status },
        MemoryProjectionStatus::Conflict
        | MemoryProjectionStatus::NotSaved(_)
        | MemoryProjectionStatus::Unavailable(_) => Node::Alert { key, message: status },
    }];
    parts.push(text_field(
        props,
        SettingsTextField::Memory,
        Message::SettingsMemoryText,
        Message::SettingsMemoryTextPlaceholder,
    ));
    if !memory.candidates.is_empty() {
        parts.push(Node::ActionList {
            key: MEMORY_CANDIDATES_KEY,
            label_message: Message::SettingsMemoryCandidates.key(),
            buttons: MEMORY_CANDIDATE_BUTTONS.to_vec(),
            entries: memory.candidates.iter().map(|candidate| candidate.text.clone()).collect(),
            enabled: memory.can_save(),
        });
    }
    let actions = nodes![
        Button::ghost("settings/memory-reload", Message::SettingsMemoryReload)
            .sm()
            .press(MEMORY_RELOAD)
            .enabled(memory.status != MemoryProjectionStatus::Pending),
        Button::new("settings/memory-save", Message::SettingsMemorySave)
            .sm()
            .press(MEMORY_SAVE)
            .enabled(memory.can_save()),
    ];
    SettingGroup::new("settings/memory", Message::SettingsMemoryText).padded().children(parts).actions(actions)
}

pub(super) fn cards(props: &ViewProps) -> Vec<Node> {
    let use_of_it = props.settings.as_ref().map(|ui| {
        let words = Message::SettingsMemoryMaxItems;
        let bounds = i32::try_from(*MEMORY_MAX_ITEMS.start()).unwrap_or_default()
            ..=i32::try_from(*MEMORY_MAX_ITEMS.end()).unwrap_or(i32::MAX);
        let most = i32::try_from(ui.memory.max_items).unwrap_or(i32::MAX);
        let inject = Message::SettingsMemoryInject;
        let rows = nodes![
            props.saving(
                MEMORY_INJECT_KEY,
                SettingRow::switch(MEMORY_INJECT_KEY, inject, ui.memory.inject, MEMORY_INJECT_COMMAND),
            ),
            props.saving(
                MEMORY_LIMIT_KEY,
                SettingRow::new("settings/memory-max-items:row", words).control(nodes![NumberStepper::new(
                    MEMORY_LIMIT_KEY,
                    words,
                    most,
                    bounds
                )]),
            ),
        ];
        SettingGroup::new("settings/memory-use", None::<Message>).children(rows)
    });
    storage::card(props).into_iter().chain(use_of_it).chain([text_of_the_memory(props)]).map(Node::from).collect()
}

pub(super) fn command(props: &ViewProps, id: &str) -> Option<FeatureAction> {
    let memory = &props.memory;
    match id {
        MEMORY_SAVE => memory.can_save().then(|| FeatureAction::SaveMemory(memory.text.clone())),
        MEMORY_RELOAD => (memory.status != MemoryProjectionStatus::Pending).then_some(FeatureAction::ReloadMemory),
        MEMORY_INJECT_COMMAND => Some(FeatureAction::SetMemoryInject(!props.settings.as_ref()?.memory.inject)),
        other => storage::command(props, other),
    }
}

/// What button `index` of the waiting memories asks for: confirm, then dismiss, for each of them.
fn candidate(props: &ViewProps, index: usize) -> Option<FeatureAction> {
    let width = MEMORY_CANDIDATE_BUTTONS.len();
    let candidate = props.memory.candidates.get(index / width).filter(|_| props.memory.can_save())?;
    Some(match index % width {
        0 => FeatureAction::ConfirmMemoryCandidate(candidate.id.clone()),
        _ => FeatureAction::DismissMemoryCandidate(candidate.id.clone()),
    })
}

pub(super) fn choose(props: &ViewProps, list: &str, index: usize) -> Option<FeatureAction> {
    match list {
        MEMORY_CANDIDATES_KEY => candidate(props, index),
        MEMORY_LIMIT_KEY => {
            props.settings.as_ref()?;
            MEMORY_MAX_ITEMS.into_iter().nth(index).map(FeatureAction::SetMemoryMaxItems)
        }
        _ => None,
    }
}
