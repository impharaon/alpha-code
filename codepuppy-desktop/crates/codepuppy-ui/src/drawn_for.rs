//! What a page was drawn for. A press is made on a page as it was drawn, and the account, the folder, the list or the
//! version that page was about may be another one by the time the press is taken. Every action of a page says in
//! `depends_on` which of that it counts for: by a match without a wildcard, so that a new action does not compile
//! before it says so. The application compares it with what is there now in one place, before anything is done.

/// What an action counts for: where it is another one by now than the page was drawn for, nothing is done. An action
/// that names all it is about by itself, or changes nothing, counts for none of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrawnFor {
    /// Whoever is signed in: who pays, and whose things in the cloud are changed.
    Account,
    /// The folder the window is in.
    Folder,
    /// The chat the window is in.
    Chat,
    /// What somebody else wrote into the edited file meanwhile, where the page says so.
    Version,
    /// The folder of the project, and what it brings along that runs on this computer.
    Project,
}
