//! Binding of the rows of 运行环境: what is known of the parts of this computer, in the words of the user, and what
//! a window says once one of them was fetched.

use codepuppy_contracts::system::SystemFailure;
use codepuppy_platform::system::command_line::CommandLineState;
use codepuppy_settings::runtimes::{RuntimeFailure, RuntimeId, RuntimeState, RuntimeStatus};
use codepuppy_ui::components::{Toast, ToastLook};
use codepuppy_ui::{I18nCatalog, Message};
use feature_settings::{ComponentAction, ComponentId, ComponentState, ComponentView};

use super::status::TOAST_KEY;
use crate::application::system::command_line::CommandLineEntry;

/// The part that is fetched as `id`; `None` for the command, which is only put in its place.
pub const fn fetched(id: ComponentId) -> Option<RuntimeId> {
    match id {
        ComponentId::Documents => Some(RuntimeId::Documents),
        ComponentId::Speech => Some(RuntimeId::Speech),
        ComponentId::CommandLine => None,
    }
}

pub(crate) const fn component_id(id: RuntimeId) -> ComponentId {
    match id {
        RuntimeId::Documents => ComponentId::Documents,
        RuntimeId::Speech => ComponentId::Speech,
    }
}

fn why_not(failure: RuntimeFailure, say: &I18nCatalog) -> String {
    let message = match failure {
        RuntimeFailure::Unreachable => Message::SettingsRuntimeUnreachable,
        RuntimeFailure::TimedOut => Message::SettingsRuntimeTimedOut,
        RuntimeFailure::Refused(answer) => {
            return say.filled(Message::SettingsRuntimeRefused, &answer.to_string());
        }
        RuntimeFailure::OtherContent => Message::SettingsRuntimeOtherContent,
        RuntimeFailure::Disk => Message::WorkspaceDiskFailed,
        RuntimeFailure::NotDeclared => Message::SettingsRuntimeNotDeclared,
    };
    say.text(message).to_owned()
}

/// One of the parts that are fetched; `is_asked`: in this window.
pub fn fetched_view(status: &RuntimeStatus, is_asked: bool, say: &I18nCatalog) -> ComponentView {
    let id = component_id(status.id);
    let (mut version, mut detail) = (status.version.clone(), None);
    let (state, action) = match &status.state {
        RuntimeState::Unsupported => {
            let is_documents = status.id == RuntimeId::Documents;
            detail = is_documents.then(|| say.text(Message::SettingsDocumentsNotHere).to_owned());
            (ComponentState::Unsupported, None)
        }
        RuntimeState::Missing => (ComponentState::Missing, Some(ComponentAction::Install)),
        RuntimeState::Outdated(there) => {
            detail = Some(say.filled(Message::SettingsRuntimeNewer, &version));
            version.clone_from(there);
            (ComponentState::Missing, Some(ComponentAction::Update))
        }
        // The button that was pressed stays where it is while it is fetched.
        RuntimeState::Fetching(received) => {
            let state = ComponentState::Fetching { received: *received, total: status.bytes };
            (state, is_asked.then_some(ComponentAction::Install))
        }
        RuntimeState::Failed(failure) => {
            detail = Some(why_not(*failure, say));
            (ComponentState::Failed, Some(ComponentAction::Retry))
        }
        RuntimeState::Ready => (ComponentState::Ready, None),
    };
    let is_busy = is_asked && matches!(state, ComponentState::Fetching { .. });
    ComponentView { id, state, detail, version, bytes: status.bytes, action, is_busy }
}

/// The command in a terminal; `None` before anybody looked. A system that has none has no `entry`.
pub fn command_line_view(entry: Option<&CommandLineEntry>, say: &I18nCatalog) -> Option<ComponentView> {
    let text = |message| Some(say.text(message).to_owned());
    let taken = |file: &str| Some(say.filled(Message::SettingsCommandLineTaken, file));
    let (state, detail, action) = match entry {
        None => (ComponentState::Unsupported, text(Message::SettingsCommandLineOnlyMac), None),
        Some(CommandLineEntry::Unread) => return None,
        Some(CommandLineEntry::Installing) => (ComponentState::Missing, None, Some(ComponentAction::Install)),
        Some(CommandLineEntry::NotInstalled(why)) => {
            let why = match why {
                SystemFailure::NotPermitted => Message::SettingsCommandLineNotPermitted,
                SystemFailure::Device => Message::WorkspaceDiskFailed,
                _ => Message::SettingsCommandLineNotWritten,
            };
            (ComponentState::Failed, text(why), Some(ComponentAction::Retry))
        }
        Some(CommandLineEntry::Found(Err(SystemFailure::Unsupported))) => {
            (ComponentState::Unsupported, text(Message::SettingsCommandLineNotHere), None)
        }
        // There is something nobody may read: it is not ours.
        Some(CommandLineEntry::Found(Err(_))) => (ComponentState::Failed, taken("~/.local/bin/codepuppy"), None),
        Some(CommandLineEntry::Found(Ok(found))) => match found {
            CommandLineState::Ready { file, on_path } => {
                let words = |is_on| {
                    if is_on { Message::SettingsCommandLineOpens } else { Message::SettingsCommandLineNotOnPath }
                };
                let detail = on_path.map(|is_on| say.filled(words(is_on), &file.display().to_string()));
                (ComponentState::Ready, detail, None)
            }
            CommandLineState::Missing => (ComponentState::Missing, None, Some(ComponentAction::Install)),
            CommandLineState::Broken => {
                let detail = text(Message::SettingsCommandLineBroken);
                (ComponentState::Missing, detail, Some(ComponentAction::Retry))
            }
            CommandLineState::Taken(file) => (ComponentState::Failed, taken(&file.display().to_string()), None),
        },
    };
    let is_busy = entry == Some(&CommandLineEntry::Installing);
    let (id, version) = (ComponentId::CommandLine, String::new());
    Some(ComponentView { id, state, detail, version, bytes: 0, action, is_busy })
}

/// What the window that asked for the part `view` says once that ended: it is there, it was given up, or why it is not.
pub fn ended(view: &ComponentView, say: &I18nCatalog) -> Toast {
    let (look, words) = match view.state {
        ComponentState::Ready => (ToastLook::Success, Message::SettingsRuntimeIsReady),
        ComponentState::Failed => (ToastLook::Error, Message::SettingsRuntimeNotInstalled),
        _ => (ToastLook::Info, Message::SettingsRuntimeStopped),
    };
    let toast = Toast::new(TOAST_KEY, look, say.filled(words, say.text(view.id.name())));
    match (&view.detail, view.state) {
        (Some(why), ComponentState::Failed) => toast.detail(why.clone()),
        _ => toast,
    }
}
