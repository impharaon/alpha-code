//! The questions about the extensions a project brings along, above the page of a window.

use codepuppy_extensions::project_extensions::{AgentControl, Asks, ProjectExtensions, path_of};
use codepuppy_extensions::project_plugin::ProjectPlugin;
use codepuppy_ui::components::{ConsentDialog, ConsentItem};
use codepuppy_ui::{I18nCatalog, IconName, Message, Node, UiIntent};

use crate::application::{ProjectAnswer, ProjectQuestion};

/// Key of the question about the project. Its buttons are `:allow` and `:deny` below it.
pub const PROJECT_TRUST: &str = "app/project-trust";
/// Key of the question about the code of its plugins, with the same two buttons.
pub const PROJECT_PLUGINS: &str = "app/project-plugins";

const ALLOW: &str = "app.project-trust.allow";
const TEXT_ONLY: &str = "app.project-trust.text-only";
const RUN: &str = "app.project-plugins.run";
const NOT_NOW: &str = "app.project-plugins.not-now";

/// What `intent` answers.
pub fn press(intent: UiIntent) -> Option<ProjectAnswer> {
    let UiIntent::Command(command) = intent else { return None };
    match command {
        ALLOW => Some(ProjectAnswer::Load(true)),
        TEXT_ONLY => Some(ProjectAnswer::Load(false)),
        RUN => Some(ProjectAnswer::Run(true)),
        NOT_NOW => Some(ProjectAnswer::Run(false)),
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

/// Draws `asked`.
pub fn view(asked: &ProjectQuestion, catalog: &I18nCatalog) -> Node {
    let dialog = match &asked.asks {
        Asks::ToLoad(brings) => to_load(brings, catalog),
        Asks::ToRun(plugins) => to_run(plugins, catalog),
    };
    dialog.busy(asked.is_busy).error(asked.has_failed.then_some(Message::ProjectTrustUnsaved)).into()
}

/// A line for each kind of what the project brings along, with everything of it by name.
fn to_load(brings: &ProjectExtensions, catalog: &I18nCatalog) -> ConsentDialog {
    let listed = |names: Vec<String>| names.join(catalog.text(Message::CommonListSeparator));
    let agents = brings.agents.iter().map(|(name, controls)| {
        let controls = controls.iter().map(|control| catalog.text(word(*control)).to_owned());
        format!("{name}({})", listed(controls.collect()))
    });
    let lines = [
        (Message::ProjectTrustConnectors, IconName::Plug, brings.connectors.clone()),
        (Message::ProjectTrustPlugins, IconName::SquareTerminal, brings.plugins.iter().map(path_of).collect()),
        (Message::ProjectTrustAgents, IconName::Bot, agents.collect()),
        (Message::ProjectTrustPackages, IconName::Package, brings.packages.clone()),
    ];
    let lines = lines.into_iter().filter(|(_, _, names)| !names.is_empty());
    let items = lines.map(|(kind, icon, names)| ConsentItem::new(catalog.filled(kind, &listed(names))).icon(icon));
    ConsentDialog::new(PROJECT_TRUST, Message::ProjectTrustTitle, items.collect())
        .description(Message::ProjectTrustDetail)
        .allow_label(Message::ProjectTrustAllow)
        .allow(ALLOW)
        .deny_label(Message::ProjectTrustTextOnly)
        .deny(TEXT_ONLY)
}

/// What a plugin may do, and which ones it is about.
fn to_run(plugins: &[ProjectPlugin], catalog: &I18nCatalog) -> ConsentDialog {
    let names: Vec<_> = plugins.iter().map(ProjectPlugin::file).collect();
    let title = catalog.filled(Message::ProjectPluginsTitle, &names.join(catalog.text(Message::CommonListSeparator)));
    let items = plugins.iter().map(|plugin| ConsentItem::new(path_of(plugin)).icon(IconName::SquareTerminal));
    ConsentDialog::new(PROJECT_PLUGINS, title, items.collect())
        .description(Message::CustomizationRunsCode)
        .allow_label(Message::ProjectPluginsRun)
        .allow(RUN)
        .deny_label(Message::ProjectPluginsNotNow)
        .deny(NOT_NOW)
}
