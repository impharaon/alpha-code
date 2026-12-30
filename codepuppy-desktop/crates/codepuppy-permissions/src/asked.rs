//! What a request is about and who asks for it, as far as its facts prove that. What a tool says of itself is no part of
//! it, and its name alone makes it none of ours.

use codepuppy_contracts::entities::ToolOrigin;

use crate::fingerprint::{ApprovalAction, ApprovalFacts};

/// What the engine asks for itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EngineAction {
    Shell,
    Edit,
    /// To work in a folder outside of the project.
    LeaveProject,
    Read,
    Glob,
    Grep,
    OpenPage,
    SearchWeb,
    /// To send out a subagent.
    Task,
    Todos,
    ReadCode,
    Skill,
    /// To go on though it does the same again and again.
    Repeat,
}

impl EngineAction {
    /// The one the engine calls `name`; `None` for a name that is none of its own.
    pub fn named(name: &str) -> Option<Self> {
        Some(match name {
            "shell" | "bash" => Self::Shell,
            "edit" => Self::Edit,
            "external_directory" => Self::LeaveProject,
            "read" => Self::Read,
            "glob" => Self::Glob,
            "grep" => Self::Grep,
            "webfetch" => Self::OpenPage,
            "websearch" => Self::SearchWeb,
            "task" | "subagent" => Self::Task,
            "todowrite" => Self::Todos,
            "lsp" => Self::ReadCode,
            "skill" => Self::Skill,
            "doom_loop" => Self::Repeat,
            _ => return None,
        })
    }
}

/// Who asks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Asker {
    /// The engine, for what is to be done here.
    Engine,
    /// The gate of the application, for a tool as a whole.
    Gate,
    /// Whoever has a connection open: the connector of [`ApprovalFacts::namespace`], where one is known.
    Connection,
    /// Whoever supplies the tool. That it is a part of the application is for its call to prove.
    Supplier,
}

/// What a request is about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asked {
    /// What the engine is to do; `None` where a tool is to be used.
    pub action: Option<EngineAction>,
    /// The folders outside of the project it is to work in.
    pub folders: Option<Vec<String>>,
    /// It is asked for a tool as a whole, so its resources say nothing to anybody.
    pub is_whole: bool,
    pub asker: Asker,
}

/// Whether `resource` only tells one question of the extension's gate from the next (`patterns` in `confirm`,
/// `packages/ext/src/policy/gate.ts`). The gate asks for a tool as a whole.
fn is_mark_of_the_gate(resource: &str) -> bool {
    let is_binding = |(binding, _): (&str, &str)| binding == "binding:unknown" || binding.starts_with("sha256:");
    resource.starts_with("call:") || resource.rsplit_once('@').is_some_and(is_binding)
}

impl ApprovalFacts {
    /// What it is about. `owner` and `tool` are whose the tool is and its name, as its id has them, without the signs that
    /// are not seen.
    pub fn asked(&self, owner: &str, tool: &str) -> Asked {
        let resources = &self.normalized_resources;
        let is_whole = resources.iter().any(|resource| is_mark_of_the_gate(resource));
        let is_builtin = matches!(self.origin, ToolOrigin::Builtin | ToolOrigin::BuiltinV2 | ToolOrigin::Host);
        // Only what is outside of the project is asked for by the folder.
        let of_folder = |path: &String| path.strip_suffix("/*").or_else(|| path.strip_suffix("\\*")).map(str::to_owned);
        let folders: Option<Vec<String>> = resources.iter().map(of_folder).collect();
        let folders = folders.filter(|folders| !folders.is_empty() && self.action == ApprovalAction::Tool);
        let named = EngineAction::named(tool);
        let action = match &self.action {
            ApprovalAction::Shell { .. } => Some(EngineAction::Shell),
            ApprovalAction::Write => Some(EngineAction::Edit),
            ApprovalAction::Outbound { .. } => Some(EngineAction::OpenPage),
            ApprovalAction::Read if !matches!(named, Some(EngineAction::Glob | EngineAction::Grep)) => {
                Some(EngineAction::Read)
            }
            ApprovalAction::Tool if folders.is_some() => Some(EngineAction::LeaveProject),
            // Before a call was reported nothing but the name says that the engine asks for something of its own.
            ApprovalAction::Read | ApprovalAction::Tool if !is_whole && (is_builtin || owner.is_empty()) => named,
            _ => None,
        };
        // Any connector can take the name of the driver for computer use, so its name alone makes it none of ours.
        let is_known = named.is_some() || matches!(self.action, ApprovalAction::ComputerUse { .. });
        let is_engines = !is_whole && owner.is_empty() && is_known;
        let is_ours = is_builtin || is_engines || self.action == ApprovalAction::PackageInstall;
        let asker = match self.action {
            ApprovalAction::NetworkTunnel { .. } => Asker::Connection,
            // The gate asks about a tool, the engine about what is to be done here.
            _ if is_ours && is_whole => Asker::Gate,
            _ if is_ours => Asker::Engine,
            _ => Asker::Supplier,
        };
        Asked { action, folders, is_whole, asker }
    }
}
