//! What a call that looks for an extension or installs one says of it, for its card in the chat: the notes of the tools
//! of the customization centre (`submit` of `packages/ext/src/hub-tools.ts`), read as the released client reads them
//! (`hubInstallOf` of `session-timeline/timeline-model.ts`).

use codepuppy_contracts::entities::PackageId;
use codepuppy_contracts::session::{InstallCall, InstallStage};
use codepuppy_session::tool_display::ToolCallStatus;
use serde_json::Value;

use super::text;

/// The words of the engine for a call the user did not allow (`packages/core/src/session/runner/step.ts`).
const DECLINED: &str = "The user declined this tool call";
/// What the tool says first when nothing was installed. Its reason stands behind.
const NOT_INSTALLED: &str = "not installed: ";

/// What the call of `tool` says, which was asked for `input`, noted `metadata` and ended with the words `said`. Whether
/// the tool is the application's own the host looks at before anybody sees this.
pub(super) fn install_call(
    tool: &str,
    input: Option<&Value>,
    metadata: Option<&Value>,
    said: Option<&str>,
    status: ToolCallStatus,
) -> Option<InstallCall> {
    let (input, notes) = (input.unwrap_or(&Value::Null), metadata.unwrap_or(&Value::Null));
    let of_package = notes.get("install").unwrap_or(&Value::Null);
    let recorded = text(of_package, "name");
    let (name, stage) = match tool {
        "codepuppy_hub_search" if !status.is_terminal() => (text(input, "query"), InstallStage::Searches),
        "codepuppy_hub_install" | "codepuppy_hub_create" => {
            let is_asked = text(notes, "stage") == Some("awaiting-approval") && text(notes, "requestId").is_none();
            (recorded.or_else(|| text(input, "name")), stage(notes, said, status, is_asked && recorded.is_some()))
        }
        _ => return None,
    };
    Some(InstallCall {
        name: name.unwrap_or_default().to_owned(),
        source: text(of_package, "source").map(str::to_owned),
        request: text(notes, "requestId").map(str::to_owned),
        package: text(notes, "packageId").and_then(|id| PackageId::new(id).ok()),
        is_for_project: text(input, "scope") == Some("this-project"),
        stage,
    })
}

/// How far a call came that noted `notes`, where `is_asked` says that the last it did was to ask the user.
fn stage(notes: &Value, said: Option<&str>, status: ToolCallStatus, is_asked: bool) -> InstallStage {
    let reason = || said?.strip_prefix(NOT_INSTALLED)?.split([';', ' ']).next().map(str::to_owned);
    match (status, text(notes, "stage")) {
        (ToolCallStatus::Pending | ToolCallStatus::Running, _) if is_asked => InstallStage::Asks,
        (ToolCallStatus::Pending | ToolCallStatus::Running, _) => InstallStage::Submitted,
        (_, Some("committed")) => InstallStage::Committed,
        (ToolCallStatus::Error, _) if is_asked && said == Some(DECLINED) => InstallStage::Declined,
        (ToolCallStatus::Error, _) | (_, Some("failed")) => InstallStage::Failed(reason()),
        _ if is_asked => InstallStage::Failed(None),
        _ => reason().map_or(InstallStage::Unsaid, |reason| InstallStage::Failed(Some(reason))),
    }
}
