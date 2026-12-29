//! 诊断与恢复: the logs as one file, the engine anew, and what does not work.

use codepuppy_ui::components::{Button, SettingGroup, SettingRow, Status, StatusMark};
use codepuppy_ui::{ChoiceLabel, IconName, Message, Node, UiIntent, nodes};

use crate::full::{FeatureAction, ViewProps};

const EXPORT: &str = "settings.logs.export";
const RESTART: &str = "settings.engine.restart";
/// The list a button names its problem in.
const SOLVE: &str = "settings/problems-solve";

/// Where something is that a button of the page began.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StartedView {
    pub is_running: bool,
    /// How it ended, until the settings are left.
    pub outcome: Option<ChoiceLabel>,
}

/// Something that does not work, and what the user can do about it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProblemView {
    /// Names it as long as it is there.
    pub key: String,
    pub title: String,
    pub detail: Option<ChoiceLabel>,
    /// The word on its button.
    pub action: Message,
}

pub(super) fn contents() -> Vec<Message> {
    vec![Message::SettingsLogsExport, Message::SettingsEngineRestart, Message::ProblemsTitle]
}

fn diagnosis(props: &ViewProps) -> SettingGroup {
    let row = |button: Button, title: Message, started: &StartedView| {
        SettingRow::new(format!("{}:row", button.key), title)
            .description(started.outcome.clone())
            .control(nodes![button.sm().busy(started.is_running)])
    };
    let export = Button::new("settings/logs-export", Message::SettingsLogsExportNow).icon(IconName::Download);
    let restart = Button::new("settings/engine-restart", Message::SettingsEngineRestartNow).icon(IconName::Refresh);
    SettingGroup::new("settings/diagnosis", Message::SettingsGroupDiagnostics).children(nodes![
        row(export.press(EXPORT), Message::SettingsLogsExport, &props.export),
        row(restart.press(RESTART), Message::SettingsEngineRestart, &props.restart),
    ])
}

fn unresolved(props: &ViewProps) -> SettingGroup {
    let problem = |(index, problem): (usize, &ProblemView)| {
        let key = format!("settings/problem/{}", problem.key);
        let solve = Button::new(key.clone(), problem.action).sm().press(UiIntent::Choose { listbox: SOLVE, index });
        let row = SettingRow::new(format!("{key}:row"), problem.title.clone());
        row.description(problem.detail.clone()).control(nodes![solve]).into()
    };
    let mut rows: Vec<Node> = props.problems.iter().enumerate().map(problem).collect();
    if rows.is_empty() {
        let well = StatusMark::new("settings/all-well", Status::Success).label(Message::ProblemsAllWell);
        rows.push(SettingRow::new("settings/no-problems", Message::ProblemsNone).control(nodes![well]).into());
    }
    SettingGroup::new("settings/problems", Message::ProblemsTitle).children(rows)
}

pub(super) fn cards(props: &ViewProps) -> Vec<Node> {
    nodes![diagnosis(props), unresolved(props)]
}

pub(super) fn choose(props: &ViewProps, listbox: &str, index: usize) -> Option<FeatureAction> {
    let problem = props.problems.get(index).filter(|_| listbox == SOLVE)?;
    Some(FeatureAction::SolveProblem(problem.key.clone()))
}

pub(super) fn command(props: &ViewProps, id: &str) -> Option<FeatureAction> {
    match id {
        EXPORT => (!props.export.is_running).then_some(FeatureAction::ExportLogs),
        RESTART => (!props.restart.is_running).then_some(FeatureAction::RestartEngine),
        _ => None,
    }
}
