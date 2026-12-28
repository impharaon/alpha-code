//! What a call of the assistant that looks for an extension or installs one says of it.

use crate::entities::PackageId;

/// Such a call, as the tools of the extension note it down (`submit` of `packages/ext/src/hub-tools.ts`). A chat says
/// it long after nobody knows of the install any more.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstallCall {
    /// What is installed by its name, or what is looked for. Empty while nobody named it: an id is never its name.
    pub name: String,
    /// Where it comes from, in the word of the extension.
    pub source: Option<String>,
    /// The name of the install, which the host knows by it as long as it runs.
    pub request: Option<String>,
    pub package: Option<PackageId>,
    /// Whether it is for the project of the chat alone.
    pub is_for_project: bool,
    pub stage: InstallStage,
}

/// How far the call came.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InstallStage {
    /// It looks something up in the catalog, and installs nothing.
    Searches,
    /// The user is asked whether it may.
    Asks,
    /// They did not allow it.
    Declined,
    /// It goes on.
    Submitted,
    Committed,
    /// Nothing was installed, for what the tool calls so where it said why.
    Failed(Option<String>),
    /// It is over and says nothing of how it went.
    Unsaid,
}
