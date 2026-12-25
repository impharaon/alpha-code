//! The question about the extensions a project brings along, above the page of a window.

use codepuppy_extensions::project_extensions::AgentControl;
use codepuppy_storage::packages_db::TrustDecision;
use codepuppy_ui::components::{ConsentDialog, ConsentItem};
use codepuppy_ui::{I18nCatalog, IconName, Message, Node, UiIntent};

use crate::application::ProjectQuestion;

/// Key of the question. Its buttons are `:allow` and `:deny` below it.
pub const PROJECT_TRUST: &str = "app/project-trust";

const ALLOW: &str = "app.project-trust.allow";
const TEXT_ONLY: &str = "app.project-trust.text-only";

/// What `intent` answers.
pub fn press(intent: UiIntent) -> Option<TrustDecision> {
    match intent {
        UiIntent::Command(command) if command == ALLOW => Some(TrustDecision::Trusted),
        UiIntent::Command(command) if command == TEXT_ONLY => Some(TrustDecision::Denied),
        _ => None,
    }
}

const fn word(control: AgentControl) -> Message {
    match control {
        AgentControl::Permissions => Message::ProjectTrustPermissions,
        AgentControl::Model => Message::ProjectTrustModel,
        AgentControl::Mode => Message::ProjectTrustMode,
        AgentControl::Steps => Message::ProjectTrustSteps,
        AgentControl::Disabled => Message::ProjectTrustDisabled,
    }
}

/// Draws `asked`: a line for each kind of what the project brings along, with everything of it by name.
pub fn view(asked: &ProjectQuestion, catalog: &I18nCatalog) -> Node {
    let listed = |names: Vec<String>| names.join(catalog.text(Message::CommonListSeparator));
    let agents = asked.brings.agents.iter().map(|(name, controls)| {
        let controls = controls.iter().map(|control| catalog.text(word(*control)).to_owned());
        format!("{name}({})", listed(controls.collect()))
    });
    let lines = [
        (Message::ProjectTrustConnectors, IconName::Plug, asked.brings.connectors.clone()),
        (Message::ProjectTrustPlugins, IconName::SquareTerminal, asked.brings.plugins.clone()),
        (Message::ProjectTrustAgents, IconName::Bot, agents.collect()),
        (Message::ProjectTrustPackages, IconName::Package, asked.brings.packages.clone()),
    ];
    let lines = lines.into_iter().filter(|(_, _, names)| !names.is_empty());
    let items = lines.map(|(kind, icon, names)| ConsentItem::new(catalog.filled(kind, &listed(names))).icon(icon));
    ConsentDialog::new(PROJECT_TRUST, Message::ProjectTrustTitle, items.collect())
        .description(Message::ProjectTrustDetail)
        .allow_label(Message::ProjectTrustAllow)
        .allow(ALLOW)
        .deny_label(Message::ProjectTrustTextOnly)
        .deny(TEXT_ONLY)
        .busy(asked.is_busy)
        .error(asked.has_failed.then_some(Message::ProjectTrustUnsaved))
        .into()
}
