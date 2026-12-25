//! The package managers of the shells of one engine: where an installation goes, which its card names; which command
//! runs outside the fence, beside the word of the engine by what the installed extensions declare
//! (`declaredAddonCommands`) and where the fence leaves programs open to change; and which one runs in the fence with
//! the folder open that the card named.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use codepuppy_contracts::entities::CanonicalDirectory;
use codepuppy_contracts::layout::ResolvedDataLayout;
use codepuppy_contracts::storage::RawReadOutcome;
use codepuppy_engine::EngineApproval;
use codepuppy_engine::sidecar_wire::{
    PackageFoldersQuestion, PackageManagerAuthorization, PackageManagerControl, PackageManagerReply,
};
use codepuppy_permissions::free_writes::OpenPlace;
use codepuppy_permissions::installs::{AllowedInstall, ShownPlaces, ToolCall};
use codepuppy_permissions::rules::AccountPartition;
use codepuppy_platform::package_managers::{Called, Destination, EnginePackageManagers, PackageStop, ShellCommand};
use codepuppy_storage::ExtensionRuntimeSnapshotStore;
use serde_json::Value;

use super::free_places::{allow_for_good, find_programs_in, is_allowed_for_good};
use super::managed_engine::LiveFence;
use crate::application::approval_desk::WriteFence;

/// What the shells of one engine install, and what that is judged by.
pub(super) struct PackageCommands {
    managers: EnginePackageManagers,
    extensions: ExtensionRuntimeSnapshotStore,
    fence: Arc<LiveFence>,
    layout: ResolvedDataLayout,
    /// Whose rules the engine goes by.
    account: AccountPartition,
    shown: Mutex<ShownPlaces>,
}

impl PackageCommands {
    pub fn new(
        managers: EnginePackageManagers,
        extensions: ExtensionRuntimeSnapshotStore,
        fence: Arc<LiveFence>,
        (layout, account): (ResolvedDataLayout, AccountPartition),
    ) -> Self {
        Self { managers, extensions, fence, layout, account, shown: Mutex::default() }
    }

    /// Where the installations and changes `asked` is about go when a shell runs them in `cwd`, for its card. The manager
    /// is asked, so it takes a while.
    pub fn destinations(&self, asked: &EngineApproval, cwd: &CanonicalDirectory) -> Vec<Destination> {
        let Some(source) = asked.source.as_ref().filter(|_| asked.is_of_a_shell()) else { return Vec::new() };
        let found = self.managers.of_commands(&asked.resources, Path::new(cwd.as_str()), || self.fence.profile());
        let places = found.iter().filter_map(|to| self.places_of(to)).flat_map(|(needs, also)| [needs, also].concat());
        let (session, message) = (asked.session.as_str().to_owned(), source.message.as_str().to_owned());
        self.shown().show(ToolCall { session, message, call: source.call.as_str().to_owned() }, places.collect());
        found
    }

    /// The user allowed `installs` for good, as their card showed them.
    pub fn allowed_for_good(&self, installs: &[Destination]) {
        for to in installs {
            if let Some((needs, also)) = self.places_of(to) {
                allow_for_good(&self.layout, self.install(to, [needs, also].concat()));
            }
        }
    }

    fn install(&self, to: &Destination, places: Vec<OpenPlace>) -> AllowedInstall {
        AllowedInstall::new(&self.account, to.manager, &to.packages, places)
    }

    fn shown(&self) -> MutexGuard<'_, ShownPlaces> {
        self.shown.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The places `to` needs, and those only some packages do, `None` when one that is needed never opens.
    fn places_of(&self, to: &Destination) -> Option<(Vec<OpenPlace>, Vec<OpenPlace>)> {
        Some((self.fence.places_for(&to.writes)?, self.fence.places_for(&to.also).unwrap_or_default()))
    }

    /// Answers what the engine asks of a command of a shell, which has `writes` to write under.
    pub fn answer(&self, request: &PackageManagerControl, writes: Option<&WriteFence>) -> PackageManagerReply {
        match request {
            PackageManagerControl::Folders { input } => PackageManagerReply::need(self.folders(input, writes)),
            PackageManagerControl::Authorize { input } => {
                self.authorize(input, writes).unwrap_or(PackageManagerReply::UNAVAILABLE)
            }
            PackageManagerControl::Bind { execution_id, pid } if self.managers.bind(execution_id, *pid) => {
                PackageManagerReply::NOTED
            }
            PackageManagerControl::Bind { .. } => PackageManagerReply::UNAVAILABLE,
            PackageManagerControl::Finish { execution_id } => {
                let landed = self.managers.finish(execution_id);
                for of in landed.iter().filter(|of| of.programs.iter().any(|(_, called)| *called == Called::ByItsPath))
                {
                    of.folder.to_str().into_iter().for_each(|folder| find_programs_in(&self.layout, folder.to_owned()));
                }
                PackageManagerReply::finished(landed)
            }
            PackageManagerControl::Cancel { execution_id, reason } => {
                self.managers.cancel(execution_id, *reason);
                PackageManagerReply::NOTED
            }
        }
    }

    /// The folders the commands of `asked`, which nobody sees a card for, write in and the user has not agreed to: they
    /// were shown for an earlier try or when the user allowed it for good, or are what their own settings say and the
    /// user switched the running of commands on.
    fn folders(&self, asked: &PackageFoldersQuestion, writes: Option<&WriteFence>) -> Vec<String> {
        let profile = || self.fence.profile();
        let of_this_chat = |message: &String, call: &String| ToolCall {
            session: asked.session_id.clone(),
            message: message.clone(),
            call: call.clone(),
        };
        let before: Vec<_> = asked.again.iter().map(|call| of_this_chat(&call.message_id, &call.call_id)).collect();
        let tried = self.shown().of_the_tries(&before);
        let (mut agreed, mut folders) = (Vec::new(), BTreeSet::new());
        for to in self.managers.of_commands(&asked.commands, Path::new(&asked.cwd), profile) {
            let Some((needs, also)) = self.places_of(&to) else { continue };
            let is_closed = |place: &OpenPlace| !writes.is_some_and(|fence| fence.opens(place));
            if !needs.iter().any(is_closed) || self.leaves(&to, writes) {
                continue;
            }
            let places = [needs, also].concat();
            if places.iter().all(|place| tried.contains(place))
                || asked.allowed_for_good && is_allowed_for_good(&self.layout, &self.install(&to, places.clone()))
                || asked.switched_on && self.managers.is_their_own(&to, profile)
            {
                agreed.extend(places);
            } else {
                // Where each really is, without what has to be made on the way there.
                let all = to.writes.iter().chain(&to.also);
                let real = all.filter_map(|place| self.fence.places_for(std::slice::from_ref(place))?.pop());
                folders.extend(real.filter(is_closed).filter_map(|place| folder_of(&place)));
            }
        }
        if !agreed.is_empty() {
            self.shown().show(of_this_chat(&asked.message_id, &asked.call_id), agreed);
        }
        outermost(&folders)
    }

    /// Whether `to` runs outside of the fence. An installer runs what lies where it installs: where anything in the
    /// fence may write that, it stays in there.
    fn leaves(&self, to: &Destination, writes: Option<&WriteFence>) -> bool {
        let is_open = |place: &OpenPlace| {
            self.fence.were_open().contains(place)
                || writes.is_none_or(|fence| may_write(fence, Path::new(place.path())))
        };
        let first = to.writes.get(..1).and_then(|first| self.fence.places_for(first)?.pop());
        to.leaves && !first.is_some_and(|first| is_open(&first))
    }

    /// Takes on what of `asked` may run outside the fence, and opens for the rest the folders the user agreed to for
    /// this call. `None` when nobody can.
    fn authorize(
        &self,
        asked: &PackageManagerAuthorization,
        writes: Option<&WriteFence>,
    ) -> Option<PackageManagerReply> {
        // Nearly every command of a shell plans nothing.
        let (declared, installed) = match asked.plan.is_empty() {
            true => Default::default(),
            false => (declared_commands(&self.extensions), self.fence.were_open()),
        };
        // What an installation brought may have put any program there.
        let was_open = |real: &Path| installed.iter().any(|place| real.to_str().is_none_or(|real| place.holds(real)));
        let cwd = Path::new(&asked.cwd);
        let command = ShellCommand {
            text: &asked.command,
            shell: &asked.shell,
            cwd,
            approved: &asked.approved_commands,
            declared: &declared,
            is_open: &|real| was_open(real) || writes.is_none_or(|fence| may_write(fence, real)),
        };
        let mut taken = self.managers.taken(&command, asked.plan.clone());
        // What the manager says now counts: it may have been told something else since the card was drawn.
        let goes = self.managers.of_a_shell(&asked.command, &asked.approved_commands, cwd, || self.fence.profile());
        taken.retain(|command| goes.iter().find(|to| to.is_of(command)).is_none_or(|to| self.leaves(to, writes)));
        let (session, message) = (asked.session_id.clone(), asked.message_id.clone());
        let agreed = self.shown().open_for(&ToolCall { session, message, call: asked.call_id.clone() });
        let is_closed = |place: &OpenPlace| !writes.is_some_and(|fence| fence.opens(place));
        let mut open = Vec::new();
        for to in goes.iter().filter(|to| !taken.iter().any(|command| to.is_of(command))) {
            let Some((needs, also)) = self.places_of(to) else { continue };
            let places = [needs, also].concat();
            if places.iter().any(is_closed) && places.iter().all(|place| agreed.contains(place)) {
                open.extend(places);
            }
        }
        let fence = (!open.is_empty()).then(|| self.fence.opened_for(&open)).flatten();
        PackageManagerReply::leased(self.managers.authorize(taken, goes).ok()?, fence).ok()
    }

    /// Ends what runs outside the fence. Nothing new is started for it.
    pub fn close(&self) {
        self.managers.close(PackageStop::EngineDisconnected);
    }

    pub fn have_ended(&self, within: Duration) -> bool {
        self.managers.has_ended(within)
    }
}

/// The folder in which `place` is written.
fn folder_of(place: &OpenPlace) -> Option<PathBuf> {
    match place {
        OpenPlace::Folder(path) | OpenPlace::Entries(path) => Some(PathBuf::from(path)),
        OpenPlace::File(path) | OpenPlace::NamePrefix(path) => Path::new(path).parent().map(Path::to_path_buf),
    }
}

/// Those of `folders` that lie in no other of them.
fn outermost(folders: &BTreeSet<PathBuf>) -> Vec<String> {
    let is_within = |folder: &PathBuf| folders.iter().any(|other| other != folder && folder.starts_with(other));
    folders.iter().filter(|folder| !is_within(folder)).filter_map(|folder| folder.to_str().map(str::to_owned)).collect()
}

/// Whether a program in `fence` may write `real`.
fn may_write(fence: &WriteFence, real: &Path) -> bool {
    let is_free = |real: &str| fence.free.iter().any(|place| place.holds(real));
    fence.writable.iter().any(|folder| real.starts_with(folder.as_str())) || real.to_str().is_none_or(is_free)
}

/// The commands the connectors that are on install an add-on with, word for word. None when it cannot be told: they
/// stay in the fence.
fn declared_commands(extensions: &ExtensionRuntimeSnapshotStore) -> Vec<Vec<String>> {
    let Ok(RawReadOutcome::Bytes(bytes)) = extensions.read() else { return Vec::new() };
    let Ok(snapshot) = serde_json::from_slice::<Value>(&bytes) else { return Vec::new() };
    let packages = snapshot.get("packages").and_then(Value::as_array).into_iter().flatten();
    let entries = packages.filter_map(|package| package.get("entries")?.as_array()).flatten();
    entries.filter_map(declared_command).collect()
}

fn declared_command(of: &Value) -> Option<Vec<String>> {
    let entry = of.get("entry")?;
    let is_on = of.get("enabled")?.as_bool()? && !of.get("tripped")?.as_bool()?;
    let is_local = entry.get("kind")? == "mcp" && entry.get("transport")? == "stdio";
    let words = entry.pointer("/setup/addon/command")?.as_array().filter(|_| is_on && is_local)?;
    let words: Option<Vec<_>> = words.iter().map(|word| word.as_str().map(str::to_owned)).collect();
    words.filter(|words| !words.is_empty())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn an_extension_declares_a_command_only_while_its_connector_is_on() {
        let entry = |transport: &str, words: Value| json!({ "kind": "mcp", "transport": transport, "setup": { "addon": { "command": words } } });
        let row = |entry: Value, enabled: bool, tripped: bool| {
            declared_command(&json!({ "entry": entry, "enabled": enabled, "tripped": tripped }))
        };
        let words = vec![String::from("uvx"), String::from("a b")];
        assert_eq!(row(entry("stdio", json!(["uvx", "a b"])), true, false), Some(words));
        assert_eq!(row(entry("stdio", json!(["uvx"])), false, false), None);
        assert_eq!(row(entry("stdio", json!(["uvx"])), true, true), None);
        assert_eq!(row(entry("http", json!(["uvx"])), true, false), None);
        assert_eq!(row(entry("stdio", json!([])), true, false), None);
        assert_eq!(row(json!({ "kind": "mcp", "transport": "stdio" }), true, false), None);
    }

    #[test]
    fn a_program_of_the_project_or_of_a_place_nobody_is_asked_about_is_open() {
        let fence = WriteFence {
            revision: 0,
            writable: vec![CanonicalDirectory::new("/work").unwrap()],
            free: vec![OpenPlace::Folder("/home/.local/bin".into())],
        };
        let open = ["/work/run", "/home/.local/bin/uvx", "/opt/homebrew/bin/uvx", "/workshop/run"];
        assert_eq!(open.map(|path| may_write(&fence, Path::new(path))), [true, true, false, false]);
    }
}
