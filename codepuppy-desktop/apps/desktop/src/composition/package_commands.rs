//! The package managers of the shells of one engine: where an installation goes, which its card names; which command
//! runs outside the fence, beside the word of the engine by what the installed extensions declare
//! (`declaredAddonCommands`) and where the fence leaves programs open to change; and which one runs in the fence with
//! the folder open that the card named.

use std::collections::VecDeque;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use codepuppy_contracts::entities::CanonicalDirectory;
use codepuppy_contracts::storage::RawReadOutcome;
use codepuppy_engine::EngineApproval;
use codepuppy_engine::sidecar_wire::{PackageManagerAuthorization, PackageManagerControl, PackageManagerReply};
use codepuppy_permissions::free_writes::OpenPlace;
use codepuppy_platform::package_managers::{Destination, EnginePackageManagers, PackageStop, ShellCommand, words_of};
use codepuppy_storage::ExtensionRuntimeSnapshotStore;
use serde_json::Value;

use super::managed_engine::LiveFence;
use crate::application::approval_desk::WriteFence;

/// Which call of a tool a command is, by the words of the engine.
type Call = [String; 3];

/// What the shells of one engine install, and what that is judged by.
pub(super) struct PackageCommands {
    managers: EnginePackageManagers,
    extensions: ExtensionRuntimeSnapshotStore,
    fence: Arc<LiveFence>,
    /// The places the cards of the last calls named.
    named: Mutex<VecDeque<(Call, Vec<OpenPlace>)>>,
}

impl PackageCommands {
    pub fn new(
        managers: EnginePackageManagers,
        extensions: ExtensionRuntimeSnapshotStore,
        fence: Arc<LiveFence>,
    ) -> Self {
        Self { managers, extensions, fence, named: Mutex::default() }
    }

    /// Where the installations `asked` is about go when a shell runs them in `cwd`, for its card. The manager is asked,
    /// so it takes a while.
    pub fn destinations(&self, asked: &EngineApproval, cwd: &CanonicalDirectory) -> Vec<Destination> {
        /// Nobody waits for more answers than that.
        const CALLS: usize = 64;
        let Some(source) = asked.source.as_ref().filter(|_| asked.is_of_a_shell()) else { return Vec::new() };
        let commands: Vec<_> = asked.resources.iter().filter_map(|command| words_of(command)).collect();
        let found = self.managers.destinations(&commands, Path::new(cwd.as_str()), || self.fence.profile());
        let places = found.iter().filter_map(|to| self.fence.places_for(&to.writes)).flatten().collect();
        let call = [asked.session.as_str(), source.message.as_str(), source.call.as_str()].map(str::to_owned);
        let mut named = self.named.lock().unwrap_or_else(PoisonError::into_inner);
        named.push_back((call, places));
        while named.len() > CALLS {
            named.pop_front();
        }
        found
    }

    /// Answers what the engine asks of a command of a shell, which has `writes` to write under.
    pub fn answer(&self, request: &PackageManagerControl, writes: Option<&WriteFence>) -> PackageManagerReply {
        match request {
            PackageManagerControl::Authorize { input } => {
                self.authorize(input, writes).unwrap_or(PackageManagerReply::UNAVAILABLE)
            }
            PackageManagerControl::Bind { execution_id, pid } if self.managers.bind(execution_id, *pid) => {
                PackageManagerReply::NOTED
            }
            PackageManagerControl::Bind { .. } => PackageManagerReply::UNAVAILABLE,
            PackageManagerControl::Finish { execution_id } => {
                PackageManagerReply::finished(self.managers.finish(execution_id))
            }
            PackageManagerControl::Cancel { execution_id, reason } => {
                self.managers.cancel(execution_id, *reason);
                PackageManagerReply::NOTED
            }
        }
    }

    /// Takes on what of `asked` may run outside the fence, and opens for the rest the folders its card named. `None`
    /// when nobody can.
    fn authorize(
        &self,
        asked: &PackageManagerAuthorization,
        writes: Option<&WriteFence>,
    ) -> Option<PackageManagerReply> {
        // Nearly every command of a shell plans nothing.
        let (declared, installed) = match asked.plan.is_empty() {
            true => Default::default(),
            false => (declared_commands(&self.extensions), self.fence.agreed()),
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
        // What the manager says now counts: it may have been told something else since the card was drawn.
        let installs = self.managers.destinations(&asked.approved_commands, cwd, || self.fence.profile());
        let named = self.named_for(asked);
        let is_closed = |place: &OpenPlace| !writes.is_some_and(|fence| fence.opens(place));
        let mut open = Vec::new();
        for places in installs.iter().filter_map(|to| self.fence.places_for(&to.writes)) {
            if places.iter().any(is_closed) && self.fence.is_agreed(&places, &named) {
                open.extend(places);
            }
        }
        let fence = (!open.is_empty()).then(|| self.fence.profile_with(&open)).flatten();
        let lease = self.managers.authorize(&command, asked.plan.clone(), installs).ok()?;
        PackageManagerReply::leased(lease, fence).ok()
    }

    /// The places the card of `asked` named.
    fn named_for(&self, asked: &PackageManagerAuthorization) -> Vec<OpenPlace> {
        let call = [&asked.session_id, &asked.message_id, &asked.call_id];
        let mut named = self.named.lock().unwrap_or_else(PoisonError::into_inner);
        let at = named.iter().position(|(known, _)| known.iter().eq(call));
        at.and_then(|at| named.remove(at)).map(|(_, places)| places).unwrap_or_default()
    }

    /// Ends what runs outside the fence. Nothing new is started for it.
    pub fn close(&self) {
        self.managers.close(PackageStop::EngineDisconnected);
    }

    pub fn have_ended(&self, within: Duration) -> bool {
        self.managers.has_ended(within)
    }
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
